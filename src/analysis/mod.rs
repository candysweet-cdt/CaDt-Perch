//! 账号分析：扫描本机 Codex / Claude / Antigravity 会话日志的 Token 用量，
//! 以文件指纹做增量缓存，输出费用估算、星期×小时分布、会话与项目汇总。
//! 估算口径与来源在界面与文档中标注；日志内容不离开本机，不保存对话正文。

pub mod insights;
pub mod pricing;

use crate::core::{clock, secret};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const WEEKDAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Source {
    #[default]
    Codex,
    Claude,
    Antigravity,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Event {
    pub ts: u64,
    pub source: Source,
    pub model: String,
    /// 未命中缓存的输入 Token。
    pub uncached: u64,
    /// 缓存命中的输入 Token。
    pub cached: u64,
    pub output: u64,
    pub session: String,
    pub project: String,
}

impl Event {
    fn tokens(&self) -> u64 {
        self.uncached
            .saturating_add(self.cached)
            .saturating_add(self.output)
    }
}

#[derive(Clone, Debug, Default)]
pub struct SessionRow {
    pub source: Source,
    pub id: String,
    pub project: String,
    pub model: String,
    pub tokens: u64,
    pub cost_usd: f64,
    pub last_ts: u64,
    pub priced: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectRow {
    pub project: String,
    pub sessions: usize,
    pub tokens: u64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, Default)]
pub struct SourceTotal {
    pub source: Source,
    pub sessions: usize,
    pub tokens: u64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub report: insights::Report,
    pub generated_at: u64,
    pub total_cost: f64,
    pub total_tokens: u64,
    pub session_count: usize,
    pub unpriced_events: usize,
    /// 星期（周一=0）× 本地小时 的费用估算。
    pub heatmap_cost: [[f64; 24]; 7],
    pub heatmap_tokens: [[u64; 24]; 7],
    pub sessions: Vec<SessionRow>,
    pub projects: Vec<ProjectRow>,
    pub sources: Vec<SourceTotal>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheEntry {
    mtime_ms: u64,
    len: u64,
    events: Vec<Event>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct CacheDoc {
    version: u8,
    files: BTreeMap<String, CacheEntry>,
}

impl CacheDoc {
    fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read(path) else {
            return Self {
                version: 1,
                files: BTreeMap::new(),
            };
        };
        match serde_json::from_slice::<Self>(&raw) {
            Ok(doc) if doc.version == 1 => doc,
            _ => Self {
                version: 1,
                files: BTreeMap::new(),
            },
        }
    }
}

fn unix_secs(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_time(value: &Value) -> Option<u64> {
    match value {
        Value::String(text) => clock::parse_rfc3339(text).map(unix_secs),
        Value::Number(number) => number
            .as_u64()
            .map(|n| if n > 1_000_000_000_000 { n / 1000 } else { n }),
        _ => None,
    }
}

fn as_u64(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn nonempty(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

struct LineReader;

impl LineReader {
    fn each(path: &Path, mut visit: impl FnMut(&Value)) -> bool {
        let Ok(file) = File::open(path) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || !trimmed.starts_with('{') {
                        continue;
                    }
                    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                        visit(&value);
                    }
                }
                Err(_) => return false,
            }
        }
        true
    }
}

fn parse_codex_file(path: &Path) -> Vec<Event> {
    let mut events = Vec::new();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = stem;
    let mut project = String::new();
    let mut model = String::new();
    let mut last_ts = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .map(unix_secs)
        .unwrap_or(0);
    let mut previous: Option<(u64, u64, u64)> = None;
    LineReader::each(path, |line| {
        if let Some(ts) = line.get("timestamp").and_then(parse_time) {
            last_ts = ts;
        }
        if let Some(payload) = line.get("payload") {
            if line.get("type").and_then(Value::as_str) == Some("session_meta") {
                let id = nonempty(payload, "id");
                if !id.is_empty() {
                    session = id;
                }
                let cwd = nonempty(payload, "cwd");
                if !cwd.is_empty() {
                    project = cwd;
                }
            }
            let line_model = nonempty(payload, "model");
            if !line_model.is_empty() {
                model = line_model;
            }
            if payload.get("type").and_then(Value::as_str) == Some("token_count") {
                let info = payload.get("info");
                let pick = |key: &str| -> Option<&Value> {
                    payload.get(key).filter(|v| v.is_object()).or_else(|| {
                        info.and_then(|info| info.get(key))
                            .filter(|v| v.is_object())
                    })
                };
                if let Some(total) = pick("total_token_usage") {
                    let current = (
                        as_u64(total, "input_tokens"),
                        as_u64(total, "cached_input_tokens"),
                        as_u64(total, "output_tokens"),
                    );
                    let delta = match previous {
                        Some(prev) => (
                            current.0.saturating_sub(prev.0),
                            current
                                .1
                                .saturating_sub(prev.1)
                                .min(current.0.saturating_sub(prev.0)),
                            current.2.saturating_sub(prev.2),
                        ),
                        None => current,
                    };
                    previous = Some(current);
                    if delta.0 == 0 && delta.1 == 0 && delta.2 == 0 {
                        return;
                    }
                    let cached = delta.1.min(delta.0);
                    events.push(Event {
                        ts: last_ts,
                        source: Source::Codex,
                        model: model.clone(),
                        uncached: delta.0.saturating_sub(cached),
                        cached,
                        output: delta.2,
                        session: session.clone(),
                        project: project.clone(),
                    });
                } else if let Some(last) = pick("last_token_usage") {
                    let input = as_u64(last, "input_tokens");
                    let cached = as_u64(last, "cached_input_tokens").min(input);
                    let output = as_u64(last, "output_tokens");
                    if input == 0 && output == 0 {
                        return;
                    }
                    events.push(Event {
                        ts: last_ts,
                        source: Source::Codex,
                        model: model.clone(),
                        uncached: input.saturating_sub(cached),
                        cached,
                        output,
                        session: session.clone(),
                        project: project.clone(),
                    });
                }
            }
        }
    });
    events
}

fn parse_claude_file(path: &Path) -> Vec<Event> {
    let mut events = Vec::new();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut fallback_project = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if fallback_project.is_empty() {
        fallback_project = "Claude".into();
    }
    let mtime = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .map(unix_secs)
        .unwrap_or(0);
    let mut last_ts = mtime;
    let mut last_model = String::new();
    let mut session = stem;
    LineReader::each(path, |line| {
        if let Some(ts) = line.get("timestamp").and_then(parse_time) {
            last_ts = ts;
        }
        let sid = nonempty(line, "sessionId");
        if !sid.is_empty() {
            session = sid;
        }
        let cwd = nonempty(line, "cwd");
        let model = line
            .pointer("/message/model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
        if let Some(model) = model {
            last_model = model;
        }
        if line.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(usage) = line.pointer("/message/usage").filter(|v| v.is_object()) else {
            return;
        };
        let input = as_u64(usage, "input_tokens")
            .saturating_add(as_u64(usage, "cache_creation_input_tokens"));
        let cached = as_u64(usage, "cache_read_input_tokens");
        let output = as_u64(usage, "output_tokens");
        if input == 0 && cached == 0 && output == 0 {
            return;
        }
        events.push(Event {
            ts: last_ts,
            source: Source::Claude,
            model: last_model.clone(),
            uncached: input,
            cached,
            output,
            session: session.clone(),
            project: if cwd.is_empty() {
                fallback_project.clone()
            } else {
                cwd
            },
        });
    });
    events
}

fn parse_antigravity_file(path: &Path, session: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let mtime = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .map(unix_secs)
        .unwrap_or(0);
    let mut last_ts = mtime;
    LineReader::each(path, |line| {
        if let Some(ts) = line.get("created_at").and_then(parse_time) {
            last_ts = ts;
        }
        if line.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
            return;
        }
        let input = as_u64(line, "input_tokens");
        let cached = as_u64(line, "cache_read_tokens");
        let output = as_u64(line, "output_tokens");
        if input == 0 && cached == 0 && output == 0 {
            return;
        }
        events.push(Event {
            ts: last_ts,
            source: Source::Antigravity,
            model: "Gemini".into(),
            uncached: input,
            cached,
            output,
            session: session.to_owned(),
            project: "Antigravity".into(),
        });
    });
    events
}

fn parse_proxy_usage_file(path: &Path) -> Vec<Event> {
    let mut events = Vec::new();
    LineReader::each(path, |line| {
        let Some(ts) = line.get("ts").and_then(Value::as_u64) else {
            return;
        };
        let input = as_u64(line, "input_tokens");
        let output = as_u64(line, "output_tokens");
        if input == 0 && output == 0 {
            return;
        }
        events.push(Event {
            ts,
            source: Source::Codex,
            model: nonempty(line, "model"),
            uncached: input,
            cached: 0,
            output,
            session: "api-proxy".into(),
            project: "API 反代".into(),
        });
    });
    events
}

fn walk_jsonl(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || out.len() >= 4000 {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|entry| entry.path());
    for entry in items {
        let path = entry.path();
        if path.is_dir() {
            walk_jsonl(&path, depth - 1, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
            out.push(path);
        }
    }
}

fn claude_config_dir(home: &Path) -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => home.join(".claude"),
    }
}

