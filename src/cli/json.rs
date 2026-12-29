//! `--json` 的输出结构。只含平台、别名、按设置脱敏的联系方式与状态数值：
//! 不含账号内部 id，也不含任何凭据。

use std::time::SystemTime;

use serde_json::{Value, json};

use crate::analysis::Snapshot;
use crate::core::{
    clock,
    history::Chart,
    model::{CheckinState, CreditsState, PlatformId},
    platform::PlatformError,
};

use super::{
    output::USAGE,
    query::{Detected, PlatformRows, PlatformStatus, Status},
};

/// 命令没有执行成功；标准输出只有这一份 JSON。
pub(crate) fn failure(error: &str) -> Value {
    json!({ "ok": false, "error": error })
}

/// 用法错误：`exit_code` 固定为 2，用法说明本身走标准错误。
pub(crate) fn usage_failure(error: &str) -> Value {
    json!({ "ok": false, "error": error, "exit_code": USAGE })
}

pub(crate) fn list(platforms: &[PlatformRows]) -> Value {
    json!({
        "ok": true,
        "command": "list",
        "platforms": platforms
            .iter()
            .map(|group| json!({
                "platform": group.platform.key(),
                "error": group.error,
                "accounts": group
                    .rows
                    .iter()
                    .map(|row| json!({
                        "index": row.index,
                        "label": row.account.label.trim(),
                        "detail": row.detail,
                        "current": row.account.current,
                        "frozen": row.frozen,
                    }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

pub(crate) fn status(platforms: &[PlatformStatus], now: SystemTime) -> Value {
    json!({
        "ok": true,
        "command": "status",
        "platforms": platforms
            .iter()
            .map(|group| json!({
                "platform": group.platform.key(),
                "error": group.error,
                "accounts": group
                    .statuses
                    .iter()
                    .map(|status| account(status, now))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

fn account(status: &Status, now: SystemTime) -> Value {
    json!({
        "index": status.row.index,
        "label": status.row.account.label.trim(),
        "detail": status.row.detail,
        "current": status.row.account.current,
        "frozen": status.row.frozen,
        "credits": credits(&status.credits),
        "checkin": checkin(&status.checkin),
        // 平台不支持活动套餐时为 null，与“可领 0 个”区分开。
        "claimable_offers": match &status.offers {
            Ok(offers) => offers
                .iter()
                .filter(|offer| offer.claimable_at(now))
                .count()
                .into(),
            Err(_) => Value::Null,
        },
    })
}

fn credits(credits: &Result<CreditsState, PlatformError>) -> Value {
    match credits {
        Ok(CreditsState::Ready(credits)) if credits.unlimited => {
            json!({ "state": "ready", "unlimited": true, "total": 0.0 })
        }
        Ok(CreditsState::Ready(credits)) => json!({
            "state": "ready",
            "unlimited": false,
            "total": credits.total,
        }),
        Ok(CreditsState::Usage(usage)) => json!({
            "state": "usage",
            "lines": usage.lines,
            "exhausted": usage.exhausted,
            "windows": usage
                .windows
                .iter()
                .map(|window| json!({
                    "label": window.label,
                    "remaining_percent": window.remaining_percent,
                    "unlimited": window.unlimited,
                    // Claude 官方口径展示“已用 N%”。
                    "show_used": window.show_used,
                    "resets_at": window.resets_at.map(clock::unix_secs),
                }))
                .collect::<Vec<_>>(),
        }),
        Ok(CreditsState::Pending(at)) => json!({
            "state": "pending",
            "until": clock::unix_secs(*at),
        }),
        Ok(CreditsState::NeedsLogin) => json!({ "state": "needs_login" }),
        Ok(CreditsState::Unknown) => json!({ "state": "unknown" }),
        Ok(CreditsState::Unavailable(reason)) => json!({
            "state": "unavailable",
            "reason": reason,
        }),
        Err(error) => json!({ "state": "error", "error": error.to_string() }),
    }
}

fn checkin(checkin: &Result<CheckinState, PlatformError>) -> Value {
    match checkin {
        Ok(CheckinState::Available) => json!("available"),
        Ok(CheckinState::Claimed) => json!("claimed"),
        Ok(CheckinState::Unavailable) => json!("unavailable"),
        Ok(CheckinState::Unknown) => json!("unknown"),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

pub(crate) fn detect(results: &[Detected]) -> Value {
    json!({
        "ok": true,
        "command": "detect",
        "platforms": results
            .iter()
            .map(|item| {
                let key = item.platform.key();
                match &item.result {
                    Ok(found) => json!({
                        "platform": key,
                        "installed": true,
                        "version": found.version,
                        "running": found.running,
                        "error": null,
                    }),
                    Err(PlatformError::NotInstalled) => json!({
                        "platform": key,
                        "installed": false,
                        "version": "",
                        "running": false,
                        "error": null,
                    }),
                    Err(error) => json!({
                        "platform": key,
                        "installed": null,
                        "version": "",
                        "running": false,
                        "error": error.to_string(),
                    }),
                }
            })
            .collect::<Vec<_>>(),
    })
}

/// 只取按费用排好序的前 `top` 项；会话内部标识不输出。
pub(crate) fn usage(snapshot: &Snapshot, top: usize) -> Value {
    json!({
        "ok": true,
        "command": "usage",
        "generated_at": snapshot.generated_at,
        "total_cost_usd": snapshot.total_cost,
        "total_tokens": snapshot.total_tokens,
        "session_count": snapshot.session_count,
        "unpriced_events": snapshot.unpriced_events,
        "cache_hit_percent":snapshot.report.totals.hit_rate(),
        "cache_saved_usd":snapshot.report.totals.saved_usd,
        "days":snapshot.report.days,
        "weeks":snapshot.report.weeks,
        "months":snapshot.report.months,
        "models":snapshot.report.models.iter().take(top).collect::<Vec<_>>(),
        "sources": snapshot
            .sources
            .iter()
            .map(|source| json!({
                "source": source.source.label(),
                "sessions": source.sessions,
                "tokens": source.tokens,
                "cost_usd": source.cost_usd,
            }))
            .collect::<Vec<_>>(),
        "projects": snapshot
            .projects
            .iter()
            .take(top)
            .map(|project| json!({
                "project": project.project,
                "sessions": project.sessions,
                "tokens": project.tokens,
                "cost_usd": project.cost_usd,
            }))
            .collect::<Vec<_>>(),
        "sessions": snapshot
            .sessions
            .iter()
            .take(top)
            .map(|session| json!({
                "source": session.source.label(),
                "project": session.project,
                "model": session.model,
                "tokens": session.tokens,
                "cost_usd": session.cost_usd,
            }))
            .collect::<Vec<_>>(),
    })
}

pub(crate) fn history(platform: PlatformId, chart: &Chart) -> Value {
    json!({
        "ok": true,
        "command": "history",
        "platform": platform.key(),
        "from": chart.from,
        "to": chart.to,
        "dropped": chart.dropped,
        "series": chart
            .series
            .iter()
            .enumerate()
            .map(|(index, series)| json!({
                "label": series.label,
                "summary": chart.summary.get(index),
                "points": series
                    .points
                    .iter()
                    .map(|(at, value)| json!([at, value]))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::history::Series;
    use crate::core::{
        model::{Account, AccountSource, Credits, Edition, PlatformKind, Usage},
        platform::Installation,
    };
    use std::time::{Duration, UNIX_EPOCH};

    fn row(id: &str, label: &str) -> super::super::query::Row {
        super::super::query::Row {
            account: Account {
                id: id.to_owned(),
                label: label.to_owned(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: AccountSource::Desktop,
                auth_platform: None,
            },
            index: 1,
            frozen: true,
            name: label.to_owned(),
            detail: String::new(),
        }
    }

    fn one_status(id: &str, credits: CreditsState) -> Status {
        Status {
            row: row(id, "甲"),
            credits: Ok(credits),
            checkin: Ok(CheckinState::Claimed),
            offers: Err(PlatformError::Unavailable),
        }
    }

    #[test]
    fn list_and_status_never_expose_internal_ids() {
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let text = serde_json::to_string(&list(&[PlatformRows {
            platform,
            rows: vec![row("secret-id-123", "甲")],
            error: None,
        }]))
        .unwrap();
        assert!(!text.contains("secret-id-123"), "{text}");
        let text = serde_json::to_string(&super::status(
            &[PlatformStatus {
                platform,
                statuses: vec![one_status(
                    "secret-id-123",
                    CreditsState::Ready(Credits {
                        total: 12.5,
                        unlimited: false,
                        updated_at: UNIX_EPOCH,
                    }),
                )],
                error: None,
            }],
            UNIX_EPOCH,
        ))
        .unwrap();
        assert!(!text.contains("secret-id-123"), "{text}");
        assert!(text.contains(r#""state":"ready""#), "{text}");
        assert!(text.contains(r#""claimable_offers":null"#), "{text}");
    }

    #[test]
    fn credits_carry_state_reason_and_windows() {
        let unavailable = credits(&Ok(CreditsState::Unavailable(
            "额度接口暂时不可用".to_owned(),
        )));
        assert_eq!(unavailable["state"], "unavailable");
        assert_eq!(unavailable["reason"], "额度接口暂时不可用");
        assert_eq!(
            credits(&Ok(CreditsState::NeedsLogin))["state"],
            "needs_login"
        );
        assert_eq!(credits(&Ok(CreditsState::Unknown))["state"], "unknown");
        let error = credits(&Err(PlatformError::RateLimited));
        assert_eq!(error["state"], "error");
        let usage = credits(&Ok(CreditsState::Usage(Usage {
            lines: vec!["5 小时窗口：剩余 80%".to_owned()],
            windows: Vec::new(),
            observed_at: UNIX_EPOCH,
            valid_until: UNIX_EPOCH + Duration::from_secs(60),
            exhausted: true,
        })));
        assert_eq!(usage["state"], "usage");
        assert_eq!(usage["exhausted"], true);
        assert_eq!(usage["lines"][0], "5 小时窗口：剩余 80%");
        let unlimited = credits(&Ok(CreditsState::Ready(Credits {
            total: 0.0,
            unlimited: true,
            updated_at: UNIX_EPOCH,
        })));
        assert_eq!(unlimited["unlimited"], true);
    }

    #[test]
    fn detect_distinguishes_missing_client_from_failure() {
        let platform = PlatformId::new(PlatformKind::Codex, Edition::International);
        let results = vec![
            Detected {
                platform,
                result: Ok(Installation {
                    version: "1.2.3".to_owned(),
                    running: true,
                }),
            },
            Detected {
                platform,
                result: Err(PlatformError::NotInstalled),
            },
            Detected {
                platform,
                result: Err(PlatformError::System),
            },
        ];
        let document = detect(&results);
        assert_eq!(document["platforms"][0]["installed"], true);
        assert_eq!(document["platforms"][0]["version"], "1.2.3");
        assert_eq!(document["platforms"][1]["installed"], false);
        assert_eq!(document["platforms"][1]["error"], Value::Null);
        assert_eq!(document["platforms"][2]["installed"], Value::Null);
        assert!(document["platforms"][2]["error"].is_string());
    }

    #[test]
    fn history_points_are_unix_seconds_and_values() {
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let chart = Chart {
            from: 100,
            to: 200,
            dropped: 3,
            series: vec![Series {
                label: "5 小时窗口".to_owned(),
                points: vec![(120, 80.0), (180, 60.0)],
            }],
            summary: vec!["5 小时窗口：80 → 60".to_owned()],
        };
        let document = history(platform, &chart);
        assert_eq!(document["platform"], "zcode-cn");
        assert_eq!(document["series"][0]["points"][0], json!([120, 80.0]));
        assert_eq!(document["dropped"], 3);
        assert_eq!(document["series"][0]["summary"], "5 小时窗口：80 → 60");
    }
}
