//! 应用层数据类型：语义命令、后台回传结果与 UI 可读的状态。
//! 不含 Win32 句柄、密码或凭据原文。

use crate::core::{
    model::{
        Account, AutoClaimSettings, CheckinState, ClaimDecision, ClaimOffer, ClaimOutcome,
        ClaimPreparation, CreditsState, PlatformId, ResetCredit,
    },
    platform::{Installation, OAuthPrompt, PlatformError},
};
use std::{collections::BTreeMap, fmt, path::PathBuf};

/// 进行中的 OAuth 添加账号流程（只保存可展示的 URL 与阶段；授权码由界面持有）。
#[derive(Clone, Debug, Default)]
pub struct OAuthView {
    pub request: u64,
    pub url: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
}

/// 反代「账号池」的一行；只有脱敏后的账号信息与额度读数，不含凭据。
#[derive(Clone, Debug, PartialEq)]
pub struct PoolRow {
    pub id: String,
    pub label: String,
    pub plan_type: String,
    /// 是否参与反代。
    pub included: bool,
    /// 已在主界面冻结，暂不参与反代。
    pub frozen: bool,
    /// 最长窗口（通常是一周）的剩余百分比。
    pub long: Option<f64>,
    /// 次长窗口（通常是 5 小时）的剩余百分比。
    pub short: Option<f64>,
    /// 距冷却结束的秒数；不在冷却中为 None。
    pub cooldown_secs: Option<u64>,
}

/// API 反代页面视图（不含上游账号凭据）。
#[derive(Clone, Debug, Default)]
pub struct ProxyView {
    pub running: bool,
    pub port: u16,
    pub api_key: String,
    /// 账号池状态；由后台线程读取后缓存，界面帧不做账号库 I/O。
    pub pool: Vec<PoolRow>,
    /// 账号池状态最近一次读取的时间。
    pub pool_updated: Option<std::time::SystemTime>,
    /// 账号选择策略的全部选项：（存储键，界面文案），顺序即分段控件的顺序。
    pub strategies: [(&'static str, &'static str); 4],
    /// 当前账号选择策略在 `strategies` 里的下标。
    pub strategy: usize,
    pub stats: crate::proxy::StatsSnapshot,
    pub last_error: Option<String>,
}

/// 重置卡列表模态状态。
#[derive(Clone, Debug, Default)]
pub struct ResetCardsView {
    pub open: bool,
    pub loading: bool,
    pub request: u64,
    pub account_id: Option<String>,
    pub error: Option<String>,
    pub cards: Vec<ResetCredit>,
}

/// 一次性验证码参数：只在内存中传递，Debug 输出脱敏，不写入日志或状态。
#[derive(Clone, PartialEq, Eq)]
pub struct CaptchaParam(String);

