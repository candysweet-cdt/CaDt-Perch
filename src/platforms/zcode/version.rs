//! 只查询本机可执行文件的 Windows 版本资源，不启动程序、不读取 Electron 用户数据。

use crate::core::{wide_os, wide_str};
use std::{
    mem::{size_of, size_of_val},
    path::Path,
    ptr, slice,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VFT_APP, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO,
    VerQueryValueW,
};

const MAX_BYTES: u32 = 1024 * 1024;

struct VersionInfo(Vec<u32>);

impl VersionInfo {
    fn read(path: &Path) -> Option<Self> {
        let file = wide_os(path.as_os_str())?;
        // SAFETY: 绝对路径以 NUL 结尾，两次调用期间存活；未使用的句柄参数传空。
        let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), ptr::null_mut()) };
        if !(1..=MAX_BYTES).contains(&size) {
            return None;
        }
        // 版本资源按 DWORD 对齐。上限也避免同名异常文件造成巨额分配。
        let mut block = vec![0_u32; (size as usize).div_ceil(size_of::<u32>())];
        // SAFETY: block 至少有 size 字节，此处独占可写。
        let ok = unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, block.as_mut_ptr().cast()) };
        (ok != 0).then_some(Self(block))
    }

    fn field(&self, key: &str, unit_bytes: usize) -> Option<&[u8]> {
        let key = wide_str(key)?;
        let mut data = ptr::null_mut();
        let mut units = 0;
        // SAFETY: self 持有成功读取的完整版本块；key 在调用期间有效；输出指针只在本方法使用。
        let ok =
            unsafe { VerQueryValueW(self.0.as_ptr().cast(), key.as_ptr(), &mut data, &mut units) };
        if ok == 0 || data.is_null() || units == 0 {
            return None;
        }
        // 根块、语言列表以字节计；字符串以 UTF-16 代码单元计。返回视图不能超出原块。
        let start = data.addr().checked_sub(self.0.as_ptr().addr())?;
        let end = start.checked_add((units as usize).checked_mul(unit_bytes)?)?;
        // SAFETY: 初始化后的 u32 可按字节只读；视图借用 self，按上面求出的偏移安全切片。
        let bytes = unsafe {
            slice::from_raw_parts(self.0.as_ptr().cast::<u8>(), size_of_val(self.0.as_slice()))
        };
        bytes.get(start..end)
    }

    fn product_match(&self) -> Option<bool> {
        // 资源语言不一定与操作系统相同，更与用户在客户端选的区服无关。
        let (languages, tail) = self.field(r"\VarFileInfo\Translation", 1)?.as_chunks::<4>();
        if !tail.is_empty() {
            return None;
        }
        let mut identified = None;
        for locale in languages.iter().take(32) {
            let language = u16::from_le_bytes([locale[0], locale[1]]);
            let page = u16::from_le_bytes([locale[2], locale[3]]);
            let key = format!(r"\StringFileInfo\{language:04x}{page:04x}\ProductName");
            if let Some(name) = self.field(&key, 2) {
                if is_zcode(name) {
                    return Some(true);
                }
                identified = Some(false);
            }
        }
        identified
    }
}

pub(super) fn is_zcode(bytes: &[u8]) -> bool {
    let value = bytes.strip_suffix(&[0, 0]).unwrap_or(bytes);
    value.len() == b"ZCode".len() * size_of::<u16>()
        && value
            .as_chunks::<2>()
            .0
            .iter()
            .zip(b"ZCode")
            .all(|(pair, expected)| pair[1] == 0 && pair[0].eq_ignore_ascii_case(expected))
}

pub(super) fn product_version(info: VS_FIXEDFILEINFO) -> Option<String> {
    if info.dwSignature != VS_FFI_SIGNATURE as u32 || info.dwFileType != VFT_APP as u32 {
        return None;
    }
    let (high, low) = (info.dwProductVersionMS, info.dwProductVersionLS);
    if high == 0 && low == 0 {
        return Some(String::new());
    }
    let (major, minor, patch, build) = (high >> 16, high & 0xffff, low >> 16, low & 0xffff);
    Some(if build == 0 {
        format!("{major}.{minor}.{patch}")
    } else {
        format!("{major}.{minor}.{patch}.{build}")
    })
}

/// Ok(None) 表示确认为其他产品；读不到元数据时不得据此判断为未安装。
pub(super) fn zcode_version(path: &Path) -> Result<Option<String>, ()> {
    let block = VersionInfo::read(path).ok_or(())?;
    if !block.product_match().ok_or(())? {
        return Ok(None);
    }
    let fixed = block.field(r"\", 1).ok_or(())?;
    if fixed.len() < size_of::<VS_FIXEDFILEINFO>() {
        return Err(());
    }
    // SAFETY: 上面已校验字段长度；VS_FIXEDFILEINFO 只含整型，可按非对齐方式读取。
    let info = unsafe { fixed.as_ptr().cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    product_version(info).map(Some).ok_or(())
}
