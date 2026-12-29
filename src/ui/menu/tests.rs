use super::layout::{PAD, fit_origin, layout_menu, measure};
use super::*;
use crate::ui::{theme::Fonts, tokens};
use eframe::egui::vec2;

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(920.0, 600.0),
        )),
        ..Default::default()
    }
}

fn fonts() -> Fonts {
    Fonts {
        has_cjk: false,
        has_bold: false,
    }
}

#[test]
fn focus_loss_does_not_dismiss_while_submenu_popup_holds_focus() {
    use super::dismiss_on_focus_loss;
    // 点到二级菜单弹窗：主弹窗失焦、二级菜单有焦点，不能收起菜单，否则二级菜单项的点击会在按下时被吞掉。
    assert!(!dismiss_on_focus_loss(true, Some(false), true));
    // 点到别的程序：两个弹窗都没有焦点，才收起。
    assert!(dismiss_on_focus_loss(true, Some(false), false));
    // 主弹窗仍有焦点（主菜单内悬停/点击）或从未聚焦过：不因失焦收起。
    assert!(!dismiss_on_focus_loss(true, Some(true), false));
    assert!(!dismiss_on_focus_loss(false, Some(false), false));
    assert!(!dismiss_on_focus_loss(true, None, false));
}

#[test]
fn menu_origin_stays_inside_the_smallest_window() {
    let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 340.0));
    let anchors = [
        Rect::from_min_size(pos2(4.0, 4.0), vec2(28.0, 28.0)),
        Rect::from_min_size(pos2(328.0, 4.0), vec2(28.0, 28.0)),
        Rect::from_min_size(pos2(328.0, 308.0), vec2(28.0, 28.0)),
        Rect::from_min_size(pos2(4.0, 308.0), vec2(28.0, 28.0)),
    ];
    for anchor in anchors {
        let origin = fit_origin(window, anchor, 180.0, 300.0);
        assert!(origin.x >= 6.0 - 0.01, "左侧越界: {origin:?}");
        assert!(
            origin.x + 180.0 <= window.right() - 6.0 + 0.01,
            "右侧越界: {origin:?}"
        );
        assert!(origin.y >= 6.0 - 0.01, "上方越界: {origin:?}");
        assert!(
            origin.y + 300.0 <= window.bottom() - 6.0 + 0.01,
            "下方越界: {origin:?}"
        );
    }
}

#[test]
fn long_menu_scrolls_and_stays_within_the_work_area() {
    let ctx = egui::Context::default();
    let items: Vec<Item> = (0..30)
        .map(|i| Item::new(i, "account action item", true, false))
        .collect();
    let metrics = measure(&ctx, fonts(), &items, 300.0, 200.0);
    assert!(metrics.scroll, "项目放不下时应启用滚动");
    assert!(metrics.outer_w <= 300.0 + PAD * 2.0 + 0.01);
    assert!(metrics.outer_h <= 200.0 + PAD * 2.0 + 0.01);
    let short = measure(&ctx, fonts(), &items[..2], 300.0, 200.0);
    assert!(!short.scroll, "两项无需滚动");
}

#[test]
fn submenu_layout_opens_beside_main_and_stays_in_bounds() {
    let ctx = egui::Context::default();
    let children = vec![
        Item::new(10, "直连（默认）", true, true),
        Item::new(11, "跟随系统代理", true, false),
    ];
    let items = vec![
        Item::new(1, "刷新此账号", true, false),
        Item::submenu("网络", true, children),
        Item::new(2, "重命名…", true, false),
    ];
    let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(920.0, 600.0));
    let anchor = Rect::from_min_size(pos2(700.0, 200.0), vec2(28.0, 28.0));
    let closed = layout_menu(&ctx, fonts(), &State::default(), &items, bounds, anchor);
    assert!(closed.sub.is_none());
    let state = State {
        open: Some(1),
        ..Default::default()
    };
    let opened = layout_menu(&ctx, fonts(), &state, &items, bounds, anchor);
    let sub = opened.sub.as_ref().expect("应展开二级菜单");
    assert_eq!(sub.index, 1);
    // 靠右放不下时二级菜单改到主菜单左侧，并仍完整落在屏幕内。
    let main_rect = opened.main_rect;
    let beside_left = (main_rect.left() - sub.rect.right()).abs() <= 1.0;
    let beside_right = (sub.rect.left() - main_rect.right()).abs() <= 1.0;
    assert!(beside_left || beside_right, "二级菜单应贴在主菜单左右一侧");
    assert!(bounds.contains_rect(main_rect));
    assert!(bounds.contains_rect(sub.rect));
}

