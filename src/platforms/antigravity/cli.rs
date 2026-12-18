//! 同步、一次性调用。限时覆盖校验、登录检查和配额查询，不能因切换步骤而重新计时。
use super::{
    Budget, UsageError, UsageSnapshot,
    install::{Image, Version, folder},
    quota,
};
use std::{
    io::{self, Read},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    ptr::null_mut,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, HANDLE},
    System::Threading::CREATE_NO_WINDOW,
    UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_System,
        FOLDERID_Windows,
    },
};

const MAX_OUT: usize = 128 * 1024;
const MAX_ERR: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Status,
    Usage,
}

impl Step {
    pub(super) fn args(self) -> [&'static str; 2] {
        match self {
            Self::Status => ["login", "--status"],
            Self::Usage => ["usage", "--json"],
        }
    }
}

// 不为原始结果实现 Debug，不保留错误文本。
pub(super) struct Reply {
    pub code: Option<i32>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

fn classify(step: Step, reply: &Reply) -> UsageError {
    // 只使用短而明确的错误。任意非 0、空响应、普通网络错误都不能证明登录过期。
    let Ok(err) = std::str::from_utf8(&reply.err) else {
        return UsageError::Unavailable;
    };
    let err = err.trim().to_ascii_lowercase();
    if err.contains("unknown command")
        || err.contains("unknown flag")
        || err.contains("unexpected argument")
        || err.contains("flag provided but not defined")
    {
        UsageError::UnsupportedVersion
    } else if err.contains("api key")
        && (err.contains("not available")
            || err.contains("not supported")
            || err.contains("unsupported"))
    {
        UsageError::UnsupportedContext
    } else if (step == Step::Status && reply.code == Some(1) && err.is_empty())
        || matches!(
            err.as_str(),
            "error: please sign in to view account usage." | "not logged in" | "not signed in"
        )
    {
        UsageError::NeedsLogin
    } else {
        UsageError::Unavailable
    }
}

pub(super) fn query(
    version: Version,
    budget: &Budget<'_>,
    mut run: impl FnMut(Step) -> Result<Reply, UsageError>,
) -> Result<UsageSnapshot, UsageError> {
    budget.check()?;
    // 1.5.22 有 usage，但直到 1.5.28 才有 login --status。旧版不试探执行。
    if version < [1, 5, 28] || version[0] != 1 {
        return Err(UsageError::UnsupportedVersion);
    }
    let checked = |step, reply: Reply| {
        budget.check()?;
        if reply.out.len() > MAX_OUT || reply.err.len() > MAX_ERR {
            return Err(UsageError::OutputLimit);
        }
        if reply.code != Some(0) {
            return Err(classify(step, &reply));
        }
        Ok(reply.out)
    };
    checked(Step::Status, run(Step::Status)?)?;
    budget.check()?;
    let bytes = checked(Step::Usage, run(Step::Usage)?)?;
    let usage = quota::parse(&bytes)?;
    budget.check()?;
    Ok(usage)
}

pub(super) fn run(image: &Image, step: Step, budget: &Budget<'_>) -> Result<Reply, UsageError> {
    let mut cmd = Command::new(&image.path);
    configure(&mut cmd, step)?;
    capture(&mut cmd, budget)
}

fn configure(cmd: &mut Command, step: Step) -> Result<(), UsageError> {
    let system = folder(&FOLDERID_System)?;
    let local = folder(&FOLDERID_LocalAppData)?;
    let profile = folder(&FOLDERID_Profile)?;
    // 不继承工作区目录、可执行搜索路径、密钥、代理脚本和任意 CLI 参数。
    cmd.args(step.args())
        .current_dir(&system)
        .env_clear()
        // 只在本次查询的子进程中禁用自动更新，不改变用户终端或系统设置。
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env("SystemRoot", folder(&FOLDERID_Windows)?)
        .env("PATH", &system)
        .env("APPDATA", folder(&FOLDERID_RoamingAppData)?)
        .env("LOCALAPPDATA", &local)
        .env("HOME", &profile)
        .env("USERPROFILE", &profile)
        .env("TEMP", local.join("Temp"))
        .env("TMP", local.join("Temp"));
    Ok(())
}

#[test]
fn read_commands_are_fixed_and_opt_out_of_updates_locally() {
    for step in [Step::Status, Step::Usage] {
        let mut cmd = Command::new("not-run.exe");
        cmd.env("PERCH_TEST_INHERITED", "synthetic");
        configure(&mut cmd, step).unwrap();
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), step.args());
        assert!(!cmd.get_envs().any(|(k, _)| k == "PERCH_TEST_INHERITED"));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| { k == "AGY_CLI_DISABLE_AUTO_UPDATE" && v == Some("true".as_ref()) })
        );
    }
}

// 已有 windows-sys 特性未含 System::Pipes。只声明这一项现有系统 API，不引入依赖。
#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        pipe: HANDLE,
        data: *mut std::ffi::c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
}

/// 每次最多消费一块，公平读取两路输出。独占读取者只读取当前可用字节，
// 不依赖另一个进程释放继承的写端才结束，避免 read_to_end 或 join 无期限等待。
fn drain(
    pipe: &mut (impl Read + AsRawHandle),
    bytes: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, UsageError> {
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
            Err(UsageError::System)
        };
    }
    if available == 0 {
        return Ok(false);
    }
    if available as usize > limit.saturating_sub(bytes.len()) {
        return Err(UsageError::OutputLimit);
    }
    let mut block = [0u8; 8192];
    let n = block.len().min(available as usize);
    let count = pipe.read(&mut block[..n]).map_err(|_| UsageError::System)?;
    bytes.extend_from_slice(&block[..count]);
    Ok(count != 0)
}

fn collect(child: &mut Child, budget: &Budget<'_>) -> Result<Reply, UsageError> {
    let mut stdout = child.stdout.take().ok_or(UsageError::System)?;
    let mut stderr = child.stderr.take().ok_or(UsageError::System)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    loop {
        budget.check()?;
        // 先取得退出状态、再读尾段，以免恰好在最后一次写入前误判为空。
        let exit = child.try_wait().map_err(|_| UsageError::System)?;
        let got_out = drain(&mut stdout, &mut out, MAX_OUT)?;
        let got_err = drain(&mut stderr, &mut err, MAX_ERR)?;
        if got_out || got_err {
            continue;
        }
        if let Some(status) = exit {
            return Ok(Reply {
                code: status.code(),
                out,
                err,
            });
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

pub(super) fn capture(cmd: &mut Command, budget: &Budget<'_>) -> Result<Reply, UsageError> {
    budget.check()?;
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| UsageError::System)?;
    let result = collect(&mut child, budget);
    if result.is_err() {
        // 仅结束本次创建的子进程，不按名称寻找或干预其他终端。
        let _ = child.kill();
        let _ = child.try_wait();
    }
    result
}
