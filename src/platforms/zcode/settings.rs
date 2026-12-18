//! ZCode 活动领取设置：只保存自动领取开关与间隔，不含账号凭据。

use crate::core::{model::AutoClaimSettings, platform::PlatformError, secret};
use std::{
    fs,
    path::{Path, PathBuf},
};

const FILE_NAME: &str = "claim-settings.json";
const MAX_BYTES: u64 = 64 * 1024;
const KEEP_BACKUPS: usize = 2;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Stored {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_interval")]
    interval_minutes: u64,
}

fn default_interval() -> u64 {
    10
}

pub(super) struct ClaimSettings {
    path: PathBuf,
}

impl ClaimSettings {
    pub fn new(state: &Path) -> Self {
        Self {
            path: state.join(FILE_NAME),
        }
    }

    pub fn load(&self) -> AutoClaimSettings {
        let size = fs::metadata(&self.path).map(|meta| meta.len()).unwrap_or(0);
        if size == 0 || size > MAX_BYTES {
            return AutoClaimSettings::default();
        }
        let parsed = fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok());
        match parsed {
            Some(stored) => AutoClaimSettings {
                enabled: stored.enabled,
                interval_minutes: stored.interval_minutes,
            }
            .normalized(),
            None => AutoClaimSettings::default(),
        }
    }

    pub fn save(&self, settings: AutoClaimSettings) -> Result<(), PlatformError> {
        let settings = settings.normalized();
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|_| PlatformError::System)?;
        }
        let stored = Stored {
            enabled: settings.enabled,
            interval_minutes: settings.interval_minutes,
        };
        let mut bytes = serde_json::to_vec_pretty(&stored)
            .map_err(|_| PlatformError::Message("无法保存 ZCode 自动领取设置。".into()))?;
        bytes.push(b'\n');
        secret::write_with_backup(&self.path, &bytes, KEEP_BACKUPS)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::crypto;

    #[test]
    fn defaults_off_and_normalizes_interval() {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-settings-{}",
            crypto::hex_lower(&crypto::random_bytes(4).unwrap())
        ));
        fs::create_dir_all(&dir).unwrap();
        let settings = ClaimSettings::new(&dir);
        assert_eq!(settings.load(), AutoClaimSettings::default());
        settings
            .save(AutoClaimSettings {
                enabled: true,
                interval_minutes: 1,
            })
            .unwrap();
        let loaded = settings.load();
        assert!(loaded.enabled);
        assert_eq!(
            loaded.interval_minutes,
            AutoClaimSettings::MIN_INTERVAL_MINUTES
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
