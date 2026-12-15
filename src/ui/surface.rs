//! 工作台的底板与静态区。标题、安装状态、空页面和操作回执不伪装为按钮。
use super::{
    draw::{Canvas, columns},
    layout::{Bounds, Layout},
    text,
    tokens::{self as t, Palette},
    view::{self, Mode},
};
use crate::{
    app::{Workbench, types::PlatformState},
    core::model::PlatformId,
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::{HiDpi::GetSystemMetricsForDpi, WindowsAndMessaging::SM_CXVSCROLL},
};

pub(crate) fn paint_view(
    dc: HDC,
    client: &RECT,
    l: &Layout,
    wb: &Workbench,
    p: &Palette,
    dpi: u32,
) {
    let c = Canvas { dc, p, dpi };
    let px = |x| c.px(x);
    let page = Bounds::new(l.rail, 0, client.right, client.bottom);
    c.box_(page, p.surface);
    if l.rail > 0 {
        c.box_(Bounds::new(0, 0, l.rail, client.bottom), p.canvas);
        c.box_(
            Bounds::new(l.rail - px(1), 0, l.rail, client.bottom),
            p.divider,
        );
        c.mascot(px(20), px(20), px(48));
        c.line(
            Bounds::new(px(80), px(16), l.rail, px(48)),
            "栖木",
            t::HEADING,
            p.text,
            DT_LEFT,
        );
        c.line(
            Bounds::new(px(80), px(46), l.rail, px(66)),
            "CaDt Perch",
            t::CAPTION,
            p.secondary,
            DT_LEFT,
        );
        c.line(
            Bounds::new(l.margin, px(80), l.rail, px(108)),
            "平台",
            t::CAPTION,
            p.secondary,
            DT_LEFT,
        );
        if l.platforms
            .last()
            .is_some_and(|last| last.bottom < client.bottom - px(60))
        {
            c.line(
                Bounds::new(
                    l.margin,
                    client.bottom - px(52),
                    l.rail,
                    client.bottom - px(16),
                ),
                &format!("栖木   {}", crate::APP_VERSION),
                t::CAPTION,
                p.secondary,
                DT_LEFT,
            );
        }
    }
    let id = wb.active();
    let mode = view::mode(id);
    let Some(s) = wb.active_state() else { return };
    if l.rail > 0 {
        let title = if c.width(id.label(), t::TITLE) > l.title.width() - px(60) {
            t::HEADING
        } else {
            t::TITLE
        };
        let w = c.width(id.label(), title);
        c.line(l.title, id.label(), title, p.text, DT_LEFT);
        c.line(
            Bounds::new(
                l.title.left + w + px(12),
                l.title.top + px(4),
                l.title.right,
                l.title.bottom,
            ),
            id.edition_label(),
            t::BODY,
            p.secondary,
            DT_LEFT,
        );
    }
    if s.accounts.is_empty() || mode == Mode::Guide {
        return;
    }
    let mut h = l.heading;
    c.rule(Bounds::new(h.left, h.bottom - px(1), h.right, h.bottom));
    if s.accounts.len() as i32 * l.row_height > l.list.height() {
        // SAFETY: 度量来自系统；与原生列表框非客户区的滚动条使用相同 DPI。
        h.right -= unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, dpi) };
    }
    let col = columns(c, h, mode);
    let what = if mode == Mode::Profiles {
        "本机配置"
    } else {
        "本机账号"
    };
    let total = format!("{what}   {}", s.accounts.len());
    c.line(col.name, &total, t::CAPTION, p.secondary, DT_LEFT);
    c.line(
        col.value,
        if mode == Mode::Profiles {
            "上次打开"
        } else if col.narrow {
            "积分 / 签到"
        } else {
            "剩余积分"
        },
        t::CAPTION,
        p.secondary,
        DT_RIGHT,
    );
    c.line(col.check, "今日签到", t::CAPTION, p.secondary, DT_RIGHT);
    c.rule(Bounds::new(
        page.left,
        l.list.bottom,
        page.right,
        l.list.bottom,
    ));
    if let Some(a) = view::selected(s) {
        let rect = l.detail;
        let mid = (rect.top + rect.bottom) / 2;
        let top = Bounds::new(rect.left, rect.top, rect.right, mid);
        let desc = if let Some(b) = s.busy.get(&a.id) {
            view::busy(*b)
        } else if mode == Mode::Profiles {
            "独立配置"
        } else if a.current {
            "当前使用"
        } else {
            "所选账号"
        };
        c.line(top, desc, t::CAPTION, p.secondary, DT_LEFT);
        c.line(
            Bounds::new(rect.left, mid, rect.right, rect.bottom),
            view::label(a),
            t::STRONG,
            p.text,
            DT_LEFT,
        );
    }
}

