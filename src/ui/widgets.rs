//! 低频自绘控件：按钮、标题栏按钮、文本裁剪与矢量图形。全部使用 `tokens` 色板。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FocusDirection, FontId, Galley, Key, Modifiers, Pos2,
    Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, TextureId, Ui, Vec2, WidgetInfo,
    pos2, vec2,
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

/// 焦点环只在键盘（Tab / 方向键）移动焦点时绘制。
/// 对话框打开时会把默认焦点放到「取消」，若按 `has_focus` 直接画环，弹层一出现就套一圈描边；
/// 鼠标点击同样不画环。egui 用 `focused_via` 区分来源，`None` 表示 request_focus 或点击。
pub(crate) fn focus_ring(resp: &Response) -> bool {
    resp.has_focus() && !matches!(resp.focused_via(), None | Some(FocusDirection::None))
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

/// 设置入口的齿轮轮廓：8 齿外轮廓 + 中心孔，与其它矢量图形共用线宽。
pub(crate) fn settings_glyph(ui: &Ui, mid: Pos2, ink: Color32) {
    let s = Stroke::new(t::GLYPH_STROKE, ink);
    let p = ui.painter();
    let pts: Vec<Pos2> = (0..16)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::TAU / 16.0;
            let radius = if i % 2 == 0 { 7.6 } else { 5.6 };
            mid + vec2(angle.cos() * radius, angle.sin() * radius)
        })
        .collect();
    for pair in pts.windows(2) {
        p.line_segment([pair[0], pair[1]], s);
    }
    p.line_segment([pts[pts.len() - 1], pts[0]], s);
    p.circle_stroke(mid, 2.3, s);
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

/// 图标位与箭头占用的左右留白。
fn button_padding(kind: BtnKind) -> (f32, f32) {
    let leading = match kind {
        BtnKind::Add | BtnKind::Refresh => 20.0,
        _ => 0.0,
    };
    let trailing = match kind {
        BtnKind::Menu | BtnKind::Picker => 18.0,
        _ => 0.0,
    };
    (leading, trailing)
}

/// 按钮外框尺寸规则；`button` 与 [`button_size`] 共用，避免两处算出的宽度不一致。
fn button_extent(kind: BtnKind, text_width: f32) -> Vec2 {
    let (leading, trailing) = button_padding(kind);
    vec2((text_width + 24.0 + leading + trailing).max(44.0), 36.0)
}

