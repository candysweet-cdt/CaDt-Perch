//! 首页与预警共用同一份账号快照。只有成功回执能推进预测，绘制页面不会触发查询。
use super::{App, Workbench, types::StatusView};
use crate::core::{
    clock,
    model::{self, AccountSource, CheckinState, CreditsState, PlatformId, UsageWindow},
    schedule::platform_display_name,
    tray,
};
use std::{collections::BTreeMap, time::SystemTime};

#[derive(Default)]
pub(crate) struct Dashboard {
    pub total: usize,
    pub claimed: usize,
    pub claimable: usize,
    pub expired: usize,
    pub frozen: usize,
    pub loading: bool,
    pub errors: Vec<PlatformId>,
    pub accounts: Vec<Row>,
    pub resets: Vec<Reset>,
}

pub(crate) struct Row {
    pub platform: PlatformId,
    pub id: String,
    pub title: String,
    pub current: bool,
    pub todo: Vec<String>,
}

pub(crate) struct Reset {
    pub index: usize,
    pub at: SystemTime,
    pub label: String,
    pub remaining: Option<f64>,
    pub stale: bool,
}

#[derive(Default)]
pub(super) struct Alerts {
    accounts: BTreeMap<(PlatformId, String), BTreeMap<String, Reading>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Risk {
    Low,
    Early,
}

struct Reading {
    reset: Option<SystemTime>,
    since: u64,
    initial: f64,
    latest: u64,
    value: f64,
    risk: Option<Risk>,
}

fn percentage(w: &UsageWindow) -> Option<f64> {
    w.remaining_percent
        .filter(|v| (0.0..=100.0).contains(v) && !w.unlimited)
}

impl Reading {
    fn observe(&mut self, ts: u64, value: f64, reset: Option<SystemTime>, threshold: u8) -> bool {
        if ts < self.latest {
            return false;
        }
        // 更换窗口、额度回升或样本跨度超过一天时重建基线。
        if self.reset != reset || self.value < value || ts.saturating_sub(self.since) > 86400 {
            let low = self.reset == reset
                && self.risk == Some(Risk::Low)
                && value <= f64::from(threshold);
            *self = Self::new(ts, value, reset);
            if low {
                self.risk = Some(Risk::Low);
            }
        }
        self.latest = ts;
        self.value = value;
        let elapsed = ts.saturating_sub(self.since);
        let used = self.initial - value;
        let risk = if value <= f64::from(threshold) {
            Some(Risk::Low)
        } else if elapsed >= 600
            && used > 0.0
            && reset.is_some_and(|at| {
                value * (elapsed as f64) < used * clock::unix_secs(at).saturating_sub(ts) as f64
            })
        {
            Some(Risk::Early)
        } else {
            None
        };
        let notify = risk.is_some() && risk != self.risk;
        self.risk = risk;
        notify
    }

    fn new(ts: u64, value: f64, reset: Option<SystemTime>) -> Self {
        Self {
            since: ts,
            initial: value,
            reset,
            latest: ts,
            value,
            risk: None,
        }
    }
}

impl Alerts {
    fn observe(
        &mut self,
        platform: PlatformId,
        id: &str,
        credits: &CreditsState,
        now: SystemTime,
        threshold: u8,
    ) -> Option<String> {
        let CreditsState::Usage(usage) = credits else {
            return None;
        };
        if threshold == 0 || usage.valid_until <= now || usage.observed_at > now {
            return None;
        }
        let ts = clock::unix_secs(usage.observed_at);
        let rows = self.accounts.entry((platform, id.into())).or_default();
        rows.retain(|label, _| usage.windows.iter().any(|w| w.label == *label));
        let mut notices = Vec::new();
        for w in &usage.windows {
            let Some(value) = percentage(w) else { continue };
            if w.resets_at.is_some_and(|at| at <= now) {
                continue;
            }
            let r = rows
                .entry(w.label.clone())
                .or_insert_with(|| Reading::new(ts, value, w.resets_at));
            if r.observe(ts, value, w.resets_at, threshold) {
                notices.push(if r.risk == Some(Risk::Low) {
                    format!("剩余 {value:.0}%")
                } else {
                    "预计在重置前用尽".into()
                });
            }
        }
        (!notices.is_empty()).then(|| {
            format!(
                "{} · {}，请在总览查看。",
                platform_display_name(platform),
                notices.join("、")
            )
        })
    }

