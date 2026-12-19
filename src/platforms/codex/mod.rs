//! Codex 国际版：只在用户选择添加或打开配置时启动独立的官方 CLI。
//! 配置不是账号，栖木不接管登录；只读用量协议与进程启动完全隔离。

pub(crate) mod account_store;
mod auth_json;
pub(crate) mod bind;
pub(crate) mod desktop;
mod desktop_api;
mod desktop_switch;
mod identity;
mod install;
pub(crate) mod limits;
mod probe;
mod profiles;
mod project_switch;
mod terminal;
pub(crate) mod transport;

use crate::core::{
    model::{
        Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind,
        ResetCredit,
    },
    platform::{Installation, OAuthPrompt, Platform, PlatformError},
    secret,
};
use std::path::{Path, PathBuf};

const ID: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);

/// 反代向上游声明使用的 Codex 客户端标识版本（与已核验独立 CLI 版本一致）。
pub(crate) const CLIENT_VERSION: &str = install::VERSION;

pub(crate) const INSTALL_URL: &str = "https://learn.chatgpt.com/docs/codex/cli";
pub(crate) const USAGE_URL: &str =
    "https://help.openai.com/en/articles/11369540-using-codex-with-your-chatgpt-plan";
pub(crate) const USAGE_STEPS: &str = concat!(
    "在已有 Codex CLI 会话输入 /status，或在 ChatGPT 的“设置 → 用量”查看限额。",
    "请核对账号和工作区。各时间窗口分别计量，不是可相加的积分。",
);
pub(crate) const LOGIN_STEPS: &str =
    "请添加独立 Codex CLI 配置，在官方界面登录后输入 /status 核对。不切换桌面端或默认终端。";

type Runner = Box<dyn FnMut(terminal::Request) -> Result<(), PlatformError> + Send>;

/// 界面刷新时记录 Codex 桌面/CLI 进程是否在运行；不依赖独立 CLI 是否已核验。
pub(crate) fn running() -> bool {
    desktop_switch::running()
}

pub(crate) struct Codex {
    user: Option<PathBuf>,
    cli: install::Cli,
    run: Runner,
    probe: probe::Reader,
    pending_oauth: Option<desktop_api::PendingOAuth>,
}

impl Codex {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        match edition {
            Edition::International => Ok(Self {
                user: terminal::user().ok(),
                cli: install::Cli::default(),
                run: Box::new(terminal::start),
                probe: probe::read,
                pending_oauth: None,
            }),
            Edition::China => Err(PlatformError::Unavailable),
        }
    }

    fn user(&self) -> Result<&Path, PlatformError> {
        self.user.as_deref().ok_or(PlatformError::System)
    }

    fn store(&self) -> Result<account_store::AccountStore, PlatformError> {
        Ok(account_store::AccountStore::new(self.user()?))
    }

    fn desktop_id(&self, account_id: &str) -> bool {
        account_id.starts_with("cxa-")
    }

    fn launch(&mut self, selected: Option<&str>) -> Result<(), PlatformError> {
        let user = self.user()?;
        let cli = self.cli.verified(user)?;
        let mut store = profiles::Store::edit(user)?;
        let id = if let Some(id) = selected {
            store.find(id)?;
            id.to_owned()
        } else {
            format!("cdx-{}", secret::random_hex(12)?)
        };
        let new = selected.is_none();
        let session = profiles::Session::open(user, &id, new)?;
        let request = terminal::Request::new(&cli.path, user, &session.home, &session.work)?;
        // 启动前先保存配置引用，避免用户在已启动的 CLI 中登录后找不到入口。
        if new {
            store.add(&id)?;
        }
        if let Err(error) = (self.run)(request) {
            if new {
                store.remove(&id)?;
            }
            return Err(error);
        }
        store.mark_started(&id);
        Ok(())
    }

    /// 仅供单次、已获授权的专用连接。消费连接，不保留身份或跨查询复用旧读数。
    #[cfg(test)]
    pub(crate) fn read_limits(
        &self,
        channel: impl transport::Channel,
    ) -> Result<limits::Snapshot, transport::ReadError> {
        transport::query(channel)
    }
}

