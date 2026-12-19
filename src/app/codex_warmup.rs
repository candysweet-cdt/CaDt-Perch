//! Codex 自动预热调度：主线程每帧 tick，一次只预热一个桌面账号；
//! 是否真正发送请求由平台层 `warmup` 的额度窗口规则决定（窗口已活跃或周额度用尽时跳过）。

use super::{
    App, AppEvent, run_shared,
    types::{Command, JobResult},
};
use crate::core::{
    clock,
    model::{Edition, PlatformId, PlatformKind},
    platform::PlatformError,
};
use std::time::{Duration, Instant, SystemTime};

pub(super) const CODEX: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);
/// 预热失败后的最小重试间隔：避免短间隔设置下频繁打官方接口。
const FAILURE_COOLDOWN: Duration = Duration::from_secs(600);

/// 账号是否参与自动预热：未配置过（`None`）时全部参与；显式列表里一个都没勾时不预热任何账号。
fn warmup_account_selected(selected: Option<&[String]>, account_id: &str) -> bool {
    selected.is_none_or(|ids| ids.iter().any(|id| id == account_id))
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
}
