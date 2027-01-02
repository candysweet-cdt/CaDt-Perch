//! 进程生命周期记录：启动与退出各追加一行到 `%USERPROFILE%\.cadt-perch\lifecycle.log`。
//! 只含时间、进程号、版本与退出原因，不含任何账号或凭据。
//! 为什么需要：`panic = "abort"` 的崩溃不会留下退出行，而托盘「退出」与被当成关闭请求的退出
//! 都会写退出行——下次再出现「莫名其妙闪退」，看这个文件就能分清是崩溃还是走了退出路径。

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    time::SystemTime,
};

use super::{clock, secret, update::CURRENT_VERSION};

const FILE_NAME: &str = "lifecycle.log";
/// 超过这个大小就把最旧的行裁掉，避免长期运行无限增长。
const MAX_BYTES: u64 = 64 * 1024;
const KEEP_LINES: usize = 200;

pub(crate) fn record_start() {
    append(&format!(
        "start pid={} ver={CURRENT_VERSION}",
        std::process::id()
    ));
}

/// `via` 写退出途径，例如 `tray-menu` 或 `close-request`。
pub(crate) fn record_exit(via: &str, uptime_secs: u64) {
    append(&format!(
        "exit via={via} pid={} uptime_s={uptime_secs}",
        std::process::id()
    ));
}

fn append(line: &str) {
    let path = match secret::state_dir() {
        Ok(dir) => dir.join(FILE_NAME),
        Err(_) => return,
    };
    // 诊断记录写不进去就放弃，不影响主流程。
    let _ = try_append(&path, line);
}

fn try_append(path: &Path, line: &str) -> io::Result<()> {
    let time = clock::local_parts(SystemTime::now())
        .map(|dt| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
            )
        })
        .unwrap_or_else(|| "?".to_owned());
    if trim_needed(path)? {
        rewrite_trimmed(path)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{time} {line}")
}

fn trim_needed(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(meta.len() > MAX_BYTES),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn rewrite_trimmed(path: &Path) -> io::Result<()> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    fs::write(path, keep_recent_lines(&text))
}

/// 只保留最后 `KEEP_LINES` 行，去掉空行；供裁剪与测试共用。
fn keep_recent_lines(text: &str) -> String {
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let excess = lines.len().saturating_sub(KEEP_LINES);
    let mut out = lines.drain(excess..).collect::<Vec<_>>().join("\n");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_most_recent_lines_and_drops_blanks() {
        let text = (1..=250)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let kept = keep_recent_lines(&format!("\n{text}\n\n"));
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(lines.len(), KEEP_LINES);
        assert_eq!(lines[0], "line 51");
        assert_eq!(lines[KEEP_LINES - 1], "line 250");
        assert!(kept.ends_with('\n'));
    }

    #[test]
    fn short_text_is_preserved() {
        assert_eq!(keep_recent_lines("a\nb\n"), "a\nb\n");
        assert_eq!(keep_recent_lines(""), "");
    }
}
