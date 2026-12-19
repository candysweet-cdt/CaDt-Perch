//! 开机自启：在当前用户的「启动」文件夹放一个指向本程序的快捷方式（参数 `--tray`）。
//! 不写注册表、不装服务；程序被移动或改名后快捷方式会失效，界面据此提示重新开启。

use super::shortcut::{self, ShortcutError};
use std::path::{Path, PathBuf};

/// 以隐藏到托盘的方式启动时使用的参数。
pub(crate) const TRAY_ARG: &str = "--tray";
const LINK_NAME: &str = "CaDt-Perch.lnk";
const DESCRIPTION: &str = "CaDt · 栖木（启动后收进托盘）";

/// 开机自启的当前状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Status {
    /// 快捷方式存在且指向当前程序。
    pub enabled: bool,
    /// 快捷方式存在但指向别的程序：exe 被移动或改名过，需要重新开启。
    pub stale: bool,
}

/// 当前用户的「启动」文件夹；读不到环境变量时为 None。
pub(crate) fn startup_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").filter(|value| !value.is_empty())?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup"),
    )
}

fn link_path(dir: &Path) -> PathBuf {
    dir.join(LINK_NAME)
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

/// 判定快捷方式是否指向 `exe`；与 [`set_in`] 共用目录参数，便于用临时目录测试。
fn status_in(dir: &Path, exe: &Path) -> Result<Status, ShortcutError> {
    match shortcut::read_link(&link_path(dir))? {
        None => Ok(Status {
            enabled: false,
            stale: false,
        }),
        Some((target, _)) => Ok(Status {
            enabled: same_path(&target, exe),
            stale: !same_path(&target, exe),
        }),
    }
}

fn set_in(dir: &Path, exe: &Path, enabled: bool) -> Result<(), ShortcutError> {
    let path = link_path(dir);
    if !enabled {
        return shortcut::remove_link(&path);
    }
    std::fs::create_dir_all(dir).map_err(|_| ShortcutError::Io)?;
    let work_dir = exe.parent().unwrap_or(dir);
    shortcut::save_link(&path, exe, TRAY_ARG, work_dir, DESCRIPTION)
}

/// 读取当前的开机自启状态。
pub(crate) fn status() -> Result<Status, ShortcutError> {
    let Some(dir) = startup_dir() else {
        return Ok(Status {
            enabled: false,
            stale: false,
        });
    };
    status_in(
        &dir,
        &std::env::current_exe().map_err(|_| ShortcutError::Io)?,
    )
}

/// 打开或关闭开机自启。
pub(crate) fn set(enabled: bool) -> Result<(), ShortcutError> {
    let dir = startup_dir().ok_or(ShortcutError::Io)?;
    set_in(
        &dir,
        &std::env::current_exe().map_err(|_| ShortcutError::Io)?,
        enabled,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试只操作临时目录，不碰真实的「启动」文件夹。
    #[test]
    fn autostart_link_tracks_the_current_program() {
        let dir = std::env::temp_dir().join(format!("cadt-autostart-{}", std::process::id()));
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            status_in(&dir, &exe).unwrap(),
            Status {
                enabled: false,
                stale: false
            }
        );
        set_in(&dir, &exe, true).unwrap();
        assert_eq!(
            status_in(&dir, &exe).unwrap(),
            Status {
                enabled: true,
                stale: false
            }
        );
        // 程序被移动后：快捷方式还在，但不再指向当前程序。
        let moved = dir.join("moved").join("cadt-perch.exe");
        assert_eq!(
            status_in(&dir, &moved).unwrap(),
            Status {
                enabled: false,
                stale: true
            }
        );
        set_in(&dir, &exe, false).unwrap();
        assert_eq!(
            status_in(&dir, &exe).unwrap(),
            Status {
                enabled: false,
                stale: false
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
