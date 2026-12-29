//! 添加 / 编辑定时任务模态框，以及删除任务的二次确认模态框。
//! 渲染帧仅编辑本地草稿并发出 UiEvent，实际校验与落盘由应用层完成。

mod form;

pub(crate) use form::FormState;

use super::{
    segmented,
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::{
    app::scheduler::{PlatformOption, format_unix},
    core::{
        clock,
        model::{detail_text, masking},
        schedule::{self, ScheduleMode},
    },
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Response, Role, ScrollArea,
    Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use std::time::SystemTime;

const RETRY_INTERVALS: [u32; 4] = [60, 180, 300, 600];
const CRON_PRESETS: [(&str, &str); 4] = [
    ("每天 09:00", "0 9 * * *"),
    ("每周五 21:00", "0 21 * * 5"),
    ("工作日 09:00", "0 9 * * 1-5"),
    ("每 6 小时", "0 */6 * * *"),
];

pub(crate) enum ModalState {
    Edit(Box<FormState>),
    Delete {
        task_id: String,
        task_name: String,
        focus: bool,
    },
}

pub(crate) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    platforms: &[PlatformOption],
    state: &mut ModalState,
    events: &mut Vec<UiEvent>,
) {
    let done = match state {
        ModalState::Delete {
            task_id,
            task_name,
            focus,
        } => show_delete_confirm(ctx, p, fonts, task_id, task_name, focus, events),
        ModalState::Edit(form) => show_edit_modal(ctx, p, fonts, platforms, form, events),
    };
    if done {
        events.push(UiEvent::ScheduleModalClose);
    }
}

fn show_delete_confirm(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    task_id: &str,
    task_name: &str,
    focus: &mut bool,
    events: &mut Vec<UiEvent>,
) -> bool {
    let response = modal_shell(ctx, p, "perch-schedule-delete-modal", 372.0, |ui, _| {
        let mut close = false;
        ui.label(widgets::rich(
            "删除定时任务",
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        ui.add_space(t::SPACE[3]);
        ui.add(
            egui::Label::new(widgets::rich(
                format!("确定删除定时任务「{task_name}」吗？删除后不再按此规则自动执行，已完成的领取结果与历史记录保留。"),
                fonts.regular(t::BODY.size),
                p.text.color32(),
            ))
            .wrap(),
        );
        ui.add_space(t::SPACE[4]);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                let del = widgets::button(ui, p, fonts, "确认删除", BtnKind::Secondary, true);
                if widgets::activated(ui, &del) {
                    events.push(UiEvent::ScheduleDeleteConfirm(task_id.to_owned()));
                    close = true;
                }
                let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
                if *focus {
                    cancel.request_focus();
                    *focus = false;
                }
                if widgets::activated(ui, &cancel) {
                    close = true;
                }
            });
        });
        close
    });
    response.should_close() || response.inner
}

