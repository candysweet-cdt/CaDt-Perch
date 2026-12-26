//! 反代页的「账号池」分区：候选账号的额度读数、冷却状态与是否参与反代。
//! 只消费应用层缓存的状态行，发出 UiEvent；账号库读取不在这里做。

use super::{
    theme::Fonts,
    tokens::{self as t, Palette},
    view::remaining_short,
    widgets,
    workbench::UiEvent,
};
use crate::app::types::{PoolRow, ProxyView};
use eframe::egui::{self, Ui};

fn caption(ui: &mut Ui, fonts: Fonts, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(widgets::rich(text, fonts.regular(t::CAPTION.size), color)).wrap());
}

/// 一行账号的说明文字。读不到额度时明说“未读取”，不写成 0%。
pub(super) fn describe(row: &PoolRow) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !row.plan_type.trim().is_empty() {
        parts.push(row.plan_type.trim().to_owned());
    }
    match (row.short, row.long) {
        (Some(short), Some(long)) => parts.push(format!("5 小时 {short:.0}% · 周 {long:.0}%")),
        (Some(short), None) => parts.push(format!("剩余 {short:.0}%")),
        (None, _) => parts.push("额度未读取".to_owned()),
    }
    let status = if row.frozen {
        "已冻结（不参与反代）".to_owned()
    } else if !row.included {
        "已停用".to_owned()
    } else if let Some(secs) = row.cooldown_secs {
        format!("冷却中，约 {} 后结束", remaining_short(secs))
    } else {
        String::new()
    };
    if !status.is_empty() {
        parts.push(status);
    }
    parts.join(" · ")
}

pub(crate) fn section(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    view: &ProxyView,
    events: &mut Vec<UiEvent>,
) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "账号池",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[1]);
    match view.pool_updated {
        Some(at) => {
            let pace = if view.running {
                "服务运行中，约每 10 秒更新"
            } else {
                "服务未运行，额度与冷却不再更新"
            };
            caption(
                ui,
                fonts,
                &format!(
                    "上次读取 {}（{pace}）。勾选表示参与反代；被上游限流的账号会自动冷却，冷却结束后回到池中。",
                    super::view::when(at)
                ),
                p.secondary.color32(),
            );
        }
        None => caption(ui, fonts, "正在读取账号池…", p.secondary.color32()),
    }
    ui.add_space(t::SPACE[2]);
    if view.pool_updated.is_some() && view.pool.is_empty() {
        caption(
            ui,
            fonts,
            "账号库里还没有可用于反代的 Codex 桌面账号，请先在 Codex 账号页添加或导入。",
            p.secondary.color32(),
        );
    }
    for row in &view.pool {
        let label = if row.label.trim().is_empty() {
            "未命名账号"
        } else {
            row.label.trim()
        };
        ui.horizontal(|ui| {
            if row.frozen {
                // 冻结行不响应勾选：解冻需回账号页操作，避免两处状态互相覆盖。
                ui.label(widgets::rich(
                    label,
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                ui.add_space(t::SPACE[2]);
            } else {
                let toggle = widgets::checkbox(ui, p, fonts, row.included, label);
                if widgets::activated(ui, &toggle) {
                    toggle.request_focus();
                    events.push(UiEvent::ProxyToggleAccount(row.id.clone()));
                }
                ui.add_space(t::SPACE[2]);
            }
            let text = describe(row);
            let color = if row.frozen || !row.included || row.cooldown_secs.is_some() {
                p.warning.color32()
            } else {
                p.secondary.color32()
            };
            ui.label(widgets::rich(text, fonts.regular(t::CAPTION.size), color));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        included: bool,
        short: Option<f64>,
        long: Option<f64>,
        cooldown: Option<u64>,
    ) -> PoolRow {
        PoolRow {
            id: "cadt-fixture".into(),
            label: String::new(),
            plan_type: "Plus".into(),
            included,
            frozen: false,
            short,
            long,
            cooldown_secs: cooldown,
        }
    }

    #[test]
    fn rows_say_unread_instead_of_zero_and_explain_cooldown() {
        assert_eq!(
            describe(&row(true, Some(45.0), Some(80.0), None)),
            "Plus · 5 小时 45% · 周 80%"
        );
        assert_eq!(describe(&row(true, None, None, None)), "Plus · 额度未读取");
        assert_eq!(
            describe(&row(true, Some(0.0), Some(30.0), Some(780))),
            "Plus · 5 小时 0% · 周 30% · 冷却中，约 13 分钟 后结束"
        );
        assert_eq!(
            describe(&row(false, Some(10.0), None, None)),
            "Plus · 剩余 10% · 已停用"
        );
        let frozen = PoolRow {
            frozen: true,
            ..row(false, Some(10.0), None, Some(780))
        };
        assert_eq!(describe(&frozen), "Plus · 剩余 10% · 已冻结（不参与反代）");
    }
}
