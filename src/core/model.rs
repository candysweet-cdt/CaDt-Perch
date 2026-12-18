//! 平台无关的展示与操作模型。不含凭据原文；敏感字段只以脱敏形式出现。

use std::{fmt, time::SystemTime};

/// 接入的平台；新增平台只在这里扩展。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlatformKind {
    WorkBuddy,
    ZCode,
    Qoder,
    MiniMax,
    Antigravity,
    Codex,
    Claude,
}

/// 同一平台的不同发行区服；凭据、域名与安装目录互相独立。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Edition {
    /// 国内版
    China,
    /// 国际版
    International,
}

/// 平台与区服的稳定标识。`key` 用于状态目录与配置，不随显示文案变化。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlatformId {
    pub kind: PlatformKind,
    pub edition: Edition,
}

impl PlatformId {
    pub const fn new(kind: PlatformKind, edition: Edition) -> Self {
        Self { kind, edition }
    }

    /// 稳定的机器键（ASCII 小写），用于状态目录与配置。
    pub const fn key(self) -> &'static str {
        match (self.kind, self.edition) {
            (PlatformKind::WorkBuddy, Edition::China) => "workbuddy-cn",
            (PlatformKind::WorkBuddy, Edition::International) => "workbuddy-intl",
            (PlatformKind::ZCode, Edition::China) => "zcode-cn",
            (PlatformKind::ZCode, Edition::International) => "zcode-intl",
            (PlatformKind::Qoder, Edition::China) => "qoder-cn",
            (PlatformKind::Qoder, Edition::International) => "qoder-intl",
            (PlatformKind::MiniMax, Edition::China) => "minimax-cn",
            (PlatformKind::MiniMax, Edition::International) => "minimax-intl",
            (PlatformKind::Antigravity, Edition::China) => "antigravity-cn",
            (PlatformKind::Antigravity, Edition::International) => "antigravity-intl",
            (PlatformKind::Codex, Edition::China) => "codex-cn",
            (PlatformKind::Codex, Edition::International) => "codex-intl",
            (PlatformKind::Claude, Edition::China) => "claude-cn",
            (PlatformKind::Claude, Edition::International) => "claude-intl",
        }
    }

    /// 平台名；区服名由 [`PlatformId::edition_label`] 提供。
    pub const fn label(self) -> &'static str {
        match self.kind {
            PlatformKind::WorkBuddy => "WorkBuddy",
            PlatformKind::ZCode => "ZCode",
            PlatformKind::Qoder => "Qoder",
            PlatformKind::MiniMax => "MiniMax Code",
            PlatformKind::Antigravity => "Antigravity",
            PlatformKind::Codex => "Codex",
            PlatformKind::Claude => "Claude",
        }
    }

    pub const fn edition_label(self) -> &'static str {
        match self.edition {
            Edition::China => "国内版",
            Edition::International => "国际版",
        }
    }
}

/// 账号来源：同一平台可能同时存在桌面账号与独立的 CLI 配置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AccountSource {
    /// 客户端自己的登录账号（当前标记、积分与签到都只适用于这类账号）。
    #[default]
    Desktop,
    /// 只保存配置引用的官方 CLI 独立配置，不推断登录、不查询积分。
    CliProfile,
}

/// 已保存账号的脱敏视图。`id` 为不透明内部标识，UI 只用它引用账号，不解析、不展示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// 别名；未改名时为昵称或企业名，可为空。
    pub label: String,
    /// 已脱敏的邮箱或手机号；拿不到时为空。
    pub detail: String,
    /// 客户端当前登录的是否就是这个账号（持久状态，不是悬停或键盘焦点）。
    pub current: bool,
    /// 上次启动该账号客户端的时间；从未记录为 None。
    pub last_started_at: Option<SystemTime>,
    /// 桌面账号还是 CLI 独立配置。
    pub source: AccountSource,
}

/// 积分汇总：各积分包剩余额度之和。
#[derive(Clone, Debug, PartialEq)]
pub struct Credits {
    /// 剩余积分；`unlimited` 为 true 时该值无意义（为 0）。
    pub total: f64,
    /// 企业账号不限量时为 true。
    pub unlimited: bool,
    pub updated_at: SystemTime,
}

