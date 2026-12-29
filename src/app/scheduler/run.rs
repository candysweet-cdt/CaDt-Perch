//! 定时任务运行执行器：逐账号串行派发、账号级精准重试与 ZCode 验证码续接。
//! 后台任务通过 `AppEvent` 回传结果，过期回执按 `step_request` 自动丢弃。

use super::{
    DeferredStart, Scheduler,
    runner::{self, AccountOutcome},
    zcode::{Session as ZCodeSession, Transition as ZCodeTransition, ZCodeEvent},
};
use crate::{
    app::{AppEvent, JobQueue, PlatformSlot, Workbench},
    core::{
        clock,
        model::{AccountSource, CreditsState, PlatformId},
        schedule::{
            PendingRetry, RetryPolicy, RunRecord, RunTrigger, ScheduleTask, TriggerRule,
            platform_display_name,
        },
        secret, tray,
    },
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime},
};

const ACCOUNT_GAP: Duration = Duration::from_millis(800);

pub(super) struct ActiveRun {
    pub(super) task_id: String,
    pub(super) task_name: String,
    pub(super) platform: PlatformId,
    pub(super) trigger: RunTrigger,
    pub(super) verify_first: bool,
    pub(super) started_at: u64,
    pub(super) attempt: u8,
    pub(super) max_attempts: u8,
    pub(super) base_interval_secs: u32,
    pub(super) step_request: u64,
    pub(super) in_flight: bool,
    pub(super) gap_until: Option<Instant>,
    pub(super) slot: PlatformSlot,
    pub(super) pending: VecDeque<String>,
    /// 本轮正在处理的账号 ID（非 ZCode 平台没有会话对象可查，重试与回刷都依赖它）。
    pub(super) current_account: String,
    pub(super) total_in_round: usize,
    pub(super) done_in_round: usize,
    pub(super) claimed: usize,
    pub(super) already: usize,
    pub(super) skipped: usize,
    pub(super) failed: usize,
    pub(super) retry_accounts: Vec<String>,
    pub(super) uncertain_accounts: Vec<String>,
    pub(super) refreshed_accounts: Vec<String>,
    pub(super) needs_attention: bool,
    pub(super) rate_limited_stop: bool,
    pub(super) notes: Vec<String>,
    pub(super) zcode: Option<ZCodeSession>,
}

