//! 只读本机数据的报表：Token 用量分析与额度历史，以及它们的文字渲染。都不发网络请求。

use std::{path::PathBuf, time::SystemTime};

use crate::analysis::{self, Snapshot};
use crate::core::{
    clock,
    history::{self, Chart},
    model::PlatformId,
    secret,
};

use super::{
    accounts::name_of,
    args::{self, Flag, Parsed},
    help::pad_to,
    json,
    output::{self, OK, Sink, USAGE},
    query,
};

const DEFAULT_TOP: u64 = 10;
const MAX_TOP: u64 = 1000;
const DEFAULT_DAYS: u64 = 7;
const MAX_DAYS: u64 = 90;

/// 读取一个正整数选项；没有给时为 None，格式或范围不对时返回给用户看的原因。
fn count(parsed: &Parsed, flag: Flag, max: u64, what: &str) -> Result<Option<u64>, String> {
    let Some(raw) = parsed.value(flag) else {
        return Ok(None);
    };
    match raw.trim().parse::<u64>() {
        Ok(value) if (1..=max).contains(&value) => Ok(Some(value)),
        _ => Err(format!("{} 后面要跟 1–{max} 的{what}。", flag.long())),
    }
}

/// Token 用量分析：与主窗口同一次本机扫描（会更新分析缓存）。
pub(crate) fn usage(sink: Sink, parsed: &Parsed) -> i32 {
    let top = match count(parsed, Flag::Top, MAX_TOP, "数量") {
        Ok(top) => usize::try_from(top.unwrap_or(DEFAULT_TOP)).unwrap_or(usize::MAX),
        Err(message) => return output::usage_error(sink, &args::USAGE, &message),
    };
    let Some(home) = std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        return output::fail(sink, "找不到当前用户目录，无法扫描会话日志。");
    };
    output::note("正在扫描本机会话日志…");
    let scanned = std::panic::catch_unwind(|| {
        analysis::collect(
            &home,
            SystemTime::now(),
            &crate::core::settings::load().model_prices,
        )
    });
    let snapshot = match scanned {
        Ok(snapshot) => snapshot,
        Err(_) => return output::fail(sink, "分析任务异常结束。"),
    };
    output::emit(
        sink,
        || usage_text(&snapshot, top),
        || json::usage(&snapshot, top),
    );
    OK
}

/// 额度历史：读取主窗口每次查询额度时落盘的样本，不额外查询。
pub(crate) fn history(sink: Sink, parsed: &Parsed) -> i32 {
    let days = match count(parsed, Flag::Days, MAX_DAYS, "天数") {
        Ok(days) => days.unwrap_or(DEFAULT_DAYS),
        Err(message) => return output::usage_error(sink, &args::HISTORY, &message),
    };
    let Some((platform, account)) = query::locate(parsed, &args::HISTORY, sink) else {
        return USAGE;
    };
    let Ok(root) = secret::state_dir() else {
        return output::fail(sink, "找不到当前用户目录，无法读取额度历史。");
    };
    let samples = history::load(&history::path_for(&root, platform));
    let now = clock::unix_secs(SystemTime::now());
    let chart = history::chart(&samples, &account.id, now, days * 86_400);
    let name = name_of(&account);
    output::emit(
        sink,
        || history_text(platform, &name, days, &chart),
        || json::history(platform, &chart),
    );
    OK
}

fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn money(usd: f64) -> String {
    if usd.is_finite() {
        format!("${usd:.2}")
    } else {
        "$—".to_owned()
    }
}

fn usage_text(snapshot: &Snapshot, top: usize) -> String {
    let generated = clock::from_unix_secs(snapshot.generated_at)
        .and_then(clock::local_ymd_hm)
        .unwrap_or_else(|| "时间未知".to_owned());
    let mut text = format!("Token 用量分析（{generated} 生成）\n");
    text.push_str(&format!(
        "费用估算 {} · Token {} · 会话 {}",
        money(snapshot.total_cost),
        thousands(snapshot.total_tokens),
        thousands(u64::try_from(snapshot.session_count).unwrap_or(u64::MAX))
    ));
    if snapshot.unpriced_events > 0 {
        text.push_str(&format!("（另有 {} 条未计价）", snapshot.unpriced_events));
    }
    text.push('\n');
    if snapshot.sources.is_empty() {
        text.push_str("没有在本机找到可分析的会话记录。\n");
        return text;
    }
    if let Some(rate) = snapshot.report.totals.hit_rate() {
        text.push_str(&format!(
            "缓存命中率 {rate:.1}% · 估算节省 {}\n",
            money(snapshot.report.totals.saved_usd)
        ));
    }
    for (title, period) in [
        ("今日", &snapshot.report.days),
        ("本周", &snapshot.report.weeks),
        ("本月", &snapshot.report.months),
    ] {
        if let Some((_, v)) = period.first() {
            text.push_str(&format!(
                "{title} {} Token · {}\n",
                thousands(v.tokens),
                money(v.cost_usd)
            ));
        }
    }
    text.push_str("\n按来源\n");
    for source in &snapshot.sources {
        text.push_str(&format!(
            "  {} {:>8} 个会话  {:>16} Token  {}\n",
            pad_to(source.source.label(), 12),
            thousands(u64::try_from(source.sessions).unwrap_or(u64::MAX)),
            thousands(source.tokens),
            money(source.cost_usd)
        ));
    }
    text.push_str(&format!("\n项目（按费用估算，前 {top}）\n"));
    for project in snapshot.projects.iter().take(top) {
        text.push_str(&format!(
            "  {:>10}  {:>16} Token  {:>4} 个会话  {}\n",
            money(project.cost_usd),
            thousands(project.tokens),
            project.sessions,
            project.project
        ));
    }
    text.push_str(&format!("\n会话（按费用估算，前 {top}）\n"));
    for session in snapshot.sessions.iter().take(top) {
        text.push_str(&format!(
            "  {:>10}  {:>16} Token  {} · {}  {}\n",
            money(session.cost_usd),
            thousands(session.tokens),
            session.source.label(),
            session.model,
            session.project
        ));
    }
    text.push_str("\n费用是按模型单价做的估算，只统计本机会话日志与反代用量，不读取对话内容。\n");
    text
}

