//! 智谱清言只读积分流水接口：`GET /chatglm/member-api/member/score_record`。
//! 响应字段没有官方文档，解析只按常见字段名保守识别；识别不到余额时返回不可用，
//! 不猜数值、不把“无读数”当 0。所有失败只返回分类，不回显响应正文或令牌。

use crate::core::http;
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCORE_RECORD_URL: &str = "https://chatglm.cn/chatglm/member-api/member/score_record";
const TIMEOUT: Duration = Duration::from_secs(12);
const LOGIN_GIFT_TEXT: &str = "登录赠送";
const RECORD_PATHS: &[&[&str]] = &[
    &["data", "records"],
    &["data", "list"],
    &["data", "items"],
    &["data", "rows"],
    &["result", "records"],
    &["result", "list"],
    &["result", "items"],
    &["result", "rows"],
    &["records"],
    &["list"],
    &["items"],
    &["rows"],
];
const DATE_KEYS: &[&str] = &[
    "created_at",
    "create_time",
    "createdTime",
    "time",
    "timestamp",
    "date",
    "ctime",
    "updated_at",
    "created",
];
const BALANCE_KEYS: &[&str] = &[
    "balance",
    "total_score",
    "score_balance",
    "available_score",
    "remaining",
    "remain",
    "remaining_score",
    "remain_score",
    "points_balance",
    "score_total",
    "total_credits",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FetchError {
    NeedsLogin,
    RateLimited,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub is_login_gift: bool,
    /// 流水发生时间按北京时间（UTC+8）折算的自然日；无法解析时为 `None`。
    pub beijing_day: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ledger {
    pub total: Option<f64>,
    pub records: Vec<Record>,
    /// 响应里是否找到了可识别的流水数组（空数组也算找到）。
    pub records_found: bool,
}

/// 北京时间（UTC+8）自然日序号（自 1970-01-01 起）。
pub(super) fn beijing_day_from_unix_secs(secs: i64) -> i64 {
    (secs + 8 * 3600).div_euclid(86_400)
}

pub(super) fn beijing_day_now() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    beijing_day_from_unix_secs(secs)
}

fn numeric(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (number.is_finite() && number >= 0.0).then_some(number)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(month) + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn parse_u32(raw: &str) -> Option<u32> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

fn parse_clock(clock: &str) -> Option<(i64, i64, i64)> {
    let seconds_part = clock.split('.').next().unwrap_or(clock);
    let mut pieces = seconds_part.split(':');
    let hour = parse_u32(pieces.next()?)?;
    let minute = parse_u32(pieces.next()?)?;
    let second = match pieces.next() {
        Some(raw) => parse_u32(raw)?,
        None => 0,
    };
    if pieces.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((i64::from(hour), i64::from(minute), i64::from(second)))
}

/// 时区后缀 → 东偏移秒数；`Z` 为 0，`+08:00` 为 28800。
fn parse_zone(zone: &str) -> Option<i64> {
    if zone.is_empty() {
        return Some(0);
    }
    if zone.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let (sign, rest) = match zone.as_bytes().first()? {
        b'+' => (1i64, &zone[1..]),
        b'-' => (-1i64, &zone[1..]),
        _ => return None,
    };
    let (hours, minutes) = match rest.len() {
        5 if rest.as_bytes()[2] == b':' => (parse_u32(&rest[0..2])?, parse_u32(&rest[3..5])?),
        4 => (parse_u32(&rest[0..2])?, parse_u32(&rest[2..4])?),
        2 => (parse_u32(rest)?, 0),
        _ => return None,
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (i64::from(hours) * 3600 + i64::from(minutes) * 60))
}

fn normalize_unix(raw: i64) -> Option<i64> {
    if raw < 0 {
        return None;
    }
    Some(if raw >= 1_000_000_000_000 {
        raw / 1000
    } else {
        raw
    })
}

/// 把常见日期字符串折算为北京时间自然日；不带时区的日期时间按北京时间理解。
pub(super) fn parse_beijing_day(raw: &str) -> Option<i64> {
    let text = raw.trim().replace('/', "-");
    if text.is_empty() || !text.is_ascii() {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        let secs = normalize_unix(text.parse().ok()?)?;
        return Some(beijing_day_from_unix_secs(secs));
    }
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = i64::from(parse_u32(&text[0..4])?);
    let month = parse_u32(&text[5..7])?;
    let day = parse_u32(&text[8..10])?;
    let days = days_from_civil(year, month, day)?;
    if bytes.len() == 10 {
        return Some(days);
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') || bytes.len() < 16 {
        return None;
    }
    let mut end = 11;
    while end < bytes.len() && !matches!(bytes[end], b'Z' | b'z' | b'+' | b'-') {
        end += 1;
    }
    let (hour, minute, second) = parse_clock(&text[11..end])?;
    let zone = &text[end..];
    if zone.is_empty() {
        // 没有时区信息：按北京时间当地日期，直接使用日期部分。
        return Some(days);
    }
    let offset = parse_zone(zone)?;
    let local_naive = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(beijing_day_from_unix_secs(local_naive - offset))
}

pub(super) fn parse_timestamp_day(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => {
            let secs = normalize_unix(number.as_i64()?)?;
            Some(beijing_day_from_unix_secs(secs))
        }
        Value::String(text) => parse_beijing_day(text),
        _ => None,
    }
}

fn find_records(root: &Value) -> Option<&Vec<Value>> {
    for path in RECORD_PATHS {
        let mut current = root;
        let mut missing = false;
        for key in *path {
            match current.get(*key) {
                Some(next) => current = next,
                None => {
                    missing = true;
                    break;
                }
            }
        }
        if !missing && let Some(array) = current.as_array() {
            return Some(array);
        }
    }
    root.get("data").and_then(Value::as_array)
}

fn record_text(record: &Value) -> String {
    let Some(object) = record.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for value in object.values() {
        if let Some(text) = value.as_str() {
            parts.push(text);
        }
    }
    parts.join(" ")
}

fn record_from(value: &Value) -> Option<Record> {
    let object = value.as_object()?;
    let text = record_text(value);
    let beijing_day = DATE_KEYS
        .iter()
        .find_map(|key| object.get(*key).and_then(parse_timestamp_day));
    Some(Record {
        is_login_gift: text.contains(LOGIN_GIFT_TEXT),
        beijing_day,
    })
}

fn extract_total(root: &Value) -> Option<f64> {
    let mut containers = vec![root];
    if let Some(data) = root.get("data").filter(|value| value.is_object()) {
        containers.push(data);
    }
    if let Some(result) = root.get("result").filter(|value| value.is_object()) {
        containers.push(result);
    }
    for container in containers {
        for key in BALANCE_KEYS {
            if let Some(total) = container.get(*key).and_then(numeric) {
                return Some(total);
            }
        }
    }
    None
}

fn response_failed(root: &Value) -> bool {
    if root.get("success").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    if let Some(status) = root.get("status") {
        let code = match status {
            Value::Number(number) => number.as_i64(),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        };
        if code.is_some_and(|code| code != 0) {
            return true;
        }
    }
    if let Some(Value::Number(code)) = root.get("code")
        && code.as_i64().is_some_and(|code| code != 0 && code != 200)
    {
        return true;
    }
    false
}

/// 解析积分流水响应；`Err(())` 表示响应不是成功结构或找不到任何可识别字段。
pub(super) fn parse_ledger(root: &Value) -> Result<Ledger, ()> {
    if !root.is_object() || response_failed(root) {
        return Err(());
    }
    let array = find_records(root);
    let records_found = array.is_some();
    let records = array
        .map(|rows| rows.iter().filter_map(record_from).collect())
        .unwrap_or_default();
    let total = extract_total(root);
    if !records_found && total.is_none() {
        return Err(());
    }
    Ok(Ledger {
        total,
        records,
        records_found,
    })
}

pub(super) fn checkin_state(ledger: &Ledger, today: i64) -> crate::core::model::CheckinState {
    use crate::core::model::CheckinState;
    if !ledger.records_found {
        return CheckinState::Unavailable;
    }
    let mut undated_gift = false;
    for record in &ledger.records {
        if !record.is_login_gift {
            continue;
        }
        match record.beijing_day {
            Some(day) if day == today => return CheckinState::Claimed,
            Some(_) => {}
            None => undated_gift = true,
        }
    }
    if undated_gift {
        CheckinState::Unavailable
    } else {
        CheckinState::Available
    }
}

/// 把流水解析结果映射为积分状态；成功但无余额读数时返回不可用，绝不伪装成 0。
pub(super) fn credits_state(
    ledger: &Ledger,
    updated_at: SystemTime,
) -> crate::core::model::CreditsState {
    use crate::core::model::{Credits, CreditsState};
    match ledger.total {
        Some(total) => CreditsState::Ready(Credits {
            total,
            unlimited: false,
            updated_at,
        }),
        None => CreditsState::Unavailable(
            "接口响应中没有可识别的积分余额，请在清言「我的积分」中核对。".into(),
        ),
    }
}

pub(super) fn classify_http(status: u16) -> Result<(), FetchError> {
    match status {
        401 | 403 => Err(FetchError::NeedsLogin),
        429 => Err(FetchError::RateLimited),
        200..=299 => Ok(()),
        _ => Err(FetchError::Unavailable),
    }
}

fn usable_cookie_value(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic())
}

/// 只读请求积分流水；Cookie 与 Authorization 同时带上（均只发往 chatglm.cn）。
pub(super) fn fetch_ledger(token: &str, refresh_token: Option<&str>) -> Result<Ledger, FetchError> {
    if !usable_cookie_value(token) {
        return Err(FetchError::Unavailable);
    }
    let mut cookie = format!("chatglm_token={token}");
    if let Some(refresh) = refresh_token.filter(|value| usable_cookie_value(value)) {
        cookie.push_str(&format!("; chatglm_refresh_token={refresh}"));
    }
    let authorization = format!("Bearer {token}");
    let headers = [
        ("Cookie", cookie.as_str()),
        ("Authorization", authorization.as_str()),
        ("Accept", "application/json"),
        ("Referer", "https://chatglm.cn/"),
    ];
    let response = http::request("GET", SCORE_RECORD_URL, &headers, None, TIMEOUT)
        .map_err(|_| FetchError::Unavailable)?;
    classify_http(response.status)?;
    let value: Value =
        serde_json::from_slice(&response.body).map_err(|_| FetchError::Unavailable)?;
    parse_ledger(&value).map_err(|_| FetchError::Unavailable)
}
