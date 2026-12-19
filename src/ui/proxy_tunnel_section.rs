//! 反代页「公网访问」：用用户自己选定的 cloudflared.exe 把本机反代临时暴露到公网。
//! 只消费应用层的快照并发出事件；开启前的风险确认内嵌在本区里（工具页不弹通用确认框）。

use super::{
    theme::Fonts,
    tokens::{self as t, Ink, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::{app::tunnel::View, proxy::tunnel::Phase};
use eframe::egui::{self, Align, Frame, Layout, Margin, Stroke, Ui};

fn caption(ui: &mut Ui, fonts: Fonts, text: &str, ink: Ink) {
    ui.add(
        egui::Label::new(widgets::rich(
            text,
            fonts.regular(t::CAPTION.size),
            ink.color32(),
        ))
        .wrap(),
    );
}

/// 状态文案的语气；颜色仍由色板决定。
#[derive(Debug, PartialEq, Eq)]
enum Tone {
    Muted,
    Good,
    Bad,
}

fn ink(tone: Tone, p: &Palette) -> Ink {
    match tone {
        Tone::Muted => p.secondary,
        Tone::Good => p.success,
        Tone::Bad => p.danger,
    }
}

/// 当前阶段的一句状态。
fn status(view: &View) -> (&'static str, Tone) {
    match &view.phase {
        None => ("隧道未开启", Tone::Muted),
        Some(Phase::Starting) => ("正在核对签名并连接 Cloudflare…", Tone::Muted),
        Some(Phase::Online { .. }) => ("公网地址已就绪", Tone::Good),
        Some(Phase::Failed(_)) => ("隧道没有保持运行", Tone::Bad),
    }
}

/// 阶段对应的操作：开启中不能重复开启，已就绪或失败时可以停止 / 重新开启。
fn action(view: &View) -> (&'static str, bool, bool) {
    match &view.phase {
        None => ("开启隧道", true, false),
        Some(Phase::Starting) => ("开启隧道", false, false),
        Some(Phase::Online { .. }) => ("停止隧道", true, true),
        Some(Phase::Failed(_)) => ("重新开启", true, false),
    }
}

pub(crate) fn section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    view: &View,
    fresh_ask: bool,
    events: &mut Vec<UiEvent>,
) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "公网访问",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[1]);
    caption(
        ui,
        fonts,
        "用你自己选定的 cloudflared.exe（Cloudflare 官方程序，栖木不代为下载）把本机反代临时暴露到公网，供其它设备或联网工具使用同一个 Base URL 与 Key。开启前栖木会核对文件的数字签名；地址每次开启都会变，所有请求仍需本地 Key。请只在需要时开启，用完即停。",
        p.secondary,
    );
    ui.add_space(t::SPACE[2]);
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "cloudflared.exe",
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        let text = view.exe.as_deref().unwrap_or("未选择");
        let label = ui.add(
            egui::Label::new(widgets::rich(
                text,
                fonts.regular(t::BODY.size),
                if view.exe.is_some() {
                    p.text.color32()
                } else {
                    p.secondary.color32()
                },
            ))
            .truncate(),
        );
        label.on_hover_text(
            "从 Cloudflare 官方发布页下载 cloudflared-windows-amd64.exe 并放在本机磁盘上。",
        );
        let pick = widgets::button(ui, p, fonts, "选择文件…", BtnKind::Secondary, true);
        if widgets::activated(ui, &pick) {
            events.push(UiEvent::TunnelPick);
        }
    });

    let (state, tone) = status(view);
    ui.label(widgets::rich(
        state,
        fonts.regular(t::BODY.size),
        ink(tone, p).color32(),
    ));
    if let Some(Phase::Online { url }) = &view.phase {
        ui.horizontal(|ui| {
            let shown = ui.add(
                egui::Label::new(widgets::rich(
                    url,
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .truncate(),
            );
            shown.on_hover_text(url);
            let copy = widgets::button(ui, p, fonts, "复制地址", BtnKind::Secondary, true);
            if widgets::activated(ui, &copy) {
                ui.ctx().copy_text(url.clone());
            }
        });
    }
    if let Some(Phase::Failed(message)) = &view.phase {
        caption(ui, fonts, message, p.danger);
    }

    let (label, enabled, is_stop) = action(view);
    let locked = view.ask.is_some();
    ui.horizontal(|ui| {
        let button = widgets::button(ui, p, fonts, label, BtnKind::Secondary, enabled && !locked);
        if widgets::activated(ui, &button) {
            events.push(if is_stop {
                UiEvent::TunnelStop
            } else {
                UiEvent::TunnelAsk
            });
        }
        if view.exe.is_none() {
            ui.label(widgets::rich(
                "先选择 cloudflared.exe",
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
        }
    });

    if let Some((ok, text)) = &view.notice {
        ui.add_space(t::SPACE[1]);
        caption(ui, fonts, text, if *ok { p.success } else { p.danger });
    }
    if let Some(body) = &view.ask {
        ui.add_space(t::SPACE[3]);
        ask_panel(ui, p, fonts, body, fresh_ask, events);
        // Esc 等同取消。
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            events.push(UiEvent::TunnelConfirm(false));
        }
    }
}

/// 内嵌的二次确认：写明风险，默认焦点在「取消」。
fn ask_panel(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    body: &str,
    fresh: bool,
    events: &mut Vec<UiEvent>,
) {
    let mut choice: Option<bool> = None;
    Frame::new()
        .fill(p.canvas.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(egui::CornerRadius::same(t::RADIUS))
        .inner_margin(Margin::same(t::SPACE[3] as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(widgets::rich(
                "开启公网隧道",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[2]);
            ui.add(
                egui::Label::new(widgets::rich(
                    body,
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .wrap(),
            );
            ui.add_space(t::SPACE[3]);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let confirm = widgets::button(ui, p, fonts, "确认开启", BtnKind::Primary, true);
                    if widgets::activated(ui, &confirm) {
                        choice = Some(true);
                    }
                    let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
                    if fresh {
                        cancel.request_focus();
                    }
                    if widgets::activated(ui, &cancel) {
                        choice = Some(false);
                    }
                },
            );
        });
    if let Some(proceed) = choice {
        events.push(UiEvent::TunnelConfirm(proceed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tunnel::View;

    fn view(phase: Option<Phase>) -> View {
        View {
            exe: Some("cloudflared.exe".to_owned()),
            phase,
            notice: None,
            ask: None,
        }
    }

    #[test]
    fn each_phase_offers_the_right_action() {
        assert_eq!(action(&view(None)), ("开启隧道", true, false));
        assert_eq!(
            action(&view(Some(Phase::Starting))),
            ("开启隧道", false, false)
        );
        assert_eq!(
            action(&view(Some(Phase::Online {
                url: "https://x.trycloudflare.com".to_owned()
            }))),
            ("停止隧道", true, true)
        );
        assert_eq!(
            action(&view(Some(Phase::Failed("x".to_owned())))),
            ("重新开启", true, false)
        );
        assert_eq!(status(&view(None)).0, "隧道未开启");
    }

    #[test]
    fn section_renders_every_phase_without_emitting_events() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let p = &t::LIGHT;
        let phases = [
            None,
            Some(Phase::Starting),
            Some(Phase::Online {
                url: "https://quiet-mouse-example.trycloudflare.com".to_owned(),
            }),
            Some(Phase::Failed("签名无效".to_owned())),
        ];
        for phase in phases {
            let mut current = view(phase);
            current.notice = Some((true, "正在连接".to_owned()));
            for asking in [false, true] {
                current.ask = asking.then(|| "风险说明".to_owned());
                let mut events = Vec::new();
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    section(ui, p, fonts, &current, false, &mut events);
                });
                output.textures_delta.clear();
                assert!(events.is_empty(), "没有输入时不发出事件");
            }
        }
    }
}