impl Scheduler {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_run(
        &mut self,
        workbench: &Workbench,
        platforms: &std::collections::BTreeMap<PlatformId, PlatformSlot>,
        queue: &JobQueue<AppEvent>,
        task: &ScheduleTask,
        trigger: RunTrigger,
        attempt: u8,
        forced_accounts: Option<Vec<String>>,
        prior_counts: (usize, usize, usize),
        uncertain_accounts: Vec<String>,
    ) {
        let Some(platform) = task.platform_id() else {
            return;
        };
        let Some(slot) = platforms.get(&platform).cloned() else {
            return;
        };
        let step_request = self.alloc_request();
        let retry_cfg = task.retry.normalized();
        let (claimed, already, mut skipped) = prior_counts;

        let (pending_ids, frozen_skipped, needs_load) = if let Some(forced) = forced_accounts {
            let (ids, frozen) = split_unfrozen(workbench, platform, forced);
            (ids, frozen, false)
        } else {
            let cached = resolve_target_accounts(workbench, task);
            if cached.is_empty() {
                (Vec::new(), 0, true)
            } else {
                let (ids, frozen) = split_unfrozen(workbench, platform, cached);
                (ids, frozen, false)
            }
        };
        skipped += frozen_skipped;
        let pending = VecDeque::from(pending_ids);
        let total_in_round = pending.len();
        let pending_empty = pending.is_empty();
        let is_zcode = runner::platform_is_zcode(platform);
        self.active = Some(ActiveRun {
            task_id: task.id.clone(),
            task_name: task.display_name(),
            platform,
            trigger,
            // 短暂休眠落在原有宽限期内，也要先核实启用了补执行的任务。
            verify_first: trigger == RunTrigger::CatchUp
                || (trigger == RunTrigger::Scheduled && task.catch_up_since.is_some()),
            started_at: clock::unix_secs(SystemTime::now()),
            attempt,
            max_attempts: if retry_cfg.enabled {
                retry_cfg.max_attempts
            } else {
                0
            },
            base_interval_secs: retry_cfg.base_interval_secs,
            step_request,
            in_flight: needs_load,
            gap_until: None,
            slot,
            pending: pending.clone(),
            current_account: String::new(),
            total_in_round,
            done_in_round: 0,
            claimed,
            already,
            skipped,
            failed: 0,
            retry_accounts: Vec::new(),
            uncertain_accounts,
            refreshed_accounts: Vec::new(),
            needs_attention: false,
            rate_limited_stop: false,
            notes: if frozen_skipped > 0 {
                vec![frozen_skip_note(frozen_skipped)]
            } else {
                Vec::new()
            },
            zcode: None,
        });

        if needs_load {
            let spawned = queue.spawn(move |sink| {
                let result = runner::load_desktop_account_ids(platform);
                sink.send(AppEvent::ScheduleAccountsLoaded {
                    request: step_request,
                    result,
                });
            });
            if spawned.is_err() {
                self.active = None;
            }
            return;
        }

        if pending_empty {
            self.finish_run(workbench);
            return;
        }

        if is_zcode {
            // ZCode 需要主线程协调验证码辅助窗，统一通过 advance_active 推进。
            if let Some(run) = self.active.as_mut() {
                run.gap_until = Some(Instant::now());
            }
        } else {
            self.dispatch_next_account(queue);
        }
    }

    /// 帧内推进账号间隔等待（不阻塞主线程）。
    pub(super) fn tick_active(&mut self, workbench: &Workbench, queue: &JobQueue<AppEvent>) {
        let ready = self.active.as_ref().is_some_and(|run| {
            !run.in_flight
                && run.zcode.is_none()
                && run.gap_until.is_some_and(|at| Instant::now() >= at)
        });
        if ready {
            if self.close_expired_catch_up(workbench) {
                return;
            }
            self.dispatch_next_account(queue);
        }
    }

    fn close_expired_catch_up(&mut self, workbench: &Workbench) -> bool {
        let Some(run) = &mut self.active else {
            return false;
        };
        if run.trigger != RunTrigger::CatchUp
            || crate::core::schedule::same_day(run.started_at, clock::unix_secs(SystemTime::now()))
        {
            return false;
        }
        run.skipped += run.pending.len();
        run.pending.clear();
        run.retry_accounts.clear();
        run.notes.push("已跨日，剩余账号跳过补执行".into());
        self.finish_run(workbench);
        true
    }

    pub(super) fn on_accounts_loaded(
        &mut self,
        request: u64,
        result: Result<Vec<String>, String>,
        workbench: &Workbench,
        queue: &JobQueue<AppEvent>,
    ) {
        let Some(run) = self.active.as_mut() else {
            return;
        };
        if run.step_request != request || !run.in_flight {
            return;
        }
        run.in_flight = false;
        match result {
            Ok(ids) => {
                let filtered = filter_account_ids(&run.task_id, ids, &self.data.tasks);
                let (ids, frozen) = split_unfrozen(workbench, run.platform, filtered);
                if frozen > 0 {
                    run.skipped += frozen;
                    push_note(&mut run.notes, &frozen_skip_note(frozen), true);
                }
                run.total_in_round = ids.len();
                run.pending = VecDeque::from(ids);
                if run.pending.is_empty() {
                    self.finish_run(workbench);
                } else if !self.close_expired_catch_up(workbench) {
                    self.dispatch_next_account(queue);
                }
            }
            Err(reason) => {
                run.notes.push(reason);
                run.failed += 1;
                self.finish_run(workbench);
            }
        }
    }

