//! Qoder 客户端自带的设备身份组件（`resources\umid\runtime-info.exe`）。
//! 官方客户端查询活动与领取前都会运行它，取得按账号生成的风控身份；国际版服务端只对带这组
//! 身份的请求下发每日积分活动。只运行已核验安装目录内、离线签名有效的组件；
//! 账号标识经 stdin 传入，输出不落盘、不进日志或错误提示。

use crate::core::verified_image;
use std::{
    fs,
    io::{self, Read, Write},
    os::windows::{fs::MetadataExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::ERROR_BROKEN_PIPE,
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::{Pipes::PeekNamedPipe, Threading::CREATE_NO_WINDOW},
};

/// 组件的发布者（国内版 0.5.7–0.6.11 本机核对）；签名无效或发布者未知时不运行。
const PUBLISHERS: &[&str] = &[
    "BRIGHT ZENITH PRIVATE LIMITED",
    "Alibaba Cloud Computing Co., Ltd.",
];
/// 与官方客户端一致：超时后结束组件，输出上限 1 MiB。
const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_OUTPUT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// 安装目录内没有找到组件。
    Missing,
    /// 组件的离线签名无效或不是已知发布者，未运行。
    Untrusted,
    /// 组件没有成功运行，或没有在限时内给出可读输出。
    Failed,
}

impl Failure {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Missing => "本机未找到 Qoder 客户端自带的设备身份组件。",
            Self::Untrusted => "Qoder 客户端自带的设备身份组件未通过签名校验，未运行。",
            Self::Failed => "Qoder 客户端的设备身份组件运行未成功。",
        }
    }
}

/// 组件所在的 `resources` 目录。启动器管理的 `.qoder-versions\<版本>\resources` 是实际运行的
/// 版本，顶层 `resources` 可能只是首装残留，所以版本目录（最新优先）排在前面。
pub(super) fn resources(root: &Path) -> Option<PathBuf> {
    let mut candidates = versioned(root);
    candidates.push(root.join("resources"));
    candidates
        .into_iter()
        .find(|path| component(path).is_some())
}

/// 版本目录下的 `resources`，版本号按数值从新到旧；下载到一半、还没有组件的目录不算。
fn versioned(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root.join(".qoder-versions")) else {
        return Vec::new();
    };
    let mut versions: Vec<(Vec<u32>, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let key: Option<Vec<u32>> = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(|part| part.parse().ok())
                .collect();
            Some((key?, entry.path().join("resources")))
        })
        .collect();
    versions.sort_by(|left, right| right.0.cmp(&left.0));
    versions.into_iter().map(|(_, path)| path).collect()
}

/// 只接受普通文件；目录连接等重解析点可能是别处的内容，不当作官方组件。
pub(super) fn component(resources: &Path) -> Option<PathBuf> {
    let exe = resources.join("umid").join("runtime-info.exe");
    fs::symlink_metadata(&exe)
        .is_ok_and(|meta| {
            meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        })
        .then_some(exe)
}

/// 运行一次组件并返回首行输出。`account` 是账号标识，不是凭据。
pub(super) fn run(exe: &Path, environment: u8, account: &str) -> Result<String, Failure> {
    let _image = verified_image::pin_image(exe).map_err(|_| Failure::Missing)?;
    if !verified_image::signer_name(exe, &_image)
        .is_some_and(|signer| PUBLISHERS.contains(&signer.as_str()))
    {
        return Err(Failure::Untrusted);
    }
    // 固定住的句柄保持到运行结束：校验与运行的是同一个文件。
    exchange(
        exe,
        &[&environment.to_string(), "--account-stdin"],
        &serde_json::json!({ "account": account }).to_string(),
        TIMEOUT,
    )
}

/// 运行程序、经 stdin 送入一行、取回 stdout 首行；没有换行时取退出码为 0 的全部输出。
/// 超时或出错时只结束本次创建的子进程，不按名称寻找其他进程。
fn exchange(exe: &Path, args: &[&str], input: &str, timeout: Duration) -> Result<String, Failure> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| Failure::Failed)?;
    let result = collect(&mut child, input, timeout);
    if child.try_wait().ok().flatten().is_none() && child.kill().is_ok() {
        let _ = child.wait();
    }
    result
}

