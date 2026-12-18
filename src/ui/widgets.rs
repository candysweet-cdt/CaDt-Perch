//! 低频自绘控件：按钮、标题栏按钮、文本裁剪与矢量图形。全部使用 `tokens` 色板。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Galley, Key, Modifiers, Pos2, Rect, Response,
    RichText, Role, Sense, Stroke, StrokeKind, TextureId, Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BtnKind {
    Primary,
    Secondary,
    Quiet,
    Add,
    Refresh,
    Picker,
    Menu,
}

/// 指针点击或键盘 Enter/空格激活（仅当该控件持有焦点）。
pub(crate) fn activated(ui: &Ui, resp: &Response) -> bool {
    let mut hit = resp.clicked();
    if resp.has_focus() && !resp.is_pointer_button_down_on() {
        hit |= ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Space)
        });
    }
    hit
}

pub(crate) fn label_at(
    ui: &Ui,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
) {
    ui.painter().text(pos, align, text, font, color);
}

/// 状态徽标（如「当前使用」）的宽度；调用方先量宽度，判断名称行是否放得下。
pub(crate) fn badge_width(ui: &Ui, p: &Palette, fonts: Fonts, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            fonts.regular(t::CAPTION.size),
            p.accent.color32(),
        )
        .size()
        .x
        + 14.0
}

/// 在 `top_left` 绘制一枚状态徽标并返回占用矩形。选中行上用 surface 底把徽标托出来，
/// 未选中行（当前账号不是选中项时）用 selected 底，避免与行底色融在一起。
pub(crate) fn badge(
    ui: &Ui,
    p: &Palette,
    fonts: Fonts,
    top_left: Pos2,
    text: &str,
    on_selected_row: bool,
) -> Rect {
    let ink = p.accent.color32();
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), fonts.regular(t::CAPTION.size), ink);
    let rect = Rect::from_min_size(top_left, vec2(galley.size().x + 14.0, 20.0));
    let fill = if on_selected_row {
        p.surface.color32()
    } else {
        p.selected.color32()
    };
    ui.painter().rect_filled(rect, t::RADIUS - 2, fill);
    ui.painter().galley(
        pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    rect
}

/// 单行省略（统一使用省略号，不能把敏感字段靠裁剪“脱敏”）。
pub(crate) fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

pub(crate) fn arrow_down(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-4.0, -2.0), mid + vec2(0.0, 2.0)], s);
    p.line_segment([mid + vec2(0.0, 2.0), mid + vec2(4.0, -2.0)], s);
}

pub(crate) fn arrow_right(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-2.5, -4.0), mid + vec2(2.0, 0.0)], s);
    p.line_segment([mid + vec2(2.0, 0.0), mid + vec2(-2.5, 4.0)], s);
}

pub(crate) fn check(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-4.0, 0.0), mid + vec2(-1.0, 3.0)], s);
    p.line_segment([mid + vec2(-1.0, 3.0), mid + vec2(5.0, -4.0)], s);
}

pub(crate) fn warning_sign(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE + 0.2, ink);
    let p = ui.painter();
    let tri = [
        mid + vec2(0.0, -8.0),
        mid + vec2(9.0, 7.0),
        mid + vec2(-9.0, 7.0),
        mid + vec2(0.0, -8.0),
    ];
    for pair in tri.windows(2) {
        p.line_segment([pair[0], pair[1]], s);
    }
    p.line_segment([mid + vec2(0.0, -2.5), mid + vec2(0.0, 2.5)], s);
    p.circle_filled(mid + vec2(0.0, 5.0), 0.9, ink);
}

pub(crate) fn close_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-5.0, -5.0), mid + vec2(5.0, 5.0)], s);
    p.line_segment([mid + vec2(-5.0, 5.0), mid + vec2(5.0, -5.0)], s);
}

/// 桌面模块的小显示器轮廓（只装饰标题，不承担状态含义）。
pub(crate) fn monitor_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.rect_stroke(
        Rect::from_center_size(mid + vec2(0.0, -1.0), vec2(13.0, 9.0)),
        1.5,
        s,
        StrokeKind::Inside,
    );
    p.line_segment([mid + vec2(-3.0, 6.0), mid + vec2(3.0, 6.0)], s);
    p.line_segment([mid + vec2(0.0, 3.5), mid + vec2(0.0, 6.0)], s);
}

