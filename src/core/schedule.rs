//! 定时自动领取任务模型、排期判定与 JSON 持久化。
//! 存放于 `%USERPROFILE%\.cadt-perch\schedules.json`，只含任务排期与脱敏摘要，不存任何凭据。

mod rules;

pub use rules::{ScheduleMode, TriggerRule};

use super::{
    clock::LocalDateTime,
    model::{Edition, PlatformId, PlatformKind},
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub const FILE_VERSION: u32 = 1;
pub const MAX_HISTORY: usize = 100;
/// 休眠或短暂卡顿唤醒后的宽限窗口；未开启当天补执行时超过该窗口即跳过。
pub const GRACE_WINDOW_SECS: u64 = 15 * 60;
/// Cron 最小冷却时间，防止误写 `* * * * *` 连续打接口触发风控。
pub const CRON_MIN_COOLDOWN_SECS: u64 = 5 * 60;
pub const INTERVAL_MIN_MINUTES: u32 = 10;
pub const INTERVAL_MAX_MINUTES: u32 = 24 * 60;
pub const JITTER_MIN_SECS: u32 = 10;
pub const JITTER_MAX_SECS: u32 = 120 * 60;
pub const JITTER_DEFAULT_SECS: u32 = 5 * 60;
pub const RETRY_MAX_ATTEMPTS: u8 = 5;
pub const RETRY_DEFAULT_ATTEMPTS: u8 = 3;
pub const RETRY_MIN_INTERVAL_SECS: u32 = 60;
pub const RETRY_MAX_INTERVAL_SECS: u32 = 30 * 60;
pub const RETRY_DEFAULT_INTERVAL_SECS: u32 = 3 * 60;
const RETRY_MAX_BACKOFF_SECS: u64 = 30 * 60;
const RETRY_JITTER_CAP_SECS: u32 = 20;

const ALL_PLATFORMS: [PlatformId; 13] = [
    PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
    PlatformId::new(PlatformKind::WorkBuddy, Edition::International),
    PlatformId::new(PlatformKind::ZCode, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::International),
    PlatformId::new(PlatformKind::MiniMax, Edition::China),
    PlatformId::new(PlatformKind::MiniMax, Edition::International),
    PlatformId::new(PlatformKind::Codex, Edition::International),
    PlatformId::new(PlatformKind::Antigravity, Edition::International),
    PlatformId::new(PlatformKind::Claude, Edition::International),
    PlatformId::new(PlatformKind::ZhipuQingyan, Edition::China),
    PlatformId::new(PlatformKind::Trae, Edition::China),
    PlatformId::new(PlatformKind::DoubaoWork, Edition::China),
];

pub fn platform_from_key(key: &str) -> Option<PlatformId> {
    ALL_PLATFORMS.iter().copied().find(|id| id.key() == key)
}

/// 该平台是否支持通过定时任务自动领取。
pub fn supports_platform(id: PlatformId) -> bool {
    matches!(
        (id.kind, id.edition),
        (PlatformKind::WorkBuddy, _)
            | (PlatformKind::Qoder, _)
            | (PlatformKind::MiniMax, Edition::China)
            | (PlatformKind::ZCode, Edition::China)
    )
}

/// 所有支持定时自动领取的平台（按界面顺序）。
pub fn supported_platforms() -> Vec<PlatformId> {
    ALL_PLATFORMS
        .into_iter()
        .filter(|&id| supports_platform(id))
        .collect()
}

/// 针对特定平台的领取说明提示（用于 Modal 与任务行）。
pub fn platform_note(id: PlatformId) -> Option<&'static str> {
    match (id.kind, id.edition) {
        (PlatformKind::MiniMax, Edition::China) => Some(
            "仅对已保存的桌面账号发起签到；若 MiniMax 桌面端正在运行且需刷新令牌，将跳过该账号。",
        ),
        (PlatformKind::ZCode, Edition::China) => Some(
            "按活动套餐发起领取：无痕验证通过时自动完成；若触发交互验证码，主窗口可见时弹出验证窗，收进托盘时先托盘提醒（2 分钟超时跳过且不自动重试）。",
        ),
        _ => None,
    }
}

