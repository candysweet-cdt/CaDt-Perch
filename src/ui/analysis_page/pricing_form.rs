use super::*;
use crate::app::reports;

#[derive(Default)]
pub(super) struct Form {
    budget: Option<String>,
    model: String,
    fields: [String; 3],
    error: Option<&'static str>,
}

pub(super) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    app: &App,
    form: &mut Form,
    events: &mut Vec<UiEvent>,
) {
    ui.label(widgets::rich(
        "月预算 · 美元",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.label("按本地自然月估算，达到预算时发送托盘提醒。填 0 关闭。");
    let budget = form
        .budget
        .get_or_insert_with(|| app.monthly_budget().to_string());
    ui.horizontal_wrapped(|ui| {
        let name = ui.label("预算");
        ui.add(
            egui::TextEdit::singleline(budget)
                .char_limit(9)
                .desired_width(t::SPACE[6] * 3.0),
        )
        .labelled_by(name.id);
        let value = budget.trim().parse::<u32>().ok();
        let save = widgets::button(
            ui,
            p,
            fonts,
            "保存预算",
            BtnKind::Secondary,
            value.is_some_and(|n| n != app.monthly_budget()),
        );
        if widgets::activated(ui, &save)
            && let Some(usd) = value
        {
            events.push(UiEvent::SetBudget(usd));
        }
        if value.is_none() {
            ui.colored_label(p.warning.color32(), "请输入非负整数。");
        }
    });
    ui.label(format!(
        "当前预算  {}",
        if app.monthly_budget() > 0 {
            format!("{} 美元", app.monthly_budget())
        } else {
            "已关闭".into()
        }
    ));
    ui.add_space(t::SPACE[4]);
    ui.separator();
    ui.label(widgets::rich(
        "自定义模型单价",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.label("单位为美元 / 百万 Token。按完整模型名匹配，保存后重新估算全部历史。");
    let mut models: std::collections::BTreeSet<_> = app.prices().keys().cloned().collect();
    if let Some(s) = app.analysis_snapshot() {
        models.extend(
            s.report
                .models
                .iter()
                .filter(|(k, _)| k != "未知模型")
                .map(|(k, _)| k.to_ascii_lowercase()),
        );
    }
    if models.is_empty() {
        ui.label("还没有带模型名的用量记录。");
    } else {
        let old = form.model.clone();
        let width = ui.available_width();
        egui::ComboBox::from_id_salt("price-model")
            .width(width)
            .truncate()
            .selected_text(if old.is_empty() {
                "选择模型"
            } else {
                old.as_str()
            })
            .show_ui(ui, |ui| {
                for model in models {
                    ui.selectable_value(&mut form.model, model.clone(), model);
                }
            });
        let saved = app.prices().get(&form.model);
        if form.model != old {
            form.error = None;
            form.fields = saved
                .map(|p| p.map(|n| (n as f64 / 1_000_000.).to_string()))
                .unwrap_or_default();
        }
        if !form.model.is_empty() {
            if let Some(price) = saved {
                let rate = crate::analysis::pricing::Rate::from_price(price);
                ui.label(format!(
                    "已保存 · 输入 {} / 缓存 {} / 输出 {}",
                    rate.input, rate.cached, rate.output
                ));
            } else if let Some(rate) = crate::analysis::pricing::rate_for(
                &form.model,
                crate::core::clock::unix_secs(std::time::SystemTime::now()),
            ) {
                ui.label(format!(
                    "当前内置 · 输入 {} / 缓存 {} / 输出 {}",
                    rate.input, rate.cached, rate.output
                ));
            } else {
                ui.label("该模型暂无内置单价。");
            }
            for (label, field) in ["普通输入", "缓存输入", "模型输出"]
                .into_iter()
                .zip(&mut form.fields)
            {
                ui.horizontal(|ui| {
                    let name = ui.label(label);
                    ui.add(
                        egui::TextEdit::singleline(field)
                            .char_limit(16)
                            .desired_width(t::SPACE[6] * 4.0),
                    )
                    .labelled_by(name.id);
                });
            }
            ui.horizontal_wrapped(|ui| {
                let save = widgets::button(
                    ui,
                    p,
                    fonts,
                    "保存单价",
                    BtnKind::Secondary,
                    !app.analysis_loading(),
                );
                if widgets::activated(ui, &save) {
                    match reports::parse_price(&form.model, &form.fields) {
                        Ok((key, value)) => {
                            form.error = None;
                            events.push(UiEvent::SetPrice(key, Some(value)));
                        }
                        Err(msg) => form.error = Some(msg),
                    }
                }
                if saved.is_some() {
                    let clear = widgets::button(
                        ui,
                        p,
                        fonts,
                        "移除自定义",
                        BtnKind::Quiet,
                        !app.analysis_loading(),
                    );
                    if widgets::activated(ui, &clear) {
                        events.push(UiEvent::SetPrice(form.model.clone(), None));
                        form.fields = Default::default();
                        form.error = None;
                    }
                }
            });
        }
        if let Some(msg) = form.error {
            ui.colored_label(p.warning.color32(), msg);
        }
    }
    if let Some(msg) = app.settings_error() {
        ui.colored_label(p.warning.color32(), msg);
    }
}
