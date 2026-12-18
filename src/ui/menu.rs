//! 自绘弹出菜单：在锚点按钮下方/上方显示，带全屏透明遮罩阻断下层输入。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Id, Margin, Order, Rect, Role, Sense, Stroke,
    WidgetInfo, pos2, vec2,
};

#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub id: u32,
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    pub selected: bool,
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
        }
    }
}

pub(crate) struct State {
    pub anchor: Rect,
    pub active: Option<usize>,
    pub hover: Option<usize>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            anchor: Rect::NOTHING,
            active: None,
            hover: None,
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
    pub home: bool,
    pub end: bool,
}

/// 在锚点按钮下方（放不下时上方）显示菜单；遮罩层阻断下层输入。
pub(crate) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    items: &[Item],
    window: Rect,
    keys: Keys,
) -> Outcome {
    if keys.escape {
        return Outcome::Dismiss;
    }
    if items.is_empty() {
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
    let row_h = 36.0;
    let pad_v = 6.0;
    let font = fonts.regular(t::BODY.size);
    let text_w = |text: &str| {
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE))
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
        width = width.max(label_w + shortcut_w + 30.0 + 12.0 + 8.0);
    }
    width = width.min(360.0);
    let height = pad_v * 2.0 + row_h * items.len() as f32;
    let below = state.anchor.bottom() + 4.0;
    let mut y = if below + height <= window.bottom() {
        below
    } else {
        state.anchor.top() - height - 4.0
    };
    let max_y = (window.bottom() - height).max(window.top());
    y = y.clamp(window.top(), max_y);
    let max_x = (window.right() - width).max(window.left());
    let x = state.anchor.left().clamp(window.left(), max_x);
    let origin = pos2(x, y);

    let mut outcome = Outcome::Stay;
    egui::Area::new(Id::unique("perch-menu"))
        .order(Order::Tooltip)
        .fixed_pos(origin)
        .constrain(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(p.surface.color32())
                .stroke(Stroke::new(1.0, p.divider.color32()))
                .corner_radius(CornerRadius::same(t::RADIUS))
                .inner_margin(Margin::same(6))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 6],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(50),
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    for (i, item) in items.iter().enumerate() {
                        let sense = if item.enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, row_h), sense);
                        if item.enabled {
                            let label = item.label.clone();
                            let selected = item.selected;
                            resp.widget_info(move || {
                                WidgetInfo::selected(Role::MenuItem, true, selected, label.clone())
                            });
                        }
                        let lit = item.enabled
                            && (state.active == Some(i)
                                || state.hover == Some(i)
                                || resp.hovered());
                        if lit {
                            let pressed = resp.is_pointer_button_down_on();
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(2.0, 1.0)),
                                CornerRadius::same(6),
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
                            widgets::check(ui, pos2(rect.left() + 16.0, cy), mark);
                        }
                        let text_left = rect.left() + 30.0;
                        let mut text_right = rect.right() - 12.0;
                        if !item.shortcut.is_empty() {
                            let shortcut_w = text_w(&item.shortcut);
                            ui.painter().text(
                                pos2(rect.right() - 12.0, cy),
                                Align2::RIGHT_CENTER,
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
                        let galley = widgets::elided(
                            ui,
                            &item.label,
                            font.clone(),
                            ink,
                            text_right - text_left,
                        );
                        ui.painter().galley(
                            pos2(text_left, cy - galley.size().y / 2.0),
                            galley,
                            ink,
                        );
                        if resp.hovered() {
                            state.hover = Some(i);
                        }
                        if item.enabled && resp.clicked() {
                            outcome = Outcome::Choose(item.id);
                        }
                    }
                });
        });
    if !matches!(outcome, Outcome::Stay) {
        return outcome;
    }
    if keys.down || keys.up || keys.home || keys.end {
        let n = items.len();
        let enabled = |i: usize| items.get(i).is_some_and(|it| it.enabled);
        state.active = if keys.home {
            (0..n).find(|i| enabled(*i))
        } else if keys.end {
            (0..n).rev().find(|i| enabled(*i))
        } else if keys.down {
            (0..n)
                .map(|step| state.active.map_or(step, |a| (a + 1 + step) % n))
                .find(|i| enabled(*i))
        } else {
            (0..n)
                .map(|step| {
                    state
                        .active
                        .map_or(n - 1 - step, |a| (a + n - 1 - step) % n)
                })
                .find(|i| enabled(*i))
        };
        state.hover = None;
    } else if (keys.enter || keys.space)
        && let Some(item) = state.active.and_then(|i| items.get(i))
        && item.enabled
    {
        return Outcome::Choose(item.id);
    }
    Outcome::Stay
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{theme::Fonts, tokens};

    fn input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 600.0),
            )),
            ..Default::default()
        }
    }

    #[test]
    fn arrow_skips_disabled_item_and_enter_chooses_it() {
        let ctx = egui::Context::default();
        let items = vec![
            Item::new(1, "向上移动   Ctrl+↑", false, false),
            Item::new(2, "重命名…", true, false),
        ];
        let mut state = State {
            anchor: Rect::from_min_size(egui::pos2(700.0, 520.0), vec2(80.0, 36.0)),
            ..Default::default()
        };
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let p = tokens::LIGHT;
        let mut down = None;
        let mut out = ctx.run_ui(input(), |ui| {
            down = Some(show(
                ui.ctx(),
                &p,
                fonts,
                &mut state,
                &items,
                ui.ctx().content_rect(),
                Keys {
                    down: true,
                    ..Default::default()
                },
            ));
        });
        out.textures_delta.clear();
        assert!(matches!(down, Some(Outcome::Stay)));
        assert_eq!(state.active, Some(1));
        let mut enter = None;
        let mut out = ctx.run_ui(input(), |ui| {
            enter = Some(show(
                ui.ctx(),
                &p,
                fonts,
                &mut state,
                &items,
                ui.ctx().content_rect(),
                Keys {
                    enter: true,
                    ..Default::default()
                },
            ));
        });
        out.textures_delta.clear();
        assert!(matches!(enter, Some(Outcome::Choose(2))));
    }
}
