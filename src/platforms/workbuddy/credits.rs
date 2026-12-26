//! WorkBuddy 积分/签到协议：通过客户端自带的 Electron 运行时执行内嵌 JS 助手。
//! 任何探测或调用失败都降级为“暂不可用”，不弹错、不打断切号；超时 12 秒。

use super::paths::Payload;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

const HELPER_SOURCE: &str = include_str!("helper.cjs");
const HELPER_TIMEOUT: Duration = Duration::from_secs(12);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const MODE_PHONES: &str = "phones";
pub const MODE_NAMES: &str = "names";
/// 同一时间只跑一个 Electron 助手，避免并发子进程抢占客户端运行时资源。
static HELPER_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CreditResult {
    Amount(f64),
    Unlimited,
    RateLimited,
    NeedsLogin,
    Unavailable,
}

impl CreditResult {
    fn from_value(value: &Value) -> Self {
        match value["status"].as_str() {
            Some("ok") => value["credits"]
                .as_f64()
                .filter(|credits| credits.is_finite() && *credits >= 0.0)
                .map(Self::Amount)
                .unwrap_or(Self::Unavailable),
            Some("unlimited") => Self::Unlimited,
            Some("limited") => Self::RateLimited,
            Some("needs_login") => Self::NeedsLogin,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckinResult {
    Available,
    Claimed,
    Inactive,
    RateLimited,
    NeedsLogin,
    Unavailable,
}

impl CheckinResult {
    fn from_status(status: Option<&str>) -> Self {
        match status {
            Some("available") => Self::Available,
            Some("claimed") => Self::Claimed,
            Some("inactive") => Self::Inactive,
            Some("limited") => Self::RateLimited,
            Some("needs_login") => Self::NeedsLogin,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    Claimed,
    AlreadyClaimed,
    RateLimited,
    NeedsLogin,
    Unavailable,
}

fn run_helper(payload: &Payload, fields: &Value, mode: &str) -> Value {
    let _guard = HELPER_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if fields.as_object().is_none_or(|map| map.is_empty()) || !payload.executable.is_file() {
        return json!({});
    }
    let mut command = Command::new(&payload.executable);
    command
        .arg("-e")
        .arg(HELPER_SOURCE)
        .arg("workbuddy-reader")
        .arg(&payload.modules)
        .arg(mode)
        .env("ELECTRON_RUN_AS_NODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    // 助手用 Node 的 fetch 访问接口，不经过栖木的 WinHTTP 客户端；
    // 跟随系统代理时把解析出的代理地址交给它，直连时不设置，保持默认直连。
    if crate::core::http::current_proxy_route() == crate::core::settings::ProxyRoute::System
        && let Some(domain) = fields
            .as_object()
            .and_then(|map| map.values().next())
            .and_then(|field| field.get("domain"))
            .and_then(Value::as_str)
        && let Some(proxy) =
            crate::core::http::system_proxy_url(&format!("https://{}", domain.trim()))
    {
        command.env("CADT_WORKBUDDY_PROXY", proxy);
    } else {
        command.env_remove("CADT_WORKBUDDY_PROXY");
    }
    let Ok(mut child) = command.spawn() else {
        return json!({});
    };
    if let Some(mut input) = child.stdin.take()
        && let Ok(bytes) = serde_json::to_vec(fields)
    {
        let _ = input.write_all(&bytes);
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < HELPER_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(30));
            }
            _ => {
                let _ = child.kill();
                break;
            }
        }
    }
    child
        .wait_with_output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice(&output.stdout).ok())
        .unwrap_or_else(|| json!({}))
}

/// 解密手机号/昵称字段：`mode` 为 `phones` 或 `names`，返回 账号键 → 明文字符串。
pub fn decrypt_fields(payload: &Payload, fields: &Value, mode: &str) -> BTreeMap<String, String> {
    let result = run_helper(payload, fields, mode);
    result
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 查询积分。`fields` 为 账号键 → 网络字段，返回值缺项视为暂不可用。
pub fn fetch_credits(payload: &Payload, fields: &Value) -> BTreeMap<String, CreditResult> {
    let result = run_helper(payload, fields, "credits");
    result
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), CreditResult::from_value(value)))
                .collect()
        })
        .unwrap_or_default()
}

/// 查询今日签到状态。
pub fn fetch_checkin(payload: &Payload, fields: &Value) -> BTreeMap<String, CheckinResult> {
    let result = run_helper(payload, fields, "checkin-status");
    result
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        CheckinResult::from_status(value["status"].as_str()),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 只提交一次签到；不在此处额外读回或重试。
pub fn claim_daily(payload: &Payload, fields: &Value) -> BTreeMap<String, ClaimStatus> {
    let result = run_helper(payload, fields, "checkin-claim");
    result
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    let status = match value["status"].as_str() {
                        Some("claimed") => ClaimStatus::Claimed,
                        Some("already_claimed") => ClaimStatus::AlreadyClaimed,
                        Some("needs_login") => ClaimStatus::NeedsLogin,
                        Some("limited") => ClaimStatus::RateLimited,
                        _ => ClaimStatus::Unavailable,
                    };
                    (key.clone(), status)
                })
                .collect()
        })
        .unwrap_or_default()
}