    pub(super) fn dispatch_next_account(&mut self, queue: &JobQueue<AppEvent>) {
        let Some(run) = self.active.as_mut() else {
            return;
        };
        if run.in_flight {
            return;
        }
        if run.rate_limited_stop {
            while let Some(rest) = run.pending.pop_front() {
                run.retry_accounts.push(rest);
                run.failed += 1;
            }
            run.gap_until = None;
            return;
        }
        let Some(account_id) = run.pending.pop_front() else {
            run.gap_until = None;
            return;
        };
        run.current_account = account_id.clone();
        self.next_request = self.next_request.wrapping_add(1).max(1);
        let step_request = self.next_request;
        run.step_request = step_request;
        run.in_flight = true;
        run.gap_until = None;

        let check_first =
            run.verify_first || run.attempt > 0 || run.uncertain_accounts.contains(&account_id);
        if runner::platform_is_zcode(run.platform) {
            let session = ZCodeSession::new(run.slot.clone(), account_id, check_first);
            if session.start_offers(step_request, queue) {
                run.zcode = Some(session);
            } else {
                run.in_flight = false;
                run.failed += 1;
                run.retry_accounts.push(session.account_id().to_owned());
                run.gap_until = Some(Instant::now() + ACCOUNT_GAP);
            }
            return;
        }

        let slot = run.slot.clone();
        let platform = run.platform;
        let id_for_job = account_id.clone();
        let spawned = queue.spawn(move |sink| {
            let outcome = runner::run_daily_account(&slot, platform, &id_for_job, check_first);
            sink.send(AppEvent::ScheduleDailyStep {
                request: step_request,
                account_id: id_for_job,
                outcome,
            });
        });
        if spawned.is_err() {
            run.in_flight = false;
            run.failed += 1;
            run.retry_accounts.push(account_id);
            run.gap_until = Some(Instant::now() + ACCOUNT_GAP);
        }
    }

    pub(super) fn on_daily_step(
        &mut self,
        request: u64,
        account_id: String,
        outcome: AccountOutcome,
        workbench: &Workbench,
        queue: &JobQueue<AppEvent>,
    ) {
        let matches = self
            .active
            .as_ref()
            .is_some_and(|run| run.in_flight && run.step_request == request && run.zcode.is_none());
        if !matches {
            return;
        }
        let _ = account_id;
        self.finish_current_account(outcome, workbench, queue);
    }

    pub(super) fn on_zcode_event(
        &mut self,
        event: ZCodeEvent,
        workbench: &Workbench,
        queue: &JobQueue<AppEvent>,
    ) {
        let Some(run) = self.active.as_mut() else {
            return;
        };
        if !run.in_flight || run.step_request != event.request() {
            return;
        }
        let transition = match (run.zcode.as_mut(), event) {
            (
                Some(session),
                ZCodeEvent::Offers {
                    account_id,
                    outcome,
                    ..
                },
            ) if session.account_id() == account_id => {
                session.on_offers(run.step_request, outcome, queue)
            }
            (
                Some(session),
                ZCodeEvent::Prepared {
                    account_id,
                    plan_id,
                    outcome,
                    ..
                },
            ) if session.account_id() == account_id => {
                let _ = plan_id;
                session.on_prepared(run.step_request, *outcome, queue)
            }
            (
                Some(session),
                ZCodeEvent::Submitted {
                    account_id,
                    outcome,
                    ..
                },
            ) if session.account_id() == account_id => {
                session.on_submitted(run.step_request, outcome, queue)
            }
            (Some(session), ZCodeEvent::Captcha { outcome, .. }) => {
                session.on_captcha(run.step_request, outcome, queue)
            }
            _ => return,
        };

        match transition {
            ZCodeTransition::Continue
            | ZCodeTransition::WaitBackground
            | ZCodeTransition::WaitCaptcha
            | ZCodeTransition::WaitTrayWindow { .. } => {}
            ZCodeTransition::Done(account_outcome) => {
                run.zcode = None;
                self.finish_current_account(account_outcome, workbench, queue);
            }
        }
    }

