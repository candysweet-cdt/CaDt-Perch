//! 弹出层定位所需的屏幕工作区查询：返回光标所在显示器去掉任务栏后的物理像素范围。

use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::WindowsAndMessaging::GetCursorPos,
};

/// 光标所在显示器的工作区（物理像素）：`(left, top, right, bottom)`。
/// 仅用于把弹出菜单夹在屏幕可见范围内；查询失败时调用方退回主窗口范围。
pub(crate) fn cursor_work_area() -> Option<(i32, i32, i32, i32)> {
    // SAFETY: 只传入本函数栈上的 POINT/MONITORINFO 指针，结构体先清零并设置 cbSize。
    unsafe {
        let mut cursor = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut cursor) == 0 {
            return None;
        }
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        Some((
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        ))
    }
}
