//! Qoder 账号通道（OpenAPI）：额度查询与积分活动查询/领取。
//! 只在后台线程调用；任何失败都只返回分类结果，不回显响应正文或令牌。
//! 协议来自公开逆向实现（CreditDaddy / NextAgentX）；国内版无需设备风控身份，国际版活动可能受设备限制。

use crate::core::{
    http::{self, Response},
    model::{CheckinState, ClaimOutcome, Edition},
    platform::PlatformError,
};
use serde_json::Value;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(12);
const CN_BASE: &str = "https://openapi.qoder.com.cn";
const INTL_BASE: &str = "https://openapi.qoder.sh";
const DESKTOP_VERSION: &str = "0.3.3";

fn base(edition: Edition) -> &'static str {
    match edition {
        Edition::China => CN_BASE,
        Edition::International => INTL_BASE,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FetchError {
    NeedsLogin,
    Unavailable,
}

fn request(
    edition: Edition,
    token: &str,
    method: &str,
    path: &str,
    json_body: bool,
) -> Result<Response, FetchError> {
    let url = format!("{}{}", base(edition), path);
    let authorization = format!("Bearer {token}");
    let mut headers = vec![
        ("Authorization", authorization.as_str()),
        ("Cosy-ClientType", "10"),
        ("Cosy-Version", DESKTOP_VERSION),
        ("Cosy-MachineOS", "windows"),
        ("User-Agent", "Qoder"),
        ("Accept", "application/json"),
    ];
    if json_body {
        headers.push(("Content-Type", "application/json"));
    }
    let body = json_body.then_some(&b"{}"[..]);
    http::request(method, &url, &headers, body, TIMEOUT).map_err(|_| FetchError::Unavailable)
}

fn parse_ok(status: u16, body: &[u8]) -> Result<Value, FetchError> {
    match status {
        401 | 403 => Err(FetchError::NeedsLogin),
        200..=299 => serde_json::from_slice(body).map_err(|_| FetchError::Unavailable),
        _ => Err(FetchError::Unavailable),
    }
}

fn quota_remaining(part: &Value) -> Option<f64> {
    part.get("remaining")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// 汇总可用积分：个人套餐 + 加购包 + 仍可用的专用资源包。
/// 找不到任何可读数值时返回 None（调用方按“暂不可用”处理，不伪装成 0）。
pub(super) fn quota_total(value: &Value) -> Option<f64> {
    let object = value.as_object()?;
    let mut sum = 0.0f64;
    let mut found = false;
    for key in ["userQuota", "addOnQuota"] {
        if let Some(remaining) = object.get(key).and_then(quota_remaining) {
            sum += remaining;
            found = true;
        }
    }
    if let Some(packages) = object
        .get("dedicatedResourcePackages")
        .and_then(Value::as_array)
    {
        for package in packages {
            if package.get("available").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            if let Some(status) = package.get("status").and_then(Value::as_str)
                && !status.eq_ignore_ascii_case("QUOTA_DETAIL_STATUS_ACTIVE")
            {
                continue;
            }
            if let Some(remaining) = quota_remaining(package) {
                sum += remaining;
                found = true;
            }
        }
    }
    found.then_some(sum)
}

pub(super) fn fetch_credits(edition: Edition, token: &str) -> Result<f64, FetchError> {
    let response = request(edition, token, "GET", "/api/v2/quota/usage", false)?;
    let value = parse_ok(response.status, &response.body)?;
    quota_total(&value).ok_or(FetchError::Unavailable)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Campaigns {
    pub has_credit_campaign: bool,
    pub claimable_ids: Vec<String>,
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 解析活动列表：只关心“领取积分”类活动（`actionType=CLAIM_BENEFIT` 且 `benefit.kind` 为 `CREDITS` 或空）。
pub(super) fn parse_campaigns(value: &Value) -> Campaigns {
    let mut campaigns = Campaigns {
        has_credit_campaign: false,
        claimable_ids: Vec::new(),
    };
    let Some(rows) = value.get("campaigns").and_then(Value::as_array) else {
        return campaigns;
    };
    for row in rows {
        let action = row
            .get("actionType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let kind = row
            .pointer("/benefit/kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let is_credit = action.eq_ignore_ascii_case("CLAIM_BENEFIT")
            && (kind.is_empty() || kind.eq_ignore_ascii_case("CREDITS"));
        if !is_credit {
            continue;
        }
        campaigns.has_credit_campaign = true;
        let status = row
            .get("claimStatus")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let id = row.get("campaignId").and_then(scalar).unwrap_or_default();
        if status.eq_ignore_ascii_case("CLAIMABLE") && !id.is_empty() {
            campaigns.claimable_ids.push(id);
        }
    }
    campaigns
}

fn fetch_campaigns(edition: Edition, token: &str) -> Result<Campaigns, FetchError> {
    let response = request(
        edition,
        token,
        "GET",
        "/sash/api/v1/me/campaigns?clientType=10",
        false,
    )?;
    let value = parse_ok(response.status, &response.body)?;
    Ok(parse_campaigns(&value))
}

pub(super) fn fetch_checkin(edition: Edition, token: &str) -> Result<CheckinState, FetchError> {
    let campaigns = fetch_campaigns(edition, token)?;
    if !campaigns.claimable_ids.is_empty() {
        Ok(CheckinState::Available)
    } else if campaigns.has_credit_campaign {
        Ok(CheckinState::Claimed)
    } else {
        Ok(CheckinState::Unavailable)
    }
}

fn failure_reason(code: &str) -> Option<&'static str> {
    match code.to_ascii_uppercase().as_str() {
        "REDEMPTION_CODE_OUT_OF_STOCK" => Some("今日名额已发完（每日 10:00 刷新，次日再来）"),
        "ACHIEVEMENT_NOT_COMPLETED" => Some("需先完成新人任务（成就未完成）"),
        "CAMPAIGN_NOT_ACTIVE" => Some("活动已结束或未开始"),
        "RISK_BLOCKED" => Some("风控拦截：当前设备或账号不可领取"),
        "RISK_DEPENDENCY_UNAVAILABLE" => Some("风控服务暂不可用，稍后重试"),
        _ => None,
    }
}

/// 领取接口返回分类；纯函数便于用合成响应测试。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaimReply {
    Claimed,
    AlreadyClaimed,
    SamePerson,
    Failed(&'static str),
}

pub(super) fn interpret_claim(status_code: u16, body: &[u8]) -> ClaimReply {
    if status_code == 409 {
        return ClaimReply::AlreadyClaimed;
    }
    let payload: Option<Value> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice(body).ok()
    };
    let failure_code = payload
        .as_ref()
        .and_then(|value| {
            ["failureCode", "errorCode", "code"]
                .iter()
                .find_map(|key| value.get(*key).and_then(Value::as_str))
        })
        .unwrap_or("")
        .trim();
    let upper_code = failure_code.to_ascii_uppercase();
    if upper_code == "ALREADY_CLAIMED" || upper_code == "REPLAYED" {
        return ClaimReply::AlreadyClaimed;
    }
    if !(200..300).contains(&status_code) {
        return ClaimReply::Failed(
            failure_reason(&upper_code).unwrap_or("领取未成功，请在 Qoder 客户端权益中心核对。"),
        );
    }
    let Some(payload) = payload else {
        // 2xx 空响应按接口成功处理（官方前端同样只看 HTTP 状态）。
        return ClaimReply::Claimed;
    };
    let status = payload
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if upper_code == "SAME_PERSON_ALREADY_CLAIMED" || status.eq_ignore_ascii_case("BLOCKED") {
        return ClaimReply::SamePerson;
    }
    if status.is_empty() && payload.get("success") == Some(&Value::Bool(false)) {
        return ClaimReply::Failed(
            failure_reason(&upper_code).unwrap_or("领取未成功，请在 Qoder 客户端权益中心核对。"),
        );
    }
    if let Some(reason) = failure_reason(&upper_code) {
        return ClaimReply::Failed(reason);
    }
    let replayed = payload
        .get("replayed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if replayed {
        return ClaimReply::AlreadyClaimed;
    }
    if matches!(
        status.to_ascii_uppercase().as_str(),
        "CLAIMED" | "GRANTED" | "SUCCESS"
    ) {
        ClaimReply::Claimed
    } else {
        ClaimReply::Failed("领取未成功，请在 Qoder 客户端权益中心核对。")
    }
}

fn encode_segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn claim_one(edition: Edition, token: &str, campaign_id: &str) -> Result<ClaimReply, FetchError> {
    let path = format!(
        "/sash/api/v1/me/campaigns/{}/claim",
        encode_segment(campaign_id)
    );
    let response = request(edition, token, "POST", &path, true)?;
    if matches!(response.status, 401 | 403) {
        return Err(FetchError::NeedsLogin);
    }
    Ok(interpret_claim(response.status, &response.body))
}

pub(super) fn claim_all(edition: Edition, token: &str) -> Result<ClaimOutcome, PlatformError> {
    let campaigns = fetch_campaigns(edition, token).map_err(|error| match error {
        FetchError::NeedsLogin => PlatformError::NotLoggedIn,
        FetchError::Unavailable => PlatformError::Unavailable,
    })?;
    if campaigns.claimable_ids.is_empty() {
        return Ok(if campaigns.has_credit_campaign {
            ClaimOutcome::AlreadyClaimed
        } else {
            ClaimOutcome::NotAvailable
        });
    }
    let mut claimed = false;
    for id in &campaigns.claimable_ids {
        match claim_one(edition, token, id).map_err(|error| match error {
            FetchError::NeedsLogin => PlatformError::NotLoggedIn,
            FetchError::Unavailable => PlatformError::Unavailable,
        })? {
            ClaimReply::Claimed => claimed = true,
            ClaimReply::AlreadyClaimed => {}
            ClaimReply::SamePerson => {
                return Err(PlatformError::Message(
                    "服务端按人去重：同一设备或身份下的其他账号本轮已领取，这个账号未领到。".into(),
                ));
            }
            ClaimReply::Failed(reason) => {
                return Err(PlatformError::Message(reason.into()));
            }
        }
        // 相邻领取间隔，避免触发风控。
        std::thread::sleep(Duration::from_millis(600));
    }
    Ok(if claimed {
        ClaimOutcome::Claimed
    } else {
        ClaimOutcome::AlreadyClaimed
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quota_sums_remaining_and_skips_inactive_packages() {
        let value = json!({
            "userQuota": {"remaining": 0},
            "addOnQuota": {"remaining": 743},
            "dedicatedResourcePackages": [
                {"remaining": 1000, "available": true, "status": "QUOTA_DETAIL_STATUS_ACTIVE"},
                {"remaining": 999, "available": false, "status": "QUOTA_DETAIL_STATUS_ACTIVE"},
                {"remaining": 888, "status": "QUOTA_DETAIL_STATUS_EXPIRED"}
            ]
        });
        assert_eq!(quota_total(&value), Some(1743.0));
        assert_eq!(quota_total(&json!({})), None);
        assert_eq!(
            quota_total(&json!({"userQuota": {"remaining": 0}})),
            Some(0.0)
        );
    }

    #[test]
    fn campaigns_only_count_credit_claim_benefits() {
        let value = json!({"campaigns": [
            {"campaignId": "a", "actionType": "CLAIM_BENEFIT", "claimStatus": "CLAIMABLE", "benefit": {"kind": "CREDITS"}},
            {"campaignId": "b", "actionType": "CLAIM_BENEFIT", "claimStatus": "CLAIMED", "benefit": {"kind": ""}},
            {"campaignId": "c", "actionType": "VIEW_DETAILS", "claimStatus": "CLAIMABLE"},
            {"campaignId": "d", "actionType": "CLAIM_BENEFIT", "claimStatus": "CLAIMABLE", "benefit": {"kind": "REDEMPTION_CODE"}}
        ]});
        let parsed = parse_campaigns(&value);
        assert!(parsed.has_credit_campaign);
        assert_eq!(parsed.claimable_ids, vec!["a"]);
        let empty = parse_campaigns(&json!({"campaigns": []}));
        assert!(!empty.has_credit_campaign && empty.claimable_ids.is_empty());
    }

    #[test]
    fn claim_reply_classifies_replay_block_and_failures() {
        assert_eq!(interpret_claim(409, b""), ClaimReply::AlreadyClaimed);
        assert_eq!(
            interpret_claim(200, br#"{"replayed":true,"status":"CLAIMED"}"#),
            ClaimReply::AlreadyClaimed
        );
        assert_eq!(
            interpret_claim(200, br#"{"status":"CLAIMED"}"#),
            ClaimReply::Claimed
        );
        assert_eq!(
            interpret_claim(
                200,
                br#"{"success":false,"failureCode":"REDEMPTION_CODE_OUT_OF_STOCK"}"#
            ),
            ClaimReply::Failed("今日名额已发完（每日 10:00 刷新，次日再来）")
        );
        assert_eq!(
            interpret_claim(
                200,
                br#"{"status":"BLOCKED","failureCode":"SAME_PERSON_ALREADY_CLAIMED"}"#
            ),
            ClaimReply::SamePerson
        );
        assert_eq!(
            interpret_claim(500, br#"{"errorCode":"ALREADY_CLAIMED"}"#),
            ClaimReply::AlreadyClaimed
        );
        assert_eq!(
            interpret_claim(500, br#"{"failureCode":"RISK_BLOCKED"}"#),
            ClaimReply::Failed("风控拦截：当前设备或账号不可领取")
        );
    }

    #[test]
    fn campaign_segment_encoding_is_path_safe() {
        assert_eq!(encode_segment("a-b_c.d~1"), "a-b_c.d~1");
        assert_eq!(encode_segment("a/b c"), "a%2Fb%20c");
    }
}