    fn dashboard(&self, wb: &Workbench, masked: bool, now: SystemTime) -> Dashboard {
        let mut data = Dashboard::default();
        let today = clock::local_date(now);
        for platform in wb.platform_ids() {
            let Some(state) = wb.state(platform) else {
                continue;
            };
            data.loading |= state.accounts_loading || state.statuses.values().any(|s| s.loading);
            if state.accounts_error.is_some() {
                data.errors.push(platform);
            }
            for a in &state.accounts {
                if a.source != AccountSource::Desktop {
                    continue;
                }
                data.total += 1;
                if wb.is_frozen(platform, &a.id) {
                    data.frozen += 1;
                    continue;
                }
                let name = if a.label.trim().is_empty() {
                    &a.detail
                } else {
                    &a.label
                };
                let title = model::detail_text(name, masked);
                let mut row = Row {
                    platform,
                    id: a.id.clone(),
                    current: a.current,
                    title: if title.is_empty() {
                        "未命名账号".into()
                    } else {
                        title
                    },
                    todo: Vec::new(),
                };
                if let Some(status) = state.statuses.get(&a.id) {
                    if matches!(status.credits, CreditsState::NeedsLogin) {
                        data.expired += 1;
                        row.todo.push("需重新登录".into());
                    } else if status.credits_error.is_some()
                        || matches!(status.credits, CreditsState::Unavailable(_))
                    {
                        row.todo.push("额度查询失败".into());
                    }
                    let checked =
                        today.is_some() && status.checkin_at.and_then(clock::local_date) == today;
                    let offers = status.offers.iter().filter(|o| o.claimable_at(now));
                    let ends = offers.clone().filter_map(|o| o.ends_at).min();
                    if (checked && status.checkin == CheckinState::Available) || offers.count() > 0
                    {
                        data.claimable += 1;
                        row.todo.push(
                            ends.and_then(clock::local_md_hms)
                                .map(|t| format!("可领 · {t} 截止"))
                                .unwrap_or_else(|| "可领取".into()),
                        );
                    } else if checked && status.checkin == CheckinState::Claimed {
                        data.claimed += 1;
                    }
                    self.windows(&mut data, &mut row, status, now);
                }
                data.accounts.push(row);
            }
        }
        data.resets.sort_by_key(|r| r.at);
        data
    }

