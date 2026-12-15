//! GDI 只消费当前帧的设备上下文。画布、焦点、表格列和原生按钮共用同一套度量。
use super::{
    layout::Bounds,
    text,
    tokens::{self as t, Ink, Palette, Scale, Type},
    view::{self, Mode},
};
use crate::{
    app::types::{BusyKind, NoticeKind, StatusView},
    core::model::{Account, PlatformId},
};
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx},
};

#[derive(Clone, Copy)]
pub(super) struct Canvas<'a> {
    pub dc: HDC,
    pub p: &'a Palette,
    pub dpi: u32,
}
impl Canvas<'_> {
    pub fn px(&self, x: i32) -> i32 {
        Scale::new(self.dpi).px(x)
    }
    pub fn box_(&self, r: Bounds, ink: Ink) {
        // SAFETY: 仅在创建此 Canvas 的同步绘制回调中使用借来的 DC。
        if !r.is_empty() {
            unsafe { text::fill(self.dc, &r.to_rect(), ink) }
        }
    }
    pub fn round(&self, r: Bounds, radius: i32, ink: Ink) {
        // SAFETY: 形状在当前 DC 绘制完即释放。
        if !r.is_empty() {
            unsafe { text::fill_rounded(self.dc, &r.to_rect(), self.px(radius), ink) }
        }
    }
    pub fn stroke(&self, r: Bounds, ink: Ink, w: i32) {
        // SAFETY: 描边不持有传入的 DC。
        if !r.is_empty() {
            unsafe {
                text::stroke_rounded(self.dc, &r.to_rect(), self.px(t::RADIUS), ink, self.px(w))
            }
        }
    }
    pub fn line(&self, r: Bounds, txt: &str, ty: Type, ink: Ink, align: u32) {
        // SAFETY: 文字只写入给定矩形；不解析快捷键和控制标记。
        if !r.is_empty() {
            unsafe {
                text::draw_text(
                    self.dc,
                    &mut r.to_rect(),
                    txt,
                    ty,
                    ink,
                    align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    self.dpi,
                )
            }
        }
    }
    pub fn width(&self, txt: &str, ty: Type) -> i32 {
        // SAFETY: 只度量本回调内的字符串。
        unsafe { text::measure_width(self.dc, txt, ty, self.dpi) }
    }
    pub fn mascot(&self, x: i32, y: i32, size: i32) {
        // SAFETY: 窗口线程借用现有资源图标，不销毁或修改它。
        unsafe {
            DrawIconEx(
                self.dc,
                x,
                y,
                crate::icon(size),
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
        }
    }
    pub fn rule(&self, r: Bounds) {
        self.box_(
            Bounds::new(r.left, r.top, r.right, r.top + self.px(1)),
            self.p.divider,
        )
    }
    fn path(&self, x: i32, y: i32, points: &[(i32, i32)], ink: Ink) {
        let pts: Vec<_> = points
            .iter()
            .map(|(a, b)| POINT {
                x: x + self.px(*a),
                y: y + self.px(*b),
            })
            .collect();
        // SAFETY: 点数组在 Polyline 期间有效，释放画笔前先换回旧画笔。
        unsafe {
            let pen = CreatePen(PS_SOLID, self.px(2), ink.color_ref());
            if !pen.is_null() {
                let old = SelectObject(self.dc, pen);
                Polyline(self.dc, pts.as_ptr(), pts.len() as i32);
                SelectObject(self.dc, old);
                DeleteObject(pen);
            }
        }
    }
    pub fn focus(&self, b: Bounds) {
        self.stroke(
            b.inset(self.px(1), self.px(1)),
            self.p.focus,
            t::FOCUS_WIDTH,
        )
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct ButtonState {
    pub disabled: bool,
    pub pressed: bool,
    pub focused: bool,
    pub hot: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Primary,
    Secondary,
    Quiet,
    Add,
    Refresh,
    Picker,
    Menu,
}

pub(super) fn button(
    c: Canvas<'_>,
    r: Bounds,
    b: Bounds,
    label: &str,
    style: Style,
    s: ButtonState,
) {
    let p = c.p;

    let primary = style == Style::Primary;
    let active = s.pressed || s.hot;
    c.box_(r, p.surface);
    let mut ink = if matches!(style, Style::Quiet | Style::Refresh) {
        p.secondary
    } else {
        p.text
    };
    if s.disabled {
        ink = p.disabled;
        if primary {
            c.round(b, t::RADIUS, p.hover)
        }
    } else if primary {
        c.round(
            b,
            t::RADIUS,
            if s.pressed {
                p.accent_pressed
            } else if s.hot {
                p.accent_hover
            } else {
                p.accent
            },
        );
        ink = p.on_accent;
    } else {
        if active || style == Style::Picker {
            c.round(b, t::RADIUS, if s.pressed { p.selected } else { p.hover });
        }
        if matches!(style, Style::Secondary | Style::Add | Style::Picker) {
            c.stroke(b, p.outline, 1);
        }
    }
    let mid = (b.bottom + b.top) / 2;
    let mut area = b;
    let marks = b.width() > c.width(label, t::BODY) + c.px(28);
    if matches!(style, Style::Menu | Style::Picker) {
        c.path(b.right - c.px(16), mid, &[(-4, -2), (0, 2), (4, -2)], ink);
        area.right -= c.px(20);
    } else if marks && matches!(style, Style::Add | Style::Refresh) {
        let x = b.left + (b.width() - c.width(label, t::BODY) - c.px(22)) / 2 + c.px(7);
        if style == Style::Add {
            c.path(x, mid, &[(-6, 0), (7, 0)], ink);
            c.path(x, mid, &[(0, -6), (0, 7)], ink);
        } else {
            c.path(
                x,
                mid,
                &[
                    (5, 2),
                    (4, 4),
                    (1, 6),
                    (-2, 6),
                    (-5, 4),
                    (-6, 1),
                    (-6, -2),
                    (-4, -5),
                    (-1, -6),
                    (2, -6),
                    (5, -3),
                ],
                ink,
            );
            c.path(x, mid, &[(1, -2), (5, -2), (5, -7)], ink);
        }
        area.left += c.px(22);
    }
    c.line(area, label, t::BODY, ink, DT_CENTER);
    if s.focused && !s.disabled {
        c.focus(r);
    }
}

pub(super) fn platform(c: Canvas<'_>, r: Bounds, id: PlatformId, active: bool, s: ButtonState) {
    let p = c.p;
    let b = r.inset(c.px(4), c.px(4));
    c.box_(r, p.canvas);
    if active || s.hot || s.pressed {
        c.round(
            b,
            t::RADIUS,
            if active || s.pressed {
                p.selected
            } else {
                p.hover
            },
        )
    }
    let ink = if active && p.selected != p.surface {
        p.accent
    } else {
        p.text
    };
    let cy = (b.top + b.bottom) / 2;
    if active {
        c.box_(
            Bounds::new(
                b.left + c.px(2),
                cy - c.px(9),
                b.left + c.px(5),
                cy + c.px(9),
            ),
            ink,
        );
    }
    let begin = b.left + c.px(16);
    c.line(
        Bounds::new(begin, b.top, b.right - c.px(54), b.bottom),
        id.label(),
        if active { t::STRONG } else { t::BODY },
        ink,
        DT_LEFT,
    );
    c.line(
        b.inset(c.px(12), 0),
        id.edition_label(),
        t::CAPTION,
        if active { ink } else { p.secondary },
        DT_RIGHT,
    );
    if s.focused {
        c.focus(r)
    }
}

pub(super) struct Columns {
    pub name: Bounds,
    pub value: Bounds,
    pub check: Bounds,
    pub narrow: bool,
}
pub(super) fn columns(c: Canvas<'_>, r: Bounds, mode: Mode) -> Columns {
    let narrow = r.width() < c.px(480);
    let b = r.inset(c.px(if narrow { 12 } else { 16 }), 0);
    let check = if mode == Mode::Accounts && !narrow {
        Bounds::new(b.right - c.px(106), b.top, b.right, b.bottom)
    } else {
        Bounds::default()
    };
    let right = if !check.is_empty() {
        check.left - c.px(24)
    } else {
        b.right
    };
    let value = Bounds::new(
        right - c.px(if narrow { 100 } else { 124 }),
        b.top,
        right,
        b.bottom,
    );
    Columns {
        name: Bounds::new(b.left, b.top, value.left - c.px(8), b.bottom),
        value,
        check,
        narrow,
    }
}

pub(super) struct Row<'a> {
    pub account: &'a Account,
    pub status: Option<&'a StatusView>,
    pub busy: Option<BusyKind>,
    pub selected: bool,
    pub focused: bool,
    pub mode: Mode,
}

pub(super) fn row(c: Canvas<'_>, b: Bounds, r: Row<'_>) {
    let p = c.p;
    let a = r.account;
    let hi = p.surface == p.selected;
    let accent = if hi { p.text } else { p.accent };
    c.box_(b, p.surface);
    if r.selected {
        c.round(b.inset(0, c.px(2)), t::RADIUS, p.selected);
        c.box_(
            Bounds::new(
                b.left + c.px(4),
                b.top + c.px(12),
                b.left + c.px(7),
                b.bottom - c.px(12),
            ),
            accent,
        );
    } else {
        c.rule(Bounds::new(
            b.left + c.px(16),
            b.bottom - c.px(1),
            b.right - c.px(16),
            b.bottom,
        ));
    }
    let Columns {
        mut name,
        value,
        check,
        narrow,
    } = columns(c, b, r.mode);
    let cy = (b.top + b.bottom) / 2;
    let top = |mut x: Bounds| {
        x.top = cy - c.px(21);
        x.bottom = cy + c.px(1);
        x
    };
    let sub = |mut x: Bounds| {
        x.top = cy + c.px(1);
        x.bottom = cy + c.px(21);
        x
    };
    if !narrow {
        let side = c.px(16);
        let avatar = Bounds::new(name.left, cy - side, name.left + side * 2, cy + side);
        let bg = if r.selected && !hi { p.accent } else { p.hover };
        c.round(avatar, t::GLYPH, bg);
        let initial = view::label(a)
            .chars()
            .find(|ch| ch.is_alphanumeric())
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_else(|| "·".into());
        c.line(
            avatar,
            &initial,
            t::STRONG,
            if r.selected && !hi {
                p.on_accent
            } else {
                p.secondary
            },
            DT_CENTER,
        );
        name.left += 2 * side + c.px(12);
    }
    let mut title = top(name);
    let marked = a.current && r.mode == Mode::Accounts;
    let label = view::label(a);
    if marked {
        let txt = if narrow { "当前" } else { "当前使用" };
        let span = c.width(txt, t::CAPTION) + c.px(14);
        let x = (title.left + c.width(label, t::STRONG) + c.px(8)).min(title.right - span);
        let badge = Bounds::new(x, title.top + c.px(1), x + span, title.bottom - c.px(1));
        c.round(
            badge,
            t::RADIUS,
            if r.selected { p.surface } else { p.selected },
        );
        c.line(badge, txt, t::CAPTION, accent, DT_CENTER);
        title.right = x - c.px(6);
    }
    c.line(title, label, t::STRONG, p.text, DT_LEFT);
    let desc = if let Some(op) = r.busy {
        view::busy(op)
    } else if r.mode == Mode::Profiles {
        "独立终端配置"
    } else if a.detail.trim().is_empty() {
        "未提供联系方式"
    } else {
        &a.detail
    };
    c.line(sub(name), desc, t::CAPTION, p.secondary, DT_LEFT);
    if r.mode == Mode::Profiles {
        c.line(value, &view::last_opened(a), t::BODY, p.secondary, DT_RIGHT);
    } else {
        let (amount, kind) = view::credits(r.status);
        let ink = if kind == NoticeKind::Info {
            p.text
        } else {
            view::color(kind, p)
        };
        let when = view::timestamp(r.status);
        c.line(
            if narrow || !when.is_empty() {
                top(value)
            } else {
                value
            },
            &amount,
            t::STRONG,
            ink,
            DT_RIGHT,
        );
        if !narrow {
            c.line(sub(value), &when, t::CAPTION, p.secondary, DT_RIGHT);
        }
        let checkin = view::checkin(r.status);
        let checkin_ink = if checkin == "可领取" {
            accent
        } else {
            p.secondary
        };
        c.line(
            if narrow { sub(value) } else { check },
            checkin,
            if narrow { t::CAPTION } else { t::BODY },
            checkin_ink,
            DT_RIGHT,
        );
    }
    if r.focused {
        c.focus(b.inset(c.px(2), c.px(2)))
    }
}
