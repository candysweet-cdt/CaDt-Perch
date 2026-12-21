//! Windows 快捷方式（.lnk）的最小写入与读取：按 vtable 直接调用 IShellLinkW / IPersistFile。
//! windows-sys 0.61 不再附带 COM 接口定义，这里只声明用得到的方法；接口布局、CLSID 与 IID
//! 都是公开且稳定的值。调用方在后台线程使用（COM 在该线程上初始化并在结束时释放）。

use super::{wide_os, wide_str};
use std::{
    ffi::c_void,
    fmt,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, MutexGuard},
};
use windows_sys::Win32::{
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Shell::ShellLink,
};
use windows_sys::core::{GUID, HRESULT};

/// COM 的 HRESULT：非负即成功。
type Hz = HRESULT;

/// IID_IShellLinkW {000214F9-0000-0000-C000-000000000046}（末尾 EE 是 ANSI 版 IShellLinkA，不要混用）
const IID_SHELL_LINK: GUID = GUID {
    data1: 0x0002_14f9,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
/// IID_IPersistFile {0000010B-0000-0000-C000-000000000046}
const IID_PERSIST_FILE: GUID = GUID {
    data1: 0x0000_010b,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutError {
    /// COM 初始化或创建 ShellLink 对象失败。
    Com,
    /// 路径、参数或说明含无法转换的字符。
    Invalid,
    /// 读写 .lnk 文件失败。
    Io,
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Com => "系统拒绝了创建快捷方式的请求，请稍后再试。",
            Self::Invalid => "快捷方式的目标路径或参数含有无法使用的字符。",
            Self::Io => "无法写入或读取快捷方式，请检查「启动」文件夹是否可写。",
        })
    }
}

#[repr(C)]
struct Unknown {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hz,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// IShellLinkW 的 vtable；用不到的方法保留占位以维持顺序。
#[repr(C)]
struct ShellLinkVtable {
    unknown: Unknown,
    get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> Hz,
    get_id_list: *const c_void,
    set_id_list: *const c_void,
    get_description: *const c_void,
    set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> Hz,
    get_working_directory: *const c_void,
    set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> Hz,
    get_arguments: unsafe extern "system" fn(*mut c_void, *mut u16, i32) -> Hz,
    set_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> Hz,
    get_hotkey: *const c_void,
    set_hotkey: *const c_void,
    get_show_cmd: *const c_void,
    set_show_cmd: *const c_void,
    get_icon_location: *const c_void,
    set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> Hz,
    set_relative_path: *const c_void,
    resolve: *const c_void,
    set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> Hz,
}

/// IPersistFile 的 vtable；注意基类 IPersist 的 GetClassID 也占一个槽位。
#[repr(C)]
struct PersistFileVtable {
    unknown: Unknown,
    get_class_id: *const c_void,
    is_dirty: *const c_void,
    load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> Hz,
    save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> Hz,
    save_completed: *const c_void,
    get_cur_file: *const c_void,
}

/// 本线程的 COM 会话；成功初始化过才需要配对释放。先于各 ComPtr 声明，所以最后析构。
struct ComSession(bool);

/// 进程内串行使用 ShellLink：两个 STA 线程同时调用 / 释放 ShellLink 时，系统的 shell 实现
/// 偶发在 SetPath 内部抛出未捕获的 C++ 异常并终止进程（链接相关测试并发重复运行可复现）。
/// 快捷方式读写频率很低，用一把全局锁换取稳定；锁须比 ComSession 活得更久。
static COM_LOCK: Mutex<()> = Mutex::new(());

fn lock_com() -> MutexGuard<'static, ()> {
    // 持锁线程若曾 panic，锁会中毒；这里仍继续用，避免一次失败让后续快捷方式操作全部不可用。
    COM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Drop for ComSession {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 与本线程上成功的 CoInitializeEx 配对，且此时已没有存活的 COM 对象。
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn enter() -> ComSession {
    // SAFETY: 预留参数必须为空指针；单线程套间足够创建 ShellLink。
    ComSession(unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) } >= 0)
}

/// 持有一个 COM 接口指针，离开作用域时 Release。
struct ComPtr(*mut c_void);

impl ComPtr {
    /// 取接口的 vtable；`T` 必须与查询到的接口一致。
    fn vtable<T>(&self) -> &T {
        // SAFETY: COM 对象的首个指针是 vtable，在对象存活期间有效；调用方保证 T 与接口匹配。
        unsafe { &*(*(self.0 as *const *const T)) }
    }

    fn unknown(&self) -> &Unknown {
        // SAFETY: 同上；IUnknown 的三个方法是所有接口 vtable 的开头。
        unsafe { &*(*(self.0 as *const *const Unknown)) }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: 指针来自 CoCreateInstance / QueryInterface，这里只 Release 一次。
            unsafe {
                (self.unknown().release)(self.0);
            }
        }
    }
}

fn create_shell_link() -> Result<ComPtr, ShortcutError> {
    let mut link: *mut c_void = ptr::null_mut();
    // SAFETY: CLSID / IID 指向静态常量；输出指针指向本栈变量。
    let hr = unsafe {
        CoCreateInstance(
            &ShellLink,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_SHELL_LINK,
            &mut link,
        )
    };
    if hr < 0 || link.is_null() {
        return Err(ShortcutError::Com);
    }
    Ok(ComPtr(link))
}