pub fn platform_display_name(id: PlatformId) -> String {
    let has_sibling = ALL_PLATFORMS
        .iter()
        .any(|&p| p.kind == id.kind && p.edition != id.edition);
    if has_sibling {
        format!("{}（{}）", id.label(), id.edition_label())
    } else {
        id.label().to_owned()
    }
}

/// 随机波动配置：到点后向后随机延迟 `0..=max_secs` 秒，避开整点高峰。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JitterPolicy {
    pub enabled: bool,
    pub max_secs: u32,
}

impl Default for JitterPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            max_secs: JITTER_DEFAULT_SECS,
        }
    }
}

impl JitterPolicy {
    pub fn normalized(mut self) -> Self {
        self.max_secs = self.max_secs.clamp(JITTER_MIN_SECS, JITTER_MAX_SECS);
        self
    }

    pub fn pick_delay_secs(&self) -> u32 {
        if !self.enabled || self.max_secs == 0 {
            return 0;
        }
        let span = u64::from(self.max_secs) + 1;
        match secret::random_u32() {
            Ok(raw) => (u64::from(raw) % span) as u32,
            Err(_) => self.max_secs / 2,
        }
    }
}

/// 失败重试配置：仅对限流与临时网络失败生效，严格限制最大重试次数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryPolicy {
    pub enabled: bool,
    pub max_attempts: u8,
    pub base_interval_secs: u32,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            max_attempts: RETRY_DEFAULT_ATTEMPTS,
            base_interval_secs: RETRY_DEFAULT_INTERVAL_SECS,
        }
    }
}

impl RetryPolicy {
    pub fn normalized(mut self) -> Self {
        self.max_attempts = self.max_attempts.clamp(1, RETRY_MAX_ATTEMPTS);
        self.base_interval_secs = self
            .base_interval_secs
            .clamp(RETRY_MIN_INTERVAL_SECS, RETRY_MAX_INTERVAL_SECS);
        self
    }

    /// 计算第 `attempt` 次重试（从 1 开始）的等待秒数：指数退避（封顶 30 分钟）+ 0–20 秒随机偏移。
    pub fn delay_secs(&self, attempt: u8) -> u64 {
        let shift = u32::from(attempt.saturating_sub(1)).min(6);
        let base = u64::from(self.base_interval_secs);
        let backoff = base
            .saturating_mul(1u64 << shift)
            .min(RETRY_MAX_BACKOFF_SECS);
        let jitter = match secret::random_u32() {
            Ok(raw) => u64::from(raw % (RETRY_JITTER_CAP_SECS + 1)),
            Err(_) => 0,
        };
        backoff.saturating_add(jitter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Success,
    Partial,
    Failed,
    Skipped,
    Missed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    Scheduled,
    CatchUp,
    Manual,
}

/// 已到点但尚在随机波动等待窗口内的排期；持久化以防止重启后重新抽签或重复触发。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRun {
    pub scheduled_at: u64,
    pub effective_at: u64,
}

/// 账号级精准重试状态：只保留尚未成功的账号 ID，不含任何凭据。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRetry {
    #[serde(default)]
    pub catch_up: bool,
    pub scheduled_at: u64,
    pub account_ids: Vec<String>,
    pub attempt: u8,
    pub max_attempts: u8,
    pub base_interval_secs: u32,
    pub next_retry_at: u64,
    pub claimed: usize,
    pub already: usize,
    pub skipped: usize,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTask {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub platform_key: String,
    /// `None` 表示该平台下的全部桌面账号；`Some` 表示仅指定账号 ID。
    #[serde(default)]
    pub account_ids: Option<Vec<String>>,
    pub enabled: bool,
    pub rule: TriggerRule,
    #[serde(default)]
    pub jitter: JitterPolicy,
    #[serde(default)]
    pub retry: RetryPolicy,
    /// 启用补执行的起点，编辑排期或重新启用后不回溯之前的计划。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_up_since: Option<u64>,
    pub created_at: u64,
    #[serde(default)]
    pub last_scheduled_at: Option<u64>,
    #[serde(default)]
    pub last_run_at: Option<u64>,
    #[serde(default)]
    pub last_status: Option<RunStatus>,
    #[serde(default)]
    pub last_summary: Option<String>,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub pending_run: Option<PendingRun>,
    #[serde(default)]
    pub pending_retry: Option<PendingRetry>,
}

impl ScheduleTask {
    pub fn platform_id(&self) -> Option<PlatformId> {
        platform_from_key(&self.platform_key)
    }

