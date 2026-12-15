//! 栖木 · 茶纸与松针。这里是唯一的产品色板，布局单位为 DIP，不存物理像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ink(pub(super) u32);

impl Ink {
    const fn hex(rgb: u32) -> Self {
        let [_, r, g, b] = rgb.to_be_bytes();
        Self(u32::from_le_bytes([r, g, b, 0]))
    }

    /// Win32 COLORREF 是 0x00BBGGRR。系统传来的颜色不做二次换序。
    pub const fn color_ref(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug)]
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
    focus: c(0x93522b),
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
    focus: c(0xffbe82),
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

#[derive(Clone, Copy, Debug)]
pub struct Type {
    pub size: i32,
    pub line: i32,
    pub weight: i32,
}

pub const FAMILY: &str = "Microsoft YaHei UI";
pub const TITLE: Type = Type {
    size: 24,
    line: 36,
    weight: 600,
};
pub const HEADING: Type = Type {
    size: 18,
    line: 28,
    weight: 600,
};
pub const BODY: Type = Type {
    size: 14,
    line: 22,
    weight: 400,
};
pub const STRONG: Type = Type {
    weight: 600,
    ..BODY
};
pub const CAPTION: Type = Type {
    size: 12,
    line: 18,
    weight: 400,
};

pub const SPACE: [i32; 7] = [0, 4, 8, 12, 16, 24, 32];
pub const FOCUS_WIDTH: i32 = 2;
pub const FOCUS_OFFSET: i32 = 2;
pub const RADIUS: i32 = 6;
pub const GLYPH: i32 = 16;
pub const MASCOT: i32 = 128;
pub const CLIENT: (i32, i32) = (960, 640);
pub const MIN_CLIENT: (i32, i32) = (360, 300);
pub const TRANSITION_MS: u32 = 120;

#[derive(Clone, Copy, Debug, Default)]
pub enum Density {
    #[default]
    Regular,
    Compact,
}

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub control: i32,
    pub row: i32,
    pub inset: i32,
    pub gap: i32,
}

impl Density {
    pub const fn metrics(self) -> Metrics {
        match self {
            Self::Regular => Metrics {
                control: 36,
                row: 60,
                inset: SPACE[5],
                gap: SPACE[3],
            },
            Self::Compact => Metrics {
                control: 32,
                row: 52,
                inset: SPACE[4],
                gap: SPACE[2],
            },
        }
    }
}

/// 缩放绝对边界后再作差。负值（如字体高度）也按最近像素取整。
#[derive(Clone, Copy, Debug)]
pub struct Scale(u32);

impl Scale {
    pub const fn new(dpi: u32) -> Self {
        Self(if dpi == 0 { 96 } else { dpi })
    }

    pub fn px(self, dip: i32) -> i32 {
        let x = i64::from(dip) * i64::from(self.0);
        ((x + x.signum() * 48) / 96).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(ink: Ink) -> f64 {
        let [r, g, b, _] = ink.color_ref().to_le_bytes();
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
        assert_eq!(c(0x123456).color_ref(), 0x563412);
    }

    #[test]
    fn sizes_and_targets_stay_readable() {
        for (dpi, expected) in [(0, 14), (96, 14), (120, 18), (144, 21), (192, 28)] {
            let scale = Scale::new(dpi);
            assert_eq!(scale.px(BODY.size), expected);
            assert_eq!(scale.px(-BODY.size), -expected);
            for density in [Density::Regular, Density::Compact] {
                let m = density.metrics();
                assert!(m.control >= 32 && m.row >= BODY.line + CAPTION.line + SPACE[2]);
                assert!(m.gap >= 2 * (FOCUS_OFFSET + FOCUS_WIDTH));
                assert!(m.inset >= m.gap);
            }
        }
    }
}
