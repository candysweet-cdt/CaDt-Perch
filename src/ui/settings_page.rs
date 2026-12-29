//! 设置页面：账号联系方式脱敏与 WorkBuddy 会话保留（实验）开关。
//! 只呈现标题、开关与一行状态；渲染帧只发出 UiEvent，读写与持久化由应用层完成。

use super::{
    segmented,
    settings_rows::{content_row, divider, section, toggle_row},
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
    workbench::UiEvent,
};
use crate::core::settings::ThemeChoice;
use eframe::egui::{self, Align, Layout, ScrollArea, Ui};

/// 外观主题分段选项：(设置值，可见文案，读屏名称)。
const THEME_OPTIONS: [(ThemeChoice, &str, &str); 3] = [
    (ThemeChoice::System, "跟随系统", "外观主题：跟随系统"),
    (ThemeChoice::Light, "浅色", "外观主题：浅色"),
    (ThemeChoice::Dark, "深色", "外观主题：深色"),
];

fn theme_title(ui: &mut Ui, p: &Palette, fonts: Fonts) {
    ui.label(widgets::rich(
        "外观主题",
        fonts.regular(t::BODY.size),
        p.text.color32(),
    ));
}

fn theme_control(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    selected: usize,
    events: &mut Vec<UiEvent>,
) {
    let options: Vec<(&str, String)> = THEME_OPTIONS
        .iter()
        .map(|(_, label, name)| (*label, (*name).to_owned()))
        .collect();
    if let Some(next) = segmented::show(ui, p, fonts, "settings-theme", &options, selected, true) {
        events.push(UiEvent::SetTheme(THEME_OPTIONS[next].0));
    }
}

