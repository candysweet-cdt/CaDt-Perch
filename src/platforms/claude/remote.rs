//! Claude 额度查询、令牌刷新与 API Key 账户的连接验证。只发往 api.anthropic.com / platform.claude.com
//! 以及用户填写的 API Base URL；错误文本不包含令牌或响应正文。

use super::{
    PlatformError, live, oauth,
    store::{AccountStore, Secret, expires_soon_ms, now_ms_value},
};
use crate::core::{
    clock, http,
    model::{CreditsState, Usage},
};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchError {
    Unauthorized,
    Transport,
    Status(u16),
    Format,
}

/// 用 refreshToken 刷新并写回快照；当前账号且本机文件未被改动时同步覆盖 `.credentials.json`。
pub(crate) fn renew(
    store: &AccountStore,
    id: &str,
    current: &Value,
) -> Result<Value, PlatformError> {
    let refresh = current
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if refresh.is_empty() {
        return Err(PlatformError::Message(
            "登录已失效，请重新授权该账号。".into(),
        ));
    }
    let body = json!({
        "grant_type": "refresh_token",
        "client_id": oauth::CLIENT_ID,
        "refresh_token": refresh,
    })
    .to_string();
    let response = http::request(
        "POST",
        oauth::TOKEN_URL,
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ],
        Some(body.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("刷新登录态失败，请检查网络后重试。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "登录已失效，请重新授权该账号。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("刷新登录态响应异常。".into()))?;
    let merged = oauth::merge_token_response(&value, Some(current))?;
    store.update_oauth(id, &merged)?;
    if store.is_current(id) {
        let _ = live::replace_if_matches(store.home(), current, &merged);
    }
    Ok(merged)
}

fn query_usage_raw(credentials: &Value) -> Result<Vec<String>, FetchError> {
    let access = credentials
        .get("accessToken")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let authorization = format!("Bearer {access}");
    let response = http::request(
        "GET",
        USAGE_URL,
        &[
            ("Authorization", &authorization),
            ("anthropic-beta", OAUTH_BETA),
            ("Accept", "application/json"),
        ],
        None,
        TIMEOUT,
    )
    .map_err(|_| FetchError::Transport)?;
    match response.status {
        200..=299 => {
            let value: Value =
                serde_json::from_slice(&response.body).map_err(|_| FetchError::Format)?;
            parse_usage_windows(&value)
        }
        401 | 403 => Err(FetchError::Unauthorized),
        status => Err(FetchError::Status(status)),
    }
}

fn window_line(label: &str, window: Option<&Value>, now: SystemTime) -> Option<(String, bool)> {
    let item = window?;
    let utilization = item.get("utilization").and_then(Value::as_f64)?;
    let utilization = utilization.clamp(0.0, 100.0);
    let reset = item
        .get("resets_at")
        .and_then(Value::as_str)
        .and_then(clock::parse_rfc3339);
    let reset_text = reset
        .and_then(clock::local_datetime)
        .map(|time| format!(" · {time} 重置"))
        .unwrap_or_default();
    let exhausted = utilization >= 99.5 && reset.is_none_or(|at| at > now);
    Some((
        format!("{label}：已用 {utilization:.0}%{reset_text}"),
        exhausted,
    ))
}

fn parse_usage_windows(value: &Value) -> Result<Vec<String>, FetchError> {
    let now = SystemTime::now();
    let mut lines = Vec::new();
    let mut exhausted = false;
    if let Some((line, hit)) = window_line("5 小时窗口", value.get("five_hour"), now) {
        lines.push(line);
        exhausted |= hit;
    }
    if let Some((line, hit)) = window_line("一周窗口", value.get("seven_day"), now) {
        lines.push(line);
        exhausted |= hit;
    }
    if lines.is_empty() {
        return Err(FetchError::Format);
    }
    // 用一个前置标记让调用方拿到 exhausted；不进入可见文本。
    if exhausted {
        lines.insert(0, "\u{1}exhausted".into());
    }
    Ok(lines)
}

pub(crate) fn fetch_usage(store: &AccountStore, id: &str) -> Result<CreditsState, PlatformError> {
    let (_, secret) = store.read_account(id)?;
    let Secret::OAuth(mut credentials) = secret else {
        return Ok(CreditsState::Unavailable(
            "API Key 账户的用量以服务商控制台为准。".into(),
        ));
    };
    if expires_soon_ms(&credentials, now_ms_value()) {
        match renew(store, id, &credentials) {
            Ok(updated) => credentials = updated,
            Err(_) => return Ok(CreditsState::NeedsLogin),
        }
    }
    let mut result = query_usage_raw(&credentials);
    if matches!(result, Err(FetchError::Unauthorized)) {
        match renew(store, id, &credentials) {
            Ok(updated) => {
                credentials = updated;
                result = query_usage_raw(&credentials);
            }
            Err(_) => return Ok(CreditsState::NeedsLogin),
        }
    }
    Ok(match result {
        Ok(mut lines) => {
            let exhausted = lines.first().is_some_and(|line| line.starts_with('\u{1}'));
            if exhausted {
                lines.remove(0);
            }
            if let Some(plan) = credentials
                .get("subscriptionType")
                .and_then(Value::as_str)
                .filter(|plan| !plan.trim().is_empty())
            {
                lines.push(format!("计划类型：{}", plan.trim()));
            }
            let now = SystemTime::now();
            CreditsState::Usage(Usage {
                lines,
                observed_at: now,
                valid_until: now + Duration::from_secs(300),
                exhausted,
            })
        }
        Err(FetchError::Unauthorized) => CreditsState::NeedsLogin,
        Err(_) => CreditsState::Unavailable("额度接口暂时不可用，请稍后重试。".into()),
    })
}

/// 保存 API Key 账户前验证 `{base_url}/v1/models` 可达且认证通过。
pub(crate) fn test_api_connection(base_url: &str, api_key: &str) -> Result<(), PlatformError> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty()
        || !base.is_ascii()
        || !base.starts_with("https://")
        || base
            .chars()
            .any(|c| c.is_control() || c == ' ' || matches!(c, '#' | '?'))
    {
        return Err(PlatformError::Message(
            "Claude API Base URL 需要是 https:// 开头的地址。".into(),
        ));
    }
    let url = format!("{base}/v1/models");
    let response = http::request(
        "GET",
        &url,
        &[
            ("x-api-key", api_key),
            ("anthropic-version", "2023-06-01"),
            ("Accept", "application/json"),
        ],
        None,
        Duration::from_secs(15),
    )
    .map_err(|_| PlatformError::Message("无法连接 Claude API，请检查 Base URL 与网络。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(format!(
            "Claude API 验证失败（HTTP {}）。",
            response.status
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_windows_and_marks_exhaustion() {
        let value = json!({
            "five_hour": {"utilization": 12.4, "resets_at": "2026-12-18T10:00:00Z"},
            "seven_day": {"utilization": 100.0, "resets_at": "2026-12-20T00:00:00Z"}
        });
        let lines = parse_usage_windows(&value).unwrap();
        assert!(lines[0].starts_with('\u{1}'));
        assert!(lines[1].contains("已用 12%"));
        assert!(lines[2].contains("已用 100%"));
        let result = parse_usage_windows(&json!({})).unwrap_err();
        assert_eq!(result, FetchError::Format);
    }

    #[test]
    fn rejects_non_https_api_base_urls() {
        assert!(test_api_connection("http://localhost:8080", "k").is_err());
        assert!(test_api_connection("https://example.com/a b", "k").is_err());
    }
}
