//! 只读取豆包客户端的版本信息：优先读 EXE 版本资源，其次读安装目录中的版本文件。
//! 不运行客户端，不依赖命令行或 PowerShell。

use crate::core::{wide_os, wide_str};
use std::{fs, path::Path, ptr};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

const TRANSLATION: &str = r"\VarFileInfo\Translation";
const MAX_VERSION_FILE: u64 = 256 * 1024;

struct VersionInfo(Vec<u16>);

impl VersionInfo {
    fn load(path: &Path) -> Option<Self> {
        let path = wide_os(path.as_os_str())?;
        // SAFETY: 路径是以 NUL 结尾的宽字符串；保留参数可为空。
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
        if !(1..=MAX_VERSION_FILE as u32).contains(&size) {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: 缓冲区可写且至少 size 字节；路径在调用期间保持有效。
        if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
            return None;
        }
        Some(Self(data))
    }

    fn query(&self, key: &str) -> Option<&[u16]> {
        let subblock = wide_str(key)?;
        let mut result = ptr::null_mut();
        let mut len = 0u32;
        let block = self.0.as_ptr();
        // SAFETY: 只传入 GetFileVersionInfoW 初始化的缓冲区；结果指针不直接解引用，
        // 仅用于计算它相对原缓冲区的偏移。
        let ok = unsafe { VerQueryValueW(block.cast(), subblock.as_ptr(), &mut result, &mut len) };
        if ok == 0 || len == 0 {
            return None;
        }
        let offset = result.addr().checked_sub(block.addr())?;
        if !offset.is_multiple_of(2) {
            return None;
        }
        let start = offset / 2;
        let units = if key.eq_ignore_ascii_case(TRANSLATION) {
            if !len.is_multiple_of(4) {
                return None;
            }
            (len / 4) * 2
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

pub(super) fn read(exe: &Path) -> Option<String> {
    resource_version(exe).or_else(|| version_file(exe))
}

fn resource_version(exe: &Path) -> Option<String> {
    let info = VersionInfo::load(exe)?;
    let languages = info.query(TRANSLATION)?;
    for pair in languages.as_chunks::<2>().0.iter().take(16) {
        let table = format!("{:04x}{:04x}", pair[0], pair[1]);
        for key in ["ProductVersion", "FileVersion"] {
            if let Some(version) = info.field(&table, key).and_then(|text| sanitize(&text)) {
                return Some(version);
            }
        }
    }
    None
}

fn version_file(exe: &Path) -> Option<String> {
    let root = exe.parent()?;
    let package = root.join("resources").join("app").join("package.json");
    if let Some(bytes) = read_limited(&package, MAX_VERSION_FILE)
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(version) = value.get("version").and_then(|value| value.as_str())
        && let Some(version) = sanitize(version)
    {
        return Some(version);
    }
    let bytes = read_limited(&root.join("version"), 256)?;
    let text = String::from_utf8(bytes).ok()?;
    sanitize(&text)
}

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    fs::read(path).ok()
}

fn sanitize(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty()
        || trimmed.len() > 40
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_text_is_restricted_to_short_tokens() {
        assert_eq!(sanitize(" 2.39.13 "), Some("2.39.13".into()));
        assert_eq!(sanitize("v1.2.3"), Some("1.2.3".into()));
        for bad in ["", "  ", "2.39\n13", "版本 1", "1.0 (debug)", "a/b"] {
            assert_eq!(sanitize(bad), None);
        }
    }
}
