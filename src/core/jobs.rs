//! 轻量后台任务：工作线程只做阻塞操作，把结果放进共享队列并 `PostMessage` 唤醒主线程。
//! 不引入异步运行时；工作线程不直接操作窗口或控件。

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicIsize, Ordering},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

/// 后台任务结果就绪的自定义窗口消息；主线程收到后用 [`JobQueue::drain`] 取走全部结果。
pub const WM_JOB_READY: u32 = WM_APP + 0x10;

struct Shared<T> {
    hwnd: AtomicIsize,
    results: Mutex<Vec<T>>,
}

/// 主线程持有的队列：绑定/解绑窗口、取走结果、派生发送端并启动工作线程。
pub struct JobQueue<T> {
    shared: Arc<Shared<T>>,
}

/// 交给工作线程的发送端：把结果入队并按需投递唤醒消息。
#[derive(Clone)]
pub struct JobSender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> Default for JobQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> JobQueue<T> {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                hwnd: AtomicIsize::new(0),
                results: Mutex::new(Vec::new()),
            }),
        }
    }

    /// 绑定窗口；之后后台结果会向该窗口投递 [`WM_JOB_READY`]。
    pub fn attach(&self, hwnd: HWND) {
        self.shared.hwnd.store(hwnd as isize, Ordering::Release);
    }

    /// 窗口销毁前调用；之后结果只入队不投递消息。
    pub fn detach(&self) {
        self.shared.hwnd.store(0, Ordering::Release);
    }

    pub fn sender(&self) -> JobSender<T> {
        JobSender {
            shared: Arc::clone(&self.shared),
        }
    }

    /// 主线程取走全部已完成结果（保留投递顺序）。
    pub fn drain(&self) -> Vec<T> {
        let mut results = self
            .shared
            .results
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *results)
    }
}

impl<T: Send + 'static> JobQueue<T> {
    /// 在后台线程执行 `task`；线程创建失败时不执行并返回错误，由调用方复位状态。
    pub fn spawn(&self, task: impl FnOnce(JobSender<T>) + Send + 'static) -> std::io::Result<()> {
        let sender = self.sender();
        std::thread::Builder::new()
            .name("cadt-perch-job".into())
            .spawn(move || task(sender))
            .map(|_| ())
    }
}

impl<T: Send> JobSender<T> {
    /// 把结果放入队列并唤醒主线程；窗口已销毁时消息会被系统丢弃，不会触碰界面。
    pub fn send(&self, value: T) {
        {
            let mut results = self
                .shared
                .results
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            results.push(value);
        }
        let hwnd = self.shared.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            // SAFETY: 句柄来自同进程窗口；窗口已销毁时 PostMessageW 只返回失败，结果仍留在队列里。
            unsafe {
                PostMessageW(hwnd as HWND, WM_JOB_READY, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn results_queue_in_order_without_window() {
        let queue = JobQueue::<u32>::new();
        let sender = queue.sender();
        sender.send(2);
        sender.send(1);
        sender.send(3);
        assert_eq!(queue.drain(), vec![2, 1, 3]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn spawn_runs_task_and_reports_result() {
        let queue = JobQueue::<u32>::new();
        queue
            .spawn(|sender| {
                sender.send(41);
                sender.send(42);
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            seen.extend(queue.drain());
            if seen.len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![41, 42]);
    }

    #[test]
    fn detach_stops_delivery_but_queue_stays_readable() {
        let queue = JobQueue::<u8>::new();
        queue.detach();
        let sender = queue.sender();
        sender.send(7);
        assert_eq!(queue.drain(), vec![7]);
    }
}
