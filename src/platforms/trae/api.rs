//! TRAE 中国版每日签到与积分用量接口（UG / pay）。
//! 只在后台线程调用；失败分类只返回状态，不回显响应正文或令牌。
//! 签到按设备计数：同一设备每天只允许一个账号领取，不伪造设备号、不做同机多账号轮流领。

use super::identity;
use crate::core::http;
use serde_json::Value;
use std::time::Duration;

const STATUS_URL: &str = "https://api.trae.cn/trae/api/v2/ug/checkin_credits/status";
const CLAIM_URL: &str = "https://api.trae.cn/trae/api/v2/ug/checkin_credits/claim";
const USAGE_URL: &str = "https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage";
const TIMEOUT: Duration = Duration::from_secs(12);
const AUTH_SCHEME: &str = "Cloud-IDE-JWT";
const CHECKIN_BODY: &[u8] = br#"{"req_source":1}"#;
const USAGE_BODY: &[u8] = br#"{"require_usage":true,"req_source":2}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatusReply {
    Claimed,
    Available,
    /// `enable == false`：活动未开放或对当前账号不可用。
    Disabled,
    NeedsLogin,
    RateLimited,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaimReply {
    Claimed,
    AlreadyClaimed,
    /// 9074 / 本设备今日已签到：设备级限制，不代表这个账号已领取。
    DeviceLimit,
    NotAvailable,
    NeedsLogin,
    RateLimited,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CreditsReply {
    Ready(f64),
    NeedsLogin,
    RateLimited,
    Unavailable,
}

fn post(
    url: &str,
    body: &[u8],
    token: &str,
    device_id: Option<&str>,
) -> Result<http::Response, ()> {
    if !identity::valid_token(token) {
        return Err(());
    }
    let authorization = format!("{AUTH_SCHEME} {token}");
    let mut headers: Vec<(&str, &str)> = vec![
        ("Authorization", authorization.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
    ];
    if let Some(device_id) = device_id.filter(|id| identity::valid_device_id(id)) {
        headers.push(("x-device-id", device_id));
    }
    http::request("POST", url, &headers, Some(body), TIMEOUT).map_err(|_| ())
}

pub(super) fn fetch_status(token: &str, device_id: Option<&str>) -> StatusReply {
    match post(STATUS_URL, CHECKIN_BODY, token, device_id) {
        Ok(response) => interpret_status(response.status, &response.body),
        Err(()) => StatusReply::Unavailable,
    }
}

pub(super) fn submit_claim(token: &str, device_id: Option<&str>) -> ClaimReply {
    match post(CLAIM_URL, CHECKIN_BODY, token, device_id) {
        Ok(response) => interpret_claim(response.status, &response.body),
        Err(()) => ClaimReply::Unavailable,
    }
}

pub(super) fn fetch_credits(token: &str, device_id: Option<&str>) -> CreditsReply {
    match post(USAGE_URL, USAGE_BODY, token, device_id) {
        Ok(response) => interpret_credits(response.status, &response.body),
        Err(()) => CreditsReply::Unavailable,
    }
}

fn parse_json(body: &[u8]) -> Option<Value> {
    if body.is_empty() {
        return None;
    }
    serde_json::from_slice(body).ok()
}

fn payload_of(value: &Value) -> &Value {
    value
        .get("data")
        .filter(|data| data.is_object())
        .unwrap_or(value)
}

/// 业务码：`Ok(None)` 表示响应没有 `code`；`Err(())` 表示有但无法识别。
fn business_code(value: &Value) -> Result<Option<i64>, ()> {
    let payload = payload_of(value);
    for source in [value, payload] {
        let Some(slot) = source.get("code") else {
            continue;
        };
        return match slot {
            Value::Number(number) => number
                .as_i64()
                .or_else(|| {
                    number
                        .as_f64()
                        .filter(|value| value.fract() == 0.0)
                        .map(|value| value as i64)
                })
                .map(Some)
                .ok_or(()),
            Value::String(text) => text.trim().parse::<i64>().map(Some).map_err(|_| ()),
            _ => Err(()),
        };
    }
    Ok(None)
}

fn bool_field(value: &Value, name: &str) -> Option<bool> {
    payload_of(value).get(name).and_then(Value::as_bool)
}

/// 仅用于判断设备/已领等提示语，绝不回显给用户原始响应。
fn message_text(value: &Value) -> Option<String> {
    let payload = payload_of(value);
    for source in [value, payload] {
        let Some(map) = source.as_object() else {
            continue;
        };
        for key in [
            "message",
            "msg",
            "error",
            "error_msg",
            "errMsg",
            "errorMessage",
        ] {
            if let Some(text) = map.get(key).and_then(Value::as_str) {
                let text = text.trim();
                if !text.is_empty() {
                    return Some(text.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

fn mentions_device(text: &str) -> bool {
    (text.contains("本设备") || text.contains("同一设备") || text.contains("device"))
        && (text.contains("已签到")
            || text.contains("已领取")
            || text.contains("已领")
            || text.contains("already")
            || text.contains("checked in")
            || text.contains("checked_in"))
}

fn mentions_claimed(text: &str) -> bool {
    text.contains("已签到")
        || text.contains("已领取")
        || text.contains("already checked")
        || text.contains("already_claimed")
}

/// 领取成功的明确证据：不接受只有 `{"code":0}` 的空响应，避免把未生效请求当作已领。
fn claim_success_evidence(value: &Value) -> bool {
    let payload = payload_of(value);
    if payload.get("checked_in").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if payload.get("success").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if payload.get("credits").and_then(number_value).is_some()
        || payload
            .get("total_credits")
            .and_then(number_value)
            .is_some()
    {
        return true;
    }
    if let Some(status) = payload.get("status").and_then(Value::as_str) {
        let status = status.trim();
        if status.eq_ignore_ascii_case("claimed")
            || status.eq_ignore_ascii_case("success")
            || status.eq_ignore_ascii_case("granted")
        {
            return true;
        }
    }
    // 社区实测的领取成功回执之一：`{"code":0,"message":"success"}`。
    message_text(value).as_deref() == Some("success")
}

fn map_code(code: i64) -> StatusReply {
    match code {
        401 | 403 => StatusReply::NeedsLogin,
        429 => StatusReply::RateLimited,
        _ => StatusReply::Unavailable,
    }
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|number| number.is_finite() && *number >= 0.0)
}

/// 权益包列表 → 通用 IDE 余额：`credits_limit - usage.credits_amount`。
/// 带 `available_endpoint` 且非 0 的包属于其他维度，跳过；没有任何可读数值时返回不可用，不返回 0。
fn credits_total(value: &Value) -> Option<f64> {
    let payload = payload_of(value);
    let packs = payload.get("user_entitlement_pack_list")?.as_array()?;
    let mut total = 0.0f64;
    let mut found = false;
    for pack in packs {
        let base = pack.get("entitlement_base_info").unwrap_or(pack);
        if let Some(endpoint) = base.get("available_endpoint") {
            match number_value(endpoint) {
                Some(0.0) => {}
                _ => continue,
            }
        }
        let Some(limit) = base
            .get("quota")
            .and_then(|quota| quota.get("credits_limit"))
            .and_then(number_value)
        else {
            continue;
        };
        let Some(used) = pack
            .get("usage")
            .and_then(|usage| usage.get("credits_amount"))
            .and_then(number_value)
            .or_else(|| {
                base.get("usage")
                    .and_then(|usage| usage.get("credits_amount"))
                    .and_then(number_value)
            })
        else {
            continue;
        };
        total += (limit - used).max(0.0);
        found = true;
    }
    found.then_some(total)
}

pub(super) fn interpret_credits(status: u16, body: &[u8]) -> CreditsReply {
    if matches!(status, 401 | 403) {
        return CreditsReply::NeedsLogin;
    }
    if status == 429 {
        return CreditsReply::RateLimited;
    }
    if !(200..=299).contains(&status) {
        return CreditsReply::Unavailable;
    }
    let Some(value) = parse_json(body) else {
        return CreditsReply::Unavailable;
    };
    let code = match business_code(&value) {
        Ok(code) => code,
        Err(()) => return CreditsReply::Unavailable,
    };
    if let Some(code) = code
        && code != 0
    {
        return match map_code(code) {
            StatusReply::NeedsLogin => CreditsReply::NeedsLogin,
            StatusReply::RateLimited => CreditsReply::RateLimited,
            _ => CreditsReply::Unavailable,
        };
    }
    match credits_total(&value) {
        Some(total) => CreditsReply::Ready(total),
        None => CreditsReply::Unavailable,
    }
}

pub(super) fn interpret_status(status: u16, body: &[u8]) -> StatusReply {
    if matches!(status, 401 | 403) {
        return StatusReply::NeedsLogin;
    }
    if status == 429 {
        return StatusReply::RateLimited;
    }
    if !(200..=299).contains(&status) {
        return StatusReply::Unavailable;
    }
    let Some(value) = parse_json(body) else {
        return StatusReply::Unavailable;
    };
    let code = match business_code(&value) {
        Ok(code) => code,
        Err(()) => return StatusReply::Unavailable,
    };
    if let Some(code) = code
        && code != 0
    {
        return map_code(code);
    }
    let enable = bool_field(&value, "enable");
    let checked = bool_field(&value, "checked_in");
    match enable {
        Some(false) => StatusReply::Disabled,
        _ => match checked {
            Some(true) => StatusReply::Claimed,
            Some(false) if enable == Some(true) => StatusReply::Available,
            _ => StatusReply::Unavailable,
        },
    }
}

pub(super) fn interpret_claim(status: u16, body: &[u8]) -> ClaimReply {
    if matches!(status, 401 | 403) {
        return ClaimReply::NeedsLogin;
    }
    if status == 429 {
        return ClaimReply::RateLimited;
    }
    let Some(value) = parse_json(body) else {
        // 空/坏 JSON 无法确认领取成功，不伪装成功。
        return ClaimReply::Unavailable;
    };
    let code = match business_code(&value) {
        Ok(code) => code,
        Err(()) => return ClaimReply::Unavailable,
    };
    let text = message_text(&value);
    if code == Some(9074) {
        return ClaimReply::DeviceLimit;
    }
    if let Some(code) = code {
        if code != 0 {
            if let Some(text) = text.as_deref() {
                if mentions_device(text) {
                    return ClaimReply::DeviceLimit;
                }
                if mentions_claimed(text) {
                    return ClaimReply::AlreadyClaimed;
                }
            }
            return match code {
                401 | 403 => ClaimReply::NeedsLogin,
                429 => ClaimReply::RateLimited,
                _ => ClaimReply::Unavailable,
            };
        }
        if !(200..=299).contains(&status) {
            return ClaimReply::Unavailable;
        }
        if bool_field(&value, "enable") == Some(false) {
            return ClaimReply::NotAvailable;
        }
        return if claim_success_evidence(&value) {
            ClaimReply::Claimed
        } else {
            ClaimReply::Unavailable
        };
    }
    if bool_field(&value, "enable") == Some(false) {
        return ClaimReply::NotAvailable;
    }
    if text.as_deref().is_some_and(mentions_device) {
        return ClaimReply::DeviceLimit;
    }
    ClaimReply::Unavailable
}
