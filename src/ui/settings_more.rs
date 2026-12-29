//! 设置页里由后续功能追加的分区：活动提醒、开机自启、备份与迁移、关于与更新。
//! 与 settings_page 一样只消费应用层的快照、发出 UiEvent，不在渲染帧读写文件。

use super::{
    settings_rows::{self as rows, divider, section, toggle_row},
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::app::settings_more::More;
use crate::core::{settings, update::Outcome};
use eframe::egui::{self, Align, Label, Layout, Margin, TextEdit, Ui};

/// 提醒时间输入框的草稿存在 egui 的临时状态里：输入到一半（如 “9:”）不会被立刻写回。
fn time_draft() -> egui::Id {
    egui::Id::unique("perch-reminder-time-draft")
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

/// 「关于与更新」：版本号 + 检查更新；结果单独一行，有新版本时右侧给发布页入口。
fn about(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    section(ui, p, fonts, "关于与更新", |ui| {
        rows::content_row(ui, 48.0, |ui| {
            ui.label(widgets::rich(
                format!("版本 v{}", more.update.version),
                fonts.regular(t::BODY.size),
                p.text.color32(),
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                    check.request_focus();
                    events.push(UiEvent::CheckUpdate);
                }
            });
        });
        divider(ui, p);
        if toggle_row(
            ui,
            p,
            fonts,
            "自动检查更新",
            None,
            None,
            more.auto_check_update,
            true,
        ) {
            events.push(UiEvent::SetAutoCheckUpdate(!more.auto_check_update));
        }
        let status = if more.update.checking {
            Some(("正在检查…".to_owned(), p.secondary.color32(), false))
        } else {
            match &more.update.result {
                Some(Ok(Outcome::UpToDate { .. })) => {
                    Some(("已是最新版本".to_owned(), p.success.color32(), false))
                }
                Some(Ok(Outcome::Available { latest, .. })) => {
                    Some((format!("发现新版本 v{latest}"), p.warning.color32(), true))
                }
                Some(Err(message)) => {
                    Some((format!("检查失败：{message}"), p.warning.color32(), false))
                }
                None => None,
            }
        };
        if let Some((text, color, offer_release)) = status {
            divider(ui, p);
            rows::content_row(ui, 44.0, |ui| {
                ui.add(
                    Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color))
                        .truncate(),
                );
                if offer_release {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let open = widgets::link_button(ui, p, fonts, "打开发布页", true);
                        if widgets::activated(ui, &open) {
                            open.request_focus();
                            events.push(UiEvent::OpenUpdatePage);
                        }
                    });
                }
            });
        }
    });
}

/// 「备份与迁移」入口：只发出打开文件选择器的事件，口令与确认在弹窗里完成。
fn transfer(ui: &mut Ui, p: &Palette, fonts: Fonts, events: &mut Vec<UiEvent>) {
    section(ui, p, fonts, "备份与迁移", |ui| {
        rows::content_row(ui, 56.0, |ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            let export = widgets::button(ui, p, fonts, "导出整库备份…", BtnKind::Secondary, true);
            if widgets::activated(ui, &export) {
                export.request_focus();
                events.push(UiEvent::BackupExportBegin);
            }
            let restore = widgets::button(ui, p, fonts, "从备份恢复…", BtnKind::Secondary, true);
            if widgets::activated(ui, &restore) {
                restore.request_focus();
                events.push(UiEvent::BackupImportBegin);
            }
        });
    });
}

