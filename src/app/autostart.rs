//! 开机自启的设置：创建 / 删除「启动」文件夹里的快捷方式在后台线程做，界面只读写设置与提示。

use super::{App, AppEvent};
use crate::core::autostart::{self, Status};

impl App {
    /// 后台读取开机自启的实际状态（快捷方式是否还在、是否仍指向当前程序）。
    pub(crate) fn request_autostart_status(&mut self) {
        if self.autostart_loading {
            return;
        }
        self.autostart_loading = true;
        let spawned = self.queue.spawn(move |sink| {
            sink.send(AppEvent::AutostartStatus(
                autostart::status().map_err(|error| error.to_string()),
            ))
        });
        if spawned.is_err() {
            self.autostart_loading = false;
        }
    }

    /// 打开或关闭开机自启；结果回来后更新设置并保存。
    pub(crate) fn set_autostart(&mut self, on: bool) {
        if self.autostart_loading {
            return;
        }
        self.autostart_loading = true;
        let spawned = self.queue.spawn(move |sink| {
            sink.send(AppEvent::AutostartSet(
                on,
                autostart::set(on).map_err(|error| error.to_string()),
            ))
        });
        if spawned.is_err() {
            self.autostart_loading = false;
        }
    }

    pub(super) fn autostart_status_loaded(&mut self, result: Result<Status, String>) {
        self.autostart_loading = false;
        match result {
            Ok(status) => {
                self.settings.autostart = status.enabled;
                if status.stale {
                    self.settings_error = Some(
                        "开机自启的快捷方式指向的程序与当前程序不一致（exe 可能被移动或改名过）。请重新开关一次。"
                            .to_owned(),
                    );
                }
            }
            Err(error) => self.settings_error = Some(error),
        }
    }

    pub(super) fn autostart_set_done(&mut self, on: bool, result: Result<(), String>) {
        self.autostart_loading = false;
        match result {
            Ok(()) => {
                self.settings.autostart = on;
                self.save_settings();
            }
            Err(error) => self.settings_error = Some(error),
        }
    }
}
