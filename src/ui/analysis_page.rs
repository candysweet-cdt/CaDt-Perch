//! 账号分析页面：展示本地日志聚合的 Token 用量估算、星期×小时活跃分布、
//! 会话与项目汇总。只消费应用层准备好的快照，不在此处读取文件或发起网络。

use super::segmented;
use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::{
    analysis::{
        Snapshot, WEEKDAYS,
        insights::{Report, Totals},
    },
    app::App,
};
mod details;
mod pricing_form;
use eframe::egui::{self, Align, Align2, Color32, Layout, Rect, ScrollArea, Sense, Ui, pos2, vec2};

pub(super) fn today_summary(app: &crate::app::App, now: std::time::SystemTime) -> String {
    use crate::core::clock;
    if let Some(s) = app.analysis_snapshot()
        && let Some((_, v)) = s.report.days.first()
        && clock::from_unix_secs(s.generated_at).and_then(clock::local_date)
            == clock::local_date(now)
    {
        return format!(
            "今日 {} Token · {} 个会话 · 估算 {}",
            format_int(v.tokens),
            s.report.today_sessions,
            format_cost(v.cost_usd)
        );
    }
    if app.analysis_loading() {
        "正在统计今日用量…".into()
    } else {
        "今日用量待刷新".into()
    }
}

