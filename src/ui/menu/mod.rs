//! 自绘弹出菜单：在独立无边框小窗中显示（可超出主窗口），主窗口铺全屏遮罩阻断下层输入；
//! 支持一级菜单项中的二级菜单（悬停、点击或方向键展开）。无法使用多视口的后端/测试环境
//! 退回主窗口内绘制。

mod layout;
mod render;

use super::{theme::Fonts, tokens::Palette};
use eframe::egui::{
    self, Id, Key, Order, Rect, Sense, UiBuilder, ViewportBuilder, ViewportCommand, ViewportId,
    WindowLevel, pos2,
};
use layout::layout_menu;
use render::render_layout;

#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub id: u32,
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    pub selected: bool,
    /// 非空表示这是一个二级菜单的父项，子项只能是一层叶子项。
    children: Vec<Item>,
}

impl Item {
    pub fn new(id: u32, raw: &str, enabled: bool, selected: bool) -> Self {
        let (label, shortcut) = match raw.split_once("  ") {
            Some((label, shortcut)) => (
                label.trim_end().to_string(),
                shortcut.trim_start().to_string(),
            ),
            None => (raw.to_string(), String::new()),
        };
        Self {
            id,
            label,
            shortcut,
            enabled,
            selected,
            children: Vec::new(),
        }
    }

    /// 二级菜单：点击/悬停父项展开 `children`，父项本身不触发动作。
    pub fn submenu(label: &str, enabled: bool, children: Vec<Item>) -> Self {
        Self {
            id: 0,
            label: label.to_string(),
            shortcut: String::new(),
            enabled,
            selected: false,
            children,
        }
    }

    fn is_submenu(&self) -> bool {
        !self.children.is_empty()
    }

    /// 只读视图：供测试/调用方检查分组后的子项。
    #[cfg(test)]
    pub fn children(&self) -> &[Item] {
        &self.children
    }
}

pub(crate) struct State {
    pub anchor: Rect,
    /// 主菜单当前键盘高亮项。
    pub active: Option<usize>,
    /// 主菜单当前悬停项。
    pub hover: Option<usize>,
    /// 当前展开的二级菜单属于主菜单哪一项；None 表示未展开。
    pub(crate) open: Option<usize>,
    /// 二级菜单当前键盘高亮项。
    pub(crate) sub_active: Option<usize>,
    /// 二级菜单当前悬停项。
    pub(crate) sub_hover: Option<usize>,
    /// 键盘焦点是否已进入二级菜单（方向键左右切换层级）。
    pub(crate) focus_sub: bool,
    /// 独立弹窗曾经获得过焦点：只有先聚焦过，失焦才视为“点到别处/别的程序”并收起。
    pub(crate) was_focused: bool,
    /// 主菜单弹窗首帧先隐藏创建、绘制完成后才显示，避免窗口出现白闪。
    pub(crate) revealed: bool,
    /// 二级菜单弹窗首帧隐藏创建标记。
    pub(crate) sub_revealed: bool,
    /// `sub_revealed` 对应的二级菜单项；切换二级菜单时重置为隐藏创建。
    pub(crate) sub_revealed_for: Option<usize>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            anchor: Rect::NOTHING,
            active: None,
            hover: None,
            open: None,
            sub_active: None,
            sub_hover: None,
            focus_sub: false,
            was_focused: false,
            revealed: false,
            sub_revealed: false,
            sub_revealed_for: None,
        }
    }
}

pub(crate) enum Outcome {
    Stay,
    Choose(u32),
    Dismiss,
}

/// 打开菜单时在渲染主界面前就先消费掉的按键，避免被哪些仍持有焦点的按钮重复处理。
#[derive(Clone, Copy, Default)]
pub(crate) struct Keys {
    pub escape: bool,
    pub enter: bool,
    pub space: bool,
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub home: bool,
    pub end: bool,
}