impl CaptchaParam {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for CaptchaParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// 交给后台线程执行的语义命令；`request` 全局递增，用来丢弃过期结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Refresh {
        platform: PlatformId,
        request: u64,
    },
    Status {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Switch {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    /// 用户确认关闭正在运行的桌面客户端后切换并重新拉起。
    SwitchClose {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    ProfileLogin {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Claim {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    /// 活动套餐领取：核对可领性并读取验证码配置。
    PrepareClaim {
        platform: PlatformId,
        request: u64,
        account_id: String,
        plan_id: String,
    },
    /// 活动套餐领取：提交验证码参数与领取请求。
    SubmitClaim {
        platform: PlatformId,
        request: u64,
        account_id: String,
        plan_id: String,
        captcha_param: Option<CaptchaParam>,
        captcha_region: Option<String>,
    },
    /// 保存活动套餐自动领取配置。
    SaveClaimSettings {
        platform: PlatformId,
        request: u64,
        settings: AutoClaimSettings,
    },
    BatchClaim {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Remove {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Rename {
        platform: PlatformId,
        request: u64,
        account_id: String,
        label: String,
    },
    ImportCurrent {
        platform: PlatformId,
        request: u64,
    },
    AddAccount {
        platform: PlatformId,
        request: u64,
    },
    /// 用户确认关闭正在运行的客户端后添加新账号。
    AddAccountClose {
        platform: PlatformId,
        request: u64,
    },
    StartOAuth {
        platform: PlatformId,
        request: u64,
    },
    CompleteOAuth {
        platform: PlatformId,
        request: u64,
        code: String,
    },
    ExportAccounts {
        platform: PlatformId,
        request: u64,
        path: PathBuf,
    },
    ImportAccounts {
        platform: PlatformId,
        request: u64,
        path: PathBuf,
    },
    AddApiAccount {
        platform: PlatformId,
        request: u64,
        label: String,
        base_url: String,
        api_key: String,
        model: String,
    },
    Warmup {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    ListResetCredits {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    ConsumeResetCredit {
        platform: PlatformId,
        request: u64,
        account_id: String,
        credit_id: String,
    },
}

impl Command {
    pub fn platform(&self) -> PlatformId {
        match self {
            Self::Refresh { platform, .. }
            | Self::Status { platform, .. }
            | Self::Switch { platform, .. }
            | Self::SwitchClose { platform, .. }
            | Self::ProfileLogin { platform, .. }
            | Self::Claim { platform, .. }
            | Self::PrepareClaim { platform, .. }
            | Self::SubmitClaim { platform, .. }
            | Self::SaveClaimSettings { platform, .. }
            | Self::BatchClaim { platform, .. }
            | Self::Remove { platform, .. }
            | Self::Rename { platform, .. }
            | Self::ImportCurrent { platform, .. }
            | Self::AddAccount { platform, .. }
            | Self::AddAccountClose { platform, .. }
            | Self::StartOAuth { platform, .. }
            | Self::CompleteOAuth { platform, .. }
            | Self::ExportAccounts { platform, .. }
            | Self::ImportAccounts { platform, .. }
            | Self::AddApiAccount { platform, .. }
            | Self::Warmup { platform, .. }
            | Self::ListResetCredits { platform, .. }
            | Self::ConsumeResetCredit { platform, .. } => *platform,
        }
    }

    pub fn request(&self) -> u64 {
        match self {
            Self::Refresh { request, .. }
            | Self::Status { request, .. }
            | Self::Switch { request, .. }
            | Self::SwitchClose { request, .. }
            | Self::ProfileLogin { request, .. }
            | Self::Claim { request, .. }
            | Self::PrepareClaim { request, .. }
            | Self::SubmitClaim { request, .. }
            | Self::SaveClaimSettings { request, .. }
            | Self::BatchClaim { request, .. }
            | Self::Remove { request, .. }
            | Self::Rename { request, .. }
            | Self::ImportCurrent { request, .. }
            | Self::AddAccount { request, .. }
            | Self::AddAccountClose { request, .. }
            | Self::StartOAuth { request, .. }
            | Self::CompleteOAuth { request, .. }
            | Self::ExportAccounts { request, .. }
            | Self::ImportAccounts { request, .. }
            | Self::AddApiAccount { request, .. }
            | Self::Warmup { request, .. }
            | Self::ListResetCredits { request, .. }
            | Self::ConsumeResetCredit { request, .. } => *request,
        }
    }

    pub fn account_id(&self) -> Option<&str> {
        match self {
            Self::Status { account_id, .. }
            | Self::Switch { account_id, .. }
            | Self::SwitchClose { account_id, .. }
            | Self::ProfileLogin { account_id, .. }
            | Self::Claim { account_id, .. }
            | Self::PrepareClaim { account_id, .. }
            | Self::SubmitClaim { account_id, .. }
            | Self::BatchClaim { account_id, .. }
            | Self::Remove { account_id, .. }
            | Self::Rename { account_id, .. }
            | Self::Warmup { account_id, .. }
            | Self::ListResetCredits { account_id, .. }
            | Self::ConsumeResetCredit { account_id, .. } => Some(account_id),
            Self::Refresh { .. }
            | Self::ImportCurrent { .. }
            | Self::AddAccount { .. }
            | Self::AddAccountClose { .. }
            | Self::StartOAuth { .. }
            | Self::CompleteOAuth { .. }
            | Self::ExportAccounts { .. }
            | Self::ImportAccounts { .. }
            | Self::AddApiAccount { .. }
            | Self::SaveClaimSettings { .. } => None,
        }
    }
}

/// 后台任务回传的结果；与 [`Command`] 一一对应。
#[derive(Clone, Debug)]
pub enum JobResult {
    Refreshed {
        request: u64,
        installation: Result<Installation, PlatformError>,
        accounts: Result<Vec<Account>, PlatformError>,
    },
    Status {
        request: u64,
        account_id: String,
        credits: Result<CreditsState, PlatformError>,
        checkin: Result<CheckinState, PlatformError>,
        offers: Result<Vec<ClaimOffer>, PlatformError>,
    },
    ClaimPrepared {
        request: u64,
        account_id: String,
        plan_id: String,
        result: Result<ClaimPreparation, PlatformError>,
    },
    ClaimSubmitted {
        request: u64,
        account_id: String,
        plan_id: String,
        result: Result<ClaimDecision, PlatformError>,
    },
    ClaimSettingsSaved {
        request: u64,
        settings: AutoClaimSettings,
        result: Result<(), PlatformError>,
    },
    Switched {
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    },
    ProfileLogin {
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    },
    Claimed {
        request: u64,
        account_id: String,
        result: Result<ClaimOutcome, PlatformError>,
    },
    BatchClaimed {
        request: u64,
        account_id: String,
        result: Result<ClaimOutcome, PlatformError>,
        credits: Option<Result<CreditsState, PlatformError>>,
    },
    Removed {
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    },
    Renamed {
        request: u64,
        account_id: String,
        label: String,
        result: Result<(), PlatformError>,
    },
    Imported {
        request: u64,
        result: Result<Account, PlatformError>,
    },
    Added {
        request: u64,
        result: Result<(), PlatformError>,
    },
    OAuthStarted {
        request: u64,
        result: Result<OAuthPrompt, PlatformError>,
    },
    OAuthCompleted {
        request: u64,
        result: Result<Account, PlatformError>,
    },
    Exported {
        request: u64,
        result: Result<(), PlatformError>,
    },
    ImportedAccounts {
        request: u64,
        result: Result<usize, PlatformError>,
    },
    ApiAccountAdded {
        request: u64,
        result: Result<Account, PlatformError>,
    },
    ResetCredits {
        request: u64,
        account_id: String,
        result: Result<Vec<ResetCredit>, PlatformError>,
    },
    ResetCreditUsed {
        request: u64,
        account_id: String,
        result: Result<String, PlatformError>,
    },
    WarmedUp {
        request: u64,
        account_id: String,
        result: Result<String, PlatformError>,
    },
}

/// 跨线程传递的值：平台标识 + 结果（不携带窗口句柄）。
#[derive(Clone, Debug)]
pub struct PlatformEvent {
    pub platform: PlatformId,
    pub result: JobResult,
}

/// 客户端安装状态。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum InstallView {
    #[default]
    Loading,
    Present(Installation),
    Missing,
    Failed(String),
}

/// 单个账号的积分/签到/可领活动套餐查询状态。查询中与失败都不是 0 分或“已领取”。
#[derive(Clone, Debug, Default)]
pub struct StatusView {
    pub credits: CreditsState,
    pub checkin: CheckinState,
    pub checkin_at: Option<std::time::SystemTime>,
    /// 当前可领取或即将开始的活动套餐（按服务端优先级排序）。
    pub offers: Vec<ClaimOffer>,
    pub offers_error: Option<String>,
    pub loading: bool,
    /// 最近一次额度查询失败的原因；查询成功后清空。
    /// 失败期间 `credits` 保留上一次可用读数，界面据此在悬停与读屏里说明原因。
    pub credits_error: Option<String>,
}

impl StatusView {
    /// 写入一次额度查询结果。
    ///
    /// 瞬时失败（适配器返回 `Unavailable` 或直接报错）不擦掉上一次可用的积分/额度读数，
    /// 只记下失败原因，行里继续显示上次读数；「需重新登录」等明确状态照常覆盖。
    pub fn apply_credits(&mut self, result: Result<CreditsState, PlatformError>) {
        let reason = match result {
            Ok(CreditsState::Unavailable(reason)) => reason,
            Ok(value) => {
                self.credits = value;
                self.credits_error = None;
                return;
            }
            Err(error) => error.to_string(),
        };
        // 只有真实读数（积分/用量）值得保留；之前也是暂不可用等状态时照常换成新的失败提示。
        if !matches!(
            self.credits,
            CreditsState::Ready(_) | CreditsState::Usage(_)
        ) {
            self.credits = CreditsState::Unavailable(reason.clone());
        }
        self.credits_error = Some(reason);
    }
}

/// 账号级独占操作（同一账号同一时间只允许一个）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusyKind {
    Switching,
    ProfileLogin,
    Claiming,
    Removing,
    Renaming,
    Warming,
    Resetting,
}

/// 平台级独占操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalBusy {
    ClaimAll { done: usize, total: usize },
    Importing,
    Adding,
    Exporting,
    ImportingFile,
    AddingApi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Success,
    Info,
    Warning,
    Danger,
}

/// 给用户看的一条操作反馈：对象 + 结果，或出错原因 + 下一步。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

/// 单个平台对 UI 暴露的全部状态。
#[derive(Clone, Debug, Default)]
pub struct PlatformState {
    pub(crate) codex_desktop: crate::platforms::codex::desktop::Presence,
    pub(crate) codex_desktop_opening: bool,
    /// Codex 桌面/CLI 进程是否运行的刷新快照；独立 CLI 未核验时界面仍可显示「关闭并切换」。
    pub(crate) codex_running: bool,
    pub(crate) minimax: super::minimax::Status,
    pub install: InstallView,
    pub accounts: Vec<Account>,
    pub accounts_loading: bool,
    pub accounts_error: Option<String>,
    pub selected: Option<String>,
    pub statuses: BTreeMap<String, StatusView>,
    pub busy: BTreeMap<String, BusyKind>,
    pub global_busy: Option<GlobalBusy>,
    /// 平台支持时的活动套餐自动领取配置（默认关闭）。
    pub claim_settings: Option<AutoClaimSettings>,
    pub notice: Option<Notice>,
    pub oauth: Option<OAuthView>,
    pub reset_cards: ResetCardsView,
    pub(super) list_request: u64,
    /// 本次列表刷新只为重算展示副标题（如切换脱敏设置），结果到达后不自动发起状态查询。
    pub(super) relist_only: bool,
    pub(super) overview_only: bool,
    pub(super) status_requests: BTreeMap<String, u64>,
    pub(super) op_requests: BTreeMap<String, u64>,
    pub(super) global_request: u64,
    pub(super) claim_settings_request: u64,
}

impl PlatformState {
    /// 供界面判断 Codex 桌面版登记是否读取失败；不暴露平台模块类型。
    pub(crate) fn codex_desktop_read_failed(&self) -> bool {
        self.codex_desktop.read_failed()
    }
}

#[cfg(test)]
impl PlatformState {
    pub(crate) fn test_set_codex_desktop(&mut self, found: bool) {
        self.codex_desktop = if found {
            crate::platforms::codex::desktop::Presence::Found([26, 1212, 5555, 0])
        } else {
            crate::platforms::codex::desktop::Presence::Missing
        };
    }
}
