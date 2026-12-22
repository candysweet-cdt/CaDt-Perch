//! 智谱清言账号库：元数据明文、令牌快照用 DPAPI 加密后落盘，覆盖前轮转备份。
//! 只保存栖木自己的快照，不改写清言客户端 Cookie 库；错误与日志不包含令牌原文。

use super::identity;
use crate::core::{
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

const KEEP_BACKUPS: usize = 3;
const META_MAX: u64 = 16 * 1024;
const SEALED_MAX: u64 = 256 * 1024;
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

/// 单个账号的加密快照内容；只在 DPAPI 保护后写入磁盘。
/// 手写 `Debug` 只输出长度，避免断言失败时打印令牌原文。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Credentials {
    pub uid: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub detail: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exp: Option<u64>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn masked(value: &str) -> String {
            if value.is_empty() {
                String::new()
            } else {
                format!("<{} chars>", value.chars().count())
            }
        }
        f.debug_struct("Credentials")
            .field("uid", &masked(&self.uid))
            .field("nickname", &masked(&self.nickname))
            .field("detail", &masked(&self.detail))
            .field("token", &masked(&self.token))
            .field("refresh_token", &self.refresh_token.as_deref().map(masked))
            .field("exp", &self.exp)
            .finish()
    }
}

#[cfg(test)]
mod tests;
mod transfer;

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

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    fs::read(path).ok()
}

fn write_managed(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    secret::write_with_backup(path, data, KEEP_BACKUPS)?;
    Ok(())
}

pub(super) fn default_label(nickname: &str) -> String {
    let trimmed = nickname.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_LABEL_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return String::new();
    }
    trimmed.to_owned()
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

pub(super) struct AccountStore {
    root: PathBuf,
    accounts_dir: PathBuf,
}

impl AccountStore {
    pub fn new(root: PathBuf) -> Self {
        let accounts_dir = root.join("accounts");
        Self { root, accounts_dir }
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.accounts_dir.join(format!("{key}.json"))
    }

    fn secret_path(&self, key: &str) -> PathBuf {
        self.accounts_dir.join(format!("{key}.dpapi"))
    }

    /// 同一时间只允许一个栖木实例写入智谱清言账号库。
    fn acquire_lock(&self) -> Result<fs::File, PlatformError> {
        fs::create_dir_all(&self.root).map_err(|_| PlatformError::System)?;
        let lock = self.root.join(LOCK_FILE);
        let handle = fs::OpenOptions::new()
            .share_mode(0)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(|_| {
                PlatformError::Message(
                    "另一栖木实例正在操作智谱清言账号库，或无法锁定目录。请稍后重试。".into(),
                )
            })?;
        handle
            .lock()
            .map_err(|_| PlatformError::Message("无法锁定智谱清言账号库，请稍后重试。".into()))?;
        Ok(handle)
    }

    fn read_meta(&self, path: &Path) -> Option<AccountMeta> {
        let bytes = read_limited(path, META_MAX)?;
        serde_json::from_slice(&bytes).ok()
    }

    fn read_bound_meta(&self, key: &str) -> Result<AccountMeta, PlatformError> {
        let valid_key = !key.is_empty()
            && key.len() <= 128
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if !valid_key {
            return Err(PlatformError::AccountNotFound);
        }
        let meta = self
            .read_meta(&self.meta_path(key))
            .ok_or(PlatformError::AccountNotFound)?;
        if meta.key != key || meta.uid.is_empty() || meta.unbound {
            return Err(PlatformError::AccountNotFound);
        }
        Ok(meta)
    }

