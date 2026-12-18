//! 主列表账号行：当前使用徽标在名称旁，窄到放不下时退回说明行。
use super::*;
use crate::core::model::{Account, AccountSource};
use egui::{Context, RawInput, Shape};

fn text_shape(shape: &Shape, label: &str) -> Option<Rect> {
    match shape {
        Shape::Text(x) if x.galley.job.text == label => {
            Some(Rect::from_min_size(x.pos, x.galley.size()))
        }
        Shape::Vec(parts) => parts.iter().find_map(|s| text_shape(s, label)),
        _ => None,
    }
}

#[test]
fn current_account_badge_shows_next_to_name_and_falls_back_when_narrow() {
    let state = PlatformState::default();
    let account = Account {
        id: "fixture-a".into(),
        label: "橙天赪".into(),
        detail: "131****8063".into(),
        current: true,
        last_started_at: None,
        source: AccountSource::Desktop,
    };
    let ctx = Context::default();
    let ui_state = UiState::new(&ctx);
    let fonts = ui_state.fonts;
    let render = |width: f32| {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 80.))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            paint_person_row(
                ui,
                &t::LIGHT,
                fonts,
                Rect::from_min_size(Pos2::ZERO, vec2(width, 56.0)),
                &state,
                Mode::Accounts,
                &account,
                true,
                false,
                false,
                false,
                true,
            );
        });
        out.textures_delta.clear();
        out.shapes
    };

    // 宽窗：徽标紧贴名称右侧，说明行只留详情，不重复“当前使用”。
    let wide = render(640.);
    let name = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "橙天赪"))
        .expect("账号名可见");
    let badge = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "当前使用"))
        .expect("宽窗显示当前使用徽标");
    assert!(badge.left() >= name.right() + 4.0, "徽标应紧跟名称");
    assert!(badge.right() <= 640.);
    let desc = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "131****8063"))
        .expect("说明行只显示详情");
    assert!(desc.top() > name.top(), "说明行在名称下方");

    // 窄窗：名称区放不下徽标时不画，说明行退回主列表的“当前使用 · 详情”写法。
    let narrow = render(200.);
    assert!(
        narrow
            .iter()
            .all(|s| text_shape(&s.shape, "当前使用").is_none()),
        "窄窗不应再显示单独徽标"
    );
}
