//! 鼠标、双击和键盘共用校验及确认。菜单和模态窗口期间只留目标快照。
use super::*;
use crate::app::App;
use crate::core::model::Account;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_DOWN, VK_END, VK_F5, VK_HOME, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP,
};

pub(crate) fn pretranslate(hwnd: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    // SAFETY: 调用方仅在主窗口的消息循环分派键盘；模态对话框有独立的消息循环。
    unsafe {
        if IsWindowEnabled(hwnd) == 0 || msg.hwnd != hwnd && IsChild(hwnd, msg.hwnd) == 0 {
            return false;
        }
        let target = msg.hwnd;
        let id = GetDlgCtrlID(target) as u32;
        let held = (msg.lParam & (1 << 30)) != 0;
        match msg.wParam as u16 {
            VK_TAB => {
                let next = GetNextDlgTabItem(
                    hwnd,
                    if target == hwnd {
                        ptr::null_mut()
                    } else {
                        target
                    },
                    (GetKeyState(VK_SHIFT as i32) < 0).into(),
                );
                if !next.is_null() {
                    SetFocus(next);
                }
            }
            VK_F5 => {
                if !held {
                    SendMessageW(hwnd, WM_COMMAND, ID_REFRESH as usize, 0);
                }
            }
            VK_RETURN if target != hwnd => {
                if !held {
                    if id == ID_LIST {
                        SendMessageW(hwnd, WM_COMMAND, ID_SWITCH as usize, 0);
                    } else {
                        SendMessageW(target, BM_CLICK, 0, 0);
                    }
                }
            }
            key @ (VK_UP | VK_DOWN | VK_HOME | VK_END)
                if (ID_PLATFORM_BASE..ID_LIST).contains(&id) =>
            {
                let ctx = crate::context(hwnd);
                if ctx.is_null() {
                    return false;
                }
                let Some(ctl) = (*ctx).ui.controls.get() else {
                    return false;
                };
                let n = ctl.platforms.len();
                if n == 0 {
                    return false;
                }
                let i = (id - ID_PLATFORM_BASE) as usize;
                let next = match key {
                    VK_HOME => 0,
                    VK_END => n - 1,
                    VK_UP => (i + n - 1) % n,
                    _ => (i + 1) % n,
                };
                SetFocus(ctl.platforms[next]);
            }
            _ => return false,
        }
    }
    true
}

fn popup(owner: HWND, anchor: HWND, options: Vec<(u32, String, bool, bool)>) -> u32 {
    // SAFETY: 菜单由当前线程独占；TPM_RETURNCMD 不再触发第二次 WM_COMMAND。
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return 0;
        }
        for (id, label, enabled, selected) in options {
            let flags = MF_STRING
                | if enabled { 0 } else { MF_GRAYED }
                | if selected { MF_CHECKED } else { 0 };
            AppendMenuW(menu, flags, id as usize, wide(&label).as_ptr());
        }
        let mut r = RECT::default();
        GetWindowRect(anchor, &mut r);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            r.left,
            r.bottom,
            0,
            owner,
            ptr::null(),
        ) as u32;
        DestroyMenu(menu);
        choice
    }
}