fn format_int(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && digits.len().saturating_sub(index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_cost(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        "<$0.01".into()
    } else {
        format!("${value:.2}")
    }
}

pub(super) fn stat(ui: &mut Ui, fonts: Fonts, p: &Palette, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.label(widgets::rich(
            label,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        ui.label(widgets::rich(
            value,
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
    });
}

#[allow(clippy::too_many_arguments)]
fn heatmap(ui: &mut Ui, p: &Palette, fonts: Fonts, snapshot: &Snapshot, metric_cost: bool) {
    ui.add_space(t::SPACE[3]);
    ui.label(widgets::rich(
        if metric_cost {
            "活跃分布 · 每天各小时估算费用（星期 × 本地小时）"
        } else {
            "活跃分布 · 每天各小时 Token（星期 × 本地小时）"
        },
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    let values: Vec<Vec<f64>> = (0..7)
        .map(|w| {
            (0..24)
                .map(|h| {
                    if metric_cost {
                        snapshot.heatmap_cost[w][h]
                    } else {
                        snapshot.heatmap_tokens[w][h] as f64
                    }
                })
                .collect()
        })
        .collect();
    let max = values
        .iter()
        .flatten()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(f64::MIN_POSITIVE);
    let label_w = 36.0;
    let cell_w = ((ui.available_width() - label_w) / 24.0).clamp(8.0, 28.0);
    let cell_h = 16.0;
    let footer = 14.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(label_w + cell_w * 24.0, cell_h * 7.0 + footer),
        Sense::hover(),
    );
    let painter = ui.painter().clone();
    let base = p.accent.color32();
    for (w, label) in WEEKDAYS.iter().enumerate() {
        let y = rect.top() + w as f32 * cell_h;
        widgets::label_at(
            ui,
            pos2(rect.left() + label_w - 6.0, y + cell_h * 0.5),
            Align2::RIGHT_CENTER,
            label,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        );
        for (h, value) in values[w].iter().enumerate() {
            let x = rect.left() + label_w + h as f32 * cell_w;
            let ratio = (*value / max).clamp(0.0, 1.0);
            let alpha = if ratio <= 0.0 {
                18
            } else {
                (28.0 + ratio * 210.0) as u8
            };
            let color = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha);
            let cell = Rect::from_min_size(pos2(x, y), vec2(cell_w - 2.0, cell_h - 2.0));
            painter.rect_filled(cell, 2.0, color);
        }
    }
    for h in (0..24).step_by(3) {
        let x = rect.left() + label_w + h as f32 * cell_w;
        widgets::label_at(
            ui,
            pos2(x, rect.bottom() - footer * 0.5),
            Align2::LEFT_CENTER,
            &format!("{h:02}"),
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        );
    }
}

#[derive(Default)]
pub(super) struct State {
    tab: usize,
    period: usize,
    cost: bool,
    pricing: pricing_form::Form,
}

pub(crate) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    app: &App,
    state: &mut State,
    events: &mut Vec<UiEvent>,
) {
    let loading = app.analysis_loading();
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "用量分析",
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let refresh = widgets::button(
                ui,
                p,
                fonts,
                if loading {
                    "扫描中…"
                } else {
                    "刷新分析"
                },
                BtnKind::Refresh,
                !loading,
            );
            if widgets::activated(ui, &refresh) {
                events.push(UiEvent::RefreshAnalysis);
            }
        });
    });
    ui.add_space(t::SPACE[2]);
    let tabs = [
        ("趋势", "用量趋势".into()),
        ("周报", "本周与上周".into()),
        ("明细", "模型、项目与会话".into()),
        ("计价", "预算与模型单价".into()),
    ];
    if let Some(tab) = segmented::show(ui, p, fonts, "analysis-tabs", &tabs, state.tab, true) {
        state.tab = tab;
    }
    ScrollArea::vertical()
        .id_salt(("analysis-scroll", state.tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(t::SPACE[2]);
            if let Some(message) = app.analysis_error() {
                ui.colored_label(p.warning.color32(), message);
            }
            let Some(snapshot) = app.analysis_snapshot() else {
                ui.label(if loading {
                    "正在扫描本机用量…"
                } else {
                    "点击「刷新分析」重新扫描。"
                });
                return;
            };
            let stamp = crate::core::clock::from_unix_secs(snapshot.generated_at)
                .map(super::view::when)
                .unwrap_or_default();
            ui.label(widgets::rich(
                format!(
                    "上次扫描 {stamp} · 仅统计本机日志，费用按模型单价估算，实际金额以账单为准。"
                ),
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            if snapshot.unpriced_events > 0 {
                ui.label(widgets::rich(
                    format!(
                        "{} 条记录缺少单价，仅统计 Token。可在「计价」中补充。",
                        snapshot.unpriced_events
                    ),
                    fonts.regular(t::CAPTION.size),
                    p.warning.color32(),
                ));
            }
            ui.add_space(t::SPACE[3]);
            let report = &snapshot.report;
            if state.tab == 3 {
                pricing_form::show(ui, p, fonts, app, &mut state.pricing, events);
                return;
            }
            if state.tab == 1 {
                weekly(ui, p, fonts, report);
                return;
            }
            if snapshot.total_tokens == 0 {
                ui.label("还没有可统计的会话用量记录。");
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[4];
                stat(
                    ui,
                    fonts,
                    p,
                    "累计估算费用",
                    &format_cost(snapshot.total_cost),
                );
                stat(
                    ui,
                    fonts,
                    p,
                    "累计 Token",
                    &format_int(snapshot.total_tokens),
                );
                stat(
                    ui,
                    fonts,
                    p,
                    "会话数",
                    &format_int(snapshot.session_count as u64),
                );
            });
            cache(ui, p, fonts, &report.totals);
            if state.tab == 2 {
                details::details(ui, p, fonts, snapshot);
                return;
            }
            ui.add_space(t::SPACE[3]);
            let (busy, notice) = app.export_status();
            ui.horizontal_wrapped(|ui| {
                if let Some((_, month)) = report.months.first() {
                    let budget = app.monthly_budget();
                    let mut label = format!("本月估算 {}", format_cost(month.cost_usd));
                    if budget > 0 {
                        label.push_str(&format!(" / {} 美元", budget));
                    }
                    let over = budget > 0 && month.cost_usd >= f64::from(budget);
                    if over {
                        label.push_str(" · 已达预算");
                    }
                    ui.label(widgets::rich(
                        label,
                        fonts.strong(t::BODY.size),
                        if over { p.warning } else { p.accent }.color32(),
                    ));
                }
                let csv = widgets::button(
                    ui,
                    p,
                    fonts,
                    if busy {
                        "导出中…"
                    } else {
                        "导出每日 CSV"
                    },
                    BtnKind::Secondary,
                    !busy && !loading,
                );
                if widgets::activated(ui, &csv) {
                    events.push(UiEvent::ExportUsage);
                }
            });
            if let Some(text) = notice {
                ui.label(text);
            }
            ui.separator();
            trend(ui, p, fonts, state, report);
            heatmap(ui, p, fonts, snapshot, state.cost);
            ui.add_space(t::SPACE[4]);
        });
}

fn cache(ui: &mut Ui, p: &Palette, fonts: Fonts, t: &Totals) {
    let hit = t
        .hit_rate()
        .map(|n| format!("{n:.1}%"))
        .unwrap_or_else(|| "暂无输入".into());
    ui.label(widgets::rich(
        format!(
            "输入缓存命中率 {hit} · 按普通输入单价估算节省 {}",
            format_cost(t.saved_usd)
        ),
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
    ));
}