pub(super) fn description(id: PlatformId, s: &PlatformState) -> String {
    if view::mode(id) == Mode::Guide {
        view::guide(id)
            .iter()
            .map(|(a, b)| format!("{a}：{b}"))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        let (a, b) = view::empty(id, s);
        format!("{a}  {b}")
    }
}

pub(super) fn empty(c: Canvas<'_>, area: Bounds, id: PlatformId, s: &PlatformState) {
    let p = c.p;
    let px = |x| c.px(x);
    c.box_(area, p.surface);
    if view::mode(id) == Mode::Guide {
        let small = area.height() < px(270) || area.width() < px(468);
        let step = if small {
            (area.height() / 3).min(px(64))
        } else {
            px(88)
        };
        let start = area.top + if small { 0 } else { px(24) };
        for (i, (heading, body)) in view::guide(id).iter().enumerate() {
            let y = start + step * i as i32;
            let row = Bounds::new(area.left, y, area.right, y + step);
            if i > 0 {
                c.rule(row)
            }
            let x = row.left + px(if small { 32 } else { 52 });
            let middle = y + step / 2;
            c.line(
                Bounds::new(row.left, y, x, middle),
                &format!("0{}", i + 1),
                t::CAPTION,
                p.secondary,
                DT_LEFT,
            );
            c.line(
                Bounds::new(x, y, row.right, middle),
                heading,
                if small { t::STRONG } else { t::HEADING },
                p.text,
                DT_LEFT,
            );
            c.line(
                Bounds::new(x, middle, row.right, row.bottom),
                body,
                if small { t::CAPTION } else { t::BODY },
                p.secondary,
                DT_LEFT,
            );
        }
        return;
    }
    let (title, desc) = view::empty(id, s);
    let size = if area.height() >= px(232) { px(88) } else { 0 };
    let y = area.top + (area.height() - size - px(82)).max(0) / 2;
    if size > 0 {
        c.mascot((area.left + area.right - size) / 2, y, size);
    }
    let ty = y + size + px(12);
    c.line(
        Bounds::new(area.left, ty, area.right, ty + px(32)),
        title,
        t::HEADING,
        p.text,
        DT_CENTER,
    );
    c.line(
        Bounds::new(area.left, ty + px(36), area.right, ty + px(60)),
        desc,
        t::BODY,
        p.secondary,
        DT_CENTER,
    );
}

pub(super) fn notice(c: Canvas<'_>, r: Bounds, id: PlatformId, state: &PlatformState) {
    let p = c.p;
    c.box_(r, p.surface);
    let (msg, kind) = view::notice(id, state);
    let ink = view::color(kind, p);
    if c.width(&msg, t::CAPTION) <= r.width() {
        c.line(r, &msg, t::CAPTION, ink, DT_LEFT);
        return;
    }
    // SAFETY: DRAWITEM 给出的本次 DC；允许反馈最多换至两行，完整文案同时由原生 STATIC 提供。
    unsafe {
        text::draw_text(
            c.dc,
            &mut r.inset(0, c.px(2)).to_rect(),
            &msg,
            t::CAPTION,
            ink,
            DT_WORDBREAK | DT_END_ELLIPSIS,
            c.dpi,
        );
    }
}