fn confirm(hwnd: HWND, title: &str, body: &str) -> bool {
    // SAFETY: 仅有本地宽字符串，默认取消。返回后调用者还要确认窗口和目标未变化。
    unsafe {
        MessageBoxW(
            hwnd,
            wide(body).as_ptr(),
            wide(title).as_ptr(),
            MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDOK
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    platform: PlatformId,
    account: Option<Account>,
}
impl Target {
    fn read(wb: &Workbench) -> Option<Self> {
        Some(Self {
            platform: wb.active(),
            account: view::selected(wb.active_state()?).cloned(),
        })
    }
    fn description(&self) -> String {
        let mut name = view::platform_label(self.platform);
        if let Some(a) = &self.account {
            name.push_str(&format!("\n「{}」", view::label(a)));
            if !a.detail.trim().is_empty() {
                name.push_str("  ");
                name.push_str(&a.detail);
            }
        }
        name
    }
}

fn permitted(id: u32, a: &Actions) -> bool {
    match id {
        ID_REFRESH => a.refresh,
        ID_IMPORT => a.import,
        ID_ADD => a.add,
        ID_SWITCH => a.switch,
        ID_CLAIM => a.claim,
        ID_RENAME | ID_REMOVE => a.manage,
        _ => false,
    }
}

fn confirm_action(hwnd: HWND, id: u32, t: &Target, mode: Mode, unverified: bool) -> bool {
    let platform = view::platform_label(t.platform);
    let target = t.description();
    if mode == Mode::Profiles {
        return match id {
            ID_ADD | ID_SWITCH => confirm(
                hwnd,
                "打开独立终端",
                &format!(
                    "{}\n\n请确认 MiniMax Code 来自官方安装包。继续将启动本机终端{}。栖木不会代为完成登录。",
                    if id == ID_ADD { platform } else { target },
                    if id == ID_ADD {
                        "并新建配置，进入授权流程"
                    } else {
                        ""
                    }
                ),
            ),
            ID_REMOVE => confirm(
                hwnd,
                "移除配置",
                &format!(
                    "{target}\n\n只移除栖木中的配置引用，终端登录不会退出。移除后无法从这里再次打开这份配置。"
                ),
            ),
            _ => true,
        };
    }
    match id {
        ID_SWITCH if t.account.as_ref().is_some_and(|a| a.current) => confirm(
            hwnd,
            "启动客户端",
            &format!("{target}\n\n确认启动当前客户端？如登录已变化，请先退出 WorkBuddy 并刷新。"),
        ),
        ID_SWITCH => confirm(
            hwnd,
            "确认切换或启动",
            &format!(
                "{target}\n\n切换前请先保存工作并退出 WorkBuddy。未退出将不继续。栖木会替换登录并启动客户端，可能需要重新登录。"
            ),
        ),
        ID_ADD => confirm(
            hwnd,
            "添加账号",
            &format!(
                "{platform}\n\n请先保存工作并退出 WorkBuddy。未退出将不继续。栖木会清除当前登录并打开登录页，请手动登录新账号。"
            ),
        ),
        ID_REMOVE => confirm(
            hwnd,
            "解绑账号",
            &format!(
                "{target}\n\n仅移除栖木能确认属于该账号的快照与备份，无法确认归属的旧备份会保留。客户端不会退出。"
            ),
        ),
        ID_CLAIM if unverified => confirm(
            hwnd,
            "确认尝试领取",
            &format!("{target}\n\n尚未确认今日签到状态。继续将提交一次领取请求。"),
        ),
        _ => true,
    }
}

unsafe fn update(hwnd: HWND, ctx: *mut AppContext, f: impl FnOnce(&mut App)) {
    // SAFETY: 先结束对应用状态的独占访问，再同步可能重入绘制的 Win32 控件。
    unsafe {
        f(&mut (*ctx).app);
        (*ctx).ui.sync(hwnd, (*ctx).app.workbench());
    }
}

pub(crate) unsafe fn on_command(hwnd: HWND, ctx: *mut AppContext, w: WPARAM, l: LPARAM) {
    if ctx.is_null() {
        return;
    }
    let mut id = (w & 0xffff) as u32;
    let notification = (w >> 16) as u32;
    // SAFETY: ctx 只在当前窗口存活时有效。每个嵌套循环结束后重新检查 USERDATA；
    // 不持有应用的引用跨过菜单或对话框。
    unsafe {
        if (*ctx).ui.modal.get() || IsWindowEnabled(hwnd) == 0 {
            return;
        }
        let Some(ctl) = (*ctx).ui.controls.get() else {
            return;
        };
        if id == ID_LIST {
            if l != ctl.list as isize || !matches!(notification, LBN_SELCHANGE | LBN_DBLCLK) {
                return;
            }
            let index = SendMessageW(ctl.list, LB_GETCURSEL, 0, 0) as usize;
            let chosen = (*ctx)
                .ui
                .items
                .borrow()
                .get(index)
                .map(|(key, _)| key.clone());
            let Some(key) = chosen else { return };
            if notification == LBN_SELCHANGE {
                update(hwnd, ctx, |app| {
                    app.select_account(Some(&key));
                });
                return;
            }
            if (*ctx)
                .app
                .workbench()
                .active_state()
                .and_then(|s| s.selected.as_ref())
                != Some(&key)
            {
                return;
            }
            id = ID_SWITCH;
        } else if notification != BN_CLICKED {
            return;
        }
        let wb = (*ctx).app.workbench();
        let Some(target) = Target::read(wb) else {
            return;
        };
        let Some(state) = wb.active_state() else {
            return;
        };
        let a = Actions::new(target.platform, state);
        if matches!(id, ID_PICKER | ID_MANAGE | ID_MORE) {
            let (anchor, choices) = match id {
                ID_PICKER => (
                    ctl.picker,
                    wb.platform_ids()
                        .enumerate()
                        .map(|(i, p)| {
                            (
                                ID_PLATFORM_BASE + i as u32,
                                view::platform_label(p),
                                true,
                                p == target.platform,
                            )
                        })
                        .collect(),
                ),
                ID_MANAGE => (
                    ctl.manage,
                    vec![
                        (ID_IMPORT, "导入当前账号".into(), a.import, false),
                        (ID_ADD, "添加账号…".into(), a.add, false),
                    ],
                ),
                _ => (
                    ctl.more,
                    vec![
                        (ID_RENAME, "重命名…".into(), a.manage, false),
                        (
                            ID_REMOVE,
                            if a.mode == Mode::Accounts {
                                "解绑账号…"
                            } else {
                                "移除配置…"
                            }
                            .into(),
                            a.manage,
                            false,
                        ),
                    ],
                ),
            };
            (*ctx).ui.modal.set(true);
            id = popup(hwnd, anchor, choices);
            if crate::context(hwnd) != ctx {
                return;
            }
            (*ctx).ui.modal.set(false);
            if id == 0 || Target::read((*ctx).app.workbench()) != Some(target.clone()) {
                return;
            }
        }
        if (ID_PLATFORM_BASE..ID_LIST).contains(&id) {
            let platform = (*ctx)
                .app
                .workbench()
                .platform_ids()
                .nth((id - ID_PLATFORM_BASE) as usize);
            if let Some(p) = platform {
                update(hwnd, ctx, |app| app.select_platform(p));
            }
            return;
        }
        if !permitted(id, &a) {
            return;
        }
        let before = GetFocus();
        (*ctx).ui.modal.set(true);
        let mut rename = None;
        let confirmed = if id == ID_RENAME {
            rename = dialog::rename_dialog(
                hwnd,
                target
                    .account
                    .as_ref()
                    .map(|a| a.label.trim())
                    .unwrap_or_default(),
            );
            rename.is_some()
        } else {
            confirm_action(hwnd, id, &target, a.mode, a.unverified)
        };
        if crate::context(hwnd) != ctx {
            return;
        }
        (*ctx).ui.modal.set(false);
        if IsChild(hwnd, before) != 0
            && IsWindowVisible(before) != 0
            && IsWindowEnabled(before) != 0
        {
            SetFocus(before);
        }
        let wb = (*ctx).app.workbench();
        if !confirmed || Target::read(wb).as_ref() != Some(&target) {
            return;
        }
        let Some(state) = wb.active_state() else {
            return;
        };
        let current = Actions::new(target.platform, state);
        if !permitted(id, &current) || id == ID_CLAIM && current.unverified != a.unverified {
            return;
        }
        update(hwnd, ctx, |app| match id {
            ID_REFRESH => app.refresh(),
            ID_IMPORT => app.import_current(),
            ID_ADD => app.add_account(),
            _ => {
                if let Some(account) = target.account {
                    match id {
                        ID_SWITCH => app.switch_account(&account.id),
                        ID_CLAIM => app.claim_daily(&account.id),
                        ID_REMOVE => app.remove_account(&account.id),
                        ID_RENAME => {
                            if let Some(name) = rename {
                                app.rename_account(&account.id, &name)
                            }
                        }
                        _ => {}
                    }
                }
            }
        });
    }
}
