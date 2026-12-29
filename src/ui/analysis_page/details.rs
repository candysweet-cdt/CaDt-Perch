use super::*;
pub(super) fn details(ui: &mut Ui, p: &Palette, fonts: Fonts, snapshot: &Snapshot) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        "模型占比 · 按 Token 排序",
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    for (name, v) in &snapshot.report.models {
        let share = 100.0 * v.tokens as f64 / snapshot.total_tokens.max(1) as f64;
        let amount = if v.unpriced > 0 {
            "未计价".to_owned()
        } else {
            format_cost(v.cost_usd)
        };
        ui.add(
            egui::Label::new(widgets::rich(
                format!(
                    "{name} · {share:.1}% · {} Token · {amount}",
                    format_int(v.tokens)
                ),
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ))
            .wrap(),
        );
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
}
