//! Qoder 账号库：DPAPI 凭据快照、账号元数据、当前登录捕获、切号快照读取与解绑。
//! 凭据正文只在加密后落盘，错误与日志都不包含令牌。

use super::{paths::Locations, secure};
use crate::core::{
    crypto,
    model::{Account, Edition},
    platform::PlatformError,
    secret,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const KEEP_BACKUPS: usize = 3;
const META_MAX: u64 = 32 * 1024;
const AUTH_MAX: u64 = 1024 * 1024;
const SEALED_MAX: u64 = AUTH_MAX + 64 * 1024;
const MAX_LABEL_CHARS: usize = 80;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";
const LOCK_FILE: &str = "switch.lock";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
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

/// 已解析的桌面登录明文与稳定账号键。
#[derive(Clone, Debug)]
pub struct Identity {
    pub key: String,
    pub uid: String,
    pub value: Value,
}

/// uid 允许大小写字母、数字、`-`、`_`；其余字符用哈希派生键。
pub fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 128
        && !uid.chars().any(char::is_control)
        && !uid.chars().any(char::is_whitespace)
}

pub fn valid_key(key: &str) -> bool {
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

pub fn key_for(uid: &str) -> Result<String, PlatformError> {
    if valid_key(uid) {
        return Ok(uid.to_string());
    }
    let digest = crypto::sha256(uid.as_bytes())
        .map_err(|_| PlatformError::Message("无法生成账号标识。".into()))?;
    Ok(format!("identity-{}", crypto::hex_lower(&digest)))
}

pub fn uid_of(value: &Value) -> Option<String> {
    let uid = match &value["user"]["id"] {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    valid_uid(&uid).then_some(uid)
}

/// 登录是否完整：必须有合法 uid、字符串 token 与 user 对象。
pub fn identify(value: &Value) -> Result<Identity, PlatformError> {
    if !value.is_object() || !value["user"].is_object() {
        return Err(PlatformError::NotLoggedIn);
    }
    let uid = uid_of(value).ok_or_else(|| {
        PlatformError::Message("Qoder 登录信息里缺少账号标识，请在客户端重新登录。".into())
    })?;
    let token = value["token"]
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty());
    if token.is_none() {
        return Err(PlatformError::NotLoggedIn);
    }
    let key = key_for(&uid)?;
    Ok(Identity {
        key,
        uid,
        value: value.clone(),
    })
}

pub fn default_label(value: &Value) -> String {
    value["user"]["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.chars().count() <= MAX_LABEL_CHARS
                && !name.chars().any(char::is_control)
        })
        .unwrap_or("")
        .to_string()
}

pub fn value_detail(value: &Value) -> String {
    let user = &value["user"];
    if let Some(phone) = user["phone"]
        .as_str()
        .map(str::trim)
        .filter(|phone| !phone.is_empty())
    {
        let cleaned: String = phone
            .chars()
            .filter(|c| !c.is_whitespace() && !"-()".contains(*c))
            .collect();
        if !cleaned.is_empty()
            && cleaned
                .chars()
                .all(|c| c.is_ascii_digit() || c == '+' || c == '*')
        {
            // 原文（上游本身可能已脱敏）；是否打码由展示层按设置决定。
            return cleaned;
        }
    }
    if let Some(email) = user["email"]
        .as_str()
        .map(str::trim)
        .filter(|email| !email.is_empty())
    {
        return email.to_string();
    }
    String::new()
}

/// 快照过期时间（毫秒）。`expiresAt` 是 RFC3339 字符串；解析失败不判定过期。
pub fn expires_at_ms(value: &Value) -> Option<i64> {
    match &value["expiresAt"] {
        Value::String(text) => parse_rfc3339_ms(text),
        Value::Number(number) => number.as_i64(),
        _ => None,
    }
}

fn number(bytes: &[u8], start: usize, len: usize) -> Option<i64> {
    let slice = bytes.get(start..start + len)?;
    let mut value: i64 = 0;
    for &byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    Some(value)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 解析常见的 RFC3339 时间（`YYYY-MM-DDTHH:MM:SS(.fff)?(Z|±HH:MM)`）。
pub fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    let bytes = raw.trim().as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let year = number(bytes, 0, 4)?;
    let month = number(bytes, 5, 2)?;
    let day = number(bytes, 8, 2)?;
    if bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let hour = number(bytes, 11, 2)?;
    let minute = number(bytes, 14, 2)?;
    let second = number(bytes, 17, 2)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut index = 19;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
    }
    let zone = bytes.get(index)?;
    let offset_seconds = match zone {
        b'Z' | b'z' if index + 1 == bytes.len() => 0,
        b'+' | b'-' => {
            let sign = if *zone == b'-' { -1 } else { 1 };
            let rest = &bytes[index + 1..];
            let (zh, zm) = match rest.len() {
                5 if rest[2] == b':' => (number(rest, 0, 2)?, number(rest, 3, 2)?),
                4 => (number(rest, 0, 2)?, number(rest, 2, 2)?),
                _ => return None,
            };
            if zh > 23 || zm > 59 {
                return None;
            }
            sign * (zh * 3600 + zm * 60)
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    let unix = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_seconds)?;
    unix.checked_mul(1000)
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
            "Qoder 的本机登录状态文件异常，未写入。".into(),
        ));
    }
    fs::read(path).map(Some).map_err(|_| PlatformError::System)
}

