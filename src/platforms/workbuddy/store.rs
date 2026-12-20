//! WorkBuddy 账号库：DPAPI 凭据快照、账号元数据、当前登录捕获、切号写回与解绑。
//! 凭据正文只在加密后落盘，错误与日志都不包含它。

use super::{
    identity::{identify, valid_key, valid_uid},
    paths::Locations,
    transaction,
};
use crate::core::{
    model::{Account, Edition},
    platform::PlatformError,
    secret,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const KEEP_BACKUPS: usize = 3;
const META_MAX: u64 = 32 * 1024;
const SEALED_MAX: u64 = transaction::AUTH_MAX + 64 * 1024;
const NONCE_MAX: u64 = 4096;
const MAX_LABEL_CHARS: usize = 80;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";

/// 已保存账号的元数据（凭据正文在 `.dpapi` 文件里）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
    /// 账号键，与文件名（去扩展名）一致。
    pub key: String,
    /// 凭据中的 `account.uid`。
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

/// 保存账号快照时如何处理该账号的设备 nonce。
#[derive(Clone, Copy)]
enum Nonce<'a> {
    /// 记住本机客户端当前登录使用的 `login-device-nonce`（本机捕获）。
    Live,
    /// 写入导入文件里该账号自己的 nonce；文件里没有时保持现有 nonce 文件不变。
    Saved(Option<&'a [u8]>),
}

/// 账号列表项：脱敏视图 + 仍需客户端运行时解密的字段（手机号/昵称）。
#[derive(Clone, Debug)]
pub struct AccountEntry {
    pub account: Account,
    pub phone_field: Option<Value>,
    pub name_field: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct AccountStore {
    locations: Locations,
    edition: Edition,
}

impl AccountStore {
    pub fn new(locations: Locations, edition: Edition) -> Self {
        Self { locations, edition }
    }

    pub fn locations(&self) -> &Locations {
        &self.locations
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    pub fn auth_path(&self) -> PathBuf {
        self.locations.auth(self.edition)
    }

    pub fn marker_path(&self) -> PathBuf {
        self.locations.marker(self.edition)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.locations.data_dir(self.edition)
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.json"))
    }

    fn secret_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.dpapi"))
    }

    fn nonce_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.nonce"))
    }

    /// 记住该账号登录时客户端使用的 `login-device-nonce`。
    /// 切号时若把它换成别的账号的 nonce，客户端会把恢复的令牌当成新设备并强制重新登录。
    fn remember_nonce(&self, key: &str) {
        let source = self.data_dir().join("login-device-nonce");
        let Ok(Some(nonce)) = transaction::read(&source, NONCE_MAX) else {
            return;
        };
        if nonce.is_empty() {
            return;
        }
        let path = self.nonce_path(key);
        if transaction::read(&path, NONCE_MAX)
            .ok()
            .flatten()
            .as_deref()
            == Some(nonce.as_slice())
        {
            return;
        }
        // 非敏感设备状态，保存失败不阻断账号捕获。
        let _ = write_managed(&path, &nonce);
    }

    fn read_managed(&self, path: &Path, limit: u64) -> Result<Option<Vec<u8>>, PlatformError> {
        if !transaction::checked_managed_entry(path)? {
            return Ok(None);
        }
        let bytes = fs::read(path).map_err(|_| PlatformError::System)?;
        if bytes.len() as u64 > limit {
            return Err(PlatformError::Message("本机状态文件过大；未写入。".into()));
        }
        Ok(Some(bytes))
    }

    /// 读取该账号保存的设备 nonce；没有保存过时返回 None（切号保持当前 nonce 不变）。
    pub(super) fn saved_nonce(&self, key: &str) -> Result<Option<Vec<u8>>, PlatformError> {
        if !valid_key(key) {
            return Ok(None);
        }
        Ok(self
            .read_managed(&self.nonce_path(key), NONCE_MAX)?
            .filter(|nonce| !nonce.is_empty()))
    }

    /// 当前登录是否有效对应的账号键；有登出标记或凭据不完整时为 None。
    pub fn current_key(&self) -> Option<String> {
        if self.marker_path().exists() {
            return None;
        }
        let raw = transaction::read(&self.auth_path(), transaction::AUTH_MAX).ok()??;
        identify(&raw, self.edition)
            .ok()
            .map(|identity| identity.key)
    }

    pub fn saved_value(&self, key: &str) -> Result<Value, PlatformError> {
        let raw = self.saved_raw(key)?;
        Ok(identify(&raw, self.edition)?.value)
    }

    /// Read only a bound snapshot and confirm it matches the index.
    pub fn saved_raw(&self, key: &str) -> Result<Vec<u8>, PlatformError> {
        self.read_bound_meta(key, &self.meta_path(key))?;
        let sealed = self
            .read_managed(&self.secret_path(key), SEALED_MAX)?
            .ok_or(PlatformError::AccountNotFound)?;
        let raw = secret::unprotect(&sealed)?;
        if identify(&raw, self.edition)?.key != key {
            return Err(PlatformError::Message(
                "凭据与账号不匹配，请重新导入。".into(),
            ));
        }
        Ok(raw)
    }

    /// 积分/签到应使用最新凭据：当前登录的账号直接读客户端凭据文件，其余用快照。
    pub fn credential(&self, key: &str) -> Result<Value, PlatformError> {
        self.read_bound_meta(key, &self.meta_path(key))?;
        if self.current_key().as_deref() == Some(key)
            && let Ok(Some(raw)) = transaction::read(&self.auth_path(), transaction::AUTH_MAX)
            && let Ok(identity) = identify(&raw, self.edition)
            && identity.key == key
        {
            return Ok(identity.value);
        }
        self.saved_value(key)
    }

    fn read_meta(&self, path: &Path) -> Result<AccountMeta, PlatformError> {
        let bytes = self
            .read_managed(path, META_MAX)?
            .ok_or(PlatformError::AccountNotFound)?;
        serde_json::from_slice(&bytes).map_err(|_| PlatformError::Message("账号索引损坏。".into()))
    }

    fn read_bound_meta(&self, key: &str, path: &Path) -> Result<AccountMeta, PlatformError> {
        if !valid_key(key) {
            return Err(PlatformError::Message("账号标识无效。".into()));
        }
        let meta = self
            .read_meta(path)
            .map_err(|_| PlatformError::AccountNotFound)?;
        if meta.key != key || !valid_uid(&meta.uid) || meta.unbound {
            return Err(PlatformError::AccountNotFound);
        }
        Ok(meta)
    }

    fn write_meta(&self, path: &Path, meta: &AccountMeta) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec_pretty(meta)
            .map_err(|_| PlatformError::Message("无法保存账号信息。".into()))?;
        write_managed(path, &bytes)?;
        Ok(())
    }

    /// 已绑定账号（不含已解绑的墓碑），按保存时间排序。
    pub fn list_metas(&self) -> Result<Vec<AccountMeta>, PlatformError> {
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
                return Err(PlatformError::Message("账号索引损坏。".into()));
            };
            if !valid_key(key) {
                return Err(PlatformError::Message("账号索引损坏。".into()));
            }
            let meta = self.read_meta(&path)?;
            if meta.key != key || !valid_uid(&meta.uid) {
                return Err(PlatformError::Message("账号索引损坏。".into()));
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

    /// 账号列表（脱敏视图 + 待解密的手机号/昵称字段）。
    pub fn entries(&self) -> Result<Vec<AccountEntry>, PlatformError> {
        let current = self.current_key();
        let metas = self.list_metas()?;
        let mut entries = Vec::with_capacity(metas.len());
        for meta in metas {
            let value = self.saved_value(&meta.key).ok();
            let detail = value.as_ref().map(value_detail).unwrap_or_default();
            let phone_field = value
                .as_ref()
                .filter(|_| detail.is_empty())
                .and_then(|value| encrypted_field(&value["account"]["phoneNumber"]));
            let name_field = value
                .as_ref()
                .filter(|_| meta.label.is_empty())
                .and_then(|value| encrypted_field(&value["account"]["nickname"]));
            entries.push(AccountEntry {
                account: Account {
                    id: meta.key.clone(),
                    label: meta.label.clone(),
                    detail,
                    current: current.as_deref() == Some(meta.key.as_str()),
                    last_started_at: meta.last_started_at.and_then(unix_to_time),
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                },
                phone_field,
                name_field,
            });
        }
        Ok(entries)
    }

    pub fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        Ok(self
            .entries()?
            .into_iter()
            .map(|entry| entry.account)
            .collect())
    }

    pub fn account_view(&self, key: &str) -> Result<Account, PlatformError> {
        self.entries()?
            .into_iter()
            .find(|entry| entry.account.id == key)
            .map(|entry| entry.account)
            .ok_or(PlatformError::AccountNotFound)
    }

    /// 捕获当前客户端登录（`rebind` 为 true 时允许把已解绑账号重新绑定）。
    /// 返回 Some(key) 表示当前登录有效（新保存、已是最新或已解绑被跳过时可能为 None）。
    pub fn sync_current(&self, rebind: bool) -> Result<Option<String>, PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let path = self.auth_path();
        let marker = super::paths::marker_for(&path);
        if transaction::checked_entry(&marker)? {
            return Ok(None);
        }
        let Some(raw) = transaction::read(&path, transaction::AUTH_MAX)? else {
            return Ok(None);
        };
        if path != self.auth_path() || transaction::checked_entry(&marker)? {
            return Ok(None);
        }
        self.save_snapshot(&raw, rebind)
    }

    /// Call with the per-edition lock held. No write at all for a tombstone unless explicitly rebound.
    pub(super) fn save_snapshot(
        &self,
        raw: &[u8],
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let identity = identify(raw, self.edition)?;
        let meta_path = self.meta_path(&identity.key);
        if transaction::checked_entry(&meta_path)? {
            let meta = self.read_meta(&meta_path)?;
            if meta.key != identity.key || !valid_uid(&meta.uid) {
                return Err(transaction::message(
                    "本机账号索引与目标账号不一致，未覆盖。",
                ));
            }
            if meta.unbound && !rebind {
                return Ok(None);
            }
            if !meta.unbound
                && let Some(sealed) =
                    self.read_managed(&self.secret_path(&identity.key), SEALED_MAX)?
                && secret::unprotect(&sealed).is_ok_and(|stored| stored == raw)
            {
                self.remember_nonce(&identity.key);
                return Ok(Some(identity.key));
            }
        }
        let key = self.capture(raw, None)?.key;
        Ok(Some(key))
    }

    fn capture(
        &self,
        raw: &[u8],
        alias: Option<&str>,
    ) -> Result<super::identity::Identity, PlatformError> {
        self.capture_with_nonce(raw, alias, Nonce::Live)
    }

    /// 保存账号快照时如何处理该账号的设备 nonce。
    /// 导入账号文件不能走 `remember_nonce`：那会把本机当前登录的 nonce 记到导入的账号上，
    /// 切换后客户端把恢复的令牌当成新设备并要求重新登录。导入必须写文件里该账号自己的 nonce。
    fn capture_with_nonce<'a>(
        &self,
        raw: &[u8],
        alias: Option<&str>,
        nonce: Nonce<'a>,
    ) -> Result<super::identity::Identity, PlatformError> {
        let identity = identify(raw, self.edition)?;
        let meta_path = self.meta_path(&identity.key);
        let existing = if meta_path.is_file() {
            self.read_meta(&meta_path).ok()
        } else {
            None
        };
        let alias = alias.map(str::trim).filter(|label| !label.is_empty());
        if let Some(label) = alias {
            validate_label(label)?;
        }
        let account = &identity.value["account"];
        let label = alias
            .map(str::to_string)
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|meta| meta.label.clone())
                    .filter(|label| !label.is_empty())
            })
            .or_else(|| {
                account["enterpriseName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                account["nickname"]
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && name.chars().count() <= MAX_LABEL_CHARS)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        if label.chars().count() > MAX_LABEL_CHARS {
            return Err(PlatformError::Message(LABEL_ERROR.into()));
        }
        let meta = AccountMeta {
            key: identity.key.clone(),
            uid: identity.uid.clone(),
            label,
            saved_at: now_secs(),
            last_started_at: existing.and_then(|meta| meta.last_started_at),
            unbound: false,
        };
        let sealed = secret::protect(raw)?;
        write_managed(&self.secret_path(&identity.key), &sealed)?;
        self.write_meta(&meta_path, &meta)?;
        match nonce {
            Nonce::Live => self.remember_nonce(&identity.key),
            Nonce::Saved(Some(bytes)) => {
                let path = self.nonce_path(&identity.key);
                if self.read_managed(&path, NONCE_MAX)?.as_deref() != Some(bytes) {
                    write_managed(&path, bytes)?;
                }
            }
            // 导出时就没有 nonce 的账号：切号时保持客户端当前的 nonce 不变（见 `saved_nonce`）。
            Nonce::Saved(None) => {}
        }
        Ok(identity)
    }

    pub fn rename(&self, key: &str, label: &str) -> Result<(), PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let label = label.trim();
        validate_label(label)?;
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key, &path)?;
        meta.label = label.to_string();
        self.write_meta(&path, &meta)
    }

    /// Forget only this account's exact Perch-owned paths. Ambiguous legacy auth
    /// rotations never carry an account identity. Don't open, scan or remove them.
    pub fn unbind(&self, key: &str) -> Result<(), PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key, &path)?;
        let primary = self.secret_path(key);
        let old_nonce = self.nonce_path(key);
        let old_archive = self
            .locations
            .backups_dir()
            .join(format!("{key}.dpapi.bak"));
        let mut owned = Vec::new();
        for base in [&primary, &old_nonce, &old_archive, &path] {
            for slot in 1..=KEEP_BACKUPS {
                owned.push(backup_slot(base, slot));
            }
        }
        owned.extend([old_nonce, old_archive, primary]);
        for candidate in &owned {
            transaction::checked_managed_entry(candidate)?;
        }
        // Do not create another backup while deleting. Saving the tombstone last keeps a
        // partial failure retryable; no claim of erasure until all known paths are gone.
        for candidate in &owned {
            transaction::remove_owned(candidate)?;
        }
        meta.unbound = true;
        meta.label.clear();
        meta.saved_at = 0;
        meta.last_started_at = None;
        let bytes = serde_json::to_vec_pretty(&meta).map_err(|_| PlatformError::System)?;
        secret::write_atomic(&path, &bytes)?;
        Ok(())
    }

    pub fn mark_started(&self, key: &str) -> Result<(), PlatformError> {
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key, &path)?;
        meta.last_started_at = Some(now_secs());
        self.write_meta(&path, &meta)
    }
}