fn antigravity_transcripts(home: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let brain = home.join(".gemini").join("antigravity").join("brain");
    let Ok(entries) = fs::read_dir(brain) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let transcript = dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        if transcript.is_file() {
            let session = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push((transcript, session));
        }
    }
    out
}

fn file_fingerprint(path: &Path) -> (u64, u64) {
    match path.metadata() {
        Ok(meta) => (
            meta.modified()
                .ok()
                .map(unix_secs)
                .unwrap_or(0)
                .saturating_mul(1000),
            meta.len(),
        ),
        Err(_) => (0, 0),
    }
}

fn collect_events(home: &Path) -> Vec<Event> {
    let cache_path = home
        .join(".cadt-perch")
        .join("analysis")
        .join("events-cache.json");
    let mut cache = CacheDoc::load(&cache_path);
    let mut next_files: BTreeMap<String, CacheEntry> = BTreeMap::new();
    // 总览会周期扫描。移动已解析的事件，避免同时持有旧缓存、新缓存和第三份事件。
    let mut changed = false;
    let mut handle = |path: &Path, parser: &dyn Fn(&Path) -> Vec<Event>| {
        let key = path.to_string_lossy().into_owned();
        let (mtime_ms, len) = file_fingerprint(path);
        let entry = match cache.files.remove(&key) {
            Some(cached) if cached.mtime_ms == mtime_ms && cached.len == len => cached,
            _ => {
                changed = true;
                CacheEntry {
                    mtime_ms,
                    len,
                    events: parser(path),
                }
            }
        };
        next_files.insert(key, entry);
    };

    let mut codex_files = Vec::new();
    walk_jsonl(&home.join(".codex").join("sessions"), 6, &mut codex_files);
    walk_jsonl(
        &home.join(".codex").join("archived_sessions"),
        6,
        &mut codex_files,
    );
    for path in &codex_files {
        handle(path, &parse_codex_file);
    }

    let mut claude_files = Vec::new();
    walk_jsonl(
        &claude_config_dir(home).join("projects"),
        6,
        &mut claude_files,
    );
    for path in &claude_files {
        handle(path, &parse_claude_file);
    }

    for (path, session) in antigravity_transcripts(home) {
        let parser = |p: &Path| parse_antigravity_file(p, &session);
        handle(&path, &parser);
    }

    let proxy_log = home.join(".cadt-perch").join("proxy").join("usage.jsonl");
    if proxy_log.is_file() {
        handle(&proxy_log, &parse_proxy_usage_file);
    }

    let doc = CacheDoc {
        version: 1,
        files: next_files,
    };
    if (changed || !cache.files.is_empty())
        && let Ok(bytes) = serde_json::to_vec(&doc)
    {
        let _ = secret::write_with_backup(&cache_path, &bytes, 1);
    }
    doc.files.into_values().flat_map(|f| f.events).collect()
}

