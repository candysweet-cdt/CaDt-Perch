//! Codex 账号的网络能力：额度查询、重置卡、预热、令牌刷新与 OAuth（手动回调粘贴）。
//! 所有请求只发往 chatgpt.com / auth.openai.com；错误文本不包含令牌、响应正文或请求头。

use super::{
    PlatformError,
    account_store::AccountStore,
    auth_json::{self, Identity},
    install,
};
use crate::core::{
    clock,
    crypto::{self, base64url_encode},
    http::{self, form_encode},
    model::{Account, CreditsState, ResetCredit, Usage},
    platform::OAuthPrompt,
};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const SCOPE: &str = "openid profile email offline_access api.connectors.read api.connectors.invoke";
const AUTH_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const REDIRECT: &str = "http://localhost:1455/auth/callback";
const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const RESET_URL: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const CONSUME_URL: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume";
const RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const WARMUP_MODEL: &str = "gpt-5.6-sol";
const USER_AGENT: &str = "codex_cli_rs";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Window {
    pub used_percent: f64,
    pub window_seconds: u64,
    pub reset_at: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UsageSummary {
    pub windows: Vec<Window>,
    pub five_hour: Option<Window>,
    pub week: Option<Window>,
    pub plan_type: String,
    pub credit_line: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchError {
    Unauthorized,
    Transport,
    Status(u16),
    Format,
}

fn headers_for(auth: &Value, extra: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let mut headers = vec![(
        "Authorization",
        format!("Bearer {}", auth_json::access_token(auth)),
    )];
    let account = auth_json::account_id(auth);
    if !account.is_empty() {
        headers.push(("ChatGPT-Account-Id", account.to_owned()));
    }
    headers.extend(extra.iter().cloned());
    headers
}

fn json_headers(auth: &Value) -> Vec<(&'static str, String)> {
    headers_for(auth, &[("Accept", "application/json".to_owned())])
}

fn request(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<&[u8]>,
) -> Result<http::Response, FetchError> {
    let pairs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    match http::request(method, url, &pairs, body, TIMEOUT) {
        Ok(response) => Ok(response),
        Err(_) => Err(FetchError::Transport),
    }
}

fn same_identity(left: &Identity, right: &Identity) -> bool {
    (!left.account_id.is_empty() && left.account_id.eq_ignore_ascii_case(&right.account_id))
        || (!left.email.is_empty() && left.email.eq_ignore_ascii_case(&right.email))
}

/// 用 refresh_token 刷新并立即写回快照；本机当前登录正是该账号时一并写回。
pub(crate) fn refresh(
    store: &AccountStore,
    id: &str,
    auth: &mut Value,
) -> Result<(), PlatformError> {
    let refresh_token = auth_json::refresh_token(auth).to_owned();
    if refresh_token.is_empty() {
        return Err(PlatformError::Message(
            "账号缺少刷新令牌，请重新登录该账号。".into(),
        ));
    }
    let body = form_encode(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh_token),
        ("client_id", CLIENT_ID),
    ]);
    let response = http::request(
        "POST",
        TOKEN_URL,
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ],
        Some(body.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("刷新登录态失败，请检查网络后重试。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "刷新登录态被拒绝，请重新登录该账号。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("刷新登录态响应异常。".into()))?;
    auth_json::apply_refresh(auth, &value)?;
    store.update_auth(id, auth)?;
    let identity = auth_json::identity(auth);
    if let Ok(Some((_, live))) = store.live_auth()
        && same_identity(&live, &identity)
    {
        let _ = store.write_live(auth);
    }
    Ok(())
}

fn fresh_auth(store: &AccountStore, id: &str) -> Result<Value, PlatformError> {
    let (_, identity, mut auth) = store.read_account(id)?;
    let soon = identity
        .exp
        .is_some_and(|exp| exp <= clock::unix_secs(SystemTime::now()).saturating_add(60));
    if soon {
        refresh(store, id, &mut auth)?;
    }
    Ok(auth)
}

fn parse_window(value: &Value) -> Option<Window> {
    let used = value.get("used_percent").and_then(Value::as_f64)?;
    Some(Window {
        used_percent: used.clamp(0.0, 100.0),
        window_seconds: value
            .get("limit_window_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reset_at: value.get("reset_at").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn collect_windows(rate_limit: &Value, into: &mut Vec<Window>) {
    for key in ["primary_window", "secondary_window"] {
        if let Some(window) = rate_limit.get(key).and_then(parse_window) {
            into.push(window);
        }
    }
}

fn parse_usage(value: &Value) -> Result<UsageSummary, FetchError> {
    let mut windows = Vec::new();
    if let Some(rate_limit) = value.get("rate_limit") {
        collect_windows(rate_limit, &mut windows);
    }
    if let Some(extra) = value
        .get("additional_rate_limits")
        .and_then(Value::as_array)
    {
        for item in extra {
            if let Some(rate_limit) = item.get("rate_limit") {
                collect_windows(rate_limit, &mut windows);
            }
        }
    }
    let plan_type = value
        .get("plan_type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let credit_line = value.get("credits").and_then(|credits| {
        if credits.get("unlimited").and_then(Value::as_bool) == Some(true) {
            Some("额度：不限量".to_owned())
        } else if credits.get("has_credits").and_then(Value::as_bool) == Some(true) {
            credits
                .get("balance")
                .and_then(|b| {
                    b.as_str()
                        .map(str::to_owned)
                        .or_else(|| b.as_f64().map(|n| format!("{n:.2}")))
                })
                .map(|balance| format!("额度余额：{balance}"))
        } else {
            None
        }
    });
    if windows.is_empty() && credit_line.is_none() && plan_type.is_empty() {
        return Err(FetchError::Format);
    }
    let closest = |target: u64| -> Option<Window> {
        windows
            .iter()
            .copied()
            .filter(|w| w.window_seconds > 0)
            .min_by_key(|w| w.window_seconds.abs_diff(target))
    };
    Ok(UsageSummary {
        five_hour: closest(18_000),
        week: closest(604_800),
        windows,
        plan_type,
        credit_line,
    })
}

fn query_usage_raw(auth: &Value) -> Result<UsageSummary, FetchError> {
    let headers = json_headers(auth);
    let response = request("GET", USAGE_URL, &headers, None)?;
    match response.status {
        200..=299 => {
            let value: Value =
                serde_json::from_slice(&response.body).map_err(|_| FetchError::Format)?;
            parse_usage(&value)
        }
        401 | 403 => Err(FetchError::Unauthorized),
        status => Err(FetchError::Status(status)),
    }
}

fn window_label(seconds: u64) -> String {
    match seconds {
        0 => "用量窗口".into(),
        18_000 => "5 小时窗口".into(),
        604_800 => "一周窗口".into(),
        s if s % 86_400 == 0 => format!("{} 天窗口", s / 86_400),
        s if s % 3600 == 0 => format!("{} 小时窗口", s / 3600),
        s => format!("{} 分钟窗口", s.div_ceil(60)),
    }
}

fn plan_label(plan: &str) -> String {
    match plan.to_ascii_lowercase().as_str() {
        "free" => "Free".into(),
        "plus" => "Plus".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "enterprise" => "Enterprise".into(),
        "edu" => "Edu".into(),
        other if !other.is_empty() => plan.to_owned(),
        _ => String::new(),
    }
}

fn summary_lines(summary: &UsageSummary, now: SystemTime) -> Vec<String> {
    let now_secs = clock::unix_secs(now);
    let mut lines = Vec::new();
    for window in &summary.windows {
        let label = window_label(window.window_seconds);
        if window.reset_at > 0 && window.reset_at <= now_secs {
            lines.push(format!("{label}：已重置，刷新后更新"));
            continue;
        }
        let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
        let reset = clock::from_unix_secs(window.reset_at)
            .and_then(clock::local_datetime)
            .map(|time| format!(" · {time} 重置"))
            .unwrap_or_default();
        lines.push(format!("{label}：剩余 {remaining:.0}%{reset}"));
    }
    if let Some(credit) = &summary.credit_line {
        lines.push(credit.clone());
    }
    let plan = plan_label(&summary.plan_type);
    if !plan.is_empty() {
        lines.push(format!("计划类型：{plan}"));
    }
    lines
}

fn credits_from_summary(summary: UsageSummary, now: SystemTime) -> CreditsState {
    let now_secs = clock::unix_secs(now);
    let exhausted = summary
        .windows
        .iter()
        .any(|w| w.used_percent >= 99.999 && (w.reset_at == 0 || w.reset_at > now_secs));
    let lines = summary_lines(&summary, now);
    if lines.is_empty() {
        return CreditsState::Unavailable("额度响应没有可显示的窗口。".into());
    }
    CreditsState::Usage(Usage {
        lines,
        observed_at: now,
        valid_until: now + Duration::from_secs(300),
        exhausted,
    })
}

/// 查询一个桌面账号的额度；401 时尝试刷新令牌一次后返回 NeedsLogin。
pub(crate) fn refresh_credits(
    store: &AccountStore,
    id: &str,
) -> Result<CreditsState, PlatformError> {
    let (_, identity, mut auth) = store.read_account(id)?;
    let soon = identity
        .exp
        .is_some_and(|exp| exp <= clock::unix_secs(SystemTime::now()).saturating_add(60));
    if soon && refresh(store, id, &mut auth).is_err() {
        return Ok(CreditsState::Unavailable(
            "登录令牌已过期，刷新失败；请重新登录该账号。".into(),
        ));
    }
    let mut result = query_usage_raw(&auth);
    if matches!(result, Err(FetchError::Unauthorized)) {
        if refresh(store, id, &mut auth).is_err() {
            return Ok(CreditsState::NeedsLogin);
        }
        result = query_usage_raw(&auth);
    }
    Ok(match result {
        Ok(summary) => credits_from_summary(summary, SystemTime::now()),
        Err(FetchError::Unauthorized) => CreditsState::NeedsLogin,
        Err(_) => CreditsState::Unavailable("额度接口暂时不可用，请稍后重试。".into()),
    })
}

fn normalize_epoch(value: u64) -> Option<SystemTime> {
    let secs = if value > 1_000_000_000_000 {
        value / 1000
    } else {
        value
    };
    clock::from_unix_secs(secs)
}

fn parse_expiry(value: Option<&Value>) -> Option<SystemTime> {
    match value? {
        Value::Number(number) => number.as_u64().and_then(normalize_epoch),
        Value::String(text) => text
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(normalize_epoch)
            .or_else(|| clock::parse_rfc3339(text.trim())),
        _ => None,
    }
}

fn parse_reset_list(value: &Value) -> Result<Vec<ResetCredit>, FetchError> {
    let Some(credits) = value
        .get("credits")
        .or_else(|| {
            value
                .get("rate_limit_reset_credits")
                .and_then(|v| v.get("credits"))
        })
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };
    Ok(credits
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?.trim().to_owned();
            if id.is_empty() {
                return None;
            }
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let expires_at = [
                "expires_at",
                "expiresAt",
                "expiration",
                "expire_at",
                "expireAt",
            ]
            .iter()
            .find_map(|key| parse_expiry(item.get(*key)));
            Some(ResetCredit {
                id,
                available: status.eq_ignore_ascii_case("available"),
                expires_at,
            })
        })
        .collect())
}

