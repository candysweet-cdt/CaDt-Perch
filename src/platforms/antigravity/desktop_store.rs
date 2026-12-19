//! Antigravity 桌面账号库：清单与 DPAPI 加密的登录凭据快照；当前登录从本机凭据只读识别。
//! 清单不含令牌与邮箱以外的身份详情；凭据原文只在快照与写回本机时出现。

use super::{PlatformError, desktop_credentials, desktop_credentials::WindowsVault};
use crate::core::{
    clock,
    crypto::{self, hex_lower},
    model::{Account, AccountSource},
    secret,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const VERSION: u8 = 1;

fn invalid() -> PlatformError {
    PlatformError::Message("Antigravity 账号清单异常，未覆盖。请核对本机备份。".into())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("agy-").is_some_and(|hex| {
        hex.len() == 24
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 80 && !label.chars().any(char::is_control)
}

pub(crate) fn access_token(credentials: &Value) -> &str {
    credentials
        .pointer("/token/access_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn refresh_token(credentials: &Value) -> &str {
    credentials
        .pointer("/token/refresh_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn token_expiry(credentials: &Value) -> Option<SystemTime> {
    credentials
        .pointer("/token/expiry")
        .and_then(Value::as_str)
        .and_then(clock::parse_rfc3339)
}

pub(crate) fn email_of(credentials: &Value) -> String {
    credentials
        .get("id_token_email")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub(crate) fn set_email(credentials: &mut Value, email: &str) {
    credentials["id_token_email"] = serde_json::json!(email.trim());
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Meta {
    id: String,
    label: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    last_ms: Option<u64>,
    #[serde(default)]
    added_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    accounts: Vec<Meta>,
    #[serde(default)]
    active_id: Option<String>,
}

impl Manifest {
    fn check(&self) -> Result<(), PlatformError> {
        if self.version != VERSION {
            return Err(invalid());
        }
        let mut seen = std::collections::BTreeSet::new();
        for meta in &self.accounts {
            if !valid_id(&meta.id) || !seen.insert(meta.id.as_str()) {
                return Err(invalid());
            }
            if !valid_label(&meta.label) {
                return Err(PlatformError::Message(
                    "账号别名应为 1–80 个可见字符。".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct AccountStore {
    home: PathBuf,
}

impl AccountStore {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }
    pub(crate) fn home(&self) -> &Path {
        &self.home
    }
    fn root(&self) -> PathBuf {
        self.home.join(".cadt-perch").join(super::ID.key())
    }
    fn manifest_path(&self) -> PathBuf {
        self.root().join("accounts.json")
    }
    fn snapshot_path(&self, id: &str) -> PathBuf {
        self.root()
            .join("desktop-accounts")
            .join(format!("{id}.dpapi"))
    }

    fn load(&self) -> Result<Manifest, PlatformError> {
        let raw = match fs::read(self.manifest_path()) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Manifest {
                    version: VERSION,
                    ..Default::default()
                });
            }
            Err(_) => return Err(invalid()),
        };
        let manifest: Manifest = serde_json::from_slice(&raw).map_err(|_| invalid())?;
        manifest.check()?;
        Ok(manifest)
    }

    fn save(&self, manifest: &Manifest) -> Result<(), PlatformError> {
        manifest.check()?;
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|_| invalid())?;
        secret::write_with_backup(&self.manifest_path(), &bytes, 2)?;
        Ok(())
    }

    fn read_snapshot(&self, id: &str) -> Result<Value, PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        let raw = fs::read(self.snapshot_path(id)).map_err(|_| PlatformError::AccountNotFound)?;
        let plain = secret::unprotect(&raw).map_err(|_| invalid())?;
        serde_json::from_slice(&plain).map_err(|_| invalid())
    }

    fn write_snapshot(&self, id: &str, credentials: &Value) -> Result<(), PlatformError> {
        if !valid_id(id) {
            return Err(invalid());
        }
        let bytes = serde_json::to_vec(credentials).map_err(|_| invalid())?;
        let protected = secret::protect(&bytes)?;
        secret::write_with_backup(&self.snapshot_path(id), &protected, 2)?;
        Ok(())
    }

    fn id_for(email: &str) -> String {
        let digest = crypto::sha256(format!("antigravity|{}", email.to_lowercase()).as_bytes())
            .unwrap_or([0; 32]);
        format!("agy-{}", &hex_lower(&digest)[..24])
    }

    fn view(meta: &Meta, current: bool) -> Account {
        Account {
            id: meta.id.clone(),
            label: meta.label.clone(),
            detail: meta.email.trim().to_string(),
            current,
            last_started_at: meta
                .last_ms
                .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))),
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    pub(crate) fn live_credentials(&self) -> Result<Option<Value>, PlatformError> {
        desktop_credentials::read_live(&self.home, &WindowsVault)
    }

    fn live_email(&self) -> Option<String> {
        let live = self.live_credentials().ok().flatten()?;
        if access_token(&live).is_empty() {
            return None;
        }
        let email = email_of(&live);
        (!email.is_empty()).then_some(email)
    }

    fn current_id(&self, manifest: &Manifest) -> Option<String> {
        let email = self.live_email()?;
        manifest
            .accounts
            .iter()
            .find(|meta| meta.email.eq_ignore_ascii_case(&email))
            .map(|meta| meta.id.clone())
    }

    pub(crate) fn view_accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let manifest = self.load()?;
        let current = self.current_id(&manifest);
        Ok(manifest
            .accounts
            .iter()
            .map(|meta| Self::view(meta, current.as_deref() == Some(meta.id.as_str())))
            .collect())
    }

    pub(crate) fn sync_live(&self) -> Result<(), PlatformError> {
        let Ok(Some(live)) = self.live_credentials() else {
            return Ok(());
        };
        if access_token(&live).is_empty() {
            return Ok(());
        }
        let email = email_of(&live);
        if email.is_empty() {
            return Ok(());
        }
        self.upsert_credentials(&live, Some(&email), None)
            .map(|_| ())
    }

    pub(crate) fn upsert_credentials(
        &self,
        credentials: &Value,
        email_override: Option<&str>,
        label: Option<&str>,
    ) -> Result<Account, PlatformError> {
        if access_token(credentials).is_empty() {
            return Err(PlatformError::Message(
                "Antigravity 凭据缺少 access_token，未保存。".into(),
            ));
        }
        let email = email_override
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| email_of(credentials));
        let email = if email.is_empty() {
            email_of(credentials)
        } else {
            email
        };
        if email.is_empty() {
            return Err(PlatformError::Message(
                "无法识别 Google 账号邮箱，请重新登录或导入包含 id_token_email 的凭据。".into(),
            ));
        }
        let mut stored = credentials.clone();
        set_email(&mut stored, &email);
        let id = Self::id_for(&email);
        let mut manifest = self.load()?;
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            meta.email = email;
            if let Some(label) = label.map(str::trim).filter(|l| !l.is_empty()) {
                if !valid_label(label) {
                    return Err(PlatformError::Message(
                        "账号别名应为 1–80 个可见字符。".into(),
                    ));
                }
                meta.label = label.to_owned();
            }
        } else {
            let label = label
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| email.clone());
            if !valid_label(&label) {
                return Err(PlatformError::Message(
                    "账号别名应为 1–80 个可见字符。".into(),
                ));
            }
            manifest.accounts.push(Meta {
                id: id.clone(),
                label,
                email,
                last_ms: None,
                added_ms: now_ms(),
            });
        }
        self.write_snapshot(&id, &stored)?;
        self.save(&manifest)?;
        let current = self.current_id(&manifest).as_deref() == Some(id.as_str());
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(invalid)?;
        Ok(Self::view(meta, current))
    }

    pub(crate) fn read_account(&self, id: &str) -> Result<(Meta, Value), PlatformError> {
        let manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .ok_or(PlatformError::AccountNotFound)?;
        let credentials = self.read_snapshot(id)?;
        Ok((meta, credentials))
    }

    pub(crate) fn update_credentials(
        &self,
        id: &str,
        credentials: &Value,
    ) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        if !manifest.accounts.iter().any(|m| m.id == id) {
            return Err(PlatformError::AccountNotFound);
        }
        self.write_snapshot(id, credentials)?;
        if let Some(email) = (!email_of(credentials).is_empty()).then(|| email_of(credentials))
            && let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id)
        {
            meta.email = email;
        }
        self.save(&manifest)
    }

    pub(crate) fn mark_started(&self, id: &str) {
        let Ok(mut manifest) = self.load() else {
            return;
        };
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            meta.last_ms = Some(now_ms());
            manifest.active_id = Some(id.to_owned());
            let _ = self.save(&manifest);
        }
    }

    pub(crate) fn rename(&self, id: &str, label: &str) -> Result<(), PlatformError> {
        if !valid_label(label) {
            return Err(PlatformError::Message(
                "账号别名应为 1–80 个可见字符。".into(),
            ));
        }
        let mut manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        meta.label = label.trim().to_owned();
        self.save(&manifest)
    }

    pub(crate) fn remove(&self, id: &str) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        let before = manifest.accounts.len();
        manifest.accounts.retain(|m| m.id != id);
        if manifest.accounts.len() == before {
            return Err(PlatformError::AccountNotFound);
        }
        if manifest.active_id.as_deref() == Some(id) {
            manifest.active_id = None;
        }
        self.save(&manifest)?;
        let base = self.snapshot_path(id);
        let _ = fs::remove_file(&base);
        for index in 1..=2 {
            let mut name = base.as_os_str().to_os_string();
            name.push(format!(".{index}.bak"));
            let _ = fs::remove_file(PathBuf::from(name));
        }
        Ok(())
    }

    pub(crate) fn is_current(&self, id: &str) -> bool {
        self.load()
            .ok()
            .map(|manifest| self.current_id(&manifest).as_deref() == Some(id))
            .unwrap_or(false)
    }

    pub(crate) fn export_accounts(&self) -> Result<String, PlatformError> {
        let manifest = self.load()?;
        let mut rows = Vec::new();
        for meta in &manifest.accounts {
            if let Ok(credentials) = self.read_snapshot(&meta.id) {
                rows.push(serde_json::json!({
                    "label": meta.label,
                    "credentials": credentials,
                }));
            }
        }
        let doc = serde_json::json!({
            "version": 1,
            "platform": "antigravity",
            "exported_at": now_ms() / 1000,
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc)
            .map_err(|_| PlatformError::Message("导出内容无法序列化。".into()))
    }

    pub(crate) fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let trimmed = payload.trim();
        let decoded;
        let source = if let Some(rest) = trimmed.strip_prefix("go-keyring-base64:") {
            let bytes = crate::core::crypto::base64_decode(rest.trim())
                .ok_or_else(|| PlatformError::Message("导入文件的 Base64 无法解码。".into()))?;
            decoded = String::from_utf8(bytes)
                .map_err(|_| PlatformError::Message("导入文件不是有效的 UTF-8。".into()))?;
            decoded.as_str()
        } else {
            trimmed
        };
        let value: Value = serde_json::from_str(source)
            .map_err(|_| PlatformError::Message("导入文件不是有效的 JSON。".into()))?;
        let items: Vec<Value> = match &value {
            Value::Array(list) => list.clone(),
            Value::Object(map) if map.get("accounts").is_some_and(Value::is_array) => map
                .get("accounts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            _ => vec![value],
        };
        let mut prepared = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let number = index + 1;
            let (label, credentials) =
                if let Some(creds) = item.get("credentials").filter(|v| v.is_object()) {
                    (
                        item.get("label").and_then(Value::as_str).map(str::to_owned),
                        creds.clone(),
                    )
                } else if item.get("token").is_some() {
                    (
                        item.get("label").and_then(Value::as_str).map(str::to_owned),
                        item,
                    )
                } else {
                    return Err(PlatformError::Message(format!(
                        "第 {number} 项不是有效的 Antigravity 凭据，未导入任何账号。"
                    )));
                };
            if access_token(&credentials).is_empty() {
                return Err(PlatformError::Message(format!(
                    "第 {number} 项缺少 access_token，未导入任何账号。"
                )));
            }
            let email = email_of(&credentials);
            if email.is_empty() {
                return Err(PlatformError::Message(format!(
                    "第 {number} 项缺少 id_token_email，未导入任何账号。"
                )));
            }
            prepared.push((label, credentials));
        }
        if prepared.is_empty() {
            return Err(PlatformError::Message("导入文件里没有账号。".into()));
        }
        let count = prepared.len();
        for (label, credentials) in prepared {
            self.upsert_credentials(&credentials, None, label.as_deref())?;
        }
        Ok(count)
    }

    /// 测试与界面提示：当前登录的邮箱原文（不暴露令牌；展示层按脱敏设置处理）。
    pub(crate) fn live_email_label(&self) -> Option<String> {
        self.live_email()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-agy-store-{tag}-{}",
            secret::random_hex(6).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn creds(email: &str, token: &str) -> Value {
        serde_json::json!({
            "token": {"access_token": token, "refresh_token": "r", "token_type": "Bearer", "expiry": "2096-01-01T00:00:00Z"},
            "auth_method": "consumer",
            "id_token_email": email,
        })
    }

    #[test]
    fn upsert_dedupes_by_email_and_keeps_label() {
        let home = temp_home("dedupe");
        let store = AccountStore::new(&home);
        let first = store
            .upsert_credentials(&creds("Fixture@Example.com", "a"), None, Some("工作"))
            .unwrap();
        let second = store
            .upsert_credentials(&creds("fixture@example.com", "b"), None, None)
            .unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(second.label, "工作");
        let (meta, snapshot) = store.read_account(&first.id).unwrap();
        assert_eq!(meta.email, "fixture@example.com");
        assert_eq!(access_token(&snapshot), "b");
        assert_eq!(store.view_accounts().unwrap().len(), 1);
        let exported = store.export_accounts().unwrap();
        assert!(exported.contains("\"fixture@example.com\""));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn import_rejects_missing_email_without_partial_write() {
        let home = temp_home("import");
        let store = AccountStore::new(&home);
        let payload =
            r#"{"accounts":[{"label":"a","credentials":{"token":{"access_token":"x"}}}]}"#;
        assert!(store.import_accounts(payload).is_err());
        assert!(store.view_accounts().unwrap().is_empty());
        let payload = serde_json::json!({"accounts":[{"label":"a","credentials": creds("a@example.com","x")}]}).to_string();
        assert_eq!(store.import_accounts(&payload).unwrap(), 1);
        assert_eq!(store.view_accounts().unwrap()[0].label, "a");
        let _ = fs::remove_dir_all(&home);
    }
}