/// 从事件聚合出界面快照；纯函数便于单测。
fn aggregate(events: &[Event], now: SystemTime, prices: &pricing::Prices) -> Snapshot {
    let mut snapshot = Snapshot {
        generated_at: unix_secs(now),
        ..Default::default()
    };
    let mut sessions: BTreeMap<(Source, String), SessionRow> = BTreeMap::new();
    let mut projects: BTreeMap<String, ProjectRow> = BTreeMap::new();
    let mut project_sessions: BTreeMap<&str, BTreeSet<(Source, &str)>> = BTreeMap::new();
    let mut source_sessions: BTreeMap<Source, BTreeSet<&str>> = BTreeMap::new();
    let mut source_totals: BTreeMap<Source, SourceTotal> = BTreeMap::new();

    let mut report = insights::Builder::new(snapshot.generated_at);
    for event in events {
        let tokens = event.tokens();
        if tokens == 0 {
            continue;
        }
        let cost = report.record(event, prices);
        if cost.is_none() {
            snapshot.unpriced_events += 1;
        }
        let priced = cost.is_some();
        let cost = cost.unwrap_or(0.0);
        snapshot.total_cost += cost;
        snapshot.total_tokens = snapshot.total_tokens.saturating_add(tokens);

        if let Some((weekday, hour)) =
            clock::from_unix_secs(event.ts).and_then(clock::local_weekday_hour)
        {
            let w = weekday as usize % 7;
            let h = hour as usize % 24;
            snapshot.heatmap_cost[w][h] += cost;
            snapshot.heatmap_tokens[w][h] = snapshot.heatmap_tokens[w][h].saturating_add(tokens);
        }

        let project = if event.project.trim().is_empty() {
            "未标记项目"
        } else {
            event.project.trim()
        };
        let key = (event.source, event.session.clone());
        let row = sessions.entry(key).or_insert_with(|| SessionRow {
            source: event.source,
            id: event.session.clone(),
            priced: true,
            ..Default::default()
        });
        if row.project.is_empty() && project != "未标记项目" {
            row.project = project.to_owned();
        }
        if !event.model.is_empty() && event.ts >= row.last_ts {
            row.model.clone_from(&event.model);
        }
        row.tokens = row.tokens.saturating_add(tokens);
        row.cost_usd += cost;
        row.last_ts = row.last_ts.max(event.ts);
        row.priced &= priced;
        // 同一个会话可跨项目工作，每条用量归属它自己的工作目录。
        project_sessions
            .entry(project)
            .or_default()
            .insert((event.source, &event.session));
        let entry = projects
            .entry(project.to_owned())
            .or_insert_with(|| ProjectRow {
                project: project.to_owned(),
                ..Default::default()
            });
        entry.tokens = entry.tokens.saturating_add(tokens);
        entry.cost_usd += cost;

        source_sessions
            .entry(event.source)
            .or_default()
            .insert(&event.session);
        let source_total = source_totals.entry(event.source).or_default();
        source_total.source = event.source;
        source_total.tokens = source_total.tokens.saturating_add(tokens);
        source_total.cost_usd += cost;
    }

    snapshot.report = report.finish();
    snapshot.sessions = sessions.into_values().collect();
    snapshot.sessions.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then(b.tokens.cmp(&a.tokens))
    });
    snapshot.session_count = snapshot.sessions.len();
    snapshot.projects = projects.into_values().collect();
    snapshot.projects.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then(b.tokens.cmp(&a.tokens))
    });
    snapshot.sources = source_totals.into_values().collect();
    for total in &mut snapshot.sources {
        total.sessions = source_sessions
            .get(&total.source)
            .map(BTreeSet::len)
            .unwrap_or(0);
    }
    for project in &mut snapshot.projects {
        project.sessions = project_sessions
            .get(project.project.as_str())
            .map_or(0, BTreeSet::len);
    }
    snapshot
}