fn query_reset_list_raw(auth: &Value) -> Result<Vec<ResetCredit>, FetchError> {
    let headers = json_headers(auth);
    let response = request("GET", RESET_URL, &headers, None)?;
    match response.status {
        200..=299 => {
            let value: Value =
                serde_json::from_slice(&response.body).map_err(|_| FetchError::Format)?;
            parse_reset_list(&value)
        }
        401 | 403 => Err(FetchError::Unauthorized),
        status => Err(FetchError::Status(status)),
    }
}

pub(crate) fn list_reset_credits(
    store: &AccountStore,
    id: &str,
) -> Result<Vec<ResetCredit>, PlatformError> {
    let mut auth = fresh_auth(store, id)?;
    let mut result = query_reset_list_raw(&auth);
    if matches!(result, Err(FetchError::Unauthorized)) {
        refresh(store, id, &mut auth)?;
        result = query_reset_list_raw(&auth);
    }
    result.map_err(|error| match error {
        FetchError::Unauthorized => PlatformError::Message("登录已失效，请重新登录该账号。".into()),
        _ => PlatformError::Message("重置卡列表暂时不可用，请稍后重试。".into()),
    })
}

fn result_code(value: &Value) -> Option<String> {
    let candidates = [
        value.get("code"),
        value.get("result"),
        value.get("status"),
        value.get("data").and_then(|d| d.get("code")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|item| item.as_str().map(|s| s.trim().to_ascii_lowercase()))
}

pub(crate) fn consume_reset_credit(
    store: &AccountStore,
    id: &str,
    credit_id: &str,
) -> Result<String, PlatformError> {
    let credit_id = credit_id.trim();
    if credit_id.is_empty() {
        return Err(PlatformError::Message("没有指定重置卡。".into()));
    }
    let mut auth = fresh_auth(store, id)?;
    let mut credits = query_reset_list_raw(&auth);
    if matches!(credits, Err(FetchError::Unauthorized)) {
        refresh(store, id, &mut auth)?;
        credits = query_reset_list_raw(&auth);
    }
    let credits = credits.map_err(|_| {
        PlatformError::Message("提交前无法核对重置卡状态，未消费；请稍后重试。".into())
    })?;
    let Some(card) = credits
        .iter()
        .find(|card| card.id == credit_id && card.available)
    else {
        return Err(PlatformError::Message(
            "这张重置卡已不可用，请刷新列表。".into(),
        ));
    };
    if card.expires_at.is_some_and(|at| at <= SystemTime::now()) {
        return Err(PlatformError::Message("这张重置卡已过期。".into()));
    }
    let request_id = store.reset_request_id(id, credit_id)?;
    let body = json!({"credit_id": credit_id, "redeem_request_id": request_id}).to_string();
    let headers = headers_for(
        &auth,
        &[
            ("Accept", "application/json".to_owned()),
            ("Content-Type", "application/json".to_owned()),
        ],
    );
    let response = match request("POST", CONSUME_URL, &headers, Some(body.as_bytes())) {
        Ok(response) => response,
        Err(_) => {
            return Err(PlatformError::Message(
                "重置卡消费结果未知，请刷新用量确认；不会自动重试。".into(),
            ));
        }
    };
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "重置卡请求没有成功，请刷新用量确认是否生效。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    let code = result_code(&value).unwrap_or_default();
    match code.as_str() {
        "reset" => Ok("已使用重置卡，额度窗口已重置；请刷新用量查看新时间。".into()),
        "already_redeemed" => Ok("这张重置卡此前已兑换；额度以刷新后的窗口为准。".into()),
        "no_credit" => Ok("这张重置卡未消耗额度。".into()),
        "nothing_to_reset" => {
            store.clear_reset_request_id(id, credit_id);
            Ok("当前没有需要重置的窗口，未消耗重置卡。".into())
        }
        _ => Err(PlatformError::Message(
            "重置卡结果未知，请刷新用量确认是否生效。".into(),
        )),
    }
}

fn warmup_completed(text: &str) -> bool {
    (text.contains("response.completed") || text.contains("response.done"))
        && (text.contains("\"status\":\"completed\"") || text.contains("\"status\": \"completed\""))
        && !text.contains("response.failed")
}

/// 手动预热：先核对窗口状态，再发送固定最小请求；可能真实消耗额度。
pub(crate) fn warmup(store: &AccountStore, id: &str) -> Result<String, PlatformError> {
    let mut auth = fresh_auth(store, id)?;
    let mut usage = query_usage_raw(&auth);
    if matches!(usage, Err(FetchError::Unauthorized)) {
        refresh(store, id, &mut auth)?;
        usage = query_usage_raw(&auth);
    }
    let summary = usage
        .map_err(|_| PlatformError::Message("无法确认当前额度窗口，未发送预热请求。".into()))?;
    let now_secs = clock::unix_secs(SystemTime::now());
    if let Some(window) = summary.five_hour
        && window.reset_at > now_secs
        && window.used_percent > 0.0
    {
        return Ok("5 小时窗口已在使用中，无需预热。".into());
    }
    if let Some(week) = summary.week
        && week.used_percent >= 100.0
        && (week.reset_at == 0 || week.reset_at > now_secs)
    {
        return Ok("本周额度已用尽，未发送预热请求。".into());
    }
    let session = secret_session()?;
    let body = json!({
        "model": WARMUP_MODEL,
        "input": "hello",
        "stream": true,
        "store": false,
        "reasoning": {"effort": "none", "summary": "auto"},
        "text": {"verbosity": "low"},
        "service_tier": "default",
    })
    .to_string();
    let version = install::VERSION;
    let headers = headers_for(
        &auth,
        &[
            ("Accept", "text/event-stream".to_owned()),
            ("Content-Type", "application/json".to_owned()),
            ("User-Agent", format!("{USER_AGENT}/{version}")),
            ("Originator", USER_AGENT.to_owned()),
            ("Version", version.to_owned()),
            ("session-id", session),
            ("x-openai-internal-codex-responses-lite", "true".to_owned()),
        ],
    );
    let outcome = http::request(
        "POST",
        RESPONSES_URL,
        &headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect::<Vec<_>>(),
        Some(body.as_bytes()),
        Duration::from_secs(90),
    );
    let succeeded = match outcome {
        Ok(response) if (200..300).contains(&response.status) => {
            warmup_completed(&String::from_utf8_lossy(&response.body))
        }
        _ => false,
    };
    store.record_warmup(id, succeeded);
    if succeeded {
        Ok("已发送预热请求，5 小时窗口已开始计时。".into())
    } else {
        Err(PlatformError::Message(
            "预热请求未确认完成，请稍后查看额度。".into(),
        ))
    }
}

fn secret_session() -> Result<String, PlatformError> {
    let hex = secret_hex(16)?;
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

#[derive(Clone, Debug)]
pub(crate) struct PendingOAuth {
    verifier: String,
    state: String,
}

pub(crate) fn oauth_start() -> Result<(OAuthPrompt, PendingOAuth), PlatformError> {
    let verifier = secret_hex(32)?;
    let state = secret_hex(16)?;
    let challenge =
        base64url_encode(&crypto::sha256(verifier.as_bytes()).map_err(|_| PlatformError::System)?);
    let url = format!(
        "{AUTH_URL}?response_type=code&client_id={CLIENT_ID}&redirect_uri={}&scope={}&state={state}&code_challenge={challenge}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=codex_vscode",
        http::percent_encode(REDIRECT),
        http::percent_encode(SCOPE),
    );
    Ok((OAuthPrompt { url }, PendingOAuth { verifier, state }))
}

fn secret_hex(bytes: usize) -> Result<String, PlatformError> {
    crate::core::secret::random_hex(bytes).map_err(PlatformError::from)
}

fn extract_code_state(input: &str) -> (Option<String>, Option<String>) {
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

pub(crate) fn oauth_complete(
    store: &AccountStore,
    pending: PendingOAuth,
    input: &str,
) -> Result<Account, PlatformError> {
    let (code, state) = extract_code_state(input);
    if let Some(state) = state
        && state != pending.state
    {
        return Err(PlatformError::Message(
            "授权状态不匹配，请重新开始添加账号。".into(),
        ));
    }
    let code = code.ok_or_else(|| PlatformError::Message("没有找到授权码。".into()))?;
    let body = form_encode(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", REDIRECT),
        ("client_id", CLIENT_ID),
        ("code_verifier", &pending.verifier),
    ]);
    let response = http::request(
        "POST",
        TOKEN_URL,
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ],
        Some(body.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("换取登录令牌失败，请检查网络后重试。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "授权未通过，请重新开始添加账号。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("授权响应异常，请重新授权。".into()))?;
    let access = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PlatformError::Message("授权响应缺少访问令牌。".into()))?;
    let refresh = value
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PlatformError::Message("授权响应缺少刷新令牌，请重新授权。".into()))?;
    let id_token = value.get("id_token").and_then(Value::as_str).unwrap_or("");
    let auth = auth_json::normalize(&json!({
        "tokens": {
            "access_token": access,
            "id_token": id_token,
            "refresh_token": refresh,
        }
    }))?;
    let identity = auth_json::identity(&auth);
    let mut auth = auth;
    if !identity.account_id.is_empty() {
        auth["tokens"]["account_id"] = json!(identity.account_id);
    }
    let account = store.upsert_auth(&auth, None)?;
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_usage_windows_and_marks_exhaustion_and_lines() {
        let value = json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {"used_percent": 25.0, "limit_window_seconds": 18000, "reset_at": 4_000_000_000u64},
                "secondary_window": {"used_percent": 100.0, "limit_window_seconds": 604800, "reset_at": 4_000_000_000u64}
            },
            "credits": {"has_credits": true, "unlimited": false, "balance": "12.50"}
        });
        let summary = parse_usage(&value).unwrap();
        assert_eq!(summary.five_hour.unwrap().used_percent, 25.0);
        assert_eq!(summary.week.unwrap().used_percent, 100.0);
        let credits = credits_from_summary(summary, SystemTime::now());
        let CreditsState::Usage(usage) = credits else {
            panic!("expected usage");
        };
        assert!(usage.exhausted);
        assert!(
            usage
                .lines
                .iter()
                .any(|l| l.contains("5 小时窗口") && l.contains("剩余 75%"))
        );
        assert!(usage.lines.iter().any(|l| l.contains("计划类型：Plus")));
        assert!(usage.lines.iter().any(|l| l.contains("额度余额：12.50")));
        assert!(parse_usage(&json!({})).is_err());
    }

    #[test]
    fn parses_reset_credit_lists_and_expiry_formats() {
        let value = json!({
            "credits": [
                {"id": "c1", "status": "available", "expires_at": 4_000_000_000u64},
                {"id": "c2", "status": "redeemed", "expiresAt": "2096-01-01T00:00:00Z"},
                {"status": "available"}
            ]
        });
        let cards = parse_reset_list(&value).unwrap();
        assert_eq!(cards.len(), 2);
        assert!(cards[0].available && cards[0].expires_at.is_some());
        assert!(!cards[1].available);
        assert_eq!(
            clock::parse_rfc3339("2096-01-01T00:00:00Z").map(clock::unix_secs),
            Some(3_976_214_400)
        );
        assert!(normalize_epoch(4_000_000_000_000).is_some());
        assert_eq!(
            result_code(&json!({"data": {"code": "nothing_to_reset"}})).as_deref(),
            Some("nothing_to_reset")
        );
    }

    #[test]
    fn extracts_oauth_code_and_checks_warmup_completion_markers() {
        let (code, state) =
            extract_code_state("http://localhost:1455/auth/callback?code=abc%2Fdef&state=xyz");
        assert_eq!(code.as_deref(), Some("abc/def"));
        assert_eq!(state.as_deref(), Some("xyz"));
        assert_eq!(
            extract_code_state("rawcode#st"),
            (Some("rawcode".into()), Some("st".into()))
        );
        assert!(warmup_completed(
            "event: response.completed\ndata: {\"status\":\"completed\"}"
        ));
        assert!(warmup_completed(
            "event: response.done\n{\"status\": \"completed\"}"
        ));
        assert!(!warmup_completed(
            "event: response.completed\n{\"status\":\"failed\"}"
        ));
        assert!(!warmup_completed(
            "event: response.failed {\"status\":\"completed\"}"
        ));
        assert!(!warmup_completed(""));
    }
}
