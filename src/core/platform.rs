//! 平台适配器边界。每个平台只通过这些方法对外提供能力；
//! UI 与应用层不依赖具体平台实现，也不解析平台登录文件。

use super::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, PlatformId},
    process::ProcessError,
    secret::SecretError,
};
use std::fmt;

/// 只读探测结果：客户端版本（未知时为空）与是否正在运行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    pub version: String,
    pub running: bool,
}

/// 平台层失败分类；`Display` 给用户看，不携带凭据、完整账号或原始响应。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformError {
    /// 本机没有找到该平台的客户端。
    NotInstalled,
    /// 账号已不在列表中（可能刚被移除）。
    AccountNotFound,
    /// 客户端登录状态不完整，需要先在客户端登录。
    NotLoggedIn,
    /// 逆向接口暂不可用；探测失败即降级，不影响切换账号。
    Unavailable,
    /// 本机文件或进程操作失败。
    System,
    /// 需要附带具体下一步的短句。
    Message(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => {
                f.write_str("没有找到客户端，请确认已安装，或在设置里指定程序位置。")
            }
            Self::AccountNotFound => f.write_str("这个账号已不在列表中，请刷新后重试。"),
            Self::NotLoggedIn => f.write_str("没有完整的登录状态，请先在客户端完成登录。"),
            Self::Unavailable => f.write_str("平台接口暂时不可用，稍后再试；切换账号不受影响。"),
            Self::System => f.write_str("本机文件或进程操作没有完成，请检查权限和磁盘空间。"),
            Self::Message(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for PlatformError {}

impl From<SecretError> for PlatformError {
    fn from(error: SecretError) -> Self {
        Self::Message(error.to_string())
    }
}

impl From<ProcessError> for PlatformError {
    fn from(error: ProcessError) -> Self {
        Self::Message(error.to_string())
    }
}

/// 平台适配器。实现须分开“只读查询”与“写操作”，且积分/签到失败不能阻断切号。
pub trait Platform {
    /// 平台与区服的稳定标识。
    fn id(&self) -> PlatformId;

    /// 只读探测：是否安装、版本、是否在运行。不修改文件、不启动进程。
    fn detect(&self) -> Result<Installation, PlatformError>;

    /// 只读列出已保存账号（含“当前使用”标记），不访问网络。
    fn accounts(&self) -> Result<Vec<Account>, PlatformError>;

    /// 把客户端当前登录保存为新账号；已存在则更新快照。
    fn import_current(&mut self) -> Result<Account, PlatformError>;

    /// 切换到指定账号：确认客户端已退出 → 保留当前登录 → 写回凭据 → 请求启动；不保证在线登录。
    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError>;

    /// 查询积分（只读网络）。接口失败返回 `CreditsState::Unavailable`，不阻断其他操作。
    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError>;

    /// 查询今日签到状态（只读网络）。
    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError>;

    /// 领取今日积分/签到；已领过返回 `AlreadyClaimed`。
    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError>;

    /// 修改账号显示别名（1–80 个字符）。
    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError>;

    /// 添加账号：确认客户端已退出后准备手动登录。
    fn begin_add_account(&mut self) -> Result<(), PlatformError>;

    /// 解绑：移除已绑定记录及该账号可核实的托管快照；保留必要的解绑标记。
    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError>;
}
