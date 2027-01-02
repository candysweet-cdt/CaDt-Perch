//! 在主线程独立推进后台任务，避免空闲时仅为调度而向 OpenGL 提交相同画面。
use std::{cell::RefCell, marker::PhantomData, ptr, rc::Rc};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{KillTimer, SetTimer},
};

struct Callback {
    id: usize,
    tick: Box<dyn Fn()>,
}

thread_local! {
    static CALLBACK: RefCell<Option<Callback>> = const { RefCell::new(None) };
}

/// 线程定时器必须在同一线程注销。
pub(crate) struct Pulse(usize, PhantomData<Rc<()>>);

impl Pulse {
    pub(crate) fn install(tick: impl Fn() + 'static) -> Option<Self> {
        CALLBACK.with(|slot| {
            let mut slot = slot.try_borrow_mut().ok()?;
            if slot.is_some() {
                return None;
            }
            // SAFETY: 不绑定窗口，由系统分配 ID，回调只在创建它的消息线程执行。
            let id = unsafe { SetTimer(ptr::null_mut(), 0, 1000, Some(dispatch)) };
            if id == 0 {
                return None;
            }
            *slot = Some(Callback {
                id,
                tick: Box::new(tick),
            });
            Some(Self(id, PhantomData))
        })
    }
}

unsafe extern "system" fn dispatch(_: HWND, _: u32, id: usize, _: u32) {
    // KillTimer 后仍可能收到队列里的旧消息。也跳过模态消息循环造成的重入。
    let _ = CALLBACK.try_with(|slot| {
        if let Ok(slot) = slot.try_borrow_mut()
            && let Some(callback) = slot.as_ref()
            && callback.id == id
        {
            (callback.tick)();
        }
    });
}

impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: 只注销本线程注册成功的定时器。
        unsafe { KillTimer(ptr::null_mut(), self.0) };
        CALLBACK.with(|slot| slot.borrow_mut().take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMER;

    #[test]
    fn timer_advances_without_a_render_frame() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        };
        let ran = Rc::new(Cell::new(false));
        let mark = ran.clone();
        let _timer = Pulse::install(move || mark.set(true)).unwrap();
        let start = Instant::now();
        while !ran.get() && start.elapsed() < Duration::from_secs(5) {
            let mut msg = MSG::default();
            // SAFETY: 在本测试线程上仅派发本线程的计时消息。
            unsafe {
                if PeekMessageW(&mut msg, ptr::null_mut(), WM_TIMER, WM_TIMER, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ran.get());
    }

    #[test]
    fn pulse_ignores_nested_and_stale_messages() {
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        let id = Rc::new(Cell::new(0));
        let nested = id.clone();
        let timer = Pulse::install(move || {
            seen.set(seen.get() + 1);
            if seen.get() == 1 {
                // SAFETY: 回调不解引用窗口句柄，只读取本线程状态。
                unsafe { dispatch(ptr::null_mut(), WM_TIMER, nested.get(), 0) };
            }
        })
        .unwrap();
        id.set(timer.0);
        assert!(Pulse::install(|| {}).is_none());
        // SAFETY: 模拟同线程收到的定时消息，不使用真实窗口。
        unsafe {
            dispatch(ptr::null_mut(), WM_TIMER, 0, 0);
            dispatch(ptr::null_mut(), WM_TIMER, id.get(), 0);
            drop(timer);
            dispatch(ptr::null_mut(), WM_TIMER, id.get(), 0);
        }
        assert_eq!(count.get(), 1);
    }
}