fn collect(child: &mut Child, input: &str, timeout: Duration) -> Result<String, Failure> {
    let mut stdin = child.stdin.take().ok_or(Failure::Failed)?;
    let mut stdout = child.stdout.take().ok_or(Failure::Failed)?;
    // 组件提前退出或不再读取时写入会失败；是否有结果只看它的输出。
    let _ = writeln!(stdin, "{input}");
    drop(stdin);
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    loop {
        // 先取退出状态再读尾段，以免恰好在最后一次写入前误判为空。
        let exit = child.try_wait().map_err(|_| Failure::Failed)?;
        let read = drain(&mut stdout, &mut out)?;
        if let Some(newline) = out.iter().position(|&byte| byte == b'\n') {
            return line(&out[..newline]);
        }
        if !read && let Some(status) = exit {
            return if status.success() {
                line(&out)
            } else {
                Err(Failure::Failed)
            };
        }
        if Instant::now() >= deadline {
            return Err(Failure::Failed);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// 独占读取者只读取当前可用字节，不依赖另一个进程释放继承的写端才结束。
fn drain(pipe: &mut ChildStdout, out: &mut Vec<u8>) -> Result<bool, Failure> {
    let mut available = 0;
    // SAFETY: 句柄由此函数独占借用，只有 available 是非空输出，调用期间有效。
    let ok = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    };
    if ok == 0 {
        return if io::Error::last_os_error().raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            Ok(false)
        } else {
            Err(Failure::Failed)
        };
    }
    if available == 0 {
        return Ok(false);
    }
    if available as usize > MAX_OUTPUT.saturating_sub(out.len()) {
        return Err(Failure::Failed);
    }
    let mut block = [0u8; 8192];
    let count = block.len().min(available as usize);
    let read = pipe
        .read(&mut block[..count])
        .map_err(|_| Failure::Failed)?;
    out.extend_from_slice(&block[..read]);
    Ok(read != 0)
}

fn line(bytes: &[u8]) -> Result<String, Failure> {
    let text = std::str::from_utf8(bytes).map_err(|_| Failure::Failed)?;
    Ok(text.trim_end_matches('\r').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::crypto;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-qoder-umid-{name}-{}",
                crypto::hex_lower(&crypto::random_bytes(4).unwrap_or_default())
            ));
            fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn system_exe(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("SystemRoot")
            .map(PathBuf::from)?
            .join("System32")
            .join(name);
        path.is_file().then_some(path)
    }

    #[test]
    fn resources_prefers_the_newest_version_then_the_install_dir() {
        let temp = TempDir::new("locate");
        let root = &temp.0;
        // 什么都没有：不凭空给出位置。
        assert!(resources(root).is_none());

        // 顶层 resources 是首装残留；有版本目录时用版本目录里最新的。
        fs::create_dir_all(root.join("resources").join("umid")).unwrap();
        fs::write(root.join("resources/umid/runtime-info.exe"), b"stale").unwrap();
        assert_eq!(resources(root), Some(root.join("resources")));

        let versioned = |version: &str| {
            let path = root
                .join(".qoder-versions")
                .join(version)
                .join("resources")
                .join("umid");
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("runtime-info.exe"), b"fixture").unwrap();
        };
        versioned("0.6.9");
        versioned("0.6.11");
        versioned("0.5.7");
        // 下载到一半的目录没有组件，不算可用版本；版本号按数值比较而不是字典序。
        fs::create_dir_all(root.join(".qoder-versions").join("0.7.0")).unwrap();
        fs::write(
            root.join(".qoder-versions")
                .join("0.7.0.qoder-update-ready.json"),
            b"{}",
        )
        .unwrap();
        assert_eq!(
            component(&resources(root).unwrap()).unwrap(),
            root.join(".qoder-versions/0.6.11/resources/umid/runtime-info.exe")
        );

        // 版本目录都不可用时退回顶层 resources。
        fs::remove_dir_all(root.join(".qoder-versions")).unwrap();
        assert_eq!(resources(root), Some(root.join("resources")));
    }

    #[test]
    fn component_must_be_an_ordinary_file() {
        let temp = TempDir::new("component");
        assert!(component(&temp.0).is_none());
        fs::create_dir_all(temp.0.join("umid")).unwrap();
        fs::write(temp.0.join("umid/runtime-info.exe"), b"fixture").unwrap();
        assert!(component(&temp.0).is_some());
        fs::remove_file(temp.0.join("umid/runtime-info.exe")).unwrap();
        fs::create_dir(temp.0.join("umid/runtime-info.exe")).unwrap();
        assert!(component(&temp.0).is_none());
    }

    #[test]
    fn exchange_feeds_stdin_and_returns_the_first_line() {
        let Some(cmd) = system_exe("cmd.exe") else {
            return;
        };
        // findstr 原样回显含 account 的输入行，用来验证管道往返。
        let output = exchange(
            &cmd,
            &["/d", "/c", "findstr account"],
            "{\"account\":\"fixture-user\"}",
            Duration::from_secs(10),
        )
        .expect("exchange");
        assert_eq!(output, "{\"account\":\"fixture-user\"}");
    }

    #[test]
    fn exchange_reports_failures_and_gives_up_at_the_deadline() {
        let missing = Path::new(r"C:\cadt-perch-does-not-exist\runtime-info.exe");
        assert_eq!(
            exchange(missing, &["0"], "{}", Duration::from_secs(1)).unwrap_err(),
            Failure::Failed
        );
        let Some(cmd) = system_exe("cmd.exe") else {
            return;
        };
        assert_eq!(
            exchange(&cmd, &["/d", "/c", "exit 3"], "{}", Duration::from_secs(5)).unwrap_err(),
            Failure::Failed
        );
        let Some(shell) = system_exe("WindowsPowerShell")
            .map(|dir| dir.join("v1.0").join("powershell.exe"))
            .filter(|path| path.is_file())
        else {
            return;
        };
        let started = Instant::now();
        let failure = exchange(
            &shell,
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ],
            "",
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(failure, Failure::Failed);
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
