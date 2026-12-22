//! 豆包工作账号库：首版预留账号记录，整体用 DPAPI 保护后落盘。
//! 不读取、不写入官方客户端 `User Data`；没有真实凭据导入时列表为空。

use super::paths::Locations;
use crate::core::{
    model::{Account, AccountSource},
    platform::PlatformError,
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const KEEP_BACKUPS: usize = 3;
const MAX_RECORD_BYTES: u64 = 256 * 1024;
const MAX_LABEL_CHARS: usize = 80;
const MAX_DETAIL_CHARS: usize = 256;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AccountRecord {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) detail: String,
    #[serde(default)]
    pub(crate) saved_at: u64,
    #[serde(default)]
    pub(crate) last_started_at: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct AccountStore {
    locations: Locations,
}

impl AccountStore {
    pub(crate) fn new(locations: Locations) -> Self {
        Self { locations }
    }

    pub(crate) fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let dir = self.locations.accounts_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(PlatformError::System),
        };
        let mut records = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| PlatformError::System)?;
            let path = entry.path();
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("dpapi"))
            {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                return Err(corrupt());
            };
            if !valid_id(id) {
                return Err(corrupt());
            }
            let record = read_record(&path)?;
            if record.id != id {
                return Err(corrupt());
            }
            records.push(record);
        }
        records.sort_by(|left, right| {
            left.saved_at
                .cmp(&right.saved_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(records.into_iter().map(to_account).collect())
    }

    /// 保存或更新一个预留账号记录；真实登录导入上线前仅由测试与后续版本使用。
    pub(crate) fn upsert(&self, mut record: AccountRecord) -> Result<(), PlatformError> {
        if !valid_id(&record.id) {
            return Err(PlatformError::Message("账号标识无效，未保存记录。".into()));
        }
        record.label = record.label.trim().to_string();
        if !record.label.is_empty() {
            validate_label(&record.label)?;
        }
        let detail: String = record
            .detail
            .chars()
            .filter(|ch| !ch.is_control())
            .take(MAX_DETAIL_CHARS)
            .collect();
        record.detail = detail.trim().to_string();
        if record.saved_at == 0 {
            record.saved_at = now_secs();
        }
        let path = self
            .locations
            .accounts_dir()
            .join(record_path_name(&record.id));
        write_record(&path, &record)
    }

    pub(crate) fn rename(&self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        let path = self.existing_path(account_id)?;
        let label = label.trim();
        validate_label(label)?;
        let mut record = read_record(&path)?;
        if record.id != account_id {
            return Err(corrupt());
        }
        record.label = label.to_string();
        write_record(&path, &record)
    }

    pub(crate) fn remove(&self, account_id: &str) -> Result<(), PlatformError> {
        let path = self.existing_path(account_id)?;
        remove_if_exists(&path)?;
        for slot in 1..=KEEP_BACKUPS {
            remove_if_exists(&backup_path(&path, slot))?;
        }
        Ok(())
    }

    fn existing_path(&self, account_id: &str) -> Result<PathBuf, PlatformError> {
        if !valid_id(account_id) {
            return Err(PlatformError::AccountNotFound);
        }
        let path = self
            .locations
            .accounts_dir()
            .join(record_path_name(account_id));
        if !path.is_file() {
            return Err(PlatformError::AccountNotFound);
        }
        Ok(path)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_label(label: &str) -> Result<(), PlatformError> {
    if label.is_empty()
        || label.chars().count() > MAX_LABEL_CHARS
        || label.chars().any(char::is_control)
    {
        return Err(PlatformError::Message(LABEL_ERROR.into()));
    }
    Ok(())
}

fn record_path_name(id: &str) -> String {
    format!("{id}.dpapi")
}

fn backup_path(path: &Path, slot: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{slot}.bak"));
    PathBuf::from(name)
}

fn write_record(path: &Path, record: &AccountRecord) -> Result<(), PlatformError> {
    let raw = serde_json::to_vec(record)
        .map_err(|_| PlatformError::Message("无法保存账号记录。".into()))?;
    let sealed = secret::protect(&raw)?;
    secret::write_with_backup(path, &sealed, KEEP_BACKUPS)?;
    Ok(())
}

fn read_record(path: &Path) -> Result<AccountRecord, PlatformError> {
    let meta = fs::symlink_metadata(path).map_err(|_| corrupt())?;
    if !meta.is_file() || meta.len() > MAX_RECORD_BYTES {
        return Err(corrupt());
    }
    let sealed = fs::read(path).map_err(|_| corrupt())?;
    let raw = secret::unprotect(&sealed).map_err(|_| corrupt())?;
    serde_json::from_slice(&raw).map_err(|_| corrupt())
}

fn remove_if_exists(path: &Path) -> Result<(), PlatformError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PlatformError::System),
    }
}

fn corrupt() -> PlatformError {
    PlatformError::Message("本地账号记录损坏或无法解密；请重新添加或移除该账号。".into())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn unix_to_time(secs: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

fn to_account(record: AccountRecord) -> Account {
    Account {
        id: record.id,
        label: record.label,
        detail: record.detail,
        current: false,
        last_started_at: record.last_started_at.and_then(unix_to_time),
        source: AccountSource::Desktop,
        auth_platform: None,
    }
}
