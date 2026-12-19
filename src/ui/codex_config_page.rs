//! Codex 专用配置页：自动预热卡片（总开关、限定时段、参与账号）与切号保留本地会话。
//! 渲染帧只发出 UiEvent，读写设置与调度由应用层完成。

use super::{
    settings_more::{Draft, draft_action},
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets,
    workbench::UiEvent,
};
use eframe::egui::{
    self, Align, CornerRadius, Frame, Layout, Margin, ScrollArea, Stroke, TextEdit, Ui,
};

/// 页面一次渲染所需的快照；由 workbench 每帧从 App 读取。
pub(crate) struct View {
    pub preserve_sessions: bool,
    pub auto_warmup: bool,
    pub schedule: bool,
    pub start: String,
    pub end: String,
    /// (账号 id, 展示名, 是否参与自动预热)；只含已保存的 Codex 桌面账号。
    pub accounts: Vec<(String, String, bool)>,
    pub status: Option<String>,
    pub error: Option<String>,
}

const ACCOUNT_NOTE: &str =
    "仅为选中的账号发送固定 hello 请求；已激活、额度耗尽或冷却中的账号会跳过。";
const PRESERVE_NOTE: &str = "切号时把当前账号的项目与会话状态复制给目标账号，失败不影响切号。";

fn heading(ui: &mut Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        text,
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[2]);
}

fn caption(ui: &mut Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add(
        egui::Label::new(widgets::rich(
            text,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ))
        .wrap(),
    );
}

fn start_draft_id() -> egui::Id {
    egui::Id::unique("perch-warmup-start-draft")
}

fn end_draft_id() -> egui::Id {
    egui::Id::unique("perch-warmup-end-draft")
}

/// 卡片里的一行「标题 + 右侧开关」；返回用户是否切换了开关。
fn switch_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    label: &str,
    on: bool,
    enabled: bool,
) -> bool {
    let mut toggled = false;
    ui.horizontal(|ui| {
        let ink = if enabled {
            p.text.color32()
        } else {
            p.disabled.color32()
        };
        ui.label(widgets::rich(label, fonts.regular(t::BODY.size), ink));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let sw = widgets::switch(ui, p, on, enabled, label);
            if enabled && widgets::activated(ui, &sw) {
                sw.request_focus();
                toggled = true;
            }
        });
    });
    toggled
}

/// 时段输入框：输入到一半（如 “06:”）留在 egui 临时状态里，不立刻写回设置。
fn time_field(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    saved: &str,
    draft_id: egui::Id,
    is_start: bool,
    events: &mut Vec<UiEvent>,
) {
    let ctx = ui.ctx().clone();
    let mut draft = ctx
        .data(|data| data.get_temp::<String>(draft_id))
        .unwrap_or_else(|| saved.to_owned());
    let edit = ui.add(
        TextEdit::singleline(&mut draft)
            .font(fonts.regular(t::BODY.size))
            .text_color(p.text.color32())
            .margin(Margin::symmetric(8, 6))
            .desired_width(64.0)
            .hint_text("HH:MM"),
    );
    match draft_action(&draft, saved, edit.lost_focus()) {
        Draft::Apply(time) => {
            ctx.data_mut(|data| data.insert_temp(draft_id, draft));
            events.push(UiEvent::SetCodexAutoWarmupTime(is_start, time));
        }
        Draft::Keep => {
            ctx.data_mut(|data| data.insert_temp(draft_id, draft));
        }
        Draft::Reset => {
            ctx.data_mut(|data| data.remove_temp::<String>(draft_id));
        }
    }
}

fn schedule_fields(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            "开始",
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        time_field(ui, p, fonts, &view.start, start_draft_id(), true, events);
        ui.add_space(t::SPACE[1]);
        ui.label(widgets::rich(
            "结束",
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        time_field(ui, p, fonts, &view.end, end_draft_id(), false, events);
    });
    ui.add_space(t::SPACE[1]);
    caption(
        ui,
        p,
        fonts,
        "本地时间，含开始不含结束；结束早于开始表示跨午夜（如 22:00–06:00），起止相同视为全天。",
    );
}

