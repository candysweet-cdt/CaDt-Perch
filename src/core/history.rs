//! 额度历史：每次成功的额度查询追加一条样本，供「额度历史」曲线与消耗速度估算使用。
//! 只记录账号内部标识、时间与数值，不含联系方式或凭据；按平台分文件，超期或超量时压缩。
//! 不额外发起任何网络请求，只是把界面本来就查到的读数落盘。

use crate::core::{
    clock,
    model::{CreditsState, PlatformId},
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::SystemTime,
};

/// 样本保留时长（秒）；更早的在下次压缩时丢弃。
const RETENTION_SECS: u64 = 90 * 86_400;
/// 单个平台文件的行数上限；超过时只保留最近的。
const MAX_LINES: usize = 20_000;
/// 累计追加超过这个量就压缩一次，避免每次写入都重读整个文件。
const COMPACT_AFTER_BYTES: u64 = 1024 * 1024;
/// 「额度历史」默认展示的时间范围（秒）。
pub const CHART_WINDOW_SECS: u64 = 7 * 86_400;
const DAY_SECS: u64 = 86_400;

/// 一条样本：某个账号在一个时刻的一个读数。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Unix 秒。
    pub ts: u64,
    /// 账号的内部标识；不含联系方式。
    pub id: String,
    /// 窗口名称，如“5 小时窗口”；积分类读数为空串。
    #[serde(default)]
    pub label: String,
    /// 剩余百分比或剩余积分；没有读数时为 None。
    pub remaining: Option<f64>,
    /// 窗口重置时间（Unix 秒）；没有为 0。只作参考，曲线本身不使用它。
    #[serde(default)]
    pub resets: u64,
}

