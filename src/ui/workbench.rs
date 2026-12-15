//! 主窗口只读应用状态；同步 Win32 操作不持有 &mut AppContext。
//! 子控件可重入发送 WM_DRAWITEM，绘制只借用已完成的布局快照。
mod commands;
mod controls;
pub(crate) use commands::{on_command, pretranslate};

use super::{
    dialog,
    draw::{self, ButtonState, Canvas, Style},
    layout::{self, Bounds, Layout},
    surface, system,
    tokens::Scale,
    view::{self, Mode},
};
use crate::{
    AppContext,
    app::{
        Workbench,
        types::{InstallView, PlatformState},
    },
    core::model::{CheckinState, PlatformId},
    wide,
};
use controls::Controls;
use std::{
    cell::{Cell, OnceCell, RefCell},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{CreateSolidBrush, DT_LEFT, DeleteObject, HBRUSH, HDC, InvalidateRect},
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus},
        WindowsAndMessaging::*,
    },
};

const ID_REFRESH: u32 = 101;
const ID_IMPORT: u32 = 102;
const ID_ADD: u32 = 103;
const ID_CLAIM: u32 = 104;
const ID_SWITCH: u32 = 105;
const ID_RENAME: u32 = 106;
const ID_REMOVE: u32 = 107;
const ID_MORE: u32 = 108;
const ID_PICKER: u32 = 109;
const ID_MANAGE: u32 = 110;
const ID_SUBTITLE: u32 = 111;
const ID_NOTICE: u32 = 112;
const ID_EMPTY: u32 = 113;
const ID_PLATFORM_BASE: u32 = 200;
const ID_LIST: u32 = 300;

#[derive(Default)]
pub(crate) struct WorkbenchUi {
    controls: OnceCell<Controls>,
    layout: RefCell<Option<Layout>>,
    brush: Cell<HBRUSH>,
    items: RefCell<Vec<(String, String)>>,
    modal: Cell<bool>,
}

#[derive(Debug)]
struct Actions {
    mode: Mode,
    refresh: bool,
    import: bool,
    add: bool,
    manage: bool,
    switch: bool,
    claim: bool,
    unverified: bool,
    open_label: &'static str,
    claim_label: &'static str,
}

impl Actions {
    fn new(id: PlatformId, s: &PlatformState) -> Self {
        let mode = view::mode(id);
        let account = view::selected(s);
        let unlocked = s.global_busy.is_none() && s.busy.is_empty() && !s.accounts_loading;
        let ready = unlocked && s.accounts_error.is_none();
        let installed = matches!(s.install, InstallView::Present(_));
        let current = mode == Mode::Accounts && account.is_some_and(|a| a.current);
        let running = current && matches!(&s.install, InstallView::Present(i) if i.running);
        let manage = mode != Mode::Guide && ready && account.is_some();
        let status = account.and_then(|a| s.statuses.get(&a.id));
        let claimed = status.is_some_and(|v| v.checkin == CheckinState::Claimed);
        let checking = status.is_some_and(|v| v.loading);
        let open_label = if mode == Mode::Profiles {
            "打开终端"
        } else if running {
            "正在使用"
        } else if current {
            "启动客户端"
        } else {
            "切换并启动"
        };
        let unverified = !status.is_some_and(|v| v.checkin == CheckinState::Available);
        let claim_label = if checking {
            "查询中"
        } else if claimed {
            "今日已领取"
        } else if !unverified {
            "领取积分"
        } else {
            "尝试领取"
        };
        Self {
            mode,
            refresh: unlocked && !s.statuses.values().any(|v| v.loading),
            import: mode == Mode::Accounts && ready,
            add: mode != Mode::Guide && ready && installed,
            manage,
            switch: manage && installed && !running,
            claim: manage && mode == Mode::Accounts && !claimed && !checking,
            open_label,
            claim_label,
            unverified,
        }
    }
}

