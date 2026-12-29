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
    model::{Account, CreditsState, ResetCredit, ResetProbe, Usage, UsageWindow, WeeklyReading},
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
/// 预热候选模型：只选最便宜的 Luna / Terra 档（预热只为开启 5 小时窗口，不消耗旗舰模型额度）。
/// 遇到「该模型不适用于 ChatGPT 账号」的 400 时依次换下一个。
const WARMUP_MODELS: &[&str] = &[
    "gpt-5.6-luna",
    "gpt-6-luna",
    "gpt-5.6-terra",
    "gpt-6.1-terra",
];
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

// 同一邮箱可以属于不同工作区，同一工作区也可能有多位用户。
fn same_identity(left: &Identity, right: &Identity) -> bool {
    !left.account_id.is_empty()
        && left.account_id == right.account_id
        && !left.user_id.is_empty()
        && left.user_id == right.user_id
}

// 即使两份都快过期，也应使用较新一份的刷新凭据，后续仍会检查有效期。
fn newer_login(saved: &Identity, live: &Identity) -> bool {
    same_identity(saved, live) && live.exp.is_some_and(|exp| exp > saved.exp.unwrap_or(0))
}

// 托盘运行期间客户端可能已自行续期或重新登录，账号列表却一直没有重载。
// 只借用可核对的更新登录态，读取额度时不把本机文件覆盖到账号库。
fn read_login(store: &AccountStore, id: &str) -> Result<(Identity, Value), PlatformError> {
    let (_, saved, auth) = store.read_account(id)?;
    if let Ok(Some((current, live))) = store.live_auth()
        && newer_login(&saved, &live)
        && !auth_json::refresh_token(&current).is_empty()
        && !auth_json::access_token(&current).is_empty()
    {
        return Ok((live, current));
    }
    Ok((saved, auth))
}