fn history_text(platform: PlatformId, name: &str, days: u64, chart: &Chart) -> String {
    let mut text = format!("{} · {} 最近 {days} 天的额度历史\n", platform.key(), name);
    if chart.series.is_empty() {
        text.push_str("  这段时间还没有额度记录：每查询一次额度会记一笔。\n");
        return text;
    }
    for summary in &chart.summary {
        text.push_str(&format!("  {summary}\n"));
    }
    if chart.dropped > 0 {
        text.push_str(&format!(
            "（另有 {} 条记录不在时间范围内或没有读数）\n",
            chart.dropped
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{ProjectRow, SessionRow, Source, SourceTotal};
    use crate::core::model::{Edition, PlatformKind};

    fn parsed(values: &[&str]) -> Parsed {
        args::parse(
            &args::HISTORY,
            &values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn count_defaults_and_rejects_out_of_range_values() {
        let none = parsed(&["zcode-cn", "1"]);
        assert_eq!(count(&none, Flag::Days, MAX_DAYS, "天数"), Ok(None));
        assert_eq!(
            count(
                &parsed(&["zcode-cn", "1", "--days", "30"]),
                Flag::Days,
                MAX_DAYS,
                "天数"
            ),
            Ok(Some(30))
        );
        for bad in ["0", "91", "-3", "abc", ""] {
            let error = count(
                &parsed(&["zcode-cn", "1", "--days", bad]),
                Flag::Days,
                MAX_DAYS,
                "天数",
            )
            .unwrap_err();
            assert_eq!(error, "--days 后面要跟 1–90 的天数。");
        }
    }

    #[test]
    fn usage_text_reports_totals_sources_and_respects_top() {
        let empty = usage_text(&Snapshot::default(), 10);
        assert!(empty.starts_with("Token 用量分析（"), "{empty}");
        assert!(
            empty.contains("生成）\n费用估算 $0.00 · Token 0 · 会话 0\n"),
            "{empty}"
        );
        assert!(
            empty.contains("没有在本机找到可分析的会话记录。"),
            "{empty}"
        );
        let mut snapshot = Snapshot {
            total_cost: 1.5,
            total_tokens: 1_234_567,
            session_count: 3,
            unpriced_events: 12,
            sources: vec![SourceTotal {
                source: Source::Codex,
                sessions: 2,
                tokens: 1_000_000,
                cost_usd: 1.5,
            }],
            projects: vec![
                ProjectRow {
                    project: "项目甲".to_owned(),
                    sessions: 2,
                    tokens: 1_000_000,
                    cost_usd: 1.5,
                },
                ProjectRow::default(),
            ],
            ..Default::default()
        };
        snapshot.sessions = (0..3).map(|_| SessionRow::default()).collect();
        let text = usage_text(&snapshot, 1);
        assert!(
            text.contains("费用估算 $1.50 · Token 1,234,567 · 会话 3（另有 12 条未计价）"),
            "{text}"
        );
        assert!(text.contains("Codex"), "{text}");
        assert!(text.contains("项目甲"), "{text}");
        // `--top` 只限制项目与会话两段；来源全部列出。
        assert!(text.contains("项目（按费用估算，前 1）"), "{text}");
        assert!(text.contains("会话（按费用估算，前 1）"), "{text}");
        assert_eq!(text.matches("项目甲").count(), 1, "{text}");
    }

    #[test]
    fn thousands_groups_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1_234), "1,234");
        assert_eq!(thousands(1_234_567_890), "1,234,567,890");
    }

    #[test]
    fn history_text_explains_when_there_is_no_record() {
        let empty = Chart::default();
        let text = history_text(
            PlatformId::new(PlatformKind::ZCode, Edition::China),
            "甲",
            7,
            &empty,
        );
        assert!(
            text.starts_with("zcode-cn · 甲 最近 7 天的额度历史\n"),
            "{text}"
        );
        assert!(text.contains("还没有额度记录"), "{text}");
    }
}
