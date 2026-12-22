//! 按平台聚合导航；切换的是工作台视图，而不是客户端的登录账号。

use super::{segmented, theme::Fonts, tokens::Palette, view};
use crate::core::model::PlatformId;
use eframe::egui::Ui;

/// 即使是最小窗，也给两个区服各留一个完整的点击区域。两个分段都有独立的可访问名称。
pub(super) fn selector(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    ids: [PlatformId; 2],
    active: PlatformId,
    interactive: bool,
) -> Option<PlatformId> {
    let options = ids.map(|id| (id.edition_label(), view::platform_label(id)));
    segmented::show(
        ui,
        p,
        fonts,
        "edition",
        &options,
        usize::from(ids[1] == active),
        interactive,
    )
    .and_then(|index| ids.get(index).copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tokens::{self as t};
    use crate::{
        app::{PLATFORMS, Workbench, types::JobResult},
        core::{
            model::{Account, Edition, PlatformKind},
            platform::PlatformError,
        },
    };
    use eframe::egui::{self, Event, Key, Modifiers, pos2};

    #[test]
    fn navigation_groups_editions_without_losing_or_inventing_targets() {
        let mut wb = Workbench::new(PLATFORMS);
        let families = wb.navigation_ids().collect::<Vec<_>>();
        assert_eq!(families.len(), 10);
        assert_eq!(wb.platform_ids().count(), 13);
        let mut all = Vec::new();
        for id in families {
            wb.select_platform(id);
            if let Some(pair) = wb.active_editions() {
                assert_eq!(pair[0], id);
                assert_eq!(pair[1].kind, id.kind);
                assert_eq!(pair[1].edition, Edition::International);
                all.extend(pair);
                wb.select_platform(pair[1]);
            } else {
                all.push(id);
            }
        }
        assert_eq!(all, PLATFORMS);
        let bogus = PlatformId::new(PlatformKind::Codex, Edition::China);
        assert!(wb.select_platform(bogus).is_empty());
        assert_ne!(wb.active(), bogus);
        assert!(wb.navigation_ids().all(|id| id != bogus));
        for id in wb.navigation_ids() {
            if matches!(
                id.kind,
                PlatformKind::WorkBuddy | PlatformKind::MiniMax | PlatformKind::Qoder
            ) {
                assert_eq!(id.edition, Edition::International);
            }
        }
    }

    #[test]
    fn navigation_keeps_selection_and_late_results_in_their_own_edition() {
        let mut wb = Workbench::new(PLATFORMS);
        let [cn, intl] = wb.active_editions().unwrap();
        let first = wb.refresh()[0].request();
        let second = wb.select_platform(intl)[0].request();
        let reply = |request, label: &str| JobResult::Refreshed {
            request,
            installation: Err(PlatformError::NotInstalled),
            accounts: Ok(["x", "y"]
                .map(|key| Account {
                    id: key.into(),
                    label: label.into(),
                    detail: String::new(),
                    current: key == "x",
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                })
                .into()),
        };
        wb.apply(intl, reply(second, "乙"));
        wb.select_account(Some("y"));
        wb.apply(cn, reply(first, "甲"));
        let state = wb.active_state().unwrap();
        assert_eq!(state.selected.as_deref(), Some("y"));
        assert_eq!(state.accounts[0].label, "乙");
        assert!(wb.select_platform(cn).is_empty());
        let state = wb.active_state().unwrap();
        assert_eq!(state.selected.as_deref(), Some("x"));
        assert_eq!(state.accounts[0].label, "甲");
        assert_eq!(wb.navigation_ids().next(), Some(cn));
    }

    #[test]
    fn navigation_pointer_keyboard_and_overlay_use_the_same_edition_ids() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let ids = Workbench::new(PLATFORMS).active_editions().unwrap();
        let frame = |events, active, interactive| {
            let mut result = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    result = selector(ui, &t::LIGHT, fonts, ids, active, interactive);
                },
            );
            output.textures_delta.clear();
            result
        };
        let pos = pos2(110., 18.);
        let click = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(vec![], ids[0], true);
        frame(vec![Event::PointerMoved(pos), click(true)], ids[0], true);
        assert_eq!(frame(vec![click(false)], ids[0], true), Some(ids[1]));
        assert_eq!(frame(vec![key(Key::ArrowLeft)], ids[1], true), Some(ids[0]));
        assert_eq!(
            frame(vec![key(Key::ArrowRight)], ids[0], true),
            Some(ids[1])
        );
        assert_eq!(frame(vec![key(Key::ArrowLeft)], ids[1], false), None);
    }
}
