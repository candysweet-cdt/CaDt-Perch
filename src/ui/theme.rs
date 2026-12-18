//! egui 主题桥接：把 `tokens` 的色板与字级应用到 egui 样式，并加载系统中文字体。

use super::{
    system,
    tokens::{self as t, Palette},
};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Fonts {
    pub has_cjk: bool,
    pub has_bold: bool,
}

impl Fonts {
    pub fn regular(self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Proportional)
    }

    pub fn strong(self, size: f32) -> FontId {
        if self.has_bold {
            FontId::new(size, FontFamily::Name("bold".into()))
        } else {
            FontId::new(size, FontFamily::Proportional)
        }
    }
}

/// 读取并注册系统字体；失败时保留 egui 内置字体。只调用一次。
pub(crate) fn install_fonts(ctx: &egui::Context) -> Fonts {
    let (regular, bold) = crate::app::fonts::system_fonts();
    let mut fonts = FontDefinitions::default();
    let mut has_cjk = false;
    let mut has_bold = false;
    if let Some(bytes) = regular {
        fonts
            .font_data
            .insert("yahei".to_owned(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "yahei".to_owned());
        }
        has_cjk = true;
    }
    if let Some(bytes) = bold {
        fonts.font_data.insert(
            "yahei-bold".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        let mut family = vec!["yahei-bold".to_owned()];
        if has_cjk {
            family.push("yahei".to_owned());
        }
        fonts
            .families
            .insert(FontFamily::Name("bold".into()), family);
        has_bold = true;
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::ThemePreference::System);
    Fonts { has_cjk, has_bold }
}

fn visuals(p: &Palette, dark: bool) -> egui::Visuals {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let surface = p.surface.color32();
    v.panel_fill = surface;
    v.window_fill = surface;
    v.extreme_bg_color = surface;
    v.faint_bg_color = p.hover.color32();
    v.override_text_color = Some(p.text.color32());
    v.selection.bg_fill = p.selected.color32();
    v.selection.stroke = Stroke::new(1.0, p.accent.color32());
    v.hyperlink_color = p.accent.color32();
    v.warn_fg_color = p.warning.color32();
    v.error_fg_color = p.danger.color32();
    v.window_stroke = Stroke::new(1.0, p.divider.color32());
    v.window_corner_radius = CornerRadius::same(10);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(70),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(50),
    };
    v.menu_corner_radius = CornerRadius::same(8);
    v.widgets.noninteractive.bg_fill = surface;
    v.widgets.noninteractive.weak_bg_fill = surface;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.divider.color32());
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.secondary.color32());
    v.widgets.inactive.bg_fill = surface;
    v.widgets.inactive.weak_bg_fill = surface;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.outline.color32());
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text.color32());
    v.widgets.hovered.bg_fill = p.hover.color32();
    v.widgets.hovered.weak_bg_fill = p.hover.color32();
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.outline.color32());
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text.color32());
    v.widgets.active.bg_fill = p.selected.color32();
    v.widgets.active.weak_bg_fill = p.selected.color32();
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent.color32());
    v.widgets.active.fg_stroke = Stroke::new(1.0, p.text.color32());
    v.widgets.open.bg_fill = p.hover.color32();
    v.widgets.open.weak_bg_fill = p.hover.color32();
    v.widgets.open.fg_stroke = Stroke::new(1.0, p.text.color32());
    v.widgets.inactive.expansion = 0.0;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.expansion = 0.0;
    v.widgets.open.expansion = 0.0;
    v
}

/// 每帧应用色板与基础间距；同时把系统动画开关映射到 egui 动画时长。
pub(crate) fn apply(ctx: &egui::Context, p: &Palette, dark: bool, fonts: Fonts) {
    let v = visuals(p, dark);
    let motion = system::appearance().motion;
    let body = fonts.regular(t::BODY.size);
    let caption = fonts.regular(t::CAPTION.size);
    let strong = fonts.strong(t::BODY.size);
    let heading = fonts.strong(t::HEADING.size);
    ctx.all_styles_mut(|style| {
        style.visuals = v.clone();
        style.spacing.item_spacing = Vec2::new(t::SPACE[2], t::SPACE[2]);
        style.spacing.button_padding = Vec2::new(t::SPACE[3], t::SPACE[2]);
        style.spacing.interact_size = Vec2::new(36.0, 36.0);
        style.spacing.scroll.bar_width = 8.0;
        style.animation_time = if motion { 0.12 } else { 0.0 };
        style.text_styles.insert(TextStyle::Body, body.clone());
        style.text_styles.insert(TextStyle::Button, strong.clone());
        style.text_styles.insert(TextStyle::Small, caption.clone());
        style
            .text_styles
            .insert(TextStyle::Heading, heading.clone());
        style.text_styles.insert(TextStyle::Monospace, body.clone());
    });
}