/// 主题选择行：左侧标题、右侧分段控件；页面太窄时控件换到下一行，避免互相挤压或溢出。
fn theme_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    current: ThemeChoice,
    events: &mut Vec<UiEvent>,
) {
    let selected = THEME_OPTIONS
        .iter()
        .position(|(theme, _, _)| *theme == current)
        .unwrap_or(0);
    // 三段分段控件约 264 DIP，加上标题与内边距需要约 360 DIP。
    if ui.available_width() >= 360.0 {
        content_row(ui, 48.0, |ui| {
            theme_title(ui, p, fonts);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme_control(ui, p, fonts, selected, events);
            });
        });
    } else {
        content_row(ui, 36.0, |ui| theme_title(ui, p, fonts));
        content_row(ui, 44.0, |ui| theme_control(ui, p, fonts, selected, events));
    }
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

            section(ui, p, fonts, "隐私与显示", |ui| {
                theme_row(ui, p, fonts, more.theme, events);
                divider(ui, p);
                let mask_note = if mask_contacts {
                    ("邮箱、手机号与账号 ID 打码显示", p.secondary.color32())
                } else {
                    ("正在显示完整联系方式", p.warning.color32())
                };
                if toggle_row(
                    ui,
                    p,
                    fonts,
                    "隐藏账号联系方式",
                    None,
                    Some(mask_note),
                    mask_contacts,
                    true,
                ) {
                    events.push(UiEvent::SetMaskContacts(!mask_contacts));
                }
                divider(ui, p);
                let preserve_note = workbuddy_preserve_sessions.then(|| {
                    (
                        workbuddy_status.unwrap_or("尚无切号记录"),
                        p.secondary.color32(),
                    )
                });
                if toggle_row(
                    ui,
                    p,
                    fonts,
                    "切号时保留本地会话",
                    Some("实验"),
                    preserve_note,
                    workbuddy_preserve_sessions,
                    true,
                ) {
                    events.push(UiEvent::SetWorkbuddyPreserveSessions(
                        !workbuddy_preserve_sessions,
                    ));
                }
            });

            // 提醒、开机自启、备份与迁移、关于与更新；同样只发出 UiEvent。
            super::settings_more::sections(ui, p, fonts, more, events);

            if let Some(error) = error {
                ui.add_space(t::SPACE[3]);
                ui.add(
                    egui::Label::new(widgets::rich(
                        error,
                        fonts.regular(t::CAPTION.size),
                        p.warning.color32(),
                    ))
                    .wrap(),
                );
            }
            ui.add_space(t::SPACE[4]);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings_more::More;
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

    fn render(
        mask: bool,
        preserve: bool,
        status: Option<&str>,
        width: f32,
    ) -> (Vec<String>, Vec<UiEvent>, f32) {
        let ctx = Context::default();
        let more = More {
            reminders: true,
            reminder_time: "09:30".to_owned(),
            autostart: false,
            ..Default::default()
        };
        let mut events = Vec::new();
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    &t::LIGHT,
                    fonts(),
                    mask,
                    preserve,
                    status,
                    &more,
                    None,
                    &mut events,
                );
            },
        );
        out.textures_delta.clear();
        let mut right = 0.0_f32;
        for clipped in &out.shapes {
            if let Shape::Text(text) = &clipped.shape {
                right = right.max(text.visual_bounding_rect().right());
            }
        }
        (texts(&out), events, right)
    }

    #[test]
    fn settings_show_concise_labels_and_state_instead_of_paragraphs() {
        let (texts, events, _) = render(true, false, None, 720.0);
        assert!(events.is_empty(), "只渲染不产生事件");
        for needle in [
            "设置",
            "隐私与显示",
            "外观主题",
            "跟随系统",
            "浅色",
            "深色",
            "隐藏账号联系方式",
            "邮箱、手机号与账号 ID 打码显示",
            "切号时保留本地会话",
            "实验",
            "活动提醒",
            "每日提醒时间",
            "开机自启并收进托盘",
            "导出整库备份…",
            "从备份恢复…",
            "检查更新",
            "自动检查更新",
        ] {
            assert!(
                texts.iter().any(|text| text == needle),
                "缺少 {needle}：{texts:?}"
            );
        }
        assert!(
            !texts
                .iter()
                .any(|text| text.contains("开启后") || text.contains("此设置只影响")),
            "不应再出现解释型长文案：{texts:?}"
        );
        assert!(!texts.iter().any(|text| text == "尚无切号记录"));
    }

    #[test]
    fn mask_off_switches_subtitle_to_warning_and_preserve_shows_status() {
        let (texts, events, _) = render(false, true, Some("上次切号：已整理 3 个会话"), 720.0);
        assert!(events.is_empty());
        assert!(texts.iter().any(|text| text == "正在显示完整联系方式"));
        assert!(texts.iter().any(|text| text == "上次切号：已整理 3 个会话"));
    }

    #[test]
    fn narrow_width_keeps_text_inside_the_page() {
        let (texts, _, right) = render(true, true, None, 328.0);
        assert!(texts.iter().any(|text| text == "外观主题"));
        assert!(texts.iter().any(|text| text == "跟随系统"));
        assert!(texts.iter().any(|text| text == "隐藏账号联系方式"));
        assert!(right <= 328.0, "窄窗下文字溢出：{right}");
    }

    /// 渲染一帧设置页，返回事件和「深色」分段的中心位置。
    fn frame(
        ctx: &Context,
        input: Vec<egui::Event>,
        more: &More,
    ) -> (Vec<UiEvent>, Option<egui::Pos2>) {
        fn find(shape: &Shape, center: &mut Option<egui::Pos2>) {
            match shape {
                Shape::Text(text) if text.galley.job.text == "深色" => {
                    *center = Some(text.visual_bounding_rect().center());
                }
                Shape::Vec(parts) => {
                    for part in parts {
                        find(part, center);
                    }
                }
                _ => {}
            }
        }
        let mut events = Vec::new();
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 900.0),
                )),
                events: input,
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    &t::LIGHT,
                    fonts(),
                    true,
                    false,
                    None,
                    more,
                    None,
                    &mut events,
                );
            },
        );
        out.textures_delta.clear();
        let mut center = None;
        for clipped in &out.shapes {
            find(&clipped.shape, &mut center);
        }
        (events, center)
    }

    #[test]
    fn choosing_a_theme_emits_the_picked_choice() {
        let ctx = Context::default();
        let more = More::default();
        let (_, center) = frame(&ctx, vec![], &more);
        let pos = center.expect("应绘制「深色」分段");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut picked = Vec::new();
        for input in [
            vec![],
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![button(false)],
        ] {
            picked.extend(frame(&ctx, input, &more).0);
        }
        assert!(
            picked
                .iter()
                .any(|event| matches!(event, UiEvent::SetTheme(ThemeChoice::Dark))),
            "点击深色应发出 SetTheme(Dark)"
        );
    }
}
