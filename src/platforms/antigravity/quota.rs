//! 只读结构化窗口。默认拒绝旧的文本输出或含模型对话的结果。
//! 字段实证及兼容边界见 docs/research/antigravity-cli.md。
use super::UsageError;
use serde::Deserialize;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelGroup {
    Gemini,
    ClaudeAndGpt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Window {
    FiveHours,
    Weekly,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaWindow {
    pub group: ModelGroup,
    pub window: Window,
    /// 剩余比例，闭区间 [0, 1]。不同模型共用同一组窗口，不合并成积分。
    pub remaining_fraction: f64,
    /// 已验证的 UTC 时间；未使用窗口的纪元占位符按未知处理。
    pub reset_utc: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageSnapshot {
    /// 只表示用户点击时的当前 CLI。此处没有、也不能推出账号 ID。
    pub observed_at: SystemTime,
    pub windows: Vec<QuotaWindow>,
    /// 返回的其余窗口没有已确认的单位或分组，不能默认为 0 或“无限”。
    pub unknown_windows: usize,
}

// 让 serde 直接反序列化结构体，拒绝重复关键字段；不保留 response、账号等自由文本。
#[derive(Deserialize)]
struct Envelope {
    status: String,
    num_turns: Option<u32>,
    command: Command,
}

#[derive(Deserialize)]
struct Command {
    name: String,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
struct Bucket {
    id: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

fn identity(group: &str, bucket: &Bucket) -> Option<(ModelGroup, Window)> {
    match (group, bucket.id.as_deref()?, bucket.window.as_deref()?) {
        ("Gemini Models", "gemini-5h", "5h") => Some((ModelGroup::Gemini, Window::FiveHours)),
        ("Gemini Models", "gemini-weekly", "weekly") => Some((ModelGroup::Gemini, Window::Weekly)),
        ("Claude and GPT models", "3p-5h", "5h") => {
            Some((ModelGroup::ClaudeAndGpt, Window::FiveHours))
        }
        ("Claude and GPT models", "3p-weekly", "weekly") => {
            Some((ModelGroup::ClaudeAndGpt, Window::Weekly))
        }
        _ => None,
    }
}

/// 仅保留已观测过的 yyyy-MM-ddTHH:mm:ssZ；其他格式不回显，避免把任意文本带到 UI。
fn valid_utc(time: &str) -> bool {
    if time.len() != 20 || !time.is_ascii() {
        return false;
    }
    let mut year = 0_u32;
    for (i, (&b, &pattern)) in time
        .as_bytes()
        .iter()
        .zip(b"0000-00-00T00:00:00Z")
        .enumerate()
    {
        if pattern == b'0' {
            if !b.is_ascii_digit() {
                return false;
            }
            if i < 4 {
                year = year * 10 + u32::from(b - b'0');
            }
        } else if b != pattern {
            return false;
        }
    }
    let pair = |start: usize| {
        let bytes = time.as_bytes();
        (bytes[start] - b'0') * 10 + bytes[start + 1] - b'0'
    };
    let month_days = match pair(5) {
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year > 1970
        && (1..=month_days).contains(&pair(8))
        && pair(11) < 24
        && pair(14) < 60
        && pair(17) < 60
}

pub(super) fn parse(bytes: &[u8]) -> Result<UsageSnapshot, UsageError> {
    let data: Envelope = serde_json::from_slice(bytes).map_err(|_| UsageError::UnknownFormat)?;
    if data.status != "SUCCESS"
        || data.command.name != "usage"
        || data.num_turns.unwrap_or(0) != 0
        || data.command.data.groups.len() > 32
    {
        return Err(UsageError::UnknownFormat);
    }
    let mut windows = Vec::new();
    let mut unknown_windows = 0;
    let mut seen = std::collections::BTreeSet::new();
    for group in data.command.data.groups {
        if group.buckets.is_empty() || group.buckets.len() > 128 {
            return Err(UsageError::UnknownFormat);
        }
        for bucket in group.buckets {
            let Some((group, window)) = identity(&group.name, &bucket) else {
                unknown_windows += 1;
                continue;
            };
            if !seen.insert((group, window)) {
                return Err(UsageError::UnknownFormat);
            }
            let Some(remaining_fraction) = bucket.remaining_fraction else {
                unknown_windows += 1;
                continue;
            };
            if !(0.0..=1.0).contains(&remaining_fraction) {
                return Err(UsageError::UnknownFormat);
            }
            windows.push(QuotaWindow {
                group,
                window,
                remaining_fraction,
                reset_utc: bucket.reset_time.filter(|t| valid_utc(t)),
            });
        }
    }
    if windows.is_empty() {
        return Err(UsageError::UnknownFormat);
    }
    windows.sort_by_key(|w| (w.group, w.window));
    Ok(UsageSnapshot {
        observed_at: SystemTime::now(),
        windows,
        unknown_windows,
    })
}
