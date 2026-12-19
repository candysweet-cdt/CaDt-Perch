//! Headless egui: sample the real button label and drive mouse-down/up through the page.
use super::*;
use crate::{
    app::types::{Command, JobResult},
    core::{
        model::{Account, Edition, PlatformKind},
        platform::Installation,
    },
};
use egui::{Context, Event, Modifiers, PointerButton, RawInput, Shape};
fn shape_pos(shape: &Shape, name: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(x) if x.galley.job.text == name => Some(x.pos + x.galley.size() * 0.5),
        Shape::Vec(parts) => parts.iter().find_map(|s| shape_pos(s, name)),
        _ => None,
    }
}
#[test]
fn codex_quota_button_on_compact_and_regular_only_checks_selected_profile() {
    for width in [360., 920.] {
        let id = PlatformId::new(PlatformKind::Codex, Edition::International);
        let mut wb = Workbench::new([id]);
        let request = wb.refresh()[0].request();
        let rows = ["fixture-a", "fixture-b"]
            .into_iter()
            .map(|s| Account {
                id: s.into(),
                label: s.into(),
                detail: "Fixture".into(),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            })
            .collect();
        let followups = wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Ok(Installation {
                    version: "fixture".into(),
                    running: false,
                }),
                accounts: Ok(rows),
            },
        );
        for command in followups {
            if let Command::Status {
                request,
                account_id,
                ..
            } = command
            {
                wb.apply(
                    id,
                    JobResult::Status {
                        request,
                        account_id,
                        credits: Ok(crate::core::model::CreditsState::Unavailable("离线".into())),
                        checkin: Ok(crate::core::model::CheckinState::Unavailable),
                        offers: Ok(Vec::new()),
                    },
                );
            }
        }
        wb.select_account(Some("fixture-b"));
        let ctx = Context::default();
        let mut state = UiState::new(&ctx);
        let mut events = vec![];
        {
            let mut frame = |input: Vec<Event>| {
                let raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 520.))),
                    events: input,
                    ..Default::default()
                };
                let mut frame = ctx.run_ui(raw, |ui| {
                    central(
                        ui,
                        &t::LIGHT,
                        &wb,
                        &mut state,
                        &mut events,
                        width > 800.,
                        width < 500.,
                    )
                });
                // Headless renderer: no GPU texture consumer.
                frame.textures_delta.clear();
                frame
            };
            let out = frame(vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|x| shape_pos(&x.shape, "查额度"))
                .expect("visible quota action");
            assert!((0.0..width).contains(&pos.x));
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)]);
        }
        assert!(matches!(events.as_slice(),[UiEvent::CodexUsage(p,a)] if *p==id && a=="fixture-b"));
        let commands = wb.codex_usage("fixture-b");
        assert!(
            matches!(commands.as_slice(),[Command::Status{platform,account_id,..}] if *platform==id && account_id=="fixture-b")
        );
    }
}
