//! 定时任务页面的只读视图快照构建。
//! 界面层只消费本模块产出的脱敏结构体，不直接接触存储文件或平台适配器。

use super::{Scheduler, zcode::Session as ZCodeSession};
use crate::{
    app::Workbench,
    core::{
        clock,
        model::{AccountSource, PlatformId, account_title, masking},
        schedule::{
            self, JitterPolicy, RetryPolicy, RunRecord, RunStatus, ScheduleTask, TriggerRule,
            platform_display_name, platform_note, supported_platforms,
        },
    },
};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub(crate) struct PageView {
    pub tasks: Vec<TaskRow>,
    pub history: Vec<RecordRow>,
    pub platforms: Vec<PlatformOption>,
    pub autostart: bool,
    pub load_error: Option<String>,
}

/// 任务行的来源：普通定时领取写在 `schedules.json`，Codex 自动预热是设置里的内置任务。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskSource {
    Schedule,
    CodexWarmup,
}

#[derive(Clone, Debug)]
pub(crate) struct TaskRow {
    pub id: String,
    pub source: TaskSource,
    pub display_name: String,
    pub custom_name: String,
    pub platform: PlatformId,
    pub platform_label: String,
    pub platform_note: Option<String>,
    pub enabled: bool,
    pub completed: bool,
    pub rule: TriggerRule,
    pub rule_text: String,
    pub account_ids: Option<Vec<String>>,
    pub account_scope_text: String,
    pub catch_up: bool,
    pub jitter: JitterPolicy,
    pub retry: RetryPolicy,
    pub policy_text: String,
    pub next_run_text: String,
    /// 正在执行 / 错峰等待 / 重试等待 / 等待验证的实时状态：(文案, 是否警示色)。
    pub active_status: Option<(String, bool)>,
    pub last_run_text: Option<String>,
    pub last_status: Option<RunStatus>,
    pub running: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct RecordRow {
    pub time_text: String,
    pub task_name: String,
    pub platform_label: String,
    pub trigger_text: &'static str,
    pub status: RunStatus,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PlatformOption {
    pub id: PlatformId,
    pub label: String,
    pub note: Option<String>,
    /// (账号 ID, 脱敏展示名)，仅包含可领取的桌面账号。
    pub accounts: Vec<(String, String)>,
}

impl Scheduler {
    pub(crate) fn page_view(&self, workbench: &Workbench, autostart: bool) -> PageView {
        let now_secs = clock::unix_secs(SystemTime::now());
        let masked = masking();
        let platforms: Vec<PlatformOption> = supported_platforms()
            .into_iter()
            .map(|id| {
                let accounts = workbench
                    .state(id)
                    .map(|state| {
                        state
                            .accounts
                            .iter()
                            .filter(|a| a.source == AccountSource::Desktop)
                            .map(|a| {
                                let name = {
                                    let title = account_title(&a.label, &a.detail, masked);
                                    if title.is_empty() {
                                        "未命名账号".to_owned()
                                    } else {
                                        title
                                    }
                                };
                                (a.id.clone(), name)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                PlatformOption {
                    id,
                    label: platform_display_name(id),
                    note: platform_note(id).map(str::to_owned),
                    accounts,
                }
            })
            .collect();

        let tasks = self
            .data
            .tasks
            .iter()
            .map(|task| self.build_task_row(task, now_secs))
            .collect();

        let history = self
            .data
            .history
            .iter()
            .rev()
            .take(30)
            .map(build_record_row)
            .collect();

        PageView {
            tasks,
            history,
            platforms,
            autostart,
            load_error: self.load_error.clone(),
        }
    }

    fn build_task_row(&self, task: &ScheduleTask, now_secs: u64) -> TaskRow {
        let platform_id = task.platform_id().unwrap_or(PlatformId::new(
            crate::core::model::PlatformKind::WorkBuddy,
            crate::core::model::Edition::China,
        ));
        let platform_label = task
            .platform_id()
            .map(platform_display_name)
            .unwrap_or_else(|| task.platform_key.clone());
        let account_scope_text = match &task.account_ids {
            Some(ids) if !ids.is_empty() => format!("指定 {} 个账号", ids.len()),
            _ => "全部桌面账号".to_owned(),
        };
        let next_run_text = if !task.enabled {
            "已停用".to_owned()
        } else if task.completed {
            "已完成".to_owned()
        } else if let Some(next) = task.next_planned_at(now_secs) {
            format!("下次 {}", format_unix(next, false))
        } else {
            "无后续计划".to_owned()
        };
        let active_status = self.task_active_status(task);
        let running = self.active.as_ref().is_some_and(|r| r.task_id == task.id)
            || self.deferred.as_ref().is_some_and(|d| d.task_id == task.id);
        let last_run_text = task.last_run_at.map(|ts| {
            let stamp = format_unix(ts, false);
            match &task.last_summary {
                Some(summary) if !summary.is_empty() => format!("上次 {stamp} · {summary}"),
                _ => format!("上次 {stamp}"),
            }
        });
        TaskRow {
            id: task.id.clone(),
            source: TaskSource::Schedule,
            display_name: task.display_name(),
            custom_name: task.name.clone(),
            platform: platform_id,
            platform_label,
            platform_note: task
                .platform_id()
                .and_then(platform_note)
                .map(str::to_owned),
            enabled: task.enabled,
            completed: task.completed,
            rule: task.rule.clone(),
            rule_text: task.rule.describe_zh(),
            account_ids: task.account_ids.clone(),
            account_scope_text,
            catch_up: task.catch_up_since.is_some(),
            jitter: task.jitter,
            retry: task.retry,
            policy_text: if task.catch_up_since.is_some() {
                format!("当天补执行 · {}", policy_summary(task.jitter, task.retry))
            } else {
                policy_summary(task.jitter, task.retry)
            },
            next_run_text,
            active_status,
            last_run_text,
            last_status: task.last_status,
            running,
        }
    }

    fn task_active_status(&self, task: &ScheduleTask) -> Option<(String, bool)> {
        if let Some(run) = self.active.as_ref().filter(|r| r.task_id == task.id) {
            if run
                .zcode
                .as_ref()
                .is_some_and(ZCodeSession::is_waiting_tray)
            {
                return Some(("等待打开主窗口完成验证码".into(), true));
            }
            let label = if run.attempt > 0 {
                format!(
                    "重试中 ({}/{}) · {}/{}",
                    run.attempt,
                    run.max_attempts,
                    run.done_in_round,
                    run.total_in_round.max(1)
                )
            } else if run.total_in_round > 0 {
                format!("正在领取 · {}/{}", run.done_in_round, run.total_in_round)
            } else {
                "正在领取…".into()
            };
            return Some((label, false));
        }
        if let Some(retry) = &task.pending_retry {
            let stamp = format_unix(retry.next_retry_at, false);
            return Some((
                format!(
                    "等待重试 ({}/{}) · 剩 {} 个账号 · {}",
                    retry.attempt,
                    retry.max_attempts,
                    retry.account_ids.len(),
                    stamp
                ),
                true,
            ));
        }
        if let Some(pending) = task.pending_run {
            let stamp = format_unix(pending.effective_at, true);
            return Some((format!("随机错峰 · 将于 {stamp} 执行"), false));
        }
        if self.deferred.as_ref().is_some_and(|d| d.task_id == task.id) {
            return Some(("目标平台忙碌，稍后自动开始".into(), false));
        }
        None
    }
}

fn build_record_row(rec: &RunRecord) -> RecordRow {
    let summary = if rec.note.is_empty() {
        format!(
            "新领 {} · 已领 {} · 跳过 {} · 失败 {}",
            rec.claimed, rec.already, rec.skipped, rec.failed
        )
    } else {
        format!(
            "新领 {} · 已领 {} · 跳过 {} · 失败 {}（{}）",
            rec.claimed, rec.already, rec.skipped, rec.failed, rec.note
        )
    };
    RecordRow {
        time_text: format_unix(rec.finished_at, false),
        task_name: rec.task_name.clone(),
        platform_label: schedule::platform_from_key(&rec.platform_key)
            .map(platform_display_name)
            .unwrap_or_else(|| rec.platform_key.clone()),
        trigger_text: super::runner::trigger_label(rec.trigger),
        status: rec.status,
        summary,
    }
}

fn policy_summary(jitter: JitterPolicy, retry: RetryPolicy) -> String {
    let mut parts = Vec::new();
    if jitter.enabled {
        if jitter.max_secs >= 60 && jitter.max_secs.is_multiple_of(60) {
            parts.push(format!("随机 +0–{} 分", jitter.max_secs / 60));
        } else {
            parts.push(format!("随机 +0–{} 秒", jitter.max_secs));
        }
    }
    if retry.enabled {
        parts.push(format!("失败重试最多 {} 次", retry.max_attempts));
    }
    if parts.is_empty() {
        "准点执行 · 不自动重试".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub(crate) fn format_unix(secs: u64, with_seconds: bool) -> String {
    let Some(st) = clock::from_unix_secs(secs) else {
        return "—".to_owned();
    };
    if with_seconds {
        clock::local_md_hms(st).unwrap_or_else(|| "—".to_owned())
    } else {
        clock::local_datetime(st).unwrap_or_else(|| "—".to_owned())
    }
}
