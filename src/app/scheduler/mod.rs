//! 定时任务应用层控制器：任务增删改查、帧驱动排期、随机错峰与账号级重试编排。
//! 同一时刻最多运行 1 个定时领取轮次；不切号、不关闭客户端、不阻塞界面渲染。

mod run;
pub(super) mod runner;
mod view;
pub(super) mod zcode;

pub(crate) use view::{PageView, PlatformOption, RecordRow, TaskRow, TaskSource, format_unix};

use self::{
    run::ActiveRun,
    runner::AccountOutcome,
    zcode::{Session as ZCodeSession, Transition as ZCodeTransition, ZCodeEvent},
};
use super::{App, AppEvent, PlatformSlot, Workbench};
use crate::core::{
    clock,
    model::PlatformId,
    schedule::{
        self, JitterPolicy, PendingRun, RetryPolicy, RunRecord, RunStatus, RunTrigger,
        ScheduleData, ScheduleStore, ScheduleTask, TriggerDecision, TriggerRule, evaluate_trigger,
    },
    secret, tray,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// 平台正忙时的延后检查间隔与最长等待上限。
const DEFER_POLL: Duration = Duration::from_secs(2);
const DEFER_LIMIT: Duration = Duration::from_secs(5 * 60);

/// 新建或编辑定时任务时由界面提交的纯数据。
#[derive(Clone, Debug)]
pub struct TaskDraft {
    pub id: Option<String>,
    pub name: String,
    pub platform: PlatformId,
    pub account_ids: Option<Vec<String>>,
    pub enabled: bool,
    pub rule: TriggerRule,
    pub catch_up: bool,
    pub jitter: JitterPolicy,
    pub retry: RetryPolicy,
}

pub(super) struct DeferredStart {
    pub(super) task_id: String,
    pub(super) trigger: RunTrigger,
    pub(super) since: Instant,
    pub(super) next_check: Instant,
}

pub(crate) struct Scheduler {
    store: ScheduleStore,
    data: ScheduleData,
    load_error: Option<String>,
    active: Option<ActiveRun>,
    deferred: Option<DeferredStart>,
    pub(super) next_request: u64,
    /// 刚完成领取、待回刷主工作台状态的账号（由 App 层派发只读刷新命令）。
    pending_refreshes: Vec<(PlatformId, Vec<String>)>,
}

impl Scheduler {
    pub(crate) fn new(state_dir: Option<PathBuf>) -> Self {
        let store = ScheduleStore::new(state_dir);
        let (data, load_error) = store.load();
        Self {
            store,
            data,
            load_error,
            active: None,
            deferred: None,
            next_request: 1,
            pending_refreshes: Vec::new(),
        }
    }

    pub(super) fn take_refreshes(&mut self) -> Vec<(PlatformId, Vec<String>)> {
        std::mem::take(&mut self.pending_refreshes)
    }

    fn alloc_request(&mut self) -> u64 {
        self.next_request = self.next_request.wrapping_add(1).max(1);
        self.next_request
    }

    fn persist(&mut self) -> Result<(), String> {
        self.store.save(&self.data)
    }

    pub(crate) fn cancel_all(&mut self) {
        if let Some(mut run) = self.active.take()
            && let Some(session) = run.zcode.as_mut()
        {
            session.cancel_captcha();
        }
        self.deferred = None;
    }

    pub(crate) fn export_raw(&self) -> Option<String> {
        self.store.export_raw()
    }

    pub(crate) fn import_raw(&mut self, raw: &str) -> Result<usize, String> {
        let added = self.store.import_raw(raw)?;
        let (reloaded, _) = self.store.load();
        self.data = reloaded;
        Ok(added)
    }

    pub(crate) fn save_task(&mut self, draft: TaskDraft) -> Result<(), String> {
        if !schedule::supports_platform(draft.platform) {
            return Err("该平台暂不支持定时自动领取。".into());
        }
        let now_secs = clock::unix_secs(SystemTime::now());
        draft.rule.validate(now_secs)?;
        if draft.jitter.enabled
            && !(schedule::JITTER_MIN_SECS..=schedule::JITTER_MAX_SECS)
                .contains(&draft.jitter.max_secs)
        {
            return Err("随机波动范围应在 10 秒至 120 分钟之间。".into());
        }
        if draft.retry.enabled
            && (draft.retry.max_attempts == 0
                || draft.retry.max_attempts > schedule::RETRY_MAX_ATTEMPTS)
        {
            return Err(format!(
                "失败重试次数上限应在 1–{} 次之间。",
                schedule::RETRY_MAX_ATTEMPTS
            ));
        }
        let account_ids = draft.account_ids.and_then(|ids| {
            let clean: Vec<String> = ids
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            (!clean.is_empty()).then_some(clean)
        });
        if let Some(existing) = draft
            .id
            .as_deref()
            .and_then(|id| self.data.tasks.iter_mut().find(|t| t.id == id))
        {
            let rule_changed = existing.rule != draft.rule;
            existing.catch_up_since = draft.catch_up.then(|| {
                if rule_changed
                    || !existing.enabled
                    || existing.platform_key != draft.platform.key()
                    || existing.account_ids != account_ids
                {
                    now_secs
                } else {
                    existing.catch_up_since.unwrap_or(now_secs)
                }
            });
            existing.name = draft.name.trim().chars().take(60).collect();
            existing.platform_key = draft.platform.key().to_owned();
            existing.account_ids = account_ids;
            existing.enabled = draft.enabled;
            existing.rule = draft.rule.normalized();
            existing.jitter = draft.jitter.normalized();
            existing.retry = draft.retry.normalized();
            // 编辑后清空旧的错峰与重试状态，避免按旧参数触发。
            existing.pending_run = None;
            existing.pending_retry = None;
            if rule_changed {
                existing.completed = false;
                existing.last_scheduled_at = None;
            }
        } else {
            let id = format!(
                "sch-{}",
                secret::random_hex(6).unwrap_or_else(|_| now_secs.to_string())
            );
            let task = ScheduleTask {
                id,
                name: draft.name.trim().chars().take(60).collect(),
                platform_key: draft.platform.key().to_owned(),
                account_ids,
                enabled: draft.enabled,
                rule: draft.rule.normalized(),
                jitter: draft.jitter.normalized(),
                retry: draft.retry.normalized(),
                catch_up_since: draft.catch_up.then_some(now_secs),
                created_at: now_secs,
                last_scheduled_at: None,
                last_run_at: None,
                last_status: None,
                last_summary: None,
                completed: false,
                pending_run: None,
                pending_retry: None,
            };
            self.data.tasks.push(task);
        }
        self.load_error = None;
        self.persist()
    }

    pub(crate) fn toggle_task(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        let Some(task) = self.data.tasks.iter_mut().find(|t| t.id == id) else {
            return Ok(());
        };
        if enabled && !task.enabled && task.catch_up_since.is_some() {
            task.catch_up_since = Some(clock::unix_secs(SystemTime::now()));
        }
        task.enabled = enabled;
        if !enabled {
            task.pending_run = None;
            task.pending_retry = None;
            if self.deferred.as_ref().is_some_and(|d| d.task_id == id) {
                self.deferred = None;
            }
        }
        self.persist()
    }

    pub(crate) fn delete_task(&mut self, id: &str) -> Result<(), String> {
        self.data.tasks.retain(|t| t.id != id);
        if self.deferred.as_ref().is_some_and(|d| d.task_id == id) {
            self.deferred = None;
        }
        if self.active.as_ref().is_some_and(|run| {
            run.task_id == id
                && run
                    .zcode
                    .as_ref()
                    .is_some_and(ZCodeSession::is_waiting_tray)
        }) {
            self.cancel_all();
        }
        self.persist()
    }

    pub(crate) fn clear_history(&mut self) -> Result<(), String> {
        self.data.history.clear();
        self.persist()
    }

    pub(crate) fn enabled_count(&self) -> usize {
        self.data
            .tasks
            .iter()
            .filter(|t| t.enabled && !t.completed)
            .count()
    }

    fn tick(
        &mut self,
        now_secs: u64,
        workbench: &Workbench,
        platforms: &BTreeMap<PlatformId, PlatformSlot>,
        queue: &super::JobQueue<AppEvent>,
    ) {
        self.tick_zcode_tray(workbench, queue);
        self.tick_active(workbench, queue);
        self.tick_pending_retries(now_secs, workbench, platforms, queue);
        self.tick_deferred(now_secs, workbench, platforms, queue);

        if self.active.is_some() || self.deferred.is_some() {
            return;
        }
        let mut dirty = false;
        let mut missed_records: Vec<RunRecord> = Vec::new();
        let mut launch: Option<(ScheduleTask, RunTrigger)> = None;
        for task in &mut self.data.tasks {
            if !task.enabled || task.completed || task.pending_retry.is_some() {
                continue;
            }
            match evaluate_trigger(task, now_secs) {
                TriggerDecision::Disabled
                | TriggerDecision::Completed
                | TriggerDecision::Waiting { .. } => {
                    if task.pending_run.is_some() {
                        task.pending_run = None;
                        dirty = true;
                    }
                }
                TriggerDecision::WaitingJitter {
                    scheduled_at,
                    effective_at,
                } => {
                    if task.pending_run
                        != Some(PendingRun {
                            scheduled_at,
                            effective_at,
                        })
                    {
                        task.pending_run = Some(PendingRun {
                            scheduled_at,
                            effective_at,
                        });
                        dirty = true;
                    }
                }
                TriggerDecision::Missed { scheduled_at, .. } => {
                    task.pending_run = None;
                    task.completed = true;
                    task.last_scheduled_at = Some(scheduled_at);
                    task.last_status = Some(RunStatus::Missed);
                    task.last_summary = Some("已错过计划时间".into());
                    missed_records.push(RunRecord {
                        id: format!(
                            "run-{}",
                            secret::random_hex(6).unwrap_or_else(|_| now_secs.to_string())
                        ),
                        task_id: task.id.clone(),
                        task_name: task.display_name(),
                        platform_key: task.platform_key.clone(),
                        trigger: RunTrigger::Scheduled,
                        started_at: now_secs,
                        finished_at: now_secs,
                        status: RunStatus::Missed,
                        claimed: 0,
                        already: 0,
                        skipped: 0,
                        failed: 0,
                        note: "超过 15 分钟宽限期，已标记错过".into(),
                    });
                    dirty = true;
                }
                TriggerDecision::Due {
                    scheduled_at,
                    effective_at,
                } => {
                    if task.last_scheduled_at == Some(scheduled_at) {
                        task.pending_run = None;
                        dirty = true;
                        continue;
                    }
                    // 已过宽限期的计划直接补核，不再抽一次延迟把它推到次日。
                    let late = now_secs.saturating_sub(effective_at) > schedule::GRACE_WINDOW_SECS;
                    if !late && task.pending_run.is_none() && task.jitter.enabled {
                        let delay = task.jitter.pick_delay_secs();
                        if delay > 0 {
                            let target = effective_at.saturating_add(u64::from(delay));
                            task.pending_run = Some(PendingRun {
                                scheduled_at,
                                effective_at: target,
                            });
                            dirty = true;
                            continue;
                        }
                    }
                    task.pending_run = None;
                    task.last_scheduled_at = Some(scheduled_at);
                    dirty = true;
                    launch = Some((
                        task.clone(),
                        if late {
                            RunTrigger::CatchUp
                        } else {
                            RunTrigger::Scheduled
                        },
                    ));
                    break;
                }
            }
        }
        for record in missed_records {
            self.data.push_record(record);
        }
        if dirty && let Err(reason) = self.persist() {
            self.load_error = Some(format!("无法保存计划进度，已暂停本轮执行。{reason}"));
            return;
        }
        if let Some((task, trigger)) = launch
            && let Some(platform) = task.platform_id()
        {
            if !platform_is_idle(workbench, platform) {
                self.deferred = Some(DeferredStart {
                    task_id: task.id.clone(),
                    trigger,
                    since: Instant::now(),
                    next_check: Instant::now() + DEFER_POLL,
                });
            } else {
                self.start_run(
                    workbench,
                    platforms,
                    queue,
                    &task,
                    trigger,
                    0,
                    None,
                    (0, 0, 0),
                    Vec::new(),
                );
            }
        }
    }

    fn tick_zcode_tray(&mut self, workbench: &Workbench, queue: &super::JobQueue<AppEvent>) {
        let (waiting, timed_out) = match self.active.as_ref().and_then(|r| r.zcode.as_ref()) {
            Some(session) => (
                session.is_waiting_tray(),
                session.tray_timed_out(Instant::now()),
            ),
            None => (false, false),
        };
        if !waiting {
            return;
        }
        if timed_out {
            if let Some(mut run) = self.active.take()
                && let Some(mut session) = run.zcode.take()
            {
                let outcome = session.timeout_outcome();
                self.active = Some(run);
                self.finish_current_account(outcome, workbench, queue);
            }
            return;
        }
        if tray::main_window_visible() {
            self.next_request = self.next_request.wrapping_add(1).max(1);
            let request = self.next_request;
            let done_outcome = if let Some(run) = self.active.as_mut() {
                run.step_request = request;
                match run
                    .zcode
                    .as_mut()
                    .and_then(|session| session.resume_from_tray(request, queue))
                {
                    Some(ZCodeTransition::Done(account_outcome)) => Some(account_outcome),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(account_outcome) = done_outcome {
                self.finish_current_account(account_outcome, workbench, queue);
            }
        }
    }

    fn tick_pending_retries(
        &mut self,
        now_secs: u64,
        workbench: &Workbench,
        platforms: &BTreeMap<PlatformId, PlatformSlot>,
        queue: &super::JobQueue<AppEvent>,
    ) {
        if self.active.is_some() || self.deferred.is_some() {
            return;
        }
        let due_id = self.data.tasks.iter().find_map(|task| {
            let retry = task.pending_retry.as_ref()?;
            (task.enabled && now_secs >= retry.next_retry_at).then(|| task.id.clone())
        });
        let Some(task_id) = due_id else {
            return;
        };
        let Some(task) = self.data.tasks.iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        let Some(retry) = task.pending_retry.clone() else {
            return;
        };
        let trigger = if retry.catch_up {
            RunTrigger::CatchUp
        } else {
            RunTrigger::Scheduled
        };
        if now_secs.saturating_sub(retry.next_retry_at) > schedule::GRACE_WINDOW_SECS
            || (retry.catch_up
                && !task
                    .last_scheduled_at
                    .is_some_and(|ts| schedule::same_day(ts, now_secs)))
        {
            let now_str = clock::unix_secs(SystemTime::now());
            let failed_count = retry.account_ids.len().max(1);
            let (status, summary) = runner::summarize_run(
                retry.claimed,
                retry.already,
                retry.skipped,
                failed_count,
                Some("错过重试宽限期"),
            );
            self.record_final(
                &task,
                trigger,
                now_str,
                status,
                retry.claimed,
                retry.already,
                retry.skipped,
                failed_count,
                summary,
                true,
            );
            return;
        }
        let Some(platform) = task.platform_id() else {
            return;
        };
        if !platform_is_idle(workbench, platform) {
            self.deferred = Some(DeferredStart {
                task_id: task.id.clone(),
                trigger,
                since: Instant::now(),
                next_check: Instant::now() + DEFER_POLL,
            });
            return;
        }
        let uncertain = retry
            .account_ids
            .iter()
            .filter(|_| {
                retry
                    .last_error
                    .as_deref()
                    .is_some_and(|err| err.contains("结果未知"))
            })
            .cloned()
            .collect();
        self.start_run(
            workbench,
            platforms,
            queue,
            &task,
            trigger,
            retry.attempt,
            Some(retry.account_ids),
            (retry.claimed, retry.already, retry.skipped),
            uncertain,
        );
    }

    fn tick_deferred(
        &mut self,
        now_secs: u64,
        workbench: &Workbench,
        platforms: &BTreeMap<PlatformId, PlatformSlot>,
        queue: &super::JobQueue<AppEvent>,
    ) {
        let Some(deferred) = self.deferred.as_ref() else {
            return;
        };
        if self.active.is_some() {
            return;
        }
        let now = Instant::now();
        if now < deferred.next_check {
            return;
        }
        if now.duration_since(deferred.since) >= DEFER_LIMIT {
            if let Some(d) = self.deferred.take()
                && let Some(task) = self.data.tasks.iter().find(|t| t.id == d.task_id).cloned()
            {
                self.record_final(
                    &task,
                    d.trigger,
                    now_secs,
                    RunStatus::Skipped,
                    0,
                    0,
                    0,
                    0,
                    "目标平台持续忙碌，已跳过本次领取".into(),
                    false,
                );
            }
            return;
        }
        let task_id = deferred.task_id.clone();
        let trigger = deferred.trigger;
        if let Some(d) = self.deferred.as_mut() {
            d.next_check = now + DEFER_POLL;
        }
        let Some(task) = self.data.tasks.iter().find(|t| t.id == task_id).cloned() else {
            self.deferred = None;
            return;
        };
        let Some(platform) = task.platform_id() else {
            self.deferred = None;
            return;
        };
        if trigger == RunTrigger::CatchUp
            && !task
                .last_scheduled_at
                .is_some_and(|ts| schedule::same_day(ts, now_secs))
        {
            self.deferred = None;
            self.record_final(
                &task,
                trigger,
                now_secs,
                RunStatus::Skipped,
                0,
                0,
                0,
                0,
                "已跨日，跳过补执行".into(),
                false,
            );
            return;
        }
        if platform_is_idle(workbench, platform) {
            self.deferred = None;
            let (attempt, forced, prior, uncertain) = match (&trigger, &task.pending_retry) {
                (&RunTrigger::Scheduled | &RunTrigger::CatchUp, Some(retry)) => (
                    retry.attempt,
                    Some(retry.account_ids.clone()),
                    (retry.claimed, retry.already, retry.skipped),
                    Vec::new(),
                ),
                _ => (0, None, (0, 0, 0), Vec::new()),
            };
            self.start_run(
                workbench, platforms, queue, &task, trigger, attempt, forced, prior, uncertain,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_final(
        &mut self,
        task: &ScheduleTask,
        trigger: RunTrigger,
        now_secs: u64,
        status: RunStatus,
        claimed: usize,
        already: usize,
        skipped: usize,
        failed: usize,
        summary: String,
        needs_attention: bool,
    ) {
        if let Some(stored) = self.data.tasks.iter_mut().find(|t| t.id == task.id) {
            stored.last_run_at = Some(now_secs);
            stored.last_status = Some(status);
            stored.last_summary = Some(summary.clone());
            stored.pending_retry = None;
            if trigger != RunTrigger::Manual && matches!(stored.rule, TriggerRule::Once { .. }) {
                stored.completed = true;
            }
        }
        self.data.push_record(RunRecord {
            id: format!(
                "run-{}",
                secret::random_hex(6).unwrap_or_else(|_| now_secs.to_string())
            ),
            task_id: task.id.clone(),
            task_name: task.display_name(),
            platform_key: task.platform_key.clone(),
            trigger,
            started_at: now_secs,
            finished_at: now_secs,
            status,
            claimed,
            already,
            skipped,
            failed,
            note: summary.clone(),
        });
        let _ = self.persist();
        if runner::should_notify(claimed, failed, needs_attention) {
            tray::notify("定时任务", &format!("{}：{summary}", task.display_name()));
        }
    }
}

pub(super) fn platform_is_idle(workbench: &Workbench, platform: PlatformId) -> bool {
    let Some(state) = workbench.state(platform) else {
        return true;
    };
    state.global_busy.is_none()
        && !state.accounts_loading
        && state.busy.is_empty()
        && !state.statuses.values().any(|s| s.loading)
}

impl App {
    pub(crate) fn scheduler_page_view(&self) -> PageView {
        let mut view = self
            .scheduler
            .page_view(&self.workbench, self.settings.autostart);
        // Codex 自动预热不在 schedules.json 中，但同属按计划执行的任务，一并展示。
        view.tasks.push(self.codex_warmup_task_row());
        view
    }

    pub(crate) fn scheduler_enabled_count(&self) -> usize {
        self.scheduler.enabled_count() + usize::from(self.settings.codex_auto_warmup)
    }

    pub(crate) fn save_schedule_task(&mut self, draft: TaskDraft) -> Result<(), String> {
        self.scheduler.save_task(draft)
    }

    pub(crate) fn toggle_schedule_task(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        self.scheduler.toggle_task(id, enabled)
    }

    pub(crate) fn delete_schedule_task(&mut self, id: &str) -> Result<(), String> {
        self.scheduler.delete_task(id)
    }

    pub(crate) fn clear_schedule_history(&mut self) -> Result<(), String> {
        self.scheduler.clear_history()
    }

    /// 手动立即执行某条定时任务（不叠加随机波动，不推进原计划排期）。
    pub(crate) fn run_schedule_task_now(&mut self, id: &str) -> Result<(), String> {
        if self.scheduler.active.is_some() {
            return Err("已有另一条定时任务正在执行，请稍候再试。".into());
        }
        let Some(task) = self
            .scheduler
            .data
            .tasks
            .iter()
            .find(|t| t.id == id)
            .cloned()
        else {
            return Err("找不到这条定时任务。".into());
        };
        let Some(platform) = task.platform_id() else {
            return Err("这条定时任务的平台不受当前版本支持。".into());
        };
        if !platform_is_idle(&self.workbench, platform) {
            return Err("目标平台正在执行其他操作，请稍后再试。".into());
        }
        self.scheduler.start_run(
            &self.workbench,
            &self.platforms,
            &self.queue,
            &task,
            RunTrigger::Manual,
            0,
            None,
            (0, 0, 0),
            Vec::new(),
        );
        Ok(())
    }

    fn flush_schedule_refreshes(&mut self) {
        for (platform, accounts) in self.scheduler.take_refreshes() {
            for account_id in accounts {
                // 领取/执行之后必须拿到最新读数，因此不受在途查询去重影响。
                let commands = self.workbench.replace_status(platform, &account_id);
                if !commands.is_empty() {
                    self.dispatch(commands);
                }
            }
        }
    }

    /// 每帧调用：推进排期、随机错峰、托盘挂起验证与账号级失败重试。
    pub(super) fn tick_schedules(&mut self) {
        let now_secs = clock::unix_secs(SystemTime::now());
        self.scheduler
            .tick(now_secs, &self.workbench, &self.platforms, &self.queue);
        self.flush_schedule_refreshes();
    }

    pub(super) fn scheduler_accounts_loaded(
        &mut self,
        request: u64,
        result: Result<Vec<String>, String>,
    ) {
        self.scheduler
            .on_accounts_loaded(request, result, &self.workbench, &self.queue);
        self.flush_schedule_refreshes();
    }

    pub(super) fn scheduler_daily_step(
        &mut self,
        request: u64,
        account_id: String,
        outcome: AccountOutcome,
    ) {
        self.scheduler
            .on_daily_step(request, account_id, outcome, &self.workbench, &self.queue);
        self.flush_schedule_refreshes();
    }

    pub(super) fn scheduler_zcode_event(&mut self, event: ZCodeEvent) {
        self.scheduler
            .on_zcode_event(event, &self.workbench, &self.queue);
        self.flush_schedule_refreshes();
    }

    pub(super) fn scheduler_captcha(&mut self, request: u64, outcome: crate::captcha::Outcome) {
        self.scheduler.on_zcode_event(
            ZCodeEvent::Captcha { request, outcome },
            &self.workbench,
            &self.queue,
        );
        self.flush_schedule_refreshes();
    }

    pub(super) fn cancel_schedules(&mut self) {
        self.scheduler.cancel_all();
    }

    pub(crate) fn export_schedules_raw(&self) -> Option<String> {
        self.scheduler.export_raw()
    }

    pub(crate) fn import_schedules_raw(&mut self, raw: &str) -> Result<usize, String> {
        self.scheduler.import_raw(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PLATFORMS;

    #[test]
    fn crud_validates_and_persists_in_memory_dir() {
        let dir = std::env::temp_dir().join(format!(
            "perch-sched-test-{}",
            secret::random_hex(4).unwrap_or_else(|_| "1".into())
        ));
        let _ = std::fs::create_dir_all(&dir);
        let mut sched = Scheduler::new(Some(dir.clone()));
        assert!(sched.enabled_count() == 0);

        // 不支持领取的平台被拒绝。
        let bad_platform = TaskDraft {
            id: None,
            name: "codex".into(),
            platform: PlatformId::new(
                crate::core::model::PlatformKind::Codex,
                crate::core::model::Edition::International,
            ),
            account_ids: None,
            enabled: true,
            rule: TriggerRule::Daily { hour: 9, minute: 0 },
            catch_up: false,
            jitter: JitterPolicy::default(),
            retry: RetryPolicy::default(),
        };
        assert!(sched.save_task(bad_platform).is_err());

        // 合法任务保存并持久化到 schedules.json。
        let valid = TaskDraft {
            id: None,
            name: "周五晚领 WorkBuddy".into(),
            platform: PLATFORMS[0],
            account_ids: None,
            enabled: true,
            rule: TriggerRule::Weekly {
                weekdays: vec![4],
                hour: 21,
                minute: 0,
            },
            catch_up: false,
            jitter: JitterPolicy::default(),
            retry: RetryPolicy::default(),
        };
        sched.save_task(valid).unwrap();
        assert_eq!(sched.enabled_count(), 1);

        let reloaded = Scheduler::new(Some(dir.clone()));
        assert_eq!(reloaded.data.tasks.len(), 1);
        assert!(reloaded.data.tasks[0].jitter.enabled);
        assert!(!reloaded.data.tasks[0].retry.enabled);
        assert_eq!(reloaded.data.tasks[0].display_name(), "周五晚领 WorkBuddy");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
