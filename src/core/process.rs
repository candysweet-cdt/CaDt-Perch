//! 进程边界：枚举本机进程、按镜像名或完整路径匹配、温和关闭已核验客户端以及启动客户端。
//! 终止与关闭请求只接受平台层核验过的可执行文件路径；不按名称或 PID 猜测外部进程。

use super::wide_os;
use std::{
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE, LPARAM},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, OpenProcess, PROCESS_INFORMATION,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
            STARTUPINFOW, TerminateProcess, WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
};

/// 等待进程句柄所需的访问位（`SYNCHRONIZE`，与 FILE_ACCESS_RIGHTS 中的值相同）。
const SYNCHRONIZE: u32 = 0x0010_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessError {
    /// 无法枚举本机进程。
    Enumerate,
    /// 可执行文件无效或系统拒绝启动。
    Launch,
    /// 路径或参数含 NUL 等无效字符。
    InvalidPath,
    /// 无法向已核验的客户端进程发出关闭或结束请求。
    Stop,
}

impl std::fmt::Display for ProcessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Enumerate => "无法读取本机进程列表，请稍后重试。",
            Self::Launch => "无法启动客户端，请确认程序位置有效并且可以执行。",
            Self::InvalidPath => "程序路径或参数无效（包含不允许的字符）。",
            Self::Stop => "无法关闭或结束客户端进程，请手动退出后重试。",
        })
    }
}

impl std::error::Error for ProcessError {}

/// 一个进程的可见信息。受保护进程可能拿不到完整路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// 镜像名（如 `WorkBuddy.exe`）。
    pub image_name: String,
    /// 完整可执行路径；取不到时为 None。
    pub executable: Option<PathBuf>,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: 只关闭由 OpenProcess 返回、且仅由本结构拥有的句柄。
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// 枚举当前会话可见的全部进程；拿不到完整路径的进程仍会列出（`executable` 为 None）。
pub fn list_processes() -> Result<Vec<ProcessInfo>, ProcessError> {
    // SAFETY: 快照句柄由本函数持有并在枚举结束后关闭。
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return Err(ProcessError::Enumerate);
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut processes = Vec::new();
    // SAFETY: entry 大小已按结构体设置，结构体由本函数持有。
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while more != 0 {
        let end = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let image_name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        let pid = entry.th32ProcessID;
        match executable_of(pid) {
            ExecutableQuery::Found(executable) => processes.push(ProcessInfo {
                pid,
                image_name,
                executable: Some(executable),
            }),
            ExecutableQuery::Unreadable => processes.push(ProcessInfo {
                pid,
                image_name,
                executable: None,
            }),
            // 进程在快照生成之后立即退出：不列入结果，避免调用方把“刚退出”误判成“无法核实的运行中进程”。
            ExecutableQuery::Gone => {}
        }
        // SAFETY: 同上，entry 在下一次调用期间保持有效。
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    // SAFETY: GetLastError 只读当前线程状态；必须在 CloseHandle 之前读取枚举结果。
    let end = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    // SAFETY: snapshot 来自 CreateToolhelp32Snapshot，此后不再使用。
    unsafe {
        CloseHandle(snapshot);
    }
    if end != windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES || processes.is_empty() {
        return Err(ProcessError::Enumerate);
    }
    Ok(processes)
}

/// 镜像名匹配（不区分大小写），如 `WorkBuddy.exe`。
pub fn find_by_image(image_name: &str) -> Result<Vec<ProcessInfo>, ProcessError> {
    Ok(list_processes()?
        .into_iter()
        .filter(|process| process.image_name.eq_ignore_ascii_case(image_name))
        .collect())
}

/// 完整可执行路径匹配（不区分大小写）。同一 Electron 安装会有多个进程，全部返回。
pub fn find_by_executable(executable: &Path) -> Result<Vec<ProcessInfo>, ProcessError> {
    Ok(list_processes()?
        .into_iter()
        .filter(|process| {
            process
                .executable
                .as_deref()
                .is_some_and(|path| same_executable(path, executable))
        })
        .collect())
}

/// 启动可执行文件，不等待其退出；返回新进程的 pid。
/// `args` 为附加命令行参数（不含程序路径），原样传入；调用方负责保证内容可信。
pub fn launch(
    executable: &Path,
    args: Option<&str>,
    working_dir: Option<&Path>,
) -> Result<u32, ProcessError> {
    spawn(executable, args, working_dir, CREATE_UNICODE_ENVIRONMENT)
}

struct CloseContext {
    pids: Vec<u32>,
    posted: usize,
}

unsafe extern "system" fn close_window(hwnd: HANDLE, lparam: LPARAM) -> i32 {
    // SAFETY: lparam 指向 EnumWindows 同步调用期间存活的 CloseContext。
    let context = unsafe { &mut *(lparam as *mut CloseContext) };
    let mut pid = 0u32;
    // SAFETY: hwnd 由系统在枚举回调中提供；pid 是本栈上的可写输出。
    if unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } != 0 && context.pids.contains(&pid) {
        // SAFETY: 只向已核对可执行路径的进程窗口投递 WM_CLOSE，不强制结束也不关闭句柄。
        if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
            context.posted += 1;
        }
    }
    1
}

