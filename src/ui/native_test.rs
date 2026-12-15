//! 用隐藏窗口的内存 DC 直接绘制工作台视图，检查浅色/深色调色板下的像素输出。
//! 不截图桌面、不切系统主题；合成账号数据不包含真实凭据。

use super::{draw, layout, surface::paint_view, system, tokens, view::Mode};
use crate::app::{Workbench, types::JobResult};
use crate::core::{
    model::{Account, Edition, PlatformId, PlatformKind},
    platform::Installation,
};
use std::ptr;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

fn sample_workbench() -> Workbench {
    let ids = [
        PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
        PlatformId::new(PlatformKind::WorkBuddy, Edition::International),
    ];
    let mut wb = Workbench::new(ids);
    let refresh = wb.refresh();
    let request = refresh[0].request();
    wb.apply(
        ids[0],
        JobResult::Refreshed {
            request,
            installation: Ok(Installation {
                version: "0.0.0-test".into(),
                running: true,
            }),
            accounts: Ok(vec![
                Account {
                    id: "fixture-1".into(),
                    label: "合成账号甲".into(),
                    detail: "138****0000".into(),
                    current: true,
                    last_started_at: None,
                },
                Account {
                    id: "fixture-2".into(),
                    label: "合成账号乙".into(),
                    detail: "t***@example.com".into(),
                    current: false,
                    last_started_at: None,
                },
            ]),
        },
    );
    wb
}

#[test]
fn workbench_draws_header_and_rows_in_both_themes() {
    // SAFETY: 只使用本线程创建的短命窗口和内存位图，用完立即释放。
    unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let name = windows_sys::core::w!("CaDtPerchPaintTest");
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: instance,
            lpszClassName: name,
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&class), 0);
        let hwnd = CreateWindowExW(
            0,
            name,
            name,
            WS_POPUP,
            0,
            0,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        assert!(!hwnd.is_null());
        let scale = tokens::Scale::new(GetDpiForWindow(hwnd));
        let width = scale.px(960);
        let height = scale.px(640);
        let screen = GetDC(hwnd);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(dc, bitmap);
        ReleaseDC(hwnd, screen);
        assert!(!previous.is_null());
        let wb = sample_workbench();
        let layout = layout::compute(width, height, scale, 2);
        let client = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let dpi = GetDpiForWindow(hwnd);
        let results = [tokens::LIGHT, tokens::DARK].map(|palette| {
            system::use_preview(palette);
            paint_view(dc, &client, &layout, &wb, &palette, dpi);
            let background = GetPixel(dc, 1, 1);
            let mut ink = 0;
            for y in (0..layout.subtitle.bottom).step_by(2) {
                for x in (0..width).step_by(2) {
                    if GetPixel(dc, x, y) != background {
                        ink += 1;
                    }
                }
            }
            // 选中行与焦点环在列表区域内的像素输出
            let mut row = layout.list;
            row.bottom = row.top + layout.row_height;
            let state = wb.active_state().unwrap();
            let account = &state.accounts[0];
            let status = state.statuses.get(&account.id);
            draw::row(
                draw::Canvas {
                    dc,
                    p: &palette,
                    dpi,
                },
                row,
                draw::Row {
                    account,
                    status,
                    busy: None,
                    selected: true,
                    focused: true,
                    mode: Mode::Accounts,
                },
            );
            // 避开焦点环（距边 2–4 像素）与文字区域，验证选中底色
            let row_pixel = GetPixel(dc, row.left + scale.px(10), row.bottom - scale.px(9));
            let row_ink = {
                let mut count = 0;
                for y in (row.top..row.bottom.min(row.top + 60)).step_by(2) {
                    for x in (row.left..row.right).step_by(2) {
                        if GetPixel(dc, x, y) != palette.selected.color_ref() {
                            count += 1;
                        }
                    }
                }
                count
            };
            (
                background,
                palette.canvas.color_ref(),
                ink,
                row_pixel,
                palette.selected.color_ref(),
                row_ink,
            )
        });
        system::refresh();
        SelectObject(dc, previous);
        DeleteObject(bitmap);
        DeleteDC(dc);
        DestroyWindow(hwnd);
        UnregisterClassW(name, instance);
        for (background, expected, ink, row_pixel, selected, row_ink) in results {
            println!(
                "background {background}, ink {ink}, row {row_pixel} (selected {selected}), row ink {row_ink}"
            );
            assert_eq!(background, expected);
            assert!(ink > 100, "工作台标题与状态文字未绘制");
            assert_eq!(row_pixel, selected, "选中行应使用 selected 底色");
            assert!(row_ink > 50, "账号行文字/焦点环未绘制");
        }
    }
}
