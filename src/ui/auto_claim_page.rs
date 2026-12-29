//! 定时任务页面：定时任务列表、实时错峰/重试状态与最近执行记录。
//! 渲染帧只消费应用层只读快照并发出 UiEvent，不做任何文件或网络 I/O。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::{ToolPage, UiEvent},
};
use crate::{
    app::scheduler::{PageView, RecordRow, TaskRow, TaskSource},
    core::schedule::RunStatus,
};
use eframe::egui::{self, Align, CornerRadius, Frame, Layout, Margin, ScrollArea, Stroke, Ui};

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    view: &PageView,
    notice: Option<&str>,
    history_expanded: &mut bool,
    events: &mut Vec<UiEvent>,
) {
    ScrollArea::vertical()
        .id_salt("auto-claim-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            header(ui, p, fonts, view, events);
            ui.add_space(t::SPACE[2]);
            runtime_note(ui, p, fonts, view, events);
            if let Some(message) = notice {
                ui.add_space(t::SPACE[2]);
                caption(ui, fonts, message, p.warning.color32());
            }
            if let Some(err) = &view.load_error {
                ui.add_space(t::SPACE[2]);
                caption(ui, fonts, err, p.warning.color32());
            }

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                "任务列表",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[2]);

            if view.tasks.is_empty() {
                empty_state(ui, p, fonts);
            } else {
                for (index, task) in view.tasks.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(t::SPACE[2]);
                        widgets::rule(ui, p, ui.available_width());
                        ui.add_space(t::SPACE[2]);
                    }
                    task_row(ui, p, fonts, task, events);
                }
            }

            ui.add_space(t::SPACE[5]);
            history_section(ui, p, fonts, &view.history, history_expanded, events);
            ui.add_space(t::SPACE[4]);
        });
}

fn header(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &PageView, events: &mut Vec<UiEvent>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(widgets::rich(
                "定时任务",
                fonts.strong(t::HEADING.size),
                p.text.color32(),
            ));
            let active = view
                .tasks
                .iter()
                .filter(|t| t.enabled && !t.completed)
                .count();
            let summary = if view.tasks.is_empty() {
                "尚未添加定时任务".to_owned()
            } else if active == 0 {
                format!("共 {} 项任务 · 当前均未启用", view.tasks.len())
            } else {
                let next = view
                    .tasks
                    .iter()
                    .find(|t| t.enabled && !t.completed && t.next_run_text.starts_with("下次"))
                    .map(|t| t.next_run_text.as_str());
                match next {
                    Some(next_text) => {
                        format!(
                            "共 {} 项任务 · 已启用 {active} 项 · {next_text}",
                            view.tasks.len()
                        )
                    }
                    None => format!("共 {} 项任务 · 已启用 {active} 项", view.tasks.len()),
                }
            };
            caption(ui, fonts, &summary, p.secondary.color32());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let add = widgets::button(ui, p, fonts, "添加定时任务", BtnKind::Primary, true);
            if widgets::activated(ui, &add) {
                events.push(UiEvent::ScheduleAdd);
            }
        });
    });
}

fn runtime_note(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    view: &PageView,
    events: &mut Vec<UiEvent>,
) {
    Frame::new()
        .fill(p.canvas.color32())
        .corner_radius(CornerRadius::same(t::RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            caption(
                ui,
                fonts,
                "在栖木运行或收进系统托盘时到点自动执行，绝不切换客户端账号。支持为不同平台分别设置单次、每天、每周、间隔或 5 段 Cron，并支持随机波动错峰与有上限失败重试。",
                p.secondary.color32(),
            );
            if !view.autostart {
                ui.add_space(t::SPACE[1]);
                ui.horizontal(|ui| {
                    caption(
                        ui,
                        fonts,
                        "希望重启电脑后也能自动执行？",
                        p.secondary.color32(),
                    );
                    let go = widgets::button(ui, p, fonts, "去开启开机自启", BtnKind::Quiet, true);
                    if widgets::activated(ui, &go) {
                        events.push(UiEvent::SelectTool(super::workbench::ToolPage::Settings));
                    }
                });
            }
        });
}

