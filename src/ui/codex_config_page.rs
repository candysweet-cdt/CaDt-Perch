//! Codex 专用配置页：自动预热、重置检测与切号保留本地会话。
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
    pub reset_enabled: bool,
    pub reset_minutes: u64,
    pub reset_accounts: Vec<(String, String, bool)>,
    pub reset_status: Vec<String>,
    pub reset_history: Vec<String>,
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

struct AccountGroup<'a> {
    title: &'static str,
    note: &'static str,
    accounts: &'a [(String, String, bool)],
    toggle: fn(String) -> UiEvent,
}

/// 宽窗分两列，窄窗把账号放在说明下方；预热和检测独立取值、分发。
fn accounts_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    group: AccountGroup<'_>,
    events: &mut Vec<UiEvent>,
) {
    let row_width = ui.available_width();
    let description = |ui: &mut Ui| {
        ui.label(widgets::rich(
            group.title,
            fonts.regular(t::BODY.size),
            p.text.color32(),
        ));
        ui.add_space(t::SPACE[1]);
        caption(ui, p, fonts, group.note);
    };
    let mut chips = |ui: &mut Ui| {
        for (id, label, checked) in group.accounts {
            // 超长别名用原生复选框换行，避免裁掉名称或扩大横向布局。
            let chip = if widgets::check_chip_size(ui, fonts, label).x > row_width {
                let mut selected = *checked;
                ui.checkbox(
                    &mut selected,
                    widgets::rich(label, fonts.regular(t::BODY.size), p.text.color32()),
                )
            } else {
                widgets::check_chip(ui, p, fonts, *checked, label)
            };
            if widgets::activated(ui, &chip) {
                chip.request_focus();
                events.push((group.toggle)(id.clone()));
            }
        }
    };
    let widest = group
        .accounts
        .iter()
        .map(|(_, label, _)| widgets::check_chip_size(ui, fonts, label).x)
        .fold(0.0_f32, f32::max);
    if widest > 0.0 && row_width >= widest + t::SPACE[4] + 220.0 {
        ui.horizontal_top(|ui| {
            let left = row_width - widest - t::SPACE[4];
            ui.vertical(|ui| {
                ui.set_width(left);
                description(ui);
            });
            ui.add_space(t::SPACE[4]);
            ui.vertical(|ui| {
                ui.set_width(widest);
                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                    chips(ui);
                });
            });
        });
    } else {
        description(ui);
        ui.add_space(t::SPACE[2]);
        if group.accounts.is_empty() {
            caption(ui, p, fonts, "暂无可选的 Codex 桌面账号。");
        } else if widest > row_width {
            chips(ui);
        } else {
            ui.horizontal_wrapped(chips);
        }
    }
}

fn card(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.surface.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(20, 14))
}

/// 自动预热卡片：总开关、限定时段、参与账号，行间用细分隔线隔开。
fn warmup_card(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    card(p).show(ui, |ui| {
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
        accounts_row(
            ui,
            p,
            fonts,
            AccountGroup {
                title: "自动预热账号",
                note: ACCOUNT_NOTE,
                accounts: &view.accounts,
                toggle: UiEvent::ToggleCodexAutoWarmupAccount,
            },
            events,
        );
        ui.add_space(t::SPACE[2]);
    });
}

fn parse_minutes(text: &str) -> Option<u64> {
    text.trim().parse().ok().filter(|n| (5..=1440).contains(n))
}

fn interval_field(ui: &mut Ui, p: &Palette, fonts: Fonts, saved: u64, events: &mut Vec<UiEvent>) {
    let id = ui.make_persistent_id("codex-reset-minutes");
    let mut draft = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| saved.to_string());
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let response = ui
        .horizontal_wrapped(|ui| {
            let label = ui.label(widgets::rich(
                "检测间隔（分钟）",
                fonts.regular(t::BODY.size),
                p.text.color32(),
            ));
            ui.add(
                TextEdit::singleline(&mut draft)
                    .id(id)
                    .font(fonts.regular(t::BODY.size))
                    .text_color(p.text.color32())
                    .desired_width(64.0),
            )
            .labelled_by(label.id)
        })
        .inner;
    let minutes = parse_minutes(&draft);
    if minutes.is_none() {
        ui.label(widgets::rich(
            "请输入 5–1440 的整数，未保存。",
            fonts.regular(t::CAPTION.size),
            p.warning.color32(),
        ));
    } else {
        caption(ui, p, fonts, "5–1440 分钟，按回车或离开输入框保存。");
    }
    // 避免键入 600 时先按 6、60 两次重新调度。
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, draft));
    } else {
        ui.data_mut(|d| d.remove_temp::<String>(id));
        if response.lost_focus()
            && !escape
            && let Some(n) = minutes.filter(|&n| n != saved)
        {
            events.push(UiEvent::SetCodexResetMinutes(n));
        }
    }
}

