//! ZCode 账号库：DPAPI 凭据快照（含旧版 config 与每账号设备号）、当前登录捕获与切号写回。
//! 凭据正文按原样保存（可能是 `enc:v1` / `enc:v2:os` 信封），密钥与当前凭据文件路径绑定，不随切换变化。

use super::{
    cipher::{self, CredCipher},
    paths::Locations,
};
use crate::core::{
    crypto,
    model::{Account, AuthPlatform},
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

#[cfg(test)]
use std::collections::BTreeMap;

mod roots;
mod transfer;

const KEEP_BACKUPS: usize = 3;
const META_MAX: u64 = 32 * 1024;
const CRED_MAX: u64 = 4 * 1024 * 1024;
const SEALED_MAX: u64 = CRED_MAX + 512 * 1024;
const ARMS_MAX: u64 = 1024 * 1024;
const SETTING_MAX: u64 = 2 * 1024 * 1024;
const ARMS_DEFAULT_FILE: &str = "ZGVmYXVsdA.json";
const ARMS_UID_ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
const LOCK_FILE: &str = "switch.lock";
const MAX_LABEL_CHARS: usize = 80;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
    pub key: String,
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub saved_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unbound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_arms_uid: Option<String>,
    #[serde(default)]
    pub source_hash: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 一个账号的托管快照：完整 credentials.json 对象 + 旧版才有的 config.json。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub credentials: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// 目标账号所属的登录入口家族：Z.ai 用 `zai`；BigModel 与 Z.ai 中国站用 `bigmodel`。
fn target_family_domain(credentials: &Value, cipher: &CredCipher) -> Option<&'static str> {
    let provider = credentials
        .as_object()?
        .get("oauth:active_provider")
        .and_then(Value::as_str)
        .and_then(|raw| cipher.decrypt(raw))?;
    AuthPlatform::from_provider(&provider).map(AuthPlatform::family_domain)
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
            "ZCode 的本机状态文件异常，未写入。".into(),
        ));
    }
    fs::read(path).map(Some).map_err(|_| PlatformError::System)
}

fn pretty_json(value: &Value) -> Result<Vec<u8>, PlatformError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|_| PlatformError::Message("无法保存账号状态。".into()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_managed(path: &Path, data: &[u8]) -> Result<(), PlatformError> {
    secret::write_with_backup(path, data, KEEP_BACKUPS)?;
    Ok(())
}

/// 凭据是否足以视为“已登录”。
pub fn is_logged_in(credentials: &Value) -> bool {
    let Some(object) = credentials.as_object() else {
        return false;
    };
    let non_empty = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    non_empty(object.get("zcodejwttoken"))
        || object
            .iter()
            .any(|(key, value)| key.ends_with(":access_token") && non_empty(Some(value)))
}

pub fn canonical_hash(value: &Value) -> Result<String, PlatformError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| PlatformError::Message("无法识别 ZCode 登录状态。".into()))?;
    let digest = crypto::sha256(&bytes)
        .map_err(|_| PlatformError::Message("无法识别 ZCode 登录状态。".into()))?;
    Ok(crypto::hex_lower(&digest))
}