    pub(super) fn finish_current_account(
        &mut self,
        outcome: AccountOutcome,
        workbench: &Workbench,
        queue: &JobQueue<AppEvent>,
    ) {
        let Some(run) = self.active.as_mut() else {
            return;
        };
        let current_id = std::mem::take(&mut run.current_account);
        run.in_flight = false;
        run.done_in_round += 1;
        run.gap_until = Some(Instant::now() + ACCOUNT_GAP);
        push_note(&mut run.notes, "有账号需重新登录", outcome.needs_login());

        match outcome {
            AccountOutcome::Claimed => {
                run.claimed += 1;
                if !current_id.is_empty() {
                    run.refreshed_accounts.push(current_id);
                }
            }
            AccountOutcome::Already => {
                run.already += 1;
            }
            AccountOutcome::Skipped { .. } => {
                run.skipped += 1;
            }
            AccountOutcome::Failed {
                reason,
                retryable,
                rate_limited,
                uncertain,
                ..
            } => {
                run.failed += 1;
                push_note(&mut run.notes, &reason, !reason.is_empty());
                if retryable {
                    run.retry_accounts.push(current_id.clone());
                    if uncertain {
                        run.uncertain_accounts.push(current_id);
                    }
                }
                if rate_limited {
                    run.rate_limited_stop = true;
                }
            }
        }

        if run.rate_limited_stop || run.pending.is_empty() {
            self.finish_run(workbench);
        } else if !runner::platform_is_zcode(run.platform) {
            let _ = queue;
        }
    }

    fn finish_run(&mut self, _workbench: &Workbench) {
        let Some(mut run) = self.active.take() else {
            return;
        };
        let now_secs = clock::unix_secs(SystemTime::now());
        let task_snapshot = self
            .data
            .tasks
            .iter()
            .find(|t| t.id == run.task_id)
            .cloned();

        if !run.refreshed_accounts.is_empty() {
            // 记录待回刷账号，由 App::take_refreshes 在主循环统一派发只读刷新命令。
            self.pending_refreshes
                .push((run.platform, std::mem::take(&mut run.refreshed_accounts)));
        }

        // 空账号 ID 不是可重试目标，避免把空串写进重试队列（会被当作无效账号反复失败）。
        run.retry_accounts.retain(|id| !id.trim().is_empty());

        // 若存在可重试失败的账号且尚未达到重试上限，安排账号级退避重试。
        if !run.retry_accounts.is_empty()
            && run.max_attempts > 0
            && run.attempt < run.max_attempts
            && let Some(task) = self.data.tasks.iter_mut().find(|t| t.id == run.task_id)
            && task.enabled
        {
            let next_attempt = run.attempt + 1;
            let policy = RetryPolicy {
                enabled: true,
                max_attempts: run.max_attempts,
                base_interval_secs: run.base_interval_secs,
            };
            let delay = policy.delay_secs(next_attempt);
            let mut accounts = run.retry_accounts;
            accounts.sort();
            accounts.dedup();
            task.pending_retry = Some(PendingRetry {
                catch_up: run.trigger == RunTrigger::CatchUp,
                scheduled_at: now_secs,
                account_ids: accounts,
                attempt: next_attempt,
                max_attempts: run.max_attempts,
                base_interval_secs: run.base_interval_secs,
                next_retry_at: now_secs.saturating_add(delay),
                claimed: run.claimed,
                already: run.already,
                skipped: run.skipped,
                last_error: run
                    .uncertain_accounts
                    .first()
                    .map(|_| "上次结果未知，将先核对再重试".to_owned())
                    .or_else(|| run.notes.first().cloned()),
            });
            let _ = self.persist();
            return;
        }

        // 无需重试或已耗尽上限：汇总并落盘。
        let extra = if run.notes.is_empty() {
            None
        } else {
            Some(run.notes.join("；"))
        };
        let (status, summary) = runner::summarize_run(
            run.claimed,
            run.already,
            run.skipped,
            run.failed,
            extra.as_deref(),
        );
        let note = extra.unwrap_or_default();

        if let Some(task) = self.data.tasks.iter_mut().find(|t| t.id == run.task_id) {
            task.last_run_at = Some(now_secs);
            task.last_status = Some(status);
            task.last_summary = Some(summary.clone());
            task.pending_retry = None;
            if run.trigger != RunTrigger::Manual && matches!(task.rule, TriggerRule::Once { .. }) {
                task.completed = true;
            }
        }
        let task_name = task_snapshot
            .as_ref()
            .map(ScheduleTask::display_name)
            .unwrap_or(run.task_name);
        self.data.push_record(RunRecord {
            id: format!(
                "run-{}",
                secret::random_hex(6).unwrap_or_else(|_| now_secs.to_string())
            ),
            task_id: run.task_id,
            task_name: task_name.clone(),
            platform_key: run.platform.key().to_owned(),
            trigger: run.trigger,
            started_at: run.started_at,
            finished_at: now_secs,
            status,
            claimed: run.claimed,
            already: run.already,
            skipped: run.skipped,
            failed: run.failed,
            note,
        });
        let _ = self.persist();

        if runner::should_notify(run.claimed, run.failed, run.needs_attention) {
            tray::notify(
                "定时任务",
                &format!(
                    "{}（{}）：{summary}",
                    task_name,
                    platform_display_name(run.platform)
                ),
            );
        }
    }
}

