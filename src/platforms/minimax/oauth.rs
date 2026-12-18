//! MiniMax 官方 OAuth：设备码授权（RFC 8628 + S256 PKCE）与刷新令牌。
//! 设备码登录得到独立 loginEpoch 的凭据链，只写入栖木账号库，不改动桌面当前登录。
//! 令牌与 device_code / verifier 不实现 Debug，不进入日志或界面状态。

use super::{
    Edition, PlatformError,
    auth::{self, Grant},
    desktop_store::DesktopStore,
};
use crate::core::{crypto, model::Account};
use serde_json::Value;
use std::{path::Path, time::Duration};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub(super) struct DeviceStart {
    pub(crate) user_code: String,
    pub(crate) verification_url: String,
    pub(crate) expires_in: u64,
    pub(crate) interval: u64,
    pub(super) device_code: String,
    pub(super) verifier: String,
}

pub(super) enum PollOutcome {
    Pending,
    SlowDown,
    Ready(Grant),
    Expired,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RefreshError {
    /// 刷新令牌已失效（轮换、撤销或过期），需要重新登录。
    Invalid,
    /// 网络或服务端临时错误，可稍后重试。
    Retry,
}

fn post_form(
    edition: Edition,
    path: &str,
    fields: &[(&str, &str)],
) -> Result<(u16, Option<Value>), PlatformError> {
    let url = format!("{}{path}", auth::account_origin(edition));
    let body = auth::form_body(fields);
    auth::http_json(
        "POST",
        &url,
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
            ("User-Agent", auth::USER_AGENT),
        ],
        Some(body.as_bytes()),
        Duration::from_secs(10),
    )
    .map_err(|_| PlatformError::Message("连接 MiniMax 授权服务失败，请检查网络后重试。".into()))
}

fn trusted_authorization_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.to_ascii_lowercase();
    (host == "account.minimax.cn" || host == "account.minimax.io")
        && !rest.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn positive_u64(body: &Value, key: &str) -> Option<u64> {
    body.get(key).and_then(Value::as_u64).filter(|v| *v > 0)
}

/// 申请设备码：返回用户码与官方授权页地址。
pub(super) fn device_start(edition: Edition) -> Result<DeviceStart, PlatformError> {
    let verifier =
        crypto::base64url_encode(&crypto::random_bytes(32).map_err(|_| PlatformError::System)?);
    let challenge = auth::sha256_challenge(&verifier)?;
    let fields = [
        ("client_id", auth::CLIENT_ID),
        ("scope", auth::SCOPE),
        ("audience", auth::AUDIENCE),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ];
    let (status, body) = post_form(edition, "/oauth2/device/code", &fields)?;
    if status != 200 {
        return Err(PlatformError::Message(format!(
            "申请登录码失败（HTTP {status}），请稍后重试。"
        )));
    }
    let body = body.ok_or_else(|| PlatformError::Message("授权服务返回格式异常。".into()))?;
    let Some(device_code) = body
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Err(PlatformError::Message(
            "授权服务没有返回设备码，请稍后重试。".into(),
        ));
    };
    let user_code = body
        .get("user_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .map(str::to_owned)
        .ok_or_else(|| PlatformError::Message("授权服务没有返回用户码，请稍后重试。".into()))?;
    let complete = body
        .get("verification_uri_complete")
        .and_then(Value::as_str)
        .filter(|url| trusted_authorization_url(url))
        .map(str::to_owned);
    let verification_url =
        complete.unwrap_or_else(|| format!("{}/oauth-authorize", auth::account_origin(edition)));
    let expires_in = positive_u64(&body, "expires_in")
        .unwrap_or(300)
        .clamp(60, 900);
    let interval = positive_u64(&body, "interval").unwrap_or(3).clamp(2, 30);
    Ok(DeviceStart {
        user_code,
        verification_url,
        expires_in,
        interval,
        device_code: device_code.to_owned(),
        verifier,
    })
}

/// 单次轮询设备码；授权成功返回新的令牌链。
pub(super) fn device_poll(
    edition: Edition,
    device_code: &str,
    verifier: &str,
) -> Result<PollOutcome, PlatformError> {
    let fields = [
        ("grant_type", DEVICE_GRANT),
        ("device_code", device_code),
        ("client_id", auth::CLIENT_ID),
        ("code_verifier", verifier),
    ];
    let (status, body) = post_form(edition, "/oauth2/token", &fields)?;
    let error = body
        .as_ref()
        .and_then(|b| b.get("error"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    match error {
        "authorization_pending" => return Ok(PollOutcome::Pending),
        "slow_down" => return Ok(PollOutcome::SlowDown),
        "access_denied" => return Ok(PollOutcome::Denied),
        "expired_token" => return Ok(PollOutcome::Expired),
        _ => {}
    }
    if status == 200
        && let Some(grant) = grant_from(body.as_ref())
    {
        return Ok(PollOutcome::Ready(grant));
    }
    if status == 400 || status == 401 {
        return Ok(PollOutcome::Denied);
    }
    Err(PlatformError::Message(
        "授权服务暂时不可用，请稍后重试。".into(),
    ))
}

fn grant_from(body: Option<&Value>) -> Option<Grant> {
    let body = body?;
    let access = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let refresh = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_owned();
    let expires_in = positive_u64(body, "expires_in")
        .unwrap_or(3600)
        .clamp(60, 86_400);
    Some(Grant {
        access,
        refresh,
        expires_in,
    })
}

/// 用 refresh token 换新令牌。刷新令牌一次性轮换，成功后必须立即写回。
pub(super) fn refresh_token(edition: Edition, refresh_token: &str) -> Result<Grant, RefreshError> {
    if refresh_token.is_empty() {
        return Err(RefreshError::Invalid);
    }
    let fields = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", auth::CLIENT_ID),
        ("scope", auth::SCOPE),
        ("audience", auth::AUDIENCE),
    ];
    let (status, body) =
        post_form(edition, "/oauth2/token", &fields).map_err(|_| RefreshError::Retry)?;
    let error = body
        .as_ref()
        .and_then(|b| b.get("error"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if status == 400 || status == 401 || error == "invalid_grant" {
        return Err(RefreshError::Invalid);
    }
    if status != 200 {
        return Err(RefreshError::Retry);
    }
    let mut grant = grant_from(body.as_ref()).ok_or(RefreshError::Retry)?;
    if grant.refresh.is_empty() {
        grant.refresh = refresh_token.to_owned();
    }
    Ok(grant)
}

/// 完成设备码登录：写入新快照与清单，不修改当前桌面登录文件。
pub(super) fn complete_device_login(
    home: &Path,
    edition: Edition,
    grant: &Grant,
) -> Result<Account, PlatformError> {
    let profile = auth::fetch_profile(edition, &grant.access);
    DesktopStore::new(home, edition).add_from_grant(grant, profile.as_ref())
}
