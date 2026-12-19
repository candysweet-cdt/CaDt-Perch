//! 公网隧道：只用用户自己选定的 cloudflared.exe（程序不下载、不内置、不联网检查更新）。
//! 启动前固定文件并核对离线 Authenticode 签名，签发者须为 Cloudflare；进程放进
//! “句柄关闭即终止”的 Job，栖木退出（包括异常退出）时隧道随之结束。
//! 所有等待都在后台线程；界面只读 `phase()`。

use crate::core::verified_image;
use std::{
    fs::File,
    io::{BufRead, BufReader},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// 签发者显示名必须包含的字样（不区分大小写）；实际证书名以 Cloudflare 的签名为准。
const SIGNER: &str = "cloudflare";
/// 快速隧道（`cloudflared tunnel --url`）分配的域名后缀。
const HOST_SUFFIX: &str = ".trycloudflare.com";
/// 失败时带上的最后一行日志的长度上限。
const LINE_LIMIT: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// 正在核对签名、等待 cloudflared 报出地址。
    Starting,
    /// 公网地址已就绪。
    Online { url: String },
    /// 启动失败，或进程意外退出；地址已失效。
    Failed(String),
}

struct Shared {
    phase: Mutex<Option<Phase>>,
    /// 用户主动停止：进程随后退出时不当作故障。
    stopped: AtomicBool,
    /// 进程本体；停止时从这里结束它。
    child: Mutex<Option<Child>>,
    /// 最后一行非空日志，失败时帮助定位；不含 Key 或对话内容。
    last_line: Mutex<Option<String>>,
}

pub(crate) struct Tunnel {
    shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // 不在这里等待线程：退出路径上只保证 cloudflared 被结束。
        self.shared.stopped.store(true, Ordering::Release);
        kill(&self.shared);
    }
}

impl Tunnel {
    /// 异步启动：调用立刻返回，进展通过 `phase()` 观察。
    pub(crate) fn start(exe: Option<PathBuf>, port: u16) -> Self {
        let shared = Arc::new(Shared {
            phase: Mutex::new(Some(Phase::Starting)),
            stopped: AtomicBool::new(false),
            child: Mutex::new(None),
            last_line: Mutex::new(None),
        });
        let worker = Arc::clone(&shared);
        let supervisor = std::thread::Builder::new()
            .name("perch-tunnel".to_owned())
            .spawn(move || supervise(worker, exe, port))
            .ok();
        if supervisor.is_none() {
            fail(&shared, "系统拒绝了创建后台线程，隧道没有启动。");
        }
        Self { shared, supervisor }
    }

    pub(crate) fn phase(&self) -> Phase {
        self.shared
            .phase
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| Phase::Failed("隧道状态不可用。".to_owned()))
    }

    /// 结束 cloudflared 并等后台线程收尾；地址随之失效。
    pub(crate) fn stop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        kill(&self.shared);
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
    }
}

fn kill(shared: &Shared) {
    if let Ok(mut slot) = shared.child.lock()
        && let Some(child) = slot.as_mut()
    {
        let _ = child.kill();
    }
}

fn fail(shared: &Shared, message: &str) {
    if let Ok(mut phase) = shared.phase.lock() {
        *phase = Some(Phase::Failed(message.to_owned()));
    }
}

/// 从 cloudflared 的一行日志里找出快速隧道的公网地址；没有则返回 None。
fn quick_tunnel_url(line: &str) -> Option<&str> {
    line.split_whitespace()
        .map(|token| token.trim_matches('|'))
        .find(|token| {
            token.strip_prefix("https://").is_some_and(|host| {
                host.len() > HOST_SUFFIX.len()
                    && host.ends_with(HOST_SUFFIX)
                    && !host.contains(['/', ':'])
            })
        })
}

fn note(shared: &Shared, line: &str) {
    let text = line.trim();
    if !text.is_empty()
        && let Ok(mut last) = shared.last_line.lock()
    {
        *last = Some(text.chars().take(LINE_LIMIT).collect());
    }
    if let Some(url) = quick_tunnel_url(line)
        && let Ok(mut phase) = shared.phase.lock()
        && matches!(*phase, Some(Phase::Starting))
    {
        *phase = Some(Phase::Online {
            url: url.to_owned(),
        });
    }
}

/// 固定文件与所在目录（校验到启动之间无法被替换），并核对离线签名。
/// 返回的句柄必须持到进程启动之后再释放。
fn pinned(exe: &Path) -> Option<(File, Vec<File>)> {
    let tree = verified_image::pin_tree(exe.parent()?).ok()?;
    let image = verified_image::pin_image(exe).ok()?;
    let signer = verified_image::signer_name(exe, &image)?;
    signer
        .to_ascii_lowercase()
        .contains(SIGNER)
        .then_some((image, tree))
}

/// 栈上的 Job：线程结束（或栖木退出导致句柄关闭）时，cloudflared 一并被系统结束。
struct OwnedJob(OwnedHandle);

impl OwnedJob {
    fn create() -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: unnamed non-inheritable handle, owned here and released by Drop.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return None;
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure is the exact extended-limit type the call expects.
        let ok = unsafe {
            SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        (ok != 0).then_some(Self(handle))
    }

