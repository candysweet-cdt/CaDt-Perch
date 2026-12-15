//! GDI 绘制小工具：字体、颜色与圆角形状都在调用处创建并释放，不跨帧保留句柄。
//! 文本统一带 `DT_NOPREFIX`，不把账号名里的 `&` 当快捷键。

use super::tokens::{self as t, Ink, Scale, Type};
use crate::wide;
use std::ptr;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen, CreateSolidBrush,
        DEFAULT_CHARSET, DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DeleteObject, DrawTextW,
        FillRect, GetStockObject, HDC, NULL_BRUSH, NULL_PEN, OUT_DEFAULT_PRECIS, PS_SOLID,
        RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    },
};

fn with_font(dc: HDC, ty: Type, dpi: u32, draw: impl FnOnce()) {
    // SAFETY: 字体句柄只在本函数内使用，换回旧字体后再删除；宽字符串在调用期间存活。
    unsafe {
        let height = Scale::new(dpi).px(ty.size);
        let font = CreateFontW(
            -height,
            0,
            0,
            0,
            ty.weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            0,
            wide(t::FAMILY).as_ptr(),
        );
        let old = if font.is_null() {
            ptr::null_mut()
        } else {
            SelectObject(dc, font)
        };
        draw();
        if !old.is_null() {
            SelectObject(dc, old);
        }
        if !font.is_null() {
            DeleteObject(font);
        }
    }
}

/// 在 `bounds` 内绘制单行/多行文本；`flags` 只传对齐与换行标志。
pub(crate) unsafe fn draw_text(
    dc: HDC,
    bounds: &mut RECT,
    text: &str,
    ty: Type,
    ink: Ink,
    flags: u32,
    dpi: u32,
) {
    // SAFETY: 调用方提供有效 DC；背景透明，颜色与字体均在调用期间设置并还原。
    unsafe {
        let mode = SetBkMode(dc, TRANSPARENT as i32);
        let color = SetTextColor(dc, ink.color_ref());
        with_font(dc, ty, dpi, || {
            DrawTextW(dc, wide(text).as_ptr(), -1, bounds, flags | DT_NOPREFIX);
        });
        SetBkMode(dc, mode);
        SetTextColor(dc, color);
    }
}

/// 测量单行文本宽度（物理像素）；用于同一行内拼接不同颜色的片段。
pub(crate) unsafe fn measure_width(dc: HDC, text: &str, ty: Type, dpi: u32) -> i32 {
    let mut bounds = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 仅用 DT_CALCRECT 测量，不改变 DC 的可见输出。
    unsafe {
        with_font(dc, ty, dpi, || {
            DrawTextW(
                dc,
                wide(text).as_ptr(),
                -1,
                &mut bounds,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
        });
    }
    bounds.right - bounds.left
}

pub(crate) unsafe fn fill(dc: HDC, rect: &RECT, ink: Ink) {
    // SAFETY: 画刷只在本函数内使用并释放。
    unsafe {
        let brush = CreateSolidBrush(ink.color_ref());
        if !brush.is_null() {
            FillRect(dc, rect, brush);
            DeleteObject(brush);
        }
    }
}

pub(crate) unsafe fn fill_rounded(dc: HDC, rect: &RECT, radius: i32, ink: Ink) {
    // SAFETY: 自建画刷先换出再删除；空画笔是系统共享对象，不删除。
    unsafe {
        let brush = CreateSolidBrush(ink.color_ref());
        if brush.is_null() {
            return;
        }
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(brush);
    }
}

pub(crate) unsafe fn stroke_rounded(dc: HDC, rect: &RECT, radius: i32, ink: Ink, width_px: i32) {
    // SAFETY: 自建画笔先换出再删除；空画刷是系统共享对象，不删除。
    unsafe {
        let pen = CreatePen(PS_SOLID, width_px.max(1), ink.color_ref());
        if pen.is_null() {
            return;
        }
        let old_pen = SelectObject(dc, pen);
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(pen);
    }
}