fn empty_state(ui: &mut Ui, p: &Palette, fonts: Fonts) {
    Frame::new()
        .fill(p.canvas.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(t::RADIUS))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(widgets::rich(
                "还没有定时任务",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[1]);
            caption(
                ui,
                fonts,
                "点击右上角「添加定时任务」，可为 WorkBuddy、Qoder、MiniMax（国内版）与 ZCode 分别定制领取时间。",
                p.secondary.color32(),
            );
        });
}

fn task_row(ui: &mut Ui, p: &Palette, fonts: Fonts, task: &TaskRow, events: &mut Vec<UiEvent>) {
    let narrow = ui.available_width() < 560.0;
    let render_info = |ui: &mut Ui, events: &mut Vec<UiEvent>| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            let toggle_label = format!("启用或停用定时任务 {}", task.display_name);
            let sw = widgets::switch(ui, p, task.enabled, !task.running, &toggle_label);
            if !task.running && widgets::activated(ui, &sw) {
                sw.request_focus();
                match task.source {
                    TaskSource::Schedule => {
                        events.push(UiEvent::ScheduleToggle(task.id.clone(), !task.enabled))
                    }
                    TaskSource::CodexWarmup => {
                        events.push(UiEvent::SetCodexAutoWarmup(!task.enabled))
                    }
                }
            }
            ui.label(widgets::rich(
                &task.display_name,
                fonts.strong(t::BODY.size),
                if task.enabled && !task.completed {
                    p.text.color32()
                } else {
                    p.secondary.color32()
                },
            ));
            // 自定义名称为空时名称已回退为「平台 · 规则」，平台胶囊会重复平台信息，
            // 只在填写了自定义名称（名称里不含平台）时显示平台徽标。
            if !task.custom_name.trim().is_empty() {
                status_tag(
                    ui,
                    p,
                    fonts,
                    &task.platform_label,
                    p.canvas.color32(),
                    p.secondary.color32(),
                );
            }
            if task.completed {
                status_tag(ui, p, fonts, "已完成", p.canvas.color32(), p.info.color32());
            }
        });
    };

    // Codex 预热的任务参数在 Codex 配置页维护：这里只提供启停开关与「配置」入口，
    // 不提供立即执行、编辑或删除，避免把内置预热误当作可删除的定时领取任务。
    let render_run = |ui: &mut Ui, events: &mut Vec<UiEvent>| {
        let run_label = if task.running {
            "执行中…"
        } else {
            "立即执行"
        };
        let run_btn = widgets::button(ui, p, fonts, run_label, BtnKind::Secondary, !task.running);
        if widgets::activated(ui, &run_btn) {
            events.push(UiEvent::ScheduleRunNow(task.id.clone()));
        }
    };
    let render_edit = |ui: &mut Ui, events: &mut Vec<UiEvent>| match task.source {
        TaskSource::Schedule => {
            let edit_btn = widgets::button(ui, p, fonts, "编辑", BtnKind::Secondary, !task.running);
            if widgets::activated(ui, &edit_btn) {
                events.push(UiEvent::ScheduleEdit(task.id.clone()));
            }
        }
        TaskSource::CodexWarmup => {
            let config_btn = widgets::button(ui, p, fonts, "配置", BtnKind::Secondary, true);
            if widgets::activated(ui, &config_btn) {
                events.push(UiEvent::SelectTool(ToolPage::CodexConfig));
            }
        }
    };
    let render_delete = |ui: &mut Ui, events: &mut Vec<UiEvent>| {
        let del_btn = widgets::button(ui, p, fonts, "删除", BtnKind::Quiet, !task.running);
        if widgets::activated(ui, &del_btn) {
            events.push(UiEvent::ScheduleDeleteAsk(
                task.id.clone(),
                task.display_name.clone(),
            ));
        }
    };

    if narrow {
        render_info(ui, events);
        ui.add_space(t::SPACE[2]);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            if task.source == TaskSource::Schedule {
                render_run(ui, events);
            }
            render_edit(ui, events);
            if task.source == TaskSource::Schedule {
                render_delete(ui, events);
            }
        });
    } else {
        ui.horizontal(|ui| {
            render_info(ui, events);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                if task.source == TaskSource::Schedule {
                    render_delete(ui, events);
                }
                render_edit(ui, events);
                if task.source == TaskSource::Schedule {
                    render_run(ui, events);
                }
            });
        });
    }

    ui.add_space(t::SPACE[1]);
    let meta = format!(
        "{} · {} · {} · {}",
        task.rule_text, task.account_scope_text, task.policy_text, task.next_run_text
    );
    caption(ui, fonts, &meta, p.secondary.color32());

    if let Some((active_text, warn)) = &task.active_status {
        ui.add_space(t::SPACE[1]);
        let ink = if *warn {
            p.warning.color32()
        } else {
            p.accent.color32()
        };
        caption(ui, fonts, active_text, ink);
    }

    if let Some(last) = &task.last_run_text {
        ui.add_space(t::SPACE[1]);
        let ink = status_color(p, task.last_status);
        caption(ui, fonts, last, ink);
    }
}

