//! 应用级设置：账号联系方式脱敏与 Codex 专用选项。
//! 非敏感，以 JSON 保存在 `%USERPROFILE%\.cadt-perch\settings.json`；读取失败时按默认值。

use super::{model::PlatformId, secret};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

const VERSION: u8 = 1;

/// 单个账号的网络出口：默认直连，只有单独配置过的账号才跟随系统代理。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyRoute {
    #[default]
    Direct,
    System,
}

/// 账号代理设置在 `account_proxy` 表里的键。
pub fn account_proxy_key(platform: PlatformId, account_id: &str) -> String {
    format!("{}|{account_id}", platform.key())
}

/// 冻结账号在 `frozen_accounts` 里的键；与代理键同格式，平台与账号互不串用。
pub fn frozen_account_key(platform: PlatformId, account_id: &str) -> String {
    format!("{}|{account_id}", platform.key())
}

/// 平台缺省网络出口：Codex、Claude、Antigravity 三个境外平台默认跟随系统代理，
/// 其余平台默认直连。显式写入 `account_proxy` 的账号设置优先。
pub fn default_proxy_route(platform: PlatformId) -> ProxyRoute {
    use crate::core::model::PlatformKind;
    match platform.kind {
        PlatformKind::Codex | PlatformKind::Claude | PlatformKind::Antigravity => {
            ProxyRoute::System
        }
        _ => ProxyRoute::Direct,
    }
}

/// 读取指定账号的网络出口；未单独配置时按平台缺省。
pub fn account_proxy_route(platform: PlatformId, account_id: &str) -> ProxyRoute {
    load()
        .account_proxy
        .get(&account_proxy_key(platform, account_id))
        .copied()
        .unwrap_or_else(|| default_proxy_route(platform))
}

fn oauth_route_in(settings: &Settings, platform: PlatformId) -> ProxyRoute {
    let prefix = format!("{}|", platform.key());
    let mut configured = false;
    for (key, route) in &settings.account_proxy {
        if key.starts_with(&prefix) {
            configured = true;
            if *route == ProxyRoute::System {
                return ProxyRoute::System;
            }
        }
    }
    // 有账号实例却都显式选了直连时跟随它们；还没有任何设置时按平台缺省。
    if configured {
        ProxyRoute::Direct
    } else {
        default_proxy_route(platform)
    }
}

/// 添加账号（OAuth）时还没有账号 id 可查：该平台任一账号配了系统代理，就同样走系统代理，
/// 避免浏览器能登录、程序换取令牌却因直连被上游拒绝而失败。
pub fn platform_oauth_route(platform: PlatformId) -> ProxyRoute {
    oauth_route_in(&load(), platform)
}

fn default_true() -> bool {
    true
}

fn default_warmup_interval() -> u64 {
    30
}

fn default_warmup_start() -> String {
    "06:00".to_owned()
}

fn default_warmup_end() -> String {
    "22:00".to_owned()
}

/// 把 "H:MM"/"HH:MM" 规整成补零形式；格式不对时回到给定默认值。
fn normalize_clock(text: &str, fallback: fn() -> String) -> String {
    parse_clock(text)
        .map(|(hour, minute)| format!("{hour:02}:{minute:02}"))
        .unwrap_or_else(fallback)
}

fn default_reminder_time() -> String {
    "10:00".to_owned()
}

fn default_background_refresh() -> u64 {
    60
}

