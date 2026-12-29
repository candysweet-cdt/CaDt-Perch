//! 后台刷新与提醒：定时让各平台的额度读数保持新鲜，喂给托盘摘要与活动提醒。
//! 频率低（默认每小时），只在平台空闲时发起；读不到就保持原样，不影响任何账号操作。

use super::{App, PLATFORMS, Workbench};
use crate::core::{
    clock,
    model::{Account, AccountSource, CheckinState, CreditsState, PlatformId, UsageWindow},
    settings,
    tray::{self, Badge},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant, SystemTime},
};

/// 活动套餐结束前多久开始提醒。
const ENDING_SOON: Duration = Duration::from_secs(30 * 60);
/// 托盘提示上限 128 个 UTF-16 单元，这里留出余量。
const TIP_CHARS: usize = 120;
/// 每日提醒正文最多列出的平台数；其余合并为“等”。
const REMINDER_PLATFORMS: usize = 3;

/// 后台刷新与提醒的进度；只在内存里，重启后重新计时。
#[derive(Default)]
pub(crate) struct State {
    next_refresh: Option<Instant>,
    pub(super) reports: super::reports::State,
    pub(super) alerts: super::overview::Alerts,
    pub(super) budget_notified: Option<(u16, u8)>,
    pub(super) next_analysis: Option<Instant>,
    last_tip: String,
    last_badge: Option<Badge>,
    /// 最近一次发出每日提醒的本地日期。
    reminded_on: Option<(u16, u16, u16)>,
    /// 到点后先刷新一轮，查询都结束时才汇总提醒。
    reminder_pending: bool,
    /// 已经提醒过“即将结束”的活动套餐。
    ending_notified: BTreeSet<String>,
}

/// 托盘摘要与每日提醒共用的统计。
#[derive(Debug, Default, PartialEq, Eq)]
struct Overview {
    /// 有可领项的账号数，按平台名。
    claimable_by_platform: BTreeMap<String, usize>,
    /// 登录已失效的账号数。
    needs_login: usize,
    /// “当前使用”账号的额度短句，按平台顺序。
    current: Vec<String>,
}

impl Overview {
    fn claimable(&self) -> usize {
        self.claimable_by_platform.values().sum()
    }
}

/// 平台在托盘与气泡里的名字：两个区服都注册时带上区服，否则只用平台名。
fn platform_name(wb: &Workbench, platform: PlatformId) -> String {
    use crate::core::model::Edition;
    let sibling = PlatformId::new(
        platform.kind,
        match platform.edition {
            Edition::China => Edition::International,
            Edition::International => Edition::China,
        },
    );
    if wb.state(sibling).is_some() {
        format!("{}{}", platform.label(), platform.edition_label())
    } else {
        platform.label().to_owned()
    }
}

fn short_label(window: &UsageWindow) -> String {
    match window.seconds {
        Some(18_000) => "5h".to_owned(),
        Some(604_800) => "周".to_owned(),
        _ => window.label.chars().take(6).collect(),
    }
}

