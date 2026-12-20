//! 定时规则模型、中文可读描述、下一次触发时间计算与宽限/错峰判定。

use super::super::{
    clock::{self, LocalDateTime},
    cron::CronExpr,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleMode {
    Once,
    Daily,
    Weekly,
    Interval,
    Cron,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerRule {
    Once {
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
    },
    Daily {
        hour: u8,
        minute: u8,
    },
    Weekly {
        /// 周一=0 … 周日=6。
        weekdays: Vec<u8>,
        hour: u8,
        minute: u8,
    },
    Interval {
        minutes: u32,
        anchor_secs: u64,
    },
    Cron {
        expr: String,
    },
}

impl TriggerRule {
    pub fn mode(&self) -> ScheduleMode {
        match self {
            Self::Once { .. } => ScheduleMode::Once,
            Self::Daily { .. } => ScheduleMode::Daily,
            Self::Weekly { .. } => ScheduleMode::Weekly,
            Self::Interval { .. } => ScheduleMode::Interval,
            Self::Cron { .. } => ScheduleMode::Cron,
        }
    }

    pub fn normalized(self) -> Self {
        match self {
            Self::Weekly {
                mut weekdays,
                hour,
                minute,
            } => {
                weekdays.retain(|&d| d < 7);
                weekdays.sort_unstable();
                weekdays.dedup();
                Self::Weekly {
                    weekdays,
                    hour,
                    minute,
                }
            }
            Self::Interval {
                minutes,
                anchor_secs,
            } => Self::Interval {
                minutes: minutes.clamp(super::INTERVAL_MIN_MINUTES, super::INTERVAL_MAX_MINUTES),
                anchor_secs,
            },
            Self::Cron { expr } => match CronExpr::parse(&expr) {
                Ok(parsed) => Self::Cron {
                    expr: parsed.as_str().to_owned(),
                },
                Err(_) => Self::Cron { expr },
            },
            other => other,
        }
    }

    pub fn validate(&self, now_secs: u64) -> Result<(), String> {
        match self {
            Self::Once {
                year,
                month,
                day,
                hour,
                minute,
            } => {
                let dt = LocalDateTime {
                    year: *year,
                    month: *month,
                    day: *day,
                    weekday: clock::weekday_from_ymd(*year, *month, *day)
                        .ok_or_else(|| "日期无效，请检查年月日。".to_owned())?,
                    hour: *hour,
                    minute: *minute,
                    second: 0,
                };
                if *hour > 23 || *minute > 59 {
                    return Err("时间无效，请使用 00:00–23:59。".into());
                }
                let target = clock::local_to_unix_secs(dt)
                    .ok_or_else(|| "无法换算该本地日期时间。".to_owned())?;
                if target + super::GRACE_WINDOW_SECS < now_secs {
                    return Err("单次执行时间已经过去，请选择将来的时间。".into());
                }
                Ok(())
            }
            Self::Daily { hour, minute } => {
                if *hour > 23 || *minute > 59 {
                    return Err("时间应在 00:00–23:59 之间。".into());
                }
                Ok(())
            }
            Self::Weekly {
                weekdays,
                hour,
                minute,
            } => {
                if *hour > 23 || *minute > 59 {
                    return Err("时间应在 00:00–23:59 之间。".into());
                }
                if weekdays.is_empty() || weekdays.iter().any(|&d| d >= 7) {
                    return Err("请至少选择一天（周一至周日）。".into());
                }
                Ok(())
            }
            Self::Interval { minutes, .. } => {
                if !(super::INTERVAL_MIN_MINUTES..=super::INTERVAL_MAX_MINUTES).contains(minutes) {
                    return Err(format!(
                        "循环间隔应在 {}–{} 分钟之间。",
                        super::INTERVAL_MIN_MINUTES,
                        super::INTERVAL_MAX_MINUTES
                    ));
                }
                Ok(())
            }
            Self::Cron { expr } => {
                CronExpr::parse(expr)?;
                Ok(())
            }
        }
    }

    pub fn describe_zh(&self) -> String {
        match self {
            Self::Once {
                year,
                month,
                day,
                hour,
                minute,
            } => format!("单次 {year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"),
            Self::Daily { hour, minute } => format!("每天 {hour:02}:{minute:02}"),
            Self::Weekly {
                weekdays,
                hour,
                minute,
            } => {
                let mut days = weekdays.clone();
                days.sort_unstable();
                days.dedup();
                match days.as_slice() {
                    [0, 1, 2, 3, 4] => format!("工作日 {hour:02}:{minute:02}"),
                    [5, 6] => format!("周末 {hour:02}:{minute:02}"),
                    [0, 1, 2, 3, 4, 5, 6] => format!("每天 {hour:02}:{minute:02}"),
                    [only] => format!(
                        "每{} {hour:02}:{minute:02}",
                        super::super::cron::weekday_label(*only)
                    ),
                    _ => {
                        let names: Vec<&str> = days
                            .iter()
                            .map(|&d| super::super::cron::weekday_label(d))
                            .collect();
                        format!("每{} {hour:02}:{minute:02}", names.join("、"))
                    }
                }
            }
            Self::Interval { minutes, .. } => {
                if minutes.is_multiple_of(60) {
                    format!("每 {} 小时", minutes / 60)
                } else {
                    format!("每 {minutes} 分钟")
                }
            }
            Self::Cron { expr } => match CronExpr::parse(expr) {
                Ok(parsed) => parsed.describe_zh(),
                Err(_) => format!("Cron · {expr}"),
            },
        }
    }

    /// 计算从 `after_secs` 起的未来 `count` 次计划时间（本地时区 Unix 秒）。
    pub fn next_occurrences(&self, after_secs: u64, count: usize, inclusive: bool) -> Vec<u64> {
        if count == 0 {
            return Vec::new();
        }
        match self {
            Self::Once {
                year,
                month,
                day,
                hour,
                minute,
            } => {
                let Some(weekday) = clock::weekday_from_ymd(*year, *month, *day) else {
                    return Vec::new();
                };
                let dt = LocalDateTime {
                    year: *year,
                    month: *month,
                    day: *day,
                    weekday,
                    hour: *hour,
                    minute: *minute,
                    second: 0,
                };
                let Some(secs) = clock::local_to_unix_secs(dt) else {
                    return Vec::new();
                };
                if secs > after_secs || (inclusive && secs == after_secs) {
                    vec![secs]
                } else {
                    Vec::new()
                }
            }
            Self::Daily { hour, minute } => {
                let Some(now_dt) = clock::unix_to_local_parts(after_secs) else {
                    return Vec::new();
                };
                let mut out = Vec::with_capacity(count);
                let mut day = LocalDateTime {
                    hour: *hour,
                    minute: *minute,
                    second: 0,
                    ..now_dt
                };
                let mut first = true;
                for _ in 0..(count + 2) {
                    if out.len() >= count {
                        break;
                    }
                    if let Some(secs) = clock::local_to_unix_secs(day)
                        && (secs > after_secs || (first && inclusive && secs == after_secs))
                        && out.last().is_none_or(|&prev| secs > prev)
                    {
                        out.push(secs);
                    }
                    first = false;
                    let Some(next_day) = clock::add_local_minutes(day, 1440) else {
                        break;
                    };
                    day = LocalDateTime {
                        hour: *hour,
                        minute: *minute,
                        second: 0,
                        ..next_day
                    };
                }
                out
            }
            Self::Weekly {
                weekdays,
                hour,
                minute,
            } => {
                let Some(now_dt) = clock::unix_to_local_parts(after_secs) else {
                    return Vec::new();
                };
                let mut out = Vec::with_capacity(count);
                let mut day = LocalDateTime {
                    hour: *hour,
                    minute: *minute,
                    second: 0,
                    ..now_dt
                };
                let mut first = true;
                for _ in 0..7 {
                    if weekdays.contains(&day.weekday)
                        && let Some(secs) = clock::local_to_unix_secs(day)
                        && (secs > after_secs || (first && inclusive && secs == after_secs))
                    {
                        out.push(secs);
                    }
                    first = false;
                    let Some(next_day) = clock::add_local_minutes(day, 1440) else {
                        break;
                    };
                    day = LocalDateTime {
                        hour: *hour,
                        minute: *minute,
                        second: 0,
                        ..next_day
                    };
                }
                out.sort_unstable();
                out.truncate(count);
                out
            }
            Self::Interval {
                minutes,
                anchor_secs,
            } => {
                let step = u64::from(*minutes).max(u64::from(super::INTERVAL_MIN_MINUTES)) * 60;
                let mut next = if after_secs < *anchor_secs {
                    *anchor_secs
                } else {
                    let elapsed = after_secs - *anchor_secs;
                    let rem = elapsed % step;
                    if rem == 0 && inclusive {
                        after_secs
                    } else {
                        after_secs + (step - rem)
                    }
                };
                let mut out = Vec::with_capacity(count);
                while out.len() < count {
                    out.push(next);
                    let Some(advanced) = next.checked_add(step) else {
                        break;
                    };
                    next = advanced;
                }
                out
            }
            Self::Cron { expr } => match CronExpr::parse(expr) {
                Ok(parsed) => parsed.next_unix_secs(after_secs, inclusive, count),
                Err(_) => Vec::new(),
            },
        }
    }
}
