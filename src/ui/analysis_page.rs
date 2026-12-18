//! 账号分析页面：展示本地日志聚合的 Token 用量估算、星期×小时活跃分布、
//! 会话与项目汇总。只消费应用层准备好的快照，不在此处读取文件或发起网络。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::analysis::{Snapshot, WEEKDAYS};
use eframe::egui::{self, Align, Align2, Color32, Layout, Rect, ScrollArea, Sense, Ui, pos2, vec2};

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

fn stat(ui: &mut Ui, fonts: Fonts, p: &Palette, label: &str, value: &str) {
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    snapshot: Option<&Snapshot>,
    loading: bool,
    error: Option<&str>,
    metric_cost: &mut bool,
    events: &mut Vec<UiEvent>,
) {
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "账号分析",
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
    ui.add_space(t::SPACE[1]);
    let scanned = snapshot.map(|s| {
        crate::core::clock::from_unix_secs(s.generated_at)
            .map(super::view::when)
            .unwrap_or_else(|| "时间未知".into())
    });
    let intro = match &scanned {
        Some(when) => format!(
            "统计来自本机会话日志中记录的 Token 用量（上次扫描 {when}），费用按公开 API 标准价目估算，仅供参考，不是账单；日志正文不会被读取或上传。"
        ),
        None => "统计来自本机会话日志中记录的 Token 用量，费用按公开 API 标准价目估算，仅供参考，不是账单；日志正文不会被读取或上传。".into(),
    };
    ui.add(
        egui::Label::new(widgets::rich(
            intro,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ))
        .wrap(),
    );
    if let Some(error) = error {
        ui.add_space(t::SPACE[2]);
        ui.add(
            egui::Label::new(widgets::rich(
                format!("分析未完成：{error}"),
                fonts.regular(t::BODY.size),
                p.warning.color32(),
            ))
            .wrap(),
        );
    }
    let Some(snapshot) = snapshot else {
        ui.add_space(t::SPACE[4]);
        ui.label(widgets::rich(
            if loading {
                "正在扫描本机会话日志…"
            } else {
                "点击「刷新分析」扫描本机的 Codex、Claude 与 Antigravity 会话日志。"
            },
            fonts.regular(t::BODY.size),
            p.secondary.color32(),
        ));
        return;
    };
    ScrollArea::vertical()
        .id_salt("analysis-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(t::SPACE[3]);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[5];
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
                stat(ui, fonts, p, "会话数", &format_int(snapshot.session_count as u64));
            });
            if snapshot.unpriced_events > 0 {
                ui.add_space(t::SPACE[1]);
                ui.add(
                    egui::Label::new(widgets::rich(
                        format!(
                            "另有 {} 条记录使用了未内置单价或模型名为空的用量，未计入费用估算（Token 仍计入）。",
                            snapshot.unpriced_events
                        ),
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                    ))
                    .wrap(),
                );
            }
            ui.add_space(t::SPACE[3]);
            ui.horizontal(|ui| {
                let cost = widgets::button(
                    ui,
                    p,
                    fonts,
                    "费用分布",
                    if *metric_cost {
                        BtnKind::Primary
                    } else {
                        BtnKind::Secondary
                    },
                    true,
                );
                if widgets::activated(ui, &cost) {
                    *metric_cost = true;
                }
                let tokens = widgets::button(
                    ui,
                    p,
                    fonts,
                    "Token 分布",
                    if *metric_cost {
                        BtnKind::Secondary
                    } else {
                        BtnKind::Primary
                    },
                    true,
                );
                if widgets::activated(ui, &tokens) {
                    *metric_cost = false;
                }
            });
            heatmap(ui, p, fonts, snapshot, *metric_cost);

            if snapshot.total_tokens == 0 {
                ui.add_space(t::SPACE[4]);
                ui.label(widgets::rich(
                    "还没有可统计的会话用量记录。",
                    fonts.regular(t::BODY.size),
                    p.secondary.color32(),
                ));
                return;
            }

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                "按来源",
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            for total in &snapshot.sources {
                ui.add(
                    egui::Label::new(widgets::rich(
                        format!(
                            "{} · {} 个会话 · {} Token · {}",
                            total.source.label(),
                            total.sessions,
                            format_int(total.tokens),
                            format_cost(total.cost_usd)
                        ),
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                    ))
                    .wrap(),
                );
            }

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                format!("项目（{}）", snapshot.projects.len()),
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            for project in snapshot.projects.iter().take(15) {
                ui.add(
                    egui::Label::new(widgets::rich(
                        format!(
                            "{} · {} 个会话 · {} Token · {}",
                            project.project,
                            project.sessions,
                            format_int(project.tokens),
                            format_cost(project.cost_usd)
                        ),
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                    ))
                    .wrap(),
                );
            }

            ui.add_space(t::SPACE[4]);
            ui.label(widgets::rich(
                format!("会话（{}）", snapshot.sessions.len()),
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ));
            for session in snapshot.sessions.iter().take(30) {
                let model = if session.model.is_empty() {
                    "模型未知"
                } else {
                    session.model.as_str()
                };
                let project = if session.project.is_empty() {
                    "未标记项目"
                } else {
                    session.project.as_str()
                };
                ui.add(
                    egui::Label::new(widgets::rich(
                        format!(
                            "{} · {} · {} · {} · {} Token · {}",
                            session.source.label(),
                            project,
                            session.id,
                            model,
                            format_int(session.tokens),
                            format_cost(session.cost_usd)
                        ),
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                    ))
                    .wrap(),
                );
            }
            ui.add_space(t::SPACE[4]);
        });
}
