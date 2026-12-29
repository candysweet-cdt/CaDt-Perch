//! Codex 桌面账号库：清单与 DPAPI 加密的 auth.json 快照；当前登录从 ~/.codex/auth.json 只读识别。
//! 凭据原文只在快照与写回瞬间出现，不进入清单、错误文本或日志。

use super::{ID, PlatformError, auth_json};
use crate::core::{
    clock,
    crypto::{self, hex_lower},
    model::{Account, AccountSource},
    secret,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const VERSION: u8 = 1;
const SNAPSHOT_LIMIT: u64 = 256 * 1024;

fn invalid() -> PlatformError {
    PlatformError::Message("Codex 账号清单异常，未覆盖。请核对本机备份。".into())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("cxa-").is_some_and(|hex| {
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

fn account_id_for(identity: &auth_json::Identity) -> String {
    let key = format!(
        "{}|{}",
        identity.account_id.to_lowercase(),
        identity.email.to_lowercase()
    );
    let digest = crypto::sha256(key.as_bytes()).unwrap_or([0; 32]);
    format!("cxa-{}", &hex_lower(&digest)[..24])
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WarmupRecord {
    pub attempted_ms: u64,
    pub succeeded: bool,
    /// 预热完成后实际开启的 5 小时窗口 `reset_at`（Unix 秒）；旧记录没有这个字段。
    #[serde(default)]
    pub opened_reset_at: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    id: String,
    label: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    plan_type: String,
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
    #[serde(default)]
    reset_requests: BTreeMap<String, String>,
    #[serde(default)]
    warmups: BTreeMap<String, WarmupRecord>,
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
            if meta.label.trim().is_empty()
                || meta.label.chars().count() > 80
                || meta.label.chars().any(char::is_control)
            {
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

    fn root(&self) -> PathBuf {
        self.home.join(".cadt-perch").join(ID.key())
    }
    fn manifest_path(&self) -> PathBuf {
        self.root().join("desktop_accounts.json")
    }
    fn accounts_dir(&self) -> PathBuf {
        self.root().join("desktop-accounts")
    }
    fn snapshot_path(&self, id: &str) -> PathBuf {
        self.accounts_dir().join(format!("{id}.dpapi"))
    }
    pub(crate) fn live_path(&self) -> PathBuf {
        self.home.join(".codex").join("auth.json")
    }
    /// `~/.codex`：桌面端 auth.json 与会话状态文件所在目录。
    pub(crate) fn codex_home(&self) -> PathBuf {
        self.home.join(".codex")
    }
    /// 栖木保存的 Codex 状态目录（清单、快照与切号留档）。
    pub(crate) fn state_root(&self) -> PathBuf {
        self.root()
    }

    fn load(&self) -> Result<Manifest, PlatformError> {
        let path = self.manifest_path();
        let raw = match fs::read(&path) {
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
        let auth: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
        auth_json::normalize(&auth)
    }

    fn write_snapshot(&self, id: &str, auth: &Value) -> Result<(), PlatformError> {
        if !valid_id(id) {
            return Err(invalid());
        }
        let bytes = serde_json::to_vec(auth).map_err(|_| invalid())?;
        let protected = secret::protect(&bytes)?;
        secret::write_with_backup(&self.snapshot_path(id), &protected, 2)?;
        Ok(())
    }

    /// 读取本机当前 Codex 登录（只读，不修改）。
    pub(crate) fn live_auth(&self) -> Result<Option<(Value, auth_json::Identity)>, PlatformError> {
        let raw = match fs::read(self.live_path()) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(PlatformError::System),
        };
        let value: Value = serde_json::from_slice(&raw)
            .ok()
            .ok_or_else(|| PlatformError::Message("本机 Codex 登录文件无法解析。".into()))?;
        let auth = auth_json::normalize(&value)?;
        let identity = auth_json::identity(&auth);
        Ok(Some((auth, identity)))
    }

    fn matches(meta: &Meta, identity: &auth_json::Identity) -> bool {
        (!meta.account_id.is_empty() && meta.account_id.eq_ignore_ascii_case(&identity.account_id))
            || (!meta.email.is_empty() && meta.email.eq_ignore_ascii_case(&identity.email))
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

    fn current_id(&self, manifest: &Manifest) -> Option<String> {
        let (_, identity) = self.live_auth().ok().flatten()?;
        manifest
            .accounts
            .iter()
            .find(|meta| Self::matches(meta, &identity))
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

    /// 把当前登录自动收录到账号库；半写或损坏的文件静默忽略。
    pub(crate) fn sync_live(&self) -> Result<(), PlatformError> {
        let Ok(Some((auth, _))) = self.live_auth() else {
            return Ok(());
        };
        if auth_json::refresh_token(&auth).is_empty() {
            return Ok(());
        }
        self.upsert_auth(&auth, None).map(|_| ())
    }

    pub(crate) fn import_current(&self) -> Result<Account, PlatformError> {
        let (auth, _) = self.live_auth()?.ok_or(PlatformError::NotLoggedIn)?;
        self.upsert_auth(&auth, None)
    }

    pub(crate) fn upsert_auth(
        &self,
        raw: &Value,
        label: Option<&str>,
    ) -> Result<Account, PlatformError> {
        let auth = auth_json::normalize(raw)?;
        if auth_json::refresh_token(&auth).is_empty() {
            return Err(PlatformError::Message(
                "登录文件缺少刷新令牌，无法保存为可持续使用的账号。".into(),
            ));
        }
        let identity = auth_json::identity(&auth);
        if identity.account_id.is_empty() && identity.email.is_empty() {
            return Err(PlatformError::Message(
                "无法从登录文件识别账号身份，未保存。".into(),
            ));
        }
        let id = account_id_for(&identity);
        let mut manifest = self.load()?;
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            meta.email = identity.email.clone();
            meta.account_id = identity.account_id.clone();
            meta.plan_type = identity.plan_type.clone();
            if let Some(label) = label.map(str::trim).filter(|text| !text.is_empty()) {
                meta.label = label.to_owned();
            }
        } else {
            let fallback = if identity.email.is_empty() {
                let short: String = if identity.account_id.is_empty() {
                    id.chars().skip(4).take(8).collect()
                } else {
                    identity.account_id.chars().take(10).collect()
                };
                format!("Codex {short}")
            } else {
                identity.email.clone()
            };
            let label = label
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .unwrap_or(fallback);
            if label.chars().count() > 80 || label.chars().any(char::is_control) {
                return Err(PlatformError::Message(
                    "账号别名应为 1–80 个可见字符。".into(),
                ));
            }
            manifest.accounts.push(Meta {
                id: id.clone(),
                label,
                email: identity.email.clone(),
                account_id: identity.account_id.clone(),
                plan_type: identity.plan_type.clone(),
                last_ms: None,
                added_ms: now_ms(),
            });
        }
        self.write_snapshot(&id, &auth)?;
        self.save(&manifest)?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(invalid)?;
        let current = self
            .live_auth()
            .ok()
            .flatten()
            .is_some_and(|(_, live)| Self::matches(meta, &live));
        Ok(Self::view(meta, current))
    }

    pub(crate) fn read_account(
        &self,
        id: &str,
    ) -> Result<(String, auth_json::Identity, Value), PlatformError> {
        let manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter()
            .find(|m| m.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        let auth = self.read_snapshot(id)?;
        Ok((meta.label.clone(), auth_json::identity(&auth), auth))
    }

    pub(crate) fn update_auth(&self, id: &str, auth: &Value) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        if !manifest.accounts.iter().any(|m| m.id == id) {
            return Err(PlatformError::AccountNotFound);
        }
        self.write_snapshot(id, auth)?;
        let identity = auth_json::identity(auth);
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id)
            && !identity.plan_type.is_empty()
        {
            meta.plan_type = identity.plan_type;
        }
        self.save(&manifest)
    }

    pub(crate) fn rename(&self, id: &str, label: &str) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        let meta = manifest
            .accounts
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or(PlatformError::AccountNotFound)?;
        meta.label = label.trim().to_owned();
        self.save(&manifest)
    }

    pub(crate) fn mark_started(&self, id: &str) {
        let Ok(mut manifest) = self.load() else {
            return;
        };
        if let Some(meta) = manifest.accounts.iter_mut().find(|m| m.id == id) {
            meta.last_ms = Some(now_ms());
            let _ = self.save(&manifest);
        }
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
        let prefix = format!("{id}:");
        manifest
            .reset_requests
            .retain(|key, _| !key.starts_with(&prefix));
        manifest.warmups.remove(id);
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

    /// 写回本机 `~/.codex/auth.json`：备份、原子替换、读回校验，失败还原。
    pub(crate) fn write_live(&self, auth: &Value) -> Result<(), PlatformError> {
        let path = self.live_path();
        let bytes = serde_json::to_vec_pretty(auth).map_err(|_| invalid())?;
        if bytes.len() as u64 > SNAPSHOT_LIMIT {
            return Err(invalid());
        }
        let previous = fs::read(&path).ok();
        secret::write_with_backup(&path, &bytes, 3)?;
        let written = fs::read(&path).ok().is_some_and(|data| data == bytes);
        if !written {
            if let Some(previous) = previous {
                let _ = secret::write_atomic(&path, &previous);
            } else {
                let _ = fs::remove_file(&path);
            }
            return Err(PlatformError::Message(
                "写入本机 Codex 登录后校验失败，已尝试还原。".into(),
            ));
        }
        let mut manifest = self.load()?;
        if let Ok(Some((live, identity))) = self.live_auth()
            && !auth_json::refresh_token(&live).is_empty()
            && let Some(meta) = manifest
                .accounts
                .iter()
                .find(|meta| Self::matches(meta, &identity))
        {
            manifest.active_id = Some(meta.id.clone());
        }
        let _ = self.save(&manifest);
        Ok(())
    }

    pub(crate) fn export_accounts(&self) -> Result<String, PlatformError> {
        let manifest = self.load()?;
        let mut rows = Vec::new();
        for meta in &manifest.accounts {
            let Ok(auth) = self.read_snapshot(&meta.id) else {
                continue;
            };
            rows.push(serde_json::json!({
                "label": meta.label,
                "email": meta.email,
                "plan_type": meta.plan_type,
                "auth": auth,
            }));
        }
        let doc = serde_json::json!({
            "version": 1,
            "platform": "codex",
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
            Value::Object(map) if map.contains_key("accounts") => map
                .get("accounts")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| PlatformError::Message("导入文件的 accounts 格式不正确。".into()))?,
            _ => vec![value],
        };
        let mut prepared = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let number = index + 1;
            let (label, raw) = if let Some(auth) = item.get("auth").filter(|v| v.is_object()) {
                (
                    item.get("label").and_then(Value::as_str).map(str::to_owned),
                    auth.clone(),
                )
            } else if let Some(auth) = item
                .get("authJson")
                .or_else(|| item.get("auth_json"))
                .filter(|v| v.is_object())
            {
                (
                    item.get("label").and_then(Value::as_str).map(str::to_owned),
                    auth.clone(),
                )
            } else {
                (None, item)
            };
            let auth = auth_json::normalize(&raw).map_err(|_| {
                PlatformError::Message(format!("第 {number} 项不是有效的 Codex 登录。"))
            })?;
            let identity = auth_json::identity(&auth);
            if auth_json::refresh_token(&auth).is_empty()
                || (identity.account_id.is_empty() && identity.email.is_empty())
            {
                return Err(PlatformError::Message(format!(
                    "第 {number} 项缺少刷新令牌或账号身份，未导入任何账号。"
                )));
            }
            prepared.push((label, auth));
        }
        if prepared.is_empty() {
            return Err(PlatformError::Message("导入文件里没有账号。".into()));
        }
        for (label, auth) in &prepared {
            self.upsert_auth(auth, label.as_deref())?;
        }
        Ok(prepared.len())
    }

    pub(crate) fn reset_request_id(
        &self,
        account_id: &str,
        credit_id: &str,
    ) -> Result<String, PlatformError> {
        let key = format!("{account_id}:{credit_id}");
        let mut manifest = self.load()?;
        if let Some(existing) = manifest.reset_requests.get(&key) {
            return Ok(existing.clone());
        }
        let hex = secret::random_hex(16)?;
        let request = format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        );
        manifest.reset_requests.insert(key, request.clone());
        // 发送消费请求前先落盘，保证重试复用同一个请求 ID。
        self.save(&manifest)?;
        Ok(request)
    }

    pub(crate) fn clear_reset_request_id(&self, account_id: &str, credit_id: &str) {
        let key = format!("{account_id}:{credit_id}");
        if let Ok(mut manifest) = self.load()
            && manifest.reset_requests.remove(&key).is_some()
        {
            let _ = self.save(&manifest);
        }
    }

    pub(crate) fn save_warmup(
        &self,
        id: &str,
        record: Option<WarmupRecord>,
    ) -> Result<(), PlatformError> {
        let mut manifest = self.load()?;
        if !manifest.accounts.iter().any(|m| m.id == id) {
            return Err(PlatformError::AccountNotFound);
        }
        if let Some(record) = record {
            manifest.warmups.insert(id.to_owned(), record);
        } else {
            manifest.warmups.remove(id);
        }
        self.save(&manifest)
    }

    pub(crate) fn read_warmup(&self, id: &str) -> Result<Option<WarmupRecord>, PlatformError> {
        Ok(self.load()?.warmups.remove(id))
    }

    pub(crate) fn warmup_record(&self, id: &str) -> Option<WarmupRecord> {
        self.read_warmup(id).ok().flatten()
    }

    /// 全部最近一次预热成功的记录（账号 id → 记录）；供自动预热在后台线程加载排期缓存。
    pub(crate) fn successful_warmups(&self) -> BTreeMap<String, WarmupRecord> {
        let Ok(manifest) = self.load() else {
            return BTreeMap::new();
        };
        manifest
            .warmups
            .into_iter()
            .filter(|(_, record)| record.succeeded)
            .collect()
    }

    /// 格式化最近一次预热时间，供界面提示（不含凭据）。
    pub(crate) fn warmup_label(&self, account_id: &str) -> Option<String> {
        let record = self.warmup_record(account_id)?;
        let at = UNIX_EPOCH.checked_add(Duration::from_millis(record.attempted_ms))?;
        clock::local_datetime(at).map(|time| {
            if record.succeeded {
                format!("上次预热 {time} 成功")
            } else {
                format!("上次预热 {time} 未确认")
            }
        })
    }
}

/// 当前时间对应的毫秒，用于冷却判断。
pub(crate) fn now_ms_value() -> u64 {
    now_ms()
}

/// 供本机反代使用的账号候选；不实现 Debug，避免令牌进入日志。
#[derive(Clone)]
pub(crate) struct ProxyAccount {
    pub id: String,
    pub label: String,
    pub plan_type: String,
    pub account_id: String,
    pub auth: Value,
}

impl AccountStore {
    /// 按账号库顺序返回可用的桌面账号快照（含凭据原文，仅在反代进程内存中使用）。
    pub(crate) fn proxy_candidates(&self) -> Result<Vec<ProxyAccount>, PlatformError> {
        let manifest = self.load()?;
        let mut out = Vec::new();
        for meta in &manifest.accounts {
            let Ok(auth) = self.read_snapshot(&meta.id) else {
                continue;
            };
            let identity = auth_json::identity(&auth);
            out.push(ProxyAccount {
                id: meta.id.clone(),
                label: meta.label.clone(),
                plan_type: if identity.plan_type.is_empty() {
                    meta.plan_type.clone()
                } else {
                    identity.plan_type
                },
                account_id: auth_json::account_id(&auth).to_owned(),
                auth,
            });
        }
        Ok(out)
    }

    /// 刷新指定账号的登录态并返回最新 auth.json；失败返回不含凭据的错误。
    pub(crate) fn proxy_refresh(&self, id: &str, auth: &Value) -> Result<Value, PlatformError> {
        let mut next = auth.clone();
        super::desktop_api::refresh(self, id, &mut next)?;
        Ok(next)
    }

    /// 只读查询一个账号的额度窗口（令牌临近过期时照常刷新并写回），供反代“按余量”排序；
    /// 需要重新登录或读不到时返回空，不把它当成 0。
    pub(crate) fn proxy_quota(
        &self,
        id: &str,
    ) -> Result<Vec<crate::core::model::UsageWindow>, PlatformError> {
        match super::desktop_api::refresh_credits(self, id)? {
            crate::core::model::CreditsState::Usage(usage) => Ok(usage.windows),
            _ => Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-codex-store-{tag}-{}",
            secret::random_hex(6).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn auth(account_id: &str, refresh: &str) -> Value {
        json!({
            "tokens": {
                "access_token": "fixture-access",
                "id_token": "",
                "refresh_token": refresh,
                "account_id": account_id,
            }
        })
    }

    #[test]
    fn syncs_live_upserts_by_identity_and_marks_current() {
        let home = temp_home("sync");
        let live = home.join(".codex").join("auth.json");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        fs::write(&live, serde_json::to_vec(&auth("acct-1", "r1")).unwrap()).unwrap();
        let store = AccountStore::new(&home);
        store.sync_live().unwrap();
        let views = store.view_accounts().unwrap();
        assert_eq!(views.len(), 1);
        assert!(views[0].current);
        assert_eq!(views[0].source, AccountSource::Desktop);

        let updated = store
            .upsert_auth(&auth("acct-1", "r2"), Some("工作"))
            .unwrap();
        assert_eq!(updated.id, views[0].id);
        assert_eq!(updated.label, "工作");
        let second = store.upsert_auth(&auth("acct-2", "r3"), None).unwrap();
        assert_ne!(second.id, updated.id);
        let views = store.view_accounts().unwrap();
        assert_eq!(views.len(), 2);
        assert!(views.iter().find(|a| a.id == updated.id).unwrap().current);
        assert!(!views.iter().find(|a| a.id == second.id).unwrap().current);
        assert!(store.read_account("cxa-000000000000000000000000").is_err());
        assert!(store.upsert_auth(&auth("acct-3", ""), None).is_err());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn exports_and_imports_bundles_strictly_without_partial_writes() {
        let source_home = temp_home("exp-src");
        let source = AccountStore::new(&source_home);
        source
            .upsert_auth(&auth("acct-a", "ra"), Some("A"))
            .unwrap();
        source
            .upsert_auth(&auth("acct-b", "rb"), Some("B"))
            .unwrap();
        let exported = source.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"codex\""));
        assert!(exported.contains("ra") && exported.contains("rb"));

        let target_home = temp_home("exp-dst");
        let target = AccountStore::new(&target_home);
        let bad = json!({"accounts": [{"label": "ok", "auth": auth("acct-x", "rx")}, {"label": "bad", "auth": auth("acct-y", "")}]}).to_string();
        assert!(target.import_accounts(&bad).is_err());
        assert!(target.view_accounts().unwrap().is_empty());
        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        let labels: Vec<String> = target
            .view_accounts()
            .unwrap()
            .into_iter()
            .map(|a| a.label)
            .collect();
        assert!(labels.contains(&"A".to_string()) && labels.contains(&"B".to_string()));
        // 裸 auth.json 也可导入。
        assert_eq!(
            target
                .import_accounts(&auth("acct-c", "rc").to_string())
                .unwrap(),
            1
        );
        // 无法识别身份的 auth 被拒绝。
        let anonymous = json!({"tokens": {"access_token": "x", "refresh_token": "r"}}).to_string();
        assert!(target.import_accounts(&anonymous).is_err());
        let _ = fs::remove_dir_all(&source_home);
        let _ = fs::remove_dir_all(&target_home);
    }

    #[test]
    fn remove_cleans_snapshot_backups_and_reset_request_ids() {
        let home = temp_home("remove");
        let store = AccountStore::new(&home);
        let account = store.upsert_auth(&auth("acct-1", "r"), None).unwrap();
        store
            .update_auth(&account.id, &auth("acct-1", "r2"))
            .unwrap();
        let request = store.reset_request_id(&account.id, "credit-1").unwrap();
        assert_eq!(
            store.reset_request_id(&account.id, "credit-1").unwrap(),
            request
        );
        store
            .save_warmup(
                &account.id,
                Some(WarmupRecord {
                    attempted_ms: now_ms(),
                    succeeded: true,
                    opened_reset_at: Some(4_000_000_000),
                }),
            )
            .unwrap();
        assert_eq!(
            store
                .warmup_record(&account.id)
                .and_then(|record| record.opened_reset_at),
            Some(4_000_000_000)
        );
        store.remove(&account.id).unwrap();
        assert!(store.view_accounts().unwrap().is_empty());
        assert!(store.warmup_record(&account.id).is_none());
        assert!(store.read_account(&account.id).is_err());
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(store.manifest_path()).unwrap()).unwrap();
        assert!(manifest.reset_requests.is_empty());
        assert!(store.remove(&account.id).is_err());
        let _ = fs::remove_dir_all(&home);
    }
}