/// 界面外观主题：跟随系统（默认）、固定浅色或固定深色。
/// 高对比度仍优先使用系统高对比配色，不受这里的选择影响。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub version: u8,
    pub mask_contacts: bool,
    /// 界面外观主题；旧设置文件没有该字段时跟随系统。
    #[serde(default)]
    pub theme: ThemeChoice,
    /// Codex 切桌面账号时把当前账号的本地项目/会话状态复制给目标账号（默认开启）。
    #[serde(default = "default_true")]
    pub codex_preserve_sessions: bool,
    /// 定时自动预热 Codex 桌面账号；会发送真实请求，默认关闭。
    #[serde(default)]
    pub codex_auto_warmup: bool,
    /// 检测与预热相互独立；只有显式勾选才会发起查询。
    #[serde(default)]
    pub reset_enabled: bool,
    #[serde(default = "default_reset_minutes")]
    pub reset_minutes: u64,
    #[serde(default)]
    pub reset_accounts: BTreeSet<String>,
    /// 自动预热的检查间隔（分钟），范围 5–1440。
    #[serde(default = "default_warmup_interval")]
    pub codex_auto_warmup_interval_minutes: u64,
    /// 自动预热只在限定的本地时段内进行（默认 06:00–22:00，允许跨午夜）；默认不限制。
    #[serde(default)]
    pub codex_auto_warmup_schedule: bool,
    /// 限定自动预热的开始时间（"HH:MM"，本地时间）。
    #[serde(default = "default_warmup_start")]
    pub codex_auto_warmup_start: String,
    /// 限定自动预热的结束时间（"HH:MM"，本地时间）；早于开始时间表示跨午夜。
    #[serde(default = "default_warmup_end")]
    pub codex_auto_warmup_end: String,
    /// 参与自动预热的 Codex 桌面账号 id：`None` 表示从未配置（默认全部参与），`Some(空)` 表示一个都不预热。
    #[serde(default)]
    pub codex_auto_warmup_accounts: Option<Vec<String>>,
    /// WorkBuddy 切号时按本地归属档案保留会话（实验，默认关闭）。
    #[serde(default)]
    pub workbuddy_preserve_sessions: bool,
    /// 开机自启并直接收进托盘：在「启动」文件夹放快捷方式，不写注册表。
    #[serde(default)]
    pub autostart: bool,
    /// 活动提醒：每天在 `reminder_time` 提醒可领项，并对临近结束的活动套餐提醒；默认关闭。
    #[serde(default)]
    pub reminders: bool,
    /// 0 关闭。仅应用于可读的剩余百分比。
    #[serde(default)]
    pub quota_alert_percent: u8,
    #[serde(default)]
    pub monthly_budget_usd: u32,
    #[serde(default)]
    pub model_prices: crate::analysis::pricing::Prices,
    /// 每日提醒的本地时间（"HH:MM"）。
    #[serde(default = "default_reminder_time")]
    pub reminder_time: String,
    /// 后台刷新全部平台额度的间隔（分钟）：0 关闭，否则 15–360；供托盘摘要与提醒使用。
    #[serde(default = "default_background_refresh")]
    pub background_refresh_minutes: u64,
    /// 逐账号网络出口：键为 `"<平台键>|<账号 id>"`；只保存与平台缺省（见 `default_proxy_route`）不同的选择。
    #[serde(default)]
    pub account_proxy: BTreeMap<String, ProxyRoute>,
    /// 已冻结账号：键为 `"<平台键>|<账号 id>"`；冻结后跳过自动刷新、自动领取与反代。
    #[serde(default)]
    pub frozen_accounts: BTreeSet<String>,
    /// 自动检查更新：启动或开启时检查一次，之后定期检查（默认开启）。
    #[serde(default = "default_true")]
    pub auto_check_update: bool,
}

