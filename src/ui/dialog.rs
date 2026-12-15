//! 重命名对话框：原生模态窗口（EDIT + 确定/取消）。
//! 支持 Tab 切换、Enter 确认、Esc 取消；只收集字符串并返回，不直接调用应用层。

use super::{
    system, text,
    tokens::{self as t, Scale},
};
use crate::wide;
use std::{
    mem::size_of,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
        DEFAULT_CHARSET, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject, EndPaint, HBRUSH, HFONT,
        HGDIOBJ, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SetBkColor, SetTextColor,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{EM_LIMITTEXT, EM_SETSEL},
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{EnableWindow, SetFocus},
        WindowsAndMessaging::{
            BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CREATESTRUCTW, CreateWindowExW,
            DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GWLP_USERDATA,
            GetClientRect, GetDlgItem, GetMessageW, GetWindowLongPtrW, GetWindowRect,
            GetWindowTextLengthW, GetWindowTextW, IDC_ARROW, IDCANCEL, IDOK, IsDialogMessageW,
            IsWindow, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE,
            SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
            ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
            WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_PAINT, WM_SETFONT, WM_SETTINGCHANGE,
            WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
            WS_EX_CLIENTEDGE, WS_EX_CONTROLPARENT, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
            WS_TABSTOP, WS_VISIBLE,
        },
    },
};

const CLASS_NAME: &str = "CaDtPerchRenameDialog";
const DIALOG_WIDTH_DIP: i32 = 380;
const DIALOG_HEIGHT_DIP: i32 = 150;
const EDIT_HEIGHT_DIP: i32 = 30;
const LABEL_LIMIT: usize = 80;

static REGISTERED: AtomicBool = AtomicBool::new(false);

struct DialogState {
    edit: HWND,
    font: HFONT,
    brush: HBRUSH,
    result: Option<String>,
    initial: String,
    dpi: u32,
}

struct DialogLayout {
    prompt: RECT,
    hint: RECT,
    edit: RECT,
    cancel: RECT,
    ok: RECT,
}

fn layout(width: i32, height: i32, scale: Scale) -> DialogLayout {
    let margin = scale.px(t::SPACE[4]);
    let gap = scale.px(t::SPACE[2]);
    let button_height = scale.px(t::SPACE[6] + t::SPACE[1]);
    let left = margin;
    let right = (width - margin).max(left);
    let prompt = RECT {
        left,
        top: margin,
        right,
        bottom: margin + scale.px(t::BODY.line),
    };
    let edit = RECT {
        left,
        top: prompt.bottom + scale.px(t::SPACE[1]),
        right,
        bottom: prompt.bottom + scale.px(t::SPACE[1]) + scale.px(EDIT_HEIGHT_DIP),
    };
    let buttons_top = (height - margin - button_height).max(edit.bottom + gap);
    let button_width = scale.px(84);
    let ok = RECT {
        left: (right - button_width).max(left),
        top: buttons_top,
        right,
        bottom: buttons_top + button_height,
    };
    let cancel = RECT {
        left: (ok.left - gap - button_width).max(left),
        top: buttons_top,
        right: (ok.left - gap).max(left),
        bottom: buttons_top + button_height,
    };
    let hint = RECT {
        left,
        top: buttons_top,
        right: (cancel.left - gap).max(left),
        bottom: buttons_top + button_height,
    };
    DialogLayout {
        prompt,
        hint,
        edit,
        cancel,
        ok,
    }
}

fn ensure_class() -> bool {
    if REGISTERED.load(Ordering::Acquire) {
        return true;
    }
    // SAFETY: 注册窗口类只读静态宽字符串与当前模块实例；光标是系统共享资源。
    let ok = unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let name = wide(CLASS_NAME);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(dialog_proc),
            hInstance: instance,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&class) != 0
    };
    if ok {
        REGISTERED.store(true, Ordering::Release);
    }
    ok
}

fn window_text(hwnd: HWND) -> String {
    // SAFETY: 先取长度再按长度分配缓冲区，读取不超过缓冲区大小。
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let written = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        let written = written.max(0) as usize;
        String::from_utf16_lossy(&buffer[..written.min(buffer.len())])
    }
}

