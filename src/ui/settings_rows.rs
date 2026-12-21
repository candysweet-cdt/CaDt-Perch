//! 设置页共用排版：分组卡片、分隔线与「文字 + 右侧控件」设置行。
//! 文字区保持静态，只有右侧开关、输入框和按钮响应指针与键盘。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
};
use eframe::egui::{
    self, Align, Align2, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder,
    pos2, vec2,
};

const ROW_PAD_X: f32 = 12.0;
const SWITCH_WIDTH: f32 = 46.0;
const SWITCH_HEIGHT: f32 = 26.0;
const GAP: f32 = 12.0;

/// 一组设置：小标题 + 圆角卡片；卡片内边距与 Codex 配置页保持一致。
pub(super) fn section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    title: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.add_space(t::SPACE[5]);
    ui.label(widgets::rich(
        title,
        fonts.strong(t::CAPTION.size),
        p.secondary.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    Frame::new()
        .fill(p.surface.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(6, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add_contents(ui);
        });
}

/// 卡片内的细分隔线：左右各留 12 DIP，与行文字的左边对齐。
pub(super) fn divider(ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect.shrink2(vec2(ROW_PAD_X, 0.0)), 0.0, p.divider.color32());
}

/// 不带开关的普通行（输入框、按钮组、状态）；内容由调用方在左侧排布。
pub(super) fn content_row(ui: &mut Ui, height: f32, add_contents: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let inner = rect.shrink2(vec2(ROW_PAD_X, 0.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
        add_contents,
    );
    // scope_builder 结束时按子树实际占用的底边回收父级光标；内容居中后比固定行高矮，
    // 不把光标放回整行底部的话，下一行或分隔线会被拉上来压进本行。
    ui.advance_cursor_after_rect(rect);
}

fn tag_width(ui: &Ui, fonts: Fonts, tag: &str) -> f32 {
    // 只量宽度，颜色由调用方绘制时给出。
    ui.painter()
        .layout_no_wrap(
            tag.to_owned(),
            fonts.strong(t::CAPTION.size),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 14.0
}

/// 开关行：左侧标题（可选「实验」胶囊与一行状态），右侧开关。
/// 只有开关可点；整行带副标题时高 64 DIP，否则 48 DIP。返回是否切换。
#[allow(clippy::too_many_arguments)]
pub(super) fn toggle_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    title: &str,
    tag: Option<&str>,
    note: Option<(&str, egui::Color32)>,
    on: bool,
    enabled: bool,
) -> bool {
    let height = if note.is_some() { 64.0 } else { 48.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let sw_rect = Rect::from_min_size(
        pos2(
            rect.right() - ROW_PAD_X - SWITCH_WIDTH,
            rect.center().y - SWITCH_HEIGHT / 2.0,
        ),
        vec2(SWITCH_WIDTH, SWITCH_HEIGHT),
    );
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + ROW_PAD_X, rect.top()),
        pos2(
            (sw_rect.left() - GAP).max(rect.left() + ROW_PAD_X),
            rect.bottom(),
        ),
    );
    let title_ink = if enabled {
        p.text.color32()
    } else {
        p.disabled.color32()
    };
    let title_y = match note {
        Some(_) => rect.top() + 20.0,
        None => rect.center().y,
    };
    if ui.is_rect_visible(rect) {
        let tag_space = tag
            .map(|tag| tag_width(ui, fonts, tag) + t::SPACE[2])
            .unwrap_or(0.0);
        let title_w = (text_rect.width() - tag_space).max(0.0);
        let title_galley =
            widgets::elided(ui, title, fonts.regular(t::BODY.size), title_ink, title_w);
        let title_right = text_rect.left() + title_galley.size().x;
        ui.painter().galley(
            pos2(text_rect.left(), title_y - title_galley.size().y / 2.0),
            title_galley,
            title_ink,
        );
        if let Some(tag) = tag {
            let tag_rect = Rect::from_min_size(
                pos2(title_right + t::SPACE[2], title_y - 9.0),
                vec2(tag_width(ui, fonts, tag), 18.0),
            );
            ui.painter()
                .rect_filled(tag_rect, 9.0, p.selected.color32());
            ui.painter().text(
                tag_rect.center(),
                Align2::CENTER_CENTER,
                tag,
                fonts.strong(t::CAPTION.size),
                p.accent.color32(),
            );
        }
        if let Some((note_text, note_color)) = note {
            let note_y = rect.top() + 44.0;
            let note_galley = widgets::elided(
                ui,
                note_text,
                fonts.regular(t::CAPTION.size),
                note_color,
                text_rect.width(),
            );
            ui.painter().galley(
                pos2(text_rect.left(), note_y - note_galley.size().y / 2.0),
                note_galley,
                note_color,
            );
        }
    }
    let accessible = match (tag, note) {
        (Some(tag), Some((note_text, _))) => format!("{title}（{tag}），{note_text}"),
        (Some(tag), None) => format!("{title}（{tag}）"),
        (None, Some((note_text, _))) => format!("{title}，{note_text}"),
        (None, None) => title.to_owned(),
    };
    let sw = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(sw_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| widgets::switch(ui, p, on, enabled, &accessible),
        )
        .inner;
    // 开关子树只占 26 DIP 高，scope_builder 会把父级光标拉回到开关下沿（行顶 + 46），
    // 必须放回整行底部，否则分隔线会压在行内副标题上、下一行也会上移。
    ui.advance_cursor_after_rect(rect);
    if enabled && widgets::activated(ui, &sw) {
        sw.request_focus();
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, RawInput};

    fn fonts() -> Fonts {
        Fonts {
            has_cjk: false,
            has_bold: false,
        }
    }

    fn click_position(pos: egui::Pos2, enabled: bool) -> bool {
        let ctx = Context::default();
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut toggled = false;
        for events in [
            vec![],
            vec![Event::PointerMoved(pos), button(true)],
            vec![button(false)],
        ] {
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420.0, 300.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    toggled |= toggle_row(
                        ui,
                        &t::LIGHT,
                        fonts(),
                        "测试设置",
                        None,
                        None,
                        false,
                        enabled,
                    );
                },
            );
            output.textures_delta.clear();
        }
        toggled
    }

    #[test]
    fn only_the_switch_toggles_not_the_text_area() {
        assert!(click_position(pos2(385.0, 24.0), true), "点开关应切换");
        assert!(
            !click_position(pos2(40.0, 24.0), true),
            "文字区不接收点击，不能切换"
        );
        assert!(
            !click_position(pos2(385.0, 24.0), false),
            "禁用时点开关也不应切换"
        );
    }

    #[test]
    fn note_changes_row_height_and_stays_inside_width() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0))),
                ..Default::default()
            },
            |ui| {
                assert!(!toggle_row(
                    ui,
                    &t::LIGHT,
                    fonts(),
                    "切号时保留本地会话",
                    Some("实验"),
                    Some(("尚无切号记录", t::LIGHT.secondary.color32())),
                    false,
                    true
                ));
            },
        );
        output.textures_delta.clear();
        let max_x = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.visual_bounding_rect().right()),
                _ => None,
            })
            .fold(0.0_f32, f32::max);
        assert!(max_x <= 300.0, "文字不应越出设置行：{max_x}");
    }

    #[test]
    fn divider_stays_between_rows_instead_of_cutting_into_the_note() {
        // 回归：scope_builder 结束时会把父级光标拉回到开关/内容的底边，
        // 曾让 64 DIP 的设置行缩成 46 DIP，分隔线压在副标题上、下一行也上移。
        let ctx = Context::default();
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                section(ui, &t::LIGHT, fonts(), "隐私与显示", |ui| {
                    toggle_row(
                        ui,
                        &t::LIGHT,
                        fonts(),
                        "隐藏账号联系方式",
                        None,
                        Some((
                            "邮箱、手机号与账号 ID 打码显示",
                            t::LIGHT.secondary.color32(),
                        )),
                        true,
                        true,
                    );
                    divider(ui, &t::LIGHT);
                    toggle_row(
                        ui,
                        &t::LIGHT,
                        fonts(),
                        "切号时保留本地会话",
                        Some("实验"),
                        None,
                        false,
                        true,
                    );
                    divider(ui, &t::LIGHT);
                    content_row(ui, 48.0, |ui| {
                        ui.label(widgets::rich(
                            "每日提醒时间",
                            fonts().regular(t::BODY.size),
                            t::LIGHT.text.color32(),
                        ));
                    });
                });
            },
        );
        out.textures_delta.clear();
        let mut note: Option<(String, Rect)> = None;
        let mut next_title: Option<(String, Rect)> = None;
        let mut dividers: Vec<Rect> = Vec::new();
        fn collect(
            shape: &egui::Shape,
            note: &mut Option<(String, Rect)>,
            next_title: &mut Option<(String, Rect)>,
            dividers: &mut Vec<Rect>,
        ) {
            match shape {
                egui::Shape::Text(text) => {
                    let value = text.galley.job.text.clone();
                    let rect = text.visual_bounding_rect();
                    if value == "邮箱、手机号与账号 ID 打码显示" {
                        *note = Some((value, rect));
                    } else if value == "切号时保留本地会话" {
                        *next_title = Some((value, rect));
                    }
                }
                egui::Shape::Rect(r) if r.rect.height() <= 1.0 => dividers.push(r.rect),
                egui::Shape::Vec(parts) => {
                    for part in parts {
                        collect(part, note, next_title, dividers);
                    }
                }
                _ => {}
            }
        }
        for clipped in &out.shapes {
            collect(&clipped.shape, &mut note, &mut next_title, &mut dividers);
        }
        let (_, note_rect) = note.expect("应绘制副标题");
        let (_, title_rect) = next_title.expect("应绘制下一行标题");
        dividers.sort_by(|a, b| a.top().total_cmp(&b.top()));
        assert_eq!(dividers.len(), 2, "应绘制两条分隔线：{dividers:?}");
        let first = dividers[0];
        let second = dividers[1];
        assert!(
            first.top() - note_rect.bottom() >= 8.0,
            "分隔线压到副标题：note={note_rect:?} divider={first:?}"
        );
        assert!(
            title_rect.top() - first.bottom() >= 8.0,
            "分隔线与下一行标题贴在一起：divider={first:?} title={title_rect:?}"
        );
        assert!(
            second.top() - title_rect.bottom() >= 8.0,
            "content_row 行高被内容拖短：title={title_rect:?} divider={second:?}"
        );
    }
}
