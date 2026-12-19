//! 设置页里由后续功能追加的分区：活动提醒（以及之后的开机自启、备份与迁移）。
//! 与 settings_page 一样只消费应用层的快照、发出 UiEvent，不在渲染帧读写文件。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::app::settings_more::More;
use crate::core::{settings, update::Outcome};
use eframe::egui::{self, Margin, TextEdit, Ui};

/// 提醒时间输入框的草稿存在 egui 的临时状态里：输入到一半（如 “9:”）不会被立刻写回。
fn time_draft() -> egui::Id {
    egui::Id::unique("perch-reminder-time-draft")
}

fn caption(ui: &mut Ui, fonts: Fonts, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color)).wrap());
}

pub(crate) fn sections(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    more: &More,
    events: &mut Vec<UiEvent>,
) {
    reminders(ui, p, fonts, more, events);
    autostart(ui, p, fonts, more, events);
    transfer(ui, p, fonts, events);
    about(ui, p, fonts, more, events);
}

/// 「关于与更新」：显示当前版本，手动检查 Gitee Releases；只给发布页入口，不自动下载或替换。
fn about(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "关于与更新",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    caption(
        ui,
        fonts,
        &format!("当前版本 v{}", more.update.version),
        p.secondary.color32(),
    );
    ui.add_space(t::SPACE[1]);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t::SPACE[2];
        let label = if more.update.checking {
            "正在检查…"
        } else {
            "检查更新"
        };
        let check = widgets::button(
            ui,
            p,
            fonts,
            label,
            BtnKind::Secondary,
            !more.update.checking,
        );
        if widgets::activated(ui, &check) {
            events.push(UiEvent::CheckUpdate);
        }
        if matches!(&more.update.result, Some(Ok(Outcome::Available { .. }))) {
            let open = widgets::button(ui, p, fonts, "打开发布页", BtnKind::Secondary, true);
            if widgets::activated(ui, &open) {
                events.push(UiEvent::OpenUpdatePage);
            }
        }
    });
    ui.add_space(t::SPACE[1]);
    if more.update.checking {
        caption(
            ui,
            fonts,
            "正在查询 Gitee Releases 的最新版本…",
            p.secondary.color32(),
        );
    } else if let Some(result) = &more.update.result {
        match result {
            Ok(Outcome::UpToDate { .. }) => {
                caption(ui, fonts, "已是最新版本。", p.success.color32())
            }
            Ok(Outcome::Available { latest, current }) => caption(
                ui,
                fonts,
                &format!("发现新版本 v{latest}（当前 v{current}），请在发布页手动下载替换。"),
                p.warning.color32(),
            ),
            Err(message) => caption(
                ui,
                fonts,
                &format!("暂时无法检查更新：{message}"),
                p.secondary.color32(),
            ),
        }
    }
    caption(
        ui,
        fonts,
        "只查询 Gitee Releases 的最新版本号，不会自动下载、替换或重启程序；检查失败不影响账号切换与领取。",
        p.secondary.color32(),
    );
}

/// 「备份与迁移」入口：只发出打开文件选择器的事件，口令与确认在弹窗里完成。
fn transfer(ui: &mut Ui, p: &Palette, fonts: Fonts, events: &mut Vec<UiEvent>) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "备份与迁移",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    caption(
        ui,
        fonts,
        "把所有平台的账号（含登录凭据）加密成一个 .cadt-backup 文件，换机时用它恢复。口令只由你保管，忘记后无法解开；恢复只新增或合并账号，不会删除本机已有的账号。反代 Key、用量记录与设置不在备份范围内。",
        p.secondary.color32(),
    );
    ui.add_space(t::SPACE[2]);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t::SPACE[2];
        let export = widgets::button(ui, p, fonts, "导出整库备份…", BtnKind::Secondary, true);
        if widgets::activated(ui, &export) {
            events.push(UiEvent::BackupExportBegin);
        }
        let restore = widgets::button(ui, p, fonts, "从备份恢复…", BtnKind::Secondary, true);
        if widgets::activated(ui, &restore) {
            events.push(UiEvent::BackupImportBegin);
        }
    });
    ui.add_space(t::SPACE[2]);
}

fn autostart(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "启动",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    let toggle = widgets::checkbox(ui, p, fonts, more.autostart, "开机自启并收进托盘");
    if widgets::activated(ui, &toggle) {
        toggle.request_focus();
        events.push(UiEvent::SetAutostart(!more.autostart));
    }
    ui.add_space(t::SPACE[1]);
    caption(
        ui,
        fonts,
        "默认关闭。开启后在当前用户的「启动」文件夹放一个快捷方式，登录 Windows 后栖木直接收进托盘，不弹出主窗口；后台刷新、活动提醒与反代服务照常可用。不写注册表、不安装服务；程序被移动或改名后快捷方式会失效，重新开关一次即可。",
        p.secondary.color32(),
    );
    ui.add_space(t::SPACE[2]);
}

