//! 总览只消费内存快照。打开某个账号只定位到对应行。
use super::{
    analysis_page, segmented,
    theme::Fonts,
    tokens::{self as t, Palette},
    view,
    widgets::{self, BtnKind},
    workbench::{ToolPage, UiEvent},
};
use crate::{
    app::{
        App,
        overview::{Dashboard, Row},
        types::StatusView,
    },
    core::{clock, model::CreditsState, schedule::platform_display_name},
};
use eframe::egui::{self, Align, Layout, Ui};
use std::time::SystemTime;

#[derive(Default)]
pub(super) struct State {
    tab: usize,
    day: Option<(u16, u16, u16)>,
    started: bool,
}

fn quota(status: Option<&StatusView>, now: SystemTime) -> String {
    let Some(s) = status else {
        return "未查询".into();
    };
    let (mut result, stale) = match &s.credits {
        CreditsState::Usage(u) => {
            let parts: Vec<_> = u
                .windows
                .iter()
                .map(|w| {
                    let amount = if w.unlimited {
                        "不限量".to_owned()
                    } else if w.resets_at.is_some_and(|t| t <= now) {
                        "待刷新".to_owned()
                    } else if let Some(v) =
                        w.remaining_percent.filter(|v| (0.0..=100.0).contains(v))
                    {
                        format!("剩 {v:.0}%")
                    } else {
                        "暂无读数".to_owned()
                    };
                    format!("{} {amount}", w.label)
                })
                .collect();
            (
                if parts.is_empty() {
                    view::credits(status).0
                } else {
                    parts.join("  ·  ")
                },
                u.valid_until <= now,
            )
        }
        CreditsState::Ready(c) if !c.unlimited => {
            (format!("{} 积分", view::credits(status).0), false)
        }
        _ => (view::credits(status).0, false),
    };
    if stale
        || (s.credits_error.is_some()
            && matches!(s.credits, CreditsState::Ready(_) | CreditsState::Usage(_)))
    {
        result.push_str(" · 上次读数 ");
        result.push_str(&view::credits_time(status));
    }
    result
}

fn account(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    row: &Row,
    detail: &str,
    warning: bool,
    events: &mut Vec<UiEvent>,
) {
    ui.add_space(t::SPACE[2]);
    ui.horizontal(|ui| {
        let button = widgets::button(ui, p, fonts, "查看", BtnKind::Quiet, true);
        button.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("查看{} {}", platform_display_name(row.platform), row.title),
            )
        });
        if widgets::activated(ui, &button) {
            events.push(UiEvent::ViewAccount(row.platform, row.id.clone()));
        }
        ui.vertical(|ui| {
            let title = format!(
                "{}  ·  {}{}",
                platform_display_name(row.platform),
                row.title,
                if row.current {
                    "  ·  当前使用"
                } else {
                    ""
                }
            );
            ui.add(
                egui::Label::new(widgets::rich(
                    title,
                    fonts.strong(t::BODY.size),
                    p.text.color32(),
                ))
                .wrap(),
            );
            ui.add(
                egui::Label::new(widgets::rich(
                    detail,
                    fonts.regular(t::CAPTION.size),
                    if warning { p.warning } else { p.secondary }.color32(),
                ))
                .wrap(),
            );
        });
    });
}

