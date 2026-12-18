//! 只读取 Windows 外观，不修改用户设置。窗口线程缓存到下一次变更通知。
use super::tokens::{Ink, Palette, Theme, resolve};
use std::{cell::Cell, mem::size_of, ptr};

#[derive(Clone, Copy)]
pub(super) struct Appearance {
    pub palette: Palette,
    pub contrast: bool,
    pub motion: bool,
}
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    Graphics::Gdi::{
        COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        GetSysColor,
    },
    System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
        },
    },
};
use windows_sys::core::w;

thread_local! {
    static ACTIVE: Cell<Option<Appearance>> = const { Cell::new(None) };
}

pub(crate) fn palette() -> Palette {
    appearance().palette
}

pub(super) fn appearance() -> Appearance {
    if let Some(p) = ACTIVE.get() {
        return p;
    }
    let contrast = contrast_palette();
    let p = Appearance {
        palette: resolve(Theme::default(), apps_dark(), contrast),
        contrast: contrast.is_some(),
        motion: contrast.is_none() && enabled(SPI_GETCLIENTAREAANIMATION) && !power_saver(),
    };
    ACTIVE.set(Some(p));
    p
}

pub(crate) fn refresh() {
    ACTIVE.set(None);
}

fn power_saver() -> bool {
    let mut state = SYSTEM_POWER_STATUS::default();
    // SAFETY: API receives an initialized exact-size structure.
    unsafe { GetSystemPowerStatus(&mut state) != 0 && state.SystemStatusFlag != 0 }
}

fn enabled(action: u32) -> bool {
    let mut result = 0i32;
    // SAFETY: Only the BOOL-valued SPI_GET actions above call this local helper.
    unsafe {
        SystemParametersInfoW(action, 0, ptr::from_mut(&mut result).cast(), 0) != 0 && result != 0
    }
}

pub(crate) fn apps_dark() -> bool {
    let mut light: u32 = 1;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: 限制为 DWORD，输出缓冲区和字节数均为当前栈变量。
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            ptr::from_mut(&mut light).cast(),
            &mut bytes,
        )
    };
    result == ERROR_SUCCESS && light == 0
}

fn from_colorref(color: u32) -> Ink {
    Ink::from_channels(
        (color & 0xff) as u8,
        ((color >> 8) & 0xff) as u8,
        ((color >> 16) & 0xff) as u8,
    )
}

fn contrast_palette() -> Option<Palette> {
    let mut info = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: 使用规定大小；只看返回值和标志，不解引用系统的方案名称指针。
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cbSize,
            ptr::from_mut(&mut info).cast(),
            0,
        )
    };
    if ok == 0 || info.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }
    // SAFETY: 全部参数为固定系统颜色索引。
    let (paper, text, muted, fill, label) = unsafe {
        (
            from_colorref(GetSysColor(COLOR_WINDOW)),
            from_colorref(GetSysColor(COLOR_WINDOWTEXT)),
            from_colorref(GetSysColor(COLOR_GRAYTEXT)),
            from_colorref(GetSysColor(COLOR_HIGHLIGHT)),
            from_colorref(GetSysColor(COLOR_HIGHLIGHTTEXT)),
        )
    };
    Some(Palette {
        canvas: paper,
        surface: paper,
        hover: paper,
        selected: paper,
        text,
        secondary: text,
        disabled: muted,
        divider: text,
        outline: text,
        accent: fill,
        accent_hover: fill,
        accent_pressed: fill,
        on_accent: label,
        focus: text,
        success: text,
        warning: text,
        danger: text,
        info: text,
    })
}
