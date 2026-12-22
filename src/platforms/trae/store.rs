//! TRAE 账号库：DPAPI 凭据快照、账号索引、当前登录捕获、导出导入与解绑。
//! 凭据正文只在加密后落盘；错误与日志都不包含令牌或原始响应。

use super::{
    identity::{self, LiveAccount, LiveLookup},
    paths::Locations,
};
use crate::core::{
    crypto,
    model::{Account, AccountSource},
    platform::PlatformError,
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod transfer;

const KEEP_BACKUPS: usize = 3;
const META_MAX: u64 = 64 * 1024;
const SECRET_MAX: u64 = 32 * 1024 * 1024;
const CREDENTIAL_VERSION: u32 = 1;
const MAX_LABEL_CHARS: usize = 80;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";
const LOCK_FILE: &str = "store.lock";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct AccountMeta {
    pub key: String,
    pub uid: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub saved_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unbound: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 加密保存的凭据快照。不实现 `Debug`，避免令牌被打印。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Credentials {
    pub v: u32,
    pub uid: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// 桌面端 `storage.json` 的原始字节（base64），仅随加密快照保存。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_storage: Option<String>,
}

impl Credentials {
    fn from_live(live: &LiveAccount) -> Result<Self, PlatformError> {
        if !identity::valid_uid(&live.uid) || !identity::valid_token(&live.token) {
            return Err(PlatformError::NotLoggedIn);
        }
        Ok(Self {
            v: CREDENTIAL_VERSION,
            uid: live.uid.clone(),
            token: live.token.clone(),
            refresh_token: live.refresh_token.clone().filter(|text| {
                !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())
            }),
            device_id: live
                .device_id
                .clone()
                .filter(|id| identity::valid_device_id(id)),
            nickname: live.nickname.clone(),
            phone: live.phone.clone(),
            email: live.email.clone(),
            origin: Some(live.origin.tag().to_owned()),
            raw_storage: live.raw_storage.as_deref().map(crypto::base64_encode),
        })
    }

    fn validate(&self, expected_key: &str) -> bool {
        self.v == CREDENTIAL_VERSION
            && identity::valid_uid(&self.uid)
            && identity::valid_token(&self.token)
            && key_for(&self.uid).ok().as_deref() == Some(expected_key)
    }
}

/// uid 允许字母数字与 `-`、`_`；其余字符用哈希派生稳定键。
pub(super) fn valid_key(key: &str) -> bool {
    if let Some(digest) = key.strip_prefix("identity-") {
        return digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    }
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub(super) fn key_for(uid: &str) -> Result<String, PlatformError> {
    if valid_key(uid) {
        return Ok(uid.to_owned());
    }
    let digest = crypto::sha256(uid.as_bytes())
        .map_err(|_| PlatformError::Message("无法生成账号标识。".into()))?;
    Ok(format!("identity-{}", crypto::hex_lower(&digest)))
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

fn backup_slot(path: &Path, slot: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{slot}.bak"));
    PathBuf::from(name)
}

fn read_limited(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, PlatformError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PlatformError::System),
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(PlatformError::Message(
            "TRAE 的本机状态文件异常，未继续操作。".into(),
        ));
    }
    fs::read(path).map(Some).map_err(|_| PlatformError::System)
}

fn write_managed(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    secret::write_with_backup(path, data, KEEP_BACKUPS)?;
    Ok(())
}

fn snapshot_missing() -> PlatformError {
    PlatformError::Message("TRAE 账号登录快照缺失，请重新导入该账号或解绑。".into())
}

fn snapshot_broken() -> PlatformError {
    PlatformError::Message("TRAE 账号登录快照损坏，请重新导入该账号或解绑。".into())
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

#[derive(Clone, Debug)]
pub(super) struct AccountStore {
    locations: Locations,
}

impl AccountStore {
    pub(super) fn new(locations: Locations) -> Self {
        Self { locations }
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.json"))
    }

    fn secret_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.dpapi"))
    }

    /// 同一时间只允许一个栖木实例写入 TRAE 账号库。
    fn acquire_lock(&self) -> Result<fs::File, PlatformError> {
        fs::create_dir_all(&self.locations.state).map_err(|_| PlatformError::System)?;
        let lock = self.locations.state.join(LOCK_FILE);
        let handle = fs::OpenOptions::new()
            .share_mode(0)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(|_| {
                PlatformError::Message(
                    "另一栖木实例正在操作 TRAE，或无法锁定本机目录。请稍后重试。".into(),
                )
            })?;
        handle
            .lock()
            .map_err(|_| PlatformError::Message("无法锁定 TRAE 操作目录，请稍后重试。".into()))?;
        Ok(handle)
    }

    pub(super) fn login_files_present(&self) -> bool {
        self.locations
            .storage_candidates()
            .iter()
            .chain(self.locations.cli_auth_candidates().iter())
            .any(|path| path.is_file())
    }

    fn current_key(&self) -> Option<String> {
        match identity::live_lookup(&self.locations) {
            LiveLookup::Found(live) => key_for(&live.uid).ok(),
            LiveLookup::Unreadable | LiveLookup::Missing => None,
        }
    }

    fn read_meta(&self, path: &Path) -> Result<AccountMeta, PlatformError> {
        let bytes = read_limited(path, META_MAX)?.ok_or(PlatformError::AccountNotFound)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| PlatformError::Message("TRAE 账号索引损坏。".into()))
    }

    fn read_bound_meta(&self, key: &str) -> Result<AccountMeta, PlatformError> {
        if !valid_key(key) {
            return Err(PlatformError::AccountNotFound);
        }
        let meta = self
            .read_meta(&self.meta_path(key))
            .map_err(|_| PlatformError::AccountNotFound)?;
        if meta.key != key || meta.unbound {
            return Err(PlatformError::AccountNotFound);
        }
        Ok(meta)
    }

    fn write_meta(&self, path: &Path, meta: &AccountMeta) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec_pretty(meta)
            .map_err(|_| PlatformError::Message("无法保存 TRAE 账号信息。".into()))?;
        write_managed(path, &bytes)
    }

    fn list_metas(&self) -> Result<Vec<AccountMeta>, PlatformError> {
        let dir = self.locations.accounts_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(PlatformError::System),
        };
        let mut metas = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|stem| stem.to_str()) else {
                return Err(PlatformError::Message("TRAE 账号索引损坏。".into()));
            };
            if !valid_key(key) {
                return Err(PlatformError::Message("TRAE 账号索引损坏。".into()));
            }
            let meta = self.read_meta(&path)?;
            if meta.key != key {
                return Err(PlatformError::Message("TRAE 账号索引损坏。".into()));
            }
            if !meta.unbound {
                metas.push(meta);
            }
        }
        metas.sort_by(|left, right| {
            left.saved_at
                .cmp(&right.saved_at)
                .then_with(|| left.key.cmp(&right.key))
        });
        Ok(metas)
    }

    fn decode_credentials(&self, key: &str) -> Result<Credentials, PlatformError> {
        let bytes =
            read_limited(&self.secret_path(key), SECRET_MAX)?.ok_or_else(snapshot_missing)?;
        let raw = secret::unprotect(&bytes)?;
        let creds: Credentials = serde_json::from_slice(&raw).map_err(|_| snapshot_broken())?;
        if !creds.validate(key) {
            return Err(snapshot_broken());
        }
        Ok(creds)
    }

    pub(super) fn saved_credentials(&self, key: &str) -> Result<Credentials, PlatformError> {
        self.read_bound_meta(key)?;
        self.decode_credentials(key)
    }

    pub(super) fn saved_login(&self, key: &str) -> Result<(String, Option<String>), PlatformError> {
        let creds = self.saved_credentials(key)?;
        let device = creds
            .device_id
            .filter(|device| identity::valid_device_id(device));
        Ok((creds.token, device))
    }

    pub(super) fn ensure_bound(&self, key: &str) -> Result<(), PlatformError> {
        self.read_bound_meta(key).map(|_| ())
    }

    fn save_credentials_locked(
        &self,
        creds: &Credentials,
        imported_label: Option<&str>,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        if creds.v != CREDENTIAL_VERSION
            || !identity::valid_uid(&creds.uid)
            || !identity::valid_token(&creds.token)
        {
            return Err(PlatformError::NotLoggedIn);
        }
        let key = key_for(&creds.uid)?;
        if !creds.validate(&key) {
            return Err(PlatformError::NotLoggedIn);
        }
        let imported_label = imported_label
            .map(str::trim)
            .filter(|label| !label.is_empty());
        if let Some(label) = imported_label {
            validate_label(label)?;
        }
        let meta_path = self.meta_path(&key);
        let existing = if meta_path.is_file() {
            self.read_meta(&meta_path).ok()
        } else {
            None
        };
        if let Some(meta) = &existing {
            if meta.key != key {
                return Err(PlatformError::Message(
                    "本机账号索引与目标账号不一致，未覆盖。".into(),
                ));
            }
            if meta.unbound && !rebind {
                return Ok(None);
            }
        }
        let live_label = identity::safe_label(creds.nickname.as_deref());
        let label = imported_label
            .map(str::to_owned)
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|meta| meta.label.clone())
                    .filter(|label| !label.is_empty())
            })
            .unwrap_or(live_label);
        if let Some(meta) = &existing {
            let previous = self.decode_credentials(&key).ok();
            if previous.as_ref() == Some(creds) {
                if meta.label != label {
                    let mut updated = meta.clone();
                    updated.label = label;
                    self.write_meta(&meta_path, &updated)?;
                }
                return Ok(Some(key));
            }
        }
        let raw = serde_json::to_vec(creds)
            .map_err(|_| PlatformError::Message("无法保存 TRAE 账号快照。".into()))?;
        let sealed = secret::protect(&raw)?;
        write_managed(&self.secret_path(&key), &sealed)?;
        let meta = AccountMeta {
            key: key.clone(),
            uid: creds.uid.clone(),
            label,
            saved_at: now_secs(),
            last_started_at: existing.and_then(|meta| meta.last_started_at),
            unbound: false,
        };
        self.write_meta(&meta_path, &meta)?;
        Ok(Some(key))
    }

    /// 直接保存一份已读取的登录（测试与导入共用）。
    pub(super) fn save_live(
        &self,
        live: &LiveAccount,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let creds = Credentials::from_live(live)?;
        let _guard = self.acquire_lock()?;
        self.save_credentials_locked(&creds, None, rebind)
    }

    /// 把当前可读登录捕获为账号快照；不可读/不存在时返回 None，不编造账号。
    pub(super) fn sync_current(&self, rebind: bool) -> Result<Option<String>, PlatformError> {
        let LiveLookup::Found(live) = identity::live_lookup(&self.locations) else {
            return Ok(None);
        };
        let creds = Credentials::from_live(&live)?;
        let _guard = self.acquire_lock()?;
        self.save_credentials_locked(&creds, None, rebind)
    }

    pub(super) fn entries(&self) -> Result<Vec<Account>, PlatformError> {
        let current = self.current_key();
        let metas = self.list_metas()?;
        let mut accounts = Vec::with_capacity(metas.len());
        for meta in metas {
            let creds = self.decode_credentials(&meta.key).ok();
            let detail = creds
                .as_ref()
                .map(|creds| {
                    identity::masked_detail(
                        creds.email.as_deref(),
                        creds.phone.as_deref(),
                        &creds.uid,
                    )
                })
                .unwrap_or_default();
            let label = if meta.label.is_empty() {
                creds
                    .as_ref()
                    .map(|creds| identity::safe_label(creds.nickname.as_deref()))
                    .unwrap_or_default()
            } else {
                meta.label.clone()
            };
            let is_current = current.as_deref() == Some(meta.key.as_str());
            accounts.push(Account {
                id: meta.key,
                label,
                detail,
                current: is_current,
                last_started_at: meta.last_started_at.and_then(unix_to_time),
                source: AccountSource::Desktop,
                auth_platform: None,
            });
        }
        Ok(accounts)
    }

    pub(super) fn account_view(&self, key: &str) -> Result<Account, PlatformError> {
        self.entries()?
            .into_iter()
            .find(|account| account.id == key)
            .ok_or(PlatformError::AccountNotFound)
    }

    pub(super) fn rename(&self, key: &str, label: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let label = label.trim();
        validate_label(label)?;
        let mut meta = self.read_bound_meta(key)?;
        meta.label = label.to_owned();
        self.write_meta(&self.meta_path(key), &meta)
    }

    pub(super) fn unbind(&self, key: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let mut meta = self.read_bound_meta(key)?;
        let meta_path = self.meta_path(key);
        let primary = self.secret_path(key);
        let mut owned = vec![primary.clone(), meta_path.clone()];
        for base in [&primary, &meta_path] {
            for slot in 1..=KEEP_BACKUPS {
                owned.push(backup_slot(base, slot));
            }
        }
        for path in &owned {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(PlatformError::System),
            }
        }
        meta.unbound = true;
        meta.label.clear();
        meta.saved_at = 0;
        meta.last_started_at = None;
        let bytes = serde_json::to_vec_pretty(&meta)
            .map_err(|_| PlatformError::Message("无法保存 TRAE 账号信息。".into()))?;
        secret::write_atomic(&meta_path, &bytes)?;
        Ok(())
    }

    pub(super) fn export_accounts(&self) -> Result<String, PlatformError> {
        transfer::export(self)
    }

    pub(super) fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        transfer::import(self, payload)
    }
}
