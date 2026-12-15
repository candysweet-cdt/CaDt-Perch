//! 同一份 ZCode 客户端只有一个活动身份。这里只识别安装，不推断当前账号，
//! 不将查看操作指南、切换套餐或打开浏览器解释为账号切换成功。
//! 官方入口供界面响应显式点击；后台刷新不跳网页、不启动或退出客户端。

mod detect;
mod version;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};

pub(crate) const INSTALL_URL: &str = "https://zcode.z.ai/cn/docs/install";
pub(crate) const LOGIN_URL: &str = "https://zcode.z.ai/cn/docs/configuration";
pub(crate) const USAGE_URL: &str = "https://zcode.z.ai/cn/docs/usage-stats";
pub(crate) const HELP_URL: &str = "https://zcode.z.ai/cn/docs/qa";

pub(crate) const LOGIN_STEPS: &str = concat!(
    "从开始菜单打开 ZCode。换号或切区前，先保存任务并退出当前账号。",
    "在登录页确认已选中国区（英文界面也可切换），再点“浏览器授权登录”。",
    "关联 BigModel 权益请使用相同手机号，授权后回到客户端核对账号。",
);
pub(crate) const USAGE_STEPS: &str = concat!(
    "在 ZCode 的“设置 → 使用统计”选择个人套餐或组织名称，查看剩余比例和重置时间。",
    "“应用用量”只统计本机消耗。同一账号换套餐用“设置 → 模型设置 → 连接方式”，无需退出。",
);
const REWARD_STEPS: &str = concat!(
    "栖木不能确认或代领 ZCode 活动奖励。",
    "请在客户端的“设置 → 模型设置 → Start Plan”查看体验套餐，其他活动以官方通知为准。",
);

pub(crate) struct ZCode {
    /// 表示用户选择的目标区服，不表示当前登录地，不能从界面语言推断。
    edition: Edition,
}

impl ZCode {
    pub(crate) const fn new(edition: Edition) -> Self {
        Self { edition }
    }

    fn manual_login(&self) -> PlatformError {
        let steps = match self.edition {
            Edition::China => LOGIN_STEPS,
            Edition::International => concat!(
                "从开始菜单打开 ZCode。换号或切区前，先保存任务并退出当前账号。",
                "在登录页确认已选全球站（Switch to Global），用浏览器授权后回到客户端核对账号。",
            ),
        };
        PlatformError::Message(steps.into())
    }
}

impl Platform for ZCode {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::ZCode, self.edition)
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        detect::installed_client()
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        // 空列表只表示栖木没有保存身份；不能据此判断客户端已退出。
        Ok(Vec::new())
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(PlatformError::Message(
            "栖木不导入 ZCode 的登录信息，请在客户端核对当前账号。".into(),
        ))
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(self.manual_login())
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(self.manual_login())
    }

    fn refresh_credits(&mut self, _account_id: &str) -> Result<CreditsState, PlatformError> {
        Ok(CreditsState::Unavailable(USAGE_STEPS.into()))
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        // 无法查询资格与“官方确认今天没有奖励”是两个不同结果。
        Err(PlatformError::Message(REWARD_STEPS.into()))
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