    fn windows(&self, data: &mut Dashboard, row: &mut Row, status: &StatusView, now: SystemTime) {
        let CreditsState::Usage(usage) = &status.credits else {
            return;
        };
        let stale = status.credits_error.is_some() || usage.valid_until <= now;
        let readings = self.accounts.get(&(row.platform, row.id.clone()));
        for w in &usage.windows {
            if w.unlimited || w.resets_at.is_some_and(|at| at <= now) {
                continue;
            }
            if let Some(at) = w.resets_at.filter(|t| clock::local_parts(*t).is_some()) {
                data.resets.push(Reset {
                    index: data.accounts.len(),
                    at,
                    label: w.label.clone(),
                    remaining: percentage(w),
                    stale,
                });
            }
            if status.credits_error.is_none()
                && let Some(r) = readings.and_then(|rs| rs.get(&w.label))
                && r.latest == clock::unix_secs(usage.observed_at)
                && r.reset == w.resets_at
                && percentage(w) == Some(r.value)
                && let Some(risk) = r.risk
            {
                let desc = match risk {
                    Risk::Low => "余量低",
                    Risk::Early => "预计提前用尽",
                };
                let age = if stale { " · 上次读数" } else { "" };
                row.todo
                    .push(format!("{} {desc} {:.0}%{age}", w.label, r.value));
            }
        }
    }
}

impl App {
    pub(crate) fn dashboard(&self, now: SystemTime) -> Dashboard {
        self.background
            .alerts
            .dashboard(&self.workbench, self.mask_contacts(), now)
    }
    pub(super) fn observe_quota(&mut self, platform: PlatformId, id: &str, credits: &CreditsState) {
        self.background.alerts.accounts.retain(|(p, key), _| {
            *p != platform
                || self
                    .workbench
                    .state(*p)
                    .is_some_and(|s| s.statuses.contains_key(key))
                    && !self.workbench.is_frozen(*p, key)
        });
        if !self.workbench.is_frozen(platform, id)
            && let Some(text) = self.background.alerts.observe(
                platform,
                id,
                credits,
                SystemTime::now(),
                self.settings.quota_alert_percent,
            )
        {
            tray::notify("额度预警", &text);
        }
    }
    pub(crate) fn set_quota_alert(&mut self, percent: u8) {
        self.settings.quota_alert_percent = percent.min(100);
        self.background.alerts = Alerts::default();
        self.save_settings();
        if percent > 0 {
            for platform in self.workbench.platform_ids() {
                if let Some(state) = self.workbench.state(platform) {
                    for (id, s) in &state.statuses {
                        if s.credits_error.is_none() && !self.workbench.is_frozen(platform, id) {
                            self.background.alerts.observe(
                                platform,
                                id,
                                &s.credits,
                                SystemTime::now(),
                                percent,
                            );
                        }
                    }
                }
            }
        }
    }
    pub(crate) fn refresh_dashboard(&mut self) {
        let ids: Vec<_> = super::PLATFORMS
            .into_iter()
            .filter_map(|id| {
                self.workbench
                    .state(id)
                    .filter(|s| s.busy.is_empty() && !s.accounts_loading)
                    .map(|_| id)
            })
            .collect();
        let commands = ids
            .into_iter()
            .flat_map(|id| self.workbench.relist(id))
            .collect();
        self.dispatch(commands);
        self.request_analysis();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warning_requires_a_real_percentage_and_new_risk() {
        for v in [f64::NAN, -1.0, 101.0] {
            assert_eq!(
                percentage(&UsageWindow {
                    remaining_percent: Some(v),
                    ..Default::default()
                }),
                None
            );
        }
        let at = clock::from_unix_secs(18000);
        let mut r = Reading::new(0, 90., at);
        assert!(!r.observe(20, 80., at, 20));
        assert!(r.observe(900, 70., at, 20));
        assert_eq!(r.risk, Some(Risk::Early));
        assert!(!r.observe(1200, 60., at, 20));
        assert!(r.observe(1300, 20., at, 20));
        assert!(!r.observe(1400, 10., at, 20));
        assert!(!r.observe(1500, 95., at, 20));
        assert_eq!(r.risk, None);
        assert!(!r.observe(1400, 5., at, 20));
        assert!(r.observe(1600, 0., at, 20));
    }
    #[test]
    fn dashboard_excludes_frozen_profiles_stale_checkins_and_past_windows() {
        use super::super::types::{Command, JobResult};
        use crate::core::{
            model::{Account, Usage},
            platform::PlatformError,
        };
        use std::time::Duration;
        let id = crate::app::PLATFORMS[0];
        let mut wb = Workbench::new([id]);
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        let accounts = ["one", "two", "frozen", "profile"].map(|key| Account {
            id: key.into(),
            label: "示例".into(),
            detail: String::new(),
            current: key == "one",
            last_started_at: None,
            source: if key == "profile" {
                AccountSource::CliProfile
            } else {
                AccountSource::Desktop
            },
            auth_platform: None,
        });
        wb.set_frozen_account(id, "frozen", true);
        let request = wb.refresh()[0].request();
        let jobs = wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Err(PlatformError::NotInstalled),
                accounts: Ok(accounts.into()),
            },
        );
        assert_eq!(jobs.len(), 2);
        for job in jobs {
            let Command::Status {
                request,
                account_id,
                ..
            } = job
            else {
                panic!()
            };
            let first = account_id == "one";
            let usage = Usage {
                observed_at: now,
                valid_until: now + hour,
                exhausted: false,
                lines: vec![],
                windows: [now + hour * 2, now - hour, now + hour]
                    .map(|at| UsageWindow {
                        label: "测试窗口".into(),
                        resets_at: Some(at),
                        remaining_percent: None,
                        ..Default::default()
                    })
                    .into(),
            };
            wb.apply(
                id,
                JobResult::Status {
                    request,
                    account_id,
                    credits: Ok(if first {
                        CreditsState::Usage(usage)
                    } else {
                        CreditsState::NeedsLogin
                    }),
                    checkin: Ok(if first {
                        CheckinState::Claimed
                    } else {
                        CheckinState::Unavailable
                    }),
                    offers: Ok(vec![]),
                },
            );
        }
        let alerts = Alerts::default();
        let data = alerts.dashboard(&wb, true, now);
        assert_eq!(
            (data.total, data.frozen, data.claimed, data.expired),
            (3, 1, 1, 1)
        );
        assert_eq!(data.accounts.len(), 2);
        assert_eq!(data.resets.len(), 2);
        assert_eq!(data.resets[0].at, now + hour);
        assert!(data.resets[0].remaining.is_none());
        let tomorrow = alerts.dashboard(&wb, true, now + hour * 26);
        assert_eq!(tomorrow.claimed, 0);
        assert!(tomorrow.resets.is_empty());
    }
}
