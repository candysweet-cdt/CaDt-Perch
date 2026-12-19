//! 桌面账号额度窗口的进度条展示：宽窗放在右侧额度列，窄窗叠在名称下方。
//! 几何尺寸与行高共用同一组常量，保证绘制与列表分配的高度一致。

use super::Columns;
use crate::ui::{
    theme::Fonts,
    tokens::{self as t, Palette},
    view::{MeterTone, UsageDisplay, UsageMeter},
    widgets,
};
use eframe::egui::{Color32, Painter, Pos2, Rect, Ui, pos2, vec2};

/// 名称 + 副信息两行的统一高度，宽窗与窄窗都用它定位拖拽手柄和额度区。
pub(super) const IDENTITY_H: f32 = 44.0;
const WIDE_PAD_Y: f32 = 16.0;
const WIDE_GAP_Y: f32 = 8.0;
const STACKED_PAD_Y: f32 = 12.0;
const STACKED_TOP_GAP: f32 = 10.0;
const STACKED_META_GAP: f32 = 3.0;
const METER_H: f32 = 17.0;
const BAR_H: f32 = 6.0;
const COL_GAP: f32 = 8.0;
const QUOTA_W: f32 = 340.0;
const LABEL_W: f32 = 48.0;
const PCT_W: f32 = 44.0;
const RESET_W: f32 = 124.0;
const NOTE_GAP: f32 = 4.0;
/// 内容宽低于此值时额度区改到名称下方，避免名称列被右侧额度列挤没。
const SIDE_BY_SIDE_MIN: f32 = 640.0;

/// 内容较窄时上下排布（窄窗，或宽窗但内容区放不下左右两列）。
pub(super) fn stacked(row_width: f32, narrow: bool) -> bool {
    narrow || row_width < SIDE_BY_SIDE_MIN
}

fn notes_height(display: &UsageDisplay) -> f32 {
    if display.notes.is_empty() {
        0.0
    } else {
        NOTE_GAP + display.notes.len() as f32 * METER_H
    }
}

fn wide_quota_height(display: &UsageDisplay) -> f32 {
    let n = display.meters.len() as f32;
    let meters = if n > 0.0 {
        n * METER_H + (n - 1.0) * WIDE_GAP_Y
    } else {
        0.0
    };
    meters + notes_height(display)
}

fn stacked_quota_height(display: &UsageDisplay) -> f32 {
    let n = display.meters.len() as f32;
    let meters = if n > 0.0 {
        n * (METER_H * 2.0 + STACKED_META_GAP) + (n - 1.0) * WIDE_GAP_Y
    } else {
        0.0
    };
    meters + notes_height(display)
}

/// 含额度进度条的行高；`base` 是普通账号行的基准高度。
pub(super) fn row_height(base: f32, row_width: f32, narrow: bool, display: &UsageDisplay) -> f32 {
    let height = if stacked(row_width, narrow) {
        STACKED_PAD_Y * 2.0 + IDENTITY_H + STACKED_TOP_GAP + stacked_quota_height(display)
    } else {
        WIDE_PAD_Y * 2.0 + IDENTITY_H.max(wide_quota_height(display))
    };
    height.max(base)
}

/// 名称与副信息所在矩形；宽窗右侧给额度列留出固定宽度，窄窗占满整行。
pub(super) fn identity_rect(row: Rect, col: &Columns, row_width: f32) -> Rect {
    let inset = if col.narrow { 12.0 } else { 16.0 };
    if stacked(row_width, col.narrow) {
        let top = row.top() + STACKED_PAD_Y;
        Rect::from_min_max(
            pos2(col.name_left, top),
            pos2(row.right() - inset, top + IDENTITY_H),
        )
    } else {
        let right = row.right() - inset - QUOTA_W - 12.0;
        let cy = row.center().y;
        Rect::from_min_max(
            pos2(col.name_left, cy - IDENTITY_H / 2.0),
            pos2(right, cy + IDENTITY_H / 2.0),
        )
    }
}

struct Slot {
    x: f32,
    cy: f32,
    label_w: f32,
    bar_w: f32,
    pct_w: f32,
}