fn show_edit_modal(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    platforms: &[PlatformOption],
    form: &mut FormState,
    events: &mut Vec<UiEvent>,
) -> bool {
    let now_secs = clock::unix_secs(SystemTime::now());
    let title = if form.editing_id.is_some() {
        "编辑定时任务"
    } else {
        "添加定时任务"
    };
    let response = modal_shell(ctx, p, "perch-schedule-edit-modal", 480.0, |ui, limit_y| {
        let mut close = false;
        ui.label(widgets::rich(
            title,
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        ui.add_space(t::SPACE[3]);

        ScrollArea::vertical()
            .id_salt("schedule-edit-scroll")
            .max_height((limit_y - 110.0).max(160.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                platform_section(ui, p, fonts, platforms, form);
                ui.add_space(t::SPACE[3]);
                widgets::rule(ui, p, ui.available_width());
                ui.add_space(t::SPACE[3]);

                timing_section(ui, p, fonts, form, now_secs);
                ui.add_space(t::SPACE[3]);
                widgets::rule(ui, p, ui.available_width());
                ui.add_space(t::SPACE[3]);

                resilience_section(ui, p, fonts, form);
                ui.add_space(t::SPACE[3]);
                widgets::rule(ui, p, ui.available_width());
                ui.add_space(t::SPACE[3]);

                ui.label(widgets::rich(
                    "任务名称（可选）",
                    fonts.strong(t::BODY.size),
                    p.text.color32(),
                ));
                ui.add_space(t::SPACE[1]);
                text_input(
                    ui,
                    p,
                    fonts,
                    &mut form.name,
                    "留空则按平台与时间自动生成",
                    260.0,
                );
                if let Some(err) = &form.error {
                    ui.add_space(t::SPACE[2]);
                    caption(ui, fonts, err, p.danger.color32());
                }
            });

        ui.add_space(t::SPACE[4]);
        let valid = form.build_draft(now_secs).is_ok();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                let save = widgets::button(ui, p, fonts, "保存", BtnKind::Primary, valid);
                if valid && widgets::activated(ui, &save) {
                    events.push(UiEvent::ScheduleSave);
                    close = true;
                }
                let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
                if form.focus_cancel {
                    cancel.request_focus();
                    form.focus_cancel = false;
                }
                if widgets::activated(ui, &cancel) {
                    close = true;
                }
            });
        });
        close
    });
    response.should_close() || response.inner
}

fn platform_section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    platforms: &[PlatformOption],
    form: &mut FormState,
) {
    ui.label(widgets::rich(
        "选择平台",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(t::SPACE[2], t::SPACE[2]);
        for opt in platforms {
            let selected = form.platform == opt.id;
            if radio_chip(ui, p, fonts, selected, &opt.label) {
                form.platform = opt.id;
                form.use_specific_accounts = false;
                form.selected_accounts.clear();
            }
        }
    });
    if let Some(opt) = platforms.iter().find(|o| o.id == form.platform) {
        if let Some(note) = &opt.note {
            ui.add_space(t::SPACE[1]);
            caption(ui, fonts, note, p.secondary.color32());
        }
        if !opt.accounts.is_empty() {
            ui.add_space(t::SPACE[2]);
            let toggle = widgets::checkbox(
                ui,
                p,
                fonts,
                form.use_specific_accounts,
                "仅领取指定账号（默认领取该平台全部桌面账号）",
            );
            if widgets::activated(ui, &toggle) {
                toggle.request_focus();
                form.use_specific_accounts = !form.use_specific_accounts;
                if form.use_specific_accounts && form.selected_accounts.is_empty() {
                    form.selected_accounts =
                        opt.accounts.iter().map(|(id, _)| id.clone()).collect();
                }
            }
            if form.use_specific_accounts {
                ui.add_space(t::SPACE[1]);
                let masked = masking();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(t::SPACE[2], t::SPACE[1]);
                    for (id, label) in &opt.accounts {
                        let shown = detail_text(label, masked);
                        let checked = form.selected_accounts.contains(id);
                        let chip = widgets::check_chip(ui, p, fonts, checked, &shown);
                        if widgets::activated(ui, &chip) {
                            chip.request_focus();
                            if checked {
                                form.selected_accounts.retain(|x| x != id);
                            } else {
                                form.selected_accounts.push(id.clone());
                            }
                        }
                    }
                });
            }
        }
    }
}

