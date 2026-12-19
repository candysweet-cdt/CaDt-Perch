//! Disposable, user-initiated stdio connection. No listening address, shell, sessions or turns.
use super::{
    limits::Snapshot,
    profiles::Session,
    terminal,
    transport::{self, Channel, ReadError},
};
use crate::core::model::{Usage, UsageWindow};
use std::{
    io::{Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::null_mut,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::{Pipes::PeekNamedPipe, Threading::CREATE_NO_WINDOW};

pub(super) type Reader = fn(&Path, &Path, &Session) -> Result<Snapshot, ReadError>;
pub(super) fn read(exe: &Path, user: &Path, s: &Session) -> Result<Snapshot, ReadError> {
    let mut cmd = Command::new(exe);
    cmd.args(["--no-daemon", "app-server", "--listen", "stdio://"])
        .current_dir(&s.work)
        .env_clear()
        .envs(terminal::environment(user, &s.home).map_err(|_| ReadError::Transport)?)
        .creation_flags(CREATE_NO_WINDOW);
    transport::query(Pipe::open(cmd)?)
}
struct OwnedJob(OwnedHandle);
impl OwnedJob {
    fn create() -> Result<Self, ReadError> {
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: unnamed non-inheritable handle, RAII owns it. The kernel terminates assigned
        // children when the last job handle closes, including when the host exits unexpectedly.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(ReadError::Transport);
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: caller supplies a properly sized extended limits structure.
        let ok = unsafe {
            SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err(ReadError::Transport);
        }
        Ok(Self(handle))
    }
    fn own(&self, child: &Child) -> bool {
        // SAFETY: both handles stay live; this child was just spawned for this probe.
        unsafe {
            windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
                self.0.as_raw_handle(),
                child.as_raw_handle(),
            ) != 0
        }
    }
}
struct Pipe {
    _job: OwnedJob,
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    pending: Vec<u8>,
    sent: usize,
}
impl Pipe {
    fn open(mut cmd: Command) -> Result<Self, ReadError> {
        let job = OwnedJob::create()?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ReadError::Transport)?;
        if !job.own(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ReadError::Transport);
        }
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ReadError::Transport);
        };
        Ok(Self {
            _job: job,
            child,
            input: Some(input),
            output,
            pending: Vec::new(),
            sent: 0,
        })
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        drop(self.input.take());
        // This handle belongs only to the hidden instance created here. Never enumerate or kill user clients.
        if self.child.try_wait().ok().flatten().is_none() && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
    }
}
impl Channel for Pipe {
    fn send(&mut self, line: &[u8], deadline: Instant) -> Result<(), ReadError> {
        if Instant::now() >= deadline {
            return Err(ReadError::Timeout);
        }
        self.sent += line.len();
        // Four fixed tiny commands (five if a snapshot changes) fit in a Windows pipe without a reader.
        if self.sent > 768 {
            return Err(ReadError::TooMuchOutput);
        }
        self.input
            .as_mut()
            .ok_or(ReadError::Transport)?
            .write_all(line)
            .map_err(|_| ReadError::Transport)
    }
    fn read_line(&mut self, out: &mut [u8], deadline: Instant) -> Result<usize, ReadError> {
        let mut scanned = 0;
        loop {
            if Instant::now() >= deadline {
                return Err(ReadError::Timeout);
            }
            if let Some(i) = self.pending[scanned..].iter().position(|b| *b == b'\n') {
                let n = scanned + i + 1;
                if n > out.len() {
                    return Err(ReadError::TooMuchOutput);
                }
                out[..n].copy_from_slice(&self.pending[..n]);
                self.pending.drain(..n);
                return Ok(n);
            }
            scanned = self.pending.len();
            if scanned >= out.len() {
                return Err(ReadError::TooMuchOutput);
            }
            let mut available = 0;
            // SAFETY: valid private stdout handle, no borrowed buffer, one OUT count.
            if unsafe {
                PeekNamedPipe(
                    self.output.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            } == 0
            {
                return Err(ReadError::Transport);
            }
            if available == 0 {
                if self
                    .child
                    .try_wait()
                    .map_err(|_| ReadError::Transport)?
                    .is_some()
                {
                    return Err(ReadError::Transport);
                }
                std::thread::sleep(
                    Duration::from_millis(15)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
                continue;
            }
            let mut block = [0; 4096];
            let cap = (available as usize)
                .min(block.len())
                .min(out.len() - scanned);
            let n = self
                .output
                .read(&mut block[..cap])
                .map_err(|_| ReadError::Transport)?;
            if n == 0 {
                return Err(ReadError::Transport);
            }
            self.pending.extend_from_slice(&block[..n]);
        }
    }
}
#[cfg(test)]
mod tests;
pub(super) fn explain(error: ReadError) -> &'static str {
    match error {
        ReadError::NotApplicable => {
            "这份登录不使用 ChatGPT 额度。API 用量请在对应的官方控制台核对。"
        }
        ReadError::IdentityChanged | ReadError::Changed => {
            "查询期间官方配置或额度发生变化；结果已丢弃，请重新查询。"
        }
        ReadError::Timeout => "官方 CLI 未及时响应，已结束本次查询。可稍后重试或输入 /status。",
        ReadError::Unknown => "官方未返回可读额度，不能视为零。可在此配置中输入 /status 核对。",
        ReadError::NeedsLogin => "请先在此独立终端登录。",
        _ => "未能从官方 CLI 获取本次额度。请在该独立终端用 /status 核对。",
    }
}
pub(super) fn view(snapshot: Snapshot, at: SystemTime) -> Usage {
    let mut lines = Vec::new();
    let mut windows = Vec::new();
    let mut ttl = at.checked_add(Duration::from_secs(300)).unwrap_or(at);
    let mut exhausted = false;
    for b in snapshot.buckets {
        let name = b.limit_id.as_deref().unwrap_or("Codex");
        for (kind, w) in [("主窗口", b.primary), ("次窗口", b.secondary)] {
            let Some(w) = w else { continue };
            let window = w
                .window_duration_mins
                .map(|m| format!("{m} 分钟"))
                .unwrap_or_else(|| kind.to_owned());
            let percent = w
                .used_percent
                .map(|n| format!("剩余 {}%", 100 - n))
                .unwrap_or_else(|| "剩余未知".into());
            let mut line = format!("{name} · {window}：{percent}");
            exhausted |= w.used_percent == Some(100);
            let reset = w
                .resets_at
                .and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s)));
            // “查询时距重置 N 分钟”是写死的快照；结构化窗口让界面按当前时间换算。
            windows.push(UsageWindow {
                label: format!("{name} · {window}"),
                line: lines.len(),
                remaining_percent: w.used_percent.map(|n| (100 - n) as f64),
                seconds: w.window_duration_mins.map(u64::from).map(|m| m * 60),
                resets_at: reset,
                ..Default::default()
            });
            if let Some(reset) = reset {
                ttl = ttl.min(reset);
                if let Ok(left) = reset.duration_since(at) {
                    line += &format!("（查询时距重置 {} 分钟）", left.as_secs().div_ceil(60));
                }
            }
            lines.push(line);
        }
        if let Some(c) = b.workspace_credits {
            let value = if c.unlimited == Some(true) {
                Some("不限量".to_owned())
            } else {
                c.balance
            };
            if let Some(v) = value {
                lines.push(format!("{name} · 工作区点数：{v}"));
            } else if let Some(has) = c.has_credits {
                lines.push(format!(
                    "{name} · 工作区点数：{}",
                    if has { "有，数量未知" } else { "无" }
                ));
            }
        }
    }
    if let Some(n) = snapshot.available_resets {
        lines.push(format!("可用重置次数：{n}"));
    }
    Usage {
        lines,
        windows,
        observed_at: at,
        valid_until: ttl,
        exhausted,
    }
}