    pub fn display_name(&self) -> String {
        let trimmed = self.name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
        let platform = self
            .platform_id()
            .map(platform_display_name)
            .unwrap_or_else(|| self.platform_key.clone());
        format!("{platform} · {}", self.rule.describe_zh())
    }

    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().chars().take(60).collect();
        self.rule = self.rule.normalized();
        self.jitter = self.jitter.normalized();
        self.retry = self.retry.normalized();
        if let Some(ids) = &mut self.account_ids {
            for id in ids.iter_mut() {
                *id = id.trim().to_owned();
            }
            ids.retain(|id| !id.is_empty());
            ids.sort();
            ids.dedup();
        }
        self
    }

    /// 下一次计划展示时间（若处于随机错峰等待中，返回实际触发时刻）。
    pub fn next_planned_at(&self, now_secs: u64) -> Option<u64> {
        if !self.enabled || self.completed {
            return None;
        }
        if let Some(pending) = self.pending_run {
            return Some(pending.effective_at);
        }
        match evaluate_trigger(self, now_secs) {
            TriggerDecision::Waiting { next_at } => next_at,
            TriggerDecision::WaitingJitter { effective_at, .. }
            | TriggerDecision::Due { effective_at, .. } => Some(effective_at),
            TriggerDecision::Missed { next_at, .. } => next_at,
            TriggerDecision::Disabled | TriggerDecision::Completed => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRecord {
    pub id: String,
    pub task_id: String,
    pub task_name: String,
    pub platform_key: String,
    pub trigger: RunTrigger,
    pub started_at: u64,
    pub finished_at: u64,
    pub status: RunStatus,
    pub claimed: usize,
    pub already: usize,
    pub skipped: usize,
    pub failed: usize,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleData {
    pub version: u32,
    #[serde(default)]
    pub tasks: Vec<ScheduleTask>,
    #[serde(default)]
    pub history: Vec<RunRecord>,
}

impl Default for ScheduleData {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            tasks: Vec::new(),
            history: Vec::new(),
        }
    }
}

impl ScheduleData {
    pub fn normalized(mut self) -> Self {
        self.version = FILE_VERSION;
        self.tasks = self
            .tasks
            .into_iter()
            .map(ScheduleTask::normalized)
            .collect();
        if self.history.len() > MAX_HISTORY {
            let drop = self.history.len() - MAX_HISTORY;
            self.history.drain(0..drop);
        }
        self
    }

    pub fn push_record(&mut self, record: RunRecord) {
        self.history.push(record);
        if self.history.len() > MAX_HISTORY {
            let drop = self.history.len() - MAX_HISTORY;
            self.history.drain(0..drop);
        }
    }
}

/// 调度判定结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerDecision {
    Disabled,
    Completed,
    Waiting {
        next_at: Option<u64>,
    },
    WaitingJitter {
        scheduled_at: u64,
        effective_at: u64,
    },
    Due {
        scheduled_at: u64,
        effective_at: u64,
    },
    Missed {
        scheduled_at: u64,
        next_at: Option<u64>,
    },
}

pub fn same_day(a: u64, b: u64) -> bool {
    let date = |ts| super::clock::unix_to_local_parts(ts).map(|d| (d.year, d.month, d.day));
    date(a).is_some_and(|day| Some(day) == date(b))
}

fn latest_today(rule: &TriggerRule, now_secs: u64) -> Option<u64> {
    use super::{clock, cron::CronExpr};
    let now = clock::unix_to_local_parts(now_secs)?;
    let latest = match rule {
        TriggerRule::Cron { expr } => {
            clock::local_to_unix_secs(CronExpr::parse(expr).ok()?.latest_today(now)?)?
        }
        TriggerRule::Interval {
            minutes,
            anchor_secs,
        } => {
            let step = u64::from((*minutes).max(INTERVAL_MIN_MINUTES)) * 60;
            now_secs - (now_secs.checked_sub(*anchor_secs)? % step)
        }
        _ => {
            let start = clock::local_to_unix_secs(LocalDateTime {
                hour: 0,
                minute: 0,
                second: 0,
                ..now
            })?;
            rule.next_occurrences(start, 1, true).into_iter().next()?
        }
    };
    (latest <= now_secs && same_day(latest, now_secs)).then_some(latest)
}

/// 计算单条任务当前在 `now_secs` 时刻的调度动作（纯函数，便于单测）。
pub fn evaluate_trigger(task: &ScheduleTask, now_secs: u64) -> TriggerDecision {
    if !task.enabled {
        return TriggerDecision::Disabled;
    }
    if task.completed {
        return TriggerDecision::Completed;
    }
    if let Some(pending) = task.pending_run {
        if now_secs >= pending.effective_at {
            if now_secs.saturating_sub(pending.effective_at) <= GRACE_WINDOW_SECS {
                return TriggerDecision::Due {
                    scheduled_at: pending.scheduled_at,
                    effective_at: pending.effective_at,
                };
            }
            if matches!(task.rule, TriggerRule::Once { .. }) && task.catch_up_since.is_none() {
                return TriggerDecision::Missed {
                    scheduled_at: pending.scheduled_at,
                    next_at: None,
                };
            }
        } else {
            return TriggerDecision::WaitingJitter {
                scheduled_at: pending.scheduled_at,
                effective_at: pending.effective_at,
            };
        }
    }
    if let Some(since) = task.catch_up_since
        && let Some(latest) = latest_today(&task.rule, now_secs)
        && latest >= since.max(task.created_at)
        && task.last_scheduled_at.is_none_or(|last| {
            latest > last
                && (!matches!(task.rule, TriggerRule::Cron { .. })
                    || latest - last >= CRON_MIN_COOLDOWN_SECS)
        })
    {
        return TriggerDecision::Due {
            scheduled_at: latest,
            effective_at: latest,
        };
    }
    // 从宽限窗口起点回看，避免程序在计划点后数分钟内启动或唤醒时漏掉补跑；
    // 同时严格跳过 `<= last_scheduled_at` 的计划点防止重复触发；Cron 额外施加 5 分钟最小冷却。
    let grace_start = now_secs
        .saturating_sub(GRACE_WINDOW_SECS)
        .max(task.catch_up_since.unwrap_or(0));
    let mut search_after = match task.last_scheduled_at {
        Some(last) if last >= grace_start => last,
        _ => grace_start,
    };
    if matches!(task.rule, TriggerRule::Cron { .. })
        && let Some(last) = task.last_scheduled_at
    {
        let cooldown_floor = last
            .saturating_add(CRON_MIN_COOLDOWN_SECS)
            .saturating_sub(1);
        search_after = search_after.max(cooldown_floor);
    }
    let strict_after_last = task.last_scheduled_at.is_some();
    if let TriggerRule::Once {
        year,
        month,
        day,
        hour,
        minute,
    } = task.rule
        && let Some(weekday) = super::clock::weekday_from_ymd(year, month, day)
        && let Some(target) = super::clock::local_to_unix_secs(LocalDateTime {
            year,
            month,
            day,
            weekday,
            hour,
            minute,
            second: 0,
        })
    {
        if strict_after_last && task.last_scheduled_at.is_some_and(|last| target <= last) {
            return TriggerDecision::Completed;
        }
        return if target > now_secs {
            TriggerDecision::Waiting {
                next_at: Some(target),
            }
        } else if target >= task.catch_up_since.unwrap_or(0)
            && now_secs.saturating_sub(target) <= GRACE_WINDOW_SECS
        {
            TriggerDecision::Due {
                scheduled_at: target,
                effective_at: target,
            }
        } else {
            TriggerDecision::Missed {
                scheduled_at: target,
                next_at: None,
            }
        };
    }
    let candidates: Vec<u64> = task
        .rule
        .next_occurrences(search_after, 2, !strict_after_last);
    let first = candidates
        .into_iter()
        .find(|&ts| !strict_after_last || task.last_scheduled_at.is_none_or(|last| ts > last));
    let Some(first) = first else {
        return match task.rule {
            TriggerRule::Once { .. } => TriggerDecision::Missed {
                scheduled_at: now_secs,
                next_at: None,
            },
            _ => TriggerDecision::Waiting {
                next_at: task
                    .rule
                    .next_occurrences(now_secs, 1, false)
                    .into_iter()
                    .next(),
            },
        };
    };
    if first > now_secs {
        return TriggerDecision::Waiting {
            next_at: Some(first),
        };
    }
    let elapsed = now_secs.saturating_sub(first);
    if elapsed <= GRACE_WINDOW_SECS {
        TriggerDecision::Due {
            scheduled_at: first,
            effective_at: first,
        }
    } else if matches!(task.rule, TriggerRule::Once { .. }) {
        TriggerDecision::Missed {
            scheduled_at: first,
            next_at: None,
        }
    } else {
        TriggerDecision::Waiting {
            next_at: task
                .rule
                .next_occurrences(now_secs, 1, false)
                .into_iter()
                .next(),
        }
    }
}

/// `%USERPROFILE%\.cadt-perch\schedules.json` 存储封装。
#[derive(Clone, Debug)]
pub struct ScheduleStore {
    path: Option<PathBuf>,
}

impl ScheduleStore {
    pub fn new(state_dir: Option<PathBuf>) -> Self {
        Self {
            path: state_dir.map(|dir| dir.join("schedules.json")),
        }
    }