/// 绘制额度窗口进度条、百分比、重置倒计时与附注行；`row_bg` 是当前行底色，用于进度条轨道。
pub(super) fn paint(
    ui: &Ui,
    p: &Palette,
    fonts: Fonts,
    row: Rect,
    col: &Columns,
    display: &UsageDisplay,
    row_bg: Color32,
) {
    let painter = ui.painter();
    let inset = if col.narrow { 12.0 } else { 16.0 };
    let right = row.right() - inset;
    if stacked(row.width(), col.narrow) {
        let avail = (right - col.name_left).max(120.0);
        let bar_w = (avail - LABEL_W - PCT_W - COL_GAP * 2.0).max(40.0);
        let mut y = row.top() + STACKED_PAD_Y + IDENTITY_H + STACKED_TOP_GAP;
        for (i, meter) in display.meters.iter().enumerate() {
            if i > 0 {
                y += WIDE_GAP_Y;
            }
            let slot = Slot {
                x: col.name_left,
                cy: y + METER_H / 2.0,
                label_w: LABEL_W,
                bar_w,
                pct_w: PCT_W,
            };
            meter_line(ui, painter, p, fonts, meter, &slot, row_bg);
            let reset_x = col.name_left + LABEL_W + COL_GAP;
            let reset_w = (right - reset_x).max(40.0);
            reset_line(
                ui,
                painter,
                p,
                fonts,
                meter,
                pos2(reset_x, y + METER_H + STACKED_META_GAP + METER_H / 2.0),
                reset_w,
            );
            y += METER_H * 2.0 + STACKED_META_GAP;
        }
        notes(
            ui,
            painter,
            p,
            fonts,
            display,
            pos2(col.name_left, y),
            right - col.name_left,
        );
    } else {
        let left = right - QUOTA_W;
        let bar_w = QUOTA_W - LABEL_W - PCT_W - RESET_W - COL_GAP * 3.0;
        let mut y = row.center().y - wide_quota_height(display) / 2.0;
        for (i, meter) in display.meters.iter().enumerate() {
            if i > 0 {
                y += WIDE_GAP_Y;
            }
            let slot = Slot {
                x: left,
                cy: y + METER_H / 2.0,
                label_w: LABEL_W,
                bar_w,
                pct_w: PCT_W,
            };
            meter_line(ui, painter, p, fonts, meter, &slot, row_bg);
            let reset_x = left + LABEL_W + COL_GAP + bar_w + COL_GAP + PCT_W + COL_GAP;
            reset_line(
                ui,
                painter,
                p,
                fonts,
                meter,
                pos2(reset_x, y + METER_H / 2.0),
                RESET_W,
            );
            y += METER_H;
        }
        notes(ui, painter, p, fonts, display, pos2(left, y), QUOTA_W);
    }
}

fn meter_line(
    ui: &Ui,
    painter: &Painter,
    p: &Palette,
    fonts: Fonts,
    meter: &UsageMeter,
    slot: &Slot,
    row_bg: Color32,
) {
    let label_ink = p.secondary.color32();
    let label = widgets::elided(
        ui,
        &meter.label,
        fonts.regular(t::CAPTION.size),
        label_ink,
        slot.label_w,
    );
    painter.galley(
        pos2(slot.x, slot.cy - label.size().y / 2.0),
        label,
        label_ink,
    );
    let bar_x = slot.x + slot.label_w + COL_GAP;
    let track = Rect::from_min_size(pos2(bar_x, slot.cy - BAR_H / 2.0), vec2(slot.bar_w, BAR_H));
    painter.rect_filled(
        track,
        BAR_H / 2.0,
        blend(row_bg, p.secondary.color32(), 0.22),
    );
    if let Some(fraction) = meter.fraction
        && fraction > 0.0
    {
        let fill_w = (slot.bar_w * fraction.clamp(0.0, 1.0))
            .max(2.0)
            .min(slot.bar_w);
        painter.rect_filled(
            Rect::from_min_size(track.min, vec2(fill_w, BAR_H)),
            BAR_H / 2.0,
            tone_ink(meter.tone, p),
        );
    }
    let pct_ink = match meter.tone {
        MeterTone::Normal => p.text.color32(),
        MeterTone::Warning => p.warning.color32(),
        MeterTone::Danger => p.danger.color32(),
    };
    let pct_x = bar_x + slot.bar_w + COL_GAP;
    let pct = widgets::elided(
        ui,
        &meter.percent,
        fonts.strong(t::CAPTION.size),
        pct_ink,
        slot.pct_w,
    );
    painter.galley(
        pos2(
            pct_x + slot.pct_w - pct.size().x,
            slot.cy - pct.size().y / 2.0,
        ),
        pct,
        pct_ink,
    );
}

fn reset_line(
    ui: &Ui,
    painter: &Painter,
    p: &Palette,
    fonts: Fonts,
    meter: &UsageMeter,
    left_center: Pos2,
    width: f32,
) {
    let ink = if meter.tone == MeterTone::Danger {
        p.danger.color32()
    } else {
        p.secondary.color32()
    };
    let galley = widgets::elided(ui, &meter.reset, fonts.regular(t::CAPTION.size), ink, width);
    painter.galley(
        pos2(left_center.x, left_center.y - galley.size().y / 2.0),
        galley,
        ink,
    );
}

fn notes(
    ui: &Ui,
    painter: &Painter,
    p: &Palette,
    fonts: Fonts,
    display: &UsageDisplay,
    start: Pos2,
    width: f32,
) {
    if display.notes.is_empty() {
        return;
    }
    let mut y = start.y + NOTE_GAP;
    let ink = p.secondary.color32();
    for line in &display.notes {
        let galley = widgets::elided(ui, line, fonts.regular(t::CAPTION.size), ink, width);
        painter.galley(
            pos2(start.x, y + (METER_H - galley.size().y) / 2.0),
            galley,
            ink,
        );
        y += METER_H;
    }
}

fn tone_ink(tone: MeterTone, p: &Palette) -> Color32 {
    match tone {
        MeterTone::Normal => p.accent.color32(),
        MeterTone::Warning => p.warning.color32(),
        MeterTone::Danger => p.danger.color32(),
    }
}

/// 轨道色：在行底色上混入少量次要文字色，浅深主题与选中底色都不必另设颜色。
fn blend(base: Color32, ink: Color32, mix: f32) -> Color32 {
    let channel = |a: u8, b: u8| {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * mix)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        channel(base.r(), ink.r()),
        channel(base.g(), ink.g()),
        channel(base.b(), ink.b()),
        255,
    )
}
