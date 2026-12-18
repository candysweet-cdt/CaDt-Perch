//! 轻量后台任务：工作线程只做阻塞操作，把结果放进共享队列并调用唤醒回调。
//! 不引入异步运行时；工作线程不直接操作界面，只请求重绘。

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

type Waker = Arc<dyn Fn() + Send + Sync>;

struct Shared<T> {
    attached: AtomicBool,
    waker: Mutex<Option<Waker>>,
    results: Mutex<Vec<T>>,
}

/// 主线程持有的队列：绑定/解绑唤醒回调、取走结果、派生发送端并启动工作线程。
pub struct JobQueue<T> {
    shared: Arc<Shared<T>>,
}

/// 交给工作线程的发送端：把结果入队并按需调用唤醒回调。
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
                attached: AtomicBool::new(false),
                waker: Mutex::new(None),
                results: Mutex::new(Vec::new()),
            }),
        }
    }

    /// 绑定界面唤醒回调（例如 `egui::Context::request_repaint`）；之后每次结果入队都会调用。
    pub fn attach(&self, waker: impl Fn() + Send + Sync + 'static) {
        *self
            .shared
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(waker));
        self.shared.attached.store(true, Ordering::Release);
    }

    /// 界面销毁前调用；之后结果只入队不再唤醒。
    pub fn detach(&self) {
        self.shared.attached.store(false, Ordering::Release);
        self.shared
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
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
    /// 把结果放入队列并请求界面重绘；界面已销毁时只入队，不会触碰窗口。
    pub fn send(&self, value: T) {
        {
            let mut results = self
                .shared
                .results
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            results.push(value);
        }
        if self.shared.attached.load(Ordering::Acquire) {
            let waker = self
                .shared
                .waker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(wake) = waker {
                wake();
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
        let woken = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&woken);
        queue.attach(move || {
            flag.store(true, Ordering::Release);
        });
        queue.detach();
        let sender = queue.sender();
        sender.send(7);
        assert!(!woken.load(Ordering::Acquire));
        assert_eq!(queue.drain(), vec![7]);
    }

    #[test]
    fn attached_waker_is_called_after_send() {
        let queue = JobQueue::<u8>::new();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        queue.attach(move || {
            seen.fetch_add(1, Ordering::AcqRel);
        });
        queue.sender().send(1);
        assert_eq!(count.load(Ordering::Acquire), 1);
        assert_eq!(queue.drain(), vec![1]);
    }
}
