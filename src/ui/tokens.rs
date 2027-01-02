//! 栖木 · 茶纸与松针。这里是唯一的产品色板；界面其余模块只引用这些令牌。
use egui::Color32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ink(pub(super) u32);

impl Ink {
    const fn hex(rgb: u32) -> Self {
        let [_, r, g, b] = rgb.to_be_bytes();
        Self(u32::from_le_bytes([r, g, b, 255]))
    }

    pub fn color32(self) -> Color32 {
        let [r, g, b, _] = self.0.to_le_bytes();
        Color32::from_rgb(r, g, b)
    }

    pub fn from_channels(r: u8, g: u8, b: u8) -> Self {
        Self(u32::from_le_bytes([r, g, b, 255]))
    }

    /// 逐通道的字节值；供界面之外的系统组件（托盘角标）取色，颜色仍只在这里定义。
    pub const fn channels(self) -> [u8; 3] {
        let [r, g, b, _] = self.0.to_le_bytes();
        [r, g, b]
    }
}

/// 托盘角标外圈的颜色：任务栏明暗不定，白边在两种底色上都能把圆点衬出来。
pub const TRAY_BADGE_RING: [u8; 3] = [255, 255, 255];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub canvas: Ink,
    pub surface: Ink,
    pub hover: Ink,
    pub selected: Ink,
    pub text: Ink,
    pub secondary: Ink,
    pub disabled: Ink,
    pub divider: Ink,
    pub outline: Ink,
    pub accent: Ink,
    pub accent_hover: Ink,
    pub accent_pressed: Ink,
    pub on_accent: Ink,
    pub focus: Ink,
    pub success: Ink,
    pub warning: Ink,
    pub danger: Ink,
    pub info: Ink,
}

const fn c(rgb: u32) -> Ink {
    Ink::hex(rgb)
}

pub const LIGHT: Palette = Palette {
    canvas: c(0xf6f7f2),
    surface: c(0xffffff),
    hover: c(0xeef2ec),
    selected: c(0xdaeee4),
    text: c(0x192f29),
    secondary: c(0x476157),
    disabled: c(0x667b73),
    divider: c(0xd5dfd8),
    outline: c(0x687f75),
    accent: c(0x12634e),
    accent_hover: c(0x0c5442),
    accent_pressed: c(0x083e32),
    on_accent: c(0xffffff),
    // 焦点环用松针绿：浅色下直接取主色，对 selected 底 5.9:1，满足 3:1 的轮廓要求。
    focus: c(0x12634e),
    success: c(0x226333),
    warning: c(0x834509),
    danger: c(0xa02847),
    info: c(0x285582),
};

pub const DARK: Palette = Palette {
    canvas: c(0x121b19),
    surface: c(0x1b2723),
    hover: c(0x23332d),
    selected: c(0x253f35),
    text: c(0xedf5ee),
    secondary: c(0xb5cbc0),
    disabled: c(0x849b90),
    divider: c(0x384a41),
    outline: c(0x849d8f),
    accent: c(0x92dfbb),
    accent_hover: c(0xb2ebce),
    accent_pressed: c(0x6acba1),
    on_accent: c(0x102e24),
    // 深色下主色 0x92dfbb 对深底只有 1.0:1，焦点环改用更深的松针绿（最差底 5.2:1），仍与主色可辨。
    focus: c(0x4fc48c),
    success: c(0x99e3a7),
    warning: c(0xffc27c),
    danger: c(0xff9bb6),
    info: c(0x95ccff),
};

pub fn resolve(theme: Theme, system_dark: bool, high_contrast: Option<Palette>) -> Palette {
    high_contrast.unwrap_or(match theme {
        Theme::System if system_dark => DARK,
        Theme::Dark => DARK,
        _ => LIGHT,
    })
}

/// 字号与字重（DIP）。行高由 egui 字体度量决定。
#[derive(Clone, Copy, Debug)]
pub struct Type {
    pub size: f32,
    pub weight: i32,
}

