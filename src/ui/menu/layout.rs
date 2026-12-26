//! 菜单尺寸与布局：主菜单与右侧/左侧二级菜单各自的矩形（同一坐标系）。

use super::super::{
    theme::Fonts,
    tokens::{self as t},
};
use super::Item;
use eframe::egui::{self, Pos2, Rect, Vec2, pos2, vec2};

pub(super) const EDGE: f32 = 6.0;
pub(super) const PAD: f32 = 6.0;
pub(super) const ROW_H: f32 = 36.0;

/// 一列菜单的内容尺寸；`outer_*` 已含内边距，`row_w` 为滚动条预留右侧空间。
#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub(super) width: f32,
    pub(super) row_w: f32,
    pub(super) list_h: f32,
    pub(super) scroll: bool,
    pub(super) outer_w: f32,
    pub(super) outer_h: f32,
}

impl Metrics {
    pub(super) fn size(&self) -> Vec2 {
        vec2(self.outer_w, self.outer_h)
    }
}

pub(super) struct SubLayout {
    /// 展开的二级菜单属于主菜单哪一项。
    pub(super) index: usize,
    pub(super) metrics: Metrics,
    /// 与 `bounds` 同一坐标系下的二级菜单矩形。
    pub(super) rect: Rect,
}

pub(super) struct MenuLayout {
    pub(super) main: Metrics,
    pub(super) main_rect: Rect,
    pub(super) sub: Option<SubLayout>,
}

impl MenuLayout {
    /// 两个面板的并集范围，窗口内回退绘制时用来定位 Area。
    pub(super) fn union_rect(&self) -> Rect {
        match &self.sub {
            Some(sub) => self.main_rect.union(sub.rect),
            None => self.main_rect,
        }
    }
}

pub(super) fn measure(
    ctx: &egui::Context,
    fonts: Fonts,
    items: &[Item],
    max_content_w: f32,
    max_content_h: f32,
) -> Metrics {
    let font = fonts.regular(t::BODY.size);
    let text_w = |text: &str| {
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE))
            .size()
            .x
    };
    let mut width: f32 = 168.0;
    for item in items {
        let label_w = text_w(&item.label);
        let shortcut_w = if item.shortcut.is_empty() {
            0.0
        } else {
            text_w(&item.shortcut) + 16.0
        };
        // 有二级菜单的项在右侧画箭头，给箭头留出位置。
        let arrow_w = if item.is_submenu() { 18.0 } else { 0.0 };
        width = width.max(label_w + shortcut_w + arrow_w + 30.0 + 12.0 + 8.0);
    }
    let width = width.min(360.0).min(max_content_w.max(64.0));
    let full_h = ROW_H * items.len() as f32;
    let list_h = full_h.min(max_content_h.max(ROW_H));
    let scroll = full_h > max_content_h.max(ROW_H) + 0.5;
    Metrics {
        width,
        row_w: if scroll {
            (width - 10.0).max(64.0)
        } else {
            width
        },
        list_h,
        scroll,
        outer_w: width + PAD * 2.0,
        outer_h: list_h + PAD * 2.0,
    }
}

/// 计算主菜单与（若有）二级菜单的位置；`bounds` 与 `anchor` 必须在同一坐标系。
pub(super) fn layout_menu(
    ctx: &egui::Context,
    fonts: Fonts,
    state: &super::State,
    items: &[Item],
    bounds: Rect,
    anchor: Rect,
) -> MenuLayout {
    let max_w = (bounds.width() - EDGE * 2.0 - PAD * 2.0).max(64.0);
    let max_h = (bounds.height() - EDGE * 2.0 - PAD * 2.0).max(ROW_H);
    let main = measure(ctx, fonts, items, max_w, max_h);
    let main_origin = fit_origin(bounds, anchor, main.outer_w, main.outer_h);
    let main_rect = Rect::from_min_size(main_origin, main.size());
    let open = state
        .open
        .filter(|&i| items.get(i).is_some_and(|it| it.enabled && it.is_submenu()));
    let mut sub = None;
    if let Some(index) = open {
        let children = &items[index].children;
        let sm = measure(ctx, fonts, children, max_w, max_h);
        // 与主菜单重叠 1 DIP，接缝只出现一条边框线。
        let overlap = 1.0;
        let right_x = main_rect.right() - overlap;
        let left_x = main_rect.left() - sm.outer_w + overlap;
        let min_x = bounds.left() + EDGE;
        let max_x = (bounds.right() - EDGE - sm.outer_w).max(min_x);
        let sx = if right_x <= max_x {
            right_x
        } else if left_x >= min_x {
            left_x
        } else {
            right_x.clamp(min_x, max_x)
        };
        // 纵向对齐到父项那一行；滚动状态下的偏移未单独扣减，按菜单顶部估算后夹回可见区域。
        let row_top = main_rect.top() + PAD + index as f32 * ROW_H;
        let min_y = bounds.top() + EDGE;
        let max_y = (bounds.bottom() - EDGE - sm.outer_h).max(min_y);
        let sy = row_top.clamp(min_y, max_y);
        sub = Some(SubLayout {
            index,
            metrics: sm,
            rect: Rect::from_min_size(pos2(sx, sy), sm.size()),
        });
    }
    MenuLayout {
        main,
        main_rect,
        sub,
    }
}

/// 菜单原点：优先贴锚点下方左对齐，放不下换到上方；上下都放不下时选空间较大一侧并夹回可见范围。
pub(crate) fn fit_origin(window: Rect, anchor: Rect, width: f32, height: f32) -> Pos2 {
    let min_x = window.left() + EDGE;
    let max_x = (window.right() - EDGE - width).max(min_x);
    let x = anchor.left().clamp(min_x, max_x);
    let min_y = window.top() + EDGE;
    let max_y = (window.bottom() - EDGE - height).max(min_y);
    let gap = 4.0;
    let below = anchor.bottom() + gap;
    let above = anchor.top() - gap - height;
    let y = if below <= max_y {
        below
    } else if above >= min_y {
        above
    } else {
        let space_below = (window.bottom() - EDGE) - below;
        let space_above = (anchor.top() - gap) - (window.top() + EDGE);
        if space_below >= space_above {
            max_y
        } else {
            min_y
        }
    };
    pos2(x, y.clamp(min_y, max_y))
}