impl WorkbenchUi {
    pub(crate) fn attach(&self, hwnd: HWND, wb: &Workbench) -> bool {
        let Some(controls) = Controls::create(hwnd, wb) else {
            return false;
        };
        if self.controls.set(controls).is_err() {
            return false;
        }
        self.relayout(hwnd, wb);
        true
    }
    pub(crate) fn relayout(&self, hwnd: HWND, wb: &Workbench) {
        let Some(ctl) = self.controls.get() else {
            return;
        };
        let mut client = RECT::default();
        // SAFETY: 所有句柄属于同一窗口线程，查询结果为物理像素。
        let dpi = unsafe {
            GetClientRect(hwnd, &mut client);
            GetDpiForWindow(hwnd)
        };
        if client.right <= 0 || client.bottom <= 0 {
            return;
        }
        let l = layout::compute(
            client.right,
            client.bottom,
            Scale::new(dpi),
            ctl.platforms.len(),
        );
        self.layout.replace(Some(l));
        self.sync(hwnd, wb);
    }
    pub(crate) fn theme_changed(&self) {
        let brush = self.brush.replace(ptr::null_mut());
        // SAFETY: 只删除本实例持有的画刷，不删除系统画刷。
        if !brush.is_null() {
            unsafe {
                DeleteObject(brush);
            }
        }
    }
    pub(crate) fn list_background(&self) -> HBRUSH {
        if self.brush.get().is_null() {
            // SAFETY: 画刷在换色或窗口销毁时释放。
            self.brush
                .set(unsafe { CreateSolidBrush(system::palette().surface.color_ref()) });
        }
        self.brush.get()
    }
    pub(crate) fn sync(&self, hwnd: HWND, wb: &Workbench) {
        let (Some(ctl), Some(s), Some(l)) = (
            self.controls.get(),
            wb.active_state(),
            self.layout.borrow().clone(),
        ) else {
            return;
        };
        let id = wb.active();
        let actions = Actions::new(id, s);
        let rows = actions.mode != Mode::Guide && !s.accounts.is_empty();
        // SAFETY: 仅同步现有 HWND 的状态；列表内的字符串由 LISTBOX 复制，不保留借用。
        unsafe {
            let focus = GetFocus();
            let had_focus = IsChild(hwnd, focus) != 0;
            ctl.update(wb, s, &l, &actions, rows);
            let items = if rows {
                s.accounts
                    .iter()
                    .map(|a| {
                        (
                            a.id.clone(),
                            view::accessible_row(
                                actions.mode,
                                a,
                                s.statuses.get(&a.id),
                                s.busy.get(&a.id).copied(),
                            ),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let list = ctl.list;
            let selected = items
                .iter()
                .position(|(id, _)| Some(id) == s.selected.as_ref())
                .unwrap_or(usize::MAX);
            let rebuild = items != *self.items.borrow();
            if rebuild {
                let top = SendMessageW(list, LB_GETTOPINDEX, 0, 0).max(0) as usize;
                let anchor = self
                    .items
                    .borrow()
                    .get(top)
                    .and_then(|(id, _)| items.iter().position(|(item, _)| item == id));
                let old_selected = self
                    .items
                    .borrow()
                    .get(SendMessageW(list, LB_GETCURSEL, 0, 0) as usize)
                    .map(|(id, _)| id.clone());
                SendMessageW(list, LB_RESETCONTENT, 0, 0);
                for (i, (_, label)) in items.iter().enumerate() {
                    if SendMessageW(list, LB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM)
                        != i as isize
                    {
                        // 不允许部分创建失败后行号指向另一个账号。
                        SendMessageW(list, LB_RESETCONTENT, 0, 0);
                        self.items.replace(Vec::new());
                        return;
                    }
                }
                self.items.replace(items);
                SendMessageW(list, LB_SETCURSEL, selected, 0);
                if old_selected == s.selected
                    && let Some(top) = anchor
                {
                    SendMessageW(list, LB_SETTOPINDEX, top, 0);
                }
            } else if SendMessageW(list, LB_GETCURSEL, 0, 0) as usize != selected {
                SendMessageW(list, LB_SETCURSEL, selected, 0);
            }
            if had_focus
                && IsWindowEnabled(hwnd) != 0
                && (IsWindowVisible(focus) == 0 || IsWindowEnabled(focus) == 0)
            {
                let target = if focus == ctl.picker || ctl.platforms.contains(&focus) || !rows {
                    ctl.navigator(wb, &l)
                } else {
                    list
                };
                SetFocus(target);
            }
        }
        self.redraw(hwnd);
    }
    pub(crate) fn redraw(&self, hwnd: HWND) {
        // SAFETY: 一次失效整个子树，不同步更新 HWND，重绘走正常消息队列。
        unsafe {
            InvalidateRect(hwnd, ptr::null(), 0);
            if let Some(ctl) = self.controls.get() {
                for child in ctl.all() {
                    InvalidateRect(child, ptr::null(), 0);
                }
            }
        }
    }
    pub(crate) fn paint(&self, hwnd: HWND, dc: HDC, wb: &Workbench) {
        let mut client = RECT::default();
        // SAFETY: 绘制期间 hwnd 与 dc 都属于当前线程。
        let dpi = unsafe {
            GetClientRect(hwnd, &mut client);
            GetDpiForWindow(hwnd)
        };
        if let Some(l) = self.layout.borrow().as_ref() {
            surface::paint_view(dc, &client, l, wb, &system::palette(), dpi);
        }
    }
    pub(crate) fn on_draw_item(&self, d: &DRAWITEMSTRUCT, wb: &Workbench) {
        let Some(s) = wb.active_state() else { return };
        let id = wb.active();
        let p = system::palette();
        // SAFETY: DRAWITEMSTRUCT、句柄和设备上下文仅在 WM_DRAWITEM 内使用。
        let c = Canvas {
            dc: d.hDC,
            p: &p,
            dpi: unsafe { GetDpiForWindow(d.hwndItem) },
        };
        let rc = d.rcItem;
        let b = Bounds::new(rc.left, rc.top, rc.right, rc.bottom);
        let pressed = d.itemState & ODS_SELECTED != 0;
        let focused = d.itemState & ODS_FOCUS != 0;
        let state = ButtonState {
            pressed,
            focused,
            hot: controls::hot(d.hwndItem),
            disabled: d.itemState & ODS_DISABLED != 0,
        };
        match d.CtlID {
            ID_LIST => {
                if let Some(a) = s.accounts.get(d.itemID as usize) {
                    draw::row(
                        c,
                        b,
                        draw::Row {
                            account: a,
                            status: s.statuses.get(&a.id),
                            busy: s.busy.get(&a.id).copied(),
                            selected: pressed,
                            focused,
                            mode: view::mode(id),
                        },
                    );
                } else {
                    c.box_(b, p.surface);
                }
            }
            ID_EMPTY => surface::empty(c, b, id, s),
            ID_NOTICE => surface::notice(c, b, id, s),
            ID_SUBTITLE => {
                c.box_(b, p.surface);
                c.line(
                    b,
                    &view::install(id, s),
                    super::tokens::CAPTION,
                    p.secondary,
                    DT_LEFT,
                );
            }
            ID_PLATFORM_BASE..ID_LIST => {
                if let Some(target) = wb.platform_ids().nth((d.CtlID - ID_PLATFORM_BASE) as usize) {
                    draw::platform(c, b, target, target == id, state);
                }
            }
            _ => {
                let style = match d.CtlID {
                    ID_SWITCH => Style::Primary,
                    ID_CLAIM => Style::Secondary,
                    ID_REFRESH => Style::Refresh,
                    ID_PICKER => Style::Picker,
                    ID_MORE | ID_MANAGE => Style::Menu,
                    ID_ADD if s.accounts.is_empty() => Style::Primary,
                    ID_ADD => Style::Add,
                    _ => Style::Quiet,
                };
                if let Some(l) = self.layout.borrow().as_ref() {
                    draw::button(
                        c,
                        b,
                        l.button_body(b),
                        &controls::window_text(d.hwndItem),
                        style,
                        state,
                    );
                }
            }
        }
    }
}

impl Drop for WorkbenchUi {
    fn drop(&mut self) {
        self.theme_changed();
    }
}
