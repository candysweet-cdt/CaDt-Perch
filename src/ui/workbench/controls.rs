//! 仅创建和摆放原生控件。静态文案也是有名称的 STATIC，系统可读取。
use super::*;
use windows_sys::Win32::{
    System::{LibraryLoader::GetModuleHandleW, SystemServices::SS_OWNERDRAW},
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{EnableWindow, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    },
};

thread_local! {static HOT:Cell<HWND>=const{Cell::new(ptr::null_mut())};}
pub(super) fn hot(hwnd: HWND) -> bool {
    HOT.get() == hwnd
}

unsafe extern "system" fn hover(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: 子类不携带 Rust 对象；生命周期到 WM_NCDESTROY 为止。
    unsafe {
        if msg == WM_MOUSEMOVE && !hot(hwnd) {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            if TrackMouseEvent(&mut track) != 0 {
                HOT.set(hwnd);
                InvalidateRect(hwnd, ptr::null(), 0);
            }
        }
        if (msg == WM_MOUSELEAVE || msg == WM_NCDESTROY) && hot(hwnd) {
            HOT.set(ptr::null_mut());
            InvalidateRect(hwnd, ptr::null(), 0);
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(hover), id);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(super) struct Controls {
    pub platforms: Vec<HWND>,
    pub picker: HWND,
    pub list: HWND,
    pub refresh: HWND,
    import: HWND,
    add: HWND,
    pub manage: HWND,
    claim: HWND,
    switch: HWND,
    pub more: HWND,
    subtitle: HWND,
    notice: HWND,
    empty: HWND,
}

pub(super) fn window_text(hwnd: HWND) -> String {
    // SAFETY: 只读同进程控件；缓冲区预留 NUL，最多复制分配长度。
    unsafe {
        let count = GetWindowTextLengthW(hwnd);
        if count <= 0 {
            return String::new();
        }
        let mut text = vec![0; count as usize + 1];
        let n = GetWindowTextW(hwnd, text.as_mut_ptr(), count + 1);
        String::from_utf16_lossy(&text[..n.max(0) as usize])
    }
}
fn place(child: HWND, b: Bounds, enabled: bool, txt: Option<&str>) {
    // SAFETY: 调用者仅传入有效子控件；窗口文本在调用中复制。隐藏项从 Tab 序列移除。
    unsafe {
        if let Some(label) = txt
            && window_text(child) != label
        {
            SetWindowTextW(child, wide(label).as_ptr());
        }
        if (IsWindowEnabled(child) != 0) != enabled {
            EnableWindow(child, enabled.into());
        }
        let visible = !b.is_empty();
        let mut rect = RECT::default();
        GetWindowRect(child, &mut rect);
        let mut point = windows_sys::Win32::Foundation::POINT {
            x: rect.left,
            y: rect.top,
        };
        windows_sys::Win32::Graphics::Gdi::ScreenToClient(GetParent(child), &mut point);
        if visible != (GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0)
            || visible
                && (point.x != b.left
                    || point.y != b.top
                    || rect.right - rect.left != b.width()
                    || rect.bottom - rect.top != b.height())
        {
            let show = if visible {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW
            };
            SetWindowPos(
                child,
                ptr::null_mut(),
                b.left,
                b.top,
                b.width().max(0),
                b.height().max(0),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW | show,
            );
        }
    }
}

impl Controls {
    pub fn create(hwnd: HWND, wb: &Workbench) -> Option<Self> {
        // SAFETY: 句柄由同线程主窗口拥有；创建失败交给主窗口统一销毁。
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let make = |class: &str, id: u32, style: u32| {
                CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    ptr::null(),
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    id as usize as _,
                    instance,
                    ptr::null(),
                )
            };
            let button = |id: u32| {
                let child = make("BUTTON", id, WS_TABSTOP | BS_OWNERDRAW as u32);
                if !child.is_null() {
                    SetWindowSubclass(child, Some(hover), 1, 0);
                }
                child
            };
            let caption = |id: u32| make("STATIC", id, SS_OWNERDRAW);
            let ctl = Self {
                platforms: wb
                    .platform_ids()
                    .enumerate()
                    .map(|(i, _)| button(ID_PLATFORM_BASE + i as u32))
                    .collect(),
                picker: button(ID_PICKER),
                subtitle: caption(ID_SUBTITLE),
                refresh: button(ID_REFRESH),
                import: button(ID_IMPORT),
                add: button(ID_ADD),
                manage: button(ID_MANAGE),
                empty: caption(ID_EMPTY),
                list: make(
                    "LISTBOX",
                    ID_LIST,
                    WS_TABSTOP
                        | WS_VSCROLL
                        | (LBS_OWNERDRAWFIXED | LBS_NOTIFY | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT)
                            as u32,
                ),
                more: button(ID_MORE),
                claim: button(ID_CLAIM),
                switch: button(ID_SWITCH),
                notice: caption(ID_NOTICE),
            };
            if ctl.all().any(|h| h.is_null()) {
                None
            } else {
                Some(ctl)
            }
        }
    }
    pub fn all(&self) -> impl Iterator<Item = HWND> + '_ {
        self.platforms.iter().copied().chain([
            self.picker,
            self.list,
            self.refresh,
            self.import,
            self.add,
            self.manage,
            self.claim,
            self.switch,
            self.more,
            self.subtitle,
            self.notice,
            self.empty,
        ])
    }
    pub fn navigator(&self, wb: &Workbench, l: &Layout) -> HWND {
        if l.rail == 0 {
            return self.picker;
        }
        wb.platform_ids()
            .position(|id| id == wb.active())
            .and_then(|i| self.platforms.get(i))
            .copied()
            .unwrap_or(self.picker)
    }
    pub fn update(&self, wb: &Workbench, s: &PlatformState, l: &Layout, a: &Actions, rows: bool) {
        let id = wb.active();
        let none = Bounds::default();
        let only = |condition: bool, b| if condition { b } else { none };
        for (i, (target, h)) in wb.platform_ids().zip(&self.platforms).enumerate() {
            let active = target == id;
            let mut label = view::platform_label(target);
            if active {
                label.push_str("，当前平台");
            }
            place(
                *h,
                l.platforms.get(i).copied().unwrap_or_default(),
                true,
                Some(&label),
            );
            // SAFETY: 一组导航只有当前平台占 Tab 站点；方向键在组内移动焦点。
            unsafe {
                let old = GetWindowLongW(*h, GWL_STYLE) as u32;
                let style = if active {
                    old | WS_TABSTOP
                } else {
                    old & !WS_TABSTOP
                };
                if old != style {
                    SetWindowLongW(*h, GWL_STYLE, style as i32);
                }
            }
        }
        place(self.picker, l.picker, true, Some(&view::platform_label(id)));
        place(self.subtitle, l.subtitle, true, Some(&view::install(id, s)));
        let account = a.mode == Mode::Accounts;
        let menu = account && l.import.is_empty();
        let guide = a.mode == Mode::Guide;
        let refresh = if guide {
            Bounds::new(
                l.add.right - l.refresh.width(),
                l.refresh.top,
                l.add.right,
                l.refresh.bottom,
            )
        } else {
            l.refresh
        };
        place(
            self.refresh,
            refresh,
            a.refresh,
            Some(if a.refresh { "刷新" } else { "更新中" }),
        );
        place(
            self.import,
            only(account, l.import),
            a.import,
            Some("导入当前账号"),
        );
        place(
            self.manage,
            only(menu, l.add),
            a.add || a.import,
            Some("管理"),
        );
        place(
            self.add,
            only(!guide && !menu, l.add),
            a.add,
            Some(if account {
                "添加账号"
            } else if l.import.is_empty() {
                "添加"
            } else {
                "添加配置"
            }),
        );
        place(
            self.empty,
            only(!rows, l.empty_area()),
            true,
            Some(&surface::description(id, s)),
        );
        // SAFETY: LISTBOX 接受固定物理行高；不刷新旧列表，不触发写操作。
        unsafe {
            if SendMessageW(self.list, LB_GETITEMHEIGHT, 0, 0) != l.row_height as isize {
                SendMessageW(self.list, LB_SETITEMHEIGHT, 0, l.row_height as isize);
            }
        }
        // 只摆放完整行，行高先于窗口尺寸更新，缩放时不会保留上一密度的滚动范围。
        let mut visible = l.list;
        visible.bottom -= visible.height() % l.row_height.max(1);
        place(self.list, only(rows, visible), true, None);
        let more = if account {
            l.more
        } else {
            Bounds::new(
                l.claim.right - l.more.width(),
                l.more.top,
                l.claim.right,
                l.more.bottom,
            )
        };
        place(self.more, only(rows, more), a.manage, Some("更多"));
        place(
            self.claim,
            only(rows && account, l.claim),
            a.claim,
            Some(a.claim_label),
        );
        place(
            self.switch,
            only(rows, l.switch),
            a.switch,
            Some(a.open_label),
        );
        place(self.notice, l.notice, true, Some(&view::notice(id, s).0));
    }
}
