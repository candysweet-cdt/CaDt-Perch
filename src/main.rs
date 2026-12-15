//! CaDt-Perch（栖木） · Rust + Win32 原生窗口与消息循环。
#![windows_subsystem = "windows"]
#![deny(unsafe_op_in_unsafe_fn)]

mod app;
mod core;
mod platforms;
pub mod ui;

use app::App;
use core::jobs::WM_JOB_READY;
use std::{cell::RefCell, collections::BTreeMap, mem::size_of, ptr};
use ui::{
    system,
    tokens::{CLIENT, MIN_CLIENT, Scale},
    workbench::WorkbenchUi,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::DRAWITEMSTRUCT, HiDpi::*, WindowsAndMessaging::*},
};

const APP_TITLE: &str = "CaDt · 栖木";
const WINDOW_CLASS: &str = "CaDtAccountHub";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

fn wide(text: &str) -> Vec<u16> {
    // 外部昵称中的内嵌 NUL 不能截断确认框后半段的风险说明。
    text.encode_utf16()
        .map(|u| {
            if u == 0 {
                char::REPLACEMENT_CHARACTER as u16
            } else {
                u
            }
        })
        .chain(Some(0))
        .collect()
}

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: 仅持有非 LR_SHARED 的 LoadImageW 结果，窗口关闭后再释放。
        if !self.0.is_null() {
            unsafe {
                DestroyIcon(self.0);
            }
        }
    }
}

thread_local! {
    static ICONS: RefCell<BTreeMap<i32, OwnedIcon>> = const { RefCell::new(BTreeMap::new()) };
}

/// 不用 LR_SHARED：相同资源 ID 的不同尺寸可能复用首次载入的位图。
fn icon(side: i32) -> HICON {
    ICONS.with_borrow_mut(|icons| {
        icons
            .entry(side)
            .or_insert_with(|| {
                // SAFETY: 资源 ID 1 对应 assets/perch.rc，调用方只借用句柄。
                OwnedIcon(unsafe {
                    LoadImageW(
                        GetModuleHandleW(ptr::null()),
                        1usize as _,
                        IMAGE_ICON,
                        side,
                        side,
                        0,
                    )
                })
            })
            .0
    })
}

