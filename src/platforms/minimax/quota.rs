//! 桌面账号的只读额度与每日签到。
//! 令牌刷新遵守一次性轮换：只有非当前账号、或当前账号且客户端未运行时才刷新；
//! 运行中的客户端自己的登录只读不刷，避免把它踢下线。

use super::{
    Edition, PlatformError,
    auth::{self, Grant, Live},
    desktop_store::DesktopStore,
    oauth::{self, RefreshError},
    paths::{local_entry, local_file, read_small},
};
use crate::core::{
    crypto,
    model::{CheckinState, ClaimOutcome, CreditsState, Usage, UsageWindow},
    secret,
};
use serde_json::Value;
use std::{
    sync::OnceLock,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const REFRESH_MARGIN_MS: u64 = 60_000;
const USAGE_VALID: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// 账户网关请求签名：md5(时间戳 + 盐 + 请求体原文)。
const SIGNIN_HEADERS_CHANNEL: &str = "desktop";
/// 签到查询参数里的客户端版本，与官方桌面端 3.1.24 实际请求一致。
const DESKTOP_VERSION: &str = "3.1.24";
const VERSION_CODE: &str = "22201";

pub(super) enum TokenOutcome {
    Ready(String),
    NeedsLogin,
    Unavailable(String),
}

fn parse_percent(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().trim_end_matches('%').trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// 一个套餐窗口的文本与结构化读数；两者按同一口径产出，避免展示与历史曲线对不上。
struct WindowPart {
    text: String,
    window: UsageWindow,
}

/// 该接口不返回重置时间，所以 `resets_at` 恒为 None；两个窗口共用 `lines` 的第一行。
fn window_parts(body: &Value) -> Option<(Vec<WindowPart>, bool)> {
    let rows = body.get("model_remains")?.as_array()?;
    let general = rows
        .iter()
        .find(|row| {
            row.get("model_name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case("general"))
        })
        .or_else(|| rows.first())?;
    let mut parts = Vec::new();
    let mut exhausted = false;
    for weekly in [false, true] {
        let prefix = if weekly {
            "current_weekly"
        } else {
            "current_interval"
        };
        let label = if weekly { "本周" } else { "5小时" };
        let seconds = if weekly { 604_800 } else { 18_000 };
        let field = |suffix: &str| parse_percent(general.get(format!("{prefix}_{suffix}")));
        let status = general
            .get(format!("{prefix}_status"))
            .and_then(Value::as_u64);
        let used = field("used_percent");
        let total = field("total_percent");
        let remaining = field("remaining_percent");
        if status == Some(3) {
            parts.push(WindowPart {
                text: format!("{label}不限"),
                window: UsageWindow {
                    label: label.into(),
                    unlimited: true,
                    seconds: Some(seconds),
                    ..Default::default()
                },
            });
            continue;
        }
        if used.is_none() && remaining.is_none() && status != Some(2) {
            continue;
        }
        let grant = total.filter(|v| *v > 0.0).unwrap_or(100.0);
        let shown = if status == Some(2) {
            0.0
        } else if let Some(used) = used {
            (grant - used).max(0.0)
        } else {
            remaining.unwrap_or(0.0).max(0.0)
        };
        exhausted |= shown <= 0.0;
        parts.push(WindowPart {
            text: if shown <= 0.0 {
                format!("{label}已用尽")
            } else {
                format!("{label}剩 {shown:.0}%")
            },
            window: UsageWindow {
                label: label.into(),
                remaining_percent: Some(shown),
                seconds: Some(seconds),
                ..Default::default()
            },
        });
    }
    (!parts.is_empty()).then_some((parts, exhausted))
}

fn window_text(body: &Value) -> Option<(String, bool)> {
    let (parts, exhausted) = window_parts(body)?;
    let text = parts
        .into_iter()
        .map(|part| part.text)
        .collect::<Vec<_>>()
        .join(" · ");
    Some((text, exhausted))
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".into()
    } else {
        text.to_owned()
    }
}

/// 套餐窗口读数：展示文本与结构化窗口一起返回。
struct WindowReadout {
    text: String,
    exhausted: bool,
    windows: Vec<UsageWindow>,
}

/// 只读查询套餐窗口百分比（认 OAuth 访问令牌）。
fn fetch_windows(edition: Edition, token: &str) -> Result<Option<WindowReadout>, u16> {
    let url = format!(
        "{}/backend/account/token_plan/remains_percent",
        auth::quota_origin(edition)
    );
    let authorization = format!("Bearer {token}");
    let (status, body) = auth::http_json(
        "GET",
        &url,
        &[
            ("Accept", "application/json"),
            ("Authorization", authorization.as_str()),
            ("User-Agent", auth::USER_AGENT),
        ],
        None,
        REQUEST_TIMEOUT,
    )
    .map_err(|_| 0u16)?;
    if status == 401 || status == 403 {
        return Err(status);
    }
    if status != 200 {
        return Ok(None);
    }
    let Some(body) = body else {
        return Ok(None);
    };
    if let Some(code) = body
        .get("base_resp")
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        && code != 0
    {
        return Ok(None);
    }
    Ok(window_parts(&body).map(|(parts, exhausted)| {
        let windows = parts
            .iter()
            .map(|part| part.window.clone())
            .collect::<Vec<_>>();
        WindowReadout {
            text: parts
                .into_iter()
                .map(|part| part.text)
                .collect::<Vec<_>>()
                .join(" · "),
            exhausted,
            windows,
        }
    }))
}

fn signed_headers(token: &str, body: &str) -> Result<Vec<(String, String)>, PlatformError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| PlatformError::System)?
        .as_secs()
        .to_string();
    let input = format!("{seconds}{}{body}", auth::SIGN_SALT);
    let signature = crypto::md5_hex(input.as_bytes()).map_err(|_| PlatformError::System)?;
    let mut headers = vec![
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("User-Agent".to_owned(), auth::USER_AGENT.to_owned()),
        (
            "x-mavis-desktop-channel".to_owned(),
            SIGNIN_HEADERS_CHANNEL.to_owned(),
        ),
        ("x-timestamp".to_owned(), seconds),
        ("x-signature".to_owned(), signature),
    ];
    if body.is_empty() {
        headers.retain(|(name, _)| name != "Content-Type");
    }
    Ok(headers)
}

