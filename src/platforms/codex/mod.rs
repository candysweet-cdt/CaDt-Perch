//! Codex CLI 国际版：账号由官方客户端管理。当前没有可信 CLI 选择与授权入口，
//! 后台探测和刷新只给手动指引；独立的只读协议层不接触真实进程或用户配置。

mod identity;
pub(crate) mod limits;
pub(crate) mod transport;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};

pub(crate) const USAGE_URL: &str =
    "https://help.openai.com/en/articles/11369540-using-codex-with-your-chatgpt-plan";
pub(crate) const USAGE_STEPS: &str = concat!(
    "在已有 Codex CLI 会话输入 /status，或在 ChatGPT 的“设置 → 用量”查看限额。",
    "请核对账号和工作区。各时间窗口分别计量，不是可相加的积分。",
);
pub(crate) const LOGIN_STEPS: &str =
    "请在官方 Codex CLI 登录或切换账号。栖木不导入登录信息，也不会切换 ChatGPT 桌面端。";

pub(crate) struct Codex;

impl Codex {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        match edition {
            Edition::International => Ok(Self),
            Edition::China => Err(PlatformError::Unavailable),
        }
    }

    /// 仅供单次、已获授权的专用连接。消费连接，不保留身份或跨查询复用旧读数。
    pub(crate) fn read_limits(
        &self,
        channel: impl transport::Channel,
    ) -> Result<limits::Snapshot, transport::ReadError> {
        transport::query(channel)
    }
}

impl Platform for Codex {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::Codex, Edition::International)
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        // PATH 里的命令或同名桌面程序不能证明是可信 CLI。
        Err(PlatformError::Message(
            "尚未连接 Codex CLI，请在官方客户端查看用量。".into(),
        ))
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        Ok(Vec::new())
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(PlatformError::Message(LOGIN_STEPS.into()))
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Message(LOGIN_STEPS.into()))
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Message(LOGIN_STEPS.into()))
    }

    fn refresh_credits(&mut self, _account_id: &str) -> Result<CreditsState, PlatformError> {
        Ok(CreditsState::Unavailable(USAGE_STEPS.into()))
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message(
            "Codex 限额重置不是签到，栖木不代为使用重置次数。".into(),
        ))
    }

    fn rename(&mut self, _account_id: &str, _label: &str) -> Result<(), PlatformError> {
        Err(PlatformError::AccountNotFound)
    }

    fn remove(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(PlatformError::AccountNotFound)
    }
}

#[cfg(test)]
mod tests;