impl Platform for Codex {
    fn id(&self) -> PlatformId {
        ID
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        // 检测和启动各自验证；不让之前的检测结果替代本次启动校验。
        self.cli.verified(self.user()?)?;
        Ok(Installation {
            version: install::VERSION.into(),
            running: desktop_switch::running(),
        })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let user = self.user()?;
        let store = account_store::AccountStore::new(user);
        // 当前登录自动收录；半写或损坏的 auth.json 静默忽略，不影响已保存账号。
        let _ = store.sync_live();
        let mut list = store.view_accounts()?;
        list.extend(profiles::list(user)?);
        Ok(list)
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let store = self.store()?;
        store.import_current().map_err(|error| match error {
            PlatformError::NotLoggedIn => {
                PlatformError::Message("没有找到本机 Codex 登录，请先在官方客户端登录。".into())
            }
            other => other,
        })
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            let preserve = crate::core::settings::load().codex_preserve_sessions;
            return desktop_switch::switch(&self.store()?, account_id, false, preserve);
        }
        self.launch(Some(account_id))
    }

    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            let preserve = crate::core::settings::load().codex_preserve_sessions;
            return desktop_switch::switch(&self.store()?, account_id, true, preserve);
        }
        Err(PlatformError::Unavailable)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        self.launch(None)
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        if self.desktop_id(account_id) {
            return desktop_api::refresh_credits(&self.store()?, account_id);
        }
        let user = self.user()?;
        if !profiles::list(user)?.iter().any(|a| a.id == account_id) {
            return Err(PlatformError::AccountNotFound);
        }
        let session = profiles::Session::open(user, account_id, false)?;
        let image = self.cli.verified(user)?;
        Ok(match (self.probe)(&image.path, user, &session) {
            Ok(snapshot) => {
                CreditsState::Usage(probe::view(snapshot, std::time::SystemTime::now()))
            }
            Err(transport::ReadError::NeedsLogin) => CreditsState::NeedsLogin,
            Err(err) => CreditsState::Unavailable(probe::explain(err).into()),
        })
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message(
            "Codex 限额重置不是签到，栖木不代为使用重置次数。".into(),
        ))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            return self.store()?.rename(account_id, label);
        }
        profiles::Store::edit(self.user()?)?.rename(account_id, label)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            return self.store()?.remove(account_id);
        }
        profiles::Store::edit(self.user()?)?.remove(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store()?.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store()?.import_accounts(payload)
    }

    fn start_oauth_login(&mut self) -> Result<OAuthPrompt, PlatformError> {
        let _ = self.user()?;
        let (prompt, pending) = desktop_api::oauth_start()?;
        self.pending_oauth = Some(pending);
        Ok(prompt)
    }

    fn complete_oauth_login(&mut self, code: &str) -> Result<Account, PlatformError> {
        let pending = self.pending_oauth.take().ok_or_else(|| {
            PlatformError::Message("没有正在进行的登录，请重新开始添加账号。".into())
        })?;
        let store = self.store()?;
        desktop_api::oauth_complete(&store, pending, code)
    }

    fn list_reset_credits(&mut self, account_id: &str) -> Result<Vec<ResetCredit>, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "重置卡只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::list_reset_credits(&self.store()?, account_id)
    }

    fn consume_reset_credit(
        &mut self,
        account_id: &str,
        credit_id: &str,
    ) -> Result<String, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "重置卡只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::consume_reset_credit(&self.store()?, account_id, credit_id)
    }

    fn warmup(&mut self, account_id: &str) -> Result<String, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "预热只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::warmup(&self.store()?, account_id)
    }
}

#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod tests;