fn calendar(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    state: &mut State,
    data: &Dashboard,
    events: &mut Vec<UiEvent>,
) {
    let days: std::collections::BTreeSet<_> = data
        .resets
        .iter()
        .filter_map(|r| clock::local_date(r.at))
        .collect();
    if days.is_empty() {
        ui.label("暂无未来重置时间。刷新后将显示平台提供的下一次重置。");
        return;
    }
    if state.day.is_some_and(|d| !days.contains(&d)) {
        state.day = None;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(state.day.is_none(), "全部日期")
            .clicked()
        {
            state.day = None;
        }
        for date in days {
            let (_, m, d) = date;
            if ui
                .selectable_label(state.day == Some(date), format!("{m:02}/{d:02}"))
                .clicked()
            {
                state.day = Some(date);
            }
        }
    });
    let mut last = None;
    for r in &data.resets {
        let day = clock::local_date(r.at);
        if state.day.is_some() && state.day != day {
            continue;
        }
        if day != last
            && let Some(dt) = clock::local_parts(r.at)
        {
            ui.add_space(t::SPACE[3]);
            let title = format!(
                "{} 年 {} 月 {} 日  ·  {}",
                dt.year,
                dt.month,
                dt.day,
                crate::analysis::WEEKDAYS[dt.weekday as usize]
            );
            ui.label(widgets::rich(
                title,
                fonts.strong(t::BODY.size),
                p.accent.color32(),
            ));
            last = day;
        }
        let left = r
            .remaining
            .map(|n| format!("剩余 {n:.0}%"))
            .unwrap_or_else(|| "暂无读数".to_owned());
        let text = format!(
            "{}  ·  {}重置  ·  {left}{}",
            clock::local_hm(r.at).unwrap_or_default(),
            r.label,
            if r.stale { "（上次读数）" } else { "" }
        );
        account(ui, p, fonts, &data.accounts[r.index], &text, false, events);
    }
}

