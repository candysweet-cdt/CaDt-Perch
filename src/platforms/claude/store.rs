//! Claude 账号库：OAuth（Claude Code 凭据）与 API Key 账户；快照以 DPAPI 加密保存。
//! 清单不含令牌与密钥；当前账号从本机 `.credentials.json` / `settings.json` 只读识别。

use super::{PlatformError, paths};
use crate::core::{
    crypto::{self, hex_lower},
    model::{Account, AccountSource},
    secret,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const VERSION: u8 = 1;
pub(crate) const KIND_OAUTH: &str = "oauth";
pub(crate) const KIND_API: &str = "api";

fn invalid() -> PlatformError {
    PlatformError::Message("Claude 账号清单异常，未覆盖。请核对本机备份。".into())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("cla-").is_some_and(|hex| {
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

#[derive(Clone, Debug)]
pub(crate) enum Secret {
    OAuth(Value),
    Api {
        base_url: String,
        api_key: String,
        model: String,
    },
}

impl Secret {
    fn encode(&self) -> Value {
        match self {
            Self::OAuth(credentials) => json!({"kind": KIND_OAUTH, "credentials": credentials}),
            Self::Api {
                base_url,
                api_key,
                model,
            } => json!({
                "kind": KIND_API,
                "base_url": base_url,
                "api_key": api_key,
                "model": model,
            }),
        }
    }

    fn decode(value: &Value) -> Result<Self, PlatformError> {
        match value.get("kind").and_then(Value::as_str) {
            Some(KIND_OAUTH) => {
                let credentials = value.get("credentials").cloned().ok_or_else(invalid)?;
                Ok(Self::OAuth(credentials))
            }
            Some(KIND_API) => Ok(Self::Api {
                base_url: text(value, "base_url"),
                api_key: text(value, "api_key"),
                model: text(value, "model"),
            }),
            _ => Err(invalid()),
        }
    }
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Meta {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub email: String,
    pub kind: String,
    #[serde(default)]
    pub account_uuid: String,
    #[serde(default)]
    pub org_uuid: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub last_ms: Option<u64>,
    #[serde(default)]
    pub added_ms: u64,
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
            if meta.kind != KIND_OAUTH && meta.kind != KIND_API {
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
        paths::store_root(&self.home)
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

    fn read_snapshot(&self, id: &str) -> Result<Secret, PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        let raw = fs::read(self.snapshot_path(id)).map_err(|_| PlatformError::AccountNotFound)?;
        let plain = secret::unprotect(&raw).map_err(|_| invalid())?;
        let value: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
        Secret::decode(&value)
    }

    fn write_snapshot(&self, id: &str, secret: &Secret) -> Result<(), PlatformError> {
        if !valid_id(id) {
            return Err(invalid());
        }
        let bytes = serde_json::to_vec(&secret.encode()).map_err(|_| invalid())?;
        let protected = secret::protect(&bytes)?;
        secret::write_with_backup(&self.snapshot_path(id), &protected, 2)?;
        Ok(())
    }

    fn oauth_id(credentials: &Value) -> String {
        let account = ["accountUuid", "account_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default();
        let org = ["orgUuid", "org_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default();
        let email = text(credentials, "email");
        let access = text(credentials, "accessToken");
        let basis = if !account.is_empty() || !org.is_empty() {
            format!("claude|{account}|{org}")
        } else if !email.is_empty() {
            format!("claude|{}", email.to_lowercase())
        } else {
            format!("claude-token|{access}")
        };
        let digest = crypto::sha256(basis.as_bytes()).unwrap_or([0; 32]);
        format!("cla-{}", &hex_lower(&digest)[..24])
    }

    fn new_api_id() -> Result<String, PlatformError> {
        let hex = secret::random_hex(12)?;
        Ok(format!("cla-{hex}"))
    }

    fn view(meta: &Meta, current: bool) -> Account {
        let detail = if meta.kind == KIND_API {
            if meta.model.is_empty() {
                "API Key 账户".into()
            } else {
                format!("API Key · {}", meta.model)
            }
        } else if meta.email.is_empty() {
            "Claude 登录".into()
        } else {
            meta.email.trim().to_string()
        };
        Account {
            id: meta.id.clone(),
            label: meta.label.clone(),
            detail,
            current,
            last_started_at: meta
                .last_ms
                .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))),
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    fn live_oauth(&self) -> Option<Value> {
        let raw = fs::read(paths::credentials_path(&self.home)).ok()?;
        let doc: Value = serde_json::from_slice(&raw).ok()?;
        doc.get("claudeAiOauth").filter(|v| v.is_object()).cloned()
    }

    fn live_env(&self) -> (String, String, String) {
        let raw = match fs::read(paths::settings_path(&self.home)) {
            Ok(data) => data,
            Err(_) => return (String::new(), String::new(), String::new()),
        };
        let doc: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        let env = doc.get("env").cloned().unwrap_or(Value::Null);
        (
            text(&env, "ANTHROPIC_API_KEY"),
            text(&env, "ANTHROPIC_BASE_URL"),
            text(&env, "ANTHROPIC_MODEL"),
        )
    }

    fn current_id(&self, manifest: &Manifest) -> Option<String> {
        if let Some(live) = self.live_oauth() {
            let access = text(&live, "accessToken");
            let account = text(&live, "accountUuid");
            let org = text(&live, "orgUuid");
            if (!account.is_empty() || !org.is_empty())
                && let Some(meta) = manifest.accounts.iter().find(|meta| {
                    meta.kind == KIND_OAUTH
                        && ((!meta.account_uuid.is_empty()
                            && meta.account_uuid.eq_ignore_ascii_case(&account)
                            && meta.org_uuid.eq_ignore_ascii_case(&org))
                            || live.pointer("/accountUuid").is_none()
                                && meta.account_uuid.eq_ignore_ascii_case(&account))
                })
            {
                return Some(meta.id.clone());
            }
            if !access.is_empty()
                && let Some(meta) = manifest.accounts.iter().find(|meta| {
                    meta.kind == KIND_OAUTH
                        && self
                            .read_snapshot(&meta.id)
                            .ok()
                            .is_some_and(|secret| match secret {
                                Secret::OAuth(creds) => text(&creds, "accessToken") == access,
                                _ => false,
                            })
                })
            {
                return Some(meta.id.clone());
            }
        }
        let (key, base_url, _) = self.live_env();
        if !key.is_empty() && !base_url.is_empty() {
            let base = base_url.trim_end_matches('/');
            if let Some(meta) = manifest.accounts.iter().find(|meta| {
                meta.kind == KIND_API
                    && meta.base_url.trim_end_matches('/') == base
                    && self
                        .read_snapshot(&meta.id)
                        .ok()
                        .is_some_and(|secret| match secret {
                            Secret::Api { api_key, .. } => api_key == key,
                            _ => false,
                        })
            }) {
                return Some(meta.id.clone());
            }
        }
        None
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

    pub(crate) fn upsert_oauth(
        &self,
        credentials: &Value,
        email: &str,
        label: Option<&str>,
    ) -> Result<Account, PlatformError> {
        if text(credentials, "accessToken").is_empty() {
            return Err(PlatformError::Message(
                "文件未包含 Claude accessToken，未导入。".into(),
            ));
        }
        let id = Self::oauth_id(credentials);
        let account_uuid = ["accountUuid", "account_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        let org_uuid = ["orgUuid", "org_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        let email = email.trim();
        let mut manifest = self.load()?;
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            if !email.is_empty() {
                meta.email = email.to_owned();
            }
            meta.account_uuid = account_uuid;
            meta.org_uuid = org_uuid;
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
                .or_else(|| (!email.is_empty()).then(|| email.to_owned()))
                .unwrap_or_else(|| "Claude".into());
            if !valid_label(&label) {
                return Err(PlatformError::Message(
                    "账号别名应为 1–80 个可见字符。".into(),
                ));
            }
            manifest.accounts.push(Meta {
                id: id.clone(),
                label,
                email: email.to_owned(),
                kind: KIND_OAUTH.to_owned(),
                account_uuid,
                org_uuid,
                base_url: String::new(),
                model: String::new(),
                last_ms: None,
                added_ms: now_ms(),
            });
        }
        self.write_snapshot(&id, &Secret::OAuth(credentials.clone()))?;
        self.save(&manifest)?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(invalid)?;
        Ok(Self::view(meta, false))
    }

    pub(crate) fn add_api(
        &self,
        label: Option<&str>,
        base_url: &str,
        api_key: &str,
        model: &str,
    ) -> Result<Account, PlatformError> {
        let base_url = base_url.trim().trim_end_matches('/').to_owned();
        let api_key = api_key.trim().to_owned();
        let model = model.trim().to_owned();
        if base_url.is_empty() || api_key.is_empty() {
            return Err(PlatformError::Message(
                "需要填写 Base URL 和 API Key。".into(),
            ));
        }
        let id = Self::new_api_id()?;
        let label = label
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Claude API {}", &id[4..8]));
        if !valid_label(&label) {
            return Err(PlatformError::Message(
                "账号别名应为 1–80 个可见字符。".into(),
            ));
        }
        let mut manifest = self.load()?;
        manifest.accounts.push(Meta {
            id: id.clone(),
            label,
            email: String::new(),
            kind: KIND_API.to_owned(),
            account_uuid: String::new(),
            org_uuid: String::new(),
            base_url: base_url.clone(),
            model: model.clone(),
            last_ms: None,
            added_ms: now_ms(),
        });
        self.write_snapshot(
            &id,
            &Secret::Api {
                base_url,
                api_key,
                model,
            },
        )?;
        self.save(&manifest)?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(invalid)?;
        Ok(Self::view(meta, false))
    }

    pub(crate) fn read_account(&self, id: &str) -> Result<(Meta, Secret), PlatformError> {
        let manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .ok_or(PlatformError::AccountNotFound)?;
        let secret = self.read_snapshot(id)?;
        Ok((meta, secret))
    }

    pub(crate) fn update_oauth(&self, id: &str, credentials: &Value) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter_mut()
            .find(|m| m.id == id && m.kind == KIND_OAUTH)
            .ok_or(PlatformError::AccountNotFound)?;
        let account_uuid = ["accountUuid", "account_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default();
        let org_uuid = ["orgUuid", "org_uuid"]
            .iter()
            .find_map(|k| credentials.get(*k).and_then(Value::as_str))
            .unwrap_or_default();
        if !account_uuid.is_empty() {
            meta.account_uuid = account_uuid.to_owned();
        }
        if !org_uuid.is_empty() {
            meta.org_uuid = org_uuid.to_owned();
        }
        self.write_snapshot(id, &Secret::OAuth(credentials.clone()))?;
        self.save(&manifest)
    }

    pub(crate) fn update_meta_email(&self, id: &str, email: &str) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            meta.email = email.trim().to_owned();
            self.save(&manifest)?;
        }
        Ok(())
    }

    pub(crate) fn is_current(&self, id: &str) -> bool {
        self.load()
            .ok()
            .and_then(|manifest| self.current_id(&manifest))
            .as_deref()
            == Some(id)
    }

    pub(crate) fn active_id(&self) -> Option<String> {
        self.load()
            .ok()
            .and_then(|manifest| self.current_id(&manifest))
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
        let mut manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        if !valid_label(label) {
            return Err(PlatformError::Message(
                "账号别名应为 1–80 个可见字符。".into(),
            ));
        }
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

    pub(crate) fn import_current(&self) -> Result<Account, PlatformError> {
        if let Some(live) = self.live_oauth()
            && !text(&live, "accessToken").is_empty()
        {
            let email = text(&live, "email");
            return self.upsert_oauth(&live, &email, None);
        }
        let (key, base_url, model) = self.live_env();
        if !key.is_empty() && !base_url.is_empty() {
            return self.add_api(None, &base_url, &key, &model);
        }
        Err(PlatformError::NotLoggedIn)
    }

    pub(crate) fn sync_live(&self) -> Result<(), PlatformError> {
        let Some(live) = self.live_oauth() else {
            return Ok(());
        };
        if text(&live, "accessToken").is_empty() {
            return Ok(());
        }
        let email = text(&live, "email");
        self.upsert_oauth(&live, &email, None).map(|_| ())
    }

    pub(crate) fn export_accounts(&self) -> Result<String, PlatformError> {
        let manifest = self.load()?;
        let mut rows = Vec::new();
        for meta in &manifest.accounts {
            match self.read_snapshot(&meta.id) {
                Ok(Secret::OAuth(credentials)) => rows.push(json!({
                    "kind": KIND_OAUTH,
                    "label": meta.label,
                    "email": meta.email,
                    "credentials": credentials,
                })),
                Ok(Secret::Api {
                    base_url,
                    api_key,
                    model,
                }) => rows.push(json!({
                    "kind": KIND_API,
                    "label": meta.label,
                    "base_url": base_url,
                    "api_key": api_key,
                    "model": model,
                })),
                Err(_) => {}
            }
        }
        let doc = json!({
            "version": 1,
            "platform": "claude",
            "exported_at": now_ms() / 1000,
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc)
            .map_err(|_| PlatformError::Message("导出内容无法序列化。".into()))
    }

    pub(crate) fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let value: Value = serde_json::from_str(payload.trim_start_matches('\u{feff}'))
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
            prepared.push(
                parse_import_item(&item)
                    .map_err(|reason| PlatformError::Message(format!("第 {number} 项{reason}")))?,
            );
        }
        if prepared.is_empty() {
            return Err(PlatformError::Message("导入文件里没有账号。".into()));
        }
        let count = prepared.len();
        for item in prepared {
            match item {
                Imported::OAuth {
                    credentials,
                    email,
                    label,
                } => {
                    self.upsert_oauth(&credentials, &email, label.as_deref())?;
                }
                Imported::Api {
                    label,
                    base_url,
                    api_key,
                    model,
                } => {
                    self.add_api(label.as_deref(), &base_url, &api_key, &model)?;
                }
            }
        }
        Ok(count)
    }
}

enum Imported {
    OAuth {
        credentials: Value,
        email: String,
        label: Option<String>,
    },
    Api {
        label: Option<String>,
        base_url: String,
        api_key: String,
        model: String,
    },
}

fn parse_import_item(item: &Value) -> Result<Imported, &'static str> {
    if !item.is_object() {
        return Err("不是有效的 Claude 账号 JSON。");
    }
    let label = item
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    if item.get("kind").and_then(Value::as_str) == Some(KIND_API)
        || (item.get("api_key").is_some() && item.get("claudeAiOauth").is_none())
    {
        let base_url = text(item, "base_url");
        let api_key = text(item, "api_key");
        if base_url.is_empty() || api_key.is_empty() {
            return Err("的 API Key 账户缺少 base_url 或 api_key。");
        }
        return Ok(Imported::Api {
            label,
            base_url,
            api_key,
            model: text(item, "model"),
        });
    }
    let (raw, email_hint) = if let Some(creds) = item.get("claudeAiOauth").filter(|v| v.is_object())
    {
        (creds.clone(), text(item, "email"))
    } else if let Some(creds) = item.get("credentials").filter(|v| v.is_object()) {
        (creds.clone(), text(item, "email"))
    } else if item.get("accessToken").is_some() {
        (item.clone(), text(item, "email"))
    } else if item.get("access_token").is_some() {
        (token_response_to_credentials(item), text(item, "email"))
    } else {
        return Err("缺少 Claude accessToken。");
    };
    if text(&raw, "accessToken").is_empty() {
        return Err("缺少 Claude accessToken。");
    }
    let email = if email_hint.is_empty() {
        text(&raw, "email")
    } else {
        email_hint
    };
    Ok(Imported::OAuth {
        credentials: raw,
        email,
        label,
    })
}

/// 把 OAuth token 响应（access_token/expires_in/organization）映射为 claudeAiOauth 结构。
fn token_response_to_credentials(value: &Value) -> Value {
    let now = now_ms();
    let expires_at = value
        .get("expires_at")
        .and_then(Value::as_u64)
        .map(|secs| secs.saturating_mul(1000))
        .or_else(|| {
            value
                .get("expires_in")
                .and_then(Value::as_u64)
                .map(|secs| now.saturating_add(secs.saturating_mul(1000)))
        })
        .unwrap_or(0);
    let scopes: Value = value
        .get("scope")
        .and_then(Value::as_str)
        .map(|scope| {
            json!(
                scope
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            )
        })
        .or_else(|| value.get("scopes").cloned())
        .unwrap_or_else(|| json!([]));
    let account_uuid = value
        .pointer("/account/uuid")
        .and_then(Value::as_str)
        .or_else(|| value.get("accountUuid").and_then(Value::as_str))
        .unwrap_or_default();
    let org_uuid = value
        .pointer("/organization/uuid")
        .and_then(Value::as_str)
        .or_else(|| value.get("orgUuid").and_then(Value::as_str))
        .unwrap_or_default();
    let subscription = value
        .get("subscriptionType")
        .or_else(|| value.pointer("/organization/organization_type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tier = value
        .get("rateLimitTier")
        .or_else(|| value.pointer("/organization/rate_limit_tier"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut credentials = json!({
        "accessToken": text(value, "access_token"),
        "refreshToken": text(value, "refresh_token"),
        "expiresAt": expires_at,
        "scopes": scopes,
        "accountUuid": account_uuid,
        "orgUuid": org_uuid,
    });
    if !subscription.is_empty() {
        credentials["subscriptionType"] = json!(subscription);
    }
    if !tier.is_empty() {
        credentials["rateLimitTier"] = json!(tier);
    }
    credentials
}

pub(crate) fn expires_soon_ms(credentials: &Value, now: u64) -> bool {
    credentials
        .get("expiresAt")
        .and_then(Value::as_u64)
        .is_some_and(|at| at <= now.saturating_add(180_000))
}

pub(crate) fn now_ms_value() -> u64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-claude-store-{tag}-{}",
            secret::random_hex(6).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn oauth(account: &str, org: &str, email: &str, token: &str) -> Value {
        json!({
            "accessToken": token,
            "refreshToken": "refresh",
            "expiresAt": 4_000_000_000_000u64,
            "accountUuid": account,
            "orgUuid": org,
            "email": email,
        })
    }

    #[test]
    fn oauth_accounts_dedupe_by_account_and_org_but_split_organizations() {
        let home = temp_home("dedupe");
        let store = AccountStore::new(&home);
        let first = store
            .upsert_oauth(
                &oauth("acct", "org-1", "a@example.com", "t1"),
                "a@example.com",
                Some("工作"),
            )
            .unwrap();
        let second = store
            .upsert_oauth(
                &oauth("acct", "org-1", "a@example.com", "t2"),
                "a@example.com",
                None,
            )
            .unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(second.label, "工作");
        let other_org = store
            .upsert_oauth(
                &oauth("acct", "org-2", "a@example.com", "t3"),
                "a@example.com",
                None,
            )
            .unwrap();
        assert_ne!(other_org.id, first.id);
        assert_eq!(store.view_accounts().unwrap().len(), 2);
        assert!(
            store
                .upsert_oauth(&json!({"email": "x@example.com"}), "", None)
                .is_err()
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn api_accounts_are_stored_and_roundtrip_export_import() {
        let home = temp_home("api");
        let store = AccountStore::new(&home);
        let api = store
            .add_api(
                Some("Relay"),
                "https://relay.example/",
                "sk-fixture",
                "claude-model",
            )
            .unwrap();
        assert!(api.detail.contains("API Key"));
        let (_, stored) = store.read_account(&api.id).unwrap();
        let Secret::Api { api_key, .. } = stored else {
            panic!("expected api account");
        };
        assert_eq!(api_key, "sk-fixture");
        let exported = store.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"claude\""));
        assert!(exported.contains("sk-fixture"));

        let target_home = temp_home("api-dst");
        let target = AccountStore::new(&target_home);
        let bad = r#"{"accounts":[{"kind":"oauth","credentials":{"accessToken":""}}]}"#;
        assert!(target.import_accounts(bad).is_err());
        assert!(target.view_accounts().unwrap().is_empty());
        // 原始 .credentials.json 与 OAuth token 响应形态也能导入。
        let raw = json!({"claudeAiOauth": oauth("acct", "org", "b@example.com", "t")}).to_string();
        assert_eq!(target.import_accounts(&raw).unwrap(), 1);
        let token_response = json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "expires_in": 3600,
            "account": {"uuid": "acct-2"},
            "organization": {"uuid": "org-2", "organization_type": "max"}
        })
        .to_string();
        assert_eq!(target.import_accounts(&token_response).unwrap(), 1);
        assert_eq!(target.import_accounts(&exported).unwrap(), 1);
        assert_eq!(target.view_accounts().unwrap().len(), 3);
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&target_home);
    }
}
