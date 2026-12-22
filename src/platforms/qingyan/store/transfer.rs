//! 智谱清言账号库的导出/导入文本（含明文令牌；风险提示由应用层负责）。
//! 导入时校验格式、令牌可解码且与账号标识一致，不把令牌写进错误文案。

use super::{AccountStore, Credentials, MAX_LABEL_CHARS, default_label, identity, validate_label};
use crate::core::platform::PlatformError;
use serde::{Deserialize, Serialize};

pub(super) const EXPORT_FORMAT: &str = "cadt-perch-qingyan-accounts";
pub(super) const EXPORT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    accounts: Vec<ExportAccount>,
}

#[derive(Serialize, Deserialize)]
struct ExportAccount {
    uid: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    nickname: String,
    #[serde(default)]
    detail: String,
    token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exp: Option<u64>,
}

impl AccountStore {
    /// 导出全部已绑定账号。
    pub fn export_text(&self) -> Result<String, PlatformError> {
        let mut accounts = Vec::new();
        for meta in self.list_metas() {
            let credentials = self.snapshot(&meta.key).map_err(|_| {
                PlatformError::Message("有账号快照损坏或缺失，无法完整导出。".into())
            })?;
            let label = if meta.label.trim().is_empty() {
                default_label(&credentials.nickname)
            } else {
                meta.label.clone()
            };
            accounts.push(ExportAccount {
                uid: credentials.uid,
                label,
                nickname: credentials.nickname,
                detail: credentials.detail,
                token: credentials.token,
                refresh_token: credentials.refresh_token,
                exp: credentials.exp,
            });
        }
        let file = ExportFile {
            format: EXPORT_FORMAT.to_owned(),
            version: EXPORT_VERSION,
            accounts,
        };
        serde_json::to_string_pretty(&file)
            .map_err(|_| PlatformError::Message("无法导出智谱清言账号。".into()))
    }

    pub fn import_text(&self, payload: &str) -> Result<usize, PlatformError> {
        let file: ExportFile = serde_json::from_str(payload).map_err(|_| {
            PlatformError::Message("导入内容不是有效的智谱清言账号导出文件。".into())
        })?;
        if file.format != EXPORT_FORMAT || file.version != EXPORT_VERSION {
            return Err(PlatformError::Message(
                "导入内容不是受支持的智谱清言账号导出格式。".into(),
            ));
        }
        let _guard = self.acquire_lock()?;
        let mut changed = 0usize;
        for account in file.accounts {
            let uid = account.uid.trim().to_owned();
            let token = account.token.trim().to_owned();
            if uid.is_empty() || token.is_empty() || uid.chars().any(char::is_control) {
                return Err(PlatformError::Message(
                    "导入内容里有账号缺少有效标识或凭据。".into(),
                ));
            }
            let claims = identity::decode_claims(&token).map_err(|_| {
                PlatformError::Message("导入内容里有账号的登录凭据无法识别。".into())
            })?;
            if claims.guest {
                return Err(PlatformError::Message(
                    "导入内容包含访客登录凭据，无法作为账号导入。".into(),
                ));
            }
            if claims.uid.as_deref() != Some(uid.as_str()) {
                return Err(PlatformError::Message(
                    "导入内容里有账号的凭据与账号标识不一致。".into(),
                ));
            }
            let label = account.label.trim();
            if !label.is_empty() {
                validate_label(label)?;
            }
            let nickname = if account.nickname.trim().is_empty() {
                claims.nickname
            } else {
                account
                    .nickname
                    .trim()
                    .chars()
                    .take(MAX_LABEL_CHARS)
                    .collect()
            };
            let detail = if account.detail.trim().is_empty() {
                claims.detail
            } else {
                account.detail.trim().chars().take(128).collect()
            };
            let credentials = Credentials {
                uid: uid.clone(),
                nickname,
                detail,
                token,
                refresh_token: account
                    .refresh_token
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty()),
                exp: account.exp.or(claims.exp),
            };
            let key = identity::key_for(&uid)?;
            let existing = self.read_meta(&self.meta_path(&key));
            let same_secret = self.sealed_snapshot_unchanged(&key, &credentials);
            let effective_label = if label.is_empty() {
                existing
                    .as_ref()
                    .map(|meta| meta.label.trim().to_owned())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| default_label(&credentials.nickname))
            } else {
                label.to_owned()
            };
            let label_changed = existing
                .as_ref()
                .is_some_and(|meta| !meta.unbound && meta.label != effective_label);
            let needs_write = !same_secret || existing.as_ref().is_none_or(|meta| meta.unbound);
            if !needs_write && !label_changed {
                continue;
            }
            if self
                .save_credentials_locked(
                    &credentials,
                    (!effective_label.is_empty()).then_some(effective_label.as_str()),
                    true,
                )?
                .is_some()
            {
                changed += 1;
            }
        }
        Ok(changed)
    }
}