/// 用 refresh_token 刷新并立即写回快照；本机当前登录正是该账号时一并写回。
pub(crate) fn refresh(
    store: &AccountStore,
    id: &str,
    auth: &mut Value,
) -> Result<(), PlatformError> {
    let refresh_token = auth_json::refresh_token(auth).to_owned();
    if refresh_token.is_empty() {
        return Err(PlatformError::NotLoggedIn);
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
    .map_err(|error| match error {
        http::HttpError::Transport => PlatformError::Retry(
            crate::core::platform::RetryReason::Network,
            "刷新登录态时网络中断或超时。".into(),
        ),
        _ => PlatformError::Message("刷新登录态失败，请检查网络后重试。".into()),
    })?;
    if matches!(response.status, 400 | 401 | 403) {
        return Err(PlatformError::NotLoggedIn);
    }
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "刷新登录态失败，请检查网络后重试。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("刷新登录态响应异常。".into()))?;
    auth_json::apply_refresh(auth, &value)?;
    store.update_auth(id, auth)?;
    let identity = auth_json::identity(auth);
    if let Ok(Some((current, live))) = store.live_auth()
        && same_identity(&live, &identity)
        && auth_json::refresh_token(&current) == refresh_token
    {
        let _ = store.write_live(auth);
    }
    Ok(())
}

fn fresh_auth(store: &AccountStore, id: &str) -> Result<Value, PlatformError> {
    let (identity, mut auth) = read_login(store, id)?;
    let soon = identity
        .exp
        .is_some_and(|exp| exp <= clock::unix_secs(SystemTime::now()).saturating_add(60));
    if soon {
        refresh(store, id, &mut auth)?;
    }
    Ok(auth)
}

/// 2100-01-01 的 Unix 秒：超过它的 `reset_at` 视为异常值（按未知处理）。
const MAX_RESET_UNIX_SECS: u64 = 4_102_444_800;
/// 超过这个量级的 `reset_at` 只能是毫秒时间戳（秒级要到公元 5138 年）。
const RESET_MILLIS_THRESHOLD: u64 = 100_000_000_000;

/// 上游 `reset_at` 以秒计；若给的是毫秒则换算成秒，仍超出合理年份的值按“未知（0）”处理，
/// 避免后续换算本地时间或排期时溢出。
fn sanitize_reset_at(raw: u64) -> u64 {
    let secs = if raw > RESET_MILLIS_THRESHOLD {
        raw / 1000
    } else {
        raw
    };
    if secs <= MAX_RESET_UNIX_SECS { secs } else { 0 }
}

fn parse_window(value: &Value) -> Option<Window> {
    let used = value.get("used_percent").and_then(Value::as_f64)?;
    Some(Window {
        used_percent: used.clamp(0.0, 100.0),
        window_seconds: value
            .get("limit_window_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reset_at: sanitize_reset_at(value.get("reset_at").and_then(Value::as_u64).unwrap_or(0)),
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
    // 附加模型额度仅供展示，不能据此判断主窗口已启动。
    let main_count = windows.len();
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
        windows[..main_count]
            .iter()
            .copied()
            .filter(|w| super::window_near(w.window_seconds, target))
            .min_by_key(|w| w.window_seconds.abs_diff(target))
    };
    Ok(UsageSummary {
        five_hour: closest(super::FIVE_HOUR_WINDOW_SECS),
        week: closest(super::WEEK_WINDOW_SECS),
        windows,
        plan_type,
        credit_line,
    })
}

fn query_json(auth: &Value, url: &str) -> Result<Value, FetchError> {
    let response = request("GET", url, &json_headers(auth), None)?;
    match response.status {
        200..=299 => serde_json::from_slice(&response.body).map_err(|_| FetchError::Format),
        401 | 403 => Err(FetchError::Unauthorized),
        status => Err(FetchError::Status(status)),
    }
}

fn query_usage_raw(auth: &Value) -> Result<UsageSummary, FetchError> {
    parse_usage(&query_json(auth, USAGE_URL)?)
}

/// 瞬时失败重试前的短暂等待：覆盖一次连接重置/网关抖动，又不明显拖慢行内查询。
const TRANSIENT_RETRY_DELAY: Duration = Duration::from_millis(600);

/// 只读用量查询遇到这些错误算瞬时：连接失败/超时、上游 5xx、限流 408/429 与非 JSON 拦截页。
/// 401/403 交给调用方刷新令牌，不在这一层重试。
fn transient_failure(error: &FetchError) -> bool {
    match error {
        FetchError::Transport | FetchError::Format => true,
        FetchError::Status(status) => {
            *status == 408 || *status == 429 || (500..600).contains(status)
        }
        FetchError::Unauthorized => false,
    }
}

/// 查询用量摘要：瞬时失败自动重试一次，减少一次网络抖动在界面上留下「暂不可用」的概率；
/// 重试后仍是 401 时由调用方刷新令牌。
fn query_usage_retrying(auth: &Value) -> Result<UsageSummary, FetchError> {
    let first = query_usage_raw(auth);
    if first.as_ref().err().is_some_and(transient_failure) {
        std::thread::sleep(TRANSIENT_RETRY_DELAY);
        return query_usage_raw(auth);
    }
    first
}

/// 不复用展示用的近似窗口匹配、附加限额或百分比截断。
fn parse_week(value: &Value) -> Option<WeeklyReading> {
    let limits = value.get("rate_limit")?;
    let mut weeks = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| limits.get(key))
        .filter(|w| w["limit_window_seconds"].as_u64() == Some(super::WEEK_WINDOW_SECS));
    let week = weeks.next()?;
    if weeks.next().is_some() {
        return None;
    }
    let used = week.get("used_percent")?.as_f64()?;
    let reset = sanitize_reset_at(week.get("reset_at")?.as_u64()?);
    let plan = value.get("plan_type")?.as_str()?.trim();
    if !(0.0..=100.0).contains(&used) || reset == 0 || plan.is_empty() {
        return None;
    }
    Some(WeeklyReading {
        plan: plan.to_owned(),
        remaining: 100.0 - used,
        reset,
    })
}

fn probe_with(weekly_only: bool, get: impl Fn(&str) -> Result<Value, FetchError>) -> ResetProbe {
    let usage = get(USAGE_URL);
    let mut probe = ResetProbe {
        week: usage.as_ref().ok().and_then(parse_week),
        needs_login: matches!(usage, Err(FetchError::Unauthorized)),
        cards: None,
    };
    if !weekly_only {
        match get(RESET_URL) {
            Ok(value) => probe.cards = parse_probe_cards(&value),
            Err(FetchError::Unauthorized) => probe.needs_login = true,
            Err(_) => {}
        }
    }
    probe
}

/// 复用已有登录态维护；检测本身只查额度和卡列表，从不提交消费。
pub(crate) fn reset_probe(store: &AccountStore, id: &str, weekly_only: bool) -> ResetProbe {
    match fresh_auth(store, id) {
        Ok(auth) if !auth_json::access_token(&auth).is_empty() => {
            probe_with(weekly_only, |url| query_json(&auth, url))
        }
        Ok(_) | Err(PlatformError::NotLoggedIn) => ResetProbe {
            needs_login: true,
            ..ResetProbe::default()
        },
        Err(_) => ResetProbe::default(),
    }
}

fn window_label(seconds: u64) -> String {
    if seconds == 0 {
        "用量窗口".into()
    } else if super::window_near(seconds, super::FIVE_HOUR_WINDOW_SECS) {
        "5 小时窗口".into()
    } else if super::window_near(seconds, super::WEEK_WINDOW_SECS) {
        "一周窗口".into()
    } else if seconds.is_multiple_of(86_400) {
        format!("{} 天窗口", seconds / 86_400)
    } else if seconds.is_multiple_of(3600) {
        format!("{} 小时窗口", seconds / 3600)
    } else {
        format!("{} 分钟窗口", seconds.div_ceil(60))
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

/// 文本行与结构化窗口一起产出：每个窗口行对应一个 [`UsageWindow`]（`line` 指向该行），
/// 这样界面能在不重新查询的情况下换算重置倒计时。
fn summary_parts(summary: &UsageSummary, now: SystemTime) -> (Vec<String>, Vec<UsageWindow>) {
    let now_secs = clock::unix_secs(now);
    let mut lines = Vec::new();
    let mut windows = Vec::new();
    for window in &summary.windows {
        let label = window_label(window.window_seconds);
        windows.push(UsageWindow {
            label: label.clone(),
            line: lines.len(),
            remaining_percent: Some((100.0 - window.used_percent).clamp(0.0, 100.0)),
            seconds: (window.window_seconds > 0).then_some(window.window_seconds),
            // reset_at 为 0 表示上游没有给出重置时间。
            resets_at: (window.reset_at > 0)
                .then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(window.reset_at)),
            ..Default::default()
        });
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
    (lines, windows)
}

fn credits_from_summary(summary: UsageSummary, now: SystemTime) -> CreditsState {
    let now_secs = clock::unix_secs(now);
    let exhausted = summary
        .windows
        .iter()
        .any(|w| w.used_percent >= 99.999 && (w.reset_at == 0 || w.reset_at > now_secs));
    let (lines, windows) = summary_parts(&summary, now);
    if lines.is_empty() {
        return CreditsState::Unavailable("额度响应没有可显示的窗口。".into());
    }
    CreditsState::Usage(Usage {
        lines,
        windows,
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
    let (identity, mut auth) = read_login(store, id)?;
    let soon = identity
        .exp
        .is_some_and(|exp| exp <= clock::unix_secs(SystemTime::now()).saturating_add(60));
    if soon && refresh(store, id, &mut auth).is_err() {
        return Ok(CreditsState::Unavailable(
            "登录令牌已过期，刷新失败；请重新登录该账号。".into(),
        ));
    }
    let mut result = query_usage_retrying(&auth);
    if matches!(result, Err(FetchError::Unauthorized)) {
        if refresh(store, id, &mut auth).is_err() {
            return Ok(CreditsState::NeedsLogin);
        }
        result = query_usage_retrying(&auth);
    }
    Ok(match result {
        Ok(summary) => {
            let now = SystemTime::now();
            let record = store.warmup_record(id);
            warmup::display_credits(summary, record.as_ref(), now)
        }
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

fn card_items(value: &Value) -> Option<&Vec<Value>> {
    value
        .get("credits")
        .or_else(|| value.pointer("/rate_limit_reset_credits/credits"))?
        .as_array()
}

/// 展示列表可跳过失效条目；检测不能把残缺响应当作卡已消失。
fn parse_probe_cards(value: &Value) -> Option<Vec<ResetCredit>> {
    let items = card_items(value)?;
    const EXPIRY_KEYS: [&str; 5] = [
        "expires_at",
        "expiresAt",
        "expiration",
        "expire_at",
        "expireAt",
    ];
    for item in items {
        if EXPIRY_KEYS
            .iter()
            .filter_map(|key| item.get(*key))
            .any(|v| !v.is_null() && parse_expiry(Some(v)).is_none())
        {
            return None;
        }
        if item.get("status")?.as_str()?.trim().is_empty() {
            return None;
        }
    }
    let cards = parse_reset_list(value).ok()?;
    (cards.len() == items.len()).then_some(cards)
}

fn parse_reset_list(value: &Value) -> Result<Vec<ResetCredit>, FetchError> {
    let Some(credits) = card_items(value) else {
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
    parse_reset_list(&query_json(auth, RESET_URL)?)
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
            return Err(PlatformError::ResetUncertain(
                "重置卡消费结果未知，请刷新用量确认；不会自动重试。",
            ));
        }
    };
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::ResetUncertain(
            "重置卡请求没有成功，请刷新用量确认是否生效。",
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
        _ => Err(PlatformError::ResetUncertain(
            "重置卡结果未知，请刷新用量确认是否生效。",
        )),
    }
}

fn warmup_completed(text: &str) -> bool {
    (text.contains("response.completed") || text.contains("response.done"))
        && (text.contains("\"status\":\"completed\"") || text.contains("\"status\": \"completed\""))
        && !text.contains("response.failed")
}

mod warmup;
pub(crate) use warmup::warmup;

/// 预热请求体：`input` 必须是 Responses 列表项（字符串会被上游以 400 拒绝）。
/// 统一交给反代的 `warmup_payload` 归一：`gpt-5.6-luna` 这类 Lite 模型会被改写成
/// `additional_tools` 前置、`reasoning.context=all_turns`、`parallel_tool_calls=false`
/// 并补上 `include`，同时剔除上游不接受的显式 `service_tier: default`。
fn warmup_body(model: &str) -> Option<String> {
    crate::proxy::warmup_payload(model).ok()
}

fn warmup_headers(
    auth: &Value,
    version: &str,
    session: String,
    uses_lite: bool,
) -> Vec<(&'static str, String)> {
    let mut extra = vec![
        ("Accept", "text/event-stream".to_owned()),
        ("Content-Type", "application/json".to_owned()),
        ("User-Agent", format!("{USER_AGENT}/{version}")),
        ("Originator", USER_AGENT.to_owned()),
        ("Version", version.to_owned()),
        ("session-id", session),
    ];
    if uses_lite {
        // 该内部头必须与 convert::normalize_lite 改写后的请求体成对出现，只带一半会被上游 400 拒绝；
        // 经典 Responses 模型则不能带。
        extra.push(("x-openai-internal-codex-responses-lite", "true".to_owned()));
    }
    headers_for(auth, &extra)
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

/// 去掉复制粘贴时可能带入的空白、折行、首尾引号、零宽字符与整段百分号编码，
/// 避免它们把查询串里的 `code=` 键拆断；返回可直接解析的文本。
fn normalize_oauth_input(input: &str) -> String {
    let compact: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}'))
        .collect();
    let trimmed = compact
        .trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>' | '`'))
        .to_owned();
    let head: String = trimmed
        .chars()
        .take(14)
        .collect::<String>()
        .to_ascii_lowercase();
    let decoded = if head.starts_with("http%3a%2f%2f") || head.starts_with("https%3a%2f%2f") {
        http::percent_decode(&trimmed)
    } else {
        trimmed
    };
    // 从网页或富文本复制的地址会把 & 转义成 &amp;。
    decoded.replace("&amp;", "&")
}

/// 是否像地址而非裸授权码：带协议头，或带查询串（`?`）。裸授权码是 URL 安全字符，不含 `?`。
fn looks_like_url(text: &str) -> bool {
    let head: String = text
        .chars()
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("http://") || head.starts_with("https://") || text.contains('?')
}

fn extract_code_state(input: &str) -> (Option<String>, Option<String>) {
    let normalized = normalize_oauth_input(input);
    if looks_like_url(&normalized) {
        return (
            http::query_param(&normalized, "code").filter(|value| !value.is_empty()),
            http::query_param(&normalized, "state").filter(|value| !value.is_empty()),
        );
    }
    if let Some((code, state)) = normalized.split_once('#') {
        let code = code.trim();
        let state = state.trim();
        return (
            (!code.is_empty()).then(|| code.to_owned()),
            (!state.is_empty()).then(|| state.to_owned()),
        );
    }
    let present = !normalized.is_empty();
    (present.then_some(normalized), None)
}

/// 输入里没有授权码时给出可执行的下一步提示；不回显输入或服务端原文。
fn missing_code_message(input: &str) -> String {
    let normalized = normalize_oauth_input(input);
    if looks_like_url(&normalized) {
        if http::query_param(&normalized, "error").is_some_and(|value| !value.is_empty()) {
            return "授权没有完成（登录被取消或被拒绝），请重新开始添加账号。".into();
        }
        if normalized.contains("/oauth/authorize")
            || http::query_param(&normalized, "response_type").is_some()
        {
            return "粘贴的是授权页链接，不是登录后的回调地址；请在浏览器登录完成后，复制地址栏里以 http://localhost:1455/auth/callback 开头的完整地址。".into();
        }
    }
    "没有找到授权码。请粘贴登录完成后浏览器地址栏里的完整回调地址（包含 code=…）。".into()
}

pub(crate) fn oauth_complete(
    store: &AccountStore,
    pending: PendingOAuth,
    input: &str,
) -> Result<Account, PlatformError> {
    let (code, state) = extract_code_state(input);
    let Some(code) = code else {
        return Err(PlatformError::Message(missing_code_message(input)));
    };
    if let Some(state) = state
        && state != pending.state
    {
        return Err(PlatformError::Message(
            "授权状态不匹配：这个回调地址来自更早一次的授权页。请用当前弹窗里的链接重新登录后再粘贴。"
                .into(),
        ));
    }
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
        // 带上状态码与上游错误码（只取安全字符），方便区分网络出口被拒与授权码失效。
        let code = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|value| {
                value
                    .pointer("/error/code")
                    .and_then(Value::as_str)
                    .map(|text| {
                        text.chars()
                            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                            .take(40)
                            .collect::<String>()
                    })
                    .filter(|text| !text.is_empty())
            });
        let detail = code.map(|code| format!("，{code}")).unwrap_or_default();
        return Err(PlatformError::Message(format!(
            "授权未通过（HTTP {}{detail}），请重新开始添加账号。",
            response.status
        )));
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
    fn newer_login_requires_both_user_and_workspace_and_later_expiry() {
        let saved = Identity {
            account_id: "a".into(),
            user_id: "u".into(),
            exp: Some(500),
            ..Default::default()
        };
        let mut live = Identity {
            exp: Some(900),
            ..saved.clone()
        };
        assert!(newer_login(&saved, &live));
        assert!(!newer_login(&saved, &saved));
        assert!(!newer_login(&live, &saved));
        live.account_id = "b".into();
        assert!(!newer_login(&saved, &live));
        live.account_id = "a".into();
        live.user_id = "other".into();
        assert!(!newer_login(&saved, &live));
        live.user_id.clear();
        assert!(!newer_login(&saved, &live));
    }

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

        // reset_at 异常值（毫秒或远超合理年份）会被换算或按未知（0）处理，不会进入后续时间换算。
        assert_eq!(sanitize_reset_at(4_000_000_000), 4_000_000_000);
        assert_eq!(sanitize_reset_at(4_000_000_000_000), 4_000_000_000);
        assert_eq!(sanitize_reset_at(9_000_000_000), 0);
        assert_eq!(sanitize_reset_at(0), 0);
        let ms = parse_usage(&json!({
            "rate_limit": {
                "primary_window": {
                    "used_percent": 0.0,
                    "limit_window_seconds": 18000,
                    "reset_at": 4_000_000_000_000u64
                }
            }
        }))
        .unwrap();
        assert_eq!(ms.five_hour.unwrap().reset_at, 4_000_000_000);

        // 只有一周窗口时不能把它误认成 5 小时窗口（否则预热会按周窗口判断“在用”）。
        let week_only = parse_usage(&json!({
            "rate_limit": {
                "secondary_window": {
                    "used_percent": 10.0,
                    "limit_window_seconds": 604800,
                    "reset_at": 4_000_000_000u64
                }
            }
        }))
        .unwrap();
        assert!(week_only.five_hour.is_none());
        assert!(week_only.week.is_some());
        // 秒级取整误差内的窗口仍按 5 小时窗口识别，标签也写成「5 小时窗口」。
        let near = parse_usage(&json!({
            "rate_limit": {
                "primary_window": {
                    "used_percent": 5.0,
                    "limit_window_seconds": 18060,
                    "reset_at": 4_000_000_000u64
                }
            }
        }))
        .unwrap();
        assert!(near.five_hour.is_some());
        assert_eq!(window_label(18_060), "5 小时窗口");
    }

    fn weekly_fixture() -> Value {
        json!({
            "plan_type": "plus",
            "rate_limit": {"secondary_window": {
                "limit_window_seconds": 604800, "used_percent": 98.5, "reset_at": 2_000_000_000
            }}
        })
    }

    #[test]
    fn probe_requires_one_exact_top_level_week() {
        let mut usage = weekly_fixture();
        let week = parse_week(&usage).unwrap();
        assert_eq!(week.plan, "plus");
        assert_eq!(week.remaining, 1.5);
        assert_eq!(week.reset, 2_000_000_000);
        usage["additional_rate_limits"] = json!([weekly_fixture()]);
        assert!(parse_week(&usage).is_some());
        usage["rate_limit"]["primary_window"] = json!({"limit_window_seconds": 604800});
        assert!(parse_week(&usage).is_none());
        usage["rate_limit"]["primary_window"] = Value::Null;
        let window = &mut usage["rate_limit"]["secondary_window"];
        window["limit_window_seconds"] = json!(604799);
        assert!(parse_week(&usage).is_none());
        for (key, invalid) in [
            ("used_percent", json!(101)),
            ("used_percent", Value::Null),
            ("reset_at", json!(0)),
            ("reset_at", json!(u64::MAX)),
        ] {
            let mut usage = weekly_fixture();
            usage["rate_limit"]["secondary_window"][key] = invalid;
            assert!(parse_week(&usage).is_none());
        }
    }

    #[test]
    fn probe_distinguishes_missing_cards_from_empty_list() {
        for value in [
            json!({}),
            json!({"credits":null}),
            json!({"credits":[{"status":"available"}]}),
            json!({"credits":[{"id":"c"}]}),
        ] {
            assert!(parse_probe_cards(&value).is_none());
        }
        let empty = json!({"rate_limit_reset_credits":{"credits":[]}});
        assert_eq!(parse_probe_cards(&empty), Some(vec![]));
    }

    #[test]
    fn probe_keeps_partial_results_and_skips_cards_in_weekly_mode() {
        let probe = probe_with(false, |url| match url {
            USAGE_URL => Err(FetchError::Transport),
            RESET_URL => Ok(json!({"credits":[]})),
            _ => unreachable!(),
        });
        assert!(probe.week.is_none() && !probe.needs_login);
        assert_eq!(probe.cards, Some(vec![]));
        let probe = probe_with(false, |url| match url {
            USAGE_URL => Ok(weekly_fixture()),
            RESET_URL => Err(FetchError::Unauthorized),
            _ => unreachable!(),
        });
        assert!(probe.week.is_some() && probe.cards.is_none() && probe.needs_login);
        let probe = probe_with(true, |url| {
            assert_eq!(url, USAGE_URL);
            Ok(weekly_fixture())
        });
        assert!(probe.week.is_some() && probe.cards.is_none() && !probe.needs_login);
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
    fn transient_usage_failures_retry_once_but_auth_errors_do_not() {
        for error in [
            FetchError::Transport,
            FetchError::Format,
            FetchError::Status(408),
            FetchError::Status(429),
            FetchError::Status(500),
            FetchError::Status(503),
        ] {
            assert!(transient_failure(&error), "{error:?} 应视为瞬时错误并重试");
        }
        for error in [
            FetchError::Unauthorized,
            FetchError::Status(400),
            FetchError::Status(404),
        ] {
            assert!(!transient_failure(&error), "{error:?} 不应重试");
        }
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

    #[test]
    fn warmup_request_matches_responses_lite_protocol() {
        let model = WARMUP_MODELS[0];
        assert!(
            crate::proxy::is_lite_model(model),
            "预热首选模型属于 Responses Lite"
        );
        let body: Value = serde_json::from_str(&warmup_body(model).unwrap()).unwrap();
        assert_eq!(body["model"], model);
        assert_eq!(body["reasoning"]["effort"], "low");
        assert_eq!(body["reasoning"]["summary"], "auto");
        assert_eq!(body["reasoning"]["context"], "all_turns");
        assert_eq!(body["parallel_tool_calls"], false);
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert!(
            body.get("service_tier").is_none(),
            "上游不接受显式的 default 速度档"
        );
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["type"], "additional_tools");
        assert!(input[0]["tools"].is_array());
        assert_eq!(input[1]["type"], "message");
        assert_eq!(input[1]["content"][0]["type"], "input_text");

        let auth = json!({"tokens": {"access_token": "tok", "account_id": "acct"}});
        let lite = warmup_headers(&auth, "0.0.0-test", "sess".into(), true);
        let names: Vec<&str> = lite.iter().map(|(name, _)| *name).collect();
        assert!(names.contains(&"Authorization") && names.contains(&"ChatGPT-Account-Id"));
        assert!(names.contains(&"session-id"));
        assert!(
            lite.iter().any(
                |(name, value)| *name == "x-openai-internal-codex-responses-lite"
                    && value == "true"
            ),
            "Lite 预热请求必须带对应的内部头"
        );
        let classic = warmup_headers(&auth, "0.0.0-test", "sess".into(), false);
        assert!(
            !classic
                .iter()
                .any(|(name, _)| *name == "x-openai-internal-codex-responses-lite"),
            "经典 Responses 预热请求不能带 Responses-Lite 内部头"
        );
    }

    #[test]
    fn accepts_pasted_callback_variants_and_explains_missing_code() {
        // 用户实际回调地址（含 scope/state/iss 多个后续参数）。
        let url = "http://localhost:1455/auth/callback?code=ac.1.AAEXNImAxo1Sl1nKMrWxOvsbe-DfYmxxHcSc2pcSLCeY2VtEASsiSVJyjsfih4RnpE5IvfiQuPDMjIiwxFSe5SKsBXemGnLCy1YbVnH700JWhA5O8qFttFZN6L8&scope=openid+profile+email+offline_access+api.connectors.read+api.connectors.invoke&state=447c844ea00f90f953919597b183a860&iss=https%3A%2F%2Fauth.openai.com";
        let (code, state) = extract_code_state(url);
        assert_eq!(code.as_deref().map(str::len), Some(128));
        assert!(
            code.as_deref()
                .is_some_and(|c| c.starts_with("ac.1.AAEX") && c.ends_with("FZN6L8"))
        );
        assert_eq!(state.as_deref(), Some("447c844ea00f90f953919597b183a860"));

        // 折行/换行插在 code= 之前、首尾引号、缺省协议头、整段百分号编码、&amp; 转义。
        let wrapped = url.replace("?code=", "?\r\ncode=");
        let (code, state) = extract_code_state(&format!(" \"{wrapped}\" "));
        assert!(code.is_some() && state.is_some());
        let (code, state) =
            extract_code_state("localhost:1455/auth/callback?code=abc%2Fdef&state=xyz");
        assert_eq!(code.as_deref(), Some("abc/def"));
        assert_eq!(state.as_deref(), Some("xyz"));
        let encoded =
            "http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback%3Fcode%3Dabc%252Fdef%26state%3Dxyz";
        let (code, state) = extract_code_state(encoded);
        assert_eq!(code.as_deref(), Some("abc/def"));
        assert_eq!(state.as_deref(), Some("xyz"));
        let escaped = url.replace("&state=", "&amp;state=");
        assert_eq!(
            extract_code_state(&escaped).1.as_deref(),
            Some("447c844ea00f90f953919597b183a860")
        );
        // 空输入仍是空码而不是裸码。
        assert_eq!(extract_code_state("  \n "), (None, None));

        // 授权页链接与拒绝回调给出不同的下一步提示，且不回显输入内容。
        let authorize = "https://auth.openai.com/oauth/authorize?response_type=code&client_id=x&state=447c844ea00f90f953919597b183a860";
        let hint = missing_code_message(authorize);
        assert!(hint.contains("授权页链接") && hint.contains("auth/callback"));
        let denied = "http://localhost:1455/auth/callback?error=access_denied&state=s";
        assert!(missing_code_message(denied).contains("取消或被拒绝"));
        let bare = missing_code_message("http://localhost:1455/auth/callback?state=s");
        assert!(bare.contains("没有找到授权码") && !bare.contains("state=s"));
    }
}