fn reset_card(ui: &mut Ui, p: &Palette, fonts: Fonts, view: &View, events: &mut Vec<UiEvent>) {
    card(p).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if switch_row(ui, p, fonts, "重置检测与通知", view.reset_enabled, true) {
            events.push(UiEvent::SetCodexResetEnabled(!view.reset_enabled));
        }
        caption(ui, p, fonts, "仅提醒新可用重置卡和周额度提前恢复至少 5 个百分点。首次检测只记录现状，不监听 5h，不自动用卡。");
        ui.add_space(t::SPACE[3]);
        interval_field(ui, p, fonts, view.reset_minutes, events);
        ui.add_space(t::SPACE[3]);
        widgets::rule(ui, p, ui.available_width());
        ui.add_space(t::SPACE[3]);
        accounts_row(ui, p, fonts, AccountGroup {
            title: "检测账号",
            note: "只检测勾选的桌面订阅账号，与自动预热无关。栖木在托盘运行时仍会检测，退出后停止。",
            accounts: &view.reset_accounts,
            toggle: UiEvent::ToggleCodexResetAccount,
        }, events);
        heading(ui, p, fonts, "检测状态");
        if !view.reset_accounts.iter().any(|(_, _, checked)| *checked) {
            caption(ui, p, fonts, "请勾选要检测的账号");
        } else if !view.reset_enabled {
            caption(ui, p, fonts, "检测已关闭");
        } else if view.reset_status.is_empty() {
            caption(ui, p, fonts, "等待首次检测");
        }
        for line in &view.reset_status {
            caption(ui, p, fonts, line);
        }
        heading(ui, p, fonts, "最近记录");
        if view.reset_history.is_empty() {
            caption(ui, p, fonts, "暂无重置通知记录");
        }
        for line in &view.reset_history {
            caption(ui, p, fonts, line);
        }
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
            reset_card(ui, p, fonts, view, events);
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
            reset_enabled: false,
            reset_minutes: 30,
            reset_accounts: vec![("cxa-1".into(), "测试甲".into(), false)],
            reset_status: vec![],
            reset_history: vec![],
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
                    egui::vec2(width, 1400.0),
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
    fn reset_interval_rejects_incomplete_and_out_of_range_values() {
        for text in ["", "4", "1441", "5.5", "-30", "30x"] {
            assert_eq!(parse_minutes(text), None);
        }
        for n in [5, 30, 1440] {
            assert_eq!(parse_minutes(&n.to_string()), Some(n));
        }
    }

    #[test]
    fn reset_status_and_history_wrap_in_both_themes() {
        let mut v = view(true, false);
        let (empty, _) = render(&v, 900.0);
        assert!(empty.iter().any(|s| s == "请勾选要检测的账号"));
        v.reset_enabled = true;
        v.reset_accounts[0].2 = true;
        v.reset_status
            .push("测试甲 · 上次成功 09:30 · 可用卡数未知 · 查询失败".into());
        v.reset_history = vec![
            "09:30 测试甲 新增 1 张重置卡".into(),
            "09:00 测试甲 周额度提前恢复：20% → 25%".into(),
        ];
        for palette in [t::LIGHT, t::DARK] {
            let mut events = Vec::new();
            let mut out = Context::default().run_ui(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| reset_card(ui, &palette, fonts(), &v, &mut events),
            );
            out.textures_delta.clear();
            let lines = texts(&out);
            assert!(events.is_empty());
            assert!(text_right(&out) <= 320.0);
            assert!(lines.contains(&v.reset_status[0]));
            assert!(
                lines
                    .windows(2)
                    .any(|pair| pair == v.reset_history.as_slice())
            );
        }
    }

    #[test]
    fn keyboard_routes_the_same_account_to_independent_controls() {
        let ctx = Context::default();
        let v = view(false, false);
        let mut events = vec![];
        let mut frame = |key: Option<egui::Key>| {
            let mut raw = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1400.0),
                )),
                ..Default::default()
            };
            if let Some(key) = key {
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            ctx.run_ui(raw, |ui| show(ui, &t::LIGHT, fonts(), &v, &mut events))
                .textures_delta
                .clear();
        };
        frame(None);
        for _ in 0..16 {
            frame(Some(egui::Key::Tab));
            frame(Some(egui::Key::Space));
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, UiEvent::SetCodexResetEnabled(true)))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, UiEvent::ToggleCodexResetAccount(id) if id == "cxa-1"))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, UiEvent::ToggleCodexAutoWarmupAccount(id) if id == "cxa-1"))
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, UiEvent::ToggleCodexResetAccount(id) if id == "cxa-2"))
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
