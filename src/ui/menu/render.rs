//! 菜单绘制与键盘/指针交互：主菜单与二级菜单共用同一套行渲染。

use super::layout::{MenuLayout, Metrics, ROW_H};
use super::{
    super::{
        theme::Fonts,
        tokens::{self as t, Palette},
        widgets,
    },
    Item, Keys, Outcome, State,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Main,
    Sub,
}

/// 当前视口只绘制哪一部分菜单：独立弹窗各自绘制主菜单或二级菜单；回退到主窗口内时一次画全。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    All,
    Main,
    Sub,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_layout(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    layout: &MenuLayout,
    keys: Keys,
    decorated: bool,
    part: Part,
    origin: egui::Pos2,
) -> Outcome {
    let drives_keys = matches!(part, Part::All | Part::Main);
    if drives_keys {
        if keys.escape {
            if state.open.is_some() {
                close_submenu(state);
                ui.ctx().request_repaint();
            } else {
                return Outcome::Dismiss;
            }
        }
        let mut chosen = None;
        let mut navigated_main = false;
        let mut navigated_sub = false;
        handle_keys(
            ui.ctx(),
            state,
            items,
            keys,
            &mut chosen,
            &mut navigated_main,
            &mut navigated_sub,
        );
        if let Some(id) = chosen {
            return Outcome::Choose(id);
        }
        if let Some(id) = draw_panel(
            ui,
            p,
            fonts,
            state,
            items,
            layout,
            part,
            origin,
            decorated,
            navigated_main,
            navigated_sub,
        ) {
            return Outcome::Choose(id);
        }
        return Outcome::Stay;
    }
    // 二级菜单弹窗：只处理悬停/点击，键盘由仍持有焦点的主菜单弹窗接收。
    if let Some(id) = draw_panel(
        ui, p, fonts, state, items, layout, part, origin, decorated, false, false,
    ) {
        return Outcome::Choose(id);
    }
    Outcome::Stay
}

#[allow(clippy::too_many_arguments)]
fn draw_panel(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    layout: &MenuLayout,
    part: Part,
    origin: egui::Pos2,
    decorated: bool,
    navigated_main: bool,
    navigated_sub: bool,
) -> Option<u32> {
    let mut picked: Option<u32> = None;
    if matches!(part, Part::All | Part::Main) {
        let main_rect = layout.main_rect.translate(-origin.to_vec2());
        let main_frame = panel_frame(p, decorated);
        ui.scope_builder(egui::UiBuilder::new().max_rect(main_rect), |ui| {
            main_frame.show(ui, |ui| {
                ui.set_width(layout.main.width);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                if layout.main.scroll {
                    egui::ScrollArea::vertical()
                        .id_salt("perch-menu-scroll")
                        .max_height(layout.main.list_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                            picked = draw_list(
                                ui,
                                p,
                                fonts,
                                items,
                                &layout.main,
                                state,
                                Level::Main,
                                navigated_main,
                            );
                        });
                } else {
                    picked = draw_list(
                        ui,
                        p,
                        fonts,
                        items,
                        &layout.main,
                        state,
                        Level::Main,
                        navigated_main,
                    );
                }
            });
        });
        if picked.is_some() {
            return picked;
        }
    }
    if matches!(part, Part::All | Part::Sub) {
        // 布局按上一帧的展开项生成；若本帧刚切换/收起二级菜单，先跳过旧面板并请求重绘。
        let sub = layout
            .sub
            .as_ref()
            .filter(|sub| state.open == Some(sub.index));
        if let Some(sub) = sub {
            let children = &items[sub.index].children;
            let sub_rect = sub.rect.translate(-origin.to_vec2());
            let sub_frame = panel_frame(p, decorated);
            ui.scope_builder(egui::UiBuilder::new().max_rect(sub_rect), |ui| {
                sub_frame.show(ui, |ui| {
                    ui.set_width(sub.metrics.width);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    if sub.metrics.scroll {
                        egui::ScrollArea::vertical()
                            .id_salt("perch-submenu-scroll")
                            .max_height(sub.metrics.list_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                picked = draw_list(
                                    ui,
                                    p,
                                    fonts,
                                    children,
                                    &sub.metrics,
                                    state,
                                    Level::Sub,
                                    navigated_sub,
                                );
                            });
                    } else {
                        picked = draw_list(
                            ui,
                            p,
                            fonts,
                            children,
                            &sub.metrics,
                            state,
                            Level::Sub,
                            navigated_sub,
                        );
                    }
                });
            });
        }
    }
    picked
}

