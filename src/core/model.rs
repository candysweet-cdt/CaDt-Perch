//! 平台无关的展示与操作模型。不含凭据原文；敏感字段只以脱敏形式出现。

use std::{fmt, time::SystemTime};

/// 接入的平台；新增平台只在这里扩展。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlatformKind {
    WorkBuddy,
    ZCode,
    Qoder,
    MiniMax,
    Codex,
    Antigravity,
    Claude,
    /// 智谱清言（chatglm.cn），与 ZCode（智谱编程）区分。
    ZhipuQingyan,
    /// TRAE 中国版（字节）。
    Trae,
    /// 豆包工作 / 豆包电脑版（字节）。
    DoubaoWork,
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
            (PlatformKind::ZhipuQingyan, Edition::China) => "zhipu-qingyan-cn",
            (PlatformKind::ZhipuQingyan, Edition::International) => "zhipu-qingyan-intl",
            (PlatformKind::Trae, Edition::China) => "trae-cn",
            (PlatformKind::Trae, Edition::International) => "trae-intl",
            (PlatformKind::DoubaoWork, Edition::China) => "doubao-work-cn",
            (PlatformKind::DoubaoWork, Edition::International) => "doubao-work-intl",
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
            PlatformKind::ZhipuQingyan => "智谱清言",
            PlatformKind::Trae => "TRAE",
            PlatformKind::DoubaoWork => "豆包工作",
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

/// 同一客户端内的登录认证入口（例如 ZCode 共用一个桌面版本，但可分别通过
/// BigModel / Z.ai / Z.ai 中国站授权）。用于账号行徽标与跨入口切换时的界面设置对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthPlatform {
    BigModel,
    Zai,
    ZaiCn,
}

impl AuthPlatform {
    /// 配置文件中的 `oauth:active_provider` 取值到登录入口的映射。
    pub fn from_provider(provider: &str) -> Option<Self> {
        match provider.trim() {
            "bigmodel" => Some(Self::BigModel),
            "zai" => Some(Self::Zai),
            "zai_cn" => Some(Self::ZaiCn),
            _ => None,
        }
    }

    /// 界面上的短徽标名称（与官方客户端显示名一致）。
    pub const fn label(self) -> &'static str {
        match self {
            Self::BigModel => "BigModel",
            Self::Zai => "Z.ai",
            Self::ZaiCn => "Z.ai (CN)",
        }
    }

    /// 客户端 `setting.json` 的 `providerFamilyDomain`：Z.ai 使用 `zai`，
    /// BigModel 与 Z.ai 中国站都归入 `bigmodel` 家族。
    pub const fn family_domain(self) -> &'static str {
        match self {
            Self::BigModel | Self::ZaiCn => "bigmodel",
            Self::Zai => "zai",
        }
    }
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
    /// 同一客户端内的登录认证入口（如 ZCode 的 BigModel / Z.ai）；其他平台或未知为 None。
    pub auth_platform: Option<AuthPlatform>,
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

/// 一个额度窗口的结构化读数。文本行只在查询那一刻写死重置时间，
/// 这里保留原始数值，供界面每帧换算倒计时、记录历史曲线与反代按余量排序。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageWindow {
    /// 窗口名称，如“5 小时窗口”“本周”；用作历史曲线的图例。
    pub label: String,
    /// 对应 `lines` 里的行下标。一行可以对应多个窗口（MiniMax 把 5 小时与本周合在一行）。
    pub line: usize,
    /// 剩余百分比（0–100）；接口没有给出读数时为 None。
    pub remaining_percent: Option<f64>,
    /// 该窗口不限量。
    pub unlimited: bool,
    /// 窗口长度（秒）；接口未给出时为 None。
    pub seconds: Option<u64>,
    /// 窗口重置时间；接口不返回时为 None。
    pub resets_at: Option<SystemTime>,
    /// 展示时沿用“已用 N%”而不是“剩余 N%”（Claude 官方口径）。
    pub show_used: bool,
}

/// 一次官方查询的分项结果；不与总积分或其他配置混算。
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub lines: Vec<String>,
    /// `lines` 的结构化形式，通过 [`UsageWindow::line`] 指回对应的行；
    /// 没有对应窗口的行（如“计划类型：Plus”）只保留文本。
    pub windows: Vec<UsageWindow>,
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
    /// 已领取的套餐尚未到生效时间（如待生效的限时礼包），当前没有可用额度。
    Pending(SystemTime),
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

