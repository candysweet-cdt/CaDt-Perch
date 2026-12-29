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
        auth_platform: None,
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
                None,
                false,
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

#[test]
fn usage_meter_row_shows_bars_plan_and_hides_duplicate_email() {
    use crate::app::types::StatusView;
    use crate::core::model::{CreditsState, Usage, UsageWindow};
    use std::time::{Duration, SystemTime};
    // 行内倒计时用当前时刻换算，夹具也以当前时刻为基准。
    let now = SystemTime::now();
    let later = |secs: u64| Some(now + Duration::from_secs(secs));
    let usage = Usage {
        lines: vec![
            "5 小时窗口：剩余 100% · 12/19 18:00 重置".into(),
            "一周窗口：剩余 29% · 12/22 08:00 重置".into(),
            "计划类型：Team".into(),
        ],
        windows: vec![
            UsageWindow {
                label: "5 小时窗口".into(),
                line: 0,
                remaining_percent: Some(100.0),
                // 多留 1 分钟，避免夹具取时刻与绘制取时刻之间几毫秒的漂移改变分钟数。
                resets_at: later(4_440),
                ..Default::default()
            },
            UsageWindow {
                label: "一周窗口".into(),
                line: 1,
                remaining_percent: Some(29.0),
                resets_at: later(2 * 86_400 + 4 * 3_600 + 60),
                ..Default::default()
            },
        ],
        observed_at: now,
        valid_until: later(300).unwrap(),
        exhausted: false,
    };
    let account = Account {
        id: "fixture-a".into(),
        label: "oraskyc@hotmail.com".into(),
        detail: "o***c@hotmail.com".into(),
        current: true,
        last_started_at: None,
        source: AccountSource::Desktop,
        auth_platform: None,
    };
    let mut state = PlatformState::default();
    state.statuses.insert(
        account.id.clone(),
        StatusView {
            credits: CreditsState::Usage(usage),
            ..Default::default()
        },
    );
    let status = state.statuses.get(&account.id);
    let ctx = Context::default();
    let ui_state = UiState::new(&ctx);
    let fonts = ui_state.fonts;
    let render = |width: f32| {
        let height = row_height(56.0, Mode::Overlay, &account, status, width);
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            paint_person_row(
                ui,
                &t::LIGHT,
                fonts,
                Rect::from_min_size(Pos2::ZERO, vec2(width, height)),
                &state,
                Mode::Overlay,
                &account,
                true,
                false,
                false,
                false,
                false,
                None,
                false,
            );
        });
        out.textures_delta.clear();
        (height, out.shapes)
    };

    // 宽窗：额度进度条在名称右侧的额度列，计划类型与更新时间合成一行副信息。
    let (wide_h, wide) = render(640.0);
    assert!(wide_h >= 76.0, "宽窗进度条行需要足够高度: {wide_h}");
    let name = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "oraskyc@hotmail.com"))
        .expect("账号名");
    let label = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "5 小时"))
        .expect("窗口名称");
    let pct = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "100%"))
        .expect("剩余百分比");
    let reset = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "1 小时 13 分钟后重置"))
        .expect("重置倒计时");
    assert!(label.left() > name.right(), "宽窗额度列应在名称右侧");
    assert!(pct.left() > label.right());
    assert!(reset.left() >= pct.right() - 0.5);
    assert!(wide.iter().any(|s| text_shape(&s.shape, "29%").is_some()));
    assert!(
        wide.iter()
            .any(|s| text_shape(&s.shape, "2 天 4 小时后重置").is_some())
    );
    let meta = format!("Team 计划 · 更新于 {}", view::timestamp(status));
    assert!(
        wide.iter().any(|s| text_shape(&s.shape, &meta).is_some()),
        "计划类型与更新时间应合成一行副信息"
    );
    assert!(
        wide.iter()
            .all(|s| text_shape(&s.shape, "o***c@hotmail.com").is_none()),
        "名称已是邮箱时不再重复脱敏邮箱"
    );
    assert!(
        wide.iter()
            .all(|s| text_shape(&s.shape, "计划类型：Team").is_none())
    );

    // 窄窗：进度条落到名称下方，行高随之增加。
    let (narrow_h, narrow) = render(360.0);
    assert!(narrow_h > wide_h);
    let narrow_name = narrow
        .iter()
        .find_map(|s| text_shape(&s.shape, "oraskyc@hotmail.com"))
        .expect("窄窗账号名");
    let narrow_pct = narrow
        .iter()
        .find_map(|s| text_shape(&s.shape, "100%"))
        .expect("窄窗百分比");
    assert!(
        narrow_pct.top() > narrow_name.bottom(),
        "窄窗额度在名称下方"
    );
}