    pub fn load(&self) -> (ScheduleData, Option<String>) {
        let Some(path) = &self.path else {
            return (
                ScheduleData::default(),
                Some("找不到用户目录，定时任务仅在本次运行内有效。".into()),
            );
        };
        load_from_path(path)
    }

    pub fn save(&self, data: &ScheduleData) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Err("找不到用户目录，无法保存定时任务。".into());
        };
        save_to_path(path, data)
    }

    pub fn export_raw(&self) -> Option<String> {
        let path = self.path.as_ref()?;
        fs::read_to_string(path).ok()
    }

    pub fn import_raw(&self, raw: &str) -> Result<usize, String> {
        let incoming: ScheduleData =
            serde_json::from_str(raw).map_err(|_| "定时任务数据格式无法识别。".to_owned())?;
        if incoming.version != FILE_VERSION {
            return Err("备份中的定时任务版本不受支持。".into());
        }
        let (mut current, _) = self.load();
        let existing_ids: BTreeSet<String> = current.tasks.iter().map(|t| t.id.clone()).collect();
        let mut added = 0;
        for task in incoming.tasks {
            if !existing_ids.contains(&task.id) {
                current.tasks.push(task.normalized());
                added += 1;
            }
        }
        self.save(&current)?;
        Ok(added)
    }
}

