//! 设置页面：账号联系方式脱敏与 WorkBuddy 会话保留（实验）开关。
//! 渲染帧只发出 UiEvent，读写与持久化由应用层完成。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
    workbench::UiEvent,
};
use eframe::egui::{self, ScrollArea, Ui};

fn caption(ui: &mut Ui, _p: &Palette, fonts: Fonts, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color)).wrap());
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    mask_contacts: bool,
    workbuddy_preserve_sessions: bool,
    workbuddy_status: Option<&str>,
    more: &crate::app::settings_more::More,
    error: Option<&str>,
    events: &mut Vec<UiEvent>,
) {
    ScrollArea::vertical()
        .id_salt("settings-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(widgets::rich(
                "设置",
                fonts.strong(t::HEADING.size),
                p.text.color32(),
            ));

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                "显示与隐私",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[2]);
            let toggle = widgets::checkbox(ui, p, fonts, mask_contacts, "账号联系方式脱敏");
            if widgets::activated(ui, &toggle) {
                toggle.request_focus();
                events.push(UiEvent::SetMaskContacts(!mask_contacts));
            }
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                p,
                fonts,
                "开启后，账号列表里的邮箱、手机号与账号 ID 按中间部分打码显示（如 a***e@example.com、131****8063）。关闭后按完整原始值显示，便于核对自己本机的多个账号。",
                p.secondary.color32(),
            );
            ui.add_space(t::SPACE[2]);
            let state = if mask_contacts {
                "当前：已开启（默认）"
            } else {
                "当前：已关闭"
            };
            ui.label(widgets::rich(
                state,
                fonts.regular(t::CAPTION.size),
                if mask_contacts {
                    p.secondary.color32()
                } else {
                    p.warning.color32()
                },
            ));
            if !mask_contacts {
                caption(
                    ui,
                    p,
                    fonts,
                    "现在界面会显示完整的联系方式；截图或分享屏幕时请注意隐私。",
                    p.warning.color32(),
                );
            }
            caption(
                ui,
                p,
                fonts,
                "此设置只影响栖木界面里的展示，不改动客户端登录、已保存的账号或凭据；切换后账号列表会重新读取。",
                p.secondary.color32(),
            );

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                "WorkBuddy 本地会话（实验）",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[2]);
            let preserve = widgets::checkbox(
                ui,
                p,
                fonts,
                workbuddy_preserve_sessions,
                "切号时保留本地会话（实验）",
            );
            if widgets::activated(ui, &preserve) {
                preserve.request_focus();
                events.push(UiEvent::SetWorkbuddyPreserveSessions(
                    !workbuddy_preserve_sessions,
                ));
            }
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                p,
                fonts,
                "默认关闭。开启后，切号前在本机记录会话归属并备份客户端会话库，切号后只修改归属不一致的本地会话；不移动正文，不改云端同步映射，也不增减会话。",
                p.secondary.color32(),
            );
            caption(
                ui,
                p,
                fonts,
                "需要客户端完全退出。遇到未识别的数据库版本、空间或云端归属不一致、备份失败时会自动跳过本次整理，不影响普通切号。",
                p.secondary.color32(),
            );
            ui.add_space(t::SPACE[1]);
            ui.label(widgets::rich(
                if workbuddy_preserve_sessions {
                    "当前：已开启（实验）"
                } else {
                    "当前：已关闭（默认）"
                },
                fonts.regular(t::CAPTION.size),
                if workbuddy_preserve_sessions {
                    p.warning.color32()
                } else {
                    p.secondary.color32()
                },
            ));
            if workbuddy_preserve_sessions {
                ui.add_space(t::SPACE[1]);
                if let Some(status) = workbuddy_status {
                    caption(ui, p, fonts, status, p.secondary.color32());
                } else {
                    caption(
                        ui,
                        p,
                        fonts,
                        "尚无切号记录；下次切号后这里会显示整理结果。",
                        p.secondary.color32(),
                    );
                }
            }
            // 提醒、开机自启、备份与迁移等后续分区；同样只发出 UiEvent。
            super::settings_more::sections(ui, p, fonts, more, events);
            if let Some(error) = error {
                ui.add_space(t::SPACE[2]);
                caption(ui, p, fonts, error, p.warning.color32());
            }
            ui.add_space(t::SPACE[4]);
        });
}