/// 时间输入框草稿的处理结果；提醒时间与自动预热时段共用。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Draft {
    /// 写成了完整且不同的时间：保存为补零后的规范形式。
    Apply(String),
    /// 没写完：保留草稿，等用户继续输入。
    Keep,
    /// 与已保存的值一致，或离开输入框时仍不完整：丢掉草稿，显示跟随设置。
    Reset,
}

pub(super) fn draft_action(draft: &str, saved: &str, blurred: bool) -> Draft {
    match settings::parse_clock(draft) {
        Some((hour, minute)) => {
            let normalized = format!("{hour:02}:{minute:02}");
            if normalized == saved {
                Draft::Reset
            } else {
                Draft::Apply(normalized)
            }
        }
        None if blurred => Draft::Reset,
        None => Draft::Keep,
    }
}

fn reminders(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "提醒",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    let toggle = widgets::checkbox(ui, p, fonts, more.reminders, "活动提醒");
    if widgets::activated(ui, &toggle) {
        toggle.request_focus();
        events.push(UiEvent::SetReminders(!more.reminders));
    }
    ui.add_space(t::SPACE[1]);
    caption(
        ui,
        fonts,
        "默认关闭。开启后每天在设定时间刷新一次各平台的额度，有可领项时通过托盘气泡提醒；当前可领的活动套餐将在 30 分钟内结束时也提醒一次。主窗口收进托盘后同样生效。",
        p.secondary.color32(),
    );
    ui.add_space(t::SPACE[2]);
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "每日提醒时间",
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        let ctx = ui.ctx().clone();
        let mut draft = ctx
            .data(|data| data.get_temp::<String>(time_draft()))
            .unwrap_or_else(|| more.reminder_time.clone());
        let edit = ui.add(
            TextEdit::singleline(&mut draft)
                .font(fonts.regular(t::BODY.size))
                .text_color(p.text.color32())
                .margin(Margin::symmetric(8, 6))
                .desired_width(76.0)
                .hint_text("HH:MM"),
        );
        match draft_action(&draft, &more.reminder_time, edit.lost_focus()) {
            Draft::Apply(time) => {
                ctx.data_mut(|data| data.insert_temp(time_draft(), draft));
                events.push(UiEvent::SetReminderTime(time));
            }
            Draft::Keep => {
                ctx.data_mut(|data| data.insert_temp(time_draft(), draft));
            }
            Draft::Reset => {
                ctx.data_mut(|data| data.remove_temp::<String>(time_draft()));
            }
        }
    });
    caption(
        ui,
        fonts,
        "提醒只在本机弹出托盘气泡，不会自动领取。后台额度刷新默认每小时一次，可在 settings.json 的 background_refresh_minutes 调整（0 为关闭）。",
        p.secondary.color32(),
    );
    ui.add_space(t::SPACE[2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_time_applies_only_when_complete_and_different() {
        assert_eq!(draft_action("9:", "10:00", false), Draft::Keep);
        assert_eq!(
            draft_action("9:", "10:00", true),
            Draft::Reset,
            "离开输入框时丢弃没写完的草稿"
        );
        assert_eq!(
            draft_action("9:30", "10:00", false),
            Draft::Apply("09:30".to_owned())
        );
        assert_eq!(
            draft_action("23:59", "10:00", false),
            Draft::Apply("23:59".to_owned())
        );
        assert_eq!(draft_action("09:30", "09:30", false), Draft::Reset);
        assert_eq!(draft_action("25:00", "10:00", false), Draft::Keep);
        assert_eq!(draft_action("", "10:00", false), Draft::Keep);
    }

    #[test]
    fn section_renders_without_emitting_events() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let more = More {
            reminders: true,
            reminder_time: "09:30".to_owned(),
            ..Default::default()
        };
        let mut events = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            sections(ui, &t::LIGHT, fonts, &more, &mut events);
        });
        output.textures_delta.clear();
        assert!(events.is_empty());
    }

    #[test]
    fn about_section_renders_each_update_state_without_events() {
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let states = [
            (false, None),
            (true, None),
            (
                false,
                Some(Ok(Outcome::UpToDate {
                    current: "0.1.0".to_owned(),
                    latest: "0.1.0".to_owned(),
                })),
            ),
            (
                false,
                Some(Ok(Outcome::Available {
                    current: "0.1.0".to_owned(),
                    latest: "0.2.0".to_owned(),
                })),
            ),
            (false, Some(Err("网络失败".to_owned()))),
        ];
        for (checking, result) in states {
            let ctx = egui::Context::default();
            let more = More {
                update: crate::app::update::View {
                    version: "0.1.0".to_owned(),
                    checking,
                    result,
                },
                ..Default::default()
            };
            let mut events = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                sections(ui, &t::LIGHT, fonts, &more, &mut events);
            });
            output.textures_delta.clear();
            assert!(events.is_empty(), "未点击时不应发出事件");
        }
    }
}