/// 扫描 `home` 下的本机会话日志并返回聚合快照。
pub fn collect(home: &Path, now: SystemTime, prices: &pricing::Prices) -> Snapshot {
    let events = collect_events(home);
    aggregate(&events, now, prices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(path, body).unwrap();
    }

    #[test]
    fn parses_codex_claude_and_antigravity_lines_into_events() {
        let root = std::env::temp_dir().join(format!(
            "cadt-analysis-parse-{}",
            secret::random_hex(6).unwrap()
        ));
        let codex = root.join(".codex/sessions/2026/12/18/rollout-a.jsonl");
        write(
            &codex,
            &[
                json!({"timestamp":"2026-12-18T01:00:00Z","type":"session_meta","payload":{"id":"sess-codex","cwd":"D:/work/demo"}}),
                json!({"timestamp":"2026-12-18T01:00:01Z","type":"turn_context","payload":{"model":"gpt-6.1-sol"}}),
                json!({"timestamp":"2026-12-18T01:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":100}}}}),
                json!({"timestamp":"2026-12-18T01:05:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":400,"output_tokens":200}}}}),
            ],
        );
        let claude = root.join(".claude/projects/demo/project.jsonl");
        write(
            &claude,
            &[
                json!({"type":"user","message":{"role":"user","content":"hi"},"cwd":"D:/work/demo"}),
                json!({"type":"assistant","timestamp":"2026-12-18T02:00:00Z","sessionId":"sess-claude","message":{"model":"claude-sonnet-4-5","usage":{"input_tokens":500,"cache_creation_input_tokens":100,"cache_read_input_tokens":50,"output_tokens":40}}}),
            ],
        );
        let antigravity =
            root.join(".gemini/antigravity/brain/conv-1/.system_generated/logs/transcript.jsonl");
        write(
            &antigravity,
            &[
                json!({"type":"PLANNER_RESPONSE","created_at":"2026-12-18T03:00:00Z","input_tokens":300,"cache_read_tokens":100,"output_tokens":20}),
            ],
        );

        let snapshot = collect(&root, SystemTime::now(), &Default::default());
        assert_eq!(snapshot.session_count, 3);
        // Codex 1100 + 600，Claude 600+50+40，Antigravity 300+100+20。
        assert_eq!(snapshot.total_tokens, 1700 + 690 + 420);
        assert_eq!(snapshot.unpriced_events, 1); // Antigravity 模型名未知不计费
        assert!(snapshot.total_cost > 0.0);
        let codex_row = snapshot
            .sessions
            .iter()
            .find(|s| s.id == "sess-codex")
            .unwrap();
        // 第二次 total 是增量：+500 输入（其中 200 缓存命中）+100 输出。
        assert_eq!(codex_row.tokens, 1700);
        let claude_row = snapshot
            .sessions
            .iter()
            .find(|s| s.id == "sess-claude")
            .unwrap();
        assert_eq!(claude_row.model, "claude-sonnet-4-5");
        assert!(
            snapshot
                .projects
                .iter()
                .any(|p| p.project == "D:/work/demo")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_is_reused_and_corrupt_lines_are_skipped() {
        let root = std::env::temp_dir().join(format!(
            "cadt-analysis-cache-{}",
            secret::random_hex(6).unwrap()
        ));
        let claude = root.join(".claude/projects/p/s.jsonl");
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        fs::write(
            &claude,
            "not-json\n{\"type\":\"assistant\",\"timestamp\":\"2026-12-18T02:00:00Z\",\"message\":{\"model\":\"claude-haiku-4\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n",
        )
        .unwrap();
        let first = collect(&root, SystemTime::now(), &Default::default());
        assert_eq!(first.total_tokens, 15);
        assert!(
            root.join(".cadt-perch/analysis/events-cache.json")
                .is_file()
        );
        let second = collect(&root, SystemTime::now(), &Default::default());
        assert_eq!(second.total_tokens, 15);
        let _ = fs::remove_dir_all(&root);
    }
}
