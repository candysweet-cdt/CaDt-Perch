//! Antigravity 桌面账号额度：调用 daily-cloudcode-pa.googleapis.com 的 v1internal 接口，
//! 解析模型组与时间窗口的剩余比例；探测失败降级为暂不可用，不影响账号切换。

use super::{
    PlatformError, desktop_oauth,
    desktop_store::{self, AccountStore},
};
use crate::core::{
    clock, http,
    model::{CreditsState, Usage, UsageWindow},
};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

const BASE: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:";
const USER_AGENT: &str = "antigravity/2.38.0";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchError {
    Unauthorized,
    Transport,
    Status(u16),
    Format,
    Location,
}

#[derive(Clone, Debug)]
struct Entry {
    group: String,
    window: String,
    percent: f64,
    reset: Option<SystemTime>,
}

fn token_headers(credentials: &Value, body: &str) -> Result<(String, String), FetchError> {
    let access = desktop_store::access_token(credentials);
    if access.is_empty() {
        return Err(FetchError::Unauthorized);
    }
    Ok((format!("Bearer {access}"), body.to_owned()))
}

fn call(credentials: &Value, method: &str, body: &Value) -> Result<Value, FetchError> {
    let payload = body.to_string();
    let (authorization, payload) = token_headers(credentials, &payload)?;
    let url = format!("{BASE}{method}");
    let response = http::request(
        "POST",
        &url,
        &[
            ("Authorization", &authorization),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("User-Agent", USER_AGENT),
        ],
        Some(payload.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| FetchError::Transport)?;
    match response.status {
        200..=299 => serde_json::from_slice(&response.body).map_err(|_| FetchError::Format),
        401 | 403 => Err(FetchError::Unauthorized),
        status => Err(FetchError::Status(status)),
    }
}

fn parse_reset(value: Option<&Value>) -> Option<SystemTime> {
    value.and_then(Value::as_str).and_then(clock::parse_rfc3339)
}

fn parse_groups(value: &Value) -> Vec<Entry> {
    let mut entries = Vec::new();
    let Some(groups) = value.get("groups").and_then(Value::as_array) else {
        return entries;
    };
    for group in groups {
        let name = group
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let label = ["window", "displayName", "bucketId"]
                .iter()
                .find_map(|key| bucket.get(*key).and_then(Value::as_str))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .unwrap_or("默认窗口")
                .to_owned();
            let reset = parse_reset(bucket.get("resetTime"));
            let fraction = bucket.get("remainingFraction").and_then(Value::as_f64);
            let percent = match fraction {
                Some(fraction) => (fraction * 100.0).clamp(0.0, 100.0),
                // proto 语义：缺失 remainingFraction 但有 resetTime 视为已耗尽。
                None if reset.is_some() => 0.0,
                None => continue,
            };
            entries.push(Entry {
                group: name.clone(),
                window: label,
                percent,
                reset,
            });
        }
    }
    entries
}

fn parse_models(value: &Value) -> Vec<Entry> {
    let mut entries = Vec::new();
    let Some(models) = value.get("models").and_then(Value::as_object) else {
        return entries;
    };
    for (key, model) in models {
        let Some(info) = model.get("quotaInfo").filter(|v| v.is_object()) else {
            continue;
        };
        let reset = parse_reset(info.get("resetTime"));
        let fraction = info.get("remainingFraction").and_then(Value::as_f64);
        let percent = match fraction {
            Some(fraction) => (fraction * 100.0).clamp(0.0, 100.0),
            None if reset.is_some() => 0.0,
            None => continue,
        };
        let name = model
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or(key);
        entries.push(Entry {
            group: name.to_owned(),
            window: String::new(),
            percent,
            reset,
        });
    }
    entries
}

fn check_location(value: &Value) -> Result<(), FetchError> {
    let restricted = value
        .get("ineligibleTiers")
        .and_then(Value::as_array)
        .is_some_and(|tiers| {
            tiers.iter().any(|tier| {
                tier.get("reasonCode")
                    .and_then(Value::as_str)
                    .is_some_and(|code| code.eq_ignore_ascii_case("UNSUPPORTED_LOCATION"))
            })
        });
    if restricted {
        Err(FetchError::Location)
    } else {
        Ok(())
    }
}

/// 与 codex-tools 默认口径一致：有 Gemini 组时只显示 Gemini 组，否则显示全部。
fn prefer_gemini(entries: Vec<Entry>) -> Vec<Entry> {
    let gemini: Vec<Entry> = entries
        .iter()
        .filter(|e| e.group.to_ascii_lowercase().contains("gemini"))
        .cloned()
        .collect();
    if gemini.is_empty() { entries } else { gemini }
}

/// 文本行与结构化窗口；`exhausted` 单独返回，不借文本传递。
struct Rendered {
    lines: Vec<String>,
    windows: Vec<UsageWindow>,
    exhausted: bool,
}

