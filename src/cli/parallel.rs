//! 固定数量的线程并行执行一批互不依赖的任务，结果按提交顺序返回。
//! 与主窗口一致：每个账号的状态查询各建一个平台实例，同一平台的多个账号可以同时请求网络。

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

/// 同时进行的任务数上限；再多只是把等待挪到本地，还容易触发平台限流。
const MAX_WORKERS: usize = 8;

pub(crate) fn parallel<T, R, F>(jobs: Vec<T>, work: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    run(jobs, &work, None)
}

/// 与 [`parallel`] 相同，另外把每个任务的结果在完成时立刻借给 `deliver`（在后台线程上调用），
/// 终端界面用它边查边画。结果仍按提交顺序返回。
pub(crate) fn parallel_streaming<T, R, F>(
    jobs: Vec<T>,
    work: F,
    deliver: &(dyn Fn(&R) + Sync),
) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    run(jobs, &work, Some(deliver))
}

fn run<T, R, F>(jobs: Vec<T>, work: &F, deliver: Option<&(dyn Fn(&R) + Sync)>) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    if jobs.len() < 2 {
        let mut results = Vec::new();
        for job in jobs {
            let result = work(job);
            if let Some(deliver) = deliver {
                deliver(&result);
            }
            results.push(result);
        }
        return results;
    }
    let total = jobs.len();
    let slots: Mutex<Vec<Option<T>>> = Mutex::new(jobs.into_iter().map(Some).collect());
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(total));
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..MAX_WORKERS.min(total) {
            let spawned = std::thread::Builder::new()
                .name("perch-cli-job".into())
                .spawn_scoped(scope, || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let job = slots
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .get_mut(index)
                            .and_then(Option::take);
                        let Some(job) = job else { break };
                        let result = work(job);
                        if let Some(deliver) = deliver {
                            deliver(&result);
                        }
                        results
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push((index, result));
                    }
                });
            // 线程起不来就不再尝试：剩下的任务由当前线程在下面补做。
            if let Ok(handle) = spawned {
                workers.push(handle);
            } else {
                break;
            }
        }
        for handle in workers {
            let _ = handle.join();
        }
    });
    let mut results = results
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slots = slots
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // 没被任何线程领走的任务（线程没起来，或中途异常退出）在当前线程做一遍。
    for (index, job) in slots.into_iter().enumerate() {
        if let Some(job) = job {
            let result = work(job);
            if let Some(deliver) = deliver {
                deliver(&result);
            }
            results.push((index, result));
        }
    }
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_keeps_submission_order() {
        let squares: Vec<u64> = (0..200).map(|job| job * job).collect();
        assert_eq!(parallel((0..200u64).collect(), |job| job * job), squares);
    }

    #[test]
    fn parallel_handles_empty_and_single_job() {
        assert_eq!(parallel(Vec::<u8>::new(), |job| job), Vec::<u8>::new());
        assert_eq!(parallel(vec![7u8], |job| job + 1), vec![8]);
    }
}
