//! 设置页里后续功能追加的分区所需的数据快照：活动提醒、开机自启、备份与迁移。
//! 界面每帧取一次，只读；写入走各自的应用层方法。

use super::App;

/// 设置页一次渲染所需的追加设置。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct More {
    /// 界面外观主题（跟随系统 / 浅色 / 深色）。
    pub theme: crate::core::settings::ThemeChoice,
    pub reminders: bool,
    pub quota_alert_percent: u8,
    pub reminder_time: String,
    pub autostart: bool,
    /// 自动检查更新开关。
    pub auto_check_update: bool,
    /// 「关于与更新」：当前版本、是否在检查与最近一次结果。
    pub update: super::update::View,
}

impl App {
    pub(crate) fn settings_more(&self) -> More {
        More {
            theme: self.settings.theme,
            reminders: self.settings.reminders,
            quota_alert_percent: self.settings.quota_alert_percent,
            reminder_time: self.settings.reminder_time.clone(),
            autostart: self.settings.autostart,
            auto_check_update: self.settings.auto_check_update,
            update: self.update_view(),
        }
    }
}