fn trend(ui: &mut Ui, p: &Palette, fonts: Fonts, state: &mut State, r: &Report) {
    let periods = [
        ("日", "近 14 天".into()),
        ("周", "近 12 周".into()),
        ("月", "近 12 个月".into()),
    ];
    let metrics = [("Token", "Token 用量".into()), ("费用", "估算费用".into())];
    ui.horizontal_wrapped(|ui| {
        if let Some(i) = segmented::show(ui, p, fonts, "trend-period", &periods, state.period, true)
        {
            state.period = i;
        }
        if let Some(i) = segmented::show(
            ui,
            p,
            fonts,
            "trend-metric",
            &metrics,
            usize::from(state.cost),
            true,
        ) {
            state.cost = i == 1;
        }
    });
    let series = match state.period {
        1 => &r.weeks,
        2 => &r.months,
        _ => &r.days,
    };
    let metric = |v: &Totals| {
        if state.cost {
            v.cost_usd
        } else {
            v.tokens as f64
        }
    };
    let max = series.iter().map(|(_, v)| metric(v)).fold(0.0, f64::max);
    ui.add_space(t::SPACE[2]);
    ui.label(widgets::rich(
        format!(
            "{} · {}{}",
            periods[state.period].1,
            if state.period == 1 {
                "周一起算，"
            } else {
                ""
            },
            "含当前周期"
        ),
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
    ));
    for (date, v) in series {
        ui.horizontal(|ui| {
            ui.label(widgets::rich(
                date,
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
            let ratio = if max > 0.0 { metric(v) / max } else { 0.0 };
            let amount = if state.cost {
                format_cost(v.cost_usd)
            } else {
                format_int(v.tokens)
            };
            let width = (ui.available_width() - t::SPACE[6] * 4.0).max(t::SPACE[6]);
            ui.add(
                egui::ProgressBar::new(ratio as f32)
                    .desired_width(width)
                    .desired_height(t::SPACE[2])
                    .fill(p.accent.color32()),
            );
            ui.label(widgets::rich(
                amount,
                fonts.regular(t::CAPTION.size),
                p.text.color32(),
            ));
        });
    }
}

fn weekly(ui: &mut Ui, p: &Palette, fonts: Fonts, r: &Report) {
    for (i, (monday, v)) in r.weeks.iter().take(2).enumerate() {
        let title = if i == 0 { "本周至今" } else { "上周" };
        ui.label(widgets::rich(
            format!("{title} · {monday} 起"),
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        if v.tokens == 0 {
            ui.label("该周暂无用量记录。");
        } else {
            ui.label(format!(
                "{} Token · 估算 {}",
                format_int(v.tokens),
                format_cost(v.cost_usd)
            ));
            ui.label(format!(
                "输入 {}（含缓存 {}） · 输出 {}",
                format_int(v.input),
                format_int(v.cached),
                format_int(v.output)
            ));
            cache(ui, p, fonts, v);
            if v.unpriced > 0 {
                ui.label(format!("该周有 {} 条记录未计价。", v.unpriced));
            }
            ui.add_space(t::SPACE[2]);
            ui.label(widgets::rich(
                "项目费用前三",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            for (name, total) in &r.top_projects[1 - i] {
                ui.add(
                    egui::Label::new(format!(
                        "{} · {} Token · {}",
                        name,
                        format_int(total.tokens),
                        format_cost(total.cost_usd)
                    ))
                    .wrap(),
                );
            }
        }
        ui.add_space(t::SPACE[3]);
        ui.separator();
        ui.add_space(t::SPACE[3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trend_controls_wrap_at_minimum_width() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let mut state = State::default();
        let report = Report {
            days: vec![(
                "2027-01-01".into(),
                Totals {
                    tokens: 123456789,
                    ..Default::default()
                },
            )],
            ..Default::default()
        };
        for (width, p) in [(304., &t::LIGHT), (610., &t::DARK)] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 420.))),
                    ..Default::default()
                },
                |ui| {
                    let avail = ui.available_width();
                    trend(ui, p, fonts, &mut state, &report);
                    assert!(ui.min_rect().width() <= avail + 1.);
                },
            );
            out.textures_delta.clear();
            assert_eq!(state.period, 0);
            assert!(!state.cost);
        }
    }
}