fn write_managed(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    secret::write_with_backup(path, data, KEEP_BACKUPS)?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct AccountStore {
    locations: Locations,
    edition: Edition,
}

impl AccountStore {
    pub fn new(locations: Locations) -> Self {
        let edition = locations.edition();
        Self { locations, edition }
    }

    pub fn locations(&self) -> &Locations {
        &self.locations
    }

    pub fn auth_path(&self) -> PathBuf {
        self.locations.auth_file()
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.json"))
    }

    fn secret_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.dpapi"))
    }

    /// 同一时间只允许一个栖木实例操作 Qoder 登录目录。
    pub fn acquire_lock(&self) -> Result<fs::File, PlatformError> {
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
                    "另一栖木实例正在操作 Qoder，或无法锁定本机目录。请稍后重试。".into(),
                )
            })?;
        handle
            .lock()
            .map_err(|_| PlatformError::Message("无法锁定 Qoder 操作目录，请稍后重试。".into()))?;
        Ok(handle)
    }

    /// 读取当前客户端登录明文；文件不存在或为空返回 None。
    pub(super) fn read_live_value(&self) -> Result<Option<Value>, PlatformError> {
        let Some(bytes) = read_limited(&self.auth_path(), AUTH_MAX)? else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let key = secure::read_key(&self.locations.app_dir())?;
        let plain = secure::decrypt_auth(&bytes, &key)?;
        let value: Value = serde_json::from_slice(&plain).map_err(|_| {
            PlatformError::Message(
                "Qoder 的本机登录文件格式无法识别，请在客户端确认登录状态。".into(),
            )
        })?;
        if !value.is_object() {
            return Err(PlatformError::Message(
                "Qoder 的本机登录文件格式无法识别，请在客户端确认登录状态。".into(),
            ));
        }
        Ok(Some(value))
    }

    pub fn current_key(&self) -> Option<String> {
        let value = self.read_live_value().ok().flatten()?;
        identify(&value).ok().map(|identity| identity.key)
    }

    fn read_meta(&self, path: &Path) -> Result<AccountMeta, PlatformError> {
        let bytes = read_limited(path, META_MAX)?.ok_or(PlatformError::AccountNotFound)?;
        serde_json::from_slice(&bytes).map_err(|_| PlatformError::Message("账号索引损坏。".into()))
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
            .map_err(|_| PlatformError::Message("无法保存账号信息。".into()))?;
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
                return Err(PlatformError::Message("账号索引损坏。".into()));
            };
            if !valid_key(key) {
                return Err(PlatformError::Message("账号索引损坏。".into()));
            }
            let meta = self.read_meta(&path)?;
            if meta.key != key {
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

    pub fn saved_value(&self, key: &str) -> Result<Value, PlatformError> {
        let _meta = self.read_bound_meta(key)?;
        let sealed = read_limited(&self.secret_path(key), SEALED_MAX)?
            .ok_or(PlatformError::AccountNotFound)?;
        let raw = secret::unprotect(&sealed)?;
        let value: Value = serde_json::from_slice(&raw)
            .map_err(|_| PlatformError::Message("账号快照损坏，请重新导入。".into()))?;
        let identity = identify(&value)?;
        if identity.key != key {
            return Err(PlatformError::Message(
                "凭据与账号不匹配，请重新导入。".into(),
            ));
        }
        Ok(identity.value)
    }

    /// 从当前登录捕获快照（`rebind` 为 true 时允许重新绑定已解绑账号）。
    pub fn sync_current(&self, rebind: bool) -> Result<Option<String>, PlatformError> {
        let _guard = self.acquire_lock()?;
        self.sync_current_locked(rebind)
    }

    pub(super) fn sync_current_locked(
        &self,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let Some(value) = self.read_live_value()? else {
            return Ok(None);
        };
        let identity = identify(&value)?;
        self.save_snapshot_locked(&identity, rebind)
    }

    pub(super) fn save_snapshot_locked(
        &self,
        identity: &Identity,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        self.save_snapshot_with_label_locked(identity, rebind, None)
    }

    /// `imported_label`：账号文件带来的别名（纯空白视为没有）；没有时沿用已有别名或登录里的昵称。
    /// 快照内容没变时只按需更新别名，不重写凭据，避免无意义的备份轮转。
    fn save_snapshot_with_label_locked(
        &self,
        identity: &Identity,
        rebind: bool,
        imported_label: Option<&str>,
    ) -> Result<Option<String>, PlatformError> {
        let meta_path = self.meta_path(&identity.key);
        let existing = if meta_path.is_file() {
            self.read_meta(&meta_path).ok()
        } else {
            None
        };
        if let Some(meta) = &existing {
            if meta.key != identity.key {
                return Err(PlatformError::Message(
                    "本机账号索引与目标账号不一致，未覆盖。".into(),
                ));
            }
            if meta.unbound && !rebind {
                return Ok(None);
            }
        }
        let imported_label = imported_label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned);
        if let Some(meta) = &existing
            && !meta.unbound
            && let Ok(Some(sealed)) = read_limited(&self.secret_path(&identity.key), SEALED_MAX)
            && let Ok(raw) = secret::unprotect(&sealed)
            && let Ok(stored) = serde_json::from_slice::<Value>(&raw)
            && stored == identity.value
        {
            if let Some(label) = imported_label
                .as_deref()
                .filter(|label| *label != meta.label)
            {
                let mut meta = meta.clone();
                meta.label = label.to_owned();
                self.write_meta(&meta_path, &meta)?;
            }
            return Ok(Some(identity.key.clone()));
        }
        let label = imported_label
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|meta| meta.label.clone())
                    .filter(|label| !label.is_empty())
            })
            .unwrap_or_else(|| default_label(&identity.value));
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
        let raw = serde_json::to_vec(&identity.value)
            .map_err(|_| PlatformError::Message("无法保存账号快照。".into()))?;
        let sealed = secret::protect(&raw)?;
        write_managed(&self.secret_path(&identity.key), &sealed)?;
        write_managed(
            &meta_path,
            &serde_json::to_vec_pretty(&meta)
                .map_err(|_| PlatformError::Message("无法保存账号信息。".into()))?,
        )?;
        Ok(Some(identity.key.clone()))
    }

    pub fn entries(&self) -> Result<Vec<Account>, PlatformError> {
        let current = self.current_key();
        let metas = self.list_metas()?;
        let mut accounts = Vec::with_capacity(metas.len());
        for meta in metas {
            let value = self.saved_value(&meta.key).ok();
            let detail = value.as_ref().map(value_detail).unwrap_or_default();
            let label = if meta.label.is_empty() {
                value.as_ref().map(default_label).unwrap_or_default()
            } else {
                meta.label.clone()
            };
            accounts.push(Account {
                id: meta.key.clone(),
                label,
                detail,
                current: current.as_deref() == Some(meta.key.as_str()),
                last_started_at: meta.last_started_at.and_then(unix_to_time),
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            });
        }
        Ok(accounts)
    }

    pub fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        self.entries()
    }

    pub fn account_view(&self, key: &str) -> Result<Account, PlatformError> {
        self.entries()?
            .into_iter()
            .find(|account| account.id == key)
            .ok_or(PlatformError::AccountNotFound)
    }

    fn validate_label(label: &str) -> Result<(), PlatformError> {
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
            return Err(PlatformError::Message(LABEL_ERROR.into()));
        }
        Ok(())
    }

    pub fn rename(&self, key: &str, label: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let label = label.trim();
        Self::validate_label(label)?;
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
        meta.label = label.to_string();
        self.write_meta(&path, &meta)
    }

    pub fn unbind(&self, key: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let meta_path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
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
            .map_err(|_| PlatformError::Message("无法保存账号信息。".into()))?;
        secret::write_atomic(&meta_path, &bytes)?;
        Ok(())
    }

    pub fn mark_started(&self, key: &str) -> Result<(), PlatformError> {
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
        meta.last_started_at = Some(now_secs());
        self.write_meta(&path, &meta)
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }
}