pub(super) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    app: &App,
    state: &mut State,
    events: &mut Vec<UiEvent>,
) {
    let now = SystemTime::now();
    let data = app.dashboard(now);
    if !state.started {
        state.started = true;
        if app.analysis_snapshot().is_none() && !app.analysis_loading() {
            events.push(UiEvent::RefreshAnalysis);
        }
    }
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "总览",
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let refresh = widgets::button(
                ui,
                p,
                fonts,
                if data.loading {
                    "刷新中…"
                } else {
                    "刷新"
                },
                BtnKind::Refresh,
                !data.loading,
            );
            if widgets::activated(ui, &refresh) {
                events.push(UiEvent::RefreshOverview);
            }
        });
    });
    ui.add_space(t::SPACE[2]);
    let options = [
        ("今日", "今日待办与当前账号".into()),
        ("全部账号", "所有桌面账号".into()),
        ("重置日历", "额度重置日历".into()),
    ];
    if let Some(index) = segmented::show(ui, p, fonts, "overview-tabs", &options, state.tab, true) {
        state.tab = index;
    }
    egui::ScrollArea::vertical()
        .id_salt(("overview", state.tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(t::SPACE[3]);
            if state.tab == 2 {
                calendar(ui, p, fonts, state, &data, events);
                return;
            }
            let metrics = [
                ("桌面账号", data.total),
                ("今日已领", data.claimed),
                ("待领取", data.claimable),
                ("需重登", data.expired),
            ];
            ui.columns(4, |cols| {
                for (col, (label, n)) in cols.iter_mut().zip(metrics) {
                    analysis_page::stat(col, fonts, p, label, &n.to_string());
                }
            });
            if data.frozen > 0 {
                ui.label(format!(
                    "已冻结 {} 个账号，已从下方列表和提醒中排除。",
                    data.frozen
                ));
            }
            for &platform in &data.errors {
                if ui
                    .button(format!(
                        "{} · 列表读取失败，查看平台",
                        platform_display_name(platform)
                    ))
                    .clicked()
                {
                    events.push(UiEvent::SelectPlatform(platform));
                }
            }
            if state.tab == 0 {
                ui.add_space(t::SPACE[3]);
                ui.horizontal_wrapped(|ui| {
                    let text = analysis_page::today_summary(app, now);
                    ui.label(widgets::rich(
                        text,
                        fonts.regular(t::BODY.size),
                        p.secondary.color32(),
                    ));
                    let b = widgets::button(ui, p, fonts, "用量分析", BtnKind::Secondary, true);
                    if widgets::activated(ui, &b) {
                        events.push(UiEvent::SelectTool(ToolPage::Analysis));
                    }
                });
                if let Some(next) = data.resets.first()
                    && let Some(row) = data.accounts.get(next.index)
                {
                    let left = view::remaining_short(
                        next.at.duration_since(now).unwrap_or_default().as_secs(),
                    );
                    let text = format!(
                        "下次重置 · {} {} · {} · {left}后{}",
                        platform_display_name(row.platform),
                        row.title,
                        next.label,
                        if next.stale { "（上次读数）" } else { "" }
                    );
                    ui.add(
                        egui::Label::new(widgets::rich(
                            text,
                            fonts.regular(t::CAPTION.size),
                            p.secondary.color32(),
                        ))
                        .wrap(),
                    );
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(widgets::rich(
                        "今日待办",
                        fonts.strong(t::BODY.size),
                        p.text.color32(),
                    ));
                    let b = widgets::button(ui, p, fonts, "预警设置", BtnKind::Quiet, true);
                    if widgets::activated(ui, &b) {
                        events.push(UiEvent::SelectTool(ToolPage::Settings));
                    }
                });
                if data.accounts.iter().all(|r| r.todo.is_empty()) {
                    ui.label(if data.loading {
                        "正在核对账号状态…"
                    } else {
                        "当前读数中没有待办，未查询的账号可手动刷新。"
                    });
                }
                for row in data.accounts.iter().filter(|r| !r.todo.is_empty()) {
                    account(ui, p, fonts, row, &row.todo.join(" · "), true, events);
                }
                ui.add_space(t::SPACE[4]);
                ui.label(widgets::rich(
                    "当前账号",
                    fonts.strong(t::BODY.size),
                    p.text.color32(),
                ));
            }
            let mut any = false;
            for row in data.accounts.iter().filter(|r| state.tab == 1 || r.current) {
                any = true;
                let s = app
                    .workbench()
                    .state(row.platform)
                    .and_then(|s| s.statuses.get(&row.id));
                let mut text = quota(s, now);
                if state.tab == 1 && !row.todo.is_empty() {
                    text.push_str(&format!(" · {}", row.todo.join(" · ")));
                }
                account(ui, p, fonts, row, &text, false, events);
            }
            if !any {
                ui.label(if data.loading {
                    "正在读取账号…"
                } else if data.total == 0 {
                    "还没有桌面账号，从平台列表选择一个平台添加。"
                } else {
                    "没有符合条件的账号。"
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::overview::Reset,
        core::model::{Usage, UsageWindow},
    };
    use std::time::Duration;
    #[test]
    fn expired_percentage_is_not_displayed_as_current() {
        let now = SystemTime::now();
        let status = StatusView {
            credits: CreditsState::Usage(Usage {
                windows: vec![UsageWindow {
                    label: "周".into(),
                    remaining_percent: Some(1.),
                    resets_at: Some(now),
                    ..Default::default()
                }],
                observed_at: now,
                valid_until: now,
                lines: vec![],
                exhausted: false,
            }),
            ..Default::default()
        };
        let text = quota(Some(&status), now);
        assert!(text.contains("待刷新") && !text.contains("1%"));
        assert_eq!(quota(None, now), "未查询");
    }
    #[test]
    fn calendar_resets_expired_selection_and_fits_narrow_layout() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let data = Dashboard {
            accounts: vec![Row {
                platform: crate::app::PLATFORMS[0],
                id: "synthetic".into(),
                title: "sample".repeat(40),
                current: true,
                todo: vec![],
            }],
            resets: vec![Reset {
                index: 0,
                at: SystemTime::now() + Duration::from_secs(3600),
                label: "每周".into(),
                remaining: Some(45.),
                stale: false,
            }],
            ..Default::default()
        };
        let mut state = State {
            day: Some((2001, 1, 1)),
            ..Default::default()
        };
        let mut events = Vec::new();
        for (width, p) in [(304., &t::LIGHT), (620., &t::DARK)] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 640.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let available = ui.available_width();
                    calendar(ui, p, fonts, &mut state, &data, &mut events);
                    assert!(ui.min_rect().width() <= available + 1.);
                },
            );
            out.textures_delta.clear();
        }
        assert_eq!(state.day, None);
        assert!(events.is_empty());
    }
}
