use super::*;
use crate::core::platform::RetryReason;
use crate::platforms::codex::{
    FIVE_HOUR_WINDOW_SECS,
    account_store::{WarmupRecord, now_ms_value},
};

fn status_reason(status: u16) -> String {
    let reason = match status {
        400 => "请求参数被拒绝",
        401 => "登录已失效",
        403 => "访问被拒绝",
        408 => "请求超时",
        429 => "请求受限或额度不足",
        500..=599 => "上游服务异常",
        _ => "接口返回异常",
    };
    format!("{reason}（HTTP {status}）")
}

fn query_reason(error: FetchError) -> String {
    match error {
        FetchError::Transport => "网络中断或超时".into(),
        FetchError::Format => "额度响应格式异常".into(),
        FetchError::Unauthorized => "登录验证失败".into(),
        FetchError::Status(code) => status_reason(code),
    }
}

enum Failure {
    /// 上游明确拒绝（4xx）；附带从错误响应 JSON 提取的简短原因（可能没有）。
    Rejected(u16, Option<String>),
    Invalid,
    Unknown(String),
}

/// 拒绝原因文案：`status_reason` 加上上游返回的简短说明，便于判断是哪个参数被拒。
fn rejected_reason(code: u16, detail: Option<String>) -> String {
    match detail {
        Some(detail) => format!("{}：{detail}", status_reason(code)),
        None => status_reason(code),
    }
}

/// 上游明确说「这个模型不适用于 ChatGPT 账号 / 不存在」时，换下一个候选模型是安全的；
/// 其它 400（参数错误、协议形态不对）换模型也没用，直接报给用户。
fn model_unsupported(code: u16, detail: Option<&str>) -> bool {
    if !matches!(code, 400 | 404) {
        return false;
    }
    let Some(detail) = detail else {
        return false;
    };
    let lower = detail.to_ascii_lowercase();
    lower.contains("model")
        && (lower.contains("not supported")
            || lower.contains("unsupported")
            || lower.contains("not available")
            || lower.contains("not found")
            || lower.contains("does not exist"))
}

fn outcome(response: Result<http::Response, http::HttpError>) -> Result<(), Failure> {
    use http::HttpError;
    let response = match response {
        Ok(r) => r,
        Err(HttpError::Transport) => return Err(Failure::Unknown("网络中断或超时".into())),
        Err(HttpError::TooLarge) => return Err(Failure::Unknown("响应超过大小上限".into())),
        Err(_) => return Err(Failure::Invalid),
    };
    let code = response.status;
    if matches!(code, 400 | 401 | 403 | 404 | 405 | 422 | 429) {
        let detail = http::error_detail(&response.body);
        return Err(Failure::Rejected(code, detail));
    }
    if !(200..300).contains(&code) {
        return Err(Failure::Unknown(status_reason(code)));
    }
    let body = String::from_utf8_lossy(&response.body);
    if warmup_completed(&body) {
        return Ok(());
    }
    let reason = if body.contains("response.failed") {
        "上游报告预热失败"
    } else if body.contains("response.incomplete") {
        "上游未完成生成"
    } else {
        "响应流缺少完成标记"
    };
    Err(Failure::Unknown(reason.into()))
}

fn protected(record: &WarmupRecord, now: u64) -> bool {
    let started = record.attempted_ms / 1000;
    let until = record
        .opened_reset_at
        .filter(|&at| at > started && at <= started.saturating_add(FIVE_HOUR_WINDOW_SECS + 300))
        .unwrap_or_else(|| started.saturating_add(FIVE_HOUR_WINDOW_SECS));
    now < until
}

const VERIFY_DELAY: Duration = Duration::from_secs(8);
const RESET_TOLERANCE: u64 = crate::platforms::codex::WARMUP_RESET_TOLERANCE_SECS;

fn valid_window(summary: &UsageSummary, now: u64) -> Option<Window> {
    summary.five_hour.filter(|w| {
        w.reset_at > now && w.reset_at <= now.saturating_add(FIVE_HOUR_WINDOW_SECS + 300)
    })
}

#[derive(Debug, PartialEq, Eq)]
enum WindowState {
    Active(u64),
    Idle,
}