fn panel_frame(p: &Palette, decorated: bool) -> egui::Frame {
    let frame = egui::Frame::new()
        .fill(p.surface.color32())
        .stroke(egui::Stroke::new(1.0, p.divider.color32()))
        .inner_margin(egui::Margin::same(6));
    // 独立弹窗是不透明窗口，圆角与投影只在窗口内绘制时有意义；弹窗内用直角满铺。
    if decorated {
        frame
            .corner_radius(egui::CornerRadius::same(t::RADIUS))
            .shadow(egui::epaint::Shadow {
                offset: [0, 6],
                blur: 16,
                spread: 0,
                color: egui::Color32::from_black_alpha(50),
            })
    } else {
        frame
    }
}

fn first_enabled(items: &[Item]) -> Option<usize> {
    (0..items.len()).find(|&i| items[i].enabled)
}

fn close_submenu(state: &mut State) {
    state.open = None;
    state.sub_active = None;
    state.sub_hover = None;
    state.focus_sub = false;
}

fn navigate(
    count: usize,
    enabled: impl Fn(usize) -> bool,
    current: Option<usize>,
    keys: Keys,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if keys.home {
        return (0..count).find(|&i| enabled(i));
    }
    if keys.end {
        return (0..count).rev().find(|&i| enabled(i));
    }
    if keys.down {
        return (0..count)
            .map(|step| current.map_or(step, |a| (a + 1 + step) % count))
            .find(|&i| enabled(i));
    }
    if keys.up {
        return (0..count)
            .map(|step| current.map_or(count - 1 - step, |a| (a + count - 1 - step) % count))
            .find(|&i| enabled(i));
    }
    None
}