fn query_persist_file(link: &ComPtr) -> Result<ComPtr, ShortcutError> {
    let mut persist: *mut c_void = ptr::null_mut();
    // SAFETY: link 有效；IID 指向静态常量；输出指针指向本栈变量。
    let hr = unsafe { (link.unknown().query_interface)(link.0, &IID_PERSIST_FILE, &mut persist) };
    if hr < 0 || persist.is_null() {
        return Err(ShortcutError::Com);
    }
    Ok(ComPtr(persist))
}

fn text_of(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// 写出（或覆盖）一个快捷方式：目标程序、参数、工作目录、图标与说明。
pub(crate) fn save_link(
    path: &Path,
    target: &Path,
    args: &str,
    work_dir: &Path,
    description: &str,
) -> Result<(), ShortcutError> {
    let _lock = lock_com();
    let _session = enter();
    let link = create_shell_link()?;
    let persist = query_persist_file(&link)?;
    let target = wide_os(target.as_os_str()).ok_or(ShortcutError::Invalid)?;
    let args = wide_str(args).ok_or(ShortcutError::Invalid)?;
    let work_dir = wide_os(work_dir.as_os_str()).ok_or(ShortcutError::Invalid)?;
    let description = wide_str(description).ok_or(ShortcutError::Invalid)?;
    let path = wide_os(path.as_os_str()).ok_or(ShortcutError::Invalid)?;
    let table = link.vtable::<ShellLinkVtable>();
    // SAFETY: link 有效；各字符串都以 NUL 结尾并在调用期间存活。
    let failed = unsafe {
        (table.set_path)(link.0, target.as_ptr()) < 0
            || (table.set_arguments)(link.0, args.as_ptr()) < 0
            || (table.set_working_directory)(link.0, work_dir.as_ptr()) < 0
            || (table.set_icon_location)(link.0, target.as_ptr(), 0) < 0
            || (table.set_description)(link.0, description.as_ptr()) < 0
    };
    if failed {
        return Err(ShortcutError::Com);
    }
    let persist_table = persist.vtable::<PersistFileVtable>();
    // SAFETY: persist 有效；路径以 NUL 结尾；第二个参数为 TRUE（记住这个文件名）。
    if unsafe { (persist_table.save)(persist.0, path.as_ptr(), 1) } < 0 {
        return Err(ShortcutError::Io);
    }
    Ok(())
}

/// 读出快捷方式的目标与参数；文件不存在时返回 None。
pub(crate) fn read_link(path: &Path) -> Result<Option<(PathBuf, String)>, ShortcutError> {
    if !path.is_file() {
        return Ok(None);
    }
    let _lock = lock_com();
    let _session = enter();
    let link = create_shell_link()?;
    let persist = query_persist_file(&link)?;
    let path = wide_os(path.as_os_str()).ok_or(ShortcutError::Invalid)?;
    let persist_table = persist.vtable::<PersistFileVtable>();
    // SAFETY: persist 有效；路径以 NUL 结尾；0 即 STGM_READ（只读打开）。
    if unsafe { (persist_table.load)(persist.0, path.as_ptr(), 0) } < 0 {
        return Err(ShortcutError::Io);
    }
    let table = link.vtable::<ShellLinkVtable>();
    let mut target = vec![0u16; 1024];
    let mut args = vec![0u16; 1024];
    // SAFETY: 缓冲区可写，长度与传入的字符数一致；不取查找数据。
    let failed = unsafe {
        (table.get_path)(
            link.0,
            target.as_mut_ptr(),
            target.len() as i32,
            ptr::null_mut(),
            0,
        ) < 0
            || (table.get_arguments)(link.0, args.as_mut_ptr(), args.len() as i32) < 0
    };
    if failed {
        return Err(ShortcutError::Io);
    }
    let target_path = {
        let end = target
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(target.len());
        PathBuf::from(std::ffi::OsString::from_wide(&target[..end]))
    };
    Ok(Some((target_path, text_of(&args))))
}

/// 删除快捷方式；本来就不存在也算成功。
pub(crate) fn remove_link(path: &Path) -> Result<(), ShortcutError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(ShortcutError::Io),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_link_reads_back_its_target_and_arguments() {
        let dir = std::env::temp_dir().join(format!("cadt-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("栖木 test.lnk");
        let target = std::env::current_exe().unwrap();
        assert_eq!(read_link(&path).unwrap(), None);
        save_link(&path, &target, "--tray", &dir, "CaDt · 栖木").unwrap();
        let (read_target, read_args) = read_link(&path).unwrap().expect("快捷方式应已写出");
        assert_eq!(read_target, target);
        assert_eq!(read_args, "--tray");
        // 覆盖写入会替换参数。
        save_link(&path, &target, "", &dir, " CaDt · 栖木 ").unwrap();
        assert_eq!(read_link(&path).unwrap().unwrap().1, "");
        remove_link(&path).unwrap();
        assert_eq!(read_link(&path).unwrap(), None);
        remove_link(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