/// CLI 模块的终端提示符轮廓。
pub(crate) fn terminal_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-6.0, -3.5), mid + vec2(-1.5, 0.0)], s);
    p.line_segment([mid + vec2(-1.5, 0.0), mid + vec2(-6.0, 3.5)], s);
    p.line_segment([mid + vec2(0.5, 3.5), mid + vec2(6.0, 3.5)], s);
}

/// 外部链接的小箭头（指向右上角）。
pub(crate) fn external_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    p.line_segment([mid + vec2(-4.0, 0.0), mid + vec2(-4.0, 4.0)], s);
    p.line_segment([mid + vec2(-4.0, 4.0), mid + vec2(0.0, 4.0)], s);
    p.line_segment([mid + vec2(-1.0, 1.0), mid + vec2(4.0, -4.0)], s);
    p.line_segment([mid + vec2(0.0, -4.0), mid + vec2(4.0, -4.0)], s);
    p.line_segment([mid + vec2(4.0, -4.0), mid + vec2(4.0, 0.0)], s);
}

fn refresh_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    let pts: Vec<Pos2> = (0..10)
        .map(|i| {
            let a = -0.4 + i as f32 * 0.6;
            mid + vec2(a.cos() * 6.0, a.sin() * 6.0 - 0.5)
        })
        .collect();
    for pair in pts.windows(2) {
        p.line_segment([pair[0], pair[1]], s);
    }
    let tip = pts[pts.len() - 1];
    p.line_segment([tip + vec2(-4.0, -1.0), tip], s);
    p.line_segment([tip + vec2(0.0, 4.0), tip], s);
}

pub(crate) fn rule(ui: &mut Ui, p: &Palette, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.divider.color32());
}

pub(crate) fn mascot(ui: &Ui, texture: Option<&TextureId>, rect: Rect, p: &Palette) {
    if let Some(tex) = texture {
        ui.painter().image(
            *tex,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.4, p.accent.color32());
    }
}

/// 自绘按钮，保留与旧 Win32 界面一致的圆角、描边与主/次/静默层级。
pub(crate) fn button(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    label: &str,
    kind: BtnKind,
    enabled: bool,
) -> Response {
    let ink = if !enabled {
        p.disabled.color32()
    } else if kind == BtnKind::Primary {
        p.on_accent.color32()
    } else if matches!(kind, BtnKind::Quiet | BtnKind::Refresh) {
        p.secondary.color32()
    } else {
        p.text.color32()
    };
    let font = fonts.strong(t::BODY.size);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), ink);
    let leading = match kind {
        BtnKind::Add => 20.0,
        BtnKind::Refresh => 20.0,
        _ => 0.0,
    };
    let trailing = match kind {
        BtnKind::Menu | BtnKind::Picker => 18.0,
        _ => 0.0,
    };
    let width = (galley.size().x + 24.0 + leading + trailing).max(44.0);
    let size = vec2(width, 36.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if enabled {
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    } else {
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, false, label));
    }
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let pressed = enabled && resp.is_pointer_button_down_on();
        let body = rect.shrink(2.0);
        let painter = ui.painter();
        match kind {
            BtnKind::Primary => {
                let fill = if !enabled {
                    p.hover.color32()
                } else if pressed {
                    p.accent_pressed.color32()
                } else if hovered {
                    p.accent_hover.color32()
                } else {
                    p.accent.color32()
                };
                painter.rect_filled(body, t::RADIUS, fill);
            }
            BtnKind::Secondary | BtnKind::Add => {
                if pressed {
                    painter.rect_filled(body, t::RADIUS, p.selected.color32());
                } else if hovered {
                    painter.rect_filled(body, t::RADIUS, p.hover.color32());
                }
                painter.rect_stroke(
                    body,
                    t::RADIUS,
                    Stroke::new(1.0, p.outline.color32()),
                    StrokeKind::Inside,
                );
            }
            BtnKind::Picker | BtnKind::Menu => {
                if pressed {
                    painter.rect_filled(body, t::RADIUS, p.selected.color32());
                } else if hovered {
                    painter.rect_filled(body, t::RADIUS, p.hover.color32());
                }
                if kind == BtnKind::Picker {
                    painter.rect_stroke(
                        body,
                        t::RADIUS,
                        Stroke::new(1.0, p.outline.color32()),
                        StrokeKind::Inside,
                    );
                }
            }
            BtnKind::Quiet | BtnKind::Refresh => {
                if pressed {
                    painter.rect_filled(body, t::RADIUS, p.selected.color32());
                } else if hovered {
                    painter.rect_filled(body, t::RADIUS, p.hover.color32());
                }
            }
        }
        let content_w = leading + galley.size().x + trailing;
        let mut x = rect.center().x - content_w / 2.0;
        let cy = rect.center().y;
        if matches!(kind, BtnKind::Add | BtnKind::Refresh) {
            let mid = pos2(x + 9.0, cy);
            if kind == BtnKind::Add {
                let s = Stroke::new(t::GLYPH_STROKE, ink);
                let gp = ui.painter();
                gp.line_segment([mid + vec2(-6.0, 0.0), mid + vec2(7.0, 0.0)], s);
                gp.line_segment([mid + vec2(0.0, -6.0), mid + vec2(0.0, 7.0)], s);
            } else {
                refresh_glyph(ui, mid, ink);
            }
            x += leading;
        }
        ui.painter()
            .galley(pos2(x, cy - galley.size().y / 2.0), galley.clone(), ink);
        if matches!(kind, BtnKind::Menu | BtnKind::Picker) {
            arrow_down(ui, pos2(rect.right() - 16.0, cy), ink);
        }
        if resp.has_focus() && enabled {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                StrokeKind::Inside,
            );
        }
    }
    resp
}