#[derive(Debug, PartialEq)]
enum CheckError {
    Query(FetchError),
    Uncertain(&'static str),
}

impl CheckError {
    fn report(self, prefix: &str, suffix: &str) -> PlatformError {
        let (reason, detail) = match self {
            Self::Query(FetchError::Transport) => {
                (RetryReason::Network, "网络中断或超时".to_owned())
            }
            Self::Query(error) => {
                return PlatformError::Message(format!("{prefix}{}{suffix}", query_reason(error)));
            }
            Self::Uncertain(message) => (RetryReason::WarmupUncertain, message.to_owned()),
        };
        PlatformError::Retry(reason, format!("{prefix}{detail}{suffix}"))
    }
}

// 满额且两次重置时间都在约五小时后，并随实际查询间隔同步后移，才允许重新发送。
// 仅有时间变化可能是窗口切换、乱序响应或设备时钟跳变，不能据此解除保护。
fn verify_window(
    first: Window,
    observed: u64,
    reread: impl FnOnce() -> Result<(Window, u64), CheckError>,
) -> Result<WindowState, CheckError> {
    if first.used_percent > 0.0 {
        return Ok(WindowState::Active(first.reset_at));
    }
    let (second, now) = reread()?;
    if second.used_percent > 0.0 || second.reset_at.abs_diff(first.reset_at) <= RESET_TOLERANCE {
        return Ok(WindowState::Active(second.reset_at));
    }
    let elapsed = now.saturating_sub(observed);
    let full = |w: Window, at: u64| {
        w.used_percent == 0.0
            && w.reset_at.abs_diff(at.saturating_add(w.window_seconds)) <= RESET_TOLERANCE
    };
    if elapsed >= VERIFY_DELAY.as_secs()
        && elapsed <= 60
        && first.window_seconds == second.window_seconds
        && full(first, observed)
        && full(second, now)
        && second
            .reset_at
            .saturating_sub(first.reset_at)
            .abs_diff(elapsed)
            <= 2
    {
        return Ok(WindowState::Idle);
    }
    Err(CheckError::Uncertain(
        "两次查询的重置时间不一致，窗口未确认",
    ))
}

fn read_usage(auth: &Value) -> Result<UsageSummary, CheckError> {
    query_usage_retrying(auth).map_err(CheckError::Query)
}

fn confirm_window(
    auth: &Value,
    summary: &mut UsageSummary,
    observed: u64,
) -> Result<WindowState, CheckError> {
    let sample = |s: &UsageSummary, at| {
        valid_window(s, at).ok_or(CheckError::Uncertain("回查缺少有效的 5 小时窗口"))
    };
    verify_window(sample(summary, observed)?, observed, || {
        std::thread::sleep(VERIFY_DELAY);
        // 后续周额度检查也使用最新读数。
        *summary = read_usage(auth)?;
        let now = clock::unix_secs(SystemTime::now());
        Ok((sample(summary, now)?, now))
    })
}

fn matches_record(record: &WarmupRecord, window: Window) -> bool {
    record.succeeded
        && record
            .opened_reset_at
            .is_some_and(|at| at.abs_diff(window.reset_at) <= RESET_TOLERANCE)
}

pub(super) fn display_credits(
    summary: UsageSummary,
    record: Option<&WarmupRecord>,
    now: SystemTime,
) -> CreditsState {
    let now_secs = clock::unix_secs(now);
    let main = summary.five_hour;
    let mut credits = credits_from_summary(summary, now);
    let CreditsState::Usage(usage) = &mut credits else {
        return credits;
    };
    let active = record.filter(|r| protected(r, now_secs));
    for w in &mut usage.windows {
        if !w
            .seconds
            .is_some_and(|secs| crate::platforms::codex::window_near(secs, FIVE_HOUR_WINDOW_SECS))
            || w.remaining_percent != Some(100.0)
        {
            continue;
        }
        let Some(at) = w
            .resets_at
            .map(clock::unix_secs)
            .filter(|at| *at > now_secs)
        else {
            continue;
        };
        let primary = main.filter(|m| m.reset_at == at && Some(m.window_seconds) == w.seconds);
        if primary.is_some_and(|m| active.is_some_and(|r| matches_record(r, m))) {
            continue;
        }
        // 已明显进入窗口的读数保留真实服务端时间，刚查询得到的整段时长不启动本地倒计时。
        if at.saturating_add(60) < now_secs.saturating_add(w.seconds.unwrap_or_default())
            && at <= now_secs.saturating_add(FIVE_HOUR_WINDOW_SECS + 300)
        {
            continue;
        }
        w.resets_at = None;
        let note = if primary.is_some() && active.is_some() {
            "预热待确认"
        } else {
            "窗口未确认"
        };
        usage.lines[w.line] = format!("{}：剩余 100% · {note}", w.label);
    }
    credits
}

/// 手动和自动预热共用：先核对窗口状态，再发送固定最小请求；可能真实消耗额度。
pub(crate) fn warmup(store: &AccountStore, id: &str) -> Result<String, PlatformError> {
    let mut auth = fresh_auth(store, id)?;
    let mut usage = query_usage_retrying(&auth);
    if matches!(usage, Err(FetchError::Unauthorized)) {
        refresh(store, id, &mut auth)?;
        usage = query_usage_retrying(&auth);
    }
    let mut summary = match usage {
        Ok(summary) => summary,
        // 刷新后仍被拒绝：凭据已失效，标记需重新登录，避免自动预热反复重试。
        Err(FetchError::Unauthorized) => return Err(PlatformError::NotLoggedIn),
        Err(error) => {
            return Err(CheckError::Query(error).report("额度查询失败，", "，未发送预热。"));
        }
    };
    let now_secs = clock::unix_secs(SystemTime::now());
    let Some(window) = valid_window(&summary, now_secs) else {
        return Err(PlatformError::Retry(
            RetryReason::WarmupUncertain,
            "额度缺少有效的 5 小时窗口，未发送预热。".into(),
        ));
    };
    let previous = store.read_warmup(id)?.filter(|r| protected(r, now_secs));
    if let Some(record) = &previous {
        if record.attempted_ms / 1000 > now_secs.saturating_add(300) {
            return Err(PlatformError::Message(
                "系统时间早于预热记录，请校准时间，未重复发送。".into(),
            ));
        }
        if matches_record(record, window) {
            return Ok("本轮已预热，未重复发送。".into());
        }
    }
    if previous.is_some()
        || window.used_percent > 0.0
        || window.reset_at.saturating_add(60) < now_secs.saturating_add(window.window_seconds)
    {
        match confirm_window(&auth, &mut summary, now_secs)
            .map_err(|reason| reason.report("额度回查失败，", "，未发送预热。可再次点击复查。"))?
        {
            WindowState::Active(reset) => {
                if let Some(mut record) = previous {
                    record.succeeded = true;
                    record.opened_reset_at = Some(reset);
                    store.save_warmup(id, Some(record))?;
                }
                return Ok("5 小时窗口已在使用中，无需预热。".into());
            }
            // 旧版留下的未确认记录也适用。确认空闲后本次点击即可继续，不要求再点一次。
            WindowState::Idle => store.save_warmup(id, None)?,
        }
    }
    let now_secs = clock::unix_secs(SystemTime::now());
    if let Some(week) = summary.week
        && week.used_percent >= 100.0
        && (week.reset_at == 0 || week.reset_at > now_secs)
    {
        return Ok("本周额度已用尽，未发送预热请求。".into());
    }
    let session = secret_session()?;
    let version = install::VERSION;

    // 先持久化，避免发送后进程退出、回执丢失或重启造成重复扣费。
    let mut record = WarmupRecord {
        attempted_ms: now_ms_value(),
        ..Default::default()
    };
    store
        .save_warmup(id, Some(record.clone()))
        .map_err(|_| PlatformError::Message("无法保存预热记录，未发送请求。".into()))?;
    let mut failure = None;
    for (index, model) in WARMUP_MODELS.iter().enumerate() {
        let Some(body) = warmup_body(model) else {
            store.save_warmup(id, None)?;
            let message = if index == 0 {
                "无法生成预热请求，未发送。".to_owned()
            } else {
                format!("无法生成 {model} 的预热请求，未继续尝试。")
            };
            return Err(PlatformError::Message(message));
        };
        let headers = warmup_headers(
            &auth,
            version,
            session.clone(),
            crate::proxy::is_lite_model(model),
        );
        let response = http::request(
            "POST",
            RESPONSES_URL,
            &headers
                .iter()
                .map(|(name, value)| (*name, value.as_str()))
                .collect::<Vec<_>>(),
            Some(body.as_bytes()),
            Duration::from_secs(90),
        );
        match outcome(response) {
            Ok(()) => {
                failure = None;
                break;
            }
            Err(Failure::Unknown(reason)) => {
                failure = Some(reason);
                break;
            }
            Err(Failure::Rejected(401, _)) => {
                store.save_warmup(id, None)?;
                refresh(store, id, &mut auth)?;
                return Err(PlatformError::Retry(
                    RetryReason::WarmupIdle,
                    "预热被拒绝（HTTP 401），已刷新登录态，本次未重发。".into(),
                ));
            }
            Err(Failure::Rejected(code, detail))
                if model_unsupported(code, detail.as_deref())
                    && index + 1 < WARMUP_MODELS.len() =>
            {
                // 明确拒绝说明没有消耗额度：换下一个候选模型再试。
                continue;
            }
            Err(Failure::Rejected(code, detail)) => {
                store.save_warmup(id, None)?;
                return Err(PlatformError::Message(format!(
                    "预热{}。",
                    rejected_reason(code, detail)
                )));
            }
            Err(Failure::Invalid) => {
                store.save_warmup(id, None)?;
                return Err(PlatformError::Message("预热请求地址或请求头无效。".into()));
            }
        }
    }
    let request = failure.as_deref().unwrap_or("请求已完成");
    let verified = read_usage(&auth).and_then(|mut after| {
        confirm_window(&auth, &mut after, clock::unix_secs(SystemTime::now()))
    });
    let reset = match verified {
        Ok(WindowState::Active(reset)) => reset,
        Ok(WindowState::Idle) => {
            // 本次操作已发送过一次，释放保护但不在同一次操作中循环重发。
            store.save_warmup(id, None)?;
            return Err(PlatformError::Retry(
                RetryReason::WarmupIdle,
                format!("预热{request}，回查显示窗口仍空闲，可立即重新预热。"),
            ));
        }
        Err(detail) => {
            return Err(detail.report(
                &format!("预热{request}，额度回查失败，"),
                "。确认空闲后才重发。",
            ));
        }
    };
    record.succeeded = true;
    record.opened_reset_at = Some(reset);
    store.save_warmup(id, Some(record))?;
    Ok(match failure {
        Some(reason) => format!("预热{reason}，回查确认窗口已在使用，未重发。"),
        None => "预热已完成，5 小时窗口已开始计时。".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_model_scope_rejections_trigger_candidate_fallback() {
        assert!(model_unsupported(
            400,
            Some(
                "The 'gpt-5.6-sol' model is not supported when using Codex with a ChatGPT account."
            )
        ));
        assert!(model_unsupported(404, Some("model not found")));
        assert!(!model_unsupported(
            400,
            Some("Unsupported parameter: service_tier")
        ));
        assert!(!model_unsupported(
            400,
            Some("reasoning.context must be all_turns")
        ));
        assert!(!model_unsupported(403, Some("model not supported")));
        assert!(!model_unsupported(400, None));
    }

    #[test]
    fn network_and_unknown_are_distinct_from_rate_limiting() {
        let report = |error: CheckError| error.report("额度回查失败，", "。");
        assert!(matches!(
            report(CheckError::Query(FetchError::Transport)),
            PlatformError::Retry(RetryReason::Network, _)
        ));
        assert!(matches!(
            report(CheckError::Uncertain("窗口未确认")),
            PlatformError::Retry(RetryReason::WarmupUncertain, _)
        ));
        let limited = report(CheckError::Query(FetchError::Status(429)));
        assert!(matches!(limited, PlatformError::Message(_)));
        assert!(limited.to_string().contains("429"));
    }

    #[test]
    fn zero_usage_requires_a_fixed_reset_and_never_retries_the_post() {
        let first = Window {
            used_percent: 0.0,
            window_seconds: 18000,
            reset_at: 19000,
        };
        assert_eq!(
            verify_window(first, 1000, || Ok((first, 1008))),
            Ok(WindowState::Active(19000))
        );
        let sliding = Window {
            reset_at: 19008,
            ..first
        };
        assert_eq!(
            verify_window(first, 1000, || Ok((sliding, 1008))),
            Ok(WindowState::Idle)
        );
        let unexpected = Window {
            reset_at: 19030,
            ..first
        };
        assert!(verify_window(first, 1000, || Ok((unexpected, 1008))).is_err());
        assert!(
            verify_window(first, 1000, || Err(CheckError::Query(
                FetchError::Transport
            )))
            .is_err()
        );
        let used = Window {
            used_percent: 0.1,
            ..first
        };
        assert_eq!(
            verify_window(used, 1000, || panic!("已有用量无需再查")),
            Ok(WindowState::Active(19000))
        );
    }

    #[test]
    fn only_consistent_full_idle_windows_release_the_guard() {
        let first = Window {
            used_percent: 0.0,
            window_seconds: 18000,
            reset_at: 19000,
        };
        let check = |second, now| verify_window(first, 1000, || Ok((second, now)));
        let shifted = Window {
            reset_at: 19009,
            ..first
        };
        assert_eq!(check(shifted, 1009), Ok(WindowState::Idle));
        assert!(check(shifted, 1001).is_err());
        assert!(check(shifted, 990).is_err());
        assert!(
            check(
                Window {
                    reset_at: 18990,
                    ..first
                },
                1009
            )
            .is_err()
        );
        assert!(
            check(
                Window {
                    window_seconds: 17999,
                    ..shifted
                },
                1009
            )
            .is_err()
        );
        assert_eq!(
            check(
                Window {
                    used_percent: 0.1,
                    ..shifted
                },
                1009
            ),
            Ok(WindowState::Active(19009))
        );
        assert!(verify_window(first, 1200, || Ok((shifted, 1209))).is_err());
    }

    #[test]
    fn refresh_does_not_restart_a_sliding_countdown() {
        let mut record = WarmupRecord {
            attempted_ms: 1_000_000,
            succeeded: true,
            opened_reset_at: Some(19000),
        };
        let display = |record: &WarmupRecord, reset_at| {
            let window = Window {
                used_percent: 0.0,
                window_seconds: 18000,
                reset_at,
            };
            let summary = UsageSummary {
                windows: vec![window],
                five_hour: Some(window),
                ..Default::default()
            };
            let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1100);
            let CreditsState::Usage(usage) = display_credits(summary, Some(record), now) else {
                panic!("缺少额度")
            };
            usage
        };
        assert!(display(&record, 19000).windows[0].resets_at.is_some());
        let moved = display(&record, 19100);
        assert!(moved.windows[0].resets_at.is_none());
        assert!(moved.lines[0].contains("预热待确认"));
        record.succeeded = false;
        assert!(display(&record, 19100).windows[0].resets_at.is_none());
    }

    #[test]
    fn additional_windows_do_not_activate_the_main_quota() {
        let summary = parse_usage(
            &json!({"additional_rate_limits":[{"rate_limit":{"primary_window":{
                "limit_window_seconds":18000,"reset_at":19000,"used_percent":2.0
            }}}]}),
        )
        .unwrap();
        assert!(summary.five_hour.is_none());
        assert_eq!(summary.windows.len(), 1);
    }

    #[test]
    fn pending_survives_restart_and_expires_after_one_window() {
        let record = WarmupRecord {
            attempted_ms: 1_000_000,
            ..Default::default()
        };
        let saved = serde_json::to_vec(&record).unwrap();
        let loaded = serde_json::from_slice(&saved).unwrap();
        // 回拨系统时间不能绕过尚未确认的请求。
        assert!(protected(&loaded, 500));
        assert!(protected(&loaded, 1001));
        assert!(protected(&loaded, 18999));
        assert!(!protected(&loaded, 19000));
        let confirmed = WarmupRecord {
            succeeded: true,
            opened_reset_at: Some(18960),
            ..loaded
        };
        assert!(protected(&confirmed, 18959));
        assert!(!protected(&confirmed, 18960));
    }

    #[test]
    fn only_definite_rejections_release_the_guard() {
        let reply = |status| {
            Ok(http::Response {
                status,
                body: b"unfinished".to_vec(),
                location: None,
            })
        };
        for status in [400, 401, 403, 429] {
            assert!(
                matches!(outcome(reply(status)), Err(Failure::Rejected(code, _)) if code == status)
            );
            assert!(status_reason(status).contains(&status.to_string()));
        }
        // 上游错误 JSON 里的简短原因随拒绝结果带出，供用户判断是哪个参数被拒。
        let rejected = outcome(Ok(http::Response {
            status: 400,
            body: br#"{"detail":"Unsupported parameter: service_tier"}"#.to_vec(),
            location: None,
        }));
        assert!(matches!(
            rejected,
            Err(Failure::Rejected(400, Some(ref detail)))
                if detail == "Unsupported parameter: service_tier"
        ));
        let Err(Failure::Rejected(code, detail)) = rejected else {
            panic!("应保留拒绝原因为 Rejected");
        };
        assert!(rejected_reason(code, detail).contains("Unsupported parameter: service_tier"));
        for status in [200, 408, 502, 503] {
            assert!(
                matches!(outcome(reply(status)),Err(Failure::Unknown(reason)) if !reason.contains("unfinished"))
            );
        }
        assert!(matches!(
            outcome(Err(http::HttpError::Transport)),
            Err(Failure::Unknown(_))
        ));
    }
}