/// 显示菜单：主窗口只画遮罩（点击外部收起）；菜单本体由独立弹窗视口绘制，
/// 可超出主窗口边界但仍夹在屏幕工作区内。
pub(crate) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    window: Rect,
    keys: Keys,
) -> Outcome {
    if items.is_empty() {
        return Outcome::Dismiss;
    }
    // 二级菜单展开时 Esc 先收起二级菜单，由渲染层处理；没有二级菜单才直接关掉整个菜单。
    if keys.escape && state.open.is_none() {
        return Outcome::Dismiss;
    }
    let backdrop = egui::Area::new(Id::unique("perch-menu-backdrop"))
        .order(Order::Foreground)
        .fixed_pos(window.min)
        .constrain(false)
        .show(ctx, |ui| {
            let (_, response) = ui.allocate_exact_size(window.size(), Sense::click());
            response
        });
    if backdrop.inner.clicked() {
        return Outcome::Dismiss;
    }
    if ctx.embed_viewports() {
        show_in_window(ctx, p, fonts, state, items, window, keys)
    } else {
        show_popup(ctx, p, fonts, state, items, window, keys)
    }
}

/// 无法创建独立窗口时的退路：在主窗口内绘制，并限制在窗口范围内。
fn show_in_window(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    window: Rect,
    keys: Keys,
) -> Outcome {
    let anchor = state.anchor;
    let layout = layout_menu(ctx, fonts, state, items, window, anchor);
    let origin = layout.union_rect().min;
    let mut outcome = Outcome::Stay;
    egui::Area::new(Id::unique("perch-menu"))
        .order(Order::Tooltip)
        .fixed_pos(origin)
        .constrain(false)
        .show(ctx, |ui| {
            outcome = render_layout(
                ui,
                p,
                fonts,
                state,
                items,
                &layout,
                keys,
                true,
                render::Part::All,
                pos2(0.0, 0.0),
            );
        });
    outcome
}

/// 主菜单与二级菜单各用一个贴合内容大小的不透明无边框弹窗，避免为合并两个面板而留下大块空白。
fn popup_builder(
    origin: egui::Pos2,
    size: egui::Vec2,
    revealed: bool,
    active: bool,
) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title("")
        .with_position(origin)
        .with_inner_size(size)
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(revealed)
        .with_active(active)
        .with_has_shadow(false)
        .with_taskbar(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
}

