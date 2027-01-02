//! 从 Windows 卸载登记里取桌面版安装目录，覆盖用户自选目录的安装。
//! 登记只提供候选位置，不代表可信：候选仍交给 desktop::checked 做产品信息与签名核验。
use crate::core::wide_str;
use std::{
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
            KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegEnumKeyExW,
            RegOpenKeyExW, RegQueryValueExW,
        },
    },
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const PRODUCT: &str = "MiniMax Code";
/// 登记里的 Publisher 是公司名；签名发布者也可能被某些版本写入，两者都认。
const PUBLISHERS: [&str; 2] = ["MiniMax", "上海稀宇科技有限公司"];
/// 单个登记项读取上限；名称与路径远小于此，超出即视为异常数据跳过。
const VALUE_LIMIT: u32 = 32 * 1024;
/// 每个配置单元与视图最多枚举的子键数，避免异常注册表拖慢探测。
const KEY_LIMIT: u32 = 2048;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: 只关闭本类型包装的、由 RegOpenKeyExW 成功返回的句柄。
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn open(parent: HKEY, sub: &str, access: u32) -> Option<Key> {
    let sub = wide_str(sub)?;
    let mut key = ptr::null_mut();
    // SAFETY: 传入 NUL 结尾的子键路径；成功时返回待关闭的句柄，由 Key 释放。
    unsafe {
        (RegOpenKeyExW(parent, sub.as_ptr(), 0, access, &mut key) == ERROR_SUCCESS)
            .then(|| Key(key))
    }
}

