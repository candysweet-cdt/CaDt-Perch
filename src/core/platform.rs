//! 平台适配器边界。每个平台只通过这些方法对外提供能力；
//! UI 与应用层不依赖具体平台实现，也不解析平台登录文件。

use super::{
    model::{
        Account, AutoClaimSettings, CheckinState, ClaimDecision, ClaimOffer, ClaimOutcome,
        ClaimPreparation, CreditsState, PlatformId, ResetCredit, ResetProbe,
    },
    process::ProcessError,
    secret::SecretError,
};
use std::fmt;

/// 官方 OAuth 授权入口：只展示固定 URL；不包含 verifier/state 等临时秘密。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthPrompt {
    pub url: String,
}

/// 只读探测结果：客户端版本（未知时为空）与是否正在运行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    pub version: String,
    pub running: bool,
}

/// 调度只按失败原因决定复查时机，是否允许发送仍由平台核实。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryReason {
    Network,
    WarmupIdle,
    WarmupUncertain,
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
    /// 平台明确要求限流；不得在本次任务内重试或继续批量处理。
    RateLimited,
    /// 本机文件或进程操作失败。
    System,
    /// 重置卡已尝试提交，结果无法确认；不得自动重试。
    ResetUncertain(&'static str),
    Retry(RetryReason, String),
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
            Self::RateLimited => f.write_str("请求受限，请稍后再试。"),
            Self::System => f.write_str("本机文件或进程操作没有完成，请检查权限和磁盘空间。"),
            Self::ResetUncertain(message) => f.write_str(message),
            Self::Retry(_, message) | Self::Message(message) => f.write_str(message),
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

    /// 可选：在用户确认关闭正在运行的客户端后切换并重新拉起；默认不支持。
    fn close_and_switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：开启指定隔离配置的官方授权；不得断言授权已完成。
    fn begin_profile_login(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 查询积分（只读网络）。接口失败返回 `CreditsState::Unavailable`，不阻断其他操作。
    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError>;

    /// 查询今日签到状态（只读网络）。
    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError>;

    /// 领取今日积分/签到；已领过返回 `AlreadyClaimed`。
    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError>;

    /// 可选：查询该账号当前可领/即将开始的活动套餐。
    fn claim_offers(&mut self, _account_id: &str) -> Result<Vec<ClaimOffer>, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：准备领取指定活动套餐（重新核对可领性并返回验证码配置）。
    fn prepare_claim(
        &mut self,
        _account_id: &str,
        _plan_id: &str,
    ) -> Result<ClaimPreparation, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：提交一次活动套餐领取；验证码参数为空表示无需验证码。
    fn submit_claim(
        &mut self,
        _account_id: &str,
        _plan_id: &str,
        _captcha_param: Option<&str>,
        _captcha_region: Option<&str>,
    ) -> Result<ClaimDecision, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：读取活动套餐自动领取配置。
    fn claim_settings(&self) -> Result<AutoClaimSettings, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：保存活动套餐自动领取配置。
    fn set_claim_settings(&mut self, _settings: AutoClaimSettings) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 修改账号显示别名（1–80 个字符）。
    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError>;

    /// 添加账号：确认客户端已退出后准备手动登录。
    fn begin_add_account(&mut self) -> Result<(), PlatformError>;

    /// 可选：在用户确认关闭正在运行的客户端后准备添加新账号；默认不支持。
    fn close_and_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 解绑：移除已绑定记录及该账号可核实的托管快照；保留必要的解绑标记。
    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError>;

    /// 可选：导出账号库为 JSON 文本（含凭据，仅在用户确认后写出）。
    fn export_accounts(&self) -> Result<String, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：从 JSON 文本导入账号，返回新增或更新的数量。
    fn import_accounts(&mut self, _payload: &str) -> Result<usize, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：开始一次 OAuth 授权，返回授权 URL（临时 verifier/state 留在适配器内存）。
    fn start_oauth_login(&mut self) -> Result<OAuthPrompt, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：提交回调地址或授权码完成 OAuth，并保存新账号（不切换当前登录）。
    fn complete_oauth_login(&mut self, _code: &str) -> Result<Account, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：保存并验证一个 API Key 账号（Claude 等支持 Base URL 的平台）。
    fn add_api_account(
        &mut self,
        _label: &str,
        _base_url: &str,
        _api_key: &str,
        _model: &str,
    ) -> Result<Account, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 只读检测周窗口和重置卡；weekly_only 时不请求卡列表。
    fn reset_probe(&mut self, _account_id: &str, _weekly_only: bool) -> ResetProbe {
        ResetProbe::default()
    }

    /// 可选：查询该账号可用的重置卡。
    fn list_reset_credits(&mut self, _account_id: &str) -> Result<Vec<ResetCredit>, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：使用一张重置卡（提交前重新核对状态；结果不确定时不得重试）。
    fn consume_reset_credit(
        &mut self,
        _account_id: &str,
        _credit_id: &str,
    ) -> Result<String, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    /// 可选：发送一次最小请求预热账号（可能真实消耗额度；手动触发可绕过冷却）。
    fn warmup(&mut self, _account_id: &str) -> Result<String, PlatformError> {
        Err(PlatformError::Unavailable)
    }
}
