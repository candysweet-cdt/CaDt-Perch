//! CaDt-Perch（栖木） · egui/eframe 桌面端入口。
#![windows_subsystem = "windows"]
#![deny(unsafe_op_in_unsafe_fn)]

mod analysis;
mod app;
mod captcha;
mod core;
mod platforms;
mod proxy;
pub mod ui;

use app::App;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ptr, sync::Arc};
use ui::workbench::UiState;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

const APP_TITLE: &str = "CaDt · 栖木";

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

struct PerchApp {
    app: App,
    ui: UiState,
    tray: Option<core::tray::Tray>,
}

impl Drop for PerchApp {
    fn drop(&mut self) {
        self.app.detach();
    }
}

impl eframe::App for PerchApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        ui::system::palette()
            .surface
            .color32()
            .to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if core::tray::take_show_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        // 关闭按钮/Alt+F4/任务栏关闭都先收进托盘；只有托盘菜单「退出」才真正结束。
        if ctx.input(|i| i.viewport().close_requested())
            && !core::tray::exit_requested()
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            core::tray::notify_hidden();
        }
        self.ui.show(&mut self.app, ui);
    }
}

fn window_icon() -> Option<Arc<egui::IconData>> {
    image::load_from_memory(include_bytes!("../assets/perch.png"))
        .ok()
        .map(|img| {
            let rgba = img.to_rgba8();
            Arc::new(egui::IconData {
                rgba: rgba.as_raw().clone(),
                width: rgba.width(),
                height: rgba.height(),
            })
        })
}

fn main() -> eframe::Result {
    // 重复启动 exe 时只唤起已有实例，不新开进程；锁必须持有到进程退出。
    let Some(_instance_lock) = core::single_instance::acquire() else {
        return Ok(());
    };
    let mut app = match App::new() {
        Ok(app) => app,
        Err(error) => {
            startup_error(&error.to_string());
            return Ok(());
        }
    };
    let tokens = ui::tokens::CLIENT;
    let minimum = ui::tokens::MIN_CLIENT;
    let viewport = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_inner_size([tokens.0, tokens.1])
        .with_min_inner_size([minimum.0, minimum.1])
        .with_decorations(false)
        .with_resizable(true)
        .with_icon(window_icon().unwrap_or_default());
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            app.attach(move || ctx.request_repaint());
            let ui = UiState::new(&cc.egui_ctx);
            let hwnd = cc
                .window_handle()
                .ok()
                .and_then(|handle| match handle.as_raw() {
                    RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
                    _ => None,
                });
            // 托盘创建失败时保持原有关闭行为，不让窗口藏到无法恢复的地方。
            let wake_ctx = cc.egui_ctx.clone();
            let tray = hwnd.and_then(|hwnd| {
                core::tray::install(hwnd, Box::new(move || wake_ctx.request_repaint()))
            });
            Ok(Box::new(PerchApp { app, ui, tray }))
        }),
    )
}
