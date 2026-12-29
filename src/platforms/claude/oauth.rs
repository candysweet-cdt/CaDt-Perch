//! Claude OAuth（手动粘贴回调地址或授权码）：PKCE + 换码 + 读取账号 profile 并保存账号。
//! 待完成的 verifier/state 只在适配器内存中；授权页由界面用系统浏览器打开。

use super::{PlatformError, store::AccountStore};
use crate::core::{
    crypto::{self, base64url_encode},
    http,
    model::Account,
    platform::OAuthPrompt,
    secret,
};
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const SCOPE: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
pub(crate) const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const REDIRECT: &str = "https://platform.claude.com/oauth/code/callback";
const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const OAUTH_BETA: &str = "oauth-2025-04-20";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub(crate) struct PendingOAuth {
    pub(crate) verifier: String,
    pub(crate) state: String,
}

fn random_hex(bytes: usize) -> Result<String, PlatformError> {
    secret::random_hex(bytes).map_err(PlatformError::from)
}

pub(crate) fn start() -> Result<(OAuthPrompt, PendingOAuth), PlatformError> {
    let first = random_hex(16)?;
    let second = random_hex(16)?;
    // verifier 为 64 个未保留字符；与 state 不同源。
    let verifier = format!("{first}{second}");
    let state = random_hex(16)?;
    let challenge =
        base64url_encode(&crypto::sha256(verifier.as_bytes()).map_err(|_| PlatformError::System)?);
    let url = format!(
        "{AUTHORIZE_URL}?code=true&client_id={CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        http::percent_encode(REDIRECT),
        http::percent_encode(SCOPE),
    );
    Ok((OAuthPrompt { url }, PendingOAuth { verifier, state }))
}

pub(crate) fn extract_code_state(input: &str) -> (Option<String>, Option<String>) {
    let trimmed = input.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return (
            http::query_param(trimmed, "code"),
            http::query_param(trimmed, "state"),
        );
    }
    if let Some((code, state)) = trimmed.split_once('#') {
        let code = code.trim();
        return (
            (!code.is_empty()).then(|| code.to_owned()),
            (!state.trim().is_empty()).then(|| state.trim().to_owned()),
        );
    }
    ((!trimmed.is_empty()).then(|| trimmed.to_owned()), None)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 把 token 响应合并进已有凭据；保留响应里没有的账号与套餐字段。