fn history_section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    history: &[RecordRow],
    expanded: &mut bool,
    events: &mut Vec<UiEvent>,
) {
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "最近执行记录",
            fonts.strong(t::BODY.size),
            p.text.color32(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !history.is_empty() {
                let clear = widgets::button(ui, p, fonts, "清空记录", BtnKind::Quiet, true);
                if widgets::activated(ui, &clear) {
                    events.push(UiEvent::ScheduleClearHistory);
                }
            }
        });
    });
    ui.add_space(t::SPACE[2]);
    if history.is_empty() {
        caption(
            ui,
            fonts,
            "暂无执行记录；定时触发或点击「立即执行」后会显示在这里。",
            p.secondary.color32(),
        );
        return;
    }
    let visible = if *expanded {
        history.len()
    } else {
        history.len().min(8)
    };
    for (index, rec) in history.iter().take(visible).enumerate() {
        if index > 0 {
            ui.add_space(t::SPACE[1]);
            widgets::rule(ui, p, ui.available_width());
            ui.add_space(t::SPACE[1]);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            ui.label(widgets::rich(
                &rec.time_text,
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            ui.label(widgets::rich(
                &rec.task_name,
                fonts.strong(t::CAPTION.size),
                p.text.color32(),
            ));
            let state_text = run_status_label(rec.status);
            ui.label(widgets::rich(
                format!("[{} · {}]", rec.trigger_text, state_text),
                fonts.regular(t::CAPTION.size),
                status_color(p, Some(rec.status)),
            ));
            caption(ui, fonts, &rec.summary, p.secondary.color32());
        });
    }
    if history.len() > 8 {
        ui.add_space(t::SPACE[2]);
        let toggle_text = if *expanded {
            "收起记录"
        } else {
            "查看更多记录"
        };
        let btn = widgets::button(ui, p, fonts, toggle_text, BtnKind::Quiet, true);
        if widgets::activated(ui, &btn) {
            *expanded = !*expanded;
        }
    }
}

fn status_tag(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    text: &str,
    fill: egui::Color32,
    ink: egui::Color32,
) {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(t::RADIUS - 2))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(widgets::rich(text, fonts.regular(t::CAPTION.size), ink));
        });
}

fn status_color(p: &Palette, status: Option<RunStatus>) -> egui::Color32 {
    match status {
        Some(RunStatus::Success) => p.success.color32(),
        Some(RunStatus::Partial | RunStatus::Skipped | RunStatus::Missed) => p.warning.color32(),
        Some(RunStatus::Failed) => p.danger.color32(),
        None => p.secondary.color32(),
    }
}

fn run_status_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Success => "成功",
        RunStatus::Partial => "部分失败",
        RunStatus::Failed => "失败",
        RunStatus::Skipped => "已跳过",
        RunStatus::Missed => "已错过",
    }
}

