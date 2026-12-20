//! Codex 自动预热调度：主线程每帧 tick，一次只预热一个桌面账号；
//! 是否真正发送请求由平台层 `warmup` 的额度窗口规则决定（窗口已活跃或周额度用尽时跳过）。

use super::{
    App, AppEvent, run_shared,
    types::{Command, JobResult},
};
use crate::core::{
    clock,
    model::{CreditsState, Edition, PlatformId, PlatformKind},
    platform::PlatformError,
};
use std::time::{Duration, Instant, SystemTime};

pub(super) const CODEX: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);
/// 预热失败后的最小重试间隔：避免短间隔设置下频繁打官方接口。
const FAILURE_COOLDOWN: Duration = Duration::from_secs(600);
/// 5 小时窗口重置后稍等片刻再检查：避免刚好在重置那一秒读取到旧窗口。
const RESET_GRACE: Duration = Duration::from_secs(15);
const FIVE_HOUR_WINDOW_SECS: u64 = 18_000;

/// 账号是否参与自动预热：未配置过（`None`）时全部参与；显式列表里一个都没勾时不预热任何账号。
fn warmup_account_selected(selected: Option<&[String]>, account_id: &str) -> bool {
    selected.is_none_or(|ids| ids.iter().any(|id| id == account_id))
}

/// 5 小时窗口仍在使用中（剩余 < 100%）且尚未重置时，返回距重置还要等多久。
/// 空闲窗口（剩余 100%）与已到重置时间的旧读数不算，避免把排期错误地提前。
fn active_five_hour_reset(credits: &CreditsState, now: SystemTime) -> Option<Duration> {
    let CreditsState::Usage(usage) = credits else {
        return None;
    };
    let window = usage
        .windows
        .iter()
        .find(|window| window.seconds == Some(FIVE_HOUR_WINDOW_SECS))?;
    if window.remaining_percent? >= 100.0 {
        return None;
    }
    let remaining = window.resets_at?.duration_since(now).ok()?;
    (!remaining.is_zero()).then_some(remaining)
}

/// 把排期提前到「5 小时窗口重置 + 缓冲」：窗口一重置，自动预热就能在后台自行恢复，
/// 不用等下一个固定的 30 分钟间隔，也不用手动刷新。
fn earlier_wake(now: Instant, remaining: Duration, scheduled: Instant) -> Instant {
    (now + remaining + RESET_GRACE).min(scheduled)
}

impl App {
    pub(crate) fn tick_codex_auto_warmup(&mut self) {
        if !self.settings.codex_auto_warmup {
            self.codex_auto_warmup_next.clear();
            return;
        }
        if self.codex_auto_warmup_inflight.is_some() {
            return;
        }
        // 限定时段：本地时间不在 [start, end) 内时整轮跳过，等进入时段后自然恢复。
        if self.settings.codex_auto_warmup_schedule {
            let Some(minute) = clock::local_minute(SystemTime::now()) else {
                return;
            };
            let (start, end) = self.settings.warmup_window();
            if !crate::core::settings::in_daily_window(start, end, minute) {
                return;
            }
        }
        let Some(state) = self.workbench.state(CODEX) else {
            return;
        };
        // 用户正在做切换、添加、领取或正在查额度时先不抢共享平台锁。
        if state.global_busy.is_some()
            || state.oauth.is_some()
            || state.reset_cards.open
            || !state.busy.is_empty()
            || state.accounts_loading
            || state.accounts_error.is_some()
            || state.statuses.values().any(|status| status.loading)
        {
            return;
        }
        let now = Instant::now();
        let interval = Duration::from_secs(
            self.settings
                .codex_auto_warmup_interval_minutes
                .clamp(5, 1440)
                * 60,
        );
        let selected = self.settings.codex_auto_warmup_accounts.as_deref();
        // 已查询到的额度里若 5 小时窗口还在使用中，把下一轮排期提前到它重置之后：
        // 固定间隔会让重置后最多多等一个间隔，看起来像「只有手动刷新才预热」。
        let now_wall = SystemTime::now();
        let reset_hints: Vec<(String, Duration)> = state
            .accounts
            .iter()
            .filter(|account| {
                account.id.starts_with("cxa-")
                    && warmup_account_selected(selected, &account.id)
                    && self.codex_auto_warmup_next.contains_key(&account.id)
            })
            .filter_map(|account| {
                let status = state.statuses.get(&account.id)?;
                let remaining = active_five_hour_reset(&status.credits, now_wall)?;
                Some((account.id.clone(), remaining))
            })
            .collect();
        for (account_id, remaining) in reset_hints {
            if let Some(at) = self.codex_auto_warmup_next.get_mut(&account_id) {
                *at = earlier_wake(now, remaining, *at);
            }
        }
        let Some(account_id) = state
            .accounts
            .iter()
            .find(|account| {
                account.id.starts_with("cxa-")
                    && warmup_account_selected(selected, &account.id)
                    && self
                        .codex_auto_warmup_next
                        .get(&account.id)
                        .is_none_or(|at| now >= *at)
            })
            .map(|account| account.id.clone())
        else {
            return;
        };
        let Some(slot) = self.platforms.get(&CODEX).cloned() else {
            return;
        };
        self.codex_auto_warmup_next
            .insert(account_id.clone(), now + interval);
        self.codex_auto_warmup_inflight = Some(account_id.clone());
        let spawned = self.queue.spawn(move |sink| {
            let command = Command::Warmup {
                platform: CODEX,
                request: 0,
                account_id: account_id.clone(),
            };
            let result = match run_shared(&slot, &command) {
                JobResult::WarmedUp { result, .. } => result,
                _ => Err(PlatformError::Unavailable),
            };
            sink.send(AppEvent::CodexAutoWarmup {
                platform: CODEX,
                account_id,
                result,
            });
        });
        if spawned.is_err() {
            self.codex_auto_warmup_inflight = None;
            self.codex_auto_warmup_status = Some("自动预热未能启动后台任务，稍后会再试。".into());
        }
    }

