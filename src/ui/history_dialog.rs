//! 「额度历史」弹窗：最近 7 天的额度曲线与文字摘要。
//! 只消费应用层整理好的 Chart，不读文件、不发起查询；自绘折线，不引入图表库。

use super::{
    dialogs::{footer_row, title_row},
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::core::history::Chart;
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Id, Margin, Role, Sense, Stroke, Vec2, WidgetInfo, pos2,
    vec2,
};

const MAX_WIDTH: f32 = 520.0;
const CHART_HEIGHT: f32 = 168.0;

fn ink_accent(p: &Palette) -> Color32 {
    p.accent.color32()
}
fn ink_info(p: &Palette) -> Color32 {
    p.info.color32()
}
fn ink_success(p: &Palette) -> Color32 {
    p.success.color32()
}
fn ink_warning(p: &Palette) -> Color32 {
    p.warning.color32()
}

/// 曲线最多用四种令牌色循环区分；文字摘要与图例顺序不依赖颜色。
const SERIES_INKS: [fn(&Palette) -> Color32; 4] = [ink_accent, ink_info, ink_success, ink_warning];

pub(super) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    view: &crate::app::history::Session,
    events: &mut Vec<UiEvent>,
) {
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
    // 预留窗边与边框；正文宽度封顶，窗口更窄时随之收缩。
    let limit = window - frame.total_margin().sum() - Vec2::splat(2.0 * t::SPACE[3]);
    let response = egui::Modal::new(Id::unique("perch-history-modal"))
        .backdrop_color(Color32::from_black_alpha(if p.surface.color32().r() < 80 {
            120
        } else {
            64
        }))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, MAX_WIDTH));
            ui.set_max_height(limit.y.max(1.0));
            content(ui, p, fonts, icon, view)
        });
    if response.inner || response.should_close() {
        events.push(UiEvent::CloseHistory);
    }
}

fn caption(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add(
        egui::Label::new(widgets::rich(
            text,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ))
        .wrap(),
    );
}

fn series_name(label: &str) -> &str {
    if label.is_empty() { "积分" } else { label }
}

fn content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    view: &crate::app::history::Session,
) -> bool {
    let mut close = false;
    title_row(ui, p, fonts, icon, "额度历史 · 最近 7 天", &mut close);
    ui.add_space(t::SPACE[3]);
    if view.loading {
        caption(ui, p, fonts, "正在读取本机的额度记录…");
    } else if let Some(error) = &view.error {
        ui.add(
            egui::Label::new(widgets::rich(
                error,
                fonts.regular(t::BODY.size),
                p.warning.color32(),
            ))
            .wrap(),
        );
    } else if let Some(chart) = &view.chart {
        if chart.series.is_empty() {
            caption(
                ui,
                p,
                fonts,
                "还没有可展示的额度记录。刷新几次账号状态后，这里会出现曲线。",
            );
        } else {
            legend(ui, p, fonts, chart);
            draw_chart(ui, p, fonts, chart);
            ui.add_space(t::SPACE[3]);
            for line in &chart.summary {
                ui.add(
                    egui::Label::new(widgets::rich(
                        line,
                        fonts.regular(t::BODY.size),
                        p.text.color32(),
                    ))
                    .wrap(),
                );
            }
            ui.add_space(t::SPACE[2]);
            caption(
                ui,
                p,
                fonts,
                "曲线来自本机每次查询到的读数；5 小时窗口会周期性重置，“约多久后用尽”仅供参考。",
            );
        }
    }
    ui.add_space(18.0);
    footer_row(ui, |ui| {
        let button = widgets::button(ui, p, fonts, "关闭", BtnKind::Secondary, true);
        if widgets::activated(ui, &button) {
            close = true;
        }
    });
    close
}

fn legend(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, chart: &Chart) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t::SPACE[4];
        for (index, series) in chart.series.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(18.0, 12.0), Sense::hover());
            ui.painter().line_segment(
                [
                    pos2(rect.left(), rect.center().y),
                    pos2(rect.right(), rect.center().y),
                ],
                Stroke::new(2.0, SERIES_INKS[index % SERIES_INKS.len()](p)),
            );
            ui.label(widgets::rich(
                series_name(&series.label),
                fonts.regular(t::CAPTION.size),
                p.text.color32(),
            ));
        }
    });
}

/// 积分曲线的纵轴上限取一个整齐的数；百分比曲线固定 0–100，形状前后可比。
fn axis_top(chart: &Chart) -> (f64, bool) {
    let percent = chart.series.iter().all(|series| !series.label.is_empty());
    if percent {
        return (100.0, true);
    }
    let peak = chart
        .series
        .iter()
        .flat_map(|series| series.points.iter().map(|(_, value)| *value))
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let magnitude = 10f64.powf(peak.log10().floor());
    ((peak / magnitude).ceil() * magnitude, false)
}

