//! 系统托盘（Shell_NotifyIcon）：关闭主窗口后常驻右下角通知区域。
//!
//! 托盘图标在独立线程的消息循环里维护，不阻塞 egui 渲染帧；托盘线程只通过
//! 原子标志和窗口消息与主线程交互，不持有 egui 上下文。

use super::tray_badge;
use std::{
    mem::size_of,
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
            DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HICON,
            IsIconic, IsWindowVisible, LoadIconW, MF_STRING, MSG, PostMessageW, PostQuitMessage,
            RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN,
            TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_STYLE, WM_APP,
            WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
            WM_NULL, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
        },
    },
};

const TIP: &str = "CaDt · 栖木";
/// 托盘隐藏窗口的类名；单实例唤醒也按这个类名查找它。
pub(crate) const TRAY_WINDOW_CLASS: &str = "CaDtPerchTray";
/// 跨进程唤醒消息名：新启动实例向本实例托盘窗口投递它，请求显示主窗口。
pub(crate) const SHOW_MESSAGE_NAME: &str = "CaDtPerchShowMainWindow";
const TRAY_UID: u32 = 1;
const ICON_RESOURCE_ID: usize = 1;
const TRAY_CALLBACK: u32 = WM_APP + 1;
const NOTIFY_HIDDEN: u32 = WM_APP + 2;
/// 显示一条通用气泡；正文放在 PENDING_NOTICE 里，由托盘线程取走。
const NOTIFY_GENERIC: u32 = WM_APP + 3;
/// 托盘提示文字或角标状态变化。
const SET_SUMMARY: u32 = WM_APP + 4;
const CMD_SHOW: usize = 1;
const CMD_EXIT: usize = 2;
/// 两次气泡之间的最小间隔，避免后台任务连续触发时刷屏。
const NOTICE_GAP: Duration = Duration::from_secs(5);
/// 同一条正文在这段时间内不重复弹出。
const NOTICE_DEDUP: Duration = Duration::from_secs(600);
/// 排队的气泡上限，超出时丢掉最早的。
const NOTICE_QUEUE_LIMIT: usize = 3;

/// 角标配色；由界面令牌在安装托盘时传入，核心层不自带颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BadgeColors {
    pub dot: [u8; 3],
    pub ring: [u8; 3],
}

/// 托盘图标的角标状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Badge {
    #[default]
    None,
    /// 有可领取项，或账号需要重新登录。
    Attention,
}

/// 托盘提示文字与角标；主线程写、托盘线程读。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Summary {
    tip: String,
    badge: Badge,
}

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static SHOW_MESSAGE_ID: AtomicU32 = AtomicU32::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static HIDDEN_NOTICE_SENT: AtomicBool = AtomicBool::new(false);
static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);
/// 唤醒主线程 egui 重绘的回调；窗口隐藏时 eframe 仍会为该重绘执行一帧并处理视图命令。
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static BADGE_COLORS: Mutex<Option<BadgeColors>> = Mutex::new(None);
static SUMMARY: Mutex<Summary> = Mutex::new(Summary {
    tip: String::new(),
    badge: Badge::None,
});
static NOTICE_QUEUE: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static NOTICE_SEEN: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
static LAST_NOTICE: Mutex<Option<Instant>> = Mutex::new(None);
static PENDING_NOTICE: Mutex<Option<(String, String)>> = Mutex::new(None);
/// 合成出的角标图标；只由托盘线程创建与销毁。
static BADGE_ICON: AtomicIsize = AtomicIsize::new(0);

