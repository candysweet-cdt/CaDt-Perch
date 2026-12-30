//! 自绘标题栏与窗口边框的原生移动 / 缩放。
//!
//! 为什么不走 winit 的 `drag_window` / `drag_resize_window`：Windows 后端用一个挂在窗口状态里的
//! `dragging` 标志防重入，只有收到 `WM_EXITSIZEMOVE` 才清零。若投递 `WM_NCLBUTTONDOWN` 时左键已经
//! 松开（右键拖标题栏、一次很快的点击或甩动落在边框上、整段拖动在同一帧里结束），系统不会进入
//! 移动 / 缩放循环，也就不会发 `WM_EXITSIZEMOVE`，标志会一直停在 true，之后整个进程的标题栏拖动
//! 与贴边缩放全部静默失效。这里自己投递消息，并靠「左键现在是否还按着」判断循环结束，状态不会
//! 卡死；移动、缩放仍由系统循环完成，贴边 Snap 等行为不变。

use windows_sys::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON},
        WindowsAndMessaging::{
            GetCursorPos, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTLEFT, HTRIGHT, HTTOP,
            HTTOPLEFT, HTTOPRIGHT, PostMessageW, WM_LBUTTONUP, WM_NCLBUTTONDOWN,
        },
    },
};

/// 命中的窗口外缘：决定系统用哪个手柄缩放。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Edge {
    North,
    South,
    East,
    West,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
}

impl Edge {
    fn hit_code(self) -> usize {
        let code = match self {
            Self::North => HTTOP,
            Self::South => HTBOTTOM,
            Self::East => HTRIGHT,
            Self::West => HTLEFT,
            Self::NorthWest => HTTOPLEFT,
            Self::NorthEast => HTTOPRIGHT,
            Self::SouthWest => HTBOTTOMLEFT,
            Self::SouthEast => HTBOTTOMRIGHT,
        };
        code as usize
    }
}

/// 一次原生移动 / 缩放的状态：发出请求后保持「进行中」，直到左键松开。
#[derive(Default)]
pub(crate) struct WindowDrag {
    active: bool,
}

impl WindowDrag {
    /// 按住标题栏空白处：请系统开始移动窗口（已最大化时由系统先还原）。
    pub(crate) fn move_window(&mut self, hwnd: isize) {
        self.begin(hwnd, HTCAPTION as usize);
    }

    /// 按住窗口边缘或角：按命中的边角开始缩放。
    pub(crate) fn resize(&mut self, hwnd: isize, edge: Edge) {
        self.begin(hwnd, edge.hit_code());
    }

    fn begin(&mut self, hwnd: isize, hit_code: usize) {
        if self.active || hwnd == 0 {
            return;
        }
        let Some(lparam) = cursor_lparam() else {
            return;
        };
        // SAFETY: hwnd 是本进程创建的主窗口；ReleaseCapture 只作用于当前线程的鼠标捕获，
        // PostMessageW 只把一条非客户区左键按下消息放进窗口队列，由窗口过程交给系统处理。
        self.active = unsafe {
            ReleaseCapture();
            PostMessageW(
                hwnd as *mut core::ffi::c_void,
                WM_NCLBUTTONDOWN,
                hit_code,
                lparam,
            ) != 0
        };
    }

    /// 每帧调用：左键已经松开时收尾。原生移动 / 缩放循环会吞掉真实的 WM_LBUTTONUP，
    /// egui 仍认为左键按着时替它补发一次，标题栏拖动状态才会正常结束。
    /// 系统循环根本没启动（按下时左键已松开）也走这里，不会留下卡死的状态。
    /// 返回是否补发了消息，调用方据此请求重绘。
    pub(crate) fn sync(&mut self, hwnd: isize, egui_left_down: bool) -> bool {
        if !self.active || left_button_down() {
            return false;
        }
        self.active = false;
        if !egui_left_down || hwnd == 0 {
            return false;
        }
        // SAFETY: 同 begin；这条 WM_LBUTTONUP 由窗口过程转成「左键松开」交给 egui。
        unsafe { PostMessageW(hwnd as *mut core::ffi::c_void, WM_LBUTTONUP, 0, 0) != 0 }
    }
}

/// 光标屏幕坐标装进 WM_NCLBUTTONDOWN 的 lParam：低 16 位 x、高 16 位 y。
fn cursor_lparam() -> Option<isize> {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: point 是栈上有效变量，GetCursorPos 只写入它。
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return None;
    }
    Some(pack_lparam(point.x, point.y))
}

fn pack_lparam(x: i32, y: i32) -> isize {
    ((y as u16 as usize) << 16 | (x as u16 as usize)) as isize
}

fn left_button_down() -> bool {
    // SAFETY: 只查询物理按键状态，没有副作用。
    unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_map_to_system_hit_codes() {
        let cases = [
            (Edge::North, HTTOP),
            (Edge::South, HTBOTTOM),
            (Edge::East, HTRIGHT),
            (Edge::West, HTLEFT),
            (Edge::NorthWest, HTTOPLEFT),
            (Edge::NorthEast, HTTOPRIGHT),
            (Edge::SouthWest, HTBOTTOMLEFT),
            (Edge::SouthEast, HTBOTTOMRIGHT),
        ];
        for (edge, code) in cases {
            assert_eq!(edge.hit_code(), code as usize, "{edge:?}");
        }
    }

    #[test]
    fn lparam_carries_screen_point_in_low_words() {
        let lparam = pack_lparam(300, 40);
        assert_eq!((lparam & 0xFFFF) as i32, 300);
        assert_eq!((lparam >> 16) & 0xFFFF, 40);
        // 多显示器副屏可以是负坐标：按 16 位补码截断，系统按有符号短整型读回。
        let negative = pack_lparam(-12, -8);
        assert_eq!((negative & 0xFFFF) as u16 as i16, -12);
        assert_eq!(((negative >> 16) & 0xFFFF) as u16 as i16, -8);
    }

    #[test]
    fn unknown_window_never_becomes_active() {
        let mut drag = WindowDrag::default();
        assert!(!drag.sync(0, true));
        drag.move_window(0);
        drag.resize(0, Edge::SouthEast);
        assert!(!drag.sync(0, true));
    }
}