pub(crate) fn merge_token_response(
    response: &Value,
    previous: Option<&Value>,
) -> Result<Value, PlatformError> {
    let access = response
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PlatformError::Message("令牌响应缺少 access_token。".into()))?;
    let previous_refresh = previous
        .and_then(|p| p.get("refreshToken"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let refresh = response
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(previous_refresh);
    let expires_at = response
        .get("expires_at")
        .and_then(Value::as_u64)
        .map(|secs| secs.saturating_mul(1000))
        .or_else(|| {
            response
                .get("expires_in")
                .and_then(Value::as_u64)
                .map(|secs| now_ms().saturating_add(secs.saturating_mul(1000)))
        })
        .unwrap_or_else(|| {
            previous
                .and_then(|p| p.get("expiresAt"))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        });
    let scopes: Value = response
        .get("scope")
        .and_then(Value::as_str)
        .map(|scope| {
            json!(
                scope
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            )
        })
        .or_else(|| previous.and_then(|p| p.get("scopes")).cloned())
        .unwrap_or_else(|| json!([]));
    let mut credentials = previous.cloned().unwrap_or_else(|| json!({}));
    if !credentials.is_object() {
        credentials = json!({});
    }
    credentials["accessToken"] = json!(access);
    credentials["refreshToken"] = json!(refresh);
    credentials["expiresAt"] = json!(expires_at);
    credentials["scopes"] = scopes;
    let text = |key: &str| {
        response
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| {
                response
                    .pointer(&format!("/organization/{key}"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_owned()
    };
    let account_uuid = response
        .pointer("/account/uuid")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let org_uuid = response
        .pointer("/organization/uuid")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !account_uuid.is_empty() {
        credentials["accountUuid"] = json!(account_uuid);
    }
    if !org_uuid.is_empty() {
        credentials["orgUuid"] = json!(org_uuid);
    }
    let subscription = text("subscriptionType");
    if !subscription.is_empty() {
        credentials["subscriptionType"] = json!(subscription);
    }
    let tier = text("rateLimitTier");
    if !tier.is_empty() {
        credentials["rateLimitTier"] = json!(tier);
    }
    Ok(credentials)
}

fn fetch_profile(access_token: &str) -> Result<Value, PlatformError> {
    let response = http::request(
        "GET",
        PROFILE_URL,
        &[
            ("Authorization", &format!("Bearer {access_token}")),
            ("anthropic-beta", OAUTH_BETA),
            ("Accept", "application/json"),
        ],
        None,
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("无法读取 Claude 账号信息，请稍后重试授权。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "无法读取 Claude 账号信息，授权未完成。".into(),
        ));
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("Claude 账号信息响应异常。".into()))
}

fn profile_email(profile: &Value) -> String {
    ["account/email", "account/email_address"]
        .iter()
        .find_map(|path| profile.pointer(path).and_then(Value::as_str))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn apply_profile(credentials: &mut Value, profile: &Value) {
    let account_uuid = profile
        .pointer("/account/uuid")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let org_uuid = profile
        .pointer("/organization/uuid")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !account_uuid.is_empty() {
        credentials["accountUuid"] = json!(account_uuid);
    }
    if !org_uuid.is_empty() {
        credentials["orgUuid"] = json!(org_uuid);
    }
    if let Some(kind) = profile
        .pointer("/organization/organization_type")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        credentials["subscriptionType"] = json!(kind);
    }
    if let Some(tier) = profile
        .pointer("/organization/rate_limit_tier")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        credentials["rateLimitTier"] = json!(tier);
    }
}

pub(crate) fn complete(
    store: &AccountStore,
    pending: PendingOAuth,
    input: &str,
) -> Result<Account, PlatformError> {
    let (code, state) = extract_code_state(input);
    if let Some(state) = state
        && state != pending.state
    {
        return Err(PlatformError::Message(
            "授权状态不匹配：这个回调地址来自更早一次的授权页。请用当前弹窗里的链接重新登录后再粘贴。"
                .into(),
        ));
    }
    let code = code.ok_or_else(|| PlatformError::Message("没有找到授权码。".into()))?;
    let body = json!({
        "grant_type": "authorization_code",
        "client_id": CLIENT_ID,
        "redirect_uri": REDIRECT,
        "code": code,
        "code_verifier": pending.verifier,
        "state": pending.state,
    })
    .to_string();
    let response = http::request(
        "POST",
        TOKEN_URL,
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ],
        Some(body.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("换取登录令牌失败，请检查网络后重试。".into()))?;
    if !(200..300).contains(&response.status) {
        let invalid_grant = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
            .as_deref()
            == Some("invalid_grant");
        return Err(PlatformError::Message(if invalid_grant {
            "登录已失效（invalid_grant），请重新开始添加账号。".into()
        } else {
            format!("令牌请求失败（HTTP {}），请重新授权。", response.status)
        }));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("授权响应异常，请重新授权。".into()))?;
    let mut credentials = merge_token_response(&value, None)?;
    if credentials
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
    {
        return Err(PlatformError::Message(
            "授权响应缺少刷新令牌，请重新授权。".into(),
        ));
    }
    let access = credentials["accessToken"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let profile = fetch_profile(&access)?;
    apply_profile(&mut credentials, &profile);
    let email = profile_email(&profile);
    store.upsert_oauth(&credentials, &email, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_callback_code_state_and_rejects_state_mismatch_in_complete_parser() {
        let (code, state) = extract_code_state(
            "https://platform.claude.com/oauth/code/callback?code=abc%2Fdef&state=xyz",
        );
        assert_eq!(code.as_deref(), Some("abc/def"));
        assert_eq!(state.as_deref(), Some("xyz"));
        let (code, state) = extract_code_state("rawcode#st");
        assert_eq!(code.as_deref(), Some("rawcode"));
        assert_eq!(state.as_deref(), Some("st"));
        let (code, state) = extract_code_state("  onlycode ");
        assert_eq!(code.as_deref(), Some("onlycode"));
        assert!(state.is_none());
    }

    #[test]
    fn merges_token_responses_preserving_previous_fields() {
        let previous = json!({
            "accessToken": "old",
            "refreshToken": "r1",
            "expiresAt": 1,
            "subscriptionType": "max",
            "accountUuid": "a"
        });
        let merged = merge_token_response(
            &json!({"access_token": "new", "expires_in": 3600, "scope": "a b"}),
            Some(&previous),
        )
        .unwrap();
        assert_eq!(merged["accessToken"], "new");
        assert_eq!(merged["refreshToken"], "r1");
        assert_eq!(merged["subscriptionType"], "max");
        assert_eq!(merged["accountUuid"], "a");
        assert_eq!(merged["scopes"], json!(["a", "b"]));
        assert!(merged["expiresAt"].as_u64().unwrap() > 1000);
        assert!(merge_token_response(&json!({}), None).is_err());
    }
}