fn frame((width, height): (i32, i32), dpi: u32) -> (i32, i32) {
    let scale = Scale::new(dpi);
    let mut rc = RECT {
        right: scale.px(width),
        bottom: scale.px(height),
        ..Default::default()
    };
    // SAFETY: 与实际窗口的非客户区样式一致。
    unsafe {
        AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// 消息循环持有上下文。窗口只借用到 WM_DESTROY，创建失败也不会重复释放。
pub(crate) struct AppContext {
    pub(crate) app: App,
    pub(crate) ui: WorkbenchUi,
}

fn startup_error(message: &str) {
    // SAFETY: 宽字符串在调用期间存活；仅显示系统消息框。
    unsafe {
        let text = wide(message);
        let title = wide(APP_TITLE);
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

unsafe fn context(hwnd: HWND) -> *mut AppContext {
    // SAFETY: USERDATA 只保存 AppContext 指针，窗口存活期间有效。
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppContext }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: hwnd 由系统提供，消息中的结构指针仅在该消息处理期间有效。
    unsafe {
        match msg {
            WM_NCCREATE => {
                if l != 0 {
                    let create = &*(l as *const CREATESTRUCTW);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
                }
                // 让系统默认过程完成非客户区初始化（包括按创建参数设置窗口标题）。
                DefWindowProcW(hwnd, msg, w, l)
            }
            WM_CREATE => {
                let ctx = context(hwnd);
                if ctx.is_null() || !(*ctx).ui.attach(hwnd, (*ctx).app.workbench()) {
                    return -1;
                }
                (*ctx).app.attach(hwnd);
                (*ctx).ui.sync(hwnd, (*ctx).app.workbench());
                0
            }
            WM_SIZE => {
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    (*ctx).ui.relayout(hwnd, (*ctx).app.workbench());
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let ctx = context(hwnd);
                if ctx.is_null() {
                    let mut client = RECT::default();
                    GetClientRect(hwnd, &mut client);
                    let brush = CreateSolidBrush(system::palette().canvas.color_ref());
                    if !brush.is_null() {
                        FillRect(dc, &client, brush);
                        DeleteObject(brush);
                    }
                } else {
                    (*ctx).ui.paint(hwnd, dc, (*ctx).app.workbench());
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_PRINTCLIENT => {
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    (*ctx).ui.paint(hwnd, w as HDC, (*ctx).app.workbench());
                }
                0
            }
            WM_DRAWITEM => {
                let ctx = context(hwnd);
                if !ctx.is_null() && l != 0 {
                    (*ctx)
                        .ui
                        .on_draw_item(&*(l as *const DRAWITEMSTRUCT), (*ctx).app.workbench());
                }
                1
            }
            WM_CTLCOLORLISTBOX => {
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    return (*ctx).ui.list_background() as LRESULT;
                }
                DefWindowProcW(hwnd, msg, w, l)
            }
            WM_COMMAND => {
                ui::workbench::on_command(hwnd, context(hwnd), w, l);
                0
            }
            WM_JOB_READY => {
                let ctx = context(hwnd);
                if !ctx.is_null() && (*ctx).app.drain() {
                    (*ctx).ui.sync(hwnd, (*ctx).app.workbench());
                }
                0
            }
            WM_GETMINMAXINFO if l != 0 => {
                let (x, y) = frame(MIN_CLIENT, GetDpiForWindow(hwnd));
                (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x, y };
                0
            }
            WM_DPICHANGED if l != 0 => {
                let rc = &*(l as *const RECT);
                let dpi = (w & 0xffff) as u32;
                for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
                    let handle = icon(GetSystemMetricsForDpi(metric, dpi));
                    SendMessageW(hwnd, WM_SETICON, kind as WPARAM, handle as LPARAM);
                }
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    (*ctx).ui.relayout(hwnd, (*ctx).app.workbench());
                }
                0
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                system::refresh();
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    (*ctx).ui.theme_changed();
                    (*ctx).ui.sync(hwnd, (*ctx).app.workbench());
                }
                DefWindowProcW(hwnd, msg, w, l)
            }
            WM_DESTROY => {
                let ctx = context(hwnd);
                if !ctx.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    (*ctx).app.detach();
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

fn main() {
    let app = match App::new() {
        Ok(app) => app,
        Err(error) => {
            startup_error(&error.to_string());
            return;
        }
    };
    let mut state = Box::new(AppContext {
        app,
        ui: WorkbenchUi::default(),
    });
    // SAFETY: 由消息循环持有 state 直至窗口销毁，窗口绝不接管所有权。
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hwnd = create_window(ptr::from_mut(state.as_mut()));
        if hwnd.is_null() {
            startup_error("工作台创建失败，请检查系统资源。");
            return;
        }
        ShowWindow(hwnd, SW_SHOW);
        // 隐藏窗口的 DPI 可能与显示后的实际显示器不同：显示后按窗口自身 DPI 重算 960×640 DIP。
        let window_dpi = GetDpiForWindow(hwnd);
        let (width, height) = frame(CLIENT, window_dpi);
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect);
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            rect.left,
            rect.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        UpdateWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            if ui::workbench::pretranslate(hwnd, &msg) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        UnregisterClassW(wide(WINDOW_CLASS).as_ptr(), GetModuleHandleW(ptr::null()));
    }
}

/// 正式窗口与离线回归共用类注册、资源、窗口过程及全部子控件。
unsafe fn create_window(context: *mut AppContext) -> HWND {
    // SAFETY: 整个窗口生命周期在当前线程。窗口类、图标、宽字符串在调用时保持有效。
    unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let class = wide(WINDOW_CLASS);
        let dpi = GetDpiForSystem();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: icon(GetSystemMetricsForDpi(SM_CXICON, dpi)),
            hIconSm: icon(GetSystemMetricsForDpi(SM_CXSMICON, dpi)),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return ptr::null_mut();
        }

        let (width, height) = frame(CLIENT, dpi);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(APP_TITLE).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            context as *const _,
        );

        if hwnd.is_null() {
            UnregisterClassW(class.as_ptr(), instance);
        }
        hwnd
    }
}