/// 解析 "H:MM" 或 "HH:MM"；只认 24 小时制的纯数字。
pub fn parse_clock(text: &str) -> Option<(u8, u8)> {
    let (hour, minute) = text.trim().split_once(':')?;
    if hour.is_empty()
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hour = hour.parse::<u8>().ok()?;
    let minute = minute.parse::<u8>().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn default_reset_minutes() -> u64 {
    30
}

impl Settings {
    pub fn normalized(mut self) -> Self {
        self.reset_minutes = self.reset_minutes.clamp(5, 1440);
        self.reset_accounts
            .retain(|id| id.starts_with("cxa-") && id.len() > 4 && id.len() <= 256);
        self.codex_auto_warmup_interval_minutes =
            self.codex_auto_warmup_interval_minutes.clamp(5, 1440);
        if self.background_refresh_minutes != 0 {
            self.background_refresh_minutes = self.background_refresh_minutes.clamp(15, 360);
        }
        self.quota_alert_percent = self.quota_alert_percent.min(100);
        self.reminder_time = parse_clock(&self.reminder_time)
            .map(|(hour, minute)| format!("{hour:02}:{minute:02}"))
            .unwrap_or_else(default_reminder_time);
        self.codex_auto_warmup_start =
            normalize_clock(&self.codex_auto_warmup_start, default_warmup_start);
        self.codex_auto_warmup_end =
            normalize_clock(&self.codex_auto_warmup_end, default_warmup_end);
        if let Some(ids) = &mut self.codex_auto_warmup_accounts {
            // 去空白、去重并排序，调度与界面都不再依赖用户勾选的先后顺序。
            for id in ids.iter_mut() {
                *id = id.trim().to_owned();
            }
            ids.retain(|id| !id.is_empty());
            ids.sort();
            ids.dedup();
        }
        // 冻结键只接受合法长度，空白项直接丢弃，避免坏配置把无效账号写回文件。
        self.frozen_accounts = self
            .frozen_accounts
            .iter()
            .map(|key| key.trim().to_owned())
            .filter(|key| !key.is_empty() && key.len() <= 256)
            .collect();
        self
    }

    /// 每日提醒时间换算成当天的分钟数；格式不对时为 None（normalized 之后不会发生）。
    pub fn reminder_minute_of_day(&self) -> Option<u32> {
        parse_clock(&self.reminder_time)
            .map(|(hour, minute)| u32::from(hour) * 60 + u32::from(minute))
    }

    /// 限定的自动预热时段换算成当天分钟数 (start, end)；格式不对时回到默认 06:00–22:00。
    pub fn warmup_window(&self) -> (u32, u32) {
        let minutes = |text: &str, fallback: (u32, u32)| {
            parse_clock(text)
                .map(|(hour, minute)| u32::from(hour) * 60 + u32::from(minute))
                .unwrap_or(fallback.0 * 60 + fallback.1)
        };
        (
            minutes(&self.codex_auto_warmup_start, (6, 0)),
            minutes(&self.codex_auto_warmup_end, (22, 0)),
        )
    }
}

/// 本地时间 `minute`（当天分钟数）是否落在 `[start, end)` 内。
/// `start == end` 视为全天；`start > end` 表示跨午夜（如 22:00–06:00）。
pub fn in_daily_window(start: u32, end: u32, minute: u32) -> bool {
    if start == end {
        true
    } else if start < end {
        minute >= start && minute < end
    } else {
        minute >= start || minute < end
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            mask_contacts: true,
            theme: ThemeChoice::System,
            codex_preserve_sessions: true,
            reset_enabled: false,
            reset_minutes: default_reset_minutes(),
            reset_accounts: BTreeSet::new(),
            codex_auto_warmup: false,
            codex_auto_warmup_interval_minutes: default_warmup_interval(),
            codex_auto_warmup_schedule: false,
            codex_auto_warmup_start: default_warmup_start(),
            codex_auto_warmup_end: default_warmup_end(),
            codex_auto_warmup_accounts: None,
            workbuddy_preserve_sessions: false,
            autostart: false,
            reminders: false,
            quota_alert_percent: 0,
            monthly_budget_usd: 0,
            model_prices: Default::default(),
            reminder_time: default_reminder_time(),
            background_refresh_minutes: default_background_refresh(),
            account_proxy: BTreeMap::new(),
            frozen_accounts: BTreeSet::new(),
            auto_check_update: true,
        }
    }
}

fn path() -> Result<PathBuf, secret::SecretError> {
    Ok(secret::state_dir()?.join("settings.json"))
}

/// 读取设置；文件不存在、损坏或版本不符时回到默认值。
pub fn load() -> Settings {
    let Ok(path) = path() else {
        return Settings::default();
    };
    let Ok(bytes) = fs::read(&path) else {
        return Settings::default();
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(settings) if settings.version == VERSION => settings.normalized(),
        _ => Settings::default(),
    }
}

/// 原子写入设置文件。
pub fn save(settings: &Settings) -> Result<(), secret::SecretError> {
    let path = path()?;
    let bytes = serde_json::to_vec_pretty(settings).map_err(|_| secret::SecretError::Write)?;
    secret::write_atomic(&path, &bytes)
}

/// 账号是否已冻结；供没有工作台快照的调用方（命令行）使用。
pub fn is_frozen(settings: &Settings, platform: PlatformId, account_id: &str) -> bool {
    settings
        .frozen_accounts
        .contains(&frozen_account_key(platform, account_id))
}

/// 在主程序之外修改设置失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// 找不到当前用户的主目录。
    NoHome,
    /// 设置文件存在却读不懂：不能用默认值把它覆盖掉。
    Unreadable,
    /// 写入失败。
    Write,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoHome => "找不到当前用户的主目录，无法保存设置。",
            Self::Unreadable => "设置文件读不懂，为避免覆盖其他设置，本次修改没有保存。",
            Self::Write => "设置没有写入，请检查目录权限和磁盘空间。",
        })
    }
}