#[test]
fn auth_platform_badge_shows_next_to_name_and_falls_back_when_narrow() {
    let state = PlatformState::default();
    let account = Account {
        id: "fixture-z".into(),
        label: "橙天赪".into(),
        detail: "131****8063".into(),
        current: true,
        last_started_at: None,
        source: AccountSource::Desktop,
        auth_platform: Some(crate::core::model::AuthPlatform::ZaiCn),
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
                None,
                false,
            );
        });
        out.textures_delta.clear();
        out.shapes
    };
    let wide = render(760.);
    let current = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "当前使用"))
        .expect("当前使用徽标");
    let platform = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "Z.ai (CN)"))
        .expect("登录入口徽标");
    assert!(
        platform.left() >= current.right(),
        "登录入口徽标应紧随当前使用徽标"
    );
    assert!(platform.right() <= 760.0);
    assert!(
        wide.iter()
            .find_map(|s| text_shape(&s.shape, "131****8063"))
            .is_some(),
        "说明行仍显示详情"
    );

    let narrow = render(200.);
    assert!(
        narrow
            .iter()
            .all(|s| text_shape(&s.shape, "Z.ai (CN)").is_none()),
        "窄窗不单独画登录入口徽标"
    );
    assert!(narrow.iter().any(|s| match &s.shape {
        Shape::Text(text) => {
            text.galley.job.text.starts_with("当前使用 · Z.ai (CN)")
        }
        Shape::Vec(parts) => parts.iter().any(|part| match part {
            Shape::Text(text) => {
                text.galley.job.text.starts_with("当前使用 · Z.ai (CN)")
            }
            _ => false,
        }),
        _ => false,
    }));
}

#[test]
fn proxy_badge_marks_only_non_default_route() {
    use crate::core::settings::ProxyRoute;
    // 境外平台（Codex / Claude / Antigravity）缺省跟随系统代理：默认不标，改成直连才标「直连」。
    assert_eq!(proxy_badge(ProxyRoute::System, ProxyRoute::System), None);
    assert_eq!(
        proxy_badge(ProxyRoute::Direct, ProxyRoute::System),
        Some("直连")
    );
    // 其余平台缺省直连：默认不标，改成系统代理才标「系统代理」。
    assert_eq!(proxy_badge(ProxyRoute::Direct, ProxyRoute::Direct), None);
    assert_eq!(
        proxy_badge(ProxyRoute::System, ProxyRoute::Direct),
        Some("系统代理")
    );
}

#[test]
fn frozen_badge_shows_next_to_name_and_falls_back_when_narrow() {
    let state = PlatformState::default();
    let account = Account {
        id: "fixture-f".into(),
        label: "橙天赪".into(),
        detail: String::new(),
        current: false,
        last_started_at: None,
        source: AccountSource::Desktop,
        auth_platform: None,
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
                false,
                false,
                false,
                false,
                true,
                None,
                true,
            );
        });
        out.textures_delta.clear();
        out.shapes
    };
    let wide = render(640.);
    let badge = wide
        .iter()
        .find_map(|s| text_shape(&s.shape, "已冻结"))
        .expect("宽窗显示已冻结徽标");
    assert!(badge.right() <= 640.);
    assert!(
        wide.iter()
            .find_map(|s| text_shape(&s.shape, "已冻结，未自动刷新"))
            .is_some(),
        "未查过状态的冻结账号在说明行写明未自动刷新"
    );
    let narrow = render(200.);
    assert!(
        narrow
            .iter()
            .all(|s| text_shape(&s.shape, "已冻结").is_none()),
        "窄窗不单独画已冻结徽标"
    );
    assert!(narrow.iter().any(|s| match &s.shape {
        Shape::Text(text) => text.galley.job.text.starts_with("已冻结 · "),
        Shape::Vec(parts) => parts.iter().any(|part| match part {
            Shape::Text(text) => text.galley.job.text.starts_with("已冻结 · "),
            _ => false,
        }),
        _ => false,
    }));
}