fn resize_children(hwnd: HWND, state: &DialogState) {
    // SAFETY: 句柄有效；窗口尺寸变化时按同一布局摆放子控件。
    unsafe {
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client);
        let rects = layout(client.right, client.bottom, Scale::new(state.dpi));
        let place = |child: HWND, rect: RECT| {
            if !child.is_null() {
                SetWindowPos(
                    child,
                    ptr::null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        };
        place(state.edit, rects.edit);
        place(GetDlgItem(hwnd, IDOK), rects.ok);
        place(GetDlgItem(hwnd, IDCANCEL), rects.cancel);
    }
}

fn font_for(dpi: u32) -> HFONT {
    let scale = Scale::new(dpi);
    // SAFETY: 采用同一个令牌字体；调用者负责等所有子控件换出后再释放。
    unsafe {
        CreateFontW(
            -scale.px(t::BODY.size),
            0,
            0,
            0,
            t::BODY.weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            0,
            wide(t::FAMILY).as_ptr(),
        )
    }
}

fn create_children(hwnd: HWND, state: &mut DialogState) {
    // SAFETY: 子控件由父窗口拥有；字体句柄由状态持有并在对话框结束后释放。
    unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let font = font_for(state.dpi);
        state.font = font;
        let initial = wide(&state.initial);
        let edit_class = wide("EDIT");
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            edit_class.as_ptr(),
            initial.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            0,
            10,
            10,
            hwnd,
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        state.edit = edit;
        if !edit.is_null() {
            SendMessageW(edit, EM_LIMITTEXT, LABEL_LIMIT, 0);
            if !font.is_null() {
                SendMessageW(edit, WM_SETFONT, font as usize, 1);
            }
        }
        let button_class = wide("BUTTON");
        let ok_text = wide("确定");
        let cancel_text = wide("取消");
        let ok = CreateWindowExW(
            0,
            button_class.as_ptr(),
            ok_text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            0,
            0,
            10,
            10,
            hwnd,
            IDOK as isize as *mut _,
            instance,
            ptr::null(),
        );
        let cancel = CreateWindowExW(
            0,
            button_class.as_ptr(),
            cancel_text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            0,
            10,
            10,
            hwnd,
            IDCANCEL as isize as *mut _,
            instance,
            ptr::null(),
        );
        for button in [ok, cancel] {
            if !button.is_null() && !font.is_null() {
                SendMessageW(button, WM_SETFONT, font as usize, 1);
            }
        }
        state.brush = CreateSolidBrush(system::palette().surface.color_ref());
        resize_children(hwnd, state);
    }
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: hwnd 由系统提供；USERDATA 只保存本对话框生命周期内的状态指针。
    unsafe {
        let state_ptr = || GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
        match msg {
            WM_CREATE => {
                let create = &*(lparam as *const CREATESTRUCTW);
                let ptr = create.lpCreateParams as *mut DialogState;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
                create_children(hwnd, &mut *ptr);
                0
            }
            WM_SIZE => {
                let ptr = state_ptr();
                if !ptr.is_null() {
                    resize_children(hwnd, &*ptr);
                }
                0
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let palette = system::palette();
                let mut client = RECT::default();
                GetClientRect(hwnd, &mut client);
                let dpi = GetDpiForWindow(hwnd);
                let rects = layout(client.right, client.bottom, Scale::new(dpi));
                text::fill(dc, &client, palette.canvas);
                let mut prompt = rects.prompt;
                text::draw_text(
                    dc,
                    &mut prompt,
                    "输入新名称（1–80 个字符）",
                    t::BODY,
                    palette.text,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    dpi,
                );
                let mut hint = rects.hint;
                text::draw_text(
                    dc,
                    &mut hint,
                    "Enter 保存 · Esc 取消",
                    t::CAPTION,
                    palette.secondary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    dpi,
                );
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_CTLCOLOREDIT => {
                let ptr = state_ptr();
                if ptr.is_null() {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let state = &mut *ptr;
                let palette = system::palette();
                if state.brush.is_null() {
                    state.brush = CreateSolidBrush(palette.surface.color_ref());
                }
                SetTextColor(wparam as _, palette.text.color_ref());
                SetBkColor(wparam as _, palette.surface.color_ref());
                state.brush as LRESULT
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as i32;
                let notification = (wparam >> 16) as u32;
                if id == IDOK && notification == BN_CLICKED {
                    let ptr = state_ptr();
                    if !ptr.is_null() {
                        let state = &mut *ptr;
                        state.result = Some(window_text(state.edit).trim().to_string());
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
                if id == IDCANCEL {
                    DestroyWindow(hwnd);
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DPICHANGED if lparam != 0 => {
                let ptr = state_ptr();
                if !ptr.is_null() {
                    (*ptr).dpi = (wparam & 0xffff) as u32;
                    let font = font_for((*ptr).dpi);
                    if !font.is_null() {
                        let old = (*ptr).font;
                        (*ptr).font = font;
                        for control in [
                            (*ptr).edit,
                            GetDlgItem(hwnd, IDOK),
                            GetDlgItem(hwnd, IDCANCEL),
                        ] {
                            if !control.is_null() {
                                SendMessageW(control, WM_SETFONT, font as usize, 1);
                            }
                        }
                        if !old.is_null() {
                            DeleteObject(old);
                        }
                    }
                    let r = *(lparam as *const RECT);
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                0
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                system::refresh();
                let ptr = state_ptr();
                if !ptr.is_null() {
                    let old = (*ptr).brush;
                    (*ptr).brush = ptr::null_mut();
                    if !old.is_null() {
                        DeleteObject(old);
                    }
                    if !(*ptr).edit.is_null() {
                        InvalidateRect((*ptr).edit, ptr::null(), 1);
                    }
                }
                InvalidateRect(hwnd, ptr::null(), 0);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => 0,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// 打开重命名对话框并等待用户操作；返回修剪后的新别名，取消返回 None。
/// 模态期间主窗口被禁用，但线程消息循环继续派发（后台任务结果不会丢）。
pub(crate) unsafe fn rename_dialog(owner: HWND, initial: &str) -> Option<String> {
    // SAFETY: 所有窗口都在当前 UI 线程创建、销毁；状态指针只在对话框存续期间使用。
    unsafe {
        if !ensure_class() {
            return None;
        }
        let dpi = GetDpiForWindow(owner);
        let scale = Scale::new(dpi);
        let instance = GetModuleHandleW(ptr::null());
        let ex_style = WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: scale.px(DIALOG_WIDTH_DIP),
            bottom: scale.px(DIALOG_HEIGHT_DIP),
        };
        AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, dpi);
        let width = frame.right - frame.left;
        let height = frame.bottom - frame.top;
        let mut owner_rect = RECT::default();
        GetWindowRect(owner, &mut owner_rect);
        let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - width) / 2;
        let y = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - height) / 2;
        let state = Box::new(DialogState {
            edit: ptr::null_mut(),
            font: ptr::null_mut(),
            brush: ptr::null_mut(),
            result: None,
            initial: initial.to_string(),
            dpi,
        });
        let state_ptr = Box::into_raw(state);
        let class = wide(CLASS_NAME);
        let title = wide("重命名");
        let dialog = CreateWindowExW(
            ex_style,
            class.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            owner,
            ptr::null_mut(),
            instance,
            state_ptr as *const _,
        );
        if dialog.is_null() {
            let state = Box::from_raw(state_ptr);
            if !state.font.is_null() {
                DeleteObject(state.font as HGDIOBJ);
            }
            if !state.brush.is_null() {
                DeleteObject(state.brush as HGDIOBJ);
            }
            return None;
        }
        EnableWindow(owner, 0);
        ShowWindow(dialog, SW_SHOW);
        let edit = (*state_ptr).edit;
        if !edit.is_null() {
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 0, -1);
        }
        let mut msg = MSG::default();
        while IsWindow(dialog) != 0 {
            let next = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
            if next <= 0 {
                // 嵌套循环不得吃掉主窗口的退出消息。
                if next == 0 {
                    PostQuitMessage(msg.wParam as i32);
                }
                break;
            }
            if IsDialogMessageW(dialog, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if IsWindow(dialog) != 0 {
            DestroyWindow(dialog);
        }
        if IsWindow(owner) != 0 {
            EnableWindow(owner, 1);
            SetForegroundWindow(owner);
        }
        let state = Box::from_raw(state_ptr);
        if !state.font.is_null() {
            DeleteObject(state.font as HGDIOBJ);
        }
        if !state.brush.is_null() {
            DeleteObject(state.brush as HGDIOBJ);
        }
        state.result
    }
}
