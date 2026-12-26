//! ZCode 套餐/活动只读查询与领取请求（zcode.z.ai）。
//! 协议来自公开实现，随时可能随客户端升级变化；请求失败一律降级，不阻断账号切换。
//! 凭据正文只在内存中使用，不进入错误文本或日志；领取参数由独立验证码窗口提供。

use crate::core::{
    http::{self, Response},
    model::{
        CaptchaSpec, ClaimDecision, ClaimOffer, ClaimReceipt, ClaimSource, Credits, CreditsState,
        Grant,
    },
};
use serde_json::{Value, json};
use std::{
    os::windows::process::CommandExt,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TIMEOUT: Duration = Duration::from_secs(12);
const CLAIM_TIMEOUT: Duration = Duration::from_secs(25);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 全进程所有 ZCode 请求共用的最小间隔：多账号状态刷新是并行的，
/// 不限速会在几秒内打出几十个请求，被服务端 429 后整批账号都拿不到数据。
const MIN_REQUEST_GAP: Duration = Duration::from_millis(280);
/// GET 遇到 429 时的退避重试间隔（只重试一次，避免继续加压）。
const RATE_LIMIT_BACKOFF: Duration = Duration::from_millis(1500);

static REQUEST_GATE: Mutex<Option<Instant>> = Mutex::new(None);
/// marketing/touch 的递增序号：官方客户端每次轮询都 +1，固定 seq=0 只会投递一次。
static MARKETING_SEQ: AtomicU32 = AtomicU32::new(0);

/// 等待到下一个请求窗口并占位；持锁等待保证全局串行限速。
fn acquire_request_slot() {
    let mut last = REQUEST_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(last) = *last {
        let due = last + MIN_REQUEST_GAP;
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
    }
    *last = Some(Instant::now());
}
const ORIGIN: &str = "https://zcode.z.ai";
const PREVIEW_PATH: &str = "/api/v1/zcode-plan/billing/preview";
const BALANCE_PATH: &str = "/api/v1/zcode-plan/billing/balance";
const CURRENT_PATH: &str = "/api/v1/zcode-plan/billing/current";
const CLAIM_PATH: &str = "/api/v1/zcode-plan/billing/claim";
const MARKETING_TOUCH_PATH: &str = "/api/v1/marketing/touch";
const MARKETING_ACTION_PATH: &str = "/api/v1/marketing/touch/action";
const CLIENT_CONFIGS_PATH: &str = "/api/v1/client/configs";
const EVENT_REPORT_PATH: &str = "/api/v1/event/report";
const PLATFORM: &str = "win32-x64";
const ACTIVATION_EVENTS: [&str; 2] = ["app_launch", "app_daily_active"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FetchError {
    NeedsLogin,
    Unavailable,
    RateLimited,
}

fn client_timezone() -> Option<String> {
    let output = Command::new("tzutil")
        .arg("/g")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// 构造与 ZCode 桌面端一致的请求头；`request_id` 与 `timezone` 可注入以便测试。
pub(super) fn headers(
    version: &str,
    token: &str,
    mid: Option<&str>,
    request_id: &str,
    timezone: Option<&str>,
) -> Vec<(String, String)> {
    let mut headers = vec![
        ("User-Agent".into(), format!("ZCode/{version}")),
        ("HTTP-Referer".into(), ORIGIN.into()),
        ("X-Title".into(), "Z Code@electron".into()),
        ("X-ZCode-App-Version".into(), version.to_string()),
        ("X-Platform".into(), PLATFORM.into()),
        ("X-Release-Channel".into(), "stable".into()),
        ("X-Client-Language".into(), "zh-CN".into()),
        ("X-Os-Category".into(), "windows".into()),
        ("Accept".into(), "application/json".into()),
        ("Authorization".into(), format!("Bearer {token}")),
        ("x-request-id".into(), request_id.to_string()),
    ];
    if let Some(timezone) = timezone.filter(|zone| !zone.trim().is_empty()) {
        headers.push(("X-Client-Timezone".into(), timezone.trim().to_string()));
    }
    if let Some(mid) = mid.filter(|mid| !mid.trim().is_empty()) {
        headers.push(("X-Device-Mid".into(), mid.trim().to_string()));
    }
    headers
}

fn refs(headers: &[(String, String)]) -> Vec<(&str, &str)> {
    headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

fn request_json(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Response, FetchError> {
    let payload = match body {
        Some(value) => Some(serde_json::to_vec(value).map_err(|_| FetchError::Unavailable)?),
        None => None,
    };
    let retryable = payload.is_none();
    let mut attempts = 0u8;
    loop {
        acquire_request_slot();
        let response = http::request(method, url, &refs(headers), payload.as_deref(), timeout)
            .map_err(|_| FetchError::Unavailable)?;
        // 只读 GET 被限流时退避重试一次；写请求不重试，避免重复提交。
        if response.status == 429 && retryable && attempts == 0 {
            attempts += 1;
            std::thread::sleep(RATE_LIMIT_BACKOFF);
            continue;
        }
        return Ok(response);
    }
}

fn json_body(response: &Response) -> Result<Value, FetchError> {
    serde_json::from_slice(&response.body).map_err(|_| FetchError::Unavailable)
}

fn classify_http(status: u16, body: &Value) -> Result<i64, FetchError> {
    if matches!(status, 401 | 403) {
        return Err(FetchError::NeedsLogin);
    }
    if status == 429 {
        return Err(FetchError::RateLimited);
    }
    if !(200..300).contains(&status) {
        return Err(FetchError::Unavailable);
    }
    let code = body
        .get("code")
        .and_then(Value::as_i64)
        .ok_or(FetchError::Unavailable)?;
    match code {
        0 => Ok(0),
        401 | 1006 => Err(FetchError::NeedsLogin),
        429 => Err(FetchError::RateLimited),
        _ => Err(FetchError::Unavailable),
    }
}

fn get_json(
    version: &str,
    token: &str,
    mid: Option<&str>,
    path: &str,
) -> Result<Value, FetchError> {
    let request_id = super::store::new_uuid_v4().unwrap_or_default();
    let timezone = client_timezone();
    let owned = headers(version, token, mid, &request_id, timezone.as_deref());
    let response = request_json("GET", &format!("{ORIGIN}{path}"), &owned, None, TIMEOUT)?;
    let body = json_body(&response)?;
    classify_http(response.status, &body)?;
    Ok(body)
}

fn post_json(
    version: &str,
    token: &str,
    mid: Option<&str>,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<(u16, Value), FetchError> {
    let request_id = super::store::new_uuid_v4().unwrap_or_default();
    let timezone = client_timezone();
    let mut owned = headers(version, token, mid, &request_id, timezone.as_deref());
    owned.push(("Content-Type".into(), "application/json".into()));
    let response = request_json(
        "POST",
        &format!("{ORIGIN}{path}"),
        &owned,
        Some(body),
        timeout,
    )?;
    let value = json_body(&response)?;
    Ok((response.status, value))
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn integer(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn unix_time(value: Option<&Value>) -> Option<SystemTime> {
    let raw = number(value)?;
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    let seconds = if raw > 10_000_000_000.0 {
        (raw / 1000.0).floor() as u64
    } else {
        raw.floor() as u64
    };
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

fn str_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    })
}

fn parse_grants(plan: &Value) -> Vec<Grant> {
    let Some(rows) = plan.get("entitlements").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .take(32)
        .filter_map(|row| {
            let units = number(row.get("grant_units").or_else(|| row.get("grantUnits")))
                .filter(|units| units.is_finite() && *units >= 0.0)?;
            let name = str_field(row, &["show_name", "showName", "meter", "name"])
                .unwrap_or("额度")
                .to_string();
            let period = str_field(row, &["period"])
                .unwrap_or("one_time")
                .to_string();
            Some(Grant {
                name,
                units,
                period,
            })
        })
        .collect()
}

fn parse_plan(value: &Value, source: ClaimSource, campaign_id: Option<&str>) -> Option<ClaimOffer> {
    let plan_id = str_field(value, &["plan_id", "planId"])?;
    let grants = parse_grants(value);
    let effective_at = unix_time(
        value
            .get("entitlements")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("effective_at").or_else(|| row.get("effectiveAt")))
            .or_else(|| {
                value
                    .get("effective_at")
                    .or_else(|| value.get("effectiveAt"))
            }),
    );
    Some(ClaimOffer {
        plan_id: plan_id.to_string(),
        name: str_field(value, &["name", "title"])
            .unwrap_or(plan_id)
            .to_string(),
        description: str_field(value, &["description"]).unwrap_or("").to_string(),
        priority: integer(value.get("priority")).unwrap_or(0),
        grants,
        starts_at: unix_time(value.get("starts_at").or_else(|| value.get("startsAt"))),
        ends_at: unix_time(value.get("ends_at").or_else(|| value.get("endsAt"))),
        effective_at,
        source,
        campaign_id: campaign_id.map(str::to_string),
    })
}

fn merge_one(list: &mut Vec<ClaimOffer>, incoming: ClaimOffer) {
    if let Some(existing) = list
        .iter_mut()
        .find(|offer| offer.plan_id == incoming.plan_id)
    {
        if existing.name == existing.plan_id && incoming.name != incoming.plan_id {
            existing.name = incoming.name.clone();
        }
        if existing.description.is_empty() {
            existing.description = incoming.description;
        }
        if existing.grants.is_empty() {
            existing.grants = incoming.grants;
        }
        if existing.starts_at.is_none() {
            existing.starts_at = incoming.starts_at;
        }
        if existing.ends_at.is_none() {
            existing.ends_at = incoming.ends_at;
        }
        if existing.effective_at.is_none() {
            existing.effective_at = incoming.effective_at;
        }
        if existing.campaign_id.is_none() && incoming.campaign_id.is_some() {
            existing.campaign_id = incoming.campaign_id;
            existing.source = ClaimSource::Marketing;
        }
        if existing.priority == 0 && incoming.priority != 0 {
            existing.priority = incoming.priority;
        }
        return;
    }
    list.push(incoming);
}

pub(super) fn parse_preview_offers(value: &Value) -> Vec<ClaimOffer> {
    let Some(rows) = value.pointer("/data/plans").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut offers = Vec::new();
    for row in rows {
        if let Some(offer) = parse_plan(row, ClaimSource::Billing, None) {
            merge_one(&mut offers, offer);
        }
    }
    offers
}

fn collect_marketing(
    value: &Value,
    campaign_id: Option<&str>,
    depth: usize,
    budget: &mut usize,
    offers: &mut Vec<ClaimOffer>,
) {
    if depth > 8 || *budget == 0 {
        return;
    }
    *budget -= 1;
    match value {
        Value::Object(map) => {
            let own_campaign = str_field(value, &["campaign_id", "campaignId"]).or(campaign_id);
            if let Some(offer) = parse_plan(value, ClaimSource::Marketing, own_campaign) {
                merge_one(offers, offer);
            }
            for child in map.values() {
                collect_marketing(child, own_campaign, depth + 1, budget, offers);
            }
        }
        Value::Array(rows) => {
            for child in rows {
                collect_marketing(child, campaign_id, depth + 1, budget, offers);
            }
        }
        _ => {}
    }
}

pub(super) fn parse_marketing_offers(value: &Value) -> Vec<ClaimOffer> {
    let Some(rows) = value.pointer("/data/deliveries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut offers = Vec::new();
    for delivery in rows {
        let campaign_id = str_field(delivery, &["campaign_id", "campaignId"]);
        let mut budget = 512usize;
        collect_marketing(delivery, campaign_id, 0, &mut budget, &mut offers);
    }
    offers
}

/// 合并两个来源并按 priority 降序稳定排序（同优先级保留先出现者）。
pub(super) fn merge_offers(
    billing: Vec<ClaimOffer>,
    marketing: Vec<ClaimOffer>,
) -> Vec<ClaimOffer> {
    let mut merged = Vec::new();
    for offer in billing.into_iter().chain(marketing) {
        merge_one(&mut merged, offer);
    }
    merged.sort_by_key(|offer| std::cmp::Reverse(offer.priority));
    merged
}

pub(super) fn fetch_preview_offers(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<Vec<ClaimOffer>, FetchError> {
    let path = format!("{PREVIEW_PATH}?app_version={version}&platform={PLATFORM}");
    let value = get_json(version, token, mid, &path)?;
    Ok(parse_preview_offers(&value))
}

pub(super) fn fetch_marketing_offers(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<Vec<ClaimOffer>, FetchError> {
    // 与官方客户端一致：每次请求递增 seq，避免后续轮询/领取前重查拿不到同一批投递。
    let seq = MARKETING_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = format!("{MARKETING_TOUCH_PATH}?seq={seq}");
    let value = get_json(version, token, mid, &path)?;
    Ok(parse_marketing_offers(&value))
}

/// 双来源探测：任一来源返回活动即可；只拿到空结果时不吞掉限流/登录态错误。
pub(super) fn fetch_offers(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<Vec<ClaimOffer>, FetchError> {
    let billing = fetch_preview_offers(version, token, mid);
    let marketing = fetch_marketing_offers(version, token, mid);
    let (left, right) = match (billing, marketing) {
        (Ok(left), Ok(right)) => return Ok(merge_offers(left, right)),
        (Ok(left), Err(error)) => (left, Some(error)),
        (Err(error), Ok(right)) => (right, Some(error)),
        (Err(left), Err(right)) => (Vec::new(), Some(prefer_error(left, right))),
    };
    if left.is_empty()
        && let Some(error) = right
    {
        return Err(error);
    }
    Ok(merge_offers(left, Vec::new()))
}

fn prefer_error(left: FetchError, right: FetchError) -> FetchError {
    if left == FetchError::NeedsLogin || right == FetchError::NeedsLogin {
        FetchError::NeedsLogin
    } else if left == FetchError::RateLimited || right == FetchError::RateLimited {
        FetchError::RateLimited
    } else {
        FetchError::Unavailable
    }
}

/// 套餐余额：累加 `data.balances[]` 的 `remaining_units`（缺失时用 `available_units`）。
/// 没有任何可读数值时返回 None，不伪装成 0。
pub(super) fn balance_remaining(value: &Value) -> Option<f64> {
    let data = value.get("data").unwrap_or(value);
    let rows = data.get("balances")?.as_array()?;
    let mut sum = 0.0f64;
    let mut found = false;
    for item in rows {
        let remaining = item
            .get("remaining_units")
            .or_else(|| item.get("available_units"))
            .and_then(|value| number(Some(value)))
            .filter(|value| value.is_finite() && *value >= 0.0);
        if let Some(remaining) = remaining {
            sum += remaining;
            found = true;
        }
    }
    found.then_some(sum)
}

pub(super) fn active_plan_ids(value: &Value) -> Vec<String> {
    let Some(rows) = value.pointer("/data/plans").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|plan| str_field(plan, &["plan_id", "planId"]).map(str::to_string))
        .collect()
}

pub(super) fn parse_captcha_config(value: &Value) -> Result<CaptchaSpec, FetchError> {
    let config = value
        .pointer("/data/configs/captcha")
        .or_else(|| value.pointer("/data/captcha"))
        .ok_or(FetchError::Unavailable)?;
    let enabled = config
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let spec = CaptchaSpec {
        enabled,
        region: str_field(config, &["region"]).unwrap_or("").to_string(),
        prefix: str_field(config, &["prefix"]).unwrap_or("").to_string(),
        scene_id: str_field(config, &["sceneId", "scene_id"])
            .unwrap_or("")
            .to_string(),
    };
    if spec.enabled && (spec.scene_id.is_empty() || spec.region.is_empty()) {
        return Err(FetchError::Unavailable);
    }
    Ok(spec)
}

/// 当前生效套餐里全部权益都还没到生效时间时，返回最早的生效时刻（与官方客户端
/// `resolveStartPlanBalanceAvailability` 的 pending 判定一致）。
pub(super) fn pending_effective_at(value: &Value, now: SystemTime) -> Option<SystemTime> {
    let plans = value.pointer("/data/plans").and_then(Value::as_array)?;
    let mut times = Vec::new();
    let mut active = 0usize;
    for plan in plans {
        let status = plan.get("status").and_then(Value::as_str).unwrap_or("");
        if !status.eq_ignore_ascii_case("active") {
            continue;
        }
        active += 1;
        let starts_at = plan.get("starts_at").or_else(|| plan.get("startsAt"));
        match plan.get("entitlements").and_then(Value::as_array) {
            Some(rows) if !rows.is_empty() => {
                for row in rows {
                    let raw = row
                        .get("effective_at")
                        .or_else(|| row.get("effectiveAt"))
                        .or(starts_at);
                    times.push(unix_time(raw));
                }
            }
            _ => times.push(unix_time(starts_at)),
        }
    }
    if active == 0 || times.is_empty() {
        return None;
    }
    if times.iter().all(|at| at.is_some_and(|at| at > now)) {
        times.into_iter().flatten().min()
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub(super) struct BalanceOutcome {
    pub state: CreditsState,
    /// 服务端已有生效中的一次性活动礼包（含在其他电脑手动领取的），用于判定“已领取”。
    pub claimed_offer: bool,
}

/// 生效套餐中是否包含非“每日签到”型礼包（一次性/周/月等）；
/// 每日免费的 Start Plan 权益周期是 `daily`，不算活动礼包已领取。
pub(super) fn has_active_offer_plan(value: &Value) -> bool {
    let Some(rows) = value.pointer("/data/plans").and_then(Value::as_array) else {
        return false;
    };
    rows.iter().any(|plan| {
        let status = plan.get("status").and_then(Value::as_str).unwrap_or("");
        if !status.eq_ignore_ascii_case("active") {
            return false;
        }
        plan.get("entitlements")
            .and_then(Value::as_array)
            .is_some_and(|entitlements| {
                entitlements.iter().any(|row| {
                    let period = row
                        .get("period")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    !period.is_empty() && !period.eq_ignore_ascii_case("daily")
                })
            })
    })
}

pub(super) fn fetch_balance(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<BalanceOutcome, FetchError> {
    let path = format!("{BALANCE_PATH}?app_version={version}");
    let value = get_json(version, token, mid, &path)?;
    let claimed_offer = has_active_offer_plan(&value);
    let state = if let Some(total) = balance_remaining(&value) {
        CreditsState::Ready(Credits {
            total,
            unlimited: false,
            updated_at: SystemTime::now(),
        })
    } else {
        let server_now =
            unix_time(value.pointer("/data/server_time")).unwrap_or_else(SystemTime::now);
        if let Some(at) = pending_effective_at(&value, server_now) {
            CreditsState::Pending(at)
        } else if value
            .pointer("/data/plans")
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.is_empty())
        {
            // 服务端明确返回空套餐列表：账号当前确实没有可用额度，按 0 展示而不是报“暂不可用”。
            CreditsState::Ready(Credits {
                total: 0.0,
                unlimited: false,
                updated_at: SystemTime::now(),
            })
        } else {
            CreditsState::Unavailable(
                "ZCode 未返回可读的套餐额度，请在客户端「设置 → 使用统计」查看。".into(),
            )
        }
    };
    Ok(BalanceOutcome {
        state,
        claimed_offer,
    })
}

pub(super) fn fetch_credits(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<CreditsState, FetchError> {
    fetch_balance(version, token, mid).map(|outcome| outcome.state)
}

pub(super) fn fetch_current_plan_ids(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<Vec<String>, FetchError> {
    let value = get_json(version, token, mid, CURRENT_PATH)?;
    Ok(active_plan_ids(&value))
}

pub(super) fn fetch_captcha_config(
    version: &str,
    token: &str,
    mid: Option<&str>,
) -> Result<CaptchaSpec, FetchError> {
    let value = get_json(version, token, mid, CLIENT_CONFIGS_PATH)?;
    parse_captcha_config(&value)
}

pub(super) fn report_activation(
    version: &str,
    token: &str,
    mid: Option<&str>,
    user_id: &str,
) -> Result<(), FetchError> {
    let timezone = client_timezone().unwrap_or_default();
    for element in ACTIVATION_EVENTS {
        let event_id = super::store::new_uuid_v4().unwrap_or_default();
        let body = json!({
            "event_id": event_id,
            "client_timezone": timezone,
            "client_language": "zh-CN",
            "element_name": element,
            "event_region": "app",
            "event_type": "view",
            "event_text": "",
            "event_extra_detail": {},
            "user_id": user_id,
            "screen_resolution": screen_resolution(),
            "app_version": version,
            "device_os_category": "windows",
            "device_os_version": "10.0",
            "device_mid": mid.unwrap_or(""),
            "mac_id": "",
            "marketing_params": "{}",
        });
        let (status, value) = post_json(version, token, mid, EVENT_REPORT_PATH, &body, TIMEOUT)?;
        classify_http(status, &value)?;
    }
    Ok(())
}

fn screen_resolution() -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    // SAFETY: 无指针参数，只读取主显示器像素尺寸。
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if width > 0 && height > 0 {
        format!("{width}x{height}")
    } else {
        "1920x1080".into()
    }
}

fn parse_receipt(value: &Value, offer: &ClaimOffer) -> ClaimReceipt {
    let plan = value.pointer("/data/plan");
    let plan_id = plan
        .and_then(|plan| str_field(plan, &["plan_id", "planId"]))
        .unwrap_or(&offer.plan_id)
        .to_string();
    let name = plan
        .and_then(|plan| str_field(plan, &["name"]))
        .unwrap_or(&offer.name)
        .to_string();
    let effective_at = plan.and_then(|plan| {
        unix_time(
            plan.get("entitlements")
                .and_then(Value::as_array)
                .and_then(|rows| rows.first())
                .and_then(|row| row.get("effective_at").or_else(|| row.get("effectiveAt")))
                .or_else(|| plan.get("effective_at").or_else(|| plan.get("effectiveAt"))),
        )
    });
    let ends_at =
        plan.and_then(|plan| unix_time(plan.get("ends_at").or_else(|| plan.get("endsAt"))));
    let total_units = plan
        .map(parse_grants)
        .filter(|grants| !grants.is_empty())
        .map(|grants| grants.iter().map(|grant| grant.units).sum())
        .unwrap_or_else(|| offer.total_units());
    ClaimReceipt {
        plan_id,
        name,
        source: offer.source,
        effective_at,
        ends_at,
        total_units,
    }
}

fn classify_claim(
    status: u16,
    value: &Value,
    offer: &ClaimOffer,
) -> Result<ClaimDecision, FetchError> {
    if matches!(status, 401 | 403) {
        return Err(FetchError::NeedsLogin);
    }
    if status == 429 {
        return Err(FetchError::RateLimited);
    }
    if !(200..300).contains(&status) {
        return Err(FetchError::Unavailable);
    }
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
    match code {
        0 => {
            if !value.pointer("/data/plan").is_some_and(Value::is_object) {
                return Ok(ClaimDecision::NotAvailable(
                    "服务端未确认套餐对象，请在 ZCode 客户端核对。".into(),
                ));
            }
            Ok(ClaimDecision::Claimed(parse_receipt(value, offer)))
        }
        1003 => Ok(ClaimDecision::AlreadyClaimed),
        1001 => Ok(ClaimDecision::NotAvailable("该礼包不存在或已下架。".into())),
        1002 => Ok(ClaimDecision::NotAvailable("活动未开始或已结束。".into())),
        1004 => Ok(ClaimDecision::NotAvailable(
            "当前账号或客户端版本不在活动范围。".into(),
        )),
        1005 => Ok(ClaimDecision::NotAvailable(
            "本轮名额或领取次数已用完。".into(),
        )),
        3007 => Ok(ClaimDecision::CaptchaRejected),
        3001 => Ok(ClaimDecision::NotAvailable(
            "领取参数未通过校验，请在 ZCode 客户端领取。".into(),
        )),
        401 | 1006 => Err(FetchError::NeedsLogin),
        _ => Ok(ClaimDecision::NotAvailable(
            "服务端未确认领取成功，请在 ZCode 客户端核对。".into(),
        )),
    }
}

pub(super) fn submit_claim(
    version: &str,
    token: &str,
    mid: Option<&str>,
    offer: &ClaimOffer,
    captcha_param: Option<&str>,
    captcha_region: Option<&str>,
) -> Result<ClaimDecision, FetchError> {
    let request_id = super::store::new_uuid_v4().unwrap_or_default();
    let timezone = client_timezone();
    let mut owned = headers(version, token, mid, &request_id, timezone.as_deref());
    owned.push(("Content-Type".into(), "application/json".into()));
    if let Some(param) = captcha_param
        .map(str::trim)
        .filter(|param| !param.is_empty())
    {
        owned.push(("X-Aliyun-Captcha-Verify-Param".into(), param.to_string()));
        if let Some(region) = captcha_region
            .map(str::trim)
            .filter(|region| !region.is_empty())
        {
            owned.push(("X-Aliyun-Captcha-Verify-Region".into(), region.to_string()));
        }
    }
    let body = json!({ "plan_id": offer.plan_id });
    let response = request_json(
        "POST",
        &format!("{ORIGIN}{CLAIM_PATH}"),
        &owned,
        Some(&body),
        CLAIM_TIMEOUT,
    )?;
    let value = json_body(&response)?;
    classify_claim(response.status, &value, offer)
}

pub(super) fn confirm_marketing(
    version: &str,
    token: &str,
    mid: Option<&str>,
    campaign_id: &str,
) -> Result<(), FetchError> {
    let body = json!({ "campaign_id": campaign_id, "action_type": "confirm" });
    let (status, value) = post_json(version, token, mid, MARKETING_ACTION_PATH, &body, TIMEOUT)?;
    classify_http(status, &value)?;
    Ok(())
}

#[cfg(test)]
mod tests;
