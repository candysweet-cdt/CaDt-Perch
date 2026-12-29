//! 定时任务编辑表单的草稿状态、输入解析、合法性校验与单测。

use crate::{
    app::scheduler::{TaskDraft, TaskRow},
    core::{
        clock,
        cron::CronExpr,
        model::{Edition, PlatformId, PlatformKind},
        schedule::{self, JitterPolicy, RetryPolicy, ScheduleMode, TriggerRule},
        settings,
    },
};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub(crate) struct FormState {
    pub editing_id: Option<String>,
    pub platform: PlatformId,
    pub use_specific_accounts: bool,
    pub selected_accounts: Vec<String>,
    pub mode: ScheduleMode,
    pub once_date: String,
    pub once_time: String,
    pub daily_time: String,
    pub weekly_days: [bool; 7],
    pub weekly_time: String,
    pub interval_value: String,
    pub interval_unit_hours: bool,
    pub interval_anchor_secs: u64,
    pub cron_expr: String,
    pub catch_up: bool,
    pub jitter_enabled: bool,
    pub jitter_value: String,
    pub jitter_unit_secs: bool,
    pub retry_enabled: bool,
    pub retry_attempts: String,
    pub retry_interval_secs: u32,
    pub name: String,
    pub enabled: bool,
    pub error: Option<String>,
    pub focus_cancel: bool,
}

impl FormState {
    pub(crate) fn new_for_add(platforms: &[super::PlatformOption], now_secs: u64) -> Self {
        let default_platform = platforms
            .first()
            .map(|p| p.id)
            .unwrap_or(PlatformId::new(PlatformKind::WorkBuddy, Edition::China));
        let (today, plus_15m) = default_once_clock(now_secs);
        Self {
            editing_id: None,
            platform: default_platform,
            use_specific_accounts: false,
            selected_accounts: Vec::new(),
            mode: ScheduleMode::Daily,
            once_date: today,
            once_time: plus_15m,
            daily_time: "09:00".into(),
            // 默认选中周五，方便直接配置「每周五 21:00」。
            weekly_days: [false, false, false, false, true, false, false],
            weekly_time: "21:00".into(),
            interval_value: "6".into(),
            interval_unit_hours: true,
            interval_anchor_secs: now_secs,
            cron_expr: "0 21 * * 5".into(),
            // 默认策略：随机波动默认开启（5 分钟），失败重试默认关闭（勾选后 3 次 / 3 分钟）。
            catch_up: false,
            jitter_enabled: true,
            jitter_value: "5".into(),
            jitter_unit_secs: false,
            retry_enabled: false,
            retry_attempts: "3".into(),
            retry_interval_secs: 180,
            name: String::new(),
            enabled: true,
            error: None,
            focus_cancel: true,
        }
    }

    pub(crate) fn from_task(task: &TaskRow) -> Self {
        let mut form = Self::new_for_add(&[], clock::unix_secs(SystemTime::now()));
        form.editing_id = Some(task.id.clone());
        form.platform = task.platform;
        form.use_specific_accounts = task.account_ids.as_ref().is_some_and(|v| !v.is_empty());
        form.selected_accounts = task.account_ids.clone().unwrap_or_default();
        form.mode = task.rule.mode();
        match &task.rule {
            TriggerRule::Once {
                year,
                month,
                day,
                hour,
                minute,
            } => {
                form.once_date = format!("{year:04}-{month:02}-{day:02}");
                form.once_time = format!("{hour:02}:{minute:02}");
            }
            TriggerRule::Daily { hour, minute } => {
                form.daily_time = format!("{hour:02}:{minute:02}");
            }
            TriggerRule::Weekly {
                weekdays,
                hour,
                minute,
            } => {
                form.weekly_days = [false; 7];
                for &d in weekdays {
                    if usize::from(d) < 7 {
                        form.weekly_days[usize::from(d)] = true;
                    }
                }
                form.weekly_time = format!("{hour:02}:{minute:02}");
            }
            TriggerRule::Interval {
                minutes,
                anchor_secs,
            } => {
                if *minutes >= 60 && minutes.is_multiple_of(60) {
                    form.interval_value = (minutes / 60).to_string();
                    form.interval_unit_hours = true;
                } else {
                    form.interval_value = minutes.to_string();
                    form.interval_unit_hours = false;
                }
                form.interval_anchor_secs = *anchor_secs;
            }
            TriggerRule::Cron { expr } => {
                form.cron_expr = expr.clone();
            }
        }
        form.catch_up = task.catch_up;
        form.jitter_enabled = task.jitter.enabled;
        if task.jitter.max_secs >= 60 && task.jitter.max_secs.is_multiple_of(60) {
            form.jitter_value = (task.jitter.max_secs / 60).to_string();
            form.jitter_unit_secs = false;
        } else {
            form.jitter_value = task.jitter.max_secs.to_string();
            form.jitter_unit_secs = true;
        }
        form.retry_enabled = task.retry.enabled;
        form.retry_attempts = task.retry.max_attempts.to_string();
        form.retry_interval_secs = task.retry.base_interval_secs;
        form.name = task.custom_name.clone();
        form.enabled = task.enabled;
        form.focus_cancel = true;
        form
    }

