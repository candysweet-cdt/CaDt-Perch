//! 手动运行的原生界面回归。只注入内存平台，不初始化任何真实适配器或账号目录。
//! cargo test --offline --locked native_window_fixture -- --ignored --nocapture
use super::*;
use crate::{
    AppContext, WINDOW_CLASS,
    core::model::{Account, CheckinState, ClaimOutcome, Credits, CreditsState},
    core::platform::Installation,
    create_window, frame,
    ui::{
        system,
        tokens::{self as t, Palette},
        workbench,
    },
    wide,
};
use std::{
    ptr, thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    Storage::Xps::{PW_CLIENTONLY, PrintWindow},
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

struct Fixture(PlatformId);
impl Platform for Fixture {
    fn id(&self) -> PlatformId {
        self.0
    }
    fn detect(&self) -> Result<Installation, PlatformError> {
        if self.0.kind == PlatformKind::WorkBuddy && self.0.edition == Edition::International {
            return Err(PlatformError::NotInstalled);
        }
        Ok(Installation {
            version: "1.0.0".into(),
            running: false,
        })
    }
    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        if self.0.edition == Edition::International {
            return Ok(vec![]);
        }
        let names = match self.0.kind {
            PlatformKind::WorkBuddy => vec![
                ("个人工作区", "p***@example.com"),
                ("设计组", "d***@example.com"),
                ("测试账号", "138****0000"),
                ("团队共享空间", "t***@example.com"),
                ("临时项目", "l***@example.com"),
            ],
            PlatformKind::MiniMax => vec![("前端项目", ""), ("文档工具", "")],
            _ => vec![],
        };
        Ok(names
            .into_iter()
            .enumerate()
            .map(|(i, (label, detail))| Account {
                id: format!("sample-{i}"),
                label: label.into(),
                detail: detail.into(),
                current: i == 0 && self.0.kind == PlatformKind::WorkBuddy,
                last_started_at: Some(at()),
            })
            .collect())
    }
    fn refresh_credits(&mut self, id: &str) -> Result<CreditsState, PlatformError> {
        Ok(match id {
            "sample-2" => CreditsState::NeedsLogin,
            "sample-4" => CreditsState::Unavailable("离线，稍后刷新重试。".into()),
            _ => CreditsState::Ready(Credits {
                total: if id == "sample-0" { 2680.5 } else { 825.0 },
                unlimited: id == "sample-3",
                updated_at: at(),
            }),
        })
    }
    fn refresh_checkin(&mut self, id: &str) -> Result<CheckinState, PlatformError> {
        Ok(match id {
            "sample-1" => CheckinState::Available,
            "sample-0" | "sample-3" => CheckinState::Claimed,
            _ => CheckinState::Unavailable,
        })
    }
    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(PlatformError::Unavailable)
    }
    fn switch(&mut self, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }
    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }
    fn claim_daily(&mut self, _: &str) -> Result<ClaimOutcome, PlatformError> {
        Ok(ClaimOutcome::AlreadyClaimed)
    }
    fn remove(&mut self, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }
}

fn at() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1797344160)
}
fn sample() -> App {
    let platforms = PLATFORMS
        .into_iter()
        .map(|id| {
            let f: SharedPlatform = Arc::new(Mutex::new(Box::new(Fixture(id))));
            (id, f)
        })
        .collect();
    App {
        workbench: Workbench::new(PLATFORMS),
        platforms,
        queue: JobQueue::new(),
    }
}

fn key(hwnd: HWND, child: HWND, key: u16) {
    let msg = MSG {
        hwnd: child,
        message: WM_KEYDOWN,
        wParam: key as usize,
        ..Default::default()
    };
    if !workbench::pretranslate(hwnd, &msg) {
        // SAFETY: 构造的按键消息只交给本测试线程的合成窗口。
        unsafe {
            DispatchMessageW(&msg);
        }
    }
}

fn pump(hwnd: HWND, ctx: *mut AppContext) {
    let start = Instant::now();
    // SAFETY: ctx 在当前线程中存活直到 DestroyWindow 返回。
    unsafe {
        loop {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if !workbench::pretranslate(hwnd, &m) {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            let state = (*ctx).app.workbench().active_state().unwrap();
            if !state.accounts_loading
                && state.busy.is_empty()
                && !state.statuses.values().any(|s| s.loading)
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(5));
        }
        UpdateWindow(hwnd);
    }
}

fn capture(hwnd: HWND, ctx: *mut AppContext, name: &str, size: (i32, i32), p: Palette) {
    // SAFETY: 只抓取本测试拥有的窗口客户区；不调用桌面截屏。先换回旧位图再复制像素。
    unsafe {
        system::use_preview(p);
        (*ctx).ui.theme_changed();
        let dpi = GetDpiForWindow(hwnd);
        let (w, h) = frame(size, dpi);
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            0,
            0,
            w,
            h,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
        (*ctx).ui.relayout(hwnd, (*ctx).app.workbench());
        pump(hwnd, ctx);
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r);
        let (w, h) = (r.right, r.bottom);
        let scale = t::Scale::new(dpi);
        assert_eq!((w, h), (scale.px(size.0), scale.px(size.1)));
        let dc = GetDC(hwnd);
        let memory = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(memory, bmp);
        assert_ne!(PrintWindow(hwnd, memory, PW_CLIENTONLY), 0);
        SelectObject(memory, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let len = ((w * 3 + 3) & !3) * h;
        let mut data = vec![0u8; (len + 54) as usize];
        data[..2].copy_from_slice(b"BM");
        for (off, num) in [
            (2, len + 54),
            (10, 54),
            (14, 40),
            (18, w),
            (22, h),
            (26, 1),
            (28, 24),
            (34, len),
        ] {
            data[off..off + 4].copy_from_slice(&num.to_le_bytes());
        }
        let n = GetDIBits(
            memory,
            bmp,
            0,
            h as u32,
            data[54..].as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bmp);
        DeleteDC(memory);
        ReleaseDC(hwnd, dc);
        assert_eq!(n, h);
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/perch-ui-qa/captures");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.bmp")), data).unwrap();
        eprintln!("{name}: {w} x {h}, {dpi} dpi");
    }
}