fn render_parts(entries: &[Entry], now: SystemTime) -> Rendered {
    let now_secs = clock::unix_secs(now);
    let mut lines = Vec::new();
    let mut windows = Vec::new();
    let mut exhausted = false;
    let mut seen = std::collections::BTreeSet::new();
    for entry in entries {
        if !seen.insert((entry.group.clone(), entry.window.clone())) {
            continue;
        }
        let label = if entry.group.is_empty() {
            if entry.window.is_empty() {
                "Antigravity".to_owned()
            } else {
                entry.window.clone()
            }
        } else if entry.window.is_empty() {
            entry.group.clone()
        } else {
            format!("{} · {}", entry.group, entry.window)
        };
        let reset_secs = entry.reset.map(clock::unix_secs);
        // 窗口长度只认已知的两种写法；其它保持未知，不影响展示。
        let seconds = match entry.window.as_str() {
            "5h" => Some(18_000),
            "weekly" => Some(604_800),
            _ => None,
        };
        if reset_secs.is_some_and(|reset| reset <= now_secs) {
            lines.push(format!("{label}：窗口已重置，刷新后更新"));
            windows.push(UsageWindow {
                label,
                line: lines.len() - 1,
                remaining_percent: Some(entry.percent),
                seconds,
                ..Default::default()
            });
            continue;
        }
        if entry.percent <= 1.0 {
            exhausted = true;
        }
        let reset_text = entry
            .reset
            .and_then(clock::local_datetime)
            .map(|time| format!(" · {time} 重置"))
            .unwrap_or_default();
        windows.push(UsageWindow {
            label: label.clone(),
            line: lines.len(),
            remaining_percent: Some(entry.percent),
            seconds,
            resets_at: entry.reset,
            ..Default::default()
        });
        lines.push(format!("{label}：剩余 {:.0}%{reset_text}", entry.percent));
    }
    Rendered {
        lines,
        windows,
        exhausted,
    }
}

#[cfg(test)]
fn render(entries: &[Entry], now: SystemTime) -> (Vec<String>, bool) {
    let rendered = render_parts(entries, now);
    (rendered.lines, rendered.exhausted)
}

fn query(credentials: &Value) -> Result<Rendered, FetchError> {
    let assist = call(
        credentials,
        "loadCodeAssist",
        &json!({"metadata": {"ideType": "ANTIGRAVITY"}}),
    )?;
    check_location(&assist)?;
    let mut entries = call(credentials, "retrieveUserQuotaSummary", &json!({}))
        .map(|value| parse_groups(&value))
        .unwrap_or_default();
    if entries.is_empty() {
        entries = call(credentials, "fetchAvailableModels", &json!({}))
            .map(|value| parse_models(&value))
            .unwrap_or_default();
    }
    if entries.is_empty() {
        return Err(FetchError::Format);
    }
    Ok(render_parts(&prefer_gemini(entries), SystemTime::now()))
}

pub(crate) fn refresh_credits(
    store: &AccountStore,
    id: &str,
) -> Result<CreditsState, PlatformError> {
    let (_, mut credentials) = store.read_account(id)?;
    let expiring = desktop_store::token_expiry(&credentials)
        .is_some_and(|at| at <= SystemTime::now() + Duration::from_secs(60));
    if expiring {
        match desktop_oauth::renew(store, id, &credentials) {
            Ok(updated) => credentials = updated,
            Err(_) => return Ok(CreditsState::NeedsLogin),
        }
    }
    let mut result = query(&credentials);
    if matches!(result, Err(FetchError::Unauthorized)) {
        match desktop_oauth::renew(store, id, &credentials) {
            Ok(updated) => {
                credentials = updated;
                result = query(&credentials);
            }
            Err(_) => return Ok(CreditsState::NeedsLogin),
        }
    }
    Ok(match result {
        Ok(rendered) => {
            let now = SystemTime::now();
            CreditsState::Usage(Usage {
                lines: rendered.lines,
                windows: rendered.windows,
                observed_at: now,
                valid_until: now + Duration::from_secs(300),
                exhausted: rendered.exhausted,
            })
        }
        Err(FetchError::Unauthorized) => CreditsState::NeedsLogin,
        Err(FetchError::Location) => {
            CreditsState::Unavailable("当前地区不支持 Antigravity 额度查询。".into())
        }
        Err(_) => CreditsState::Unavailable("额度接口暂时不可用，请稍后重试。".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_groups_prefers_gemini_and_marks_exhaustion() {
        let value = json!({
            "groups": [
                {"displayName": "Gemini Models", "buckets": [
                    {"window": "5h", "remainingFraction": 0.8, "resetTime": "2096-01-01T00:00:00Z"},
                    {"window": "weekly", "resetTime": "2096-01-08T00:00:00Z"}
                ]},
                {"displayName": "Claude and GPT models", "buckets": [
                    {"window": "5h", "remainingFraction": 0.5}
                ]}
            ]
        });
        let entries = prefer_gemini(parse_groups(&value));
        assert_eq!(entries.len(), 2);
        let (lines, exhausted) = render(&entries, SystemTime::now());
        assert!(exhausted);
        assert!(lines[0].contains("剩余 80%"));
        assert!(lines[1].contains("剩余 0%"));
    }

    #[test]
    fn detects_unsupported_location() {
        let value = json!({"ineligibleTiers": [{"reasonCode": "UNSUPPORTED_LOCATION"}]});
        assert_eq!(check_location(&value), Err(FetchError::Location));
        assert_eq!(check_location(&json!({})), Ok(()));
    }

    #[test]
    fn falls_back_to_models_map() {
        let value = json!({
            "models": {
                "gemini-3-pro": {"displayName": "Gemini 3 Pro", "quotaInfo": {"remainingFraction": 0.25}}
            }
        });
        let entries = parse_models(&value);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].percent, 25.0);
    }
}