pub(super) fn new_uuid_v4() -> Result<String, PlatformError> {
    let mut bytes: [u8; 16] = crypto::random_bytes(16)
        .map_err(|_| PlatformError::Message("无法生成设备标识。".into()))?
        .try_into()
        .map_err(|_| PlatformError::Message("无法生成设备标识。".into()))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = crypto::hex_lower(&bytes);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn new_arms_uid() -> Result<String, PlatformError> {
    let bytes = crypto::random_bytes(16)
        .map_err(|_| PlatformError::Message("无法生成设备标识。".into()))?;
    let suffix: String = bytes
        .iter()
        .map(|byte| ARMS_UID_ALPHABET[*byte as usize % ARMS_UID_ALPHABET.len()] as char)
        .collect();
    Ok(format!("uid_{suffix}"))
}

#[derive(Clone, Debug)]
pub struct AccountStore {
    locations: Locations,
    /// 测试夹具注入的系统密钥表（键为凭据文件路径），代替读写 Windows 凭据管理器。
    #[cfg(test)]
    os_keys: Option<BTreeMap<String, Option<[u8; 32]>>>,
}

impl AccountStore {
    pub fn new(locations: Locations) -> Self {
        Self {
            locations,
            #[cfg(test)]
            os_keys: None,
        }
    }

    pub fn locations(&self) -> &Locations {
        &self.locations
    }

    pub(super) fn cipher(&self) -> CredCipher {
        self.cred_cipher(self.locations.credentials())
    }

    /// 按凭据文件路径取解密器：系统密钥与路径绑定，换过数据根目录的旧快照要按它
    /// 当初的路径取密钥。测试夹具注入的密钥表代替读取 Windows 凭据管理器。
    fn cred_cipher(&self, credentials_path: PathBuf) -> CredCipher {
        #[cfg(test)]
        if self.os_keys.is_some() {
            let key = self.os_key(&credentials_path);
            return CredCipher::for_test(credentials_path, self.locations.home.clone(), key, None);
        }
        CredCipher::new(credentials_path, self.locations.home.clone())
    }

    fn os_key(&self, credentials_path: &Path) -> Option<[u8; 32]> {
        #[cfg(test)]
        if let Some(keys) = &self.os_keys {
            let text = credentials_path.to_string_lossy();
            return keys.get(&*text).copied().flatten();
        }
        cipher::read_os_key(credentials_path)
    }

    /// 只读取得该账号已知设备号；未知时回落当前 live 设备号。不写文件。
    pub(super) fn known_device_mid(&self, key: &str) -> Option<String> {
        self.read_bound_meta(key)
            .ok()
            .and_then(|meta| meta.device_mid)
            .map(|mid| mid.trim().to_string())
            .filter(|mid| !mid.is_empty())
            .or_else(|| self.live_device_mid())
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.json"))
    }

    fn secret_path(&self, key: &str) -> PathBuf {
        self.locations.accounts_dir().join(format!("{key}.dpapi"))
    }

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
                    "另一栖木实例正在操作 ZCode，或无法锁定本机目录。请稍后重试。".into(),
                )
            })?;
        handle
            .lock()
            .map_err(|_| PlatformError::Message("无法锁定 ZCode 操作目录，请稍后重试。".into()))?;
        // 持锁期间记下当前数据根目录：日后客户端换目录时，靠它找回旧快照的密钥。
        self.note_data_root();
        Ok(handle)
    }

    fn read_credentials(&self) -> Result<Option<Value>, PlatformError> {
        let Some(bytes) = read_limited(&self.locations.credentials(), CRED_MAX)? else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
            PlatformError::Message("ZCode 的凭据文件格式无法识别，请在客户端确认登录状态。".into())
        })?;
        if !value.is_object() {
            return Err(PlatformError::Message(
                "ZCode 的凭据文件格式无法识别，请在客户端确认登录状态。".into(),
            ));
        }
        Ok(Some(value))
    }

    fn read_optional_json(path: &Path, limit: u64) -> Option<Value> {
        let bytes = read_limited(path, limit).ok()??;
        serde_json::from_slice::<Value>(&bytes).ok()
    }

    fn live_device_mid(&self) -> Option<String> {
        Self::read_optional_json(&self.locations.telemetry(), META_MAX)?
            .get("deviceMid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|mid| !mid.is_empty())
            .map(str::to_string)
    }

    fn read_json_limited(path: &Path, limit: u64) -> Option<Value> {
        let bytes = read_limited(path, limit).ok()??;
        serde_json::from_slice::<Value>(&bytes).ok()
    }

    fn arms_json_files(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort_by_key(|path| {
            !path
                .file_name()
                .is_some_and(|name| name == ARMS_DEFAULT_FILE)
        });
        files
    }

    /// 读取客户端当前 ARMS 身份（`_arms_uid`），用于首次捕获或核验写回。
    fn live_arms_uid(&self) -> Option<String> {
        for dir in self.locations.arms_store_dirs() {
            for path in Self::arms_json_files(&dir) {
                if let Some(uid) = Self::read_json_limited(&path, ARMS_MAX).and_then(|value| {
                    value
                        .get("_arms_uid")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|uid| !uid.is_empty())
                        .map(str::to_string)
                }) {
                    return Some(uid);
                }
            }
        }
        None
    }

    fn arms_store_targets(&self) -> Vec<PathBuf> {
        let mut targets = Vec::new();
        for dir in self.locations.arms_store_dirs() {
            let mut files = Self::arms_json_files(&dir);
            if files.is_empty() {
                files.push(dir.join(ARMS_DEFAULT_FILE));
            }
            targets.extend(files);
        }
        targets
    }

    fn arms_uid_taken(&self, uid: &str, except_key: &str) -> bool {
        self.list_metas().is_ok_and(|metas| {
            metas
                .iter()
                .any(|meta| meta.key != except_key && meta.virtual_arms_uid.as_deref() == Some(uid))
        })
    }

    fn choose_arms_uid(&self, key: &str, existing: Option<&str>) -> Result<String, PlatformError> {
        if let Some(uid) = existing.map(str::trim).filter(|uid| !uid.is_empty()) {
            return Ok(uid.to_string());
        }
        if let Some(uid) = self.live_arms_uid()
            && !self.arms_uid_taken(&uid, key)
        {
            return Ok(uid);
        }
        new_arms_uid()
    }

    fn arms_uid_for(&self, key: &str) -> Result<String, PlatformError> {
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
        if let Some(uid) = meta
            .virtual_arms_uid
            .as_deref()
            .map(str::trim)
            .filter(|uid| !uid.is_empty())
        {
            return Ok(uid.to_string());
        }
        let uid = self.choose_arms_uid(key, None)?;
        meta.virtual_arms_uid = Some(uid.clone());
        self.write_meta(&path, &meta)?;
        Ok(uid)
    }

    fn write_live_arms_uid(&self, uid: &str) -> Result<(), PlatformError> {
        let targets = self.arms_store_targets();
        if targets.is_empty() {
            return Ok(());
        }
        for path in targets {
            let existing = read_limited(&path, ARMS_MAX)?;
            let mut value = match existing {
                Some(bytes) if !bytes.is_empty() => serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .filter(Value::is_object)
                    .ok_or_else(|| {
                        PlatformError::Message("ZCode 的设备状态文件格式无法识别，未切换。".into())
                    })?,
                _ => Value::Object(serde_json::Map::new()),
            };
            let already = value.get("_arms_uid").and_then(Value::as_str) == Some(uid)
                && value.get("_arms_session").is_none();
            if already && path.is_file() {
                continue;
            }
            let Some(object) = value.as_object_mut() else {
                return Err(PlatformError::Message(
                    "ZCode 的设备状态文件格式无法识别，未切换。".into(),
                ));
            };
            object.insert("_arms_uid".into(), Value::String(uid.to_string()));
            object.remove("_arms_session");
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|_| PlatformError::System)?;
            }
            let mut bytes = serde_json::to_vec_pretty(&value)
                .map_err(|_| PlatformError::Message("无法保存设备状态。".into()))?;
            bytes.push(b'\n');
            write_managed(&path, &bytes)?;
        }
        Ok(())
    }

    fn snapshot_arms_targets(&self) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        self.arms_store_targets()
            .into_iter()
            .map(|path| {
                let bytes = read_limited(&path, ARMS_MAX).ok().flatten();
                (path, bytes)
            })
            .collect()
    }

    fn read_meta(&self, path: &Path) -> Result<AccountMeta, PlatformError> {
        let bytes = read_limited(path, META_MAX)?.ok_or(PlatformError::AccountNotFound)?;
        serde_json::from_slice(&bytes).map_err(|_| PlatformError::Message("账号索引损坏。".into()))
    }

    fn read_bound_meta(&self, key: &str) -> Result<AccountMeta, PlatformError> {
        if !cipher::valid_key(key) {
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
        write_managed(path, &pretty_json_compact(meta)?)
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
            if !cipher::valid_key(key) {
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

    fn identity_key_and_hash(
        &self,
        credentials: &Value,
    ) -> Result<(Option<cipher::Identity>, String), PlatformError> {
        let cipher = self.cipher();
        let identity = cipher::identify(credentials, &cipher);
        let hash = canonical_hash(credentials)?;
        Ok((identity, hash))
    }

    fn key_for_hash(hash: &str) -> String {
        format!("cred-{}", &hash[..32.min(hash.len())])
    }

    fn device_mid_taken(&self, mid: &str, except_key: &str) -> bool {
        self.list_metas().is_ok_and(|metas| {
            metas
                .iter()
                .any(|meta| meta.key != except_key && meta.device_mid.as_deref() == Some(mid))
        })
    }

    fn choose_device_mid(
        &self,
        key: &str,
        existing: Option<&str>,
    ) -> Result<String, PlatformError> {
        if let Some(mid) = existing.map(str::trim).filter(|mid| !mid.is_empty()) {
            return Ok(mid.to_string());
        }
        if let Some(mid) = self.live_device_mid()
            && !self.device_mid_taken(&mid, key)
        {
            return Ok(mid);
        }
        new_uuid_v4()
    }

    pub(super) fn device_mid_for(&self, key: &str) -> Result<String, PlatformError> {
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
        if let Some(mid) = meta
            .device_mid
            .as_deref()
            .map(str::trim)
            .filter(|mid| !mid.is_empty())
        {
            return Ok(mid.to_string());
        }
        let mid = self.choose_device_mid(key, None)?;
        meta.device_mid = Some(mid.clone());
        self.write_meta(&path, &meta)?;
        Ok(mid)
    }

    #[cfg(test)]
    pub(super) fn test_meta(&self, key: &str) -> Option<AccountMeta> {
        self.read_bound_meta(key).ok()
    }

    pub fn current_key(&self) -> Option<String> {
        let credentials = self.read_credentials().ok().flatten()?;
        let (identity, hash) = self.identity_key_and_hash(&credentials).ok()?;
        if let Some(identity) = identity {
            return Some(identity.key);
        }
        self.list_metas()
            .ok()?
            .into_iter()
            .find(|meta| meta.source_hash == hash && meta.uid.is_empty())
            .map(|meta| meta.key)
    }

    /// 从当前凭据捕获快照（`rebind` 为 true 时允许重新绑定已解绑账号）。
    pub fn sync_current(&self, rebind: bool) -> Result<Option<String>, PlatformError> {
        let _guard = self.acquire_lock()?;
        self.sync_current_locked(rebind)
    }

    pub(super) fn sync_current_locked(
        &self,
        rebind: bool,
    ) -> Result<Option<String>, PlatformError> {
        let Some(credentials) = self.read_credentials()? else {
            return Ok(None);
        };
        if !is_logged_in(&credentials) {
            return Ok(None);
        }
        let (identity, hash) = self.identity_key_and_hash(&credentials)?;
        let key = identity
            .as_ref()
            .map(|identity| identity.key.clone())
            .unwrap_or_else(|| Self::key_for_hash(&hash));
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
        let config = if self.locations.provider_config().is_file() {
            None
        } else {
            Self::read_optional_json(&self.locations.config(), CRED_MAX)
        };
        let snapshot = Snapshot {
            credentials: credentials.clone(),
            config,
        };
        let sealed_bytes = serde_json::to_vec(&snapshot)
            .map_err(|_| PlatformError::Message("无法保存账号快照。".into()))?;
        let sealed = secret::protect(&sealed_bytes)?;
        if !existing.as_ref().is_some_and(|meta| meta.unbound)
            && let Ok(Some(old)) = read_limited(&self.secret_path(&key), SEALED_MAX)
            && let Ok(plain) = secret::unprotect(&old)
            && let Ok(stored) = serde_json::from_slice::<Snapshot>(&plain)
            && stored.credentials == snapshot.credentials
            && stored.config == snapshot.config
            && existing.is_some()
            && existing.as_ref().is_some_and(|meta| {
                meta.device_mid
                    .as_deref()
                    .is_some_and(|mid| !mid.trim().is_empty())
                    && meta
                        .virtual_arms_uid
                        .as_deref()
                        .is_some_and(|uid| !uid.trim().is_empty())
            })
        {
            return Ok(Some(key));
        }
        let label = existing
            .as_ref()
            .map(|meta| meta.label.clone())
            .filter(|label| !label.is_empty())
            .or_else(|| identity.as_ref().map(|identity| identity.label.clone()))
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| "ZCode 账号".to_string());
        if label.chars().count() > MAX_LABEL_CHARS {
            return Err(PlatformError::Message(LABEL_ERROR.into()));
        }
        let device_mid = self.choose_device_mid(
            &key,
            existing
                .as_ref()
                .and_then(|meta| meta.device_mid.as_deref()),
        )?;
        let virtual_arms_uid = self.choose_arms_uid(
            &key,
            existing
                .as_ref()
                .and_then(|meta| meta.virtual_arms_uid.as_deref()),
        )?;
        let meta = AccountMeta {
            key: key.clone(),
            uid: identity
                .as_ref()
                .map(|identity| identity.uid.clone())
                .or_else(|| existing.as_ref().map(|meta| meta.uid.clone()))
                .unwrap_or_default(),
            label,
            saved_at: existing
                .as_ref()
                .map(|meta| meta.saved_at)
                .filter(|saved| *saved != 0)
                .unwrap_or_else(now_secs),
            last_started_at: existing.and_then(|meta| meta.last_started_at),
            unbound: false,
            device_mid: Some(device_mid),
            virtual_arms_uid: Some(virtual_arms_uid),
            source_hash: hash,
        };
        write_managed(&self.secret_path(&key), &sealed)?;
        write_managed(&meta_path, &pretty_json_compact(&meta)?)?;
        Ok(Some(key))
    }

    pub fn saved_snapshot(&self, key: &str) -> Result<Snapshot, PlatformError> {
        let _meta = self.read_bound_meta(key)?;
        let sealed = read_limited(&self.secret_path(key), SEALED_MAX)?
            .ok_or(PlatformError::AccountNotFound)?;
        let raw = secret::unprotect(&sealed)?;
        let mut snapshot: Snapshot = serde_json::from_slice(&raw)
            .map_err(|_| PlatformError::Message("账号快照损坏，请重新导入。".into()))?;
        if !snapshot.credentials.is_object() {
            return Err(PlatformError::Message("账号快照损坏，请重新导入。".into()));
        }
        // 快照里的信封与保存时的数据目录绑定。客户端把数据目录迁走或迁回之后，旧快照在
        // 当前目录的密钥下解不开：只在内存里转换，避免切换前改动原快照或当前登录。
        self.rebind_from_previous_root(key, &mut snapshot)?;
        Ok(snapshot)
    }

    fn saved_identity(&self, key: &str) -> Option<cipher::Identity> {
        let snapshot = self.saved_snapshot(key).ok()?;
        let cipher = self.cipher();
        cipher::identify(&snapshot.credentials, &cipher)
    }

    pub fn entries(&self) -> Result<Vec<Account>, PlatformError> {
        let current = self.current_key();
        let metas = self.list_metas()?;
        let mut accounts = Vec::with_capacity(metas.len());
        for meta in metas {
            let identity = self.saved_identity(&meta.key);
            let detail = identity
                .as_ref()
                .map(|identity| identity.detail.clone())
                .unwrap_or_default();
            let auth_platform = identity
                .as_ref()
                .and_then(|identity| AuthPlatform::from_provider(&identity.provider));
            accounts.push(Account {
                id: meta.key.clone(),
                label: meta.label.clone(),
                detail,
                current: current.as_deref() == Some(meta.key.as_str()),
                last_started_at: meta.last_started_at.and_then(unix_to_time),
                source: crate::core::model::AccountSource::Desktop,
                auth_platform,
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

    /// 切号写回：credentials.json →（旧版）config.json → 清套餐缓存 → 恢复该账号 deviceMid 与 ARMS 身份。
    /// 写后读回比对；不一致时恢复写前内容。
    pub fn write_for_switch(&self, key: &str) -> Result<(), PlatformError> {
        let snapshot = self.saved_snapshot(key)?;
        if !is_logged_in(&snapshot.credentials) {
            return Err(PlatformError::NotLoggedIn);
        }
        let cred_path = self.locations.credentials();
        let config_path = self.locations.config();
        let telemetry_path = self.locations.telemetry();
        let new_gen = self.locations.provider_config().is_file();

        // 跨登录入口切换：客户端以 setting.json 的 providerFamilyDomain 选择生效入口；
        // 若它仍指向旧入口，客户端会沿用旧入口的连接选择。这里只改域字段并保留其余设置。
        let setting_path = self.locations.setting();
        let previous_setting = read_limited(&setting_path, SETTING_MAX)?;
        let target_domain = target_family_domain(&snapshot.credentials, &self.cipher());
        let setting_update = match target_domain {
            Some(domain) => {
                let mut value = match &previous_setting {
                    Some(bytes) if !bytes.is_empty() => serde_json::from_slice::<Value>(bytes)
                        .ok()
                        .filter(Value::is_object)
                        .ok_or_else(|| {
                            PlatformError::Message(
                                "ZCode 的界面设置文件格式无法识别，未切换。".into(),
                            )
                        })?,
                    _ => Value::Object(serde_json::Map::new()),
                };
                let current = value
                    .get("providerFamilyDomain")
                    .and_then(Value::as_str)
                    .map(str::trim);
                if current == Some(domain) {
                    None
                } else if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "providerFamilyDomain".into(),
                        Value::String(domain.to_string()),
                    );
                    object.insert(
                        "providerFamilyDomainUpdatedAt".into(),
                        Value::from(now_millis()),
                    );
                    object.insert("providerFamilyDomainMigrated".into(), Value::Bool(true));
                    Some((domain, pretty_json(&value)?))
                } else {
                    None
                }
            }
            None => None,
        };

        let previous_cred = read_limited(&cred_path, CRED_MAX)?;
        if let Some(bytes) = &previous_cred
            && !bytes.is_empty()
        {
            secret::write_with_backup(
                &self.locations.backup_file("credentials.json"),
                bytes,
                KEEP_BACKUPS,
            )?;
        }
        let previous_config = if !new_gen && snapshot.config.is_some() {
            read_limited(&config_path, CRED_MAX)?
        } else {
            None
        };
        if let Some(bytes) = &previous_config
            && !bytes.is_empty()
        {
            secret::write_with_backup(
                &self.locations.backup_file("config.json"),
                bytes,
                KEEP_BACKUPS,
            )?;
        }
        let previous_telemetry = read_limited(&telemetry_path, META_MAX)?;
        if let Some(bytes) = &previous_telemetry
            && !bytes.is_empty()
        {
            secret::write_with_backup(
                &self.locations.backup_file("telemetry-state.json"),
                bytes,
                KEEP_BACKUPS,
            )?;
        }
        if setting_update.is_some()
            && let Some(bytes) = &previous_setting
            && !bytes.is_empty()
        {
            secret::write_with_backup(
                &self.locations.backup_file("setting.json"),
                bytes,
                KEEP_BACKUPS,
            )?;
        }
        let previous_arms = self.snapshot_arms_targets();
        for (index, (_, bytes)) in previous_arms.iter().enumerate() {
            if let Some(bytes) = bytes
                && !bytes.is_empty()
            {
                secret::write_with_backup(
                    &self
                        .locations
                        .backup_file(&format!("arms-store-{index}.json")),
                    bytes,
                    KEEP_BACKUPS,
                )?;
            }
        }

        let result = (|| {
            secret::write_atomic(&cred_path, &pretty_json(&snapshot.credentials)?)?;
            if !new_gen && let Some(config) = &snapshot.config {
                secret::write_atomic(&config_path, &pretty_json(config)?)?;
            }
            match fs::remove_file(self.locations.plan_cache()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(PlatformError::System),
            }
            let mid = self.device_mid_for(key)?;
            let mut telemetry = Self::read_optional_json(&telemetry_path, META_MAX)
                .filter(Value::is_object)
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            telemetry.insert("deviceMid".into(), Value::String(mid));
            secret::write_atomic(&telemetry_path, &pretty_json(&Value::Object(telemetry))?)?;
            let arms_uid = self.arms_uid_for(key)?;
            self.write_live_arms_uid(&arms_uid)?;
            if let Some((domain, bytes)) = &setting_update {
                if let Some(parent) = setting_path.parent() {
                    fs::create_dir_all(parent).map_err(|_| PlatformError::System)?;
                }
                secret::write_atomic(&setting_path, bytes)?;
                let actual_domain =
                    Self::read_optional_json(&setting_path, SETTING_MAX).and_then(|value| {
                        value
                            .get("providerFamilyDomain")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    });
                if actual_domain.as_deref() != Some(*domain) {
                    return Err(PlatformError::Message(
                        "写入 ZCode 登录入口设置后校验失败，已还原原登录状态。请重试。".into(),
                    ));
                }
            }
            let actual = self.read_credentials()?;
            if actual.as_ref() != Some(&snapshot.credentials) {
                return Err(PlatformError::Message(
                    "写入 ZCode 登录状态后校验失败，已还原原登录状态。请在客户端确认登录后再试。"
                        .into(),
                ));
            }
            if !self.locations.arms_store_dirs().is_empty()
                && self.live_arms_uid().as_deref() != Some(arms_uid.as_str())
            {
                return Err(PlatformError::Message(
                    "写入 ZCode 设备状态后校验失败，已还原原登录状态。请在客户端确认后再试。"
                        .into(),
                ));
            }
            Ok(())
        })();

        if result.is_err() {
            restore_file(&cred_path, previous_cred.as_deref());
            if !new_gen && snapshot.config.is_some() {
                restore_file(&config_path, previous_config.as_deref());
            }
            restore_file(&telemetry_path, previous_telemetry.as_deref());
            if setting_update.is_some() {
                restore_file(&setting_path, previous_setting.as_deref());
            }
            for (path, bytes) in &previous_arms {
                restore_file(path, bytes.as_deref());
            }
        }
        result
    }

    /// 添加账号前清除当前凭据（先备份到栖木状态目录）；返回原字节供启动失败时恢复。
    pub fn clear_login_for_add(&self) -> Result<Option<Vec<u8>>, PlatformError> {
        let path = self.locations.credentials();
        let previous = read_limited(&path, CRED_MAX)?;
        if let Some(bytes) = &previous
            && !bytes.is_empty()
        {
            secret::write_with_backup(
                &self.locations.backup_file("credentials.json"),
                bytes,
                KEEP_BACKUPS,
            )?;
            fs::remove_file(&path).map_err(|_| {
                PlatformError::Message("无法清除 ZCode 当前登录状态，未启动客户端。".into())
            })?;
        }
        Ok(previous)
    }

    pub fn rename(&self, key: &str, label: &str) -> Result<(), PlatformError> {
        let _guard = self.acquire_lock()?;
        let label = label.trim();
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
            return Err(PlatformError::Message(LABEL_ERROR.into()));
        }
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
        meta.device_mid = None;
        meta.virtual_arms_uid = None;
        meta.source_hash.clear();
        secret::write_atomic(&meta_path, &pretty_json_compact(&meta)?)?;
        Ok(())
    }

    pub fn mark_started(&self, key: &str) -> Result<(), PlatformError> {
        let path = self.meta_path(key);
        let mut meta = self.read_bound_meta(key)?;
        meta.last_started_at = Some(now_secs());
        self.write_meta(&path, &meta)
    }
}

fn pretty_json_compact<T: Serialize>(value: &T) -> Result<Vec<u8>, PlatformError> {
    serde_json::to_vec_pretty(value)
        .map_err(|_| PlatformError::Message("无法保存账号信息。".into()))
}

fn restore_file(path: &Path, previous: Option<&[u8]>) {
    match previous {
        Some(bytes) => {
            let _ = secret::write_atomic(path, bytes);
        }
        None => {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logged_in_requires_a_token() {
        assert!(!is_logged_in(&serde_json::json!({})));
        assert!(!is_logged_in(&serde_json::json!({"zcodejwttoken": ""})));
        assert!(is_logged_in(&serde_json::json!({"zcodejwttoken": "x"})));
        assert!(is_logged_in(
            &serde_json::json!({"oauth:zai_cn:access_token": "x"})
        ));
    }

    #[test]
    fn uuids_are_v4_shaped_and_distinct() {
        let a = new_uuid_v4().unwrap();
        let b = new_uuid_v4().unwrap();
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(a, b);
    }
}
