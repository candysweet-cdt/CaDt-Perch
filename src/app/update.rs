//! 手动「检查更新」：只查 Gitee Releases 的版本号，不下载、不替换程序。
//! 网络查询在后台线程；失败只记录为可读提示，不影响任何账号操作。

use super::{App, AppEvent};
use crate::core::update::{self, Outcome};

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
}

impl App {
    pub(crate) fn update_view(&self) -> View {
        View {
            version: update::CURRENT_VERSION.to_owned(),
            checking: self.update.checking,
            result: self.update.result.clone(),
        }
    }

    /// 手动检查更新；检查中不重复发起。
    pub(crate) fn check_update(&mut self) {
        if self.update.checking {
            return;
        }
        self.update.checking = true;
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