    pub(super) fn codex_auto_warmup_finished(
        &mut self,
        platform: PlatformId,
        account_id: String,
        result: Result<String, PlatformError>,
    ) {
        if self.codex_auto_warmup_inflight.as_deref() == Some(account_id.as_str()) {
            self.codex_auto_warmup_inflight = None;
        }
        let label = self
            .workbench
            .state(platform)
            .and_then(|state| state.accounts.iter().find(|a| a.id == account_id))
            .map(|account| account.label.trim().to_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| "已保存账号".into());
        let stamp = clock::local_datetime(SystemTime::now()).unwrap_or_default();
        match result {
            Ok(text) => {
                self.codex_auto_warmup_status =
                    Some(format!("上次自动预热 {stamp} · {label}：{text}"));
                let commands = self.workbench.auto_refresh_status(platform, &account_id);
                self.dispatch(commands);
            }
            Err(error) => {
                let interval = Duration::from_secs(
                    self.settings
                        .codex_auto_warmup_interval_minutes
                        .clamp(5, 1440)
                        * 60,
                );
                let next = Instant::now() + interval.max(FAILURE_COOLDOWN);
                self.codex_auto_warmup_next.insert(account_id, next);
                self.codex_auto_warmup_status =
                    Some(format!("上次自动预热 {stamp} · {label} 未完成：{error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfigured_selection_includes_every_account() {
        assert!(warmup_account_selected(None, "cxa-1"));
    }

    #[test]
    fn explicit_selection_only_includes_listed_accounts() {
        let picked = vec!["cxa-1".to_owned(), "cxa-3".to_owned()];
        assert!(warmup_account_selected(Some(&picked), "cxa-1"));
        assert!(!warmup_account_selected(Some(&picked), "cxa-2"));
        assert!(warmup_account_selected(Some(&picked), "cxa-3"));
    }

    #[test]
    fn empty_selection_warms_nothing() {
        let none: Vec<String> = Vec::new();
        assert!(!warmup_account_selected(Some(&none), "cxa-1"));
    }

    fn usage_with(remaining_percent: Option<f64>, resets_at: Option<SystemTime>) -> CreditsState {
        CreditsState::Usage(crate::core::model::Usage {
            lines: Vec::new(),
            windows: vec![
                crate::core::model::UsageWindow {
                    label: "5 小时窗口".into(),
                    line: 0,
                    remaining_percent,
                    unlimited: false,
                    seconds: Some(FIVE_HOUR_WINDOW_SECS),
                    resets_at,
                    show_used: false,
                },
                crate::core::model::UsageWindow {
                    label: "一周窗口".into(),
                    line: 1,
                    remaining_percent: Some(80.0),
                    unlimited: false,
                    seconds: Some(604_800),
                    resets_at: resets_at.map(|at| at + Duration::from_secs(86_400)),
                    show_used: false,
                },
            ],
            observed_at: SystemTime::UNIX_EPOCH,
            valid_until: SystemTime::UNIX_EPOCH,
            exhausted: false,
        })
    }

    #[test]
    fn active_five_hour_window_wakes_at_reset_plus_grace() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let reset = now_wall + Duration::from_secs(600);
        let remaining = active_five_hour_reset(&usage_with(Some(0.0), Some(reset)), now_wall)
            .expect("在用窗口应给出距重置的等待时间");
        assert_eq!(remaining, Duration::from_secs(600));

        let now = Instant::now();
        let scheduled = now + Duration::from_secs(1_800);
        assert_eq!(
            earlier_wake(now, remaining, scheduled),
            now + Duration::from_secs(615),
            "应提前到窗口重置后 15 秒，而不是等满 30 分钟"
        );
        // 排期本来就早于重置时刻时不动。
        let sooner = now + Duration::from_secs(60);
        assert_eq!(earlier_wake(now, remaining, sooner), sooner);
    }

    #[test]
    fn idle_or_stale_five_hour_window_does_not_pull_schedule() {
        let now_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        // 空闲窗口剩余 100%：上游的 reset_at 只是“从现在起 5 小时”，不是真实排期点。
        let idle_reset = now_wall + Duration::from_secs(18_000);
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(100.0), Some(idle_reset)), now_wall),
            None
        );
        // 已过重置时间的旧读数。
        let stale_reset = now_wall - Duration::from_secs(1);
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(0.0), Some(stale_reset)), now_wall),
            None
        );
        // 没有剩余百分比、没有重置时间或不是用量读数（查询失败等）都不参与提前。
        assert_eq!(
            active_five_hour_reset(&usage_with(None, Some(idle_reset)), now_wall),
            None
        );
        assert_eq!(
            active_five_hour_reset(&usage_with(Some(50.0), None), now_wall),
            None
        );
        assert_eq!(
            active_five_hour_reset(&CreditsState::Unavailable("离线".into()), now_wall),
            None
        );
    }
}
