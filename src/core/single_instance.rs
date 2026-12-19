//! 单实例：重复启动 exe 时不新开进程，而是唤起已在运行实例的主窗口。
//!
//! 用命名互斥体判断是否已有实例；已有实例时向它的托盘隐藏窗口投递注册消息，
//! 由该窗口走与托盘菜单「显示主窗口」相同的 egui 视图命令路径，避免跨进程直接
//! ShowWindow 导致 winit 的可见状态脱节。

use std::{ptr, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsIconic, PostMessageW,
        RegisterWindowMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    },
};

use super::{
    tray::{SHOW_MESSAGE_NAME, TRAY_WINDOW_CLASS},
    wide_str,
};

const MUTEX_NAME: &str = "CaDtPerch.SingleInstance.v1";
const WAKE_RETRY_COUNT: u32 = 30;
const WAKE_RETRY_INTERVAL_MS: u64 = 50;

/// 主实例持有的单实例锁；进程退出时由系统释放命名互斥体。
pub(crate) struct InstanceLock {
    handle: Option<HANDLE>,
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // SAFETY: handle 由 CreateMutexW 创建且仅在此处关闭一次。
            unsafe {
                CloseHandle(handle);
            }
        }
    }
}

/// 尝试成为唯一实例。已有实例时先请求它显示主窗口并返回 None，调用方直接退出。
/// 互斥体创建失败时按主实例继续启动，不因单实例机制故障而打不开程序。
pub(crate) fn acquire() -> Option<InstanceLock> {
    acquire_impl(true)
}

/// 同 [`acquire`]，但已有实例时静默退出：开机自启遇到已经在运行的栖木，不把主窗口弹到前台。
pub(crate) fn acquire_quiet() -> Option<InstanceLock> {
    acquire_impl(false)
}

fn acquire_impl(wake: bool) -> Option<InstanceLock> {
    let Some(name) = wide_str(MUTEX_NAME) else {
        return Some(InstanceLock { handle: None });
    };
    // SAFETY: name 在调用期间存活；使用默认安全属性，句柄只用于持有命名互斥体。
    let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Some(InstanceLock { handle: None });
    }
    // SAFETY: 紧接 CreateMutexW 读取错误码，中间没有其他 FFI 调用。
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: 本进程刚拿到该互斥体句柄，立即关闭即可，锁仍由原实例持有。
        unsafe {
            CloseHandle(handle);
        }
        if wake {
            wake_existing();
        }
        return None;
    }
    Some(InstanceLock {
        handle: Some(handle),
    })
}

/// 是否已有另一个实例在运行。命令行子命令据此提示：写操作与主程序之间只有各平台自己的文件锁。
pub(crate) fn another_instance_running() -> bool {
    let Some(name) = wide_str(MUTEX_NAME) else {
        return false;
    };
    // SAFETY: 只创建或打开命名互斥体来判断存在性；句柄立即关闭，不改变已有实例的锁。
    unsafe {
        let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        // SAFETY: 紧接 CreateMutexW 读取错误码。
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        CloseHandle(handle);
        exists
    }
}

/// 请求已有实例把主窗口带到前台；找不到任何窗口时返回 false（可能仍在启动）。
fn wake_existing() -> bool {
    let Some(tray_class) = wide_str(TRAY_WINDOW_CLASS) else {
        return false;
    };
    let Some(show_name) = wide_str(SHOW_MESSAGE_NAME) else {
        return false;
    };
    let Some(title) = wide_str(crate::APP_TITLE) else {
        return false;
    };
    // SAFETY: 字符串在调用期间存活；同名字符串在各进程注册会得到相同的消息号。
    let show_message = unsafe { RegisterWindowMessageW(show_name.as_ptr()) };
    for _ in 0..WAKE_RETRY_COUNT {
        // SAFETY: 按类名查找顶层窗口，只读。
        let tray = unsafe { FindWindowW(tray_class.as_ptr(), ptr::null()) };
        if !tray.is_null() && show_message != 0 {
            grant_foreground(tray);
            // SAFETY: 向旧实例的托盘窗口投递唤醒消息；失败说明窗口正在销毁，下一轮重试。
            if unsafe { PostMessageW(tray, show_message, 0, 0) } != 0 {
                return true;
            }
        }
        // SAFETY: 按标题查找顶层窗口，只读。
        let main = unsafe { FindWindowW(ptr::null(), title.as_ptr()) };
        if !main.is_null() {
            // 托盘不可用（或尚未装好）的实例主窗口本来就可见，只把它提到前台；
            // 不直接改可见性，避免与 winit 的内部隐藏状态脱节。
            grant_foreground(main);
            // SAFETY: 只对刚查到的顶层窗口恢复最小化并置前。
            unsafe {
                if IsIconic(main) != 0 {
                    ShowWindow(main, SW_RESTORE);
                }
                SetForegroundWindow(main);
            }
            return true;
        }
        thread::sleep(Duration::from_millis(WAKE_RETRY_INTERVAL_MS));
    }
    false
}

/// 新启动进程拥有前台权限，授权给目标窗口所属进程，让它的置前操作不被系统拦截。
fn grant_foreground(hwnd: HWND) {
    let mut pid: u32 = 0;
    // SAFETY: pid 是本地变量，hwnd 是刚查到的顶层窗口。
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid != 0 {
        // SAFETY: 仅授予前台权限，不改变窗口状态。
        unsafe {
            AllowSetForegroundWindow(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_and_message_names_are_valid_wide_strings() {
        assert!(wide_str(MUTEX_NAME).is_some());
        assert!(wide_str(TRAY_WINDOW_CLASS).is_some());
        assert!(wide_str(SHOW_MESSAGE_NAME).is_some());
    }
}
