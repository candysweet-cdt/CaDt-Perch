//! 仅读取版本资源，不启动 EXE。ProductName 是展示层的区服证据，不是签名或授权凭据。

use crate::core::{wide_os, wide_str};
use std::{path::Path, ptr};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

struct VersionInfo(Vec<u16>);

impl VersionInfo {
    fn load(path: &Path) -> Option<Self> {
        let path = wide_os(path.as_os_str())?;
        // SAFETY: 路径是以 NUL 结尾的宽字符串；保留参数可空。
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
        if !(1..=1024 * 1024).contains(&size) {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: 缓冲区可写且至少 size 字节；路径在调用期间有效。
        if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
            return None;
        }
        Some(Self(data))
    }

    fn query(&self, key: &str) -> Option<&[u16]> {
        let subblock = wide_str(key)?;
        let mut result = ptr::null_mut();
        let mut len = 0;
        let block = self.0.as_ptr();
        // SAFETY: 仅传入 GetFileVersionInfoW 初始化的缓冲区，出参局部有效；
        // 不解引用返回的裸指针，只用它校验原缓冲区内的偏移量。
        let ok = unsafe { VerQueryValueW(block.cast(), subblock.as_ptr(), &mut result, &mut len) };
        if ok == 0 || len == 0 {
            return None;
        }
        let offset = result.addr().checked_sub(block.addr())?;
        if !offset.is_multiple_of(2) {
            return None;
        }
        let start = offset / 2;
        // Win32 对 Translation 返回字节数，对字符串返回 UTF-16 单元数。
        let units = if key == TRANSLATION {
            if !len.is_multiple_of(4) {
                return None;
            }
            len / 2
        } else {
            len
        };
        self.0.get(start..start.checked_add(units as usize)?)
    }

    fn field(&self, table: &str, name: &str) -> Option<String> {
        let data = self.query(&format!(r"\StringFileInfo\{table}\{name}"))?;
        let text = data.strip_suffix(&[0]).unwrap_or(data);
        if text.is_empty() || text.len() > 96 || text.contains(&0) {
            return None;
        }
        String::from_utf16(text).ok()
    }
}

const TRANSLATION: &str = r"\VarFileInfo\Translation";

fn display_version(raw: String) -> String {
    if raw.len() <= 40
        && raw
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        raw
    } else {
        String::new()
    }
}

pub(super) fn read(path: &Path) -> Option<(String, String)> {
    let info = VersionInfo::load(path)?;
    let languages = info.query(TRANSLATION)?;
    for [language, page] in languages.as_chunks::<2>().0.iter().take(32) {
        let table = format!("{language:04x}{page:04x}");
        if let Some(name) = info.field(&table, "ProductName") {
            let version = info
                .field(&table, "ProductVersion")
                .map(display_version)
                .unwrap_or_default();
            return Some((name, version));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_must_not_display_free_text() {
        assert_eq!(display_version("2.10.3.5".into()), "2.10.3.5");
        for bad in [
            "",
            "2..7",
            "2.",
            "unknown",
            "30\n60",
            "3\0.0",
            "1.2.3 (debug)",
        ] {
            assert_eq!(display_version(bad.into()), "");
        }
    }

    #[test]
    fn windows_version_api_reads_a_real_non_qoder_resource() {
        // 仅读取系统自带文件的版本资源；不运行命令、不接触用户账号。
        let root = std::env::var_os("SystemRoot").expect("Windows SystemRoot");
        let path = Path::new(&root).join(r"System32\kernel32.dll");
        let (name, _) = read(&path).expect("kernel32.dll 必须有版本资源");
        assert!(!name.is_empty());
        assert!(!name.eq_ignore_ascii_case("Qoder CN"));
    }
}