fn chip_list(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    for (id, label, checked) in &view.accounts {
        let chip = widgets::check_chip(ui, p, fonts, *checked, label);
        if widgets::activated(ui, &chip) {
            chip.request_focus();
            events.push(UiEvent::ToggleCodexAutoWarmupAccount(id.clone()));
        }
    }
}

/// 「自动预热账号」：左侧标题与说明，右侧竖排账号胶囊；太窄时胶囊换行放到说明下方。
fn accounts_row(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    let row_width = ui.available_width();
    let widest = view
        .accounts
        .iter()
        .map(|(_, label, _)| widgets::check_chip_size(ui, fonts, label).x)
        .fold(0.0_f32, f32::max);
    if widest > 0.0 && row_width >= widest + t::SPACE[4] + 220.0 {
        ui.horizontal_top(|ui| {
            let left = row_width - widest - t::SPACE[4];
            ui.vertical(|ui| {
                ui.set_width(left);
                ui.label(widgets::rich(
                    "自动预热账号",
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                ui.add_space(t::SPACE[1]);
                caption(ui, p, fonts, ACCOUNT_NOTE);
            });
            ui.add_space(t::SPACE[4]);
            ui.vertical(|ui| {
                ui.set_width(widest);
                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                    chip_list(ui, p, fonts, view, events);
                });
            });
        });
    } else {
        ui.label(widgets::rich(
            "自动预热账号",
            fonts.regular(t::BODY.size),
            p.text.color32(),
        ));
        ui.add_space(t::SPACE[1]);
        caption(ui, p, fonts, ACCOUNT_NOTE);
        ui.add_space(t::SPACE[2]);
        if view.accounts.is_empty() {
            caption(ui, p, fonts, "还没有已保存的 Codex 桌面账号。");
        } else {
            ui.horizontal_wrapped(|ui| {
                chip_list(ui, p, fonts, view, events);
            });
        }
    }
}

/// 自动预热卡片：总开关、限定时段、参与账号，行间用细分隔线隔开。
fn warmup_card(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    Frame::new()
        .fill(p.surface.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(20, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(t::SPACE[2]);
            if switch_row(ui, p, fonts, "自动预热 5h 窗口", view.auto_warmup, true) {
                events.push(UiEvent::SetCodexAutoWarmup(!view.auto_warmup));
            }
            ui.add_space(t::SPACE[4]);
            widgets::rule(ui, p, ui.available_width());
            ui.add_space(t::SPACE[4]);
            // 限定时段依附于自动预热：总开关关闭时整行禁用，不响应点击。
            if switch_row(
                ui,
                p,
                fonts,
                "限定自动预热时段",
                view.schedule,
                view.auto_warmup,
            ) {
                events.push(UiEvent::SetCodexAutoWarmupSchedule(!view.schedule));
            }
            if view.auto_warmup && view.schedule {
                ui.add_space(t::SPACE[2]);
                schedule_fields(ui, p, fonts, view, events);
            }
            ui.add_space(t::SPACE[4]);
            widgets::rule(ui, p, ui.available_width());
            ui.add_space(t::SPACE[4]);
            accounts_row(ui, p, fonts, view, events);
            ui.add_space(t::SPACE[2]);
        });
}