/// 向路径与 `executable` 完整匹配的进程的顶层窗口投递 WM_CLOSE（温和关闭）。
/// 只影响已核验路径；没有窗口的辅助进程由主进程退出时自行结束。返回是否至少投递过一个窗口。
pub fn post_close(executable: &Path) -> Result<bool, ProcessError> {
    let pids: Vec<u32> = find_by_executable(executable)?
        .into_iter()
        .map(|process| process.pid)
        .collect();
    if pids.is_empty() {
        return Ok(false);
    }
    let mut context = CloseContext { pids, posted: 0 };
    // SAFETY: 回调同步执行期间 context 存活；lparam 只携带其地址，回调仍是本模块函数。
    unsafe {
        EnumWindows(
            Some(close_window),
            (&mut context as *mut CloseContext) as LPARAM,
        );
    }
    Ok(context.posted > 0)
}

/// 轮询直到路径匹配的进程全部退出或超时；返回是否已全部退出。
pub fn wait_exit(executable: &Path, timeout: std::time::Duration) -> Result<bool, ProcessError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if find_by_executable(executable)?.is_empty() {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}

/// 结束路径与 `executable` 完整匹配的进程（仅在用户明确确认“关闭并切换”后使用）。
/// 仍按完整路径匹配，不对同名但不同位置的进程生效；返回是否已无残留。
pub fn terminate_verified(executable: &Path) -> Result<bool, ProcessError> {
    let targets = find_by_executable(executable)?;
    for process in targets {
        // SAFETY: 只请求终止与同步权限；句柄由 OwnedHandle 关闭。
        let raw = unsafe { OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, process.pid) };
        if raw.is_null() {
            continue;
        }
        let handle = OwnedHandle(raw);
        // SAFETY: handle 有效且由本结构拥有。
        unsafe {
            TerminateProcess(handle.0, 1);
            WaitForSingleObject(handle.0, 2000);
        }
    }
    Ok(find_by_executable(executable)?.is_empty())
}

fn spawn(
    executable: &Path,
    args: Option<&str>,
    working_dir: Option<&Path>,
    flags: u32,
) -> Result<u32, ProcessError> {
    let app = wide_os(executable.as_os_str()).ok_or(ProcessError::InvalidPath)?;
    let mut command: Vec<u16> = Vec::new();
    command.push(u16::from(b'"'));
    command.extend(executable.as_os_str().encode_wide());
    command.push(u16::from(b'"'));
    if let Some(args) = args.filter(|args| !args.is_empty()) {
        if args.encode_utf16().any(|unit| unit == 0) {
            return Err(ProcessError::InvalidPath);
        }
        command.push(u16::from(b' '));
        command.extend(args.encode_utf16());
    }
    if command.contains(&0) {
        return Err(ProcessError::InvalidPath);
    }
    command.push(0);
    let cwd = match working_dir {
        Some(dir) => Some(wide_os(dir.as_os_str()).ok_or(ProcessError::InvalidPath)?),
        None => None,
    };
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: 所有字符串以 NUL 结尾且在调用期间存活；command 为可写缓冲区；输出结构由本函数持有。
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            command.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            flags,
            ptr::null(),
            cwd.as_ref().map_or(ptr::null(), |dir| dir.as_ptr()),
            &startup,
            &mut info,
        )
    };
    if ok == 0 {
        return Err(ProcessError::Launch);
    }
    let pid = info.dwProcessId;
    // SAFETY: 成功返回后两个句柄由本函数关闭。
    unsafe {
        if !info.hThread.is_null() {
            CloseHandle(info.hThread);
        }
        if !info.hProcess.is_null() {
            CloseHandle(info.hProcess);
        }
    }
    Ok(pid)
}