/// 独立无边框不透明弹窗视口：位置在屏幕坐标中计算，可越过主窗口边缘，仍收在显示器工作区内。
fn show_popup(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    window: Rect,
    main_keys: Keys,
) -> Outcome {
    let ppp = ctx.pixels_per_point().max(0.1);
    let screen_min = ctx
        .input(|i| i.viewport().inner_rect)
        .map_or(pos2(0.0, 0.0), |rect| rect.min);
    let work_area =
        work_area_points(ppp).unwrap_or_else(|| Rect::from_min_size(screen_min, window.size()));
    let anchor = state.anchor.translate(screen_min.to_vec2());
    let main_layout = layout_menu(ctx, fonts, state, items, work_area, anchor);
    let main_origin = main_layout.main_rect.min;
    let main_size = main_layout.main.size();
    // 不透明无边框小窗：不用透明/DWM 玻璃效果，避免系统在窗口外圈绘制一圈玻璃边框。
    // 首帧先隐藏创建，绘制完成后再显示，避免出现默认背景色的白闪。
    let main_builder = popup_builder(main_origin, main_size, state.revealed, true);
    let main_id = ViewportId::from_hash_of("perch-menu-popup");
    let mut outcome = Outcome::Stay;
    let mut main_focused: Option<bool> = None;
    ctx.show_viewport_immediate(main_id, main_builder, |ui, _class| {
        let child = ui.ctx().clone();
        let mut keys = main_keys;
        let focused = child.input(|i| {
            keys.escape |= i.key_pressed(Key::Escape);
            keys.enter |= i.key_pressed(Key::Enter);
            keys.space |= i.key_pressed(Key::Space);
            keys.up |= i.key_pressed(Key::ArrowUp);
            keys.down |= i.key_pressed(Key::ArrowDown);
            keys.left |= i.key_pressed(Key::ArrowLeft);
            keys.right |= i.key_pressed(Key::ArrowRight);
            keys.home |= i.key_pressed(Key::Home);
            keys.end |= i.key_pressed(Key::End);
            i.viewport().focused
        });
        if focused == Some(true) {
            state.was_focused = true;
        }
        main_focused = focused;
        ui.painter()
            .rect_filled(ui.ctx().content_rect(), 0.0, p.surface.color32());
        let local = Rect::from_min_size(pos2(0.0, 0.0), main_size);
        ui.scope_builder(UiBuilder::new().max_rect(local), |ui| {
            outcome = render_layout(
                ui,
                p,
                fonts,
                state,
                items,
                &main_layout,
                keys,
                false,
                render::Part::Main,
                main_origin,
            );
        });
        if !state.revealed {
            state.revealed = true;
            child.send_viewport_cmd_to(main_id, ViewportCommand::Visible(true));
            child.send_viewport_cmd_to(main_id, ViewportCommand::Focus);
        }
    });
    // 主菜单交互后重新布局，拿到当前展开的二级菜单（悬停/键盘刚展开也能同帧显示）。
    let sub_layout = layout_menu(ctx, fonts, state, items, work_area, anchor);
    let current_open = state.open;
    if state.sub_revealed_for != current_open {
        state.sub_revealed = false;
        state.sub_revealed_for = current_open;
    }
    let sub = sub_layout
        .sub
        .as_ref()
        .filter(|sub| state.open == Some(sub.index));
    let mut sub_outcome = Outcome::Stay;
    let mut sub_focused = false;
    if let Some(sub) = sub {
        let sub_origin = sub.rect.min;
        let sub_size = sub.metrics.size();
        let sub_builder = popup_builder(sub_origin, sub_size, state.sub_revealed, false);
        // 切换二级菜单时更换视口 ID：旧弹窗随本帧移除，新弹窗按新尺寸重新隐藏创建并显示。
        let sub_id = ViewportId::from_hash_of(("perch-submenu-popup", sub.index));
        ctx.show_viewport_immediate(sub_id, sub_builder, |ui, _class| {
            let child = ui.ctx().clone();
            sub_focused = child.input(|i| i.viewport().focused == Some(true));
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, p.surface.color32());
            let local = Rect::from_min_size(pos2(0.0, 0.0), sub_size);
            ui.scope_builder(UiBuilder::new().max_rect(local), |ui| {
                sub_outcome = render_layout(
                    ui,
                    p,
                    fonts,
                    state,
                    items,
                    &sub_layout,
                    Keys::default(),
                    false,
                    render::Part::Sub,
                    sub_origin,
                );
            });
            if !state.sub_revealed {
                state.sub_revealed = true;
                child.send_viewport_cmd_to(sub_id, ViewportCommand::Visible(true));
            }
        });
    } else {
        state.sub_revealed = false;
        state.sub_revealed_for = None;
    }
    match sub_outcome {
        Outcome::Choose(id) => return Outcome::Choose(id),
        Outcome::Dismiss => return Outcome::Dismiss,
        Outcome::Stay => {}
    }
    // 点到别的程序（主弹窗失去焦点且焦点没落在二级菜单弹窗上）才收起菜单，避免浮在别处窗口上。
    // 点在二级菜单项上时焦点先转到二级菜单弹窗，不能当成点到外面，否则按下那一刻菜单就被收起。
    if dismiss_on_focus_loss(state.was_focused, main_focused, sub_focused)
        && matches!(outcome, Outcome::Stay)
    {
        return Outcome::Dismiss;
    }
    outcome
}

/// 主弹窗失焦是否收起整个菜单：二级菜单弹窗持有焦点时不算失去焦点。
fn dismiss_on_focus_loss(was_focused: bool, main_focused: Option<bool>, sub_focused: bool) -> bool {
    was_focused && main_focused == Some(false) && !sub_focused
}

fn work_area_points(ppp: f32) -> Option<Rect> {
    let (left, top, right, bottom) = crate::core::screen::cursor_work_area()?;
    Some(Rect::from_min_max(
        pos2(left as f32 / ppp, top as f32 / ppp),
        pos2(right as f32 / ppp, bottom as f32 / ppp),
    ))
}

#[cfg(test)]
mod tests;