/// 量出 `button` 将占用的尺寸，不绘制也不占位；给同一行的其它控件预留宽度时用。
pub(crate) fn button_size(ui: &Ui, fonts: Fonts, label: &str, kind: BtnKind) -> Vec2 {
    let text = ui.painter().layout_no_wrap(
        label.to_owned(),
        fonts.strong(t::BODY.size),
        Color32::PLACEHOLDER,
    );
    button_extent(kind, text.size().x)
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
    let (leading, trailing) = button_padding(kind);
    let size = button_extent(kind, galley.size().x);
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
        if enabled && focus_ring(&resp) {
            // 主按钮底色就是松针绿，同色焦点环看不见；主按钮改用与按钮文字同色的环。
            let ring = if kind == BtnKind::Primary {
                p.on_accent.color32()
            } else {
                p.focus.color32()
            };
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, ring),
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
        if enabled && focus_ring(&resp) {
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

/// 仅含矢量图标的方形按钮（如侧栏头部的设置入口）。悬停、按下与当前页用底色区分，
/// 键盘聚焦时绘制焦点环；可访问角色为 Button，`label` 同时作为可访问名称。
pub(crate) fn icon_button(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    active: bool,
    label: &str,
    draw: impl FnOnce(&Ui, Pos2, Color32),
) -> Response {
    let resp = ui.interact(
        rect,
        ui.make_persistent_id(("icon-button", label)),
        Sense::click(),
    );
    let accessible = if active {
        format!("{label}，当前页面")
    } else {
        label.to_owned()
    };
    resp.widget_info(move || WidgetInfo::selected(Role::Button, true, active, &accessible));
    if ui.is_rect_visible(rect) {
        let body = rect.shrink(2.0);
        if resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(body, t::RADIUS, p.selected.color32());
        } else if resp.hovered() || active {
            let fill = if resp.hovered() {
                p.hover.color32()
            } else {
                p.selected.color32()
            };
            ui.painter().rect_filled(body, t::RADIUS, fill);
        }
        let ink = if active {
            p.accent.color32()
        } else if resp.hovered() {
            p.text.color32()
        } else {
            p.secondary.color32()
        };
        draw(ui, rect.center(), ink);
        if focus_ring(&resp) {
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

/// 还原图标的几何：前框（左下）完整绘制，后框（右上）只返回未被前框遮住的边段。
/// 整体包围盒与最大化方框一样是 10×10，切换时图标不跳动。
fn restore_geometry(c: Pos2) -> (Rect, [[Pos2; 2]; 4]) {
    let front = Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(7.0, 7.0));
    let back = Rect::from_center_size(c + vec2(1.5, -1.5), vec2(7.0, 7.0));
    let edges = [
        [back.left_top(), back.right_top()],
        [back.right_top(), back.right_bottom()],
        // 后框左边只露出前框上沿以上的一段，下边只露出前框右侧的一段。
        [back.left_top(), pos2(back.left(), front.top())],
        [pos2(front.right(), back.bottom()), back.right_bottom()],
    ];
    (front, edges)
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
        // 命中区是整条标题栏高（t::TITLEBAR），高亮只取中间扁条：铺满会变成竖长方形，
        // 与 Windows 窗控按钮的观感不一致。
        let pad_y = ((rect.height() - t::CAPTION_HIGHLIGHT) / 2.0).max(0.0);
        ui.painter().rect_filled(
            rect.shrink2(vec2(2.0, pad_y)),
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
            // 还原：前框在左下、后框在右上（与系统窗控方向一致）；后框只画露出的边段，
            // 不让后框线条穿过前框内部形成交叉。
            let s = Stroke::new(t::GLYPH_STROKE, ink);
            let painter = ui.painter();
            let (front, back_edges) = restore_geometry(c);
            for [a, b] in back_edges {
                painter.line_segment([a, b], s);
            }
            painter.rect_stroke(front, 0.0, s, StrokeKind::Inside);
        }
        _ => close_glyph(ui, c, ink),
    }
    resp
}

pub(crate) fn rich(text: impl Into<String>, font: FontId, color: Color32) -> RichText {
    RichText::new(text).font(font).color(color)
}

/// 自绘复选框：方框 + 勾选标记 + 文字标签。鼠标点击或聚焦后 Enter/空格切换，
/// 可访问角色为 CheckBox，并带勾选状态。返回的 `Response` 由调用方用 [`activated`] 判断切换。
pub(crate) fn checkbox(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    checked: bool,
    label: &str,
) -> Response {
    let box_side = 18.0;
    let gap = t::SPACE[2];
    // 悬停底色要包住方框与整段文字：左侧留 6 DIP，文字后留 10 DIP。
    let inset_left = 6.0;
    let inset_right = 10.0;
    let font = fonts.regular(t::BODY.size);
    let ink = p.text.color32();
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
    let width = inset_left + box_side + gap + galley.size().x + inset_right;
    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(44.0), 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, checked, label));
    if ui.is_rect_visible(rect) {
        if resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, t::RADIUS, p.selected.color32());
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, t::RADIUS, p.hover.color32());
        }
        let box_rect = Rect::from_min_size(
            pos2(rect.left() + inset_left, rect.center().y - box_side / 2.0),
            vec2(box_side, box_side),
        );
        if checked {
            ui.painter()
                .rect_filled(box_rect, t::RADIUS - 4, p.accent.color32());
            check(ui, box_rect.center(), p.on_accent.color32());
        } else {
            ui.painter()
                .rect_filled(box_rect, t::RADIUS - 4, p.surface.color32());
            ui.painter().rect_stroke(
                box_rect,
                t::RADIUS - 4,
                Stroke::new(1.0, p.outline.color32()),
                StrokeKind::Inside,
            );
        }
        ui.painter().galley(
            pos2(
                box_rect.right() + gap,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            ink,
        );
        if focus_ring(&resp) {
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

/// 自绘开关（toggle）：胶囊轨道 + 圆形滑块，打开时滑块在右、轨道用主色。
/// `enabled` 为假时只降饱和呈现、不响应点击。可访问角色为 Switch，读屏名称取 `label`；
/// 返回的 `Response` 由调用方用 [`activated`] 判断切换。
pub(crate) fn switch(ui: &mut Ui, p: &Palette, on: bool, enabled: bool, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(46.0, 26.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, on, label));
    if ui.is_rect_visible(rect) {
        let radius = rect.height() / 2.0;
        // 悬停/按压时只在开关周围铺一圈浅底，提示可点的是开关本身而不是整行。
        if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
            ui.painter()
                .rect_filled(rect.expand(3.0), radius + 3.0, p.selected.color32());
        }
        let (track, knob) = if !enabled {
            (
                if on {
                    p.disabled.color32()
                } else {
                    p.divider.color32()
                },
                p.surface.color32(),
            )
        } else if on {
            (p.accent.color32(), p.on_accent.color32())
        } else {
            (p.outline.color32(), p.on_accent.color32())
        };
        ui.painter().rect_filled(rect, radius, track);
        let diameter = rect.height() - 6.0;
        let x = if on {
            rect.right() - 3.0 - diameter
        } else {
            rect.left() + 3.0
        };
        ui.painter().circle_filled(
            pos2(x + diameter / 2.0, rect.center().y),
            diameter / 2.0,
            knob,
        );
        if enabled && focus_ring(&resp) {
            // 打开时轨道就是主色，同色环看不见；改用与滑块同色的环。
            let ring = if on {
                p.on_accent.color32()
            } else {
                p.focus.color32()
            };
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                radius,
                Stroke::new(t::FOCUS_WIDTH, ring),
                StrokeKind::Inside,
            );
        }
    }
    resp
}