/// 一次官方查询的分项结果；不与总积分或其他配置混算。
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub lines: Vec<String>,
    pub observed_at: SystemTime,
    pub valid_until: SystemTime,
    pub exhausted: bool,
}
impl Usage {
    pub fn stale(&self, now: SystemTime) -> bool {
        now < self.observed_at || now >= self.valid_until
    }
}

/// 积分读取结果。离线、未知、待重新登录都不是 0 分。
#[derive(Clone, Debug, PartialEq, Default)]
pub enum CreditsState {
    /// 尚未查询
    #[default]
    Unknown,
    /// 最近一次成功读取
    Ready(Credits),
    Usage(Usage),
    /// 登录态失效，需要用户在客户端重新登录
    NeedsLogin,
    /// 查询失败或暂不可解析；不阻断切换账号
    Unavailable(String),
}

/// 今日签到/领取状态。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum CheckinState {
    /// 尚未查询
    #[default]
    Unknown,
    /// 今日可领取
    Available,
    /// 今日已领取
    Claimed,
    /// 活动未开放或查询失败
    Unavailable,
}

/// 可领取套餐中的一项权益。
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub name: String,
    pub units: f64,
    /// `daily` / `weekly` / `monthly` / `one_time` 等服务端原值。
    pub period: String,
}

/// 活动套餐来源；用于确认回执与界面展示来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimSource {
    Billing,
    Marketing,
}

impl ClaimSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Billing => "套餐接口",
            Self::Marketing => "活动卡片",
        }
    }
}

/// 一个可领取的活动套餐。时间均为服务端 Unix 时间转换后的本机时间。
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimOffer {
    pub plan_id: String,
    pub name: String,
    pub description: String,
    pub priority: i64,
    pub grants: Vec<Grant>,
    pub starts_at: Option<SystemTime>,
    pub ends_at: Option<SystemTime>,
    pub effective_at: Option<SystemTime>,
    pub source: ClaimSource,
    pub campaign_id: Option<String>,
}

impl ClaimOffer {
    /// 活动时间内才允许提交。无开始时间视为已开始；无结束时间视为未结束。
    pub fn claimable_at(&self, now: SystemTime) -> bool {
        self.starts_at.is_none_or(|start| now >= start) && self.ends_at.is_none_or(|end| now < end)
    }

    pub fn total_units(&self) -> f64 {
        self.grants.iter().map(|grant| grant.units).sum()
    }
}

/// 验证码配置（只含公开的前端参数，不含任何账号凭据）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptchaSpec {
    pub enabled: bool,
    pub region: String,
    pub prefix: String,
    pub scene_id: String,
}

/// 准备领取：确认可领的套餐与验证码配置。
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimPreparation {
    pub offer: ClaimOffer,
    pub captcha: CaptchaSpec,
}

/// 领取成功回执；只保留下一步展示与复核所需字段。
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimReceipt {
    pub plan_id: String,
    pub name: String,
    pub source: ClaimSource,
    pub effective_at: Option<SystemTime>,
    pub ends_at: Option<SystemTime>,
    pub total_units: f64,
}

/// 一次完整领取请求的决策结果。
#[derive(Clone, Debug, PartialEq)]
pub enum ClaimDecision {
    /// 本次领取成功。
    Claimed(ClaimReceipt),
    /// 该活动已领取过（幂等视为完成，不重试）。
    AlreadyClaimed,
    /// 服务端明确不可领；文本只说明原因与下一步，不含敏感数据。
    NotAvailable(String),
    /// 验证码未通过；调用方最多换一份新验证码重试一次。
    CaptchaRejected,
}

/// 活动套餐自动领取配置；默认关闭，间隔不低于 5 分钟。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoClaimSettings {
    pub enabled: bool,
    pub interval_minutes: u64,
}

impl Default for AutoClaimSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 10,
        }
    }
}

impl AutoClaimSettings {
    pub const MIN_INTERVAL_MINUTES: u64 = 5;
    pub const MAX_INTERVAL_MINUTES: u64 = 180;

    pub fn normalized(mut self) -> Self {
        self.interval_minutes = self
            .interval_minutes
            .clamp(Self::MIN_INTERVAL_MINUTES, Self::MAX_INTERVAL_MINUTES);
        self
    }
}

