use super::*;
use crate::{
    core::model::{Edition, PlatformKind},
    platforms::codex::desktop::Presence,
};
use egui::{Context, Event, Modifiers, PointerButton, RawInput, Shape};

fn shape_pos(shape: &Shape, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(x) if x.galley.job.text == label => Some(x.pos + x.galley.size() * 0.5),
        Shape::Vec(parts) => parts.iter().find_map(|s| shape_pos(s, label)),
        _ => None,
    }
}

#[test]
fn desktop_only_open_button_dispatches_exact_registered_surface() {
    for width in [360., 920.] {
        let id = PlatformId::new(PlatformKind::Codex, Edition::International);
        let wb = Workbench::new([id]);
        let mut st = PlatformState::default();
        st.codex_desktop = Presence::Found([26, 1212, 5555, 0]);
        st.install = InstallView::Missing;
        let ctx = Context::default();
        let mut ui = UiState::new(&ctx);
        let target = Target {
            platform: id,
            account: None,
        };
        let a = Actions::new(id, &st);
        let mut events = vec![];
        let narrow = width < 500.;
        {
            let mut frame = |events_in| {
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 520.))),
                        events: events_in,
                        ..Default::default()
                    },
                    |root| {
                        header(
                            root,
                            &t::LIGHT,
                            ui.fonts,
                            &wb,
                            id,
                            &st,
                            &a,
                            &target,
                            !narrow,
                            narrow,
                            &mut ui,
                            &mut events,
                        )
                    },
                );
                output.textures_delta.clear();
                output
            };
            let first = frame(vec![]);
            let label = if narrow {
                "桌面版"
            } else {
                "打开桌面版"
            };
            let pos = first
                .shapes
                .iter()
                .find_map(|p| shape_pos(&p.shape, label))
                .expect("desktop action visible without CLI");
            let label = view::install(id, &st);
            assert!(
                first
                    .shapes
                    .iter()
                    .any(|p| shape_pos(&p.shape, &label).is_some()),
                "both installation states rendered"
            );
            assert!((0.0..width).contains(&pos.x));
            let click = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), click(true)]);
            frame(vec![click(false)]);
        }
        assert!(matches!(events.as_slice(),[UiEvent::CodexDesktop(p)] if *p==id));
    }
}
