//! 检查更新：只查 Gitee Releases 的版本号，不下载、不替换程序。
//! 手动（设置页按钮或点版本号）与自动定期检查共用同一条后台查询；失败只记录为可读提示。

use super::{App, AppEvent};
use crate::core::update::{self, Outcome};
use std::time::{Duration, Instant};

/// 自动检查更新的周期。
const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// 设置页「关于与更新」区读取的快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct View {
    pub version: String,
    pub checking: bool,
    pub result: Option<Result<Outcome, String>>,
}

/// 检查更新的进行状态与最近一次结果；只在内存里，不写设置文件。
#[derive(Default)]
pub(crate) struct State {
    checking: bool,
    result: Option<Result<Outcome, String>>,
    last_check: Option<Instant>,
}

/// 是否该发起一次自动检查：开启、未在检查、且从未检查或已过周期。
fn auto_check_due(
    enabled: bool,
    checking: bool,
    last_check: Option<Instant>,
    now: Instant,
) -> bool {
    enabled
        && !checking
        && last_check.is_none_or(|at| {
            now.checked_duration_since(at)
                .is_some_and(|elapsed| elapsed >= AUTO_CHECK_INTERVAL)
        })
}

impl App {
    pub(crate) fn update_view(&self) -> View {
        View {
            version: update::CURRENT_VERSION.to_owned(),
            checking: self.update.checking,
            result: self.update.result.clone(),
        }
    }

    /// 已发现新版本时返回最新版本号（用于侧栏底部「更新」按钮）。
    pub(crate) fn update_available(&self) -> Option<&str> {
        match &self.update.result {
            Some(Ok(Outcome::Available { latest, .. })) => Some(latest.as_str()),
            _ => None,
        }
    }

    pub(crate) fn auto_check_update(&self) -> bool {
        self.settings.auto_check_update
    }

    /// 自动检查更新开关；开启时立即检查一次。
    pub(crate) fn set_auto_check_update(&mut self, on: bool) {
        if self.settings.auto_check_update == on {
            return;
        }
        self.settings.auto_check_update = on;
        self.save_settings();
        if on {
            self.check_update();
        }
    }

    /// 每帧调用：自动检查到点或应用刚启动时检查一次。
    pub(crate) fn tick_update(&mut self) {
        if auto_check_due(
            self.settings.auto_check_update,
            self.update.checking,
            self.update.last_check,
            Instant::now(),
        ) {
            self.check_update();
        }
    }

    /// 手动或自动检查更新；检查中不重复发起。
    pub(crate) fn check_update(&mut self) {
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        self.update.last_check = Some(Instant::now());
        self.update.result = None;
        let spawned = self.queue.spawn(|sink| {
            let result = update::check().map_err(|error| error.message().to_owned());
            sink.send(AppEvent::UpdateChecked(result));
        });
        if spawned.is_err() {
            self.update.checking = false;
            self.update.result = Some(Err("后台任务无法启动，请稍后再试。".to_owned()));
        }
    }

    pub(super) fn update_checked(&mut self, result: Result<Outcome, String>) {
        self.update.checking = false;
        self.update.result = Some(result);
    }

    /// 在系统浏览器打开 Gitee Releases 发布页（固定地址，不采用接口返回的链接）。
    pub(crate) fn open_update_page(&mut self) {
        let _ = self.queue.spawn(|_| {
            super::official::open_https(update::RELEASES_URL);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_check_due_on_startup_and_after_interval_only() {
        let now = Instant::now();
        assert!(auto_check_due(true, false, None, now));
        assert!(!auto_check_due(false, false, None, now));
        assert!(!auto_check_due(true, true, None, now));
        assert!(!auto_check_due(true, false, Some(now), now));
        let earlier = now
            .checked_sub(AUTO_CHECK_INTERVAL + Duration::from_secs(1))
            .expect("Instant 应可回退测试间隔");
        assert!(auto_check_due(true, false, Some(earlier), now));
    }
}