pub(crate) fn show(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    ScrollArea::vertical()
        .id_salt("codex-config-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(widgets::rich(
                "Codex 配置",
                fonts.strong(t::HEADING.size),
                p.text.color32(),
            ));
            ui.add_space(t::SPACE[3]);
            warmup_card(ui, p, fonts, view, events);
            if let Some(status) = &view.status {
                ui.add_space(t::SPACE[2]);
                caption(ui, p, fonts, status);
            }
            if let Some(error) = &view.error {
                ui.add_space(t::SPACE[2]);
                ui.add(
                    egui::Label::new(widgets::rich(
                        error,
                        fonts.regular(t::CAPTION.size),
                        p.warning.color32(),
                    ))
                    .wrap(),
                );
            }

            heading(ui, p, fonts, "切换与本地会话");
            let preserve =
                widgets::checkbox(ui, p, fonts, view.preserve_sessions, "切账号时保留本地会话");
            if widgets::activated(ui, &preserve) {
                preserve.request_focus();
                events.push(UiEvent::SetCodexPreserveSessions(!view.preserve_sessions));
            }
            ui.add_space(t::SPACE[1]);
            caption(ui, p, fonts, PRESERVE_NOTE);
            ui.add_space(t::SPACE[4]);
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

    fn view(auto_warmup: bool, schedule: bool) -> View {
        View {
            preserve_sessions: true,
            auto_warmup,
            schedule,
            start: "06:00".to_owned(),
            end: "22:00".to_owned(),
            accounts: vec![
                ("cxa-1".to_owned(), "oraskyc@hotmail.com".to_owned(), true),
                ("cxa-2".to_owned(), "1213hzc@gmail.com".to_owned(), true),
            ],
            status: None,
            error: None,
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

    /// 所有文字绘制的最大右边界；用于检查窄窗下不溢出。
    fn text_right(out: &egui::FullOutput) -> f32 {
        fn collect(shape: &Shape, right: &mut f32) {
            match shape {
                Shape::Text(text) => *right = right.max(text.visual_bounding_rect().right()),
                Shape::Vec(parts) => {
                    for part in parts {
                        collect(part, right);
                    }
                }
                _ => {}
            }
        }
        let mut right = 0.0_f32;
        for clipped in &out.shapes {
            collect(&clipped.shape, &mut right);
        }
        right
    }

    fn render(view: &View, width: f32) -> (Vec<String>, Vec<UiEvent>) {
        let (texts, events, _) = render_with_bounds(view, width);
        (texts, events)
    }

    fn render_with_bounds(view: &View, width: f32) -> (Vec<String>, Vec<UiEvent>, f32) {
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
                show(ui, &t::LIGHT, fonts(), view, &mut events);
            },
        );
        out.textures_delta.clear();
        (texts(&out), events, text_right(&out))
    }

    #[test]
    fn card_shows_switches_account_chips_and_preserve_section() {
        let (texts, events) = render(&view(false, false), 900.0);
        assert!(events.is_empty(), "只渲染不产生事件");
        for needle in [
            "自动预热 5h 窗口",
            "限定自动预热时段",
            "自动预热账号",
            "oraskyc@hotmail.com",
            "1213hzc@gmail.com",
            "切账号时保留本地会话",
        ] {
            assert!(
                texts.iter().any(|text| text == needle),
                "缺少 {needle}：{texts:?}"
            );
        }
        assert!(
            !texts.iter().any(|text| text == "06:00"),
            "未开启限定时段时不显示时间输入"
        );
    }

    #[test]
    fn schedule_times_only_show_when_enabled() {
        let (off, _) = render(&view(false, true), 900.0);
        assert!(!off.iter().any(|text| text == "06:00"));
        let (on, events) = render(&view(true, true), 900.0);
        assert!(on.iter().any(|text| text == "06:00"));
        assert!(on.iter().any(|text| text == "22:00"));
        assert!(events.is_empty());
    }

    #[test]
    fn narrow_width_wraps_account_chips_below_the_note() {
        let (texts, events, right) = render_with_bounds(&view(true, false), 360.0);
        assert!(events.is_empty());
        assert!(texts.iter().any(|text| text == "1213hzc@gmail.com"));
        assert!(
            right <= 360.0,
            "窄窗下文字不应溢出：right={right}，texts={texts:?}"
        );
    }

    #[test]
    fn wide_layout_stays_inside_the_page() {
        let (texts, _, right) = render_with_bounds(&view(true, true), 900.0);
        assert!(right <= 900.0, "宽窗下文字溢出：right={right}");
        for needle in ["开始", "结束", "切换与本地会话"] {
            assert!(texts.iter().any(|text| text == needle), "缺少 {needle}");
        }
    }
}