fn autostart(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    section(ui, p, fonts, "启动", |ui| {
        if toggle_row(
            ui,
            p,
            fonts,
            "开机自启并收进托盘",
            None,
            None,
            more.autostart,
            true,
        ) {
            events.push(UiEvent::SetAutostart(!more.autostart));
        }
    });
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

fn time_field(ui: &mut Ui, p: &Palette, fonts: Fonts, saved: &str, events: &mut Vec<UiEvent>) {
    let ctx = ui.ctx().clone();
    let mut draft = ctx
        .data(|data| data.get_temp::<String>(time_draft()))
        .unwrap_or_else(|| saved.to_owned());
    let edit = ui.add(
        TextEdit::singleline(&mut draft)
            .font(fonts.regular(t::BODY.size))
            .text_color(p.text.color32())
            .margin(Margin::symmetric(8, 6))
            .desired_width(76.0)
            .hint_text("HH:MM"),
    );
    match draft_action(&draft, saved, edit.lost_focus()) {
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
}

fn reminders(ui: &mut Ui, p: &Palette, fonts: Fonts, more: &More, events: &mut Vec<UiEvent>) {
    section(ui, p, fonts, "提醒", |ui| {
        if toggle_row(ui, p, fonts, "活动提醒", None, None, more.reminders, true) {
            events.push(UiEvent::SetReminders(!more.reminders));
        }
        if more.reminders {
            divider(ui, p);
            rows::content_row(ui, 48.0, |ui| {
                ui.label(widgets::rich(
                    "每日提醒时间",
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    time_field(ui, p, fonts, &more.reminder_time, events);
                });
            });
        } else {
            ui.ctx()
                .data_mut(|data| data.remove_temp::<String>(time_draft()));
        }
        divider(ui, p);
        let percent = more.quota_alert_percent;
        if toggle_row(
            ui,
            p,
            fonts,
            "额度预警",
            None,
            Some(("余量偏低或预计提前用尽", p.secondary.color32())),
            percent > 0,
            true,
        ) {
            events.push(UiEvent::SetQuotaAlert(if percent == 0 { 20 } else { 0 }));
        }
        if percent > 0 {
            divider(ui, p);
            rows::content_row(ui, 48.0, |ui| {
                let name = ui.label(widgets::rich(
                    "剩余不超过",
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                let id = ui.make_persistent_id("quota-percent-draft");
                let mut value = ui.data(|d| d.get_temp::<u8>(id)).unwrap_or(percent);
                let edit = ui
                    .add(
                        egui::DragValue::new(&mut value)
                            .range(1..=100)
                            .suffix("%")
                            .update_while_editing(false),
                    )
                    .labelled_by(name.id);
                if edit.dragged() {
                    ui.data_mut(|d| d.insert_temp(id, value));
                } else {
                    ui.data_mut(|d| d.remove_temp::<u8>(id));
                    if (edit.drag_stopped() || edit.changed()) && value != percent {
                        events.push(UiEvent::SetQuotaAlert(value));
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, RawInput, Shape};

    fn fonts() -> Fonts {
        Fonts {
            has_cjk: false,
            has_bold: false,
        }
    }

    fn texts(out: &egui::FullOutput) -> Vec<String> {
        fn collect(shape: &Shape, into: &mut Vec<String>) {
            match shape {
                Shape::Text(text) => into.push(text.galley.job.text.clone()),
                Shape::Vec(parts) => {
                    for part in parts {
                        collect(part, into);
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for clipped in &out.shapes {
            collect(&clipped.shape, &mut found);
        }
        found
    }

    fn render(more: &More, width: f32) -> (Vec<String>, Vec<UiEvent>) {
        let ctx = Context::default();
        let mut events = Vec::new();
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 720.0),
                )),
                ..Default::default()
            },
            |ui| {
                sections(ui, &t::LIGHT, fonts(), more, &mut events);
            },
        );
        out.textures_delta.clear();
        (texts(&out), events)
    }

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
        let more = More {
            reminders: true,
            reminder_time: "09:30".to_owned(),
            ..Default::default()
        };
        let (texts, events) = render(&more, 700.0);
        assert!(events.is_empty());
        for needle in [
            "提醒",
            "活动提醒",
            "每日提醒时间",
            "启动",
            "开机自启并收进托盘",
            "备份与迁移",
            "导出整库备份…",
            "从备份恢复…",
            "关于与更新",
        ] {
            assert!(
                texts.iter().any(|text| text == needle),
                "缺少 {needle}：{texts:?}"
            );
        }
        assert!(
            !texts
                .iter()
                .any(|text| text.contains("默认关闭。开启后") || text.contains("不写注册表")),
            "不应再出现解释型长文案：{texts:?}"
        );
    }

    #[test]
    fn reminder_time_row_only_shows_when_reminders_are_on() {
        let off = More {
            reminders: false,
            reminder_time: "09:30".to_owned(),
            ..Default::default()
        };
        let (texts, _) = render(&off, 700.0);
        assert!(!texts.iter().any(|text| text == "每日提醒时间"));
        let on = More {
            reminders: true,
            reminder_time: "09:30".to_owned(),
            ..Default::default()
        };
        let (texts, _) = render(&on, 700.0);
        assert!(texts.iter().any(|text| text == "每日提醒时间"));
    }

    #[test]
    fn about_section_renders_each_update_state_without_events() {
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
            let more = More {
                reminders: false,
                update: crate::app::update::View {
                    version: "0.1.0".to_owned(),
                    checking,
                    result: result.clone(),
                },
                ..Default::default()
            };
            let (texts, events) = render(&more, 700.0);
            assert!(events.is_empty(), "未点击时不应发出事件");
            assert!(texts.iter().any(|text| text == "版本 v0.1.0"));
            match &result {
                Some(Ok(Outcome::UpToDate { .. })) => {
                    assert!(texts.iter().any(|text| text == "已是最新版本"))
                }
                Some(Ok(Outcome::Available { .. })) => {
                    assert!(texts.iter().any(|text| text == "发现新版本 v0.2.0"));
                    assert!(texts.iter().any(|text| text == "打开发布页"));
                }
                Some(Err(_)) => {
                    assert!(texts.iter().any(|text| text == "检查失败：网络失败"));
                    assert!(!texts.iter().any(|text| text == "打开发布页"));
                }
                _ => {}
            }
        }
    }
}