#[test]
#[ignore = "只显示合成工作台，手动运行"]
fn native_window_fixture() {
    let mut state = Box::new(AppContext {
        app: sample(),
        ui: workbench::WorkbenchUi::default(),
    });
    let ctx = ptr::from_mut(state.as_mut());
    // SAFETY: 真实窗口和控件均由本测试线程创建，销毁后才释放 state。
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hwnd = create_window(ctx);
        assert!(!hwnd.is_null());
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        pump(hwnd, ctx);
        let item = |id| GetDlgItem(hwnd, id);
        let list = item(300);
        assert_eq!(SendMessageW(list, LB_GETCOUNT, 0, 0), 5);
        key(hwnd, list, VK_DOWN);
        assert_eq!(
            (*ctx)
                .app
                .workbench()
                .active_state()
                .unwrap()
                .selected
                .as_deref(),
            Some("sample-1")
        );
        assert!((*ctx).app.workbench().active_state().unwrap().accounts[0].current);
        assert_ne!(IsWindowEnabled(item(104)), 0);
        capture(hwnd, ctx, "workbench", (960, 640), t::LIGHT);
        capture(hwnd, ctx, "night", (960, 640), t::DARK);
        capture(hwnd, ctx, "compact", (490, 524), t::DARK);
        let mut list_area = RECT::default();
        GetClientRect(list, &mut list_area);
        let mut list_window = RECT::default();
        GetWindowRect(list, &mut list_window);
        assert_eq!(
            list_area.right,
            list_window.right - list_window.left,
            "行数不足一页时不应保留滚动条"
        );
        capture(hwnd, ctx, "smallest", (360, 300), t::LIGHT);
        GetClientRect(list, &mut list_area);
        assert!(list_area.bottom >= 2 * SendMessageW(list, LB_GETITEMHEIGHT, 0, 0) as i32);
        key(hwnd, list, VK_END);
        assert!(
            SendMessageW(list, LB_GETTOPINDEX, 0, 0) >= 3,
            "键盘须把最后一行滚入视口"
        );
        key(hwnd, list, VK_HOME);
        key(hwnd, list, VK_DOWN);
        assert_ne!(IsWindowVisible(item(109)), 0);
        assert_eq!(IsWindowVisible(item(200)), 0);
        assert_ne!(IsWindowVisible(item(110)), 0);
        key(hwnd, list, VK_TAB);
        assert_eq!(GetFocus(), item(108));
        key(hwnd, item(108), VK_F5);
        pump(hwnd, ctx);
        assert_eq!(SendMessageW(list, LB_GETCURSEL, 0, 0), 1);
        let hc = t::Palette {
            canvas: t::DARK.canvas,
            surface: t::DARK.canvas,
            selected: t::DARK.canvas,
            hover: t::DARK.canvas,
            secondary: t::DARK.text,
            outline: t::DARK.text,
            focus: t::DARK.text,
            ..t::DARK
        };
        capture(hwnd, ctx, "contrast", (640, 480), hc);
        capture(hwnd, ctx, "wide", (960, 640), t::LIGHT);
        key(hwnd, item(200), VK_DOWN);
        assert_eq!(GetFocus(), item(201));
        assert_eq!((*ctx).app.workbench().active(), PLATFORMS[0]);
        key(hwnd, item(201), VK_RETURN);
        pump(hwnd, ctx);
        assert_eq!((*ctx).app.workbench().active(), PLATFORMS[1]);
        capture(hwnd, ctx, "missing", (960, 640), t::LIGHT);
        for i in 2..8 {
            SendMessageW(item(200 + i), BM_CLICK, 0, 0);
            pump(hwnd, ctx);
            assert_eq!((*ctx).app.workbench().active(), PLATFORMS[i as usize]);
            assert_eq!(IsWindowVisible(item(104)), 0);
            assert_eq!(IsWindowVisible(item(102)), 0);
            if i == 5 {
                assert_ne!(IsWindowVisible(item(105)), 0);
                capture(hwnd, ctx, "profiles", (960, 640), t::DARK);
            } else {
                assert_eq!(IsWindowVisible(item(105)), 0);
                assert_eq!(IsWindowVisible(item(103)), 0);
            }
            if i == 3 {
                capture(hwnd, ctx, "guide", (960, 640), t::LIGHT);
            }
        }
        DestroyWindow(hwnd);
        UnregisterClassW(wide(WINDOW_CLASS).as_ptr(), GetModuleHandleW(ptr::null()));
        system::refresh();
        SetThreadDpiAwarenessContext(previous);
    }
}
