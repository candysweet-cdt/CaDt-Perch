//! 只查询本机可执行文件的 Windows 版本资源，不启动程序、不读取 Electron 用户数据。

use crate::core::{wide_os, wide_str};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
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

pub(super) const FALLBACK_APP_VERSION: &str = "3.18.2";
const MAX_ASAR_HEADER: u32 = 16 * 1024 * 1024;
const MAX_PACKAGE_JSON: usize = 256 * 1024;

/// 客户端声明的三段式版本（如 `3.17.1`）；只接受纯数字点分，拒绝任意文本。
pub(super) fn valid_app_version(text: &str) -> Option<&str> {
    let text = text.trim();
    let mut parts = 0usize;
    for part in text.split('.') {
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        parts += 1;
    }
    (2..=4).contains(&parts).then_some(text)
}

fn version_key(text: &str) -> [u32; 4] {
    let mut key = [0u32; 4];
    for (slot, part) in key.iter_mut().zip(text.split('.')) {
        *slot = part.parse().unwrap_or(0);
    }
    key
}

/// 截取根 package.json 中的 version：优先 JSON 解析，兼容被截断少一个右括号的构建。
pub(super) fn parse_package_version(text: &str) -> Option<String> {
    if let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text)
        && let Some(version) = root.get("version").and_then(Value::as_str)
        && let Some(valid) = valid_app_version(version)
    {
        return Some(valid.to_string());
    }
    let key = "\"version\"";
    let start = text.find(key)? + key.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    valid_app_version(&rest[..end]).map(str::to_string)
}

/// 从 Electron `app.asar` 头部读取根 `package.json` 的 `version`。
/// 只按偏移读取很小的元数据，不解析整个归档。
pub(super) fn asar_app_version(asar: &Path) -> Option<String> {
    let mut file = File::open(asar).ok()?;
    let mut head = [0u8; 16];
    file.read_exact(&mut head).ok()?;
    let json_size = u32::from_le_bytes(head[12..16].try_into().ok()?);
    if json_size == 0 || json_size > MAX_ASAR_HEADER {
        return None;
    }
    let mut header_bytes = vec![0u8; json_size as usize];
    file.read_exact(&mut header_bytes).ok()?;
    let header: Value = serde_json::from_slice(&header_bytes).ok()?;
    let pkg = header.get("files")?.get("package.json")?;
    let size = usize::try_from(pkg.get("size")?.as_u64()?).ok()?;
    if size == 0 || size > MAX_PACKAGE_JSON {
        return None;
    }
    let offset = pkg.get("offset")?.as_str()?.parse::<u64>().ok()?;
    let base = 16u64.checked_add(u64::from(json_size))?;
    let position = base.checked_add(offset)?;
    file.seek(SeekFrom::Start(position)).ok()?;
    let mut body = vec![0u8; size];
    file.read_exact(&mut body).ok()?;
    parse_package_version(&String::from_utf8_lossy(&body))
}

/// 客户端运行过的版本目录（`runtime/provider/<plat>/<ver>`），取最高版本作为回退。
pub(super) fn runtime_provider_version(provider_dir: &Path) -> Option<String> {
    let mut best: Option<([u32; 4], String)> = None;
    for provider in fs::read_dir(provider_dir).ok()?.flatten() {
        let Ok(versions) = fs::read_dir(provider.path()) else {
            continue;
        };
        for entry in versions.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Some(valid) =
                valid_app_version(&name).filter(|version| version.split('.').count() == 3)
            else {
                continue;
            };
            let key = version_key(valid);
            if best.as_ref().is_none_or(|(seen, _)| key > *seen) {
                best = Some((key, valid.to_string()));
            }
        }
    }
    best.map(|(_, version)| version)
}

/// 真实客户端声明版本：app.asar 根 package.json > runtime/provider > exe 资源版本 > 内置回退。
pub(super) fn client_app_version(
    install_root: Option<&Path>,
    provider_dir: &Path,
    exe_version: &str,
) -> String {
    if let Some(root) = install_root
        && let Some(version) = asar_app_version(&root.join("resources").join("app.asar"))
    {
        return version;
    }
    if let Some(version) = runtime_provider_version(provider_dir) {
        return version;
    }
    let parts: Vec<&str> = exe_version
        .trim()
        .split('.')
        .filter(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        .collect();
    if parts.len() >= 3
        && let Some(valid) = valid_app_version(&format!("{}.{}.{}", parts[0], parts[1], parts[2]))
    {
        return valid.to_string();
    }
    if !parts.is_empty()
        && parts.len() >= 2
        && let Some(valid) = valid_app_version(&parts.join("."))
    {
        return valid.to_string();
    }
    FALLBACK_APP_VERSION.to_string()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-version-{name}-{}",
            crate::core::crypto::hex_lower(&crate::core::crypto::random_bytes(4).unwrap())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_asar(path: &Path, header: &[u8], pkg: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let json_size = header.len() as u32;
        let mut bytes = vec![0u8; 16];
        bytes[12..16].copy_from_slice(&json_size.to_le_bytes());
        bytes.extend_from_slice(header);
        bytes.extend_from_slice(pkg);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn package_version_accepts_json_and_truncated_build_output() {
        assert_eq!(
            parse_package_version(r#"{"name":"ZCode","version":"3.18.2"}"#).as_deref(),
            Some("3.18.2")
        );
        assert_eq!(
            parse_package_version(r#"{"name":"ZCode","version":"3.17.1""#).as_deref(),
            Some("3.17.1")
        );
        assert_eq!(parse_package_version(r#"{"version":"bad"}"#), None);
        assert_eq!(parse_package_version(""), None);
        assert!(valid_app_version("3.17.1").is_some());
        assert!(valid_app_version("3").is_none());
        assert!(valid_app_version("3.17.x").is_none());
    }

    #[test]
    fn asar_reads_root_package_version_at_recorded_offset() {
        let dir = temp_dir("asar");
        let asar = dir.join("resources").join("app.asar");
        let pkg = br#"{"name":"ZCode","version":"3.18.2"}"#;
        let header = format!(
            r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}}}}}}"#,
            pkg.len()
        );
        write_asar(&asar, header.as_bytes(), pkg);
        assert_eq!(asar_app_version(&asar).as_deref(), Some("3.18.2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_version_prefers_asar_then_runtime_then_exe() {
        let dir = temp_dir("priority");
        let root = dir.join("install");
        let provider = dir.join("provider");
        let runtime_ver = provider.join("win32-x64").join("3.19.4");
        std::fs::create_dir_all(&runtime_ver).unwrap();
        std::fs::create_dir_all(provider.join("win32-x64").join("3.17.1")).unwrap();
        std::fs::create_dir_all(provider.join("win32-x64").join("3.19.4.9")).unwrap();
        assert_eq!(
            runtime_provider_version(&provider).as_deref(),
            Some("3.19.4")
        );
        assert_eq!(
            client_app_version(Some(&root), &provider, "4.2.1.9000"),
            "3.19.4"
        );
        assert_eq!(
            client_app_version(None, &dir.join("missing"), "4.2.1.9000"),
            "4.2.1"
        );
        assert_eq!(
            client_app_version(None, &dir.join("missing"), ""),
            FALLBACK_APP_VERSION
        );

        let asar = root.join("resources").join("app.asar");
        let pkg = br#"{"version":"3.20.0"}"#;
        let header = format!(
            r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}}}}}}"#,
            pkg.len()
        );
        write_asar(&asar, header.as_bytes(), pkg);
        assert_eq!(
            client_app_version(Some(&root), &provider, "4.2.1.9000"),
            "3.20.0"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