fn timing_section(ui: &mut Ui, p: &Palette, fonts: Fonts, form: &mut FormState, now_secs: u64) {
    ui.label(widgets::rich(
        "定时规则",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
    let modes = [
        ("单次", "单次执行".to_owned()),
        ("每天", "每天固定时间".to_owned()),
        ("每周", "每周固定星期与时间".to_owned()),
        ("间隔", "按固定间隔循环".to_owned()),
        ("Cron", "自定义 5 段 Cron 表达式".to_owned()),
    ];
    let current = match form.mode {
        ScheduleMode::Once => 0,
        ScheduleMode::Daily => 1,
        ScheduleMode::Weekly => 2,
        ScheduleMode::Interval => 3,
        ScheduleMode::Cron => 4,
    };
    if let Some(next) = segmented::show(ui, p, fonts, "schedule-mode-seg", &modes, current, true) {
        form.mode = match next {
            0 => ScheduleMode::Once,
            1 => ScheduleMode::Daily,
            2 => ScheduleMode::Weekly,
            3 => ScheduleMode::Interval,
            _ => ScheduleMode::Cron,
        };
    }
    ui.add_space(t::SPACE[2]);

    match form.mode {
        ScheduleMode::Once => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                ui.label(widgets::rich(
                    "日期",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(ui, p, fonts, &mut form.once_date, "YYYY-MM-DD", 116.0);
                ui.label(widgets::rich(
                    "时间",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(ui, p, fonts, &mut form.once_time, "HH:MM", 72.0);
            });
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                fonts,
                "本地时间，执行一次后自动标记为已完成。",
                p.secondary.color32(),
            );
        }
        ScheduleMode::Daily => {
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "每天时间",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(ui, p, fonts, &mut form.daily_time, "HH:MM", 80.0);
            });
        }
        ScheduleMode::Weekly => {
            const LABELS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(t::SPACE[1], t::SPACE[1]);
                for (i, label) in LABELS.iter().enumerate() {
                    let chip = widgets::check_chip(ui, p, fonts, form.weekly_days[i], label);
                    if widgets::activated(ui, &chip) {
                        chip.request_focus();
                        form.weekly_days[i] = !form.weekly_days[i];
                    }
                }
            });
            ui.add_space(t::SPACE[2]);
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "执行时间",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(ui, p, fonts, &mut form.weekly_time, "HH:MM", 80.0);
            });
        }
        ScheduleMode::Interval => {
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "每隔",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(ui, p, fonts, &mut form.interval_value, "6", 64.0);
                let units = [
                    ("分钟", "按分钟间隔".to_owned()),
                    ("小时", "按小时间隔".to_owned()),
                ];
                if let Some(idx) = segmented::show(
                    ui,
                    p,
                    fonts,
                    "schedule-interval-unit",
                    &units,
                    usize::from(form.interval_unit_hours),
                    true,
                ) {
                    form.interval_unit_hours = idx == 1;
                }
            });
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                fonts,
                "范围：10 分钟至 24 小时。",
                p.secondary.color32(),
            );
        }
        ScheduleMode::Cron => {
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "表达式",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                text_input(
                    ui,
                    p,
                    fonts,
                    &mut form.cron_expr,
                    "分 时 日 月 周，例如 0 21 * * 5",
                    240.0,
                );
            });
            ui.add_space(t::SPACE[1]);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(t::SPACE[1], t::SPACE[1]);
                for (label, preset) in CRON_PRESETS {
                    let btn = widgets::button(ui, p, fonts, label, BtnKind::Quiet, true);
                    if widgets::activated(ui, &btn) {
                        form.cron_expr = preset.to_owned();
                    }
                }
            });
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                fonts,
                "本地时间 5 段格式：分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-7，0/7 为周日)；最小冷却 5 分钟。",
                p.secondary.color32(),
            );
        }
    }

    ui.add_space(t::SPACE[2]);
    match form.preview_runs(now_secs) {
        Ok(runs) if !runs.is_empty() => {
            let formatted: Vec<String> =
                runs.into_iter().map(|ts| format_unix(ts, false)).collect();
            caption(
                ui,
                fonts,
                &format!("预计触发：{}", formatted.join(" · ")),
                p.info.color32(),
            );
        }
        Ok(_) => caption(ui, fonts, "当前规则没有后续触发时间。", p.warning.color32()),
        Err(reason) => caption(ui, fonts, &reason, p.danger.color32()),
    }
}