impl std::error::Error for UpdateError {}

/// 在现有设置上做一处修改并保存，供主程序之外的进程（命令行）使用。
/// 与 [`load`] 不同：文件存在却读不懂时返回错误而不是退回默认值，
/// 否则“默认值加一处改动”会把其余设置全部冲掉。写入前保留一份备份；
/// `change` 返回 false 表示没有变化，不写文件。
pub fn update(change: impl FnOnce(&mut Settings) -> bool) -> Result<Settings, UpdateError> {
    update_at(path().map_err(|_| UpdateError::NoHome)?, change)
}

fn update_at(
    path: PathBuf,
    change: impl FnOnce(&mut Settings) -> bool,
) -> Result<Settings, UpdateError> {
    let mut settings = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Settings>(&bytes)
            .ok()
            .filter(|settings| settings.version == VERSION)
            .map(Settings::normalized)
            .ok_or(UpdateError::Unreadable)?,
        // 文件还不存在时从默认值开始，等同于主程序第一次保存。
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(_) => return Err(UpdateError::Unreadable),
    };
    if !change(&mut settings) {
        return Ok(settings);
    }
    let bytes = serde_json::to_vec_pretty(&settings).map_err(|_| UpdateError::Write)?;
    secret::write_with_backup(&path, &bytes, 1).map_err(|_| UpdateError::Write)?;
    Ok(settings)
}

#[cfg(test)]
mod update_tests {
    use super::*;

    /// 每个用例独占的临时目录，离开作用域时删除。
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("cadt-perch-settings-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn update_creates_missing_file_and_keeps_other_settings() {
        let scratch = Scratch::new("update-create");
        let path = scratch.0.join("settings.json");
        let settings = update_at(path.clone(), |settings| {
            settings.mask_contacts = false;
            true
        })
        .unwrap();
        assert!(!settings.mask_contacts);
        // 已有文件：在原设置上改一处，其余保持。
        let settings = update_at(path.clone(), |settings| {
            settings.frozen_accounts.insert("zcode-cn|a".to_owned());
            true
        })
        .unwrap();
        assert!(!settings.mask_contacts, "改冻结不应把脱敏设置冲回默认值");
        assert!(settings.frozen_accounts.contains("zcode-cn|a"));
        assert!(
            path.with_file_name("settings.json.1.bak").is_file(),
            "写前留一份备份"
        );
    }

    #[test]
    fn update_refuses_to_overwrite_unreadable_file() {
        let scratch = Scratch::new("update-corrupt");
        let path = scratch.0.join("settings.json");
        fs::write(&path, b"{not json").unwrap();
        let error = update_at(path.clone(), |settings| {
            settings.mask_contacts = false;
            true
        })
        .unwrap_err();
        assert_eq!(error, UpdateError::Unreadable);
        assert_eq!(fs::read(&path).unwrap(), b"{not json", "损坏的文件原样保留");
    }