fn handle_keys(
    ctx: &egui::Context,
    state: &mut State,
    items: &[Item],
    keys: Keys,
    chosen: &mut Option<u32>,
    navigated_main: &mut bool,
    navigated_sub: &mut bool,
) {
    let mut changed = false;
    let in_submenu = state.focus_sub && state.open.is_some();
    if in_submenu {
        let open = state.open.unwrap();
        let Some(children) = items
            .get(open)
            .filter(|it| it.enabled)
            .map(|it| &it.children)
        else {
            state.focus_sub = false;
            return;
        };
        if keys.left {
            close_submenu(state);
            ctx.request_repaint();
            return;
        }
        if let Some(next) = navigate(
            children.len(),
            |i| children[i].enabled,
            state.sub_active,
            keys,
        ) {
            state.sub_active = Some(next);
            state.sub_hover = None;
            *navigated_sub = true;
            changed = true;
        }
        if (keys.enter || keys.space)
            && let Some(index) = state.sub_active
            && children.get(index).is_some_and(|item| item.enabled)
        {
            *chosen = Some(children[index].id);
        }
    } else {
        if let Some(next) = navigate(items.len(), |i| items[i].enabled, state.active, keys) {
            state.active = Some(next);
            state.hover = None;
            state.sub_hover = None;
            *navigated_main = true;
            changed = true;
            let target = &items[next];
            if target.enabled && target.is_submenu() {
                if state.open != Some(next) {
                    state.open = Some(next);
                    state.sub_active = first_enabled(&target.children);
                    state.sub_hover = None;
                }
                state.focus_sub = false;
            } else if state.open.is_some() {
                close_submenu(state);
            }
        }
        if let Some(index) = state.active
            && let Some(item) = items.get(index)
            && item.enabled
        {
            if item.is_submenu() && (keys.right || keys.enter || keys.space) {
                if state.open != Some(index) {
                    state.sub_active = first_enabled(&item.children);
                    state.sub_hover = None;
                }
                state.open = Some(index);
                if keys.right || keys.enter {
                    state.focus_sub = true;
                    if state.sub_active.is_none() {
                        state.sub_active = first_enabled(&item.children);
                    }
                    *navigated_sub = true;
                }
                changed = true;
            } else if !item.is_submenu() && (keys.enter || keys.space) {
                *chosen = Some(item.id);
            }
        }
        if keys.left && state.open.is_some() {
            close_submenu(state);
            changed = true;
        }
    }
    if changed {
        ctx.request_repaint();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_list(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    items: &[Item],
    metrics: &Metrics,
    state: &mut State,
    level: Level,
    navigated: bool,
) -> Option<u32> {
    let ctx = ui.ctx().clone();
    let font = fonts.regular(t::BODY.size);
    let text_w = |text: &str| {
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE))
            .size()
            .x
    };
    let mut chosen = None;
    for (i, item) in items.iter().enumerate() {
        let submenu_item = level == Level::Main && item.is_submenu();
        let sense = if item.enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(metrics.row_w, ROW_H), sense);
        if item.enabled {
            let label = item.label.clone();
            let selected = item.selected;
            resp.widget_info(move || {
                egui::WidgetInfo::selected(egui::Role::MenuItem, true, selected, label.clone())
            });
        }
        let keyboard_active = match level {
            Level::Main => !state.focus_sub && state.active == Some(i),
            Level::Sub => state.focus_sub && state.sub_active == Some(i),
        };
        let open_highlight = submenu_item && state.open == Some(i);
        let hover_highlight = match level {
            Level::Main => state.hover == Some(i),
            Level::Sub => state.sub_hover == Some(i),
        };
        let lit = item.enabled
            && (keyboard_active || open_highlight || hover_highlight || resp.hovered());
        if lit {
            let pressed = resp.is_pointer_button_down_on();
            ui.painter().rect_filled(
                rect.shrink2(egui::vec2(2.0, 1.0)),
                egui::CornerRadius::same(6),
                if pressed {
                    p.selected.color32()
                } else {
                    p.hover.color32()
                },
            );
        }
        let cy = rect.center().y;
        let ink = if item.enabled {
            p.text.color32()
        } else {
            p.disabled.color32()
        };
        if item.selected {
            let mark = if item.enabled {
                p.accent.color32()
            } else {
                p.disabled.color32()
            };
            widgets::check(ui, egui::pos2(rect.left() + 16.0, cy), mark);
        }
        let text_left = rect.left() + 30.0;
        let mut text_right = rect.right() - 12.0;
        if !item.shortcut.is_empty() {
            let shortcut_w = text_w(&item.shortcut);
            ui.painter().text(
                egui::pos2(rect.right() - 12.0, cy),
                egui::Align2::RIGHT_CENTER,
                &item.shortcut,
                font.clone(),
                if item.enabled {
                    p.secondary.color32()
                } else {
                    p.disabled.color32()
                },
            );
            text_right = text_right.min(rect.right() - 12.0 - shortcut_w - 16.0);
        }
        if submenu_item {
            let arrow_ink = if !item.enabled {
                p.disabled.color32()
            } else if open_highlight {
                p.text.color32()
            } else {
                p.secondary.color32()
            };
            widgets::arrow_right(ui, egui::pos2(rect.right() - 14.0, cy), arrow_ink);
            text_right = text_right.min(rect.right() - 12.0 - 18.0);
        }
        let galley = widgets::elided(ui, &item.label, font.clone(), ink, text_right - text_left);
        ui.painter().galley(
            egui::pos2(text_left, cy - galley.size().y / 2.0),
            galley,
            ink,
        );
        if resp.hovered() {
            match level {
                Level::Main => {
                    let mut newly_opened = false;
                    state.hover = Some(i);
                    state.sub_hover = None;
                    state.focus_sub = false;
                    if item.enabled {
                        state.active = Some(i);
                    }
                    if item.enabled && submenu_item {
                        if state.open != Some(i) {
                            state.open = Some(i);
                            state.sub_active = first_enabled(&item.children);
                            newly_opened = true;
                        }
                    } else if state.open.is_some() {
                        close_submenu(state);
                        newly_opened = true;
                    }
                    if newly_opened {
                        ctx.request_repaint();
                    }
                }
                Level::Sub => {
                    if item.enabled {
                        state.sub_hover = Some(i);
                        state.sub_active = Some(i);
                        state.focus_sub = true;
                    }
                }
            }
        }
        let scroll_active = match level {
            Level::Main => !state.focus_sub && state.active == Some(i),
            Level::Sub => state.focus_sub && state.sub_active == Some(i),
        };
        if navigated && scroll_active {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
        if item.enabled && resp.clicked() {
            if submenu_item {
                if state.open != Some(i) {
                    state.open = Some(i);
                    state.sub_active = first_enabled(&item.children);
                    state.sub_hover = None;
                }
                state.focus_sub = false;
                ctx.request_repaint();
            } else {
                chosen = Some(item.id);
            }
        }
    }
    chosen
}
