//! 托盘角标：在原图标右下角叠一个带白边的实心圆点，提示“有可领项 / 需重新登录”。
//! 只做像素级合成，不新增图片资源；颜色由调用方从界面令牌传入。

use std::{mem::size_of, ptr};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW,
    },
    UI::WindowsAndMessaging::{CreateIconIndirect, GetIconInfo, HICON, ICONINFO},
};

/// 在 32bpp BGRA（自上而下、非预乘）像素的右下角画圆点；纯函数，便于单测。
/// 尺寸按 32 px 为基准等比缩放，16/24/32 px 的托盘图标都能看清。
pub(crate) fn draw_badge(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    dot: [u8; 3],
    ring: [u8; 3],
) {
    if width == 0 || height == 0 || pixels.len() < width * height * 4 {
        return;
    }
    let scale = width.min(height) as f32 / 32.0;
    let radius = 5.0 * scale;
    let ring_width = 1.3 * scale;
    let center_x = width as f32 - 7.0 * scale;
    let center_y = height as f32 - 7.0 * scale;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            let distance = (dx * dx + dy * dy).sqrt();
            let bgra = if distance <= radius {
                [dot[2], dot[1], dot[0], 255]
            } else if distance <= radius + ring_width {
                [ring[2], ring[1], ring[0], 255]
            } else {
                continue;
            };
            let at = (y * width + x) * 4;
            pixels[at..at + 4].copy_from_slice(&bgra);
        }
    }
}

/// 登记过的 GDI 对象在离开作用域时逐个删除，提前返回也不会泄漏。
#[derive(Default)]
struct Objects(Vec<*mut core::ffi::c_void>);

impl Objects {
    fn push(&mut self, handle: *mut core::ffi::c_void) {
        if !handle.is_null() {
            self.0.push(handle);
        }
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        for handle in self.0.drain(..).rev() {
            // SAFETY: 只删除本结构登记过的非空 GDI 句柄，各一次。
            unsafe {
                DeleteObject(handle);
            }
        }
    }
}

struct DeviceContext(*mut core::ffi::c_void);

impl Drop for DeviceContext {
    fn drop(&mut self) {
        // SAFETY: 只删除本结构持有的非空 DC 句柄。
        if !self.0.is_null() {
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
}

/// 给 `base` 叠上角标并返回新图标；读取或合成失败时返回 None（调用方沿用原图标）。
// SAFETY: 每次调用都在旁边注明指针、长度与所有权；GDI 句柄由 Objects / DeviceContext 关闭。
pub(crate) fn compose(base: HICON, dot: [u8; 3], ring: [u8; 3]) -> Option<HICON> {
    unsafe {
        let mut source: ICONINFO = std::mem::zeroed();
        if GetIconInfo(base, &mut source) == 0 || source.hbmColor.is_null() {
            return None;
        }
        let mut objects = Objects::default();
        objects.push(source.hbmColor);
        objects.push(source.hbmMask);
        let mut bitmap: BITMAP = std::mem::zeroed();
        // bitmap 是本函数栈上的可写结构，长度与 BITMAP 一致。
        if GetObjectW(
            source.hbmColor,
            size_of::<BITMAP>() as i32,
            (&mut bitmap as *mut BITMAP).cast(),
        ) == 0
        {
            return None;
        }
        let (width, height) = (bitmap.bmWidth as usize, bitmap.bmHeight as usize);
        if width == 0 || height == 0 || width > 256 || height > 256 {
            return None;
        }
        let dc = DeviceContext(CreateCompatibleDC(ptr::null_mut()));
        if dc.0.is_null() {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // 负高度表示自上而下的行序，与 draw_badge 的下标一致。
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                // 0 即 BI_RGB（不压缩）。
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        // pixels 长度与 biWidth × |biHeight| × 4 字节一致，GetDIBits 最多写入这些字节。
        let mut pixels = vec![0u8; width * height * 4];
        let read = GetDIBits(
            dc.0,
            source.hbmColor,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        if read as usize != height {
            return None;
        }
        draw_badge(&mut pixels, width, height, dot, ring);
        // AND 掩码：1 为透明。32 位图标主要看 alpha 通道，掩码只为兼容旧主题；行按 32 位对齐。
        let row_bytes = width.div_ceil(32) * 4;
        let mut mask = vec![0xFFu8; row_bytes * height];
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] != 0 {
                mask[index / width * row_bytes + (index % width) / 8] &= !(0x80 >> (index % 8));
            }
        }
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let color = CreateDIBSection(dc.0, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return None;
        }
        objects.push(color);
        // CreateDIBSection 刚分配了 pixels.len() 字节，按字节逐个复制不重叠。
        ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        // mask 在本次调用期间存活，CreateBitmap 会复制这些位。
        let mask_bitmap = CreateBitmap(width as i32, height as i32, 1, 1, mask.as_ptr().cast());
        if mask_bitmap.is_null() {
            return None;
        }
        objects.push(mask_bitmap);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bitmap,
            hbmColor: color,
        });
        (!icon.is_null()).then_some(icon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_paints_dot_with_ring_and_leaves_the_rest() {
        let mut pixels = vec![1u8; 32 * 32 * 4];
        draw_badge(&mut pixels, 32, 32, [10, 20, 30], [200, 200, 200]);
        let at = |x: usize, y: usize| {
            let i = (y * 32 + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };
        // 圆点中心（右下角）：BGRA 顺序、完全不透明。
        assert_eq!(at(25, 25), [30, 20, 10, 255]);
        // 左上角不受影响。
        assert_eq!(at(0, 0), [1, 1, 1, 1]);
        // 长度不符的缓冲区保持原样。
        let mut tiny = vec![7u8; 4];
        draw_badge(&mut tiny, 2, 2, [0, 0, 0], [0, 0, 0]);
        assert_eq!(tiny, vec![7u8; 4]);
    }
}