/// 周窗口和重置卡独立读取；只有明确返回空列表时 cards 才是 Some(vec![])。
#[derive(Default)]
pub struct ResetProbe {
    pub week: Option<WeeklyReading>,
    pub cards: Option<Vec<ResetCredit>>,
    pub needs_login: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct WeeklyReading {
    pub plan: String,
    /// 剩余百分比（0–100）。
    pub remaining: f64,
    /// 服务端窗口重置时间（Unix 秒）。
    pub reset: u64,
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

/// 界面是否对账号联系方式脱敏：默认开启；设置页可关闭。只影响展示值，不改动存储或凭据。
static MASK_CONTACTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 当前是否脱敏（默认 `true`）。
pub fn masking() -> bool {
    MASK_CONTACTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// 切换脱敏开关；持久化由应用层负责，这里只改运行期展示策略。
pub fn set_masking(on: bool) {
    MASK_CONTACTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// 手机号脱敏：按字符保留前 3 位与后 4 位，中间打码；不足 8 位整体打码。关闭脱敏时返回去空白的原值。
pub fn mask_phone(phone: &str) -> String {
    phone_for_display(phone, masking())
}

fn phone_for_display(phone: &str, masked: bool) -> String {
    let chars: Vec<char> = phone.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return String::new();
    }
    if !masked {
        return chars.into_iter().collect();
    }
    if chars.len() < 8 {
        return stars(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}{}{tail}", stars(chars.len() - 7))
}

/// 账号 ID 脱敏：保留前 3 位与后 4 位，中间固定四个星号；不足 8 位整体打码。关闭脱敏时返回原值。
pub fn mask_account_id(id: &str) -> String {
    account_id_for_display(id, masking())
}

fn account_id_for_display(id: &str, masked: bool) -> String {
    let chars: Vec<char> = id.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return String::new();
    }
    if !masked {
        return chars.into_iter().collect();
    }
    if chars.len() < 8 {
        return stars(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// 上游给纯手机号注册账号的占位邮箱域名（ZCode 本机实测为 `<手机号>@phone.local`）。
const PHONE_PLACEHOLDER_DOMAIN: &str = "phone.local";

/// 邮箱脱敏：本地部分保留首字符与末字符、中间打码，域名保留；缺 `@` 或本地部分为空时整体打码。
/// 本地部分只有 1 个字符时整段打码（`a***@example.com`），避免把唯一字符原样露出。
/// 占位域名下的纯数字本地部分（即手机号）按手机号脱敏，避免露出无意义的 `@phone.local`。
/// 关闭脱敏时：占位域名仍只显示手机号（完整号码），其余返回完整邮箱。
pub fn mask_email(email: &str) -> String {
    email_for_display(email, masking())
}

fn email_for_display(email: &str, masked: bool) -> String {
    let email = email.trim();
    if email.is_empty() {
        return String::new();
    }
    let Some((local, domain)) = email.rsplit_once('@') else {
        return if masked {
            stars(email.chars().count())
        } else {
            email.to_string()
        };
    };
    if local.is_empty() || domain.is_empty() {
        return if masked {
            stars(email.chars().count())
        } else {
            email.to_string()
        };
    }
    if domain.eq_ignore_ascii_case(PHONE_PLACEHOLDER_DOMAIN)
        && local.chars().all(|c| c.is_ascii_digit())
    {
        return phone_for_display(local, masked);
    }
    if !masked {
        return format!("{local}@{domain}");
    }
    let chars: Vec<char> = local.chars().collect();
    let first = chars[0];
    if chars.len() == 1 {
        return format!("{first}***@{domain}");
    }
    let last = chars[chars.len() - 1];
    format!("{first}***{last}@{domain}")
}

/// 账号副标题展示：适配器给出原文（邮箱、手机号、`ID <账号 ID>` 或普通文字），
/// 这里按是否脱敏决定展示值。普通文字（如「API Key · 模型」）原样返回。
pub fn detail_text(raw: &str, masked: bool) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(id) = raw.strip_prefix("ID ") {
        return format!("ID {}", account_id_for_display(id, masked));
    }
    if raw.contains('@') {
        return email_for_display(raw, masked);
    }
    let phone_like = raw.chars().any(|c| c.is_ascii_digit())
        && raw
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | ' '));
    if phone_like {
        return phone_for_display(raw, masked);
    }
    raw.to_string()
}

/// 账号展示名：与账号列表标题口径一致——名称（别名，或作为名称保存的邮箱/手机号）原样显示，
/// 只有名称为空时才回退到副标题并由 [`detail_text`] 决定是否脱敏。
/// 避免同一账号在列表里显完整邮箱、在选项胶囊里却被当成副标题打码。
pub fn account_title(label: &str, detail: &str, masked: bool) -> String {
    let label = label.trim();
    if !label.is_empty() {
        return label.to_owned();
    }
    detail_text(detail, masked)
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
            PlatformKind::ZhipuQingyan,
            PlatformKind::Trae,
            PlatformKind::DoubaoWork,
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
    fn email_masking_keeps_first_and_last_character() {
        assert_eq!(mask_email("alice@example.com"), "a***e@example.com");
        assert_eq!(mask_email(" 橙子@example.com "), "橙***子@example.com");
        assert_eq!(mask_email("a@example.com"), "a***@example.com");
        assert_eq!(mask_email("no-at-sign"), "**********");
        assert_eq!(mask_email("@example.com"), "************");
        assert_eq!(mask_email("a@"), "**");
        assert_eq!(mask_email(""), "");
    }

    #[test]
    fn placeholder_phone_email_is_masked_as_a_phone_number() {
        // ZCode 纯手机号账号的 email 是 `<手机号>@phone.local`，只留首字符会变成无意义的 1***@phone.local。
        assert_eq!(mask_email("13114358063@phone.local"), "131****8063");
        assert_eq!(mask_email(" 13114358063@Phone.Local "), "131****8063");
        assert_eq!(mask_email("1234567@phone.local"), "*******");
        // 非占位域名或非纯数字本地部分仍按邮箱规则。
        assert_eq!(mask_email("13114358063@example.com"), "1***3@example.com");
        assert_eq!(mask_email("user1@phone.local"), "u***1@phone.local");
    }

    #[test]
    fn unmasked_display_returns_complete_contact() {
        // 不直接改全局开关，避免并行测试互相影响：验证关闭脱敏时的纯函数结果。
        assert_eq!(phone_for_display("13812345678", false), "13812345678");
        assert_eq!(
            phone_for_display("+86 138-1234-5678", false),
            "+86138-1234-5678"
        );
        assert_eq!(
            account_id_for_display("123456789012345678", false),
            "123456789012345678"
        );
        assert_eq!(
            email_for_display("alice@example.com", false),
            "alice@example.com"
        );
        assert_eq!(
            email_for_display(" 13414358063@phone.local ", false),
            "13414358063"
        );
        assert_eq!(email_for_display("no-at-sign", false), "no-at-sign");
        assert_eq!(email_for_display("", false), "");
    }

    #[test]
    fn detail_text_masks_by_contact_kind_and_can_be_disabled() {
        assert_eq!(detail_text("alice@example.com", true), "a***e@example.com");
        assert_eq!(detail_text("alice@example.com", false), "alice@example.com");
        assert_eq!(detail_text("13114358063@phone.local", true), "131****8063");
        assert_eq!(detail_text("13114358063@phone.local", false), "13114358063");
        assert_eq!(detail_text("ID 123456789012345678", true), "ID 123****5678");
        assert_eq!(
            detail_text("ID 123456789012345678", false),
            "ID 123456789012345678"
        );
        assert_eq!(detail_text("+8613812345678", true), "+86*******5678");
        assert_eq!(detail_text("+8613812345678", false), "+8613812345678");
        // 非联系方式（API Key、登录说明等）与已脱敏值保持原样。
        assert_eq!(detail_text("API Key · gpt-5", true), "API Key · gpt-5");
        assert_eq!(detail_text("131****8063", true), "131****8063");
        assert_eq!(detail_text("", true), "");
    }

    #[test]
    fn account_title_keeps_list_name_verbatim_and_only_masks_detail_fallback() {
        // 名称本身是邮箱/别名时与账号列表标题一致，不做脱敏。
        assert_eq!(
            account_title("oraskyc@hotmail.com", "oraskyc@hotmail.com", true),
            "oraskyc@hotmail.com"
        );
        assert_eq!(
            account_title(" 公司账号 ", "a@example.com", true),
            "公司账号"
        );
        // 名称为空时回退到副标题，按脱敏设置处理。
        assert_eq!(
            account_title("", "alice@example.com", true),
            "a***e@example.com"
        );
        assert_eq!(
            account_title("  ", "alice@example.com", false),
            "alice@example.com"
        );
        assert_eq!(account_title("", "", true), "");
    }

    #[test]
    fn unknown_states_are_not_zero_or_claimed() {
        assert_eq!(CreditsState::default(), CreditsState::Unknown);
        assert_eq!(CheckinState::default(), CheckinState::Unknown);
        assert_ne!(CheckinState::default(), CheckinState::Claimed);
    }
}
