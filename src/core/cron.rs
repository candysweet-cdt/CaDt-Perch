//! 标准 5 字段本地时间 Cron 解析与排期计算（零外部依赖）。
//! 格式：`分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-7，0 与 7 均为周日)`。

use super::clock::{self, LocalDateTime};
use serde::{Deserialize, Serialize};
use std::fmt;

const WEEKDAY_NAMES: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CronExpr {
    raw: String,
    minutes: u64,
    hours: u32,
    doms: u32,
    months: u16,
    /// 周一=0 … 周日=6。
    dows: u8,
    dom_wildcard: bool,
    dow_wildcard: bool,
}

impl fmt::Display for CronExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl From<CronExpr> for String {
    fn from(expr: CronExpr) -> Self {
        expr.raw
    }
}

impl TryFrom<String> for CronExpr {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl CronExpr {
    pub fn parse(input: &str) -> Result<Self, String> {
        let fields: Vec<&str> = input.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("Cron 需要 5 个字段：分 时 日 月 周（例如 0 21 * * 5）。".into());
        }
        let (minutes, _) = parse_field(fields[0], 0, 59, "分钟", None)?;
        let (hours, _) = parse_field(fields[1], 0, 23, "小时", None)?;
        let (doms, dom_wildcard) = parse_field(fields[2], 1, 31, "日期", None)?;
        let (months, _) = parse_field(fields[3], 1, 12, "月份", None)?;
        let (dows, dow_wildcard) = parse_field(fields[4], 0, 7, "星期", Some(map_cron_dow))?;
        let raw = fields.join(" ");
        Ok(Self {
            raw,
            minutes,
            hours: hours as u32,
            doms: doms as u32,
            months: months as u16,
            dows: dows as u8,
            dom_wildcard,
            dow_wildcard,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    fn matches_month(&self, month: u8) -> bool {
        (self.months & (1u16 << month)) != 0
    }

    fn matches_day(&self, day: u8, weekday: u8) -> bool {
        let dom_ok = (self.doms & (1u32 << day)) != 0;
        let dow_ok = (self.dows & (1u8 << weekday)) != 0;
        // Vixie Cron 语义：日期和星期均非通配符时取“或”，否则取“且”。
        if !self.dom_wildcard && !self.dow_wildcard {
            dom_ok || dow_ok
        } else {
            dom_ok && dow_ok
        }
    }

    fn matches_hour(&self, hour: u8) -> bool {
        (self.hours & (1u32 << hour)) != 0
    }

    fn matches_minute(&self, minute: u8) -> bool {
        (self.minutes & (1u64 << minute)) != 0
    }

    /// 休眠恢复只取今天最后一次匹配，不枚举全天每分钟的触发时间。
    pub(crate) fn latest_today(&self, now: LocalDateTime) -> Option<LocalDateTime> {
        if !self.matches_month(now.month) || !self.matches_day(now.day, now.weekday) {
            return None;
        }
        (0..=now.hour)
            .rev()
            .filter(|&h| self.matches_hour(h))
            .find_map(|hour| {
                let end = if hour == now.hour { now.minute } else { 59 };
                (0..=end)
                    .rev()
                    .find(|&m| self.matches_minute(m))
                    .map(|minute| LocalDateTime {
                        hour,
                        minute,
                        second: 0,
                        ..now
                    })
            })
    }

    /// 求严格晚于（或 `inclusive=true` 时含当前分钟）的下一次触发本地时间。
    pub(crate) fn next_after(
        &self,
        after: LocalDateTime,
        inclusive: bool,
    ) -> Option<LocalDateTime> {
        let mut cur = if inclusive {
            LocalDateTime { second: 0, ..after }
        } else {
            clock::add_local_minutes(after, 1)?
        };
        cur.second = 0;
        let max_year = i32::from(cur.year) + 8;

        while i32::from(cur.year) <= max_year {
            if !self.matches_month(cur.month) {
                let (year, month) = if cur.month == 12 {
                    (cur.year.checked_add(1)?, 1)
                } else {
                    (cur.year, cur.month + 1)
                };
                cur = LocalDateTime {
                    year,
                    month,
                    day: 1,
                    weekday: clock::weekday_from_ymd(year, month, 1)?,
                    hour: 0,
                    minute: 0,
                    second: 0,
                };
                continue;
            }
            if !self.matches_day(cur.day, cur.weekday) {
                let next = clock::add_local_minutes(cur, i64::from(24 - cur.hour) * 60)?;
                cur = LocalDateTime {
                    hour: 0,
                    minute: 0,
                    second: 0,
                    ..next
                };
                continue;
            }
            if !self.matches_hour(cur.hour) {
                cur = clock::add_local_minutes(cur, i64::from(60 - cur.minute))?;
                continue;
            }
            if !self.matches_minute(cur.minute) {
                cur = clock::add_local_minutes(cur, 1)?;
                continue;
            }
            return Some(cur);
        }
        None
    }

    /// 计算从 `after_secs` 起的未来 `count` 次触发 Unix 秒（本地时区）。
    pub fn next_unix_secs(&self, after_secs: u64, inclusive: bool, count: usize) -> Vec<u64> {
        let Some(mut cursor) = clock::unix_to_local_parts(after_secs) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(count);
        let mut first = true;
        let mut last_emitted: Option<u64> = None;
        // 上限防死循环（应对极少数夏令时缺失分钟）。
        for _ in 0..(count.saturating_mul(4).max(8)) {
            if out.len() >= count {
                break;
            }
            let Some(next) = self.next_after(cursor, first && inclusive) else {
                break;
            };
            first = false;
            cursor = next;
            let Some(secs) = clock::local_to_unix_secs(next) else {
                continue;
            };
            if last_emitted.is_some_and(|prev| secs <= prev) {
                continue;
            }
            last_emitted = Some(secs);
            out.push(secs);
        }
        out
    }

    /// 面向界面的可读中文描述；常见定刻模式转成自然中文，其余保留 Cron 表达式。
    pub fn describe_zh(&self) -> String {
        let all_months = self.months == bits_range(1, 12);
        let Some(hour) = single_bit_u32(self.hours, 0, 23) else {
            return format!("Cron · {}", self.raw);
        };
        let Some(minute) = single_bit_u64(self.minutes, 0, 59) else {
            return format!("Cron · {}", self.raw);
        };
        let time = format!("{hour:02}:{minute:02}");
        if all_months && self.dom_wildcard && self.dow_wildcard {
            return format!("每天 {time}");
        }
        if all_months && self.dom_wildcard && !self.dow_wildcard {
            let days = selected_weekdays(self.dows);
            return match days.as_slice() {
                [0, 1, 2, 3, 4] => format!("工作日 {time}"),
                [5, 6] => format!("周末 {time}"),
                [only] => format!("每{} {time}", weekday_label(*only)),
                _ => {
                    let names: Vec<&str> = days.iter().map(|&d| weekday_label(d)).collect();
                    format!("每{} {time}", names.join("、"))
                }
            };
        }
        if all_months && !self.dom_wildcard && self.dow_wildcard {
            let days = selected_days(self.doms);
            if let [day] = days.as_slice() {
                return format!("每月 {day} 日 {time}");
            }
        }
        format!("Cron · {}", self.raw)
    }
}

fn map_cron_dow(raw: u32) -> Option<u32> {
    match raw {
        0 | 7 => Some(6),
        1..=6 => Some(raw - 1),
        _ => None,
    }
}

fn bits_range(min: u32, max: u32) -> u16 {
    let mut mask = 0u16;
    for v in min..=max {
        mask |= 1u16 << v;
    }
    mask
}

fn single_bit_u32(mask: u32, min: u32, max: u32) -> Option<u32> {
    let mut found = None;
    for v in min..=max {
        if (mask & (1u32 << v)) != 0 {
            if found.is_some() {
                return None;
            }
            found = Some(v);
        }
    }
    found
}

fn single_bit_u64(mask: u64, min: u32, max: u32) -> Option<u32> {
    let mut found = None;
    for v in min..=max {
        if (mask & (1u64 << v)) != 0 {
            if found.is_some() {
                return None;
            }
            found = Some(v);
        }
    }
    found
}

fn selected_weekdays(mask: u8) -> Vec<u8> {
    (0..7).filter(|&d| (mask & (1u8 << d)) != 0).collect()
}

fn selected_days(mask: u32) -> Vec<u8> {
    (1..=31).filter(|&d| (mask & (1u32 << d)) != 0).collect()
}

pub(crate) fn weekday_label(weekday: u8) -> &'static str {
    WEEKDAY_NAMES
        .get(usize::from(weekday))
        .copied()
        .unwrap_or("周日")
}

fn parse_field(
    field: &str,
    min: u32,
    max: u32,
    label: &str,
    map: Option<fn(u32) -> Option<u32>>,
) -> Result<(u64, bool), String> {
    if field.is_empty() {
        return Err(format!("Cron 的{label}字段不能为空。"));
    }
    let wildcard = field == "*";
    let mut mask = 0u64;
    for part in field.split(',') {
        if part.is_empty() {
            return Err(format!("Cron 的{label}字段格式不正确。"));
        }
        let (range_part, step) = if let Some((left, right)) = part.split_once('/') {
            let step = right
                .parse::<u32>()
                .ok()
                .filter(|&s| s > 0)
                .ok_or_else(|| format!("Cron 的{label}步长必须是正整数。"))?;
            (left, Some(step))
        } else {
            (part, None)
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let start = parse_num(a, min, max, label)?;
            let end = parse_num(b, min, max, label)?;
            if start > end {
                return Err(format!("Cron 的{label}范围起止不能倒序。"));
            }
            (start, end)
        } else {
            let value = parse_num(range_part, min, max, label)?;
            let end = if step.is_some() { max } else { value };
            (value, end)
        };
        let step = step.unwrap_or(1);
        let mut matched = false;
        for raw in (start..=end).step_by(step as usize) {
            let mapped = match map {
                Some(mapper) => mapper(raw),
                None => Some(raw),
            };
            if let Some(bit) = mapped {
                mask |= 1u64 << bit;
                matched = true;
            }
        }
        if !matched {
            return Err(format!("Cron 的{label}字段超出范围（{min}–{max}）。"));
        }
    }
    if mask == 0 {
        return Err(format!("Cron 的{label}字段没有匹配任何值。"));
    }
    Ok((mask, wildcard))
}

fn parse_num(text: &str, min: u32, max: u32, label: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Cron 的{label}字段只能包含数字。"));
    }
    let value = text
        .parse::<u32>()
        .map_err(|_| format!("Cron 的{label}字段超出范围（{min}–{max}）。"))?;
    if !(min..=max).contains(&value) {
        return Err(format!(
            "Cron 的{label}字段应在 {min}–{max} 之间（当前为 {value}）。"
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> LocalDateTime {
        LocalDateTime {
            year,
            month,
            day,
            weekday: clock::weekday_from_ymd(year, month, day).unwrap(),
            hour,
            minute,
            second: 0,
        }
    }

    #[test]
    fn parses_friday_night_and_computes_next_runs() {
        let expr = CronExpr::parse("0 21 * * 5").unwrap();
        assert_eq!(expr.describe_zh(), "每周五 21:00");
        // 2026-12-20（周日）之后的下一次是 2026-12-25（周五）21:00。
        let next = expr.next_after(dt(2026, 12, 20, 10, 0), false).unwrap();
        assert_eq!(next, dt(2026, 12, 25, 21, 0));
        // 恰好在 21:00：不含当前则跳到下周五 2027-01-01，含当前则命中当前。
        let inclusive = expr.next_after(dt(2026, 12, 25, 21, 0), true).unwrap();
        assert_eq!(inclusive, dt(2026, 12, 25, 21, 0));
        let strict = expr.next_after(dt(2026, 12, 25, 21, 0), false).unwrap();
        assert_eq!(strict, dt(2027, 1, 1, 21, 0));
    }

    #[test]
    fn handles_sunday_as_zero_and_seven_and_ranges() {
        let sun0 = CronExpr::parse("30 9 * * 0").unwrap();
        let sun7 = CronExpr::parse("30 9 * * 7").unwrap();
        assert_eq!(sun0.dows, sun7.dows);
        let weekend = CronExpr::parse("0 10 * * 6-7").unwrap();
        assert_eq!(weekend.dows, (1 << 5) | (1 << 6));
        assert_eq!(weekend.describe_zh(), "周末 10:00");
        // 2026-12-20 是周日。
        assert_eq!(
            weekend.next_after(dt(2026, 12, 19, 12, 0), false).unwrap(),
            dt(2026, 12, 20, 10, 0)
        );
    }

    #[test]
    fn handles_leap_day_and_dom_dow_or_semantics() {
        let leap = CronExpr::parse("0 0 29 2 *").unwrap();
        let next = leap.next_after(dt(2026, 12, 20, 0, 0), false).unwrap();
        assert_eq!(next, dt(2028, 2, 29, 0, 0));

        // DOM 与 DOW 都非通配符时按 Vixie Cron 的 OR 语义：每月 1 日或每周五。
        let or_expr = CronExpr::parse("0 8 1 * 5").unwrap();
        let next = or_expr.next_after(dt(2026, 12, 20, 0, 0), false).unwrap();
        // 12/25 是周五（先于 1/1）。
        assert_eq!(next, dt(2026, 12, 25, 8, 0));
    }

    #[test]
    fn describes_common_patterns_in_chinese() {
        assert_eq!(
            CronExpr::parse("0 9 * * *").unwrap().describe_zh(),
            "每天 09:00"
        );
        assert_eq!(
            CronExpr::parse("30 21 * * 1-5").unwrap().describe_zh(),
            "工作日 21:30"
        );
        assert_eq!(
            CronExpr::parse("15 6 1 * *").unwrap().describe_zh(),
            "每月 1 日 06:15"
        );
        assert_eq!(
            CronExpr::parse("*/20 * * * *").unwrap().describe_zh(),
            "Cron · */20 * * * *"
        );
    }

    #[test]
    fn rejects_malformed_or_out_of_range_expressions() {
        for bad in [
            "",
            "0 21 * *",
            "0 21 * * * *",
            "60 21 * * *",
            "0 24 * * *",
            "0 21 0 * *",
            "0 21 * 13 *",
            "0 21 * * 8",
            "*/0 * * * *",
            "10-5 * * * *",
            "a * * * *",
        ] {
            assert!(CronExpr::parse(bad).is_err(), "应当拒绝：{bad}");
        }
    }
}
