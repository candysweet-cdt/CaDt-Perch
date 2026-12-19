//! 反代页「客户端绑定」：把全局 Codex 配置或某个独立 CLI 配置指向本机反代。
//! 只消费应用层的快照并发出事件；写文件前的风险确认直接内嵌在本区里（工具页不弹通用确认框）。

use super::{
    theme::Fonts,
    tokens::{self as t, Ink, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::app::bindings::{Ask, Snapshot, State};
use eframe::egui::{self, Align, Frame, Layout, Margin, Stroke, Ui};

/// 状态文案的语气；颜色仍由色板决定。
#[derive(Debug, PartialEq, Eq)]
enum Tone {
    Muted,
    Good,
    Warn,
    Bad,
}

fn tone(tone: Tone, p: &Palette) -> Ink {
    match tone {
        Tone::Muted => p.secondary,
        Tone::Good => p.success,
        Tone::Warn => p.warning,
        Tone::Bad => p.danger,
    }
}

/// 每行的状态文案与按钮：没绑定、被改走或端口 / Key 变过都能点「绑定」；绑定了才能解除。
fn describe(state: &State) -> (String, Tone, &'static str) {
    match state {
        State::Free => ("未绑定".to_owned(), Tone::Muted, "绑定"),
        State::Bound { fresh: true } => ("已绑定到本机反代".to_owned(), Tone::Good, "解除绑定"),
        State::Bound { fresh: false } => (
            "已绑定，但反代的端口或 Key 已变化".to_owned(),
            Tone::Warn,
            "重新绑定",
        ),
        State::Dormant => (
            "栖木的段落还在，默认提供方已被改走".to_owned(),
            Tone::Warn,
            "重新绑定",
        ),
        State::Error(message) => (format!("无法读取：{message}"), Tone::Bad, "绑定"),
    }
}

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

fn target_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    row: &crate::app::bindings::Row,
    busy: bool,
    events: &mut Vec<UiEvent>,
) {
    let (text, color, action) = describe(&row.state);
    let bind = action != "解除绑定";
    let mut activate = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 28.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            let button = widgets::button(ui, p, fonts, action, BtnKind::Secondary, !busy);
            let button = button.on_hover_text(format!(
                "{}「{}」{}",
                action,
                row.label,
                if bind {
                    "，指向 http://127.0.0.1 上的本机反代"
                } else {
                    "，恢复原来的提供方"
                }
            ));
            if widgets::activated(ui, &button) {
                activate = true;
            }
            ui.add(
                egui::Label::new(widgets::rich(
                    text,
                    fonts.regular(t::CAPTION.size),
                    tone(color, p).color32(),
                ))
                .truncate(),
            );
            ui.add(
                egui::Label::new(widgets::rich(
                    &row.label,
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .truncate(),
            );
        },
    );
    if activate {
        events.push(UiEvent::BindAsk(row.target.clone(), bind));
    }
}

/// 内嵌的二次确认：写明风险，默认焦点在「取消」。
fn ask_panel(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    ask: &Ask,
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
                &ask.title,
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[2]);
            ui.add(
                egui::Label::new(widgets::rich(
                    &ask.body,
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
                    let confirm_label = if ask.bind {
                        "确认绑定"
                    } else {
                        "确认解除"
                    };
                    let confirm =
                        widgets::button(ui, p, fonts, confirm_label, BtnKind::Primary, true);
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
        events.push(UiEvent::BindConfirm(proceed));
    }
}

/// `fresh_ask`：确认面板刚出现，把焦点放到「取消」上。
pub(crate) fn section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    snapshot: &Snapshot,
    fresh_ask: bool,
    events: &mut Vec<UiEvent>,
) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "客户端绑定",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[1]);
    caption(
        ui,
        fonts,
        "把 Codex CLI 的一份配置指向本机反代：之后它的请求全部经反代按账号池转发。绑定会把本地 Key 以明文写进该配置的 config.toml（覆盖前留 config.toml.1.bak），原默认提供方会记录下来，解除时还原。绑定后该配置的额度读数会变为不可用。",
        p.secondary,
    );
    ui.add_space(t::SPACE[2]);
    for row in &snapshot.rows {
        target_row(
            ui,
            p,
            fonts,
            row,
            snapshot.busy || snapshot.pending.is_some(),
            events,
        );
    }
    if snapshot.rows.len() < 2 {
        caption(
            ui,
            fonts,
            "还没有独立 CLI 配置：在 Codex 的「配置」页添加后，可以单独绑定其中一份。",
            p.secondary,
        );
    }
    if snapshot.busy {
        caption(ui, fonts, "正在读取或写入配置…", p.secondary);
    }
    if let Some((ok, text)) = &snapshot.notice {
        ui.add_space(t::SPACE[1]);
        caption(ui, fonts, text, if *ok { p.success } else { p.danger });
    }
    // 确认面板放在最后；Esc 等同取消。
    if let Some(ask) = &snapshot.pending {
        ui.add_space(t::SPACE[3]);
        ask_panel(ui, p, fonts, ask, fresh_ask, events);
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            events.push(UiEvent::BindConfirm(false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::bindings::Target;

    fn snapshot(rows: Vec<crate::app::bindings::Row>) -> Snapshot {
        Snapshot {
            rows,
            busy: false,
            notice: None,
            pending: None,
        }
    }

    fn row(target: Target, state: State) -> crate::app::bindings::Row {
        crate::app::bindings::Row {
            target,
            label: "全局 Codex 配置".to_owned(),
            state,
        }
    }

    #[test]
    fn every_state_offers_the_right_action() {
        assert_eq!(
            describe(&State::Free),
            ("未绑定".to_owned(), Tone::Muted, "绑定")
        );
        assert_eq!(
            describe(&State::Bound { fresh: true }),
            ("已绑定到本机反代".to_owned(), Tone::Good, "解除绑定")
        );
        assert_eq!(describe(&State::Bound { fresh: false }).2, "重新绑定");
        assert_eq!(describe(&State::Dormant).2, "重新绑定");
        assert_eq!(
            describe(&State::Error("被占用".to_owned())),
            ("无法读取：被占用".to_owned(), Tone::Bad, "绑定")
        );
    }

    #[test]
    fn section_renders_every_state_without_emitting_events() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let p = &t::LIGHT;
        let mut views = vec![
            snapshot(vec![row(Target::Global, State::Free)]),
            snapshot(vec![
                row(Target::Global, State::Bound { fresh: true }),
                row(
                    Target::Profile("cdx-x".to_owned()),
                    State::Bound { fresh: false },
                ),
            ]),
            snapshot(vec![row(Target::Global, State::Dormant)]),
        ];
        let mut busy = snapshot(vec![row(Target::Global, State::Free)]);
        busy.busy = true;
        busy.notice = Some((false, "没有完成".to_owned()));
        views.push(busy);
        let mut asking = snapshot(vec![row(Target::Global, State::Free)]);
        asking.pending = Some(Ask::fixture(true));
        views.push(asking);
        for view in &views {
            let mut events = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                section(ui, p, fonts, view, false, &mut events);
            });
            output.textures_delta.clear();
            assert!(events.is_empty(), "没有输入时不发出事件");
        }
    }
}
