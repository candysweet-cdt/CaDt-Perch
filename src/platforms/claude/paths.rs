//! Claude Code 本机路径：配置目录默认 `%USERPROFILE%\.claude`，可由 CLAUDE_CONFIG_DIR 覆盖。
//! 栖木自己的账号库位于 `%USERPROFILE%\.cadt-perch\claude-intl`。

use super::{ID, PlatformError};
use std::path::{Path, PathBuf};

pub(crate) fn home() -> Result<PathBuf, PlatformError> {
    std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or(PlatformError::System)
}

pub(crate) fn config_dir(home: &Path) -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                home.join(".claude")
            }
        }
        _ => home.join(".claude"),
    }
}

pub(crate) fn credentials_path(home: &Path) -> PathBuf {
    config_dir(home).join(".credentials.json")
}

pub(crate) fn settings_path(home: &Path) -> PathBuf {
    config_dir(home).join("settings.json")
}

pub(crate) fn store_root(home: &Path) -> PathBuf {
    home.join(".cadt-perch").join(ID.key())
}