fn load_from_path(path: &Path) -> (ScheduleData, Option<String>) {
    let Ok(bytes) = fs::read(path) else {
        return (ScheduleData::default(), None);
    };
    match serde_json::from_slice::<ScheduleData>(&bytes) {
        Ok(data) if data.version == FILE_VERSION => (data.normalized(), None),
        Ok(_) => (
            ScheduleData::default(),
            Some("定时任务文件版本不受支持，已按空列表启动。".into()),
        ),
        Err(_) => (
            ScheduleData::default(),
            Some("定时任务文件已损坏，已按空列表启动（原文件保留备份）。".into()),
        ),
    }
}

fn save_to_path(path: &Path, data: &ScheduleData) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&data.clone().normalized())
        .map_err(|_| "无法序列化定时任务配置。".to_owned())?;
    secret::write_with_backup(path, &bytes, 1).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::clock;
    use super::*;

    fn sample_task(rule: TriggerRule) -> ScheduleTask {
        ScheduleTask {
            id: "sch-1".into(),
            name: String::new(),
            platform_key: "workbuddy-cn".into(),
            account_ids: None,
            enabled: true,
            rule,
            jitter: JitterPolicy::default(),
            retry: RetryPolicy::default(),
            catch_up_since: None,
            created_at: 1_700_000_000,
            last_scheduled_at: None,
            last_run_at: None,
            last_status: None,
            last_summary: None,
            completed: false,
            pending_run: None,
            pending_retry: None,
        }
    }

    fn dt_secs(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> u64 {
        clock::local_to_unix_secs(LocalDateTime {
            year,
            month,
            day,
            weekday: clock::weekday_from_ymd(year, month, day).unwrap(),
            hour,
            minute,
            second: 0,
        })
        .unwrap()
    }

    #[test]
    fn catch_up_is_opt_in_same_day_and_deduplicated() {
        let at = |h, m| dt_secs(2026, 12, 25, h, m);
        for rule in [
            TriggerRule::Daily { hour: 9, minute: 0 },
            TriggerRule::Weekly {
                weekdays: vec![4],
                hour: 9,
                minute: 0,
            },
            TriggerRule::Cron {
                expr: "0 7,8,9 * * *".into(),
            },
            TriggerRule::Interval {
                minutes: 60,
                anchor_secs: at(7, 0),
            },
            TriggerRule::Once {
                year: 2026,
                month: 12,
                day: 25,
                hour: 9,
                minute: 0,
            },
        ] {
            let mut task = sample_task(rule);
            let now = at(9, 45);
            assert!(!matches!(
                evaluate_trigger(&task, now),
                TriggerDecision::Due { .. }
            ));
            task.catch_up_since = Some(at(6, 0));
            let due = TriggerDecision::Due {
                scheduled_at: at(9, 0),
                effective_at: at(9, 0),
            };
            assert_eq!(evaluate_trigger(&task, now), due);
            task.pending_run = Some(PendingRun {
                scheduled_at: at(9, 0),
                effective_at: at(9, 5),
            });
            assert_eq!(evaluate_trigger(&task, now), due);
            task.pending_run = None;
            task.last_scheduled_at = Some(at(9, 0));
            assert!(!matches!(
                evaluate_trigger(&task, now),
                TriggerDecision::Due { .. }
            ));
            task.last_scheduled_at = None;
            task.catch_up_since = Some(at(9, 40));
            assert!(!matches!(
                evaluate_trigger(&task, now),
                TriggerDecision::Due { .. }
            ));
        }
        let mut task = sample_task(TriggerRule::Daily { hour: 9, minute: 0 });
        task.catch_up_since = Some(at(6, 0));
        assert!(!matches!(
            evaluate_trigger(&task, dt_secs(2026, 12, 26, 1, 0)),
            TriggerDecision::Due { .. }
        ));
        task.enabled = false;
        assert_eq!(
            evaluate_trigger(&task, at(10, 0)),
            TriggerDecision::Disabled
        );
    }

    #[test]
    fn defaults_match_confirmed_policies() {
        let jitter = JitterPolicy::default();
        assert!(jitter.enabled, "随机波动默认开启");
        assert_eq!(jitter.max_secs, 300);
        let retry = RetryPolicy::default();
        assert!(!retry.enabled, "失败重试默认关闭");
        assert_eq!(retry.max_attempts, 3);
        assert_eq!(retry.base_interval_secs, 180);
    }

    #[test]
    fn evaluates_weekly_friday_with_grace_window_and_jitter() {
        let rule = TriggerRule::Weekly {
            weekdays: vec![4], // 周五
            hour: 21,
            minute: 0,
        };
        let mut task = sample_task(rule);
        let sun = dt_secs(2026, 12, 20, 10, 0);
        assert_eq!(
            evaluate_trigger(&task, sun),
            TriggerDecision::Waiting {
                next_at: Some(dt_secs(2026, 12, 25, 21, 0))
            }
        );
        // 12-25 21:05 在 15 分钟宽限期内：到点触发。
        let fri_5m = dt_secs(2026, 12, 25, 21, 5);
        assert_eq!(
            evaluate_trigger(&task, fri_5m),
            TriggerDecision::Due {
                scheduled_at: dt_secs(2026, 12, 25, 21, 0),
                effective_at: dt_secs(2026, 12, 25, 21, 0),
            }
        );
        // 已持久化随机波动时间 21:08：21:06 等待，21:08 到点执行。
        task.pending_run = Some(PendingRun {
            scheduled_at: dt_secs(2026, 12, 25, 21, 0),
            effective_at: dt_secs(2026, 12, 25, 21, 8),
        });
        assert_eq!(
            evaluate_trigger(&task, dt_secs(2026, 12, 25, 21, 6)),
            TriggerDecision::WaitingJitter {
                scheduled_at: dt_secs(2026, 12, 25, 21, 0),
                effective_at: dt_secs(2026, 12, 25, 21, 8),
            }
        );
        assert_eq!(
            evaluate_trigger(&task, dt_secs(2026, 12, 25, 21, 8)),
            TriggerDecision::Due {
                scheduled_at: dt_secs(2026, 12, 25, 21, 0),
                effective_at: dt_secs(2026, 12, 25, 21, 8),
            }
        );
    }

    #[test]
    fn skips_stale_recurring_task_after_grace_and_marks_stale_once_as_missed() {
        let daily = sample_task(TriggerRule::Daily {
            hour: 21,
            minute: 0,
        });
        let late = dt_secs(2026, 12, 20, 22, 0);
        assert_eq!(
            evaluate_trigger(&daily, late),
            TriggerDecision::Waiting {
                next_at: Some(dt_secs(2026, 12, 21, 21, 0))
            }
        );

        let once = sample_task(TriggerRule::Once {
            year: 2026,
            month: 12,
            day: 20,
            hour: 21,
            minute: 0,
        });
        assert_eq!(
            evaluate_trigger(&once, late),
            TriggerDecision::Missed {
                scheduled_at: dt_secs(2026, 12, 20, 21, 0),
                next_at: None,
            }
        );
    }

    #[test]
    fn retry_backoff_doubles_and_caps() {
        let retry = RetryPolicy {
            enabled: true,
            max_attempts: 5,
            base_interval_secs: 180,
        };
        let d1 = retry.delay_secs(1);
        let d2 = retry.delay_secs(2);
        let d3 = retry.delay_secs(3);
        let d6 = retry.delay_secs(6);
        assert!((180..=200).contains(&d1));
        assert!((360..=380).contains(&d2));
        assert!((720..=740).contains(&d3));
        assert!((1800..=1820).contains(&d6));
    }

    #[test]
    fn schedule_data_round_trips_and_normalizes() {
        let mut data = ScheduleData::default();
        data.tasks.push(sample_task(TriggerRule::Cron {
            expr: "0  21 * * 5".into(),
        }));
        let json = serde_json::to_string_pretty(&data).unwrap();
        let back: ScheduleData = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tasks.len(), 1);
        assert_eq!(
            back.tasks[0].display_name(),
            "WorkBuddy（国内版） · 每周五 21:00"
        );
        assert!(supports_platform(PlatformId::new(
            PlatformKind::MiniMax,
            Edition::China
        )));
        assert!(!supports_platform(PlatformId::new(
            PlatformKind::MiniMax,
            Edition::International
        )));
        assert!(!supports_platform(PlatformId::new(
            PlatformKind::Codex,
            Edition::International
        )));
    }

    #[test]
    fn does_not_retrigger_same_scheduled_slot_and_handles_corrupt_file() {
        let task = ScheduleTask {
            last_scheduled_at: Some(dt_secs(2026, 12, 25, 21, 0)),
            ..sample_task(TriggerRule::Daily {
                hour: 21,
                minute: 0,
            })
        };
        // 同一计划点刚执行完，21:02 再次检查应等待明天，不得重复触发。
        assert_eq!(
            evaluate_trigger(&task, dt_secs(2026, 12, 25, 21, 2)),
            TriggerDecision::Waiting {
                next_at: Some(dt_secs(2026, 12, 26, 21, 0)),
            }
        );

        // 每分钟 Cron（`* * * * *`）在 21:00 触发后，受 5 分钟最小冷却保护，21:02 应排到 21:05。
        let every_min = ScheduleTask {
            last_scheduled_at: Some(dt_secs(2026, 12, 25, 21, 0)),
            ..sample_task(TriggerRule::Cron {
                expr: "* * * * *".into(),
            })
        };
        assert_eq!(
            evaluate_trigger(&every_min, dt_secs(2026, 12, 25, 21, 2)),
            TriggerDecision::Waiting {
                next_at: Some(dt_secs(2026, 12, 25, 21, 5)),
            }
        );

        // 损坏的 schedules.json 应降级为空列表并返回可读中文提示，不 panic。
        let dir = std::env::temp_dir().join(format!(
            "perch-sched-corrupt-{}",
            secret::random_hex(4).unwrap_or_else(|_| "x".into())
        ));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("schedules.json"), b"{not valid json");
        let store = ScheduleStore::new(Some(dir.clone()));
        let (loaded, err) = store.load();
        assert!(loaded.tasks.is_empty());
        assert!(err.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