    pub(crate) fn build_rule(&self) -> Result<TriggerRule, String> {
        match self.mode {
            ScheduleMode::Once => {
                let (year, month, day) = parse_ymd(&self.once_date)
                    .ok_or_else(|| "日期格式应为 YYYY-MM-DD（例如 2026-12-25）。".to_owned())?;
                let (hour, minute) = parse_hm(&self.once_time)
                    .ok_or_else(|| "时间格式应为 HH:MM（例如 21:00）。".to_owned())?;
                Ok(TriggerRule::Once {
                    year,
                    month,
                    day,
                    hour,
                    minute,
                })
            }
            ScheduleMode::Daily => {
                let (hour, minute) = parse_hm(&self.daily_time)
                    .ok_or_else(|| "时间格式应为 HH:MM（例如 09:00）。".to_owned())?;
                Ok(TriggerRule::Daily { hour, minute })
            }
            ScheduleMode::Weekly => {
                let weekdays: Vec<u8> = self
                    .weekly_days
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &on)| on.then_some(i as u8))
                    .collect();
                if weekdays.is_empty() {
                    return Err("请至少选择一天（周一至周日）。".into());
                }
                let (hour, minute) = parse_hm(&self.weekly_time)
                    .ok_or_else(|| "时间格式应为 HH:MM（例如 21:00）。".to_owned())?;
                Ok(TriggerRule::Weekly {
                    weekdays,
                    hour,
                    minute,
                })
            }
            ScheduleMode::Interval => {
                let raw = self
                    .interval_value
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| "循环间隔请输入正整数。".to_owned())?;
                let minutes = if self.interval_unit_hours {
                    raw.saturating_mul(60)
                } else {
                    raw
                };
                if !(schedule::INTERVAL_MIN_MINUTES..=schedule::INTERVAL_MAX_MINUTES)
                    .contains(&minutes)
                {
                    return Err(format!(
                        "循环间隔应在 {} 分钟至 24 小时之间。",
                        schedule::INTERVAL_MIN_MINUTES
                    ));
                }
                Ok(TriggerRule::Interval {
                    minutes,
                    anchor_secs: self.interval_anchor_secs,
                })
            }
            ScheduleMode::Cron => {
                let parsed = CronExpr::parse(&self.cron_expr)?;
                Ok(TriggerRule::Cron {
                    expr: parsed.as_str().to_owned(),
                })
            }
        }
    }

    pub(crate) fn build_jitter(&self) -> Result<JitterPolicy, String> {
        if !self.jitter_enabled {
            return Ok(JitterPolicy {
                enabled: false,
                max_secs: schedule::JITTER_DEFAULT_SECS,
            });
        }
        let raw = self
            .jitter_value
            .trim()
            .parse::<u32>()
            .map_err(|_| "随机延迟上限请输入正整数。".to_owned())?;
        let max_secs = if self.jitter_unit_secs {
            raw
        } else {
            raw.saturating_mul(60)
        };
        if !(schedule::JITTER_MIN_SECS..=schedule::JITTER_MAX_SECS).contains(&max_secs) {
            return Err("随机延迟范围应在 10 秒至 120 分钟之间。".into());
        }
        Ok(JitterPolicy {
            enabled: true,
            max_secs,
        })
    }

    pub(crate) fn build_retry(&self) -> Result<RetryPolicy, String> {
        if !self.retry_enabled {
            return Ok(RetryPolicy {
                enabled: false,
                max_attempts: schedule::RETRY_DEFAULT_ATTEMPTS,
                base_interval_secs: self.retry_interval_secs,
            });
        }
        let max_attempts = self
            .retry_attempts
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|&n| (1..=schedule::RETRY_MAX_ATTEMPTS).contains(&n))
            .ok_or_else(|| {
                format!(
                    "失败重试上限应在 1–{} 次之间。",
                    schedule::RETRY_MAX_ATTEMPTS
                )
            })?;
        Ok(RetryPolicy {
            enabled: true,
            max_attempts,
            base_interval_secs: self.retry_interval_secs,
        })
    }

    pub(crate) fn build_draft(&self, now_secs: u64) -> Result<TaskDraft, String> {
        let rule = self.build_rule()?;
        rule.validate(now_secs)?;
        let jitter = self.build_jitter()?;
        let retry = self.build_retry()?;
        let account_ids = if self.use_specific_accounts {
            if self.selected_accounts.is_empty() {
                return Err(
                    "已开启「仅领取指定账号」，请至少勾选一个账号，或关闭以领取全部账号。".into(),
                );
            }
            Some(self.selected_accounts.clone())
        } else {
            None
        };
        Ok(TaskDraft {
            id: self.editing_id.clone(),
            name: self.name.clone(),
            platform: self.platform,
            account_ids,
            enabled: self.enabled,
            rule,
            catch_up: self.catch_up,
            jitter,
            retry,
        })
    }

    pub(crate) fn preview_runs(&self, now_secs: u64) -> Result<Vec<u64>, String> {
        let rule = self.build_rule()?;
        rule.validate(now_secs)?;
        let count = if matches!(rule, TriggerRule::Once { .. }) {
            1
        } else {
            3
        };
        Ok(rule.next_occurrences(now_secs, count, true))
    }
}