    fn own(&self, child: &Child) -> bool {
        // SAFETY: both handles are live; the child was just spawned for this tunnel.
        unsafe {
            windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
                self.0.as_raw_handle(),
                child.as_raw_handle(),
            ) != 0
        }
    }
}

fn supervise(shared: Arc<Shared>, exe: Option<PathBuf>, port: u16) {
    let Some(exe) = exe else {
        fail(
            &shared,
            "还没有选择 cloudflared.exe；先在反代页选择你自己的 cloudflared.exe。",
        );
        return;
    };
    let Some((_image, _tree)) = pinned(&exe) else {
        fail(
            &shared,
            "所选文件的数字签名无效，或签发者不是 Cloudflare；栖木不会运行它。请从 Cloudflare 官方发布页重新下载，并放在本机磁盘上。",
        );
        return;
    };
    let Some(job) = OwnedJob::create() else {
        fail(&shared, "系统拒绝了创建进程作业，隧道没有启动。");
        return;
    };
    let mut command = Command::new(&exe);
    command
        .args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{port}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            fail(&shared, "cloudflared 没能启动；请确认该文件可以运行。");
            return;
        }
    };
    if !job.own(&child) {
        let _ = child.kill();
        let _ = child.wait();
        fail(&shared, "系统拒绝了管理 cloudflared 进程，隧道没有启动。");
        return;
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Ok(mut slot) = shared.child.lock() {
        *slot = Some(child);
    }
    // 停止请求可能早于进程登记就到了：登记后补查一次，不让停止方无限等待。
    if shared.stopped.load(Ordering::Acquire) {
        kill(&shared);
        return;
    }
    // cloudflared 的日志走 stderr：单独一个线程读，主管线程读 stdout 并在进程退出时收尾。
    if let Some(stderr) = stderr {
        let sink = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("perch-tunnel-log".to_owned())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    note(&sink, &line);
                }
            });
    }
    if let Some(stdout) = stdout {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            note(&shared, &line);
        }
    }
    // 先把进程从共享槽位里取出来再等：停止方不会被这里的等待挡住锁。
    if let Some(mut child) = shared.child.lock().ok().and_then(|mut slot| slot.take()) {
        let _ = child.wait();
    }
    if shared.stopped.load(Ordering::Acquire) {
        return;
    }
    let last = shared.last_line.lock().ok().and_then(|last| last.clone());
    let online = matches!(
        shared.phase.lock().ok().and_then(|guard| guard.clone()),
        Some(Phase::Online { .. })
    );
    let message = if online {
        "cloudflared 意外退出，公网地址已失效。".to_owned()
    } else {
        format!(
            "cloudflared 在报出地址前退出了。{}",
            last.map(|line| format!("最后一行输出：{line}"))
                .unwrap_or_default()
        )
    };
    fail(&shared, &message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_tunnel_address_is_taken_from_log_lines() {
        let modern = "2026-12-19T02:00:00Z INF |  https://quiet-mouse-example.trycloudflare.com  |  https://example.cloudflareaccess.com |";
        assert_eq!(
            quick_tunnel_url(modern),
            Some("https://quiet-mouse-example.trycloudflare.com")
        );
        let legacy =
            "INF Registered tunnel connection connIndex=0 https://abc-def-ghi.trycloudflare.com";
        assert_eq!(
            quick_tunnel_url(legacy),
            Some("https://abc-def-ghi.trycloudflare.com")
        );
        assert_eq!(
            quick_tunnel_url("INF Initiating graceful shutdown due to signal terminated"),
            None
        );
        assert_eq!(quick_tunnel_url("https://example.com"), None);
        assert_eq!(
            quick_tunnel_url("https://not-the-host.trycloudflare.com.evil.example"),
            None
        );
        assert_eq!(
            quick_tunnel_url("see https://docs.trycloudflare.com/page for help"),
            None
        );
    }

    #[test]
    fn missing_or_unsigned_binary_fails_without_running_anything() {
        let mut tunnel = Tunnel::start(None, 8787);
        tunnel_stop_wait(&mut tunnel);
        assert!(matches!(tunnel.phase(), Phase::Failed(message) if message.contains("还没有选择")));

        // 一个不是 cloudflared、也没有签名的 exe：签名核对不通过，绝不会被执行。
        let dir = std::env::temp_dir().join(format!("cadt-tunnel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("cloudflared.exe");
        std::fs::write(&exe, b"not a real executable").unwrap();
        let mut tunnel = Tunnel::start(Some(exe.clone()), 8787);
        tunnel_stop_wait(&mut tunnel);
        match tunnel.phase() {
            Phase::Failed(message) => assert!(message.contains("签名"), "{message}"),
            other => panic!("未签名的文件必须失败：{other:?}"),
        }
        // 签名核对期间文件一直被固定；隧道结束后才能删除。
        assert!(pinned(&exe).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 等主管线程收尾：这里的结果都由线程给出，最多等几秒。
    fn tunnel_stop_wait(tunnel: &mut Tunnel) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while matches!(tunnel.phase(), Phase::Starting) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        tunnel.stop();
    }
}