    fn write_meta(&self, meta: &AccountMeta) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec_pretty(meta)
            .map_err(|_| PlatformError::Message("无法保存智谱清言账号信息。".into()))?;
        write_managed(&self.meta_path(&meta.key), &bytes)
    }

    fn list_metas(&self) -> Vec<AccountMeta> {
        let entries = match fs::read_dir(&self.accounts_dir) {
            Ok(entries) => entries,
            Err(_) => return Vec::new(),
        };
        let mut metas = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Some(meta) = self.read_meta(&path) else {
                continue;
            };
            if meta.key == key && !meta.unbound && !meta.uid.is_empty() {
                metas.push(meta);
            }
        }
        metas.sort_by(|left, right| {
            left.saved_at
                .cmp(&right.saved_at)
                .then_with(|| left.key.cmp(&right.key))
        });
        metas
    }

    pub fn snapshot(&self, key: &str) -> Result<Credentials, PlatformError> {
        let meta = self.read_bound_meta(key)?;
        let sealed = read_limited(&self.secret_path(key), SEALED_MAX)
            .ok_or_else(|| PlatformError::Message("账号快照缺失，请重新导入当前账号。".into()))?;
        let raw = secret::unprotect(&sealed)?;
        let credentials: Credentials = serde_json::from_slice(&raw)
            .map_err(|_| PlatformError::Message("账号快照损坏，请重新导入当前账号。".into()))?;
        if credentials.uid != meta.uid
            || identity::key_for(&credentials.uid).ok().as_deref() != Some(key)
            || credentials.token.trim().is_empty()
        {
            return Err(PlatformError::Message(
                "账号快照与索引不一致，请重新导入当前账号。".into(),
            ));
        }
        Ok(credentials)
    }

    /// 直接比较已加密快照的明文是否一致；不依赖元数据文件是否存在。
    fn sealed_snapshot_unchanged(&self, key: &str, credentials: &Credentials) -> bool {
        let Some(sealed) = read_limited(&self.secret_path(key), SEALED_MAX) else {
            return false;
        };
        let Ok(raw) = secret::unprotect(&sealed) else {
            return false;
        };
        serde_json::from_slice::<Credentials>(&raw).is_ok_and(|stored| stored == *credentials)
    }

    fn save_credentials_locked(
        &self,
        credentials: &Credentials,
        label: Option<&str>,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let key = identity::key_for(&credentials.uid)?;
        if credentials.token.trim().is_empty() || credentials.uid.is_empty() {
            return Ok(None);
        }
        let meta_path = self.meta_path(&key);
        let existing = self.read_meta(&meta_path);
        if let Some(meta) = &existing {
            if meta.key != key || meta.uid != credentials.uid {
                return Err(PlatformError::Message(
                    "账号索引与当前凭据不一致，未覆盖。".into(),
                ));
            }
            if meta.unbound && !rebind {
                return Ok(None);
            }
        }
        let imported_label = label
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if let Some(label) = &imported_label {
            validate_label(label)?;
        }
        if self.sealed_snapshot_unchanged(&key, credentials) {
            // 快照未变：元数据完整时只按需更新别名；元数据缺失/损坏/已解绑时按键重建。
            if let Some(meta) = existing
                .as_ref()
                .filter(|meta| meta.key == key && meta.uid == credentials.uid && !meta.unbound)
            {
                if let Some(label) = imported_label
                    && meta.label != label
                {
                    let mut updated = meta.clone();
                    updated.label = label;
                    self.write_meta(&updated)?;
                }
                return Ok(Some(key));
            }
            let label = imported_label
                .or_else(|| {
                    existing
                        .as_ref()
                        .filter(|meta| !meta.unbound)
                        .map(|meta| meta.label.trim().to_owned())
                        .filter(|value| !value.is_empty())
                })
                .unwrap_or_else(|| default_label(&credentials.nickname));
            let meta = AccountMeta {
                key: key.clone(),
                uid: credentials.uid.clone(),
                label,
                saved_at: now_secs(),
                last_started_at: existing.and_then(|meta| meta.last_started_at),
                unbound: false,
            };
            self.write_meta(&meta)?;
            return Ok(Some(key));
        }
        let raw = serde_json::to_vec(credentials)
            .map_err(|_| PlatformError::Message("无法保存智谱清言账号快照。".into()))?;
        let sealed = secret::protect(&raw)?;
        write_managed(&self.secret_path(&key), &sealed)?;
        let label = imported_label
            .or_else(|| {
                existing
                    .as_ref()
                    .filter(|meta| !meta.unbound)
                    .map(|meta| meta.label.trim().to_owned())
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| default_label(&credentials.nickname));
        let meta = AccountMeta {
            key: key.clone(),
            uid: credentials.uid.clone(),
            label,
            saved_at: now_secs(),
            last_started_at: existing.and_then(|meta| meta.last_started_at),
            unbound: false,
        };
        self.write_meta(&meta)?;
        Ok(Some(key))
    }

    pub fn save_credentials(
        &self,
        credentials: &Credentials,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let _guard = self.acquire_lock()?;
        self.save_credentials_locked(credentials, None, rebind)
    }

    fn account_from(
        &self,
        meta: &AccountMeta,
        credentials: Option<&Credentials>,
        live_uid: Option<&str>,
    ) -> Account {
        let fallback = credentials
            .map(|creds| default_label(&creds.nickname))
            .unwrap_or_default();
        let label = if meta.label.trim().is_empty() {
            fallback
        } else {
            meta.label.clone()
        };
        Account {
            id: meta.key.clone(),
            label,
            detail: credentials
                .map(|creds| creds.detail.clone())
                .unwrap_or_default(),
            current: live_uid.is_some_and(|uid| uid == meta.uid),
            last_started_at: meta.last_started_at.and_then(unix_to_time),
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    /// 列表永远不因单个损坏文件或本机登录读取失败而报错。
    pub fn accounts(&self, live_uid: Option<&str>) -> Vec<Account> {
        self.list_metas()
            .iter()
            .map(|meta| {
                let credentials = self.snapshot(&meta.key).ok();
                self.account_from(meta, credentials.as_ref(), live_uid)
            })
            .collect()
    }

    pub fn account_view(
        &self,
        key: &str,
        live_uid: Option<&str>,
    ) -> Result<Account, PlatformError> {
        let meta = self.read_bound_meta(key)?;
        let credentials = self.snapshot(key)?;
        Ok(self.account_from(&meta, Some(&credentials), live_uid))
    }

    pub fn rename(&self, key: &str, label: &str) -> Result<(), PlatformError> {
        let label = label.trim();
        validate_label(label)?;
        let _guard = self.acquire_lock()?;
        let mut meta = self.read_bound_meta(key)?;
        meta.label = label.to_owned();
        self.write_meta(&meta)
    }

    pub fn unbind(&self, key: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let mut meta = self.read_bound_meta(key)?;
        let secret_path = self.secret_path(key);
        let meta_path = self.meta_path(key);
        let mut owned = vec![secret_path.clone(), meta_path.clone()];
        for base in [&secret_path, &meta_path] {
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
            .map_err(|_| PlatformError::Message("无法保存智谱清言账号信息。".into()))?;
        secret::write_atomic(&meta_path, &bytes)?;
        Ok(())
    }
}