fn caption(ui: &mut Ui, fonts: Fonts, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::scheduler::PlatformOption,
        core::{
            model::{Edition, PlatformId, PlatformKind},
            schedule::{JitterPolicy, RetryPolicy, TriggerRule},
        },
    };

    fn sample_view() -> PageView {
        PageView {
            tasks: vec![TaskRow {
                id: "sch-1".into(),
                source: TaskSource::Schedule,
                display_name: "WorkBuddy · 每周五 21:00".into(),
                custom_name: String::new(),
                platform: PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
                platform_label: "WorkBuddy（国内版）".into(),
                platform_note: None,
                enabled: true,
                completed: false,
                rule: TriggerRule::Weekly {
                    weekdays: vec![4],
                    hour: 21,
                    minute: 0,
                },
                rule_text: "每周五 21:00".into(),
                account_ids: None,
                account_scope_text: "全部桌面账号".into(),
                catch_up: false,
                jitter: JitterPolicy::default(),
                retry: RetryPolicy::default(),
                policy_text: "随机 +0–5 分 · 准点执行".into(),
                next_run_text: "下次 12/25 21:00".into(),
                active_status: Some(("随机错峰 · 将于 12/25 21:03:12 执行".into(), false)),
                last_run_text: Some("上次 12/18 21:02 · 新领 2 · 已领 1".into()),
                last_status: Some(RunStatus::Success),
                running: false,
            }],
            history: vec![RecordRow {
                time_text: "12/18 21:02".into(),
                task_name: "WorkBuddy · 每周五 21:00".into(),
                platform_label: "WorkBuddy（国内版）".into(),
                trigger_text: "定时",
                status: RunStatus::Success,
                summary: "新领 2 · 已领 1 · 跳过 0 · 失败 0".into(),
            }],
            platforms: vec![PlatformOption {
                id: PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
                label: "WorkBuddy（国内版）".into(),
                note: None,
                accounts: Vec::new(),
            }],
            autostart: false,
            load_error: None,
        }
    }

    fn texts_of(view: &PageView) -> Vec<String> {
        fn collect(shape: &egui::Shape, into: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => into.push(text.galley.job.text.clone()),
                egui::Shape::Vec(parts) => {
                    for part in parts {
                        collect(part, into);
                    }
                }
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let mut expanded = false;
        let mut events = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 540.0),
                )),
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    &t::LIGHT,
                    Fonts {
                        has_cjk: false,
                        has_bold: false,
                    },
                    view,
                    None,
                    &mut expanded,
                    &mut events,
                );
            },
        );
        out.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect(&clipped.shape, &mut texts);
        }
        texts
    }

    #[test]
    fn codex_warmup_row_shows_config_instead_of_run_edit_delete() {
        let mut row = sample_view().tasks.remove(0);
        row.id = "codex-auto-warmup".into();
        row.source = TaskSource::CodexWarmup;
        row.display_name = "Codex · 自动预热 5h 窗口".into();
        row.platform_label = "Codex".into();
        let view = PageView {
            tasks: vec![row],
            history: Vec::new(),
            platforms: Vec::new(),
            autostart: true,
            load_error: None,
        };
        let texts = texts_of(&view);
        assert!(texts.iter().any(|text| text == "配置"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "Codex · 自动预热 5h 窗口"),
            "内置预热行没有自定义名称也要显示标题：{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "Codex"),
            "内置预热行名称为空时不应再显示平台胶囊：{texts:?}"
        );
        for absent in ["立即执行", "编辑", "删除"] {
            assert!(
                !texts.iter().any(|text| text == absent),
                "Codex 预热行不应出现 {absent}：{texts:?}"
            );
        }
    }

    #[test]
    fn unnamed_schedule_row_hides_platform_tag() {
        let mut view = sample_view();
        view.tasks[0].display_name = "MiniMax Code（国内版） · 每天 00:00".into();
        view.tasks[0].custom_name = String::new();
        view.tasks[0].platform_label = "MiniMax Code（国内版）".into();
        let texts = texts_of(&view);
        assert!(
            texts
                .iter()
                .any(|text| text == "MiniMax Code（国内版） · 每天 00:00"),
            "任务名称留空时应显示「平台 · 规则」占位名称：{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "MiniMax Code（国内版）"),
            "任务名称留空时不应再显示平台胶囊：{texts:?}"
        );

        view.tasks[0].display_name = "晚上签到".into();
        view.tasks[0].custom_name = "晚上签到".into();
        let texts = texts_of(&view);
        assert!(texts.iter().any(|text| text == "晚上签到"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "MiniMax Code（国内版）"),
            "填写自定义名称时应显示平台胶囊：{texts:?}"
        );
    }

    #[test]
    fn page_renders_empty_and_populated_without_emitting_events() {
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut expanded = false;
        for view in [
            PageView {
                tasks: Vec::new(),
                history: Vec::new(),
                platforms: Vec::new(),
                autostart: true,
                load_error: None,
            },
            sample_view(),
        ] {
            let ctx = egui::Context::default();
            let mut events = Vec::new();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(720.0, 540.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &t::LIGHT,
                        fonts,
                        &view,
                        None,
                        &mut expanded,
                        &mut events,
                    );
                },
            );
            output.textures_delta.clear();
            assert!(events.is_empty());
        }
    }
}