/// 账号选择胶囊的固定留白与尺寸：左 10 + 方框 18 + 间距 8 + 文字 + 右 14，高 32。
const CHIP_INSET_LEFT: f32 = 10.0;
const CHIP_BOX: f32 = 18.0;
const CHIP_GAP: f32 = 8.0;
const CHIP_INSET_RIGHT: f32 = 14.0;
const CHIP_HEIGHT: f32 = 32.0;

/// 量出 [`check_chip`] 将占用的尺寸，不绘制也不占位；同一行右侧列按最宽的胶囊预留宽度。
pub(crate) fn check_chip_size(ui: &Ui, fonts: Fonts, label: &str) -> Vec2 {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        fonts.regular(t::BODY.size),
        Color32::PLACEHOLDER,
    );
    vec2(
        CHIP_INSET_LEFT + CHIP_BOX + CHIP_GAP + galley.size().x + CHIP_INSET_RIGHT,
        CHIP_HEIGHT,
    )
}

/// 自绘账号选择胶囊：圆角边框 + 复选框 + 名称，选中时边框与文字用主色。
/// 可访问角色为 CheckBox；返回的 `Response` 由调用方用 [`activated`] 判断切换。
pub(crate) fn check_chip(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    checked: bool,
    label: &str,
) -> Response {
    let size = check_chip_size(ui, fonts, label);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, checked, label));
    if ui.is_rect_visible(rect) {
        let radius = rect.height() / 2.0;
        let (edge, ink) = if checked {
            (p.accent.color32(), p.accent.color32())
        } else {
            (p.outline.color32(), p.text.color32())
        };
        let fill = if resp.is_pointer_button_down_on() {
            p.selected.color32()
        } else if resp.hovered() {
            p.hover.color32()
        } else {
            p.surface.color32()
        };
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, edge), StrokeKind::Inside);
        let box_rect = Rect::from_min_size(
            pos2(
                rect.left() + CHIP_INSET_LEFT,
                rect.center().y - CHIP_BOX / 2.0,
            ),
            vec2(CHIP_BOX, CHIP_BOX),
        );
        if checked {
            ui.painter()
                .rect_filled(box_rect, t::RADIUS - 4, p.accent.color32());
            check(ui, box_rect.center(), p.on_accent.color32());
        } else {
            ui.painter()
                .rect_filled(box_rect, t::RADIUS - 4, p.surface.color32());
            ui.painter().rect_stroke(
                box_rect,
                t::RADIUS - 4,
                Stroke::new(1.0, p.outline.color32()),
                StrokeKind::Inside,
            );
        }
        let galley =
            ui.painter()
                .layout_no_wrap(label.to_owned(), fonts.regular(t::BODY.size), ink);
        ui.painter().galley(
            pos2(
                box_rect.right() + CHIP_GAP,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            ink,
        );
        if focus_ring(&resp) {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                radius,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                StrokeKind::Inside,
            );
        }
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tokens::LIGHT;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, RawInput, Shape};

    #[test]
    fn checkbox_bounds_cover_box_and_label() {
        let ctx = Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 80.0))),
                ..Default::default()
            },
            |ui| {
                let resp = checkbox(ui, &LIGHT, fonts, true, "账号联系方式脱敏");
                rect = resp.rect;
            },
        );
        out.textures_delta.clear();
        let (pos, size) = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(text) => Some((text.pos, text.galley.size())),
                _ => None,
            })
            .expect("应绘制标签文字");
        // 悬停/焦点底色与命中区必须完整包住标签，不能出现文字溢出底色的情况。
        assert!(pos.x >= rect.left() + 6.0, "文字起点应在方框右侧");
        assert!(
            pos.x + size.x <= rect.right() - 8.0,
            "标签文字超出控件命中区：text_right={} rect_right={}",
            pos.x + size.x,
            rect.right()
        );
        assert!(pos.y >= rect.top() && pos.y + size.y <= rect.bottom());
    }

    #[test]
    fn chip_bounds_cover_box_and_label() {
        let ctx = Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 80.0))),
                ..Default::default()
            },
            |ui| {
                rect = check_chip(ui, &LIGHT, fonts, true, "oraskyc@hotmail.com").rect;
            },
        );
        out.textures_delta.clear();
        let (pos, size) = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(text) => Some((text.pos, text.galley.size())),
                _ => None,
            })
            .expect("应绘制标签文字");
        assert!(
            pos.x >= rect.left() + CHIP_INSET_LEFT + CHIP_BOX + CHIP_GAP - 0.5,
            "文字起点应在方框右侧"
        );
        assert!(
            pos.x + size.x <= rect.right() - CHIP_INSET_RIGHT + 0.5,
            "标签文字超出胶囊：text_right={} rect_right={}",
            pos.x + size.x,
            rect.right()
        );
        assert!(pos.y >= rect.top() && pos.y + size.y <= rect.bottom());
    }

    #[test]
    fn icon_button_click_activates() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(36.0, 36.0));
        let pos = rect.center();
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let run = |events: Vec<Event>| -> bool {
            let mut clicked = false;
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(120.0, 80.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let resp = icon_button(ui, &LIGHT, rect, false, "设置", settings_glyph);
                    clicked = activated(ui, &resp);
                },
            );
            out.textures_delta.clear();
            clicked
        };
        assert!(!run(vec![]));
        assert!(!run(vec![Event::PointerMoved(pos), click(true)]));
        assert!(run(vec![click(false)]));
    }

    #[test]
    fn restore_glyph_matches_maximize_box_and_keeps_back_edges_out_of_front() {
        let c = pos2(40.0, 40.0);
        let (front, edges) = restore_geometry(c);
        // 前框在左下，整体仍落在与最大化方框相同的 10×10 包围盒里。
        assert!(front.center().x < c.x && front.center().y > c.y);
        assert!((front.left() - (c.x - 5.0)).abs() < 0.01);
        assert!((front.bottom() - (c.y + 5.0)).abs() < 0.01);
        for [a, b] in edges {
            assert!(a.y >= c.y - 5.0 - 0.01 && a.y <= c.y + 5.0 + 0.01);
            assert!(a.x >= c.x - 5.0 - 0.01 && a.x <= c.x + 5.0 + 0.01);
            assert!(b.y >= c.y - 5.0 - 0.01 && b.y <= c.y + 5.0 + 0.01);
            assert!(b.x >= c.x - 5.0 - 0.01 && b.x <= c.x + 5.0 + 0.01);
            // 后框边段（含中点）不能落进前框内部，否则线条会穿过前框。
            for p in [a, b, pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)] {
                let inside_x = p.x > front.left() + 0.01 && p.x < front.right() - 0.01;
                let inside_y = p.y > front.top() + 0.01 && p.y < front.bottom() - 0.01;
                assert!(!(inside_x && inside_y), "后框边段伸入前框内部：{p:?}");
            }
        }
    }

    #[test]
    fn switch_knob_moves_to_the_right_when_on() {
        fn knob_center(on: bool) -> f32 {
            let ctx = Context::default();
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(120.0, 60.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = switch(ui, &LIGHT, on, true, "自动预热 5h 窗口");
                },
            );
            out.textures_delta.clear();
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Circle(circle) => Some(circle.center.x),
                    _ => None,
                })
                .expect("应绘制滑块")
        }
        let off = knob_center(false);
        let on = knob_center(true);
        assert!(off < 23.0, "关闭时滑块应在左半：{off}");
        assert!(on > 23.0, "打开时滑块应在右半：{on}");
    }
}