/// 托盘图标句柄；进程退出时由 `Tray::drop` 关闭托盘窗口并等待线程结束。
pub(crate) struct Tray {
    join: Option<JoinHandle<()>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        let hwnd = TRAY_HWND.swap(0, Ordering::SeqCst);
        if hwnd != 0 {
            // SAFETY: hwnd 是托盘线程创建的窗口，WM_CLOSE 只投递消息，不跨线程直接销毁。
            unsafe {
                PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// 托盘是否已成功创建；未创建时关闭按钮不能把窗口藏到无法恢复的地方。
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// 主窗口当前是否在桌面上可见且未最小化（未收进托盘）。
/// 用于决定后台 ZCode 定时领取遇到交互验证码时是否直接弹出验证窗。
pub(crate) fn main_window_visible() -> bool {
    let raw = MAIN_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return true;
    }
    let hwnd = raw as HWND;
    // SAFETY: hwnd 是主窗口句柄，仅做只读状态查询。
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

/// 读取并清除「托盘请求显示窗口」标记。
pub(crate) fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, Ordering::SeqCst)
}

/// 用户是否从托盘菜单选择了「退出」。
pub(crate) fn exit_requested() -> bool {
    EXIT_REQUESTED.load(Ordering::SeqCst)
}

/// 启动托盘线程并为 `main_hwnd` 安装托盘图标；失败返回 None，调用方保留原有关闭行为。
pub(crate) fn install(
    main_hwnd: isize,
    wake: Box<dyn Fn() + Send + Sync>,
    badge: BadgeColors,
) -> Option<Tray> {
    if main_hwnd == 0 {
        return None;
    }
    MAIN_HWND.store(main_hwnd, Ordering::SeqCst);
    *lock(&BADGE_COLORS) = Some(badge);
    let _ = WAKE.set(wake);
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();
    let join = thread::Builder::new()
        .name("perch-tray".into())
        .spawn(move || tray_thread(ready_tx))
        .ok()?;
    match ready_rx.recv() {
        Ok(true) => Some(Tray { join: Some(join) }),
        _ => {
            let _ = join.join();
            None
        }
    }
}

/// 窗口刚被收进托盘时提示一次，避免用户以为程序被关掉了。
pub(crate) fn notify_hidden() {
    if !ACTIVE.load(Ordering::SeqCst) || HIDDEN_NOTICE_SENT.swap(true, Ordering::SeqCst) {
        return;
    }
    let hwnd = TRAY_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        // SAFETY: hwnd 由托盘线程创建，投递自定义消息只唤醒它的消息循环。
        unsafe {
            PostMessageW(hwnd as HWND, NOTIFY_HIDDEN, 0, 0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .map(|unit| if unit == 0 { u16::from(b'?') } else { unit })
        .chain(Some(0))
        .collect()
}

/// 把文本写入固定长度的宽字符数组并保证 NUL 结尾。
fn copy_wide(dst: &mut [u16], text: &str) {
    let units: Vec<u16> = text
        .encode_utf16()
        .map(|unit| if unit == 0 { u16::from(b'?') } else { unit })
        .collect();
    let limit = dst.len().saturating_sub(1);
    let count = units.len().min(limit);
    dst[..count].copy_from_slice(&units[..count]);
    if let Some(slot) = dst.get_mut(count) {
        *slot = 0;
    }
}

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

/// 共享状态可能在中途被持锁线程遗弃；中毒的锁按原值继续使用，不影响托盘其余功能。
fn lock<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 向托盘窗口投递自定义消息；窗口尚未建好或正在销毁时什么也不做。
fn post(message: u32) {
    let hwnd = TRAY_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        // SAFETY: hwnd 是托盘线程创建的窗口，只投递自定义消息唤醒它的消息循环。
        unsafe {
            PostMessageW(hwnd as HWND, message, 0, 0);
        }
    }
}

/// 排队一条托盘气泡；同一条正文在 NOTICE_DEDUP 内不重复。真正的弹出由 [`flush`] 按间隔放行，
/// 后台任务连续触发时不会刷屏。
pub(crate) fn notify(title: &str, body: &str) {
    if !ACTIVE.load(Ordering::SeqCst) || body.trim().is_empty() {
        return;
    }
    {
        let mut seen = lock(&NOTICE_SEEN);
        let now = Instant::now();
        seen.retain(|(_, at)| now.duration_since(*at) < NOTICE_DEDUP);
        if seen.iter().any(|(text, _)| text == body) {
            return;
        }
        seen.push((body.to_owned(), now));
    }
    let mut queue = lock(&NOTICE_QUEUE);
    if queue.len() >= NOTICE_QUEUE_LIMIT {
        queue.remove(0);
    }
    queue.push((title.to_owned(), body.to_owned()));
}

/// 每帧调用：距上一条气泡足够久时放出下一条。
pub(crate) fn flush() {
    if !ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let ready = lock(&LAST_NOTICE)
        .as_ref()
        .is_none_or(|at| at.elapsed() >= NOTICE_GAP);
    if !ready {
        return;
    }
    let next = lock(&NOTICE_QUEUE).pop();
    let Some(next) = next else {
        return;
    };
    *lock(&LAST_NOTICE) = Some(Instant::now());
    *lock(&PENDING_NOTICE) = Some(next);
    post(NOTIFY_GENERIC);
}

/// 更新托盘提示文字与角标；内容没变时不打扰托盘线程。
pub(crate) fn set_summary(tip: &str, badge: Badge) {
    let next = Summary {
        tip: tip.trim().to_owned(),
        badge,
    };
    {
        let mut current = lock(&SUMMARY);
        if *current == next {
            return;
        }
        *current = next;
    }
    if ACTIVE.load(Ordering::SeqCst) {
        post(SET_SUMMARY);
    }
}

/// 只在托盘线程调用：按当前摘要取图标；角标图标首次用到时合成并缓存。
fn icon_for_current() -> HICON {
    let base = TRAY_ICON.load(Ordering::SeqCst) as HICON;
    if lock(&SUMMARY).badge == Badge::None {
        return base;
    }
    let cached = BADGE_ICON.load(Ordering::SeqCst) as HICON;
    if !cached.is_null() {
        return cached;
    }
    let Some(colors) = *lock(&BADGE_COLORS) else {
        return base;
    };
    match tray_badge::compose(base, colors.dot, colors.ring) {
        Some(icon) => {
            BADGE_ICON.store(icon as isize, Ordering::SeqCst);
            icon
        }
        None => base,
    }
}

fn apply_summary(hwnd: HWND) {
    let summary = lock(&SUMMARY).clone();
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_ICON | NIF_TIP;
    nid.hIcon = icon_for_current();
    copy_wide(
        &mut nid.szTip,
        if summary.tip.is_empty() {
            TIP
        } else {
            &summary.tip
        },
    );
    // SAFETY: 只更新提示文字与图标，不改变回调与窗口。
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn show_notice(hwnd: HWND, title: &str, body: &str) {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, body);
    nid.dwInfoFlags = NIIF_INFO;
    // SAFETY: 与 show_hidden_notice 相同，只投递一次气泡。
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn destroy_badge_icon() {
    let icon = BADGE_ICON.swap(0, Ordering::SeqCst) as HICON;
    if !icon.is_null() {
        // SAFETY: 该图标由 tray_badge::compose 创建，只在这里销毁一次。
        unsafe {
            DestroyIcon(icon);
        }
    }
}

fn tray_thread(ready: mpsc::Sender<bool>) {
    // SAFETY: 以下 Win32 调用只在本线程创建/操作的窗口与句柄上执行。
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        if hinst.is_null() {
            let _ = ready.send(false);
            return;
        }
        let class_name = wide(TRAY_WINDOW_CLASS);
        let window_name = wide("CaDt Perch Tray");
        let icon = LoadIconW(hinst, ptr::without_provenance(ICON_RESOURCE_ID));
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon,
        };
        RegisterClassExW(&wc);
        // 隐藏的顶层窗口：与 HWND_MESSAGE 不同，它能收到 Explorer 重启后的 TaskbarCreated 广播。
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_OVERLAPPED as WINDOW_STYLE,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(false);
            return;
        }
        TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);
        TRAY_ICON.store(icon as isize, Ordering::SeqCst);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Ordering::SeqCst,
        );
        SHOW_MESSAGE_ID.store(
            RegisterWindowMessageW(wide(SHOW_MESSAGE_NAME).as_ptr()),
            Ordering::SeqCst,
        );
        let added = add_icon(hwnd);
        ACTIVE.store(added, Ordering::SeqCst);
        let _ = ready.send(added);
        if !added {
            DestroyWindow(hwnd);
            TRAY_HWND.store(0, Ordering::SeqCst);
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn add_icon(hwnd: HWND) -> bool {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = TRAY_CALLBACK;
    nid.hIcon = icon_for_current();
    let summary = lock(&SUMMARY).clone();
    copy_wide(
        &mut nid.szTip,
        if summary.tip.is_empty() {
            TIP
        } else {
            &summary.tip
        },
    );
    // SAFETY: nid 字段已按 NOTIFYICONDATAW 约定初始化，指针字段指向本进程资源。
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

fn remove_icon(hwnd: HWND) {
    let nid = base_nid(hwnd);
    // SAFETY: 同一 hwnd/uID 与 NIM_ADD 对应。
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_hidden_notice(hwnd: HWND) {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    copy_wide(&mut nid.szInfoTitle, TIP);
    copy_wide(
        &mut nid.szInfo,
        "已收进系统托盘，后台继续运行。右键托盘图标可退出。",
    );
    nid.dwInfoFlags = NIIF_INFO;
    // SAFETY: 只更新提示文本，图标与窗口仍由托盘线程持有。
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// 不能由托盘线程直接 ShowWindow：winit 仍会认为窗口处于隐藏状态，
/// 之后 egui 的 Visible(false) 会因「状态没变」被忽略，关闭按钮再次失灵。
/// 这里只置标记并唤醒 egui，下一帧由主线程统一发送 Visible(true)/Minimized(false)/Focus。
fn show_main_window() {
    if MAIN_HWND.load(Ordering::SeqCst) == 0 {
        return;
    }
    SHOW_REQUESTED.store(true, Ordering::SeqCst);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

fn request_exit() {
    EXIT_REQUESTED.store(true, Ordering::SeqCst);
    let main = MAIN_HWND.load(Ordering::SeqCst);
    if main != 0 {
        // SAFETY: 投递 WM_CLOSE 让 winit/eframe 走正常关闭流程。
        unsafe {
            PostMessageW(main as HWND, WM_CLOSE, 0, 0);
        }
    }
}

fn show_menu(hwnd: HWND) {
    // SAFETY: 菜单句柄在本函数内创建并在 TrackPopupMenu 后销毁。
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, CMD_SHOW, wide("显示主窗口").as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_EXIT, wide("退出栖木").as_ptr());
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // 先置前台，点击菜单外部时菜单才能正常收起。
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        TRAY_CALLBACK => {
            // 托盘回调的 lparam 低字是鼠标/键盘事件。
            let event = (lparam as u32) & 0xFFFF;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_main_window(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                // 点击气泡等同点击托盘图标：把主窗口带回来。
                NIN_BALLOONUSERCLICK => show_main_window(),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                CMD_SHOW => show_main_window(),
                CMD_EXIT => request_exit(),
                _ => {}
            }
            0
        }
        NOTIFY_HIDDEN => {
            show_hidden_notice(hwnd);
            0
        }
        NOTIFY_GENERIC => {
            if let Some((title, body)) = lock(&PENDING_NOTICE).take() {
                show_notice(hwnd, &title, &body);
            }
            0
        }
        SET_SUMMARY => {
            apply_summary(hwnd);
            0
        }
        WM_CLOSE => {
            remove_icon(hwnd);
            destroy_badge_icon();
            // SAFETY: hwnd 属于本线程；销毁后消息循环经 WM_DESTROY 退出。
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: 投递退出码后 GetMessageW 返回 0，托盘线程结束。
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => {
            let show_message = SHOW_MESSAGE_ID.load(Ordering::SeqCst);
            if show_message != 0 && msg == show_message {
                // 新启动的实例请求唤起：沿用托盘「显示主窗口」的同一条路径。
                show_main_window();
                return 0;
            }
            let taskbar_created = TASKBAR_CREATED.load(Ordering::SeqCst);
            if taskbar_created != 0 && msg == taskbar_created {
                // Explorer 重启后通知区域被清空，需要重新添加图标。
                add_icon(hwnd);
                return 0;
            }
            // SAFETY: 未处理消息交回默认窗口过程。
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::copy_wide;

    #[test]
    fn copy_wide_truncates_and_nul_terminates() {
        let mut buf = [0xFFFFu16; 5];
        copy_wide(&mut buf, "栖木托盘");
        assert_eq!(buf[4], 0);
        assert_eq!(buf[0], "栖".encode_utf16().next().unwrap());
        assert_ne!(buf[3], 0);
    }

    #[test]
    fn copy_wide_replaces_embedded_nul() {
        let mut buf = [0u16; 4];
        copy_wide(&mut buf, "a\0b");
        assert_eq!(buf, [u16::from(b'a'), u16::from(b'?'), u16::from(b'b'), 0]);
    }
}