impl ZCodeEvent {
    fn request(&self) -> u64 {
        match self {
            Self::Offers { request, .. }
            | Self::Prepared { request, .. }
            | Self::Submitted { request, .. }
            | Self::Captcha { request, .. } => *request,
        }
    }
}

fn resolve_target_accounts(workbench: &Workbench, task: &ScheduleTask) -> Vec<String> {
    let Some(platform) = task.platform_id() else {
        return Vec::new();
    };
    let cached: Vec<String> = workbench
        .state(platform)
        .map(|state| {
            state
                .accounts
                .iter()
                .filter(|a| {
                    a.source == AccountSource::Desktop
                        && !a.id.is_empty()
                        && !matches!(
                            state.statuses.get(&a.id).map(|s| &s.credits),
                            Some(CreditsState::NeedsLogin)
                        )
                })
                .map(|a| a.id.clone())
                .collect()
        })
        .unwrap_or_default();
    filter_account_ids(&task.id, cached, std::slice::from_ref(task))
}

fn filter_account_ids(task_id: &str, ids: Vec<String>, tasks: &[ScheduleTask]) -> Vec<String> {
    let selected = tasks
        .iter()
        .find(|t| t.id == task_id)
        .and_then(|t| t.account_ids.as_ref())
        .filter(|list| !list.is_empty());
    match selected {
        Some(allowed) => ids.into_iter().filter(|id| allowed.contains(id)).collect(),
        None => ids,
    }
}

fn split_unfrozen(
    workbench: &Workbench,
    platform: PlatformId,
    ids: Vec<String>,
) -> (Vec<String>, usize) {
    let before = ids.len();
    let kept: Vec<String> = ids
        .into_iter()
        .filter(|id| !workbench.is_frozen(platform, id))
        .collect();
    let skipped = before - kept.len();
    (kept, skipped)
}

fn frozen_skip_note(count: usize) -> String {
    format!("已跳过冻结账号 {count} 个")
}

fn push_note(notes: &mut Vec<String>, text: &str, condition: bool) {
    if condition && !text.is_empty() && !notes.iter().any(|n| n == text) {
        notes.push(text.to_owned());
    }
}

#[allow(dead_code)]
fn _keep_deferred(d: &DeferredStart) -> &str {
    &d.task_id
}

#[cfg(test)]
mod tests;
