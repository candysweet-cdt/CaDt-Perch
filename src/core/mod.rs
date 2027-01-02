//! 平台无关的公共能力：DPAPI 与原子写、进程控制、账号模型与适配器边界。
//! UI 不直接访问本模块；平台差异留在 `platforms/`。

// 当前阶段 core 先于适配器落地，公开接口暂由单元测试覆盖；workbuddy 接入后移除本行。
#![allow(dead_code)]

pub(crate) mod autostart;
pub(crate) mod backup;
pub mod clipboard;
pub mod clock;
pub mod cron;
pub mod crypto;
pub mod history;
pub mod http;
pub mod jobs;
pub(crate) mod lifecycle;
pub mod model;
pub mod platform;
pub mod process;
pub(crate) mod pulse;
pub mod schedule;
pub(crate) mod screen;
pub mod secret;
pub mod settings;
pub(crate) mod shortcut;
pub mod single_instance;
pub mod tray;
pub(crate) mod tray_badge;
pub mod update;
pub(crate) mod verified_image;
pub(crate) mod window_drag;

use std::{ffi::OsStr, os::windows::ffi::OsStrExt};

/// 转为以 NUL 结尾的宽字符串；内嵌 NUL 返回 None（Win32 会静默截断）。
pub(crate) fn wide_os(value: &OsStr) -> Option<Vec<u16>> {
    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return None;
    }
    units.push(0);
    Some(units)
}

/// 文本版宽字符串；内嵌 NUL 返回 None。
pub(crate) fn wide_str(value: &str) -> Option<Vec<u16>> {
    let mut units: Vec<u16> = value.encode_utf16().collect();
    if units.contains(&0) {
        return None;
    }
    units.push(0);
    Some(units)
}

#[cfg(test)]
pub(crate) fn test_junction(link: &std::path::Path, target: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-Command",
                "New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_TARGET -ErrorAction Stop | Out-Null"])
            .env("TEST_LINK", link)
            .env("TEST_TARGET", target)
            .creation_flags(0x08000000)
            .status().unwrap();
    assert!(status.success());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_helpers_terminate_and_reject_embedded_nul() {
        assert_eq!(
            wide_str("ok").unwrap(),
            [u16::from(b'o'), u16::from(b'k'), 0]
        );
        assert!(wide_str("a\0b").is_none());
        let path = wide_os(OsStr::new("路径")).unwrap();
        assert_eq!(path.last(), Some(&0));
        assert!(!path.contains(&0) || path[path.len() - 1] == 0);
        assert!(wide_os(OsStr::new("a\0b")).is_none());
    }
}