fn as_pairs(headers: &[(String, String)]) -> Vec<(&str, &str)> {
    headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// 积分明细（只读，附带签名头）；失败返回 None，不阻断窗口额度展示。
fn fetch_credit_detail(edition: Edition, token: &str) -> Option<String> {
    let url = format!(
        "{}/minimax-cloud/api/v1/credit/details",
        auth::agent_origin(edition)
    );
    let headers = signed_headers(token, "").ok()?;
    let pairs = as_pairs(&headers);
    let (status, body) = auth::http_json("GET", &url, &pairs, None, REQUEST_TIMEOUT).ok()?;
    if status != 200 {
        return None;
    }
    let body = body?;
    if let Some(code) = body
        .get("base_resp")
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        && code != 0
    {
        return None;
    }
    let list = body.get("details").and_then(Value::as_array).or_else(|| {
        body.get("data")
            .and_then(|d| d.get("details"))
            .and_then(Value::as_array)
    })?;
    if list.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for entry in list {
        total += parse_percent(entry.get("remaining_amount")).unwrap_or(0.0);
    }
    Some(format_number(total))
}

fn usage_with_windows(
    windows: Option<(String, bool)>,
    structured: Vec<UsageWindow>,
    credits: Option<String>,
) -> CreditsState {
    let observed = SystemTime::now();
    let mut lines = Vec::new();
    let mut exhausted = false;
    if let Some((text, out)) = windows {
        exhausted = out;
        lines.push(text);
    }
    if let Some(line) = credits {
        // 只有积分明细时直接显示数字（列头已说明是额度）；与窗口百分比并排时补「积分」区分。
        lines.push(if lines.is_empty() {
            line
        } else {
            format!("积分 {line}")
        });
    }
    if lines.is_empty() {
        return CreditsState::Unavailable("额度接口没有返回可读数据，请在官方客户端核对。".into());
    }
    CreditsState::Usage(Usage {
        lines,
        windows: structured,
        observed_at: observed,
        valid_until: observed + USAGE_VALID,
        exhausted,
    })
}

fn usage_from_results(windows: Option<(String, bool)>, credits: Option<String>) -> CreditsState {
    usage_with_windows(windows, Vec::new(), credits)
}

/// 按互斥规则取得可用访问令牌，必要时立即写回刷新后的令牌链。
pub(super) fn ensure_token(
    store: &DesktopStore,
    account_id: &str,
    desktop_running: bool,
) -> Result<TokenOutcome, PlatformError> {
    let snapshot = store.read_snapshot(account_id)?;
    let mut snap_live = auth::parse_snapshot_files(
        &store.home,
        store.edition,
        snapshot.auth_bytes,
        snapshot.state_bytes,
    )?
    .ok_or_else(auth::incomplete)?;
    let live_option = auth::read_live(&store.home, store.edition).ok().flatten();
    let is_current = live_option
        .as_ref()
        .is_some_and(|live| live.login_epoch == snap_live.login_epoch);
    let now = auth::now_ms();
    if is_current {
        let mut live = live_option.ok_or_else(auth::incomplete)?;
        if live.expires_at_ms > now + REFRESH_MARGIN_MS {
            return Ok(TokenOutcome::Ready(live.access.clone()));
        }
        if desktop_running {
            return Ok(TokenOutcome::Unavailable(
                "MiniMax Code 正在运行。请退出客户端后再刷新，或在客户端内查看额度。".into(),
            ));
        }
        return match oauth::refresh_token(store.edition, &live.refresh) {
            Ok(grant) => {
                // 先更新当前登录文件，再同步账号库快照；新刷新令牌必须立即落盘。
                let snapshot_result = update_snapshot(store, account_id, &mut snap_live, &grant);
                auth::refresh_live(&mut live, &grant)?;
                auth::write_live(&live)?;
                snapshot_result?;
                Ok(TokenOutcome::Ready(grant.access))
            }
            Err(RefreshError::Invalid) => Ok(TokenOutcome::NeedsLogin),
            Err(RefreshError::Retry) => Ok(TokenOutcome::Unavailable(
                "刷新登录令牌失败，请稍后重试。".into(),
            )),
        };
    }
    if snap_live.expires_at_ms > now + REFRESH_MARGIN_MS {
        return Ok(TokenOutcome::Ready(snap_live.access.clone()));
    }
    match oauth::refresh_token(store.edition, &snap_live.refresh) {
        Ok(grant) => {
            update_snapshot(store, account_id, &mut snap_live, &grant)?;
            Ok(TokenOutcome::Ready(grant.access))
        }
        Err(RefreshError::Invalid) => Ok(TokenOutcome::NeedsLogin),
        Err(RefreshError::Retry) => Ok(TokenOutcome::Unavailable(
            "刷新登录令牌失败，请稍后重试。".into(),
        )),
    }
}

fn update_snapshot(
    store: &DesktopStore,
    account_id: &str,
    snap_live: &mut Live,
    grant: &Grant,
) -> Result<(), PlatformError> {
    auth::refresh_live(snap_live, grant)?;
    store.replace_files(account_id, &snap_live.auth_bytes, &snap_live.state_bytes)
}

pub(super) fn refresh_credits(
    store: &DesktopStore,
    account_id: &str,
    desktop_running: bool,
) -> Result<CreditsState, PlatformError> {
    let token = match ensure_token(store, account_id, desktop_running)? {
        TokenOutcome::Ready(token) => token,
        TokenOutcome::NeedsLogin => return Ok(CreditsState::NeedsLogin),
        TokenOutcome::Unavailable(reason) => return Ok(CreditsState::Unavailable(reason)),
    };
    let readout = match fetch_windows(store.edition, &token) {
        Ok(windows) => windows,
        Err(401) | Err(403) => return Ok(CreditsState::NeedsLogin),
        // 连不上额度服务时不再叠加第二次网络等待，交给用户稍后重试。
        Err(_) => {
            return Ok(CreditsState::Unavailable(
                "额度查询失败，请检查网络后重试。".into(),
            ));
        }
    };
    let credits = fetch_credit_detail(store.edition, &token);
    Ok(usage_with_windows(
        readout
            .as_ref()
            .map(|readout| (readout.text.clone(), readout.exhausted)),
        readout.map(|readout| readout.windows).unwrap_or_default(),
        credits,
    ))
}

/// 官方桌面端签到时携带的客户端标识：`uuid` 按本机安装固定，`device_id` 按会话随机。
struct ClientIds {
    uuid: String,
    device_id: String,
}

fn valid_client_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// 首次签到时生成并保存本机 `uuid`，之后沿用；读写失败只退回本次生成的随机值，不阻断领取。
fn client_uuid(store: &DesktopStore) -> String {
    let path = store.root().join("client-uuid");
    if let Ok(true) = local_file(&path)
        && let Ok(bytes) = read_small(&path, 64)
        && let Ok(text) = String::from_utf8(bytes)
    {
        let text = text.trim().to_owned();
        if valid_client_uuid(&text) {
            return text;
        }
    }
    let generated =
        auth::new_login_epoch().unwrap_or_else(|_| "00000000-0000-4000-8000-000000000000".into());
    let root = store.root();
    if !root.exists() {
        let _ = std::fs::create_dir_all(root);
    }
    if matches!(local_entry(root, true), Ok(true)) {
        let _ = secret::write_with_backup(&path, generated.as_bytes(), 1);
    }
    generated
}

/// 同一进程内固定，避免每次请求都换一个设备号。
fn session_device_id() -> String {
    static DEVICE_ID: OnceLock<String> = OnceLock::new();
    DEVICE_ID
        .get_or_init(|| {
            secret::random_u32()
                .map(|value| 10_000_000 + value % 90_000_000)
                .unwrap_or(0)
                .to_string()
        })
        .clone()
}

fn client_ids(store: &DesktopStore) -> ClientIds {
    ClientIds {
        uuid: client_uuid(store),
        device_id: session_device_id(),
    }
}

/// 账户网关签名请求：完整官方桌面端查询参数 + `yy`（URL 与时间摘要）+ `x-timestamp` / `x-signature`。
/// 只走本模块固定的官方 https 域名；查询串按固定顺序生成并参与签名。
/// 桌面端标记与 `device_platform=web` 等参数缺一不可——参数不像桌面端时，领取接口仍返回成功，
/// 但既不入账也不改签到状态（2026-12-30 实测），所以这里按官方桌面端 3.1.24 生成。
fn signed_account_request_at(
    edition: Edition,
    path: &str,
    token: &str,
    uid: &str,
    client: &ClientIds,
    body: Option<&str>,
    now_ms: u64,
) -> Result<(String, Vec<(String, String)>), PlatformError> {
    let unix = now_ms.to_string();
    let timestamp = (now_ms / 1000).to_string();
    let query = [
        ("device_platform", "web"),
        ("biz_id", "3"),
        ("app_id", "3001"),
        ("version_code", VERSION_CODE),
        ("unix", unix.as_str()),
        ("timezone_offset", "28800"),
        ("is_desktop", "1"),
        ("desktop_version", DESKTOP_VERSION),
        ("sys_language", "zh"),
        ("lang", "zh"),
        ("uuid", client.uuid.as_str()),
        ("device_id", client.device_id.as_str()),
        ("os_name", "Windows"),
        ("browser_name", "Chrome"),
        ("user_id", uid),
        ("client", "desktop"),
    ]
    .iter()
    .map(|(key, value)| format!("{}={}", auth::query_value(key), auth::query_value(value)))
    .collect::<Vec<_>>()
    .join("&");
    let at = format!("{path}?{query}");
    let url = format!("{}{at}", auth::agent_origin(edition));
    let md5_now = crypto::md5_hex(unix.as_bytes()).map_err(|_| PlatformError::System)?;
    let yy_input = format!("{}_{}{}ooui", auth::query_value(&at), "{}", md5_now);
    let yy = crypto::md5_hex(yy_input.as_bytes()).map_err(|_| PlatformError::System)?;
    let payload = body.unwrap_or("");
    let signature = crypto::md5_hex(format!("{timestamp}{}{payload}", auth::SIGN_SALT).as_bytes())
        .map_err(|_| PlatformError::System)?;
    let headers = vec![
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("User-Agent".to_owned(), auth::USER_AGENT.to_owned()),
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("yy".to_owned(), yy),
        ("x-timestamp".to_owned(), timestamp),
        ("x-signature".to_owned(), signature),
    ];
    Ok((url, headers))
}

fn signed_account_request(
    edition: Edition,
    path: &str,
    token: &str,
    uid: &str,
    client: &ClientIds,
    body: Option<&str>,
) -> Result<(String, Vec<(String, String)>), PlatformError> {
    signed_account_request_at(edition, path, token, uid, client, body, auth::now_ms())
}

fn account_uid(edition: Edition, token: &str) -> String {
    auth::fetch_profile(edition, token)
        .map(|profile| profile.user_id)
        .filter(|uid| !uid.is_empty())
        .unwrap_or_else(|| "0".into())
}

/// 查询今日签到状态（只读）。国际版暂不提供，返回 Unavailable。
pub(super) fn refresh_checkin(
    store: &DesktopStore,
    account_id: &str,
    desktop_running: bool,
) -> Result<CheckinState, PlatformError> {
    if store.edition != Edition::China {
        return Ok(CheckinState::Unavailable);
    }
    let token = match ensure_token(store, account_id, desktop_running)? {
        TokenOutcome::Ready(token) => token,
        TokenOutcome::NeedsLogin => return Err(PlatformError::NotLoggedIn),
        TokenOutcome::Unavailable(_) => return Ok(CheckinState::Unavailable),
    };
    let uid = account_uid(store.edition, &token);
    let client = client_ids(store);
    let (url, headers) = signed_account_request(
        store.edition,
        "/minimax-cloud/api/v1/signin/status",
        &token,
        &uid,
        &client,
        None,
    )?;
    let pairs = as_pairs(&headers);
    let (status, body) = match auth::http_json("GET", &url, &pairs, None, REQUEST_TIMEOUT) {
        Ok(result) => result,
        Err(_) => return Ok(CheckinState::Unavailable),
    };
    if status == 429 {
        return Err(PlatformError::RateLimited);
    }
    if status == 401 || status == 403 {
        return Err(PlatformError::NotLoggedIn);
    }
    let Some(body) = body.filter(|_| status == 200) else {
        return Ok(CheckinState::Unavailable);
    };
    if let Some(code) = body
        .get("base_resp")
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        && code != 0
    {
        return Ok(CheckinState::Unavailable);
    }
    let Some(today) = body
        .get("data")
        .and_then(|d| d.get("days"))
        .and_then(Value::as_array)
        .and_then(|days| {
            days.iter()
                .find(|day| day.get("is_today").and_then(Value::as_bool) == Some(true))
        })
    else {
        return Ok(CheckinState::Unavailable);
    };
    Ok(match today.get("status").and_then(Value::as_u64) {
        Some(2) => CheckinState::Available,
        Some(3) => CheckinState::Claimed,
        _ => CheckinState::Unavailable,
    })
}

/// 领取今日积分。国际版不代领。
pub(super) fn claim_daily(
    store: &DesktopStore,
    account_id: &str,
    desktop_running: bool,
) -> Result<ClaimOutcome, PlatformError> {
    if store.edition != Edition::China {
        return Err(PlatformError::Message(
            "国际版的签到活动请在官方客户端核对；栖木未发起领取。".into(),
        ));
    }
    let token = match ensure_token(store, account_id, desktop_running)? {
        TokenOutcome::Ready(token) => token,
        TokenOutcome::NeedsLogin => return Err(PlatformError::NotLoggedIn),
        TokenOutcome::Unavailable(reason) => return Err(PlatformError::Message(reason)),
    };
    let uid = account_uid(store.edition, &token);
    let client = client_ids(store);
    let body_text = "{}";
    let (url, headers) = signed_account_request(
        store.edition,
        "/minimax-cloud/api/v1/signin/claim",
        &token,
        &uid,
        &client,
        Some(body_text),
    )?;
    let pairs = as_pairs(&headers);
    let (status, body) = match auth::http_json(
        "POST",
        &url,
        &pairs,
        Some(body_text.as_bytes()),
        REQUEST_TIMEOUT,
    ) {
        Ok(result) => result,
        Err(_) => {
            return Err(PlatformError::Message(
                "领取请求未送达，请在官方客户端核对今日签到状态。".into(),
            ));
        }
    };
    if status == 429 {
        return Err(PlatformError::RateLimited);
    }
    if status == 401 || status == 403 {
        return Err(PlatformError::NotLoggedIn);
    }
    let Some(body) = body.filter(|_| status == 200) else {
        return Err(PlatformError::Message(
            "领取请求未成功，请在官方客户端核对今日签到状态。".into(),
        ));
    };
    if let Some(code) = body
        .get("base_resp")
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        && code != 0
    {
        return Err(PlatformError::Message(
            "签到接口返回异常，请在官方客户端核对今日签到状态。".into(),
        ));
    }
    Ok(
        match body
            .get("data")
            .and_then(|d| d.get("claim_result"))
            .and_then(Value::as_u64)
        {
            Some(1) => ClaimOutcome::Claimed,
            Some(2) => ClaimOutcome::AlreadyClaimed,
            _ => ClaimOutcome::NotAvailable,
        },
    )
}

/// 后台线程轮询设备码直到授权成功、过期、被拒或取消；由调用方实现取消标志。
pub(super) fn poll_device_until_done(
    edition: Edition,
    device_code: &str,
    verifier: &str,
    mut interval: Duration,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<Grant, DeviceLoginError> {
    loop {
        if cancelled() {
            return Err(DeviceLoginError::Cancelled);
        }
        match oauth::device_poll(edition, device_code, verifier) {
            Ok(oauth::PollOutcome::Ready(grant)) => return Ok(grant),
            Ok(oauth::PollOutcome::Pending) => {}
            Ok(oauth::PollOutcome::SlowDown) => {
                interval = (interval + Duration::from_secs(5)).min(Duration::from_secs(60));
            }
            Ok(oauth::PollOutcome::Expired) => return Err(DeviceLoginError::Expired),
            Ok(oauth::PollOutcome::Denied) => return Err(DeviceLoginError::Denied),
            Err(_) => return Err(DeviceLoginError::Failed),
        }
        if Instant::now() >= deadline {
            return Err(DeviceLoginError::Expired);
        }
        // 分段睡眠，取消时尽快退出。
        let wake = Instant::now() + interval;
        while Instant::now() < wake {
            if cancelled() {
                return Err(DeviceLoginError::Cancelled);
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceLoginError {
    Cancelled,
    Expired,
    Denied,
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_text_formats_percentages_and_exhaustion() {
        let body = serde_json::json!({
            "base_resp": {"status_code": 0},
            "model_remains": [{
                "model_name": "general",
                "current_interval_status": 1,
                "current_interval_used_percent": 45,
                "current_interval_total_percent": 100,
                "current_weekly_status": 1,
                "current_weekly_used_percent": 56,
                "current_weekly_total_percent": 100
            }]
        });
        assert_eq!(
            window_text(&body),
            Some(("5小时剩 55% · 本周剩 44%".into(), false))
        );
        let exhausted = serde_json::json!({
            "model_remains": [{
                "model_name": "general",
                "current_interval_status": 1,
                "current_interval_used_percent": 100,
                "current_interval_total_percent": 100,
                "current_weekly_status": 1,
                "current_weekly_used_percent": 10,
                "current_weekly_total_percent": 100
            }]
        });
        assert_eq!(
            window_text(&exhausted),
            Some(("5小时已用尽 · 本周剩 90%".into(), true))
        );
        // 结构化窗口与文本同一口径：两个窗口共用第一行，接口不返回重置时间。
        let (parts, _) = window_parts(&body).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].window.label, "5小时");
        assert_eq!(parts[0].window.line, 0);
        assert_eq!(parts[0].window.remaining_percent, Some(55.0));
        assert_eq!(parts[0].window.seconds, Some(18_000));
        assert_eq!(parts[0].window.resets_at, None);
        assert_eq!(parts[1].window.label, "本周");
        assert_eq!(parts[1].window.remaining_percent, Some(44.0));
        assert_eq!(parts[1].window.seconds, Some(604_800));
    }

    #[test]
    fn signed_account_request_matches_desktop_signature_scheme() {
        let now_ms: u64 = 1_700_000_000_000;
        let client = ClientIds {
            uuid: "7f508b67-d324-4764-91e5-cd88f4e43325".into(),
            device_id: "76036972".into(),
        };
        let (url, headers) = signed_account_request_at(
            Edition::China,
            "/minimax-cloud/api/v1/signin/claim",
            "tok",
            "42",
            &client,
            Some("{}"),
            now_ms,
        )
        .unwrap();
        let at = "/minimax-cloud/api/v1/signin/claim?device_platform=web&biz_id=3&app_id=3001&version_code=22201&unix=1700000000000&timezone_offset=28800&is_desktop=1&desktop_version=3.1.24&sys_language=zh&lang=zh&uuid=7f508b67-d324-4764-91e5-cd88f4e43325&device_id=76036972&os_name=Windows&browser_name=Chrome&user_id=42&client=desktop";
        assert_eq!(url, format!("https://agent.minimax.cn{at}"));
        assert!(!url.contains("tok"));
        let get = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        let md5_now = crypto::md5_hex(b"1700000000000").unwrap();
        let expected_yy = crypto::md5_hex(
            format!("{}_{}{}ooui", auth::query_value(at), "{}", md5_now).as_bytes(),
        )
        .unwrap();
        let expected_signature =
            crypto::md5_hex(format!("1700000000{}{}", auth::SIGN_SALT, "{}").as_bytes()).unwrap();
        assert_eq!(get("yy"), expected_yy);
        assert_eq!(get("x-timestamp"), "1700000000");
        assert_eq!(get("x-signature"), expected_signature);
        assert_eq!(get("Authorization"), "Bearer tok");
        assert_eq!(get("Content-Type"), "application/json");

        let (_, get_headers) = signed_account_request_at(
            Edition::China,
            "/minimax-cloud/api/v1/signin/status",
            "tok",
            "42",
            &client,
            None,
            now_ms,
        )
        .unwrap();
        let get_signature = get_headers
            .iter()
            .find(|(key, _)| key == "x-signature")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(
            get_signature,
            crypto::md5_hex(format!("1700000000{}", auth::SIGN_SALT).as_bytes()).unwrap()
        );
    }

    #[test]
    fn client_uuid_shape_is_checked_before_reuse() {
        assert!(valid_client_uuid("7f508b67-d324-4764-91e5-cd88f4e43325"));
        assert!(!valid_client_uuid(""));
        assert!(!valid_client_uuid("7f508b67d324-4764-91e5-cd88f4e43325"));
        assert!(!valid_client_uuid("7f508b67-d324-4764-91e5-cd88f4e4332g"));
    }

    #[test]
    fn usage_lines_are_not_fake_zero() {
        let state = usage_from_results(None, None);
        assert!(matches!(state, CreditsState::Unavailable(_)));
        let state = usage_from_results(None, Some("12".into()));
        match state {
            CreditsState::Usage(usage) => assert_eq!(usage.lines, vec!["12"]),
            other => panic!("unexpected {other:?}"),
        }
        let state = usage_from_results(Some(("5小时剩 55%".into(), false)), Some("12".into()));
        match state {
            CreditsState::Usage(usage) => {
                assert_eq!(usage.lines, vec!["5小时剩 55%", "积分 12"]);
                assert!(!usage.exhausted);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