/// 次级文字链接按钮（带外链图标），与普通按钮共用点击/键盘激活与焦点环。
pub(crate) fn link_button(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    label: &str,
    enabled: bool,
) -> Response {
    let ink = if enabled {
        p.secondary.color32()
    } else {
        p.disabled.color32()
    };
    let font = fonts.regular(t::CAPTION.size);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
    let trailing = 14.0;
    let width = (galley.size().x + 16.0 + trailing).max(44.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), sense);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let body = rect.shrink(2.0);
        if enabled && resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(body, t::RADIUS, p.selected.color32());
        } else if enabled && resp.hovered() {
            ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
        }
        let content_w = galley.size().x + 3.0 + trailing;
        let x = rect.center().x - content_w / 2.0;
        let cy = rect.center().y;
        ui.painter()
            .galley(pos2(x, cy - galley.size().y / 2.0), galley.clone(), ink);
        external_glyph(ui, pos2(x + galley.size().x + 3.0 + 6.0, cy), ink);
        if resp.has_focus() && enabled {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                StrokeKind::Inside,
            );
        }
    }
    resp
}

/// 标题栏窗口控制按钮（不进入 Tab 顺序，保留可读名称）。
pub(crate) fn caption_button(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    glyph: u8,
    label: &str,
) -> Response {
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("caption", label)),
        Sense::CLICK,
    );
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(
            rect.shrink(2.0),
            CornerRadius::same(4),
            if resp.is_pointer_button_down_on() {
                p.selected.color32()
            } else {
                p.hover.color32()
            },
        );
    }
    let ink = if resp.hovered() {
        p.text.color32()
    } else {
        p.secondary.color32()
    };
    let c = rect.center();
    match glyph {
        0 => {
            let s = Stroke::new(t::GLYPH_STROKE, ink);
            ui.painter()
                .line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], s);
        }
        1 => {
            ui.painter().rect_stroke(
                Rect::from_center_size(c, vec2(10.0, 10.0)),
                0.0,
                Stroke::new(t::GLYPH_STROKE, ink),
                StrokeKind::Inside,
            );
        }
        3 => {
            // 还原：两个错位的小方框。
            let s = Stroke::new(t::GLYPH_STROKE, ink);
            let painter = ui.painter();
            let a = Rect::from_center_size(c + vec2(-1.5, -1.5), vec2(7.0, 7.0));
            let b = Rect::from_center_size(c + vec2(1.5, 1.5), vec2(7.0, 7.0));
            painter.rect_stroke(a, 0.0, s, StrokeKind::Inside);
            painter.line_segment([b.left_top(), b.right_top()], s);
            painter.line_segment([b.left_top(), b.left_bottom()], s);
            painter.line_segment([b.left_bottom(), b.right_bottom()], s);
            painter.line_segment([b.right_top(), b.right_bottom()], s);
        }
        _ => close_glyph(ui, c, ink),
    }
    resp
}

pub(crate) fn rich(text: impl Into<String>, font: FontId, color: Color32) -> RichText {
    RichText::new(text).font(font).color(color)
}