/// 把一次成功查询的额度状态转成样本；未知、不可用、需重新登录都不是读数，不产生样本。
pub fn samples(state: &CreditsState, account_id: &str, now: SystemTime) -> Vec<Sample> {
    let ts = clock::unix_secs(now);
    match state {
        CreditsState::Ready(credits)
            if !credits.unlimited && credits.total.is_finite() && credits.total >= 0.0 =>
        {
            vec![Sample {
                ts,
                id: account_id.to_owned(),
                label: String::new(),
                remaining: Some(credits.total),
                resets: 0,
            }]
        }
        CreditsState::Usage(usage) => usage
            .windows
            .iter()
            .filter(|window| !window.unlimited)
            .filter_map(|window| {
                window.remaining_percent.map(|remaining| Sample {
                    ts,
                    id: account_id.to_owned(),
                    label: window.label.clone(),
                    remaining: Some(remaining),
                    resets: window.resets_at.map(clock::unix_secs).unwrap_or(0),
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// 某个平台的样本文件：`%USERPROFILE%\.cadt-perch\history\<平台>.jsonl`。
pub fn path_for(root: &Path, platform: PlatformId) -> PathBuf {
    root.join("history")
        .join(format!("{}.jsonl", platform.key()))
}

/// 读取一个平台的全部样本；损坏的行直接跳过，不让一条坏数据挡住整份历史。
pub fn load(path: &Path) -> Vec<Sample> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else {
            break;
        };
        if let Ok(sample) = serde_json::from_str::<Sample>(&line) {
            out.push(sample);
        }
    }
    out
}

fn encode(samples: &[Sample]) -> Vec<u8> {
    let mut out = Vec::new();
    for sample in samples {
        if let Ok(json) = serde_json::to_vec(sample) {
            out.extend_from_slice(&json);
            out.push(b'\n');
        }
    }
    out
}

fn append(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(bytes)
}

/// 丢掉超过保留期的样本；仍然超过上限时只留最近的。原子替换，中途失败不损坏原文件。
fn compact(path: &Path) -> std::io::Result<()> {
    let cutoff = clock::unix_secs(SystemTime::now()).saturating_sub(RETENTION_SECS);
    let mut kept: Vec<Sample> = load(path)
        .into_iter()
        .filter(|sample| sample.ts >= cutoff)
        .collect();
    if kept.len() > MAX_LINES {
        kept.drain(..kept.len() - MAX_LINES);
    }
    secret::write_atomic(path, &encode(&kept))
        .map_err(|_| std::io::Error::other("history compact failed"))
}

enum Message {
    Append(PathBuf, Vec<u8>),
}

/// 样本写入线程的句柄；文件 I/O 只在这个线程上做，界面帧从不碰磁盘。
pub struct Recorder {
    sender: Option<mpsc::Sender<Message>>,
    handle: Option<JoinHandle<()>>,
}

impl Recorder {
    fn start() -> Self {
        let (sender, receiver) = mpsc::channel::<Message>();
        let handle = thread::Builder::new()
            .name("perch-history".into())
            .spawn(move || {
                let mut appended: HashMap<PathBuf, u64> = HashMap::new();
                while let Ok(Message::Append(path, bytes)) = receiver.recv() {
                    let written = bytes.len() as u64;
                    if append(&path, &bytes).is_err() {
                        continue;
                    }
                    // 每批追加后即关闭文件落盘，线程被结束时最多丢最后一批。
                    let total = appended.entry(path.clone()).or_insert(0);
                    *total += written;
                    if *total >= COMPACT_AFTER_BYTES {
                        *total = 0;
                        let _ = compact(&path);
                    }
                }
            })
            .ok();
        Self {
            sender: Some(sender),
            handle,
        }
    }

    fn append(&self, path: PathBuf, bytes: Vec<u8>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(Message::Append(path, bytes));
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // 先关通道让写入线程写完已收到的样本并退出，再等它结束。
        self.sender.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

/// 记录一次查询的样本。样本为空或状态目录不可用时静默跳过：历史只是辅助信息，
/// 不能因为写不下来影响任何账号操作。
pub fn record(root: &Path, platform: PlatformId, samples: Vec<Sample>) {
    if samples.is_empty() {
        return;
    }
    RECORDER
        .get_or_init(Recorder::start)
        .append(path_for(root, platform), encode(&samples));
}

/// 一条曲线：同一个窗口（或积分余额）在时间轴上的读数，按时间升序。
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// 窗口名称；空串表示积分余额。
    pub label: String,
    /// (Unix 秒, 数值)。
    pub points: Vec<(u64, f64)>,
}

/// 「额度历史」展示所需的全部数据；由纯函数从样本整理而来，界面不再做计算。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chart {
    /// 时间范围（Unix 秒）。
    pub from: u64,
    pub to: u64,
    pub series: Vec<Series>,
    /// 与 `series` 一一对应的文字摘要。
    pub summary: Vec<String>,
    /// 不在时间范围内、或没有读数而未进入曲线的样本数。
    pub dropped: usize,
}

/// 把一个账号最近 `window_secs` 的样本整理成曲线；按窗口名分组，同一时刻只留最后一条。
pub fn chart(samples: &[Sample], account_id: &str, now: u64, window_secs: u64) -> Chart {
    let from = now.saturating_sub(window_secs);
    let mut groups: Vec<(String, BTreeMap<u64, f64>)> = Vec::new();
    let mut dropped = 0;
    for sample in samples.iter().filter(|sample| sample.id == account_id) {
        let Some(value) = sample.remaining else {
            dropped += 1;
            continue;
        };
        // 留 5 分钟余量，避免刚写入的样本因为时钟误差被当成“未来”。
        if sample.ts < from || sample.ts > now.saturating_add(300) {
            dropped += 1;
            continue;
        }
        // 按首次出现的顺序分组，曲线图例的顺序因此稳定。
        let index = match groups.iter().position(|(label, _)| *label == sample.label) {
            Some(index) => index,
            None => {
                groups.push((sample.label.clone(), BTreeMap::new()));
                groups.len() - 1
            }
        };
        groups[index].1.insert(sample.ts, value);
    }
    let mut chart = Chart {
        from,
        to: now,
        dropped,
        ..Default::default()
    };
    for (label, points) in groups {
        let points: Vec<(u64, f64)> = points.into_iter().collect();
        chart.summary.push(summarize(&label, &points, now));
        chart.series.push(Series { label, points });
    }
    chart
}

fn value_text(label: &str, value: f64) -> String {
    if label.is_empty() {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        format!("{value:.0}%")
    }
}

fn when(ts: u64) -> String {
    clock::from_unix_secs(ts)
        .and_then(clock::local_datetime)
        .unwrap_or_else(|| "时间未知".to_owned())
}

/// 最近 24 小时的消耗与剩余可用时间；期间发生过重置（读数回升）时不做估算。
fn burn(points: &[(u64, f64)], now: u64) -> Option<(f64, Option<String>)> {
    let (_, latest) = *points.last()?;
    let since = now.saturating_sub(DAY_SECS);
    let (start_ts, start) = *points.iter().find(|(ts, _)| *ts >= since)?;
    let (last_ts, _) = *points.last()?;
    let used = start - latest;
    if used <= 0.0 || last_ts <= start_ts {
        return None;
    }
    let hours = (last_ts - start_ts) as f64 / 3_600.0;
    let days = latest / (used / hours) / 24.0;
    let left = (days > 0.0 && days.is_finite()).then(|| {
        if days < 1.0 {
            format!("{} 小时", (days * 24.0).ceil())
        } else {
            format!("{days:.1} 天")
        }
    });
    Some((used, left))
}

fn summarize(label: &str, points: &[(u64, f64)], now: u64) -> String {
    let name = if label.is_empty() { "积分" } else { label };
    let Some(&(first_ts, first)) = points.first() else {
        return String::new();
    };
    let (_, latest) = *points.last().unwrap_or(&points[0]);
    let mut text = format!(
        "{name}：{} {} → 现在 {}",
        when(first_ts),
        value_text(label, first),
        value_text(label, latest)
    );
    if let Some((used, left)) = burn(points, now) {
        if label.is_empty() {
            text.push_str(&format!("；近 24 小时消耗 {}", value_text(label, used)));
        } else {
            text.push_str(&format!("；近 24 小时消耗 {used:.0} 个百分点"));
        }
        if let Some(left) = left {
            text.push_str(&format!("，按此速度约 {left} 后用尽"));
        }
    } else if points.len() < 2 {
        text.push_str("；再刷新几次可看到趋势");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Credits, Usage, UsageWindow};

    fn window(label: &str, remaining: f64) -> UsageWindow {
        UsageWindow {
            label: label.into(),
            remaining_percent: Some(remaining),
            ..Default::default()
        }
    }

    #[test]
    fn samples_follow_credits_and_windows_only_when_readable() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        let usage = CreditsState::Usage(Usage {
            lines: Vec::new(),
            windows: vec![
                window("5 小时窗口", 45.0),
                UsageWindow {
                    label: "赠送额度".into(),
                    unlimited: true,
                    ..Default::default()
                },
            ],
            observed_at: now,
            valid_until: now,
            exhausted: false,
        });
        let from_usage = samples(&usage, "a", now);
        assert_eq!(from_usage.len(), 1, "不限量的窗口没有读数，不记录");
        assert_eq!(from_usage[0].label, "5 小时窗口");
        assert_eq!(from_usage[0].remaining, Some(45.0));
        assert_eq!(from_usage[0].ts, clock::unix_secs(now));

        let credits = CreditsState::Ready(Credits {
            total: 320.5,
            unlimited: false,
            updated_at: now,
        });
        let from_credits = samples(&credits, "a", now);
        assert_eq!(from_credits[0].label, "");
        assert_eq!(from_credits[0].remaining, Some(320.5));
        let unlimited = CreditsState::Ready(Credits {
            total: 0.0,
            unlimited: true,
            updated_at: now,
        });
        assert!(samples(&unlimited, "a", now).is_empty());
        assert!(samples(&CreditsState::NeedsLogin, "a", now).is_empty());
        assert!(samples(&CreditsState::Unavailable("离线".into()), "a", now).is_empty());
    }

    #[test]
    fn chart_groups_by_window_and_drops_other_accounts_and_stale_samples() {
        let now = 1_800_000_000;
        let sample = |id: &str, label: &str, ts: u64, remaining: Option<f64>| Sample {
            ts,
            id: id.into(),
            label: label.into(),
            remaining,
            resets: 0,
        };
        let samples = vec![
            sample("a", "一周窗口", now - 2 * DAY_SECS, Some(80.0)),
            sample("a", "一周窗口", now - DAY_SECS, Some(60.0)),
            sample("a", "一周窗口", now - 3_600, Some(40.0)),
            // 同一时刻重复的读数只留最后一条。
            sample("a", "一周窗口", now - 3_600, Some(41.0)),
            sample("a", "", now - DAY_SECS, Some(500.0)),
            sample("a", "", now - 60, Some(320.0)),
            sample("b", "一周窗口", now - 60, Some(10.0)),
            // 超出范围与没有读数的样本计入 dropped。
            sample("a", "一周窗口", now - 30 * DAY_SECS, Some(99.0)),
            sample("a", "一周窗口", now - 60, None),
        ];
        let view = chart(&samples, "a", now, CHART_WINDOW_SECS);
        assert_eq!(view.series.len(), 2);
        assert_eq!(view.series[0].label, "一周窗口");
        assert_eq!(
            view.series[0].points,
            vec![
                (now - 2 * DAY_SECS, 80.0),
                (now - DAY_SECS, 60.0),
                (now - 3_600, 41.0)
            ]
        );
        assert_eq!(view.series[1].points.len(), 2);
        assert_eq!(view.dropped, 2);
        assert_eq!(view.from, now - CHART_WINDOW_SECS);
        // 摘要给出起点、当前值与近 24 小时消耗（24 小时内的起点是 60%，到当前 41%）。
        assert!(view.summary[0].contains("一周窗口："));
        assert!(view.summary[0].contains("→ 现在 41%"));
        assert!(view.summary[0].contains("近 24 小时消耗 19 个百分点"));
        assert!(view.summary[0].contains("后用尽"));
        assert!(view.summary[1].contains("积分："));
        assert!(view.summary[1].contains("→ 现在 320"));
        assert!(view.summary[1].contains("近 24 小时消耗 180"));
        assert!(
            chart(&samples, "nobody", now, CHART_WINDOW_SECS)
                .series
                .is_empty()
        );
        // 期间发生重置（读数回升）时不做估算，也不报负消耗。
        let reset = vec![
            sample("a", "5 小时窗口", now - 3 * 3_600, Some(10.0)),
            sample("a", "5 小时窗口", now - 60, Some(95.0)),
        ];
        let text = chart(&reset, "a", now, CHART_WINDOW_SECS).summary.remove(0);
        assert!(!text.contains("消耗"));
    }

    #[test]
    fn recorder_appends_off_thread_and_compaction_drops_expired_samples() {
        let root =
            std::env::temp_dir().join(format!("cadt-history-{}", secret::random_hex(6).unwrap()));
        let path = path_for(
            &root,
            PlatformId::new(
                crate::core::model::PlatformKind::Codex,
                crate::core::model::Edition::International,
            ),
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("codex-intl.jsonl")
        );
        let now = clock::unix_secs(SystemTime::now());
        let fresh = Sample {
            ts: now,
            id: "a".into(),
            label: "一周窗口".into(),
            remaining: Some(50.0),
            resets: 0,
        };
        let mut expired = fresh.clone();
        expired.ts = now - RETENTION_SECS - 86_400;
        {
            let recorder = Recorder::start();
            recorder.append(path.clone(), encode(&[expired.clone()]));
            recorder.append(path.clone(), encode(std::slice::from_ref(&fresh)));
        }
        assert_eq!(load(&path), vec![expired.clone(), fresh.clone()]);
        compact(&path).unwrap();
        assert_eq!(load(&path), vec![fresh]);
        assert!(load(&root.join("missing.jsonl")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