/// 读取 REG_SZ / REG_EXPAND_SZ 字符串值；其他类型、空值或超长数据返回 None。
fn text(key: HKEY, name: &str) -> Option<String> {
    let name = wide_str(name)?;
    let (mut kind, mut bytes) = (0u32, 0u32);
    // SAFETY: 仅查询类型与长度，不写入数据；name 在调用期间有效。
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null(),
            &mut kind,
            ptr::null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS
        || !matches!(kind, REG_SZ | REG_EXPAND_SZ)
        || !(2..=VALUE_LIMIT).contains(&bytes)
    {
        return None;
    }
    let mut buffer = vec![0u8; bytes as usize];
    // SAFETY: 缓冲区按上一步返回的长度分配；系统最多再写入 bytes 字节。
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            buffer.as_mut_ptr(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    // 末尾可能是半个字符（奇数字节），丢弃；此前已确认至少含一个完整字符。
    let units: Vec<u16> = buffer
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let value = String::from_utf16_lossy(&units);
    let value = value.trim_end_matches('\0').trim();
    if value.is_empty() {
        return None;
    }
    if kind != REG_EXPAND_SZ {
        return Some(value.to_owned());
    }
    // %VAR% 形式按当前进程环境展开；结果只是候选路径，后续仍由文件系统与签名核验把关。
    let source = wide_str(value)?;
    let mut out = vec![0u16; 32 * 1024];
    // SAFETY: 输出缓冲区长度由第二参数说明，系统保证 NUL 结尾。
    let len =
        unsafe { ExpandEnvironmentStringsW(source.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
    (len > 1 && len as usize <= out.len())
        .then(|| String::from_utf16_lossy(&out[..len as usize - 1]))
}

/// 去掉 `path,索引` 形式的图标索引，再取所在目录。
fn parent_of(value: &str) -> Option<&Path> {
    let path = match value.rsplit_once(',') {
        Some((head, index)) if !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) => {
            head
        }
        _ => value,
    };
    let path = Path::new(path.trim());
    path.is_absolute().then(|| path.parent()).flatten()
}

/// 卸载命令形如 `"D:\Dir\Uninstall MiniMax Code.exe" /currentuser`，取被引号包住或去掉尾部开关后的程序所在目录。
fn uninstall_dir(command: &str) -> Option<&Path> {
    let command = command.trim();
    let program = if let Some(rest) = command.strip_prefix('"') {
        rest.split_once('"').map(|(p, _)| p)?
    } else {
        command
            .split_once(" /")
            .or_else(|| command.split_once(" -"))
            .map_or(command, |(p, _)| p)
    };
    let path = Path::new(program.trim());
    path.is_absolute().then(|| path.parent()).flatten()
}

/// 一条卸载登记是否指向 MiniMax Code：名称为产品名或“产品名 版本”，发布者为本产品已知的公司名。
fn matches_product(display_name: &str, publisher: &str) -> bool {
    let name = display_name.trim();
    name.get(..PRODUCT.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PRODUCT))
        && name[PRODUCT.len()..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ')
        && PUBLISHERS.contains(&publisher.trim())
}

fn absolute(value: &str) -> Option<PathBuf> {
    let path = Path::new(value.trim());
    path.is_absolute().then(|| path.to_owned())
}

/// 推导登记对应的安装目录。优先 InstallLocation；electron-builder 的按用户安装不写该项，
/// 退回 DisplayIcon 或 UninstallString 所在目录。相对路径一律不作为候选。
fn install_dir(entry: &Entry) -> Option<PathBuf> {
    if !matches_product(&entry.display_name, &entry.publisher) {
        return None;
    }
    absolute(&entry.install_location)
        .or_else(|| parent_of(&entry.display_icon).map(Path::to_owned))
        .or_else(|| uninstall_dir(&entry.uninstall_string).map(Path::to_owned))
}

/// 四个配置单元视图下的登记安装目录（可能重复，由调用方去重）。
/// 先只读 DisplayName / Publisher 筛出本产品，命中后才读路径项，不收集其他软件的登记内容。
pub(super) fn install_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            // 枚举子键需要 KEY_ENUMERATE_SUB_KEYS，仅 KEY_QUERY_VALUE 会被拒绝。
            let Some(root) = open(
                hive,
                UNINSTALL,
                KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | view,
            ) else {
                continue;
            };
            for index in 0..KEY_LIMIT {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                // SAFETY: 缓冲区与长度由 len 说明；其余指针按文档可为空。
                let status = unsafe {
                    RegEnumKeyExW(
                        root.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        ptr::null(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                // 其他失败（如权限）不应在此视图下继续空转。
                if status != ERROR_SUCCESS || len == 0 {
                    break;
                }
                let Some(sub) = open(
                    root.0,
                    &String::from_utf16_lossy(&name[..len as usize]),
                    KEY_QUERY_VALUE,
                ) else {
                    continue;
                };
                let entry = Entry {
                    display_name: text(sub.0, "DisplayName").unwrap_or_default(),
                    publisher: text(sub.0, "Publisher").unwrap_or_default(),
                    ..Entry::default()
                };
                if !matches_product(&entry.display_name, &entry.publisher) {
                    continue;
                }
                let entry = Entry {
                    install_location: text(sub.0, "InstallLocation").unwrap_or_default(),
                    display_icon: text(sub.0, "DisplayIcon").unwrap_or_default(),
                    uninstall_string: text(sub.0, "UninstallString").unwrap_or_default(),
                    ..entry
                };
                if let Some(dir) = install_dir(&entry) {
                    dirs.push(dir);
                }
            }
        }
    }
    dirs
}

#[derive(Default)]
struct Entry {
    display_name: String,
    publisher: String,
    install_location: String,
    display_icon: String,
    uninstall_string: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        display_name: &str,
        publisher: &str,
        install_location: &str,
        display_icon: &str,
        uninstall_string: &str,
    ) -> Entry {
        Entry {
            display_name: display_name.into(),
            publisher: publisher.into(),
            install_location: install_location.into(),
            display_icon: display_icon.into(),
            uninstall_string: uninstall_string.into(),
        }
    }

    #[test]
    fn per_user_install_without_install_location_resolves_from_display_icon() {
        // 2027-01-01 本机实测的登记内容：InstallLocation 为空，目录只出现在图标与卸载命令里。
        let e = entry(
            "MiniMax Code 3.1.24",
            "MiniMax",
            "",
            r"D:\Program Files\MiniMax Code\uninstallerIcon.ico",
            r#""D:\Program Files\MiniMax Code\Uninstall MiniMax Code.exe" /currentuser"#,
        );
        assert_eq!(
            install_dir(&e),
            Some(PathBuf::from(r"D:\Program Files\MiniMax Code"))
        );
    }

    #[test]
    fn install_location_wins_and_icon_index_is_tolerated() {
        let e = entry(
            "MiniMax Code",
            "上海稀宇科技有限公司",
            r"E:\Tools\MiniMax Code\",
            r"E:\Other\app.exe,0",
            "",
        );
        assert_eq!(
            install_dir(&e),
            Some(PathBuf::from(r"E:\Tools\MiniMax Code\"))
        );
        let e = entry(
            "MiniMax Code 3.1.24",
            "MiniMax",
            "",
            r"D:\A\B\app.exe,0",
            "",
        );
        assert_eq!(install_dir(&e), Some(PathBuf::from(r"D:\A\B")));
    }

    #[test]
    fn unquoted_uninstall_command_drops_trailing_switch() {
        let e = entry(
            "MiniMax Code",
            "MiniMax",
            "",
            "",
            r"D:\X\Uninstall MiniMax Code.exe /allusers",
        );
        assert_eq!(install_dir(&e), Some(PathBuf::from(r"D:\X")));
        assert_eq!(
            uninstall_dir(r#""D:\X\U.exe" /S"#),
            Some(Path::new(r"D:\X"))
        );
    }

    #[test]
    fn foreign_publishers_names_and_relative_paths_are_rejected() {
        // 发布者不符、名称只是前缀相似、相对路径都不得成为候选。
        assert!(install_dir(&entry("MiniMax Code", "Other Ltd", r"D:\A", "", "")).is_none());
        assert!(install_dir(&entry("MiniMax Codepad", "MiniMax", r"D:\A", "", "")).is_none());
        assert!(install_dir(&entry("MiniMax", "MiniMax", r"D:\A", "", "")).is_none());
        assert!(install_dir(&entry("MiniMax Code", "MiniMax", r"relative\dir", "", "")).is_none());
        assert!(install_dir(&entry("MiniMax Code", "", r"D:\A", "", "")).is_none());
        assert!(install_dir(&entry("MiniMax Code", "MiniMax", "", "", "")).is_none());
    }
}
