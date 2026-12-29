//! Claude（Claude Code）账号管理：OAuth 凭据快照切换、API Key 账户的环境变量切换、
//! 额度窗口查询与令牌刷新。只改 `.credentials.json` 的 claudeAiOauth 与 `settings.json` 的 env 关键键。

mod live;
mod oauth;
mod paths;
mod remote;
mod store;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, OAuthPrompt, Platform, PlatformError},
};
use std::path::{Path, PathBuf};
use store::{AccountStore, Secret, expires_soon_ms, now_ms_value};

const ID: PlatformId = PlatformId::new(PlatformKind::Claude, Edition::International);

pub(crate) struct Claude {
    user: Option<PathBuf>,
    pending_oauth: Option<oauth::PendingOAuth>,
}

fn no_login() -> PlatformError {
    PlatformError::Message(
        "没有找到本机 Claude Code 登录。请先在官方客户端完成登录，或导入账号 JSON。".into(),
    )
}

impl Claude {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        match edition {
            Edition::International => Ok(Self {
                user: paths::home().ok(),
                pending_oauth: None,
            }),
            Edition::China => Err(PlatformError::Unavailable),
        }
    }

    fn user(&self) -> Result<&Path, PlatformError> {
        self.user.as_deref().ok_or(PlatformError::System)
    }

    fn store(&self) -> Result<AccountStore, PlatformError> {
        Ok(AccountStore::new(self.user()?))
    }
}

impl Platform for Claude {
    fn id(&self) -> PlatformId {
        ID
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        let _ = self.user()?;
        // 账号文件与 Claude Code 配置同目录；是否安装客户端不阻止管理已保存的账号。
        Ok(Installation {
            version: "Claude Code".into(),
            running: false,
        })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let store = self.store()?;
        let _ = store.sync_live();
        store.view_accounts()
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let store = self.store()?;
        store.import_current().map_err(|error| match error {
            PlatformError::NotLoggedIn => no_login(),
            other => other,
        })
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let store = self.store()?;
        let (_, secret) = store.read_account(account_id)?;
        let secret = match secret {
            Secret::OAuth(credentials) => {
                let credentials = if expires_soon_ms(&credentials, now_ms_value()) {
                    remote::renew(&store, account_id, &credentials)?
                } else {
                    credentials
                };
                Secret::OAuth(credentials)
            }
            api => api,
        };
        live::activate(self.user()?, &secret)?;
        store.mark_started(account_id);
        Ok(())
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        remote::fetch_usage(&self.store()?, account_id)
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message("Claude 没有每日签到领取。".into()))
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Message(
            "请使用「添加账号」选择 OAuth 授权或 API Key 账户。".into(),
        ))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store()?.rename(account_id, label)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store()?.remove(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store()?.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store()?.import_accounts(payload)
    }

    fn start_oauth_login(&mut self) -> Result<OAuthPrompt, PlatformError> {
        let _ = self.user()?;
        let (prompt, pending) = oauth::start()?;
        self.pending_oauth = Some(pending);
        Ok(prompt)
    }

    fn complete_oauth_login(&mut self, code: &str) -> Result<Account, PlatformError> {
        let pending = self.pending_oauth.clone().ok_or_else(|| {
            PlatformError::Message("没有正在进行的登录，请重新开始添加账号。".into())
        })?;
        let account = oauth::complete(&self.store()?, pending, code)?;
        // 只有兑换成功才结束这次登录：失败时保留 state 与 verifier，同一弹窗可以继续重试。
        self.pending_oauth = None;
        Ok(account)
    }

    fn add_api_account(
        &mut self,
        label: &str,
        base_url: &str,
        api_key: &str,
        model: &str,
    ) -> Result<Account, PlatformError> {
        remote::test_api_connection(base_url, api_key)?;
        self.store()?.add_api(
            (!label.trim().is_empty()).then_some(label),
            base_url,
            api_key,
            model,
        )
    }

    fn warmup(&mut self, _account_id: &str) -> Result<String, PlatformError> {
        Err(PlatformError::Message(
            "Claude 暂不提供预热；可在客户端发起一次对话激活窗口。".into(),
        ))
    }
}
