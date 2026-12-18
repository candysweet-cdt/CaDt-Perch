//! 本机反代设置：端口、本地 API Key、账号选择策略。整体用 DPAPI 保护保存在
//! `%USERPROFILE%\.cadt-perch\proxy\settings.dpapi`，密钥不回显到日志或错误。

use crate::core::{platform::PlatformError, secret};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const DEFAULT_PORT: u16 = 8787;
pub(crate) const STRATEGIES: [(&str, &str); 3] = [
    ("balanced", "平均"),
    ("sequential", "逐个"),
    ("priority", "优先级"),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Settings {
    pub port: u16,
    pub api_key: String,
    pub strategy: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            api_key: String::new(),
            strategy: "balanced".into(),
        }
    }
}

fn path(home: &Path) -> PathBuf {
    home.join(".cadt-perch")
        .join("proxy")
        .join("settings.dpapi")
}

fn valid_key(key: &str) -> bool {
    key.starts_with("sk-")
        && key.len() >= 20
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn normalize(mut settings: Settings) -> Result<Settings, PlatformError> {
    if settings.port == 0 {
        settings.port = DEFAULT_PORT;
    }
    if !valid_key(&settings.api_key) {
        settings.api_key = format!("sk-{}", secret::random_hex(24)?);
    }
    if !STRATEGIES.iter().any(|(key, _)| *key == settings.strategy) {
        settings.strategy = "balanced".into();
    }
    Ok(settings)
}

pub(crate) fn load_or_create(home: &Path) -> Result<Settings, PlatformError> {
    let path = path(home);
    if let Ok(raw) = fs::read(&path)
        && let Ok(plain) = secret::unprotect(&raw)
        && let Ok(settings) = serde_json::from_slice::<Settings>(&plain)
    {
        let normalized = normalize(settings)?;
        save(home, &normalized)?;
        return Ok(normalized);
    }
    let settings = normalize(Settings::default())?;
    save(home, &settings)?;
    Ok(settings)
}

pub(crate) fn save(home: &Path, settings: &Settings) -> Result<(), PlatformError> {
    let bytes = serde_json::to_vec(settings)
        .map_err(|_| PlatformError::Message("反代设置无法序列化。".into()))?;
    let protected = secret::protect(&bytes)?;
    secret::write_with_backup(&path(home), &protected, 2)
        .map_err(|_| PlatformError::Message("无法保存反代设置，请检查磁盘权限。".into()))
}

pub(crate) fn regenerate_key(settings: &mut Settings) -> Result<(), PlatformError> {
    settings.api_key = format!("sk-{}", secret::random_hex(24)?);
    Ok(())
}

pub(crate) fn strategy_label(strategy: &str) -> &'static str {
    STRATEGIES
        .iter()
        .find(|(key, _)| *key == strategy)
        .map(|(_, label)| *label)
        .unwrap_or("平均")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_key_once_and_reloads_from_dpapi() {
        let home = std::env::temp_dir().join(format!(
            "cadt-proxy-settings-{}",
            secret::random_hex(6).unwrap()
        ));
        let first = load_or_create(&home).unwrap();
        assert_eq!(first.port, DEFAULT_PORT);
        assert!(valid_key(&first.api_key));
        let second = load_or_create(&home).unwrap();
        assert_eq!(first.api_key, second.api_key);
        assert!(!first.api_key.is_empty());
        let _ = fs::remove_dir_all(&home);
    }
}