mod transfer;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_parses_utc_and_offsets() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2027-01-14T20:49:16Z"),
            Some(1_799_959_756_000)
        );
        assert_eq!(
            parse_rfc3339_ms("2027-01-15T04:49:16+08:00"),
            Some(1_799_959_756_000)
        );
        assert!(parse_rfc3339_ms("2027-13-01T00:00:00Z").is_none());
        assert!(parse_rfc3339_ms("not-a-date").is_none());
    }

    #[test]
    fn identity_requires_uid_and_token() {
        let good = serde_json::json!({"token":"fixture","user":{"id":"u-1","name":"合成"}});
        let identity = identify(&good).unwrap();
        assert_eq!(identity.key, "u-1");
        assert_eq!(default_label(&good), "合成");
        assert_eq!(value_detail(&good), "");
        let missing = serde_json::json!({"user":{"id":"u-1"}});
        assert_eq!(identify(&missing).unwrap_err(), PlatformError::NotLoggedIn);
        let no_user = serde_json::json!({"token":"fixture"});
        assert!(identify(&no_user).is_err());
    }

    #[test]
    fn unusual_uid_hashes_into_safe_key() {
        let value = serde_json::json!({"token":"fixture","user":{"id":"a/b:c"}});
        let identity = identify(&value).unwrap();
        assert!(identity.key.starts_with("identity-"));
        assert!(valid_key(&identity.key));
    }

    #[test]
    fn detail_keeps_raw_phone_and_email() {
        let phone = serde_json::json!({"user":{"phone":"13812345678"}});
        assert_eq!(value_detail(&phone), "13812345678");
        let email = serde_json::json!({"user":{"email":"alice@example.com"}});
        assert_eq!(value_detail(&email), "alice@example.com");
    }
}