fn resilience_section(ui: &mut Ui, p: &Palette, fonts: Fonts, form: &mut FormState) {
    ui.label(widgets::rich(
        "防高峰与容错",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);

    let catch_up = widgets::checkbox(ui, p, fonts, form.catch_up, "错过计划时当天补执行");
    if widgets::activated(ui, &catch_up) {
        catch_up.request_focus();
        form.catch_up = !form.catch_up;
    }
    if form.catch_up {
        caption(
            ui,
            fonts,
            "超过 15 分钟仍可补执行。只核对今天最近一次计划，已领取的账号会跳过。",
            p.secondary.color32(),
        );
    }
    ui.add_space(t::SPACE[2]);
    let jitter_toggle = widgets::checkbox(
        ui,
        p,
        fonts,
        form.jitter_enabled,
        "启用随机波动延迟（避开整点高峰）",
    );
    if widgets::activated(ui, &jitter_toggle) {
        jitter_toggle.request_focus();
        form.jitter_enabled = !form.jitter_enabled;
    }
    if form.jitter_enabled {
        ui.add_space(t::SPACE[1]);
        ui.horizontal(|ui| {
            ui.label(widgets::rich(
                "向后随机延迟上限",
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            text_input(ui, p, fonts, &mut form.jitter_value, "5", 56.0);
            let units = [("分钟", "按分钟".to_owned()), ("秒", "按秒".to_owned())];
            if let Some(idx) = segmented::show(
                ui,
                p,
                fonts,
                "schedule-jitter-unit",
                &units,
                usize::from(form.jitter_unit_secs),
                true,
            ) {
                form.jitter_unit_secs = idx == 1;
                if form.jitter_unit_secs && form.jitter_value == "5" {
                    form.jitter_value = "180".into();
                } else if !form.jitter_unit_secs && form.jitter_value == "180" {
                    form.jitter_value = "5".into();
                }
            }
        });
        caption(
            ui,
            fonts,
            "到点后在 0 至上限内随机延迟再领取（10 秒至 120 分钟）；手动「立即执行」不叠加延迟。",
            p.secondary.color32(),
        );
    }

    ui.add_space(t::SPACE[2]);
    let retry_toggle = widgets::checkbox(
        ui,
        p,
        fonts,
        form.retry_enabled,
        "领取失败时自动重试（带次数上限）",
    );
    if widgets::activated(ui, &retry_toggle) {
        retry_toggle.request_focus();
        form.retry_enabled = !form.retry_enabled;
    }
    if form.retry_enabled {
        ui.add_space(t::SPACE[1]);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            ui.label(widgets::rich(
                "最多重试",
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            text_input(ui, p, fonts, &mut form.retry_attempts, "3", 44.0);
            ui.label(widgets::rich(
                "次（1–5） · 基础间隔",
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            let labels: Vec<(&str, String)> = RETRY_INTERVALS
                .iter()
                .map(|&secs| {
                    let label = match secs / 60 {
                        1 => "1 分",
                        3 => "3 分",
                        5 => "5 分",
                        _ => "10 分",
                    };
                    (label, format!("{} 分钟", secs / 60))
                })
                .collect();
            let selected = RETRY_INTERVALS
                .iter()
                .position(|&v| v == form.retry_interval_secs)
                .unwrap_or(1);
            if let Some(idx) = segmented::show(
                ui,
                p,
                fonts,
                "schedule-retry-interval",
                &labels,
                selected,
                true,
            ) {
                form.retry_interval_secs = RETRY_INTERVALS[idx];
            }
        });
        caption(
            ui,
            fonts,
            "仅对限流或临时网络失败按指数退避重试未成功账号；登录失效与需手点验证码不会重试。",
            p.secondary.color32(),
        );
    }
}

fn modal_shell(
    ctx: &egui::Context,
    p: &Palette,
    id: &str,
    max_width: f32,
    content: impl FnOnce(&mut Ui, f32) -> bool,
) -> egui::ModalResponse<bool> {
    let window = ctx.content_rect().size();
    let padding = if window.x < 460.0 || window.y < 400.0 {
        t::SPACE[4]
    } else {
        t::SPACE[5]
    };
    let frame = Frame::new()
        .fill(p.surface.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(padding as i8))
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(70),
        });
    let limit = window - frame.total_margin().sum() - egui::Vec2::splat(2.0 * t::SPACE[3]);
    egui::Modal::new(Id::unique(id))
        .backdrop_color(Color32::from_black_alpha(if p.surface.color32().r() < 80 {
            120
        } else {
            64
        }))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, max_width));
            ui.set_max_height(limit.y.max(1.0));
            content(ui, limit.y.max(1.0))
        })
}