#[test]
fn keyboard_enters_submenu_and_chooses_child() {
    let ctx = egui::Context::default();
    let items = vec![
        Item::new(1, "刷新此账号", true, false),
        Item::submenu(
            "网络",
            true,
            vec![
                Item::new(10, "直连（默认）", true, false),
                Item::new(11, "跟随系统代理", true, true),
            ],
        ),
        Item::new(2, "重命名…", true, false),
    ];
    let mut state = State {
        anchor: Rect::from_min_size(pos2(300.0, 100.0), vec2(28.0, 28.0)),
        ..Default::default()
    };
    let p = tokens::LIGHT;
    let run = |state: &mut State, keys: Keys| {
        let mut outcome = None;
        let mut out = ctx.run_ui(input(), |ui| {
            outcome = Some(show(
                ui.ctx(),
                &p,
                fonts(),
                state,
                &items,
                ui.ctx().content_rect(),
                keys,
            ));
        });
        out.textures_delta.clear();
        outcome.unwrap()
    };
    // 下移到「网络」父项：二级菜单自动展开但焦点仍在主菜单。
    assert!(matches!(run(&mut state, Keys::default()), Outcome::Stay));
    assert!(matches!(
        run(
            &mut state,
            Keys {
                down: true,
                ..Default::default()
            }
        ),
        Outcome::Stay
    ));
    assert_eq!(state.active, Some(0));
    run(
        &mut state,
        Keys {
            down: true,
            ..Default::default()
        },
    );
    assert_eq!(state.active, Some(1));
    assert_eq!(state.open, Some(1));
    assert!(!state.focus_sub);
    // 右方向键进入二级菜单并落在第一个可用子项。
    run(
        &mut state,
        Keys {
            right: true,
            ..Default::default()
        },
    );
    assert!(state.focus_sub);
    assert_eq!(state.sub_active, Some(0));
    // 下移到第二项后回车选择子项 ID。
    run(
        &mut state,
        Keys {
            down: true,
            ..Default::default()
        },
    );
    assert_eq!(state.sub_active, Some(1));
    let outcome = run(
        &mut state,
        Keys {
            enter: true,
            ..Default::default()
        },
    );
    assert!(matches!(outcome, Outcome::Choose(11)));
    // 左方向键回到主菜单并收起二级菜单。
    let mut state = State {
        anchor: Rect::from_min_size(pos2(300.0, 100.0), vec2(28.0, 28.0)),
        open: Some(1),
        focus_sub: true,
        sub_active: Some(0),
        ..Default::default()
    };
    run(
        &mut state,
        Keys {
            left: true,
            ..Default::default()
        },
    );
    assert_eq!(state.open, None);
    assert!(!state.focus_sub);
}

#[test]
fn arrow_skips_disabled_item_and_enter_chooses_it() {
    let ctx = egui::Context::default();
    let items = vec![
        Item::new(1, "向上移动   Ctrl+↑", false, false),
        Item::new(2, "重命名…", true, false),
    ];
    let mut state = State {
        anchor: Rect::from_min_size(egui::pos2(700.0, 520.0), vec2(80.0, 36.0)),
        ..Default::default()
    };
    let p = tokens::LIGHT;
    let mut down = None;
    let mut out = ctx.run_ui(input(), |ui| {
        down = Some(show(
            ui.ctx(),
            &p,
            fonts(),
            &mut state,
            &items,
            ui.ctx().content_rect(),
            Keys {
                down: true,
                ..Default::default()
            },
        ));
    });
    out.textures_delta.clear();
    assert!(matches!(down, Some(Outcome::Stay)));
    assert_eq!(state.active, Some(1));
    let mut enter = None;
    let mut out = ctx.run_ui(input(), |ui| {
        enter = Some(show(
            ui.ctx(),
            &p,
            fonts(),
            &mut state,
            &items,
            ui.ctx().content_rect(),
            Keys {
                enter: true,
                ..Default::default()
            },
        ));
    });
    out.textures_delta.clear();
    assert!(matches!(enter, Some(Outcome::Choose(2))));
}
