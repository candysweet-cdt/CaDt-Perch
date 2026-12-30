//! CaDt-Perch（栖木） · egui/eframe 桌面端入口。
#![windows_subsystem = "windows"]
#![deny(unsafe_op_in_unsafe_fn)]

mod analysis;
mod app;
mod captcha;
mod cli;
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
    /// 以 `--tray` 启动：窗口创建时就不显示。托盘没建起来时首帧改为显示，避免藏到找不回。
    started_hidden: bool,
    /// 临时内存诊断：只有设置 `CADT_PERCH_MEMTRACE` 环境变量时存在（定位完成后删除）。
    memtrace: Option<app::MemTrace>,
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

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if raw_input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::WindowFocused(true)))
        {
            let skip = self
                .ui
                .menu_focus_guard
                .take()
                .is_some_and(|until| std::time::Instant::now() <= until);
            if !skip {
                self.app.resume_client_login();
            }
        }
        core::clipboard::translate_shortcuts(&mut raw_input.events);
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        core::clipboard::flush_copies(&mut output.platform_output.commands);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.started_hidden {
            self.started_hidden = false;
            if self.tray.is_none() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        if core::tray::take_show_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        // 收进托盘或最小化后 eframe 只调用 logic、不再调用 ui：自动预热、定时领取与后台刷新
        // 全靠 drain 的帧 tick，放在这里才不会随窗口隐藏停摆（托盘「显示主窗口」也由这里恢复）。
        let _ = self.app.drain();
        if let Some(trace) = &mut self.memtrace {
            trace.tick(ctx, &self.app);
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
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
    // 命令行子命令直接读写账号库，不启动界面，也要排在单实例判断之前。
    let hidden = match cli::run(std::env::args().skip(1)) {
        cli::Outcome::Exit(code) => std::process::exit(code),
        cli::Outcome::Gui { hidden } => hidden,
    };
    // 重复启动 exe 时只唤起已有实例，不新开进程；锁必须持有到进程退出。
    // 开机自启遇到已经在运行的栖木时静默退出，不把主窗口弹到前台。
    let instance = if hidden {
        core::single_instance::acquire_quiet()
    } else {
        core::single_instance::acquire()
    };
    let Some(_instance_lock) = instance else {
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
        // --tray 启动：窗口从创建起就不可见，不会先闪一下再收进托盘。
        .with_visible(!hidden)
        .with_icon(window_icon().unwrap_or_default());
    let options = eframe::NativeOptions {
        viewport,
        // 交给 core::clipboard 处理：否则 egui-winit 吞掉 Ctrl+C/V/X 却只用进程内剪贴板兜底。
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            app.attach(move || ctx.request_repaint());
            let mut ui = UiState::new(&cc.egui_ctx);
            let hwnd = cc
                .window_handle()
                .ok()
                .and_then(|handle| match handle.as_raw() {
                    RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
                    _ => None,
                });
            // 自绘标题栏的移动与贴边缩放直接向主窗口投递系统消息。
            ui.attach_window(hwnd.unwrap_or(0));
            // 托盘创建失败时保持原有关闭行为，不让窗口藏到无法恢复的地方。
            let wake_ctx = cc.egui_ctx.clone();
            // 角标颜色来自界面令牌：浅色 warning 在明暗任务栏上都能认出圆点。
            let badge = core::tray::BadgeColors {
                dot: ui::tokens::LIGHT.warning.channels(),
                ring: ui::tokens::TRAY_BADGE_RING,
            };
            let tray = hwnd.and_then(|hwnd| {
                core::tray::install(hwnd, Box::new(move || wake_ctx.request_repaint()), badge)
            });
            let memtrace = app::MemTrace::from_env();
            Ok(Box::new(PerchApp {
                app,
                ui,
                tray,
                started_hidden: hidden,
                memtrace,
            }))
        }),
    )
}