fn radio_chip(ui: &mut Ui, p: &Palette, fonts: Fonts, selected: bool, label: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        if selected {
            fonts.strong(t::BODY.size)
        } else {
            fonts.regular(t::BODY.size)
        },
        Color32::PLACEHOLDER,
    );
    let size = vec2((galley.size().x + 24.0).max(56.0), 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, label));
    if ui.is_rect_visible(rect) {
        let body = rect.shrink(1.0);
        let fill = if selected || resp.is_pointer_button_down_on() {
            p.selected.color32()
        } else if resp.hovered() {
            p.hover.color32()
        } else {
            p.surface.color32()
        };
        let edge = if selected {
            p.accent.color32()
        } else {
            p.outline.color32()
        };
        let ink = if selected {
            p.accent.color32()
        } else {
            p.text.color32()
        };
        ui.painter().rect_filled(body, t::RADIUS, fill);
        ui.painter()
            .rect_stroke(body, t::RADIUS, Stroke::new(1.0, edge), StrokeKind::Inside);
        ui.painter().galley(
            pos2(
                rect.center().x - galley.size().x / 2.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            ink,
        );
        if widgets::focus_ring(&resp) {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                StrokeKind::Inside,
            );
        }
    }
    widgets::activated(ui, &resp)
}

fn text_input(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    value: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    ui.add(
        TextEdit::singleline(value)
            .font(fonts.regular(t::BODY.size))
            .text_color(p.text.color32())
            .margin(Margin::symmetric(8, 6))
            .desired_width(width)
            .hint_text(hint),
    )
}

fn caption(ui: &mut Ui, fonts: Fonts, text: &str, color: Color32) {
    ui.add(egui::Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color)).wrap());
}

#[allow(dead_code)]
fn _keep_clock() {
    let _ = schedule::FILE_VERSION;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Edition, PlatformId, PlatformKind};

    #[test]
    fn modal_renders_without_emitting_events() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let platforms = vec![PlatformOption {
            id: PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
            label: "WorkBuddy（国内版）".into(),
            note: None,
            accounts: vec![("acc-1".into(), "a***@example.com".into())],
        }];
        let mut state = ModalState::Edit(Box::new(FormState::new_for_add(
            &platforms,
            clock::unix_secs(SystemTime::now()),
        )));
        let mut events = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                show(
                    ui.ctx(),
                    &t::LIGHT,
                    fonts,
                    &platforms,
                    &mut state,
                    &mut events,
                )
            },
        );
        out.textures_delta.clear();
        assert!(events.is_empty());
    }

    #[test]
    fn delete_confirm_cancels_on_escape_without_deleting() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let platforms = Vec::new();
        let mut state = ModalState::Delete {
            task_id: "sch-1".into(),
            task_name: "WorkBuddy · 每周五 21:00".into(),
            focus: true,
        };
        let mut frame = |input_events: Vec<egui::Event>| -> Vec<UiEvent> {
            let mut events = Vec::new();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(920.0, 600.0),
                    )),
                    events: input_events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui.ctx(),
                        &t::LIGHT,
                        fonts,
                        &platforms,
                        &mut state,
                        &mut events,
                    )
                },
            );
            out.textures_delta.clear();
            events
        };
        assert!(frame(Vec::new()).is_empty());
        let events = frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            matches!(events.as_slice(), [UiEvent::ScheduleModalClose]),
            "按 Esc 应仅关闭确认框而不发出删除事件"
        );
    }
}