fn axis_text(value: f64, percent: bool) -> String {
    if percent {
        format!("{value:.0}%")
    } else {
        format!("{value:.0}")
    }
}

fn draw_chart(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, chart: &Chart) {
    let width = ui.available_width().max(200.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, CHART_HEIGHT), Sense::hover());
    // 读屏读不出图形：把每条曲线的文字摘要作为可访问名称。
    let accessible = chart.summary.join("；");
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, accessible.clone()));
    let painter = ui.painter().clone();
    let plot = egui::Rect::from_min_max(
        pos2(rect.left() + 44.0, rect.top() + 6.0),
        pos2(rect.right() - 8.0, rect.bottom() - 20.0),
    );
    let (top, percent) = axis_top(chart);
    let secondary = p.secondary.color32();
    for (fraction, value) in [(0.0, 0.0), (0.5, top / 2.0), (1.0, top)] {
        let y = plot.bottom() - plot.height() * fraction;
        painter.line_segment(
            [pos2(plot.left(), y), pos2(plot.right(), y)],
            Stroke::new(1.0, p.divider.color32()),
        );
        widgets::label_at(
            ui,
            pos2(rect.left() + 38.0, y),
            egui::Align2::RIGHT_CENTER,
            axis_text(value, percent).as_str(),
            fonts.regular(t::CAPTION.size),
            secondary,
        );
    }
    let span = chart.to.saturating_sub(chart.from).max(1) as f32;
    let x = |ts: u64| plot.left() + ts.saturating_sub(chart.from) as f32 / span * plot.width();
    let y = |value: f64| plot.bottom() - value as f32 / top as f32 * plot.height();
    for (index, series) in chart.series.iter().enumerate() {
        let color = SERIES_INKS[index % SERIES_INKS.len()](p);
        let stroke = Stroke::new(2.0, color);
        for pair in series.points.windows(2) {
            painter.line_segment(
                [
                    pos2(x(pair[0].0), y(pair[0].1)),
                    pos2(x(pair[1].0), y(pair[1].1)),
                ],
                stroke,
            );
        }
        // 只有一个读数时也画得出点，不留空白。
        for &(ts, value) in &series.points {
            painter.circle_filled(pos2(x(ts), y(value)), 2.5, color);
        }
    }
    // 时间轴只标起点与现在，避免密集刻度挤在一起。
    widgets::label_at(
        ui,
        pos2(plot.left(), rect.bottom() - 8.0),
        egui::Align2::LEFT_CENTER,
        "7 天前",
        fonts.regular(t::CAPTION.size),
        secondary,
    );
    widgets::label_at(
        ui,
        pos2(plot.right(), rect.bottom() - 8.0),
        egui::Align2::RIGHT_CENTER,
        "现在",
        fonts.regular(t::CAPTION.size),
        secondary,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::history::Series;
    use crate::core::model::{Edition, PlatformId, PlatformKind};

    fn session(chart: Chart) -> crate::app::history::Session {
        crate::app::history::Session {
            platform: PlatformId::new(PlatformKind::Codex, Edition::International),
            account_id: "cadt-fixture".into(),
            loading: false,
            chart: Some(chart),
            error: None,
        }
    }

    fn chart(percent: bool) -> Chart {
        let label = if percent { "一周窗口" } else { "" };
        Chart {
            from: 1_000,
            to: 2_000,
            series: vec![Series {
                label: label.into(),
                points: vec![(1_000, 80.0), (1_500, 60.0), (2_000, 320.0)],
            }],
            summary: vec![format!("{label}：摘要")],
            dropped: 0,
        }
    }

    #[test]
    fn percent_axis_is_fixed_and_credit_axis_rounds_up() {
        assert_eq!(axis_top(&chart(true)), (100.0, true));
        assert_eq!(axis_top(&chart(false)), (400.0, false));
        assert_eq!(series_name(""), "积分");
        assert_eq!(series_name("5 小时窗口"), "5 小时窗口");
    }

    #[test]
    fn dialog_renders_with_and_without_data_and_closes_on_escape() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let p = &t::LIGHT;
        let empty = Chart::default();
        for view in [
            session(chart(true)),
            session(empty.clone()),
            session(chart(false)),
        ] {
            let mut events = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                show(&ctx, p, fonts, None, &view, &mut events);
            });
            output.textures_delta.clear();
            assert!(events.is_empty(), "没有输入时不发出关闭事件");
        }
        let mut events = Vec::new();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            show(&ctx, p, fonts, None, &session(chart(true)), &mut events);
        });
        output.textures_delta.clear();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, UiEvent::CloseHistory)),
            "Esc 关闭弹窗"
        );
    }
}