pub const FAMILY: &str = "Microsoft YaHei UI";
pub const TITLE: Type = Type {
    size: 24.0,
    weight: 600,
};
pub const HEADING: Type = Type {
    size: 18.0,
    weight: 600,
};
pub const BODY: Type = Type {
    size: 14.0,
    weight: 400,
};
pub const STRONG: Type = Type {
    size: 14.0,
    weight: 600,
};
pub const CAPTION: Type = Type {
    size: 12.0,
    weight: 400,
};
/// 标题栏品牌名称：介于 HEADING 与 TITLE 之间，配 36 DIP 图标在 216 DIP 侧栏头中留出足够上边距。
pub const BRAND: Type = Type {
    size: 20.0,
    weight: 600,
};

pub const SPACE: [f32; 7] = [0.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0];
pub const RADIUS: u8 = 8;
pub const FOCUS_WIDTH: f32 = 2.0;
pub(super) const GLYPH_STROKE: f32 = 1.5;
/// 融合标题栏高度：容纳 36 DIP 品牌图标与 20 DIP 名称，上下各留 12 DIP。
/// 只留必需内边距，避免界面顶部出现一条空带。
pub const TITLEBAR: f32 = 60.0;
pub const CAPTION_BUTTON: f32 = 46.0;
/// 窗控按钮悬停高亮高度：标题栏内取中间扁条，避免整条高度画成竖长方形。
pub const CAPTION_HIGHLIGHT: f32 = 36.0;
/// 宽窗左侧栏宽度；宽窗时标题栏品牌（图标 + 文字）在这 216 DIP 内水平居中。
pub const RAIL_WIDTH: f32 = 216.0;
/// 标题栏品牌图标边长：标题栏高 60 DIP，上下各留 12 DIP，不贴窗口上沿。
pub const BRAND_MARK: f32 = 36.0;
/// 初始与最小客户区（含 60 DIP 融合标题栏）。
pub const CLIENT: (f32, f32) = (920.0, 600.0);
pub const MIN_CLIENT: (f32, f32) = (360.0, 340.0);

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(ink: Ink) -> f64 {
        let [r, g, b, _] = ink.0.to_le_bytes();
        let linear = |byte: u8| {
            let v = f64::from(byte) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    fn check(fore: Ink, back: Ink, min: f64) {
        let a = luminance(fore);
        let b = luminance(back);
        let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
        assert!(ratio >= min, "{fore:?} / {back:?}: {ratio:.2} < {min}");
    }

    #[test]
    fn text_and_control_contrast() {
        for p in [LIGHT, DARK] {
            for bg in [p.canvas, p.surface, p.hover, p.selected] {
                for fg in [
                    p.text,
                    p.secondary,
                    p.accent,
                    p.success,
                    p.warning,
                    p.danger,
                    p.info,
                ] {
                    check(fg, bg, 4.5);
                }
                for edge in [p.focus, p.outline] {
                    check(edge, bg, 3.);
                }
            }
            for fill in [p.accent, p.accent_hover, p.accent_pressed] {
                check(p.on_accent, fill, 4.5);
            }
        }
    }

    #[test]
    fn system_colors_override_explicit_theme() {
        assert_eq!(resolve(Theme::System, true, None).text, DARK.text);
        assert_eq!(resolve(Theme::System, false, None).text, LIGHT.text);
        assert_eq!(resolve(Theme::Light, true, None).text, LIGHT.text);
        assert_eq!(resolve(Theme::Dark, false, Some(LIGHT)).text, LIGHT.text);
        assert_eq!(c(0x123456).color32(), Color32::from_rgb(0x12, 0x34, 0x56));
    }

    #[test]
    fn sizes_and_targets_stay_readable() {
        let tag = std::hint::black_box("readable");
        let sizes = std::hint::black_box([BODY.size, CAPTION.size, TITLE.size, SPACE[2], SPACE[6]]);
        let (client, minimum) = std::hint::black_box((CLIENT, MIN_CLIENT));
        let radius = std::hint::black_box(RADIUS);
        assert!(tag.is_empty() || sizes[0] >= sizes[1] && sizes[2] >= sizes[0]);
        assert!(sizes[4] > sizes[3]);
        assert!(radius > 0);
        assert!(client.0 >= minimum.0 && client.1 >= minimum.1);
    }
}