    #[test]
    fn update_skips_write_when_nothing_changes() {
        let scratch = Scratch::new("update-noop");
        let path = scratch.0.join("settings.json");
        update_at(path.clone(), |settings| {
            settings.reminders = true;
            true
        })
        .unwrap();
        let before = fs::read(&path).unwrap();
        update_at(path.clone(), |settings| {
            settings.frozen_accounts.insert("x|a".to_owned());
            settings.frozen_accounts.remove("x|a");
            false
        })
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), before, "没有变化时不写文件");
        assert!(!path.with_file_name("settings.json.1.bak").is_file());
    }

    #[test]
    fn is_frozen_matches_platform_and_account() {
        let platform = PlatformId::new(
            crate::core::model::PlatformKind::Codex,
            crate::core::model::Edition::International,
        );
        let mut settings = Settings::default();
        settings
            .frozen_accounts
            .insert(frozen_account_key(platform, "a"));
        assert!(is_frozen(&settings, platform, "a"));
        // 平台或账号不同都不算冻结。
        assert!(!is_frozen(&settings, platform, "b"));
        assert!(!is_frozen(
            &settings,
            PlatformId::new(
                crate::core::model::PlatformKind::ZCode,
                crate::core::model::Edition::China
            ),
            "a"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_defaults_to_system_and_round_trips() {
        assert_eq!(Settings::default().theme, ThemeChoice::System);
        for (theme, text) in [
            (ThemeChoice::System, "\"system\""),
            (ThemeChoice::Light, "\"light\""),
            (ThemeChoice::Dark, "\"dark\""),
        ] {
            assert_eq!(serde_json::to_string(&theme).unwrap(), text);
            let file = Settings {
                theme,
                ..Settings::default()
            };
            let back: Settings =
                serde_json::from_slice(&serde_json::to_vec(&file).unwrap()).unwrap();
            assert_eq!(back.theme, theme);
        }
        // 旧文件没有 theme 字段：保持默认跟随系统，其余设置不丢。
        let legacy: Settings =
            serde_json::from_slice(br#"{"version":1,"mask_contacts":false}"#).unwrap();
        assert_eq!(legacy.theme, ThemeChoice::System);
        assert!(!legacy.mask_contacts);
        // 无法识别的主题值按损坏配置处理，回到默认设置。
        let broken: Result<Settings, _> =
            serde_json::from_slice(br#"{"version":1,"mask_contacts":false,"theme":"neon"}"#);
        assert!(broken.is_err());
    }

    #[test]
    fn defaults_to_masked_and_round_trips_file_contents() {
        let settings = Settings::default();
        assert!(settings.mask_contacts);
        assert!(settings.codex_preserve_sessions);
        assert!(!settings.codex_auto_warmup);
        assert_eq!(settings.codex_auto_warmup_interval_minutes, 30);
        assert!(!settings.workbuddy_preserve_sessions);
        assert!(settings.auto_check_update);
        let bytes = serde_json::to_vec_pretty(&settings).unwrap();
        let back: Settings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, settings);

        let off = Settings {
            mask_contacts: false,
            codex_preserve_sessions: false,
            codex_auto_warmup: true,
            codex_auto_warmup_interval_minutes: 15,
            workbuddy_preserve_sessions: true,
            ..Settings::default()
        };
        let back: Settings = serde_json::from_slice(&serde_json::to_vec(&off).unwrap()).unwrap();
        assert_eq!(back, off);
        // 旧版只写了脱敏字段的文件仍可读取，新增项取默认值。
        let legacy: Settings =
            serde_json::from_slice(br#"{"version":1,"mask_contacts":false}"#).unwrap();
        assert!(!legacy.mask_contacts);
        assert!(legacy.codex_preserve_sessions);
        assert!(!legacy.codex_auto_warmup);
        assert_eq!(legacy.codex_auto_warmup_interval_minutes, 30);
        assert!(!legacy.workbuddy_preserve_sessions);
        assert!(legacy.auto_check_update);
        // 未知字段仍视为损坏配置。
        let unknown: Result<Settings, _> =
            serde_json::from_slice(br#"{"version":1,"mask_contacts":true,"other":true}"#);
        assert!(unknown.is_err());
        // 间隔越界时夹回安全范围。
        let clamped = Settings {
            codex_auto_warmup_interval_minutes: 0,
            ..Settings::default()
        }
        .normalized();
        assert_eq!(clamped.codex_auto_warmup_interval_minutes, 5);
    }

    #[test]
    fn account_proxy_routes_default_to_direct_and_round_trip() {
        use crate::core::model::{Edition, PlatformId, PlatformKind};
        let settings = Settings::default();
        assert!(settings.account_proxy.is_empty());
        assert_eq!(ProxyRoute::default(), ProxyRoute::Direct);
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let key = account_proxy_key(platform, "z-abc");
        assert_eq!(key, "zcode-cn|z-abc");
        let custom = Settings {
            account_proxy: BTreeMap::from([(key.clone(), ProxyRoute::System)]),
            ..Settings::default()
        };
        let back: Settings = serde_json::from_slice(&serde_json::to_vec(&custom).unwrap()).unwrap();
        assert_eq!(
            back.account_proxy.get(&key).copied(),
            Some(ProxyRoute::System)
        );
        // 旧设置文件没有 account_proxy 字段时整体默认直连，不影响其他设置。
        let legacy: Settings =
            serde_json::from_slice(br#"{"version":1,"mask_contacts":false}"#).unwrap();
        assert!(legacy.account_proxy.is_empty());
        assert!(!legacy.mask_contacts);
        assert_eq!(
            serde_json::to_string(&ProxyRoute::Direct).unwrap(),
            "\"direct\""
        );
        assert_eq!(
            serde_json::to_string(&ProxyRoute::System).unwrap(),
            "\"system\""
        );
    }

    #[test]
    fn default_route_is_system_for_overseas_platforms_only() {
        use crate::core::model::{Edition, PlatformId, PlatformKind};
        let codex = PlatformId::new(PlatformKind::Codex, Edition::International);
        let claude = PlatformId::new(PlatformKind::Claude, Edition::International);
        let antigravity = PlatformId::new(PlatformKind::Antigravity, Edition::International);
        let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
        assert_eq!(default_proxy_route(codex), ProxyRoute::System);
        assert_eq!(default_proxy_route(claude), ProxyRoute::System);
        assert_eq!(default_proxy_route(antigravity), ProxyRoute::System);
        assert_eq!(default_proxy_route(zcode), ProxyRoute::Direct);
    }

    #[test]
    fn oauth_route_follows_platform_default_or_explicit_routes() {
        use crate::core::model::{Edition, PlatformId, PlatformKind};
        let codex = PlatformId::new(PlatformKind::Codex, Edition::International);
        let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
        // 没有账号设置时按平台缺省：Codex 默认系统代理，国内平台默认直连。
        assert_eq!(
            oauth_route_in(&Settings::default(), codex),
            ProxyRoute::System
        );
        assert_eq!(
            oauth_route_in(&Settings::default(), zcode),
            ProxyRoute::Direct
        );
        let settings = Settings {
            account_proxy: BTreeMap::from([
                (account_proxy_key(codex, "cxa-1"), ProxyRoute::System),
                (account_proxy_key(codex, "cxa-2"), ProxyRoute::Direct),
            ]),
            ..Settings::default()
        };
        assert_eq!(oauth_route_in(&settings, codex), ProxyRoute::System);
        // 显式把该平台账号设成直连时，添加账号也跟随直连。
        let direct = Settings {
            account_proxy: BTreeMap::from([(
                account_proxy_key(codex, "cxa-1"),
                ProxyRoute::Direct,
            )]),
            ..Settings::default()
        };
        assert_eq!(oauth_route_in(&direct, codex), ProxyRoute::Direct);
        // 其它平台的系统代理不串用。
        assert_eq!(oauth_route_in(&settings, zcode), ProxyRoute::Direct);
    }

    #[test]
    fn frozen_accounts_default_empty_normalize_and_round_trip() {
        use crate::core::model::{Edition, PlatformId, PlatformKind};
        let settings = Settings::default();
        assert!(settings.frozen_accounts.is_empty());
        let platform = PlatformId::new(PlatformKind::Codex, Edition::International);
        assert_eq!(frozen_account_key(platform, "cxa-1"), "codex-intl|cxa-1");
        let custom = Settings {
            frozen_accounts: BTreeSet::from(["codex-intl|cxa-1".to_owned()]),
            ..Settings::default()
        };
        let back: Settings = serde_json::from_slice(&serde_json::to_vec(&custom).unwrap()).unwrap();
        assert!(back.frozen_accounts.contains("codex-intl|cxa-1"));
        // 旧设置文件没有 frozen_accounts 字段：其余设置照常生效，冻结列表为空。
        let legacy: Settings = serde_json::from_slice(
            br#"{"version":1,"mask_contacts":false,"account_proxy":{"zcode-cn|z":"system"}}"#,
        )
        .unwrap();
        assert!(legacy.frozen_accounts.is_empty());
        assert!(!legacy.mask_contacts);
        // 空白、超长项被丢弃，首尾空白被裁掉。
        let long = format!("codex-intl|{}", "x".repeat(300));
        let cleaned = Settings {
            frozen_accounts: BTreeSet::from(["  ".to_owned(), " zcode-cn|z-1 ".to_owned(), long]),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(
            cleaned.frozen_accounts,
            BTreeSet::from(["zcode-cn|z-1".to_owned()])
        );
    }

    #[test]
    fn background_and_reminder_settings_default_off_and_normalize() {
        let settings = Settings::default();
        assert!(!settings.autostart);
        assert!(!settings.reminders);
        assert_eq!(settings.reminder_minute_of_day(), Some(600));
        assert_eq!(settings.background_refresh_minutes, 60);
        // 旧文件没有这些字段：取默认值，不会整体回退（否则会丢掉脱敏等已有设置）。
        let legacy: Settings = serde_json::from_slice(
            br#"{"version":1,"mask_contacts":false,"workbuddy_preserve_sessions":true}"#,
        )
        .unwrap();
        assert!(!legacy.mask_contacts);
        assert!(legacy.workbuddy_preserve_sessions);
        assert!(!legacy.autostart && !legacy.reminders);
        assert_eq!(legacy.background_refresh_minutes, 60);
        let tuned = Settings {
            background_refresh_minutes: 5,
            reminder_time: "9:5".to_owned(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(tuned.background_refresh_minutes, 15);
        assert_eq!(tuned.reminder_time, "10:00");
        let evening = Settings {
            background_refresh_minutes: 0,
            reminder_time: "23:30".to_owned(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(
            evening.background_refresh_minutes, 0,
            "0 表示关闭，不夹到 15"
        );
        assert_eq!(evening.reminder_minute_of_day(), Some(23 * 60 + 30));
        let padded = Settings {
            reminder_time: "9:05".to_owned(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(padded.reminder_time, "09:05");
    }

    #[test]
    fn warmup_schedule_and_accounts_default_off_and_normalize() {
        let settings = Settings::default();
        assert!(!settings.codex_auto_warmup_schedule);
        assert_eq!(settings.codex_auto_warmup_start, "06:00");
        assert_eq!(settings.codex_auto_warmup_end, "22:00");
        assert_eq!(settings.warmup_window(), (6 * 60, 22 * 60));
        assert_eq!(
            settings.codex_auto_warmup_accounts, None,
            "未配置即全部参与"
        );

        // 旧文件没有这些字段：取默认值，不会整体回退。
        let legacy: Settings = serde_json::from_slice(
            br#"{"version":1,"mask_contacts":true,"codex_auto_warmup":true}"#,
        )
        .unwrap();
        assert!(legacy.codex_auto_warmup);
        assert!(!legacy.codex_auto_warmup_schedule);
        assert_eq!(legacy.warmup_window(), (360, 1320));
        assert_eq!(legacy.codex_auto_warmup_accounts, None);

        // 显式空列表（一个都没勾）与“未配置”必须区分开。
        let none_selected = Settings {
            codex_auto_warmup_schedule: true,
            codex_auto_warmup_accounts: Some(Vec::new()),
            ..Settings::default()
        };
        let back: Settings =
            serde_json::from_slice(&serde_json::to_vec(&none_selected).unwrap()).unwrap();
        assert_eq!(back.codex_auto_warmup_accounts, Some(Vec::new()));

        // 时间规整为补零形式；格式不对时回到默认值；账号列表去掉空白项并排序去重。
        let tuned = Settings {
            codex_auto_warmup_start: "9:05".to_owned(),
            codex_auto_warmup_end: "25:00".to_owned(),
            codex_auto_warmup_accounts: Some(vec![
                "cxa-b".to_owned(),
                " cxa-a ".to_owned(),
                "cxa-b".to_owned(),
                "   ".to_owned(),
            ]),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(tuned.codex_auto_warmup_start, "09:05");
        assert_eq!(tuned.codex_auto_warmup_end, "22:00");
        assert_eq!(
            tuned.codex_auto_warmup_accounts,
            Some(vec!["cxa-a".to_owned(), "cxa-b".to_owned()])
        );
    }

    #[test]
    fn daily_window_is_half_open_and_supports_crossing_midnight() {
        // 06:00–22:00：[06:00, 22:00)。
        assert!(!in_daily_window(360, 1320, 359));
        assert!(in_daily_window(360, 1320, 360));
        assert!(in_daily_window(360, 1320, 1319));
        assert!(!in_daily_window(360, 1320, 1320));
        // 22:00–06:00：跨午夜。
        assert!(in_daily_window(1320, 360, 1320));
        assert!(in_daily_window(1320, 360, 23 * 60 + 59));
        assert!(in_daily_window(1320, 360, 0));
        assert!(in_daily_window(1320, 360, 359));
        assert!(!in_daily_window(1320, 360, 360));
        assert!(!in_daily_window(1320, 360, 600));
        // 起止相同视为全天。
        assert!(in_daily_window(0, 0, 0));
        assert!(in_daily_window(720, 720, 720));
        assert!(in_daily_window(720, 720, 0));
    }
}
