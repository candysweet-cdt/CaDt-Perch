//! 只向新的原生控制台交付官方 TUI，不继承宿主句柄、认证环境或工作目录。
//! 首次登录、授权与后续状态均在官方界面，栖木不捕获输出。

use super::PlatformError;
use crate::core::wide_os;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::CloseHandle,
        System::{
            Com::CoTaskMemFree,
            Threading::{
                CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                PROCESS_INFORMATION, STARTUPINFOW,
            },
        },
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
            FOLDERID_RoamingAppData, FOLDERID_Windows, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

pub(super) fn user() -> Result<PathBuf, PlatformError> {
    folder(&FOLDERID_Profile)
}

fn folder(id: &GUID) -> Result<PathBuf, PlatformError> {
    let mut raw = null_mut();
    // SAFETY: 系统返回 NUL 结尾的宽字符串，复制后释放一次。不创建、检查或遍历目录。
    unsafe {
        let status = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut raw);
        if status < 0 || raw.is_null() {
            CoTaskMemFree(raw.cast());
            return Err(PlatformError::System);
        }
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)));
        CoTaskMemFree(raw.cast());
        Ok(path)
    }
}

pub(super) struct Request {
    pub exe: Vec<u16>,
    pub args: Vec<u16>,
    pub env: Vec<u16>,
    pub cwd: Vec<u16>,
}

fn path_arg(path: &Path) -> Result<Vec<u16>, PlatformError> {
    wide_os(path.as_os_str()).ok_or(PlatformError::System)
}

pub(super) fn environment(
    user: &Path,
    home: &Path,
) -> Result<Vec<(&'static str, PathBuf)>, PlatformError> {
    let windows = folder(&FOLDERID_Windows)?;
    let local = folder(&FOLDERID_LocalAppData)?;
    let system = windows.join("System32");
    let temp = local.join("Temp");
    let path = std::env::join_paths([
        system.clone(),
        windows.clone(),
        system.join(r"WindowsPowerShell\v1.0"),
    ])
    .map_err(|_| PlatformError::System)?;
    // Unicode 环境块按名称排序并以双 NUL 结束；不用父进程环境拼装。
    Ok(vec![
        ("APPDATA", folder(&FOLDERID_RoamingAppData)?),
        ("CODEX_HOME", home.to_owned()),
        ("COMSPEC", system.join("cmd.exe")),
        ("LOCALAPPDATA", local),
        ("PATH", PathBuf::from(path)),
        ("PROGRAMDATA", folder(&FOLDERID_ProgramData)?),
        ("PROGRAMFILES", folder(&FOLDERID_ProgramFiles)?),
        ("SYSTEMROOT", windows.clone()),
        ("TEMP", temp.clone()),
        ("TMP", temp),
        ("USERPROFILE", user.to_owned()),
        ("WINDIR", windows),
    ])
}

impl Request {
    pub(super) fn new(
        exe: &Path,
        user: &Path,
        home: &Path,
        work: &Path,
    ) -> Result<Self, PlatformError> {
        let mut env = Vec::new();
        for (key, value) in environment(user, home)? {
            env.extend(key.encode_utf16());
            env.push(u16::from(b'='));
            env.extend(path_arg(&value)?);
        }
        env.push(0);
        Ok(Self {
            exe: path_arg(exe)?,
            args: "codex.exe --no-daemon\0".encode_utf16().collect(),
            env,
            cwd: path_arg(work)?,
        })
    }
}

pub(super) fn start(mut request: Request) -> Result<(), PlatformError> {
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: 应用为已核验绝对路径；命令行可写、三个字符串以 NUL 结尾，环境双 NUL。
    // Win32 仅在此调用内使用各缓冲区。不给父进程标准句柄，新控制台自行分配。
    let started = unsafe {
        CreateProcessW(
            request.exe.as_ptr(),
            request.args.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            request.env.as_ptr().cast(),
            request.cwd.as_ptr(),
            &si,
            &mut pi,
        )
    };
    if started == 0 {
        return Err(PlatformError::Message(
            "启动 Codex CLI 失败，请检查官方独立版和本机权限。".into(),
        ));
    }
    // SAFETY: 仅关闭成功创建时交给本进程的句柄；不等待或终止用户的 CLI。
    unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    Ok(())
}