pub(super) fn parse_ymd(text: &str) -> Option<(u16, u8, u8)> {
    let mut parts = text.trim().split('-');
    let year = parts.next()?.parse::<u16>().ok()?;
    let month = parts.next()?.parse::<u8>().ok()?;
    let day = parts.next()?.parse::<u8>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    clock::weekday_from_ymd(year, month, day)?;
    Some((year, month, day))
}

pub(super) fn parse_hm(text: &str) -> Option<(u8, u8)> {
    settings::parse_clock(text)
}

fn default_once_clock(now_secs: u64) -> (String, String) {
    let Some(parts) = clock::unix_to_local_parts(now_secs) else {
        return ("2026-12-25".into(), "21:00".into());
    };
    let plus = clock::add_local_minutes(parts, 15).unwrap_or(parts);
    (
        format!("{:04}-{:02}-{:02}", plus.year, plus.month, plus.day),
        format!("{:02}:{:02}", plus.hour, plus.minute),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_form() -> FormState {
        FormState {
            editing_id: None,
            platform: PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
            use_specific_accounts: false,
            selected_accounts: Vec::new(),
            mode: ScheduleMode::Weekly,
            once_date: "2026-12-25".into(),
            once_time: "21:00".into(),
            daily_time: "09:00".into(),
            weekly_days: [false, false, false, false, true, false, false],
            weekly_time: "21:00".into(),
            interval_value: "6".into(),
            interval_unit_hours: true,
            interval_anchor_secs: 1_700_000_000,
            cron_expr: "0 21 * * 5".into(),
            catch_up: false,
            jitter_enabled: true,
            jitter_value: "5".into(),
            jitter_unit_secs: false,
            retry_enabled: false,
            retry_attempts: "3".into(),
            retry_interval_secs: 180,
            name: String::new(),
            enabled: true,
            error: None,
            focus_cancel: false,
        }
    }

    #[test]
    fn validates_jitter_retry_and_cron_drafts() {
        let mut form = base_form();
        let draft = form.build_draft(1_700_000_000).unwrap();
        assert!(draft.jitter.enabled);
        assert_eq!(draft.jitter.max_secs, 300);
        assert!(!draft.retry.enabled);

        form.retry_enabled = true;
        form.retry_attempts = "9".into();
        assert!(form.build_draft(1_700_000_000).is_err());
        form.retry_attempts = "4".into();
        let retry = form.build_retry().unwrap();
        assert!(retry.enabled);
        assert_eq!(retry.max_attempts, 4);

        form.jitter_unit_secs = true;
        form.jitter_value = "5".into();
        assert!(form.build_jitter().is_err());
        form.jitter_value = "30".into();
        assert_eq!(form.build_jitter().unwrap().max_secs, 30);

        form.mode = ScheduleMode::Cron;
        form.cron_expr = "bad cron".into();
        assert!(form.preview_runs(1_700_000_000).is_err());
        form.cron_expr = "0 21 * * 5".into();
        assert_eq!(form.preview_runs(1_700_000_000).unwrap().len(), 3);
    }

    #[test]
    fn rejects_invalid_calendar_dates() {
        assert_eq!(parse_ymd("2026-12-25"), Some((2026, 12, 25)));
        assert_eq!(parse_ymd("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(parse_ymd("2026-02-29"), None);
        assert_eq!(parse_ymd("2026/12/25"), None);
    }
}