/// 查询一个 PID 的完整可执行路径；区分“进程已退出”和“进程存在但读不到路径”。
#[derive(Clone, Debug, PartialEq, Eq)]
enum ExecutableQuery {
    Found(PathBuf),
    /// PID 已不存在：`OpenProcess` 返回 `ERROR_INVALID_PARAMETER`（典型场景是快照生成后进程刚退出）。
    Gone,
    /// 进程仍存在，但当前权限或系统拒绝读取路径。
    Unreadable,
}

fn executable_of(pid: u32) -> ExecutableQuery {
    // SAFETY: 只请求查询权限，句柄在本函数结束时关闭。
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        // SAFETY: GetLastError 只读当前线程状态，紧跟在失败的 OpenProcess 之后调用。
        let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        return if error == ERROR_INVALID_PARAMETER {
            ExecutableQuery::Gone
        } else {
            ExecutableQuery::Unreadable
        };
    }
    let handle = OwnedHandle(raw);
    let mut buffer = vec![0u16; 1024];
    let Ok(mut len) = u32::try_from(buffer.len()) else {
        return ExecutableQuery::Unreadable;
    };
    // SAFETY: 缓冲区长度由 len 说明，函数最多写入 len 个 UTF-16 单元。
    let ok = unsafe { QueryFullProcessImageNameW(handle.0, 0, buffer.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 {
        return ExecutableQuery::Unreadable;
    }
    ExecutableQuery::Found(PathBuf::from(String::from_utf16_lossy(
        &buffer[..len as usize],
    )))
}

fn same_executable(left: &Path, right: &Path) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_exe(name: &str) -> Option<PathBuf> {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from)?;
        let path = root.join("System32").join(name);
        path.is_file().then_some(path)
    }

    #[test]
    fn own_process_is_listed_with_executable() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let list = list_processes().unwrap();
        let found = list
            .iter()
            .find(|process| process.pid == me)
            .expect("当前进程应在列表中");
        assert!(found.image_name.to_ascii_lowercase().ends_with(".exe"));
        assert!(
            found
                .executable
                .as_deref()
                .is_some_and(|path| same_executable(path, &exe))
        );
        assert!(
            find_by_image(&found.image_name)
                .unwrap()
                .iter()
                .any(|process| process.pid == me)
        );
        assert!(
            find_by_executable(&exe)
                .unwrap()
                .iter()
                .any(|process| process.pid == me)
        );
    }

    #[test]
    fn missing_executable_matches_nothing() {
        let missing = Path::new(r"C:\cadt-perch-does-not-exist\missing.exe");
        assert!(find_by_executable(missing).unwrap().is_empty());
    }

    #[test]
    fn launch_rejects_embedded_nul_arguments() {
        let Some(cmd) = system_exe("cmd.exe") else {
            return;
        };
        assert_eq!(
            launch(&cmd, Some("/c\0whoami"), None).unwrap_err(),
            ProcessError::InvalidPath
        );
    }

    #[test]
    fn nonexistent_pid_is_classified_as_gone() {
        // 不存在的 PID 与“快照后刚退出”走同一条系统错误码，应视为已退出而不是无法核实。
        assert_eq!(executable_of(0xFFFF_FFE0), ExecutableQuery::Gone);
        // 自己的进程必须能读到完整路径。
        assert!(matches!(
            executable_of(std::process::id()),
            ExecutableQuery::Found(_)
        ));
    }

    #[test]
    fn invalid_executable_path_fails_to_launch() {
        let missing = Path::new(r"C:\cadt-perch-does-not-exist\missing.exe");
        assert_eq!(
            launch(missing, None, None).unwrap_err(),
            ProcessError::Launch
        );
    }
}
