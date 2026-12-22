//! 放在账号计数旁，和底部针对单个已选账号的领取按钮区分开。
use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    view, widgets,
};
use crate::app::Workbench;
use eframe::egui::{Align2, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

pub(super) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    wb: &Workbench,
    header: Rect,
    interactive: bool,
) -> bool {
    let id = wb.active();
    let running = wb.claiming_all(id);
    let enabled = interactive && wb.can_claim_all(id);
    let label = if running {
        "领取中…"
    } else {
        "一键领取"
    };
    let rect = Rect::from_center_size(
        pos2(header.left() + 144., header.center().y),
        vec2(88., 28.),
    );
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("claim-all", id)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| {
        WidgetInfo::labeled(
            Role::Button,
            enabled,
            format!("{} · {label}", view::platform_label(id)),
        )
    });
    let ink = if enabled { p.accent } else { p.secondary };
    let fill = if resp.is_pointer_button_down_on() && enabled {
        p.selected
    } else if resp.hovered() && enabled {
        p.hover
    } else {
        p.canvas
    };
    ui.painter()
        .rect_filled(rect.shrink(2.), t::RADIUS, fill.color32());
    if enabled && widgets::focus_ring(&resp) {
        ui.painter().rect_stroke(
            rect,
            t::RADIUS,
            Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
            StrokeKind::Inside,
        );
    }
    widgets::label_at(
        ui,
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts.strong(t::CAPTION.size),
        ink.color32(),
    );
    let hit = enabled && widgets::activated(ui, &resp);
    resp.on_hover_text(if enabled {
        if id.kind == crate::core::model::PlatformKind::ZCode {
            "逐一检查当前区服账号，只领取确认可领的活动套餐，不切换登录。"
        } else if id.kind == crate::core::model::PlatformKind::MiniMax {
            "逐一核实本区服桌面账号，只领取确认可领的积分，不切换登录；客户端运行中且需刷新令牌时会跳过。"
        } else {
            "逐一核实本区服账号，只领取确认可领的积分，不切换登录。"
        }
    } else if running {
        "正在核实本区服账号，请勿重复领取。"
    } else {
        "请等待查询和其他操作结束。列表刷新失败时请先刷新。"
    });
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{PLATFORMS, types::JobResult},
        core::{
            model::{Account, CheckinState, CreditsState},
            platform::Installation,
        },
    };
    use eframe::egui::{self, Event, Modifiers};

    #[test]
    fn claim_button_accepts_one_click_only_when_ready_and_visible() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut wb = Workbench::new(PLATFORMS);
        let id = wb.active();
        let request = wb.refresh()[0].request();
        let commands = wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Ok(Installation {
                    running: false,
                    version: String::new(),
                }),
                accounts: Ok(vec![Account {
                    id: "fake".into(),
                    label: "测试".into(),
                    detail: String::new(),
                    current: true,
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                }]),
            },
        );
        let pos = pos2(144., 14.);
        let click = |wb: &Workbench, interactive| {
            let mut hits = 0;
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for events in [
                vec![],
                vec![Event::PointerMoved(pos), button(true)],
                vec![button(false)],
            ] {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let (header, _) = ui.allocate_exact_size(vec2(328., 28.), Sense::hover());
                        hits += usize::from(show(ui, &t::LIGHT, fonts, wb, header, interactive));
                    },
                );
                output.textures_delta.clear();
            }
            hits
        };
        assert_eq!(click(&wb, true), 0);
        wb.apply(
            id,
            JobResult::Status {
                request: commands[0].request(),
                account_id: "fake".into(),
                credits: Ok(CreditsState::Unknown),
                checkin: Ok(CheckinState::Available),
                offers: Ok(Vec::new()),
            },
        );
        assert_eq!(click(&wb, false), 0);
        assert_eq!(click(&wb, true), 1);
        wb.begin_claim_all(id);
        assert_eq!(click(&wb, true), 0);
    }
}