/// 当前账号的一行短额度；没有可读数值时为 None（不把“暂不可用”写成 0）。
fn quota_short(credits: &CreditsState) -> Option<String> {
    match credits {
        CreditsState::Ready(credits) if credits.unlimited => Some("不限量".to_owned()),
        CreditsState::Ready(credits) if credits.total.is_finite() => {
            let text = format!("{:.2}", credits.total);
            Some(format!(
                "积分 {}",
                text.trim_end_matches('0').trim_end_matches('.')
            ))
        }
        CreditsState::Usage(usage) => {
            let parts: Vec<String> = usage
                .windows
                .iter()
                .filter(|window| !window.unlimited)
                .filter_map(|window| {
                    window
                        .remaining_percent
                        .map(|remaining| format!("{} {remaining:.0}%", short_label(window)))
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join("·"))
        }
        CreditsState::Pending(_) => Some("待生效".to_owned()),
        _ => None,
    }
}

/// 把一个平台的账号计入统计。可领包含“今日可领”的签到与当前可领的活动套餐。
fn tally(
    name: &str,
    platform: PlatformId,
    wb: &Workbench,
    accounts: &[Account],
    statuses: &BTreeMap<String, crate::app::types::StatusView>,
    now: SystemTime,
    overview: &mut Overview,
) {
    for account in accounts {
        // 冻结账号不进入可领 / 需登录 / 当前额度统计，避免提醒里反复催办。
        if wb.is_frozen(platform, &account.id) {
            continue;
        }
        let Some(status) = statuses.get(&account.id) else {
            continue;
        };
        let claimable = status.checkin == CheckinState::Available
            || status.offers.iter().any(|offer| offer.claimable_at(now));
        if claimable {
            *overview
                .claimable_by_platform
                .entry(name.to_owned())
                .or_insert(0) += 1;
        }
        if matches!(status.credits, CreditsState::NeedsLogin) {
            overview.needs_login += 1;
        }
        if account.current
            && account.source == AccountSource::Desktop
            && let Some(text) = quota_short(&status.credits)
        {
            overview.current.push(format!("{name} {text}"));
        }
    }
}

fn overview(wb: &Workbench, now: SystemTime) -> Overview {
    let mut overview = Overview::default();
    for platform in wb.platform_ids() {
        if let Some(state) = wb.state(platform) {
            tally(
                &platform_name(wb, platform),
                platform,
                wb,
                &state.accounts,
                &state.statuses,
                now,
                &mut overview,
            );
        }
    }
    overview
}

/// 托盘提示：先说有多少可领 / 需重新登录，再列当前账号的额度；超长按字符截断。
fn tray_tip(overview: &Overview) -> (String, Badge) {
    let claimable = overview.claimable();
    let mut head = String::new();
    if claimable > 0 {
        head.push_str(&format!("可领 {claimable}"));
    }
    if overview.needs_login > 0 {
        if !head.is_empty() {
            head.push_str(" · ");
        }
        head.push_str(&format!("需重新登录 {}", overview.needs_login));
    }
    let mut tip = if head.is_empty() {
        "CaDt · 栖木".to_owned()
    } else {
        head
    };
    if !overview.current.is_empty() {
        tip.push_str(" ｜ ");
        tip.push_str(&overview.current.join(" ｜ "));
    }
    let badge = if claimable + overview.needs_login > 0 {
        Badge::Attention
    } else {
        Badge::None
    };
    (tip.chars().take(TIP_CHARS).collect(), badge)
}

/// 每日提醒正文；没有可领项也没有需登录的账号时为空，不弹气泡。
fn reminder_text(overview: &Overview) -> String {
    let claimable = overview.claimable();
    let mut parts: Vec<String> = overview
        .claimable_by_platform
        .iter()
        .take(REMINDER_PLATFORMS)
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    if overview.claimable_by_platform.len() > REMINDER_PLATFORMS {
        parts.push("等".to_owned());
    }
    let mut text = if claimable == 0 || parts.is_empty() {
        String::new()
    } else {
        format!("今日可领取 {claimable} 项：{}", parts.join("、"))
    };
    if overview.needs_login > 0 {
        if !text.is_empty() {
            text.push('；');
        }
        text.push_str(&format!("另有 {} 个账号需要重新登录", overview.needs_login));
    }
    text
}

fn short_left(secs: u64) -> String {
    format!("{} 分钟", secs.div_ceil(60).max(1))
}

/// 本地时间换算成当天的分钟数。
fn minute_of_day(now: SystemTime) -> Option<u32> {
    let text = clock::local_hm(now)?;
    let (hour, minute) = text.split_once(':')?;
    Some(hour.parse::<u32>().ok()? * 60 + minute.parse::<u32>().ok()?)
}

impl App {
    pub(crate) fn reminders(&self) -> bool {
        self.settings.reminders
    }

    pub(crate) fn reminder_time(&self) -> &str {
        &self.settings.reminder_time
    }

    /// 活动提醒开关；关闭时清掉进行中的每日提醒，重新开启后当天到点会再提醒。
    pub(crate) fn set_reminders(&mut self, on: bool) {
        if self.settings.reminders == on {
            return;
        }
        self.settings.reminders = on;
        self.background.reminder_pending = false;
        self.save_settings();
    }

    /// 设置每日提醒时间；格式不对时保留原值并给出提示。
    pub(crate) fn set_reminder_time(&mut self, text: &str) {
        let Some((hour, minute)) = settings::parse_clock(text) else {
            self.settings_error = Some("提醒时间应写成 HH:MM，例如 09:30。".to_owned());
            return;
        };
        let next = format!("{hour:02}:{minute:02}");
        if self.settings.reminder_time == next {
            return;
        }
        self.settings.reminder_time = next;
        // 改到当天稍后的时间时允许再提醒一次。
        self.background.reminded_on = None;
        self.background.reminder_pending = false;
        self.save_settings();
    }

    /// 每帧调用：后台刷新、托盘摘要、提醒与反代账号池状态。任何一步失败都不影响账号操作。
    pub(super) fn tick_background(&mut self) {
        self.tick_refresh(Instant::now());
        self.tick_analysis(Instant::now());
        self.tick_summary(SystemTime::now());
        self.tick_reminders(SystemTime::now());
        self.tick_proxy_pool();
        tray::flush();
    }

    fn tick_refresh(&mut self, now: Instant) {
        let minutes = self.settings.background_refresh_minutes;
        if minutes == 0 {
            self.background.next_refresh = None;
            return;
        }
        if self.background.next_refresh.is_some_and(|next| now < next) {
            return;
        }
        self.background.next_refresh = Some(now + Duration::from_secs(minutes * 60));
        self.refresh_all();
    }

    /// 对每个空闲的平台发起一轮刷新；忙碌的平台这一轮跳过。
    pub(super) fn refresh_all(&mut self) {
        let commands: Vec<_> = PLATFORMS
            .iter()
            .flat_map(|platform| self.workbench.refresh_in_background(*platform))
            .collect();
        self.dispatch(commands);
    }

    fn tick_summary(&mut self, now: SystemTime) {
        let (tip, badge) = tray_tip(&overview(&self.workbench, now));
        if tip != self.background.last_tip || self.background.last_badge != Some(badge) {
            self.background.last_tip = tip.clone();
            self.background.last_badge = Some(badge);
            tray::set_summary(&tip, badge);
        }
    }

    fn tick_reminders(&mut self, now: SystemTime) {
        if !self.settings.reminders {
            self.background.reminder_pending = false;
            return;
        }
        self.tick_ending_soon(now);
        let Some(today) = clock::local_date(now) else {
            return;
        };
        let due = self
            .settings
            .reminder_minute_of_day()
            .zip(minute_of_day(now))
            .is_some_and(|(target, now)| now >= target);
        if due && self.background.reminded_on != Some(today) && !self.background.reminder_pending {
            // 先刷新一轮再汇总，提醒里的是刚查到的状态。
            self.background.reminder_pending = true;
            self.refresh_all();
        }
        if self.background.reminder_pending && !self.workbench.any_status_loading() {
            self.background.reminder_pending = false;
            self.background.reminded_on = Some(today);
            let text = reminder_text(&overview(&self.workbench, now));
            if !text.is_empty() {
                tray::notify("栖木提醒", &text);
            }
        }
    }

    /// 当前可领的活动套餐临近结束时各提醒一次（按套餐记，不重复）。
    fn tick_ending_soon(&mut self, now: SystemTime) {
        for platform in PLATFORMS {
            let Some(state) = self.workbench.state(platform) else {
                continue;
            };
            for account in &state.accounts {
                if self.workbench.is_frozen(platform, &account.id) {
                    continue;
                }
                let Some(status) = state.statuses.get(&account.id) else {
                    continue;
                };
                for offer in &status.offers {
                    let Some(ends) = offer.ends_at else {
                        continue;
                    };
                    if !offer.claimable_at(now) {
                        continue;
                    }
                    let Ok(left) = ends.duration_since(now) else {
                        continue;
                    };
                    if left > ENDING_SOON {
                        continue;
                    }
                    let key = format!("{}:{}:{}", platform.key(), account.id, offer.plan_id);
                    if !self.background.ending_notified.insert(key) {
                        continue;
                    }
                    let name = if offer.name.trim().is_empty() {
                        offer.plan_id.as_str()
                    } else {
                        offer.name.trim()
                    };
                    tray::notify(
                        "活动即将结束",
                        &format!(
                            "「{name}」将在 {} 后结束，可在栖木领取。",
                            short_left(left.as_secs())
                        ),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::types::StatusView;
    use crate::core::model::{Edition, PlatformKind, Usage};
    use std::collections::BTreeMap;

    fn account(id: &str, current: bool) -> Account {
        Account {
            id: id.into(),
            label: String::new(),
            detail: String::new(),
            current,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    fn usage(windows: Vec<UsageWindow>) -> StatusView {
        StatusView {
            credits: CreditsState::Usage(Usage {
                lines: Vec::new(),
                windows,
                observed_at: SystemTime::UNIX_EPOCH,
                valid_until: SystemTime::UNIX_EPOCH,
                exhausted: false,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn tray_tip_lists_claimable_login_and_current_quota_without_fake_zero() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let soon = now + Duration::from_secs(3_600);
        let mut statuses: BTreeMap<String, StatusView> = BTreeMap::new();
        statuses.insert(
            "a".into(),
            StatusView {
                checkin: CheckinState::Available,
                ..usage(vec![
                    UsageWindow {
                        label: "5 小时窗口".into(),
                        seconds: Some(18_000),
                        remaining_percent: Some(45.0),
                        ..Default::default()
                    },
                    UsageWindow {
                        label: "一周窗口".into(),
                        seconds: Some(604_800),
                        remaining_percent: Some(80.0),
                        ..Default::default()
                    },
                ])
            },
        );
        statuses.insert(
            "b".into(),
            StatusView {
                credits: CreditsState::NeedsLogin,
                ..Default::default()
            },
        );
        // 没有读数的账号不产出一个假的 0%。
        statuses.insert(
            "c".into(),
            StatusView {
                credits: CreditsState::Unavailable("离线".into()),
                ..Default::default()
            },
        );
        let mut overview = Overview::default();
        let accounts = vec![account("a", true), account("b", false), account("c", true)];
        let platform = PlatformId::new(PlatformKind::Codex, Edition::International);
        let wb = Workbench::new([platform]);
        tally(
            "Codex",
            platform,
            &wb,
            &accounts,
            &statuses,
            now,
            &mut overview,
        );
        assert_eq!(
            overview.claimable_by_platform,
            BTreeMap::from([("Codex".to_owned(), 1)])
        );
        assert_eq!(overview.needs_login, 1);
        assert_eq!(overview.current, vec!["Codex 5h 45%·周 80%".to_owned()]);
        let (tip, badge) = tray_tip(&overview);
        assert_eq!(tip, "可领 1 · 需重新登录 1 ｜ Codex 5h 45%·周 80%");
        assert_eq!(badge, Badge::Attention);
        assert_eq!(
            reminder_text(&overview),
            "今日可领取 1 项：Codex 1；另有 1 个账号需要重新登录"
        );

        // 活动套餐可领时计入；尚未开始的不算。
        let mut offers: BTreeMap<String, StatusView> = BTreeMap::new();
        offers.insert(
            "z".into(),
            StatusView {
                offers: vec![
                    crate::core::model::ClaimOffer {
                        plan_id: "p1".into(),
                        starts_at: Some(now),
                        ends_at: Some(soon),
                        ..offer_fixture()
                    },
                    crate::core::model::ClaimOffer {
                        plan_id: "p2".into(),
                        starts_at: Some(soon),
                        ends_at: None,
                        ..offer_fixture()
                    },
                ],
                ..Default::default()
            },
        );
        let mut later = Overview::default();
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let wb = Workbench::new([platform]);
        tally(
            "ZCode",
            platform,
            &wb,
            &[account("z", false)],
            &offers,
            now,
            &mut later,
        );
        assert_eq!(later.claimable(), 1);
        // 冻结账号不计入可领 / 需重新登录 / 当前额度统计。
        let mut frozen = wb;
        frozen.set_frozen_account(platform, "z", true);
        let mut skipped = Overview::default();
        tally(
            "ZCode",
            platform,
            &frozen,
            &[account("z", false)],
            &offers,
            now,
            &mut skipped,
        );
        assert_eq!(skipped.claimable(), 0);

        // 一切正常时提示用默认文案、不带角标；提醒正文为空。
        let quiet = Overview::default();
        assert_eq!(tray_tip(&quiet), ("CaDt · 栖木".to_owned(), Badge::None));
        assert_eq!(reminder_text(&quiet), "");

        // 平台很多时只列前三项，其余合并为“等”（按平台名排序）。
        let mut many = Overview::default();
        for name in ["qoder", "zcode", "workbuddy", "codex"] {
            many.claimable_by_platform.insert(name.to_owned(), 1);
        }
        assert_eq!(
            reminder_text(&many),
            "今日可领取 4 项：codex 1、qoder 1、workbuddy 1、等"
        );
        assert_eq!(short_left(1), "1 分钟");
        assert_eq!(short_left(1_500), "25 分钟");
    }

    fn offer_fixture() -> crate::core::model::ClaimOffer {
        crate::core::model::ClaimOffer {
            plan_id: String::new(),
            name: String::new(),
            description: String::new(),
            priority: 0,
            grants: Vec::new(),
            starts_at: None,
            ends_at: None,
            effective_at: None,
            source: crate::core::model::ClaimSource::Billing,
            campaign_id: None,
        }
    }

    #[test]
    fn background_refresh_loads_once_then_requeries_only_desktop_accounts() {
        use crate::app::types::{Command, JobResult};
        use crate::core::platform::Installation;
        let id = PlatformId::new(PlatformKind::Codex, Edition::International);
        let mut wb = Workbench::new([id]);
        // 没加载过：只发起一次列表刷新。
        let commands = wb.refresh_in_background(id);
        assert!(matches!(
            commands.as_slice(),
            [Command::Refresh { platform, .. }] if *platform == id
        ));
        // 列表读取中不再重复发起。
        assert!(wb.refresh_in_background(id).is_empty());
        let request = commands[0].request();
        wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Ok(Installation {
                    version: String::new(),
                    running: false,
                }),
                accounts: Ok(vec![
                    account("desk", false),
                    Account {
                        source: AccountSource::CliProfile,
                        ..account("cli", false)
                    },
                ]),
            },
        );
        // 列表到达后状态机自己会查询桌面账号，不会查询 CLI 独立配置；在途的查询不被打断。
        let request = wb
            .state(id)
            .and_then(|state| state.status_requests.get("desk").copied())
            .unwrap_or_default();
        assert!(
            wb.state(id)
                .is_some_and(|state| !state.status_requests.contains_key("cli"))
        );
        wb.apply(
            id,
            JobResult::Status {
                request,
                account_id: "desk".to_owned(),
                credits: Ok(CreditsState::NeedsLogin),
                checkin: Ok(CheckinState::Unavailable),
                offers: Ok(Vec::new()),
            },
        );
        assert!(!wb.any_status_loading());
        // 再次刷新：只重新查询桌面账号，不碰 CLI 独立配置，也不再拉列表。
        let commands = wb.refresh_in_background(id);
        assert!(matches!(
            commands.as_slice(),
            [Command::Status { account_id, .. }] if account_id == "desk"
        ));
        assert!(wb.any_status_loading());
    }
}