fn backup_slot(path: &Path, slot: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{slot}.bak"));
    PathBuf::from(name)
}

fn write_managed(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    transaction::checked_managed_entry(path)?;
    for slot in 1..=KEEP_BACKUPS {
        transaction::checked_managed_entry(&backup_slot(path, slot))?;
    }
    secret::write_with_backup(path, data, KEEP_BACKUPS)?;
    Ok(())
}

fn validate_label(label: &str) -> Result<(), PlatformError> {
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
        return Err(PlatformError::Message(LABEL_ERROR.into()));
    }
    Ok(())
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

fn encrypted_field(value: &Value) -> Option<Value> {
    (value.get("$wbEncrypted").and_then(Value::as_i64) == Some(1)
        && value
            .get("envelope")
            .and_then(Value::as_str)
            .is_some_and(|envelope| !envelope.is_empty()))
    .then(|| value.clone())
}

/// 手机号样式的值才作为联系方式；非号码文本返回 None（不把昵称等当成号码裁剪）。
/// 返回去空白/连字符后的原文（上游本身可能已脱敏）；是否打码由展示层按设置决定。
pub fn phone_detail(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && !"-()".contains(*c))
        .collect();
    if cleaned.is_empty()
        || !cleaned
            .chars()
            .all(|c| c.is_ascii_digit() || c == '+' || c == '*')
    {
        return None;
    }
    Some(cleaned)
}

/// 从凭据快照里能直接读到的联系方式原文（手机号或邮箱）；展示层按脱敏设置处理。
pub fn value_detail(value: &Value) -> String {
    let account = &value["account"];
    if let Some(phone) = account["phoneNumber"].as_str().and_then(phone_detail) {
        return phone;
    }
    if let Some(email) = account["email"]
        .as_str()
        .map(str::trim)
        .filter(|email| !email.is_empty())
    {
        return email.to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests;
mod transfer;