/// 可用的重置卡（只读视图）。`id` 用于提交消费，不展示给用户。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetCredit {
    /// 上游卡片标识；不写入日志。
    pub id: String,
    /// 是否处于可兑换状态。
    pub available: bool,
    pub expires_at: Option<SystemTime>,
}

/// 一次领取请求的结果。重复领取按已领处理，不视为失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// 本次领取成功
    Claimed,
    /// 今日已领取（幂等）
    AlreadyClaimed,
    /// 当前没有可领的奖励
    NotAvailable,
}

/// 面向用户的操作失败：说明哪一步没完成、接下来能做什么；不含凭据或原始响应。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

fn stars(count: usize) -> String {
    "*".repeat(count)
}

/// 手机号脱敏：按字符保留前 3 位与后 4 位，中间打码；不足 8 位整体打码。
pub fn mask_phone(phone: &str) -> String {
    let chars: Vec<char> = phone.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() < 8 {
        return stars(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}{}{tail}", stars(chars.len() - 7))
}

/// 账号 ID 脱敏：保留前 3 位与后 4 位，中间固定四个星号；不足 8 位整体打码。
pub fn mask_account_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() < 8 {
        return stars(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// 邮箱脱敏：本地部分只留首字符，域名保留；缺 `@` 或本地部分为空时整体打码。
pub fn mask_email(email: &str) -> String {
    let email = email.trim();
    if email.is_empty() {
        return String::new();
    }
    let Some((local, domain)) = email.rsplit_once('@') else {
        return stars(email.chars().count());
    };
    if local.is_empty() || domain.is_empty() {
        return stars(email.chars().count());
    }
    let first: String = local.chars().take(1).collect();
    format!("{first}***@{domain}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn platform_keys_are_stable_and_unique() {
        let ids: Vec<PlatformId> = [
            PlatformKind::WorkBuddy,
            PlatformKind::ZCode,
            PlatformKind::Qoder,
            PlatformKind::MiniMax,
            PlatformKind::Antigravity,
            PlatformKind::Codex,
            PlatformKind::Claude,
        ]
        .into_iter()
        .flat_map(|kind| {
            [Edition::China, Edition::International].map(|edition| PlatformId::new(kind, edition))
        })
        .collect();
        let keys: BTreeSet<&str> = ids.iter().map(|id| id.key()).collect();
        assert_eq!(keys.len(), ids.len());
        assert!(keys.iter().all(|key| {
            key.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }));
        assert_eq!(
            PlatformId::new(PlatformKind::WorkBuddy, Edition::China).key(),
            "workbuddy-cn"
        );
        assert_eq!(
            PlatformId::new(PlatformKind::WorkBuddy, Edition::China).label(),
            "WorkBuddy"
        );
    }

    #[test]
    fn phone_masking_hides_middle_digits() {
        assert_eq!(mask_phone("13812345678"), "138****5678");
        assert_eq!(mask_phone(" 138 1234 5678 "), "138****5678");
        assert_eq!(mask_phone("12345678"), "123*5678");
        assert_eq!(mask_phone("1234567"), "*******");
        assert_eq!(mask_phone("123"), "***");
        assert_eq!(mask_phone(""), "");
    }

    #[test]
    fn account_id_masking_keeps_head_and_tail() {
        assert_eq!(mask_account_id("123456789012345678"), "123****5678");
        assert_eq!(mask_account_id(" 1234 5678 "), "123****5678");
        assert_eq!(mask_account_id("1234567"), "*******");
        assert_eq!(mask_account_id(""), "");
    }

    #[test]
    fn email_masking_keeps_only_first_character() {
        assert_eq!(mask_email("alice@example.com"), "a***@example.com");
        assert_eq!(mask_email(" 橙子@example.com "), "橙***@example.com");
        assert_eq!(mask_email("no-at-sign"), "**********");
        assert_eq!(mask_email("@example.com"), "************");
        assert_eq!(mask_email("a@"), "**");
        assert_eq!(mask_email(""), "");
    }

    #[test]
    fn unknown_states_are_not_zero_or_claimed() {
        assert_eq!(CreditsState::default(), CreditsState::Unknown);
        assert_eq!(CheckinState::default(), CheckinState::Unknown);
        assert_ne!(CheckinState::default(), CheckinState::Claimed);
    }
}
