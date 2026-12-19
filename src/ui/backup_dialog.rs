//! 「备份与迁移」弹窗：导出前输入口令并确认风险；恢复时先解密预览、再确认导入。
//! 口令草稿放在 egui 的临时状态里，换步骤、提交或关闭弹窗时立即清掉；这里不读写任何文件。

use super::{
    dialogs::{footer_row, title_row},
    theme::Fonts,
    tokens::{self as t, Palette},
    view::platform_label,
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::app::backup::{Outcome, Report, Session, Step};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, Stroke, TextEdit, Vec2,
    vec2,
};
use std::path::Path;

const MAX_WIDTH: f32 = 460.0;
/// 预览里本程序不认识的平台键的说明。
const UNSUPPORTED_ROW: &str = "当前版本的栖木不支持这个平台，恢复时会跳过。";

fn pass_id() -> Id {
    Id::unique("perch-backup-pass")
}
fn confirm_id() -> Id {
    Id::unique("perch-backup-confirm")
}
fn stage_id() -> Id {
    Id::unique("perch-backup-stage")
}
fn fresh_id() -> Id {
    Id::unique("perch-backup-fresh")
}

/// 导出口令的本地校验；长度规则与应用层一致，这里只为少一次往返。
#[derive(Debug, PartialEq, Eq)]
enum Check {
    Ok,
    TooShort,
    Mismatch,
}

fn check_export(pass: &str, confirm: &str) -> Check {
    if pass.chars().count() < crate::core::backup::MIN_CHARS {
        Check::TooShort
    } else if pass != confirm {
        Check::Mismatch
    } else {
        Check::Ok
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// 同一步骤、同一文件的帧共用草稿；其余情况一律从头输入。
fn stage_key(step: &Step) -> String {
    let (kind, path) = match step {
        Step::Export { path } => ("export", path),
        Step::Unlock { path } => ("unlock", path),
        Step::Preview { path, .. } => ("preview", path),
        Step::Report(report) => ("report", &report.path),
    };
    format!("{kind}:{}", path.display())
}

fn draft(ctx: &egui::Context, id: Id) -> String {
    ctx.data(|data| data.get_temp::<String>(id))
        .unwrap_or_default()
}

fn store(ctx: &egui::Context, id: Id, text: &str) {
    ctx.data_mut(|data| data.insert_temp(id, text.to_owned()));
}

/// 清掉口令草稿；提交、换步骤与关闭弹窗时都会调用，口令不在内存里多留一帧。
fn forget(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        data.remove_temp::<String>(pass_id());
        data.remove_temp::<String>(confirm_id());
        data.remove_temp::<String>(stage_id());
    });
}

/// 进入一个新步骤：丢掉旧草稿，并让该步骤把控件焦点放到约定的位置。
fn enter_stage(ctx: &egui::Context, key: &str) {
    let same = ctx.data(|data| data.get_temp::<String>(stage_id()).as_deref() == Some(key));
    if !same {
        forget(ctx);
        ctx.data_mut(|data| {
            data.insert_temp(stage_id(), key.to_owned());
            data.insert_temp(fresh_id(), true);
        });
    }
}

fn take_fresh(ctx: &egui::Context) -> bool {
    let fresh = ctx.data(|data| data.get_temp::<bool>(fresh_id()).unwrap_or(false));
    ctx.data_mut(|data| data.remove_temp::<bool>(fresh_id()));
    fresh
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Nothing,
    Close,
    Export(String),
    Unlock(String),
    Restore,
}

pub(super) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    session: &Session,
    events: &mut Vec<UiEvent>,
) {
    enter_stage(ctx, &stage_key(&session.step));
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
    let limit = window - frame.total_margin().sum() - Vec2::splat(2.0 * t::SPACE[3]);
    let response = egui::Modal::new(Id::unique("perch-backup-modal"))
        .backdrop_color(Color32::from_black_alpha(if p.surface.color32().r() < 80 {
            120
        } else {
            64
        }))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, MAX_WIDTH));
            ui.set_max_height(limit.y.max(1.0));
            content(ui, p, fonts, icon, session)
        });
    let action = if response.should_close() {
        Action::Close
    } else {
        response.inner
    };
    match action {
        Action::Nothing => {}
        Action::Restore => events.push(UiEvent::BackupRestore),
        Action::Export(text) => {
            forget(ctx);
            events.push(UiEvent::BackupExport(text));
        }
        Action::Unlock(text) => {
            forget(ctx);
            events.push(UiEvent::BackupUnlock(text));
        }
        Action::Close => {
            forget(ctx);
            events.push(UiEvent::BackupClose);
        }
    }
}

fn content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    session: &Session,
) -> Action {
    let mut close = false;
    title_row(ui, p, fonts, icon, &title(&session.step), &mut close);
    ui.add_space(t::SPACE[4]);
    let fresh = take_fresh(ui.ctx());
    let action = match &session.step {
        Step::Export { path } => export_step(ui, p, fonts, session, path, fresh),
        Step::Unlock { path } => unlock_step(ui, p, fonts, session, path, fresh),
        Step::Preview {
            created_at,
            app_version,
            rows,
            ..
        } => preview_step(ui, p, fonts, session, created_at, app_version, rows, fresh),
        Step::Report(report) => report_step(ui, p, fonts, report),
    };
    if close { Action::Close } else { action }
}

fn title(step: &Step) -> String {
    match step {
        Step::Export { .. } => "导出整库备份".to_owned(),
        Step::Unlock { .. } => "从备份恢复 · 输入口令".to_owned(),
        Step::Preview { .. } => "从备份恢复 · 确认".to_owned(),
        Step::Report(report) => {
            let text = match (report.exported, &report.failure) {
                (true, Some(_)) => "导出没有完成",
                (false, Some(_)) => "恢复没有完成",
                (true, None) => "导出完成",
                (false, None) => "恢复完成",
            };
            text.to_owned()
        }
    }
}

fn body(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add(
        egui::Label::new(widgets::rich(
            text,
            fonts.regular(t::BODY.size),
            p.text.color32(),
        ))
        .wrap(),
    );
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

fn problem(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add(
        egui::Label::new(widgets::rich(
            text,
            fonts.regular(t::BODY.size),
            p.danger.color32(),
        ))
        .wrap(),
    );
}

fn field_label(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.label(widgets::rich(
        text,
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
    ));
}

/// 一行“标题：文件名”；文件名过长时省略显示，悬停可看全名。
fn file_line(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, label: &str, name: &str) {
    ui.horizontal(|ui| {
        ui.label(widgets::rich(
            label,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ));
        let text = ui.add(
            egui::Label::new(widgets::rich(
                name,
                fonts.strong(t::BODY.size),
                p.text.color32(),
            ))
            .truncate(),
        );
        text.on_hover_text(name);
    });
}

/// 密码输入框：画法与其它模态的单行输入一致，内容以圆点显示，可访问名称固定为字段名。
fn secret_field(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    text: &mut String,
    hint: &str,
) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let response = TextEdit::singleline(text)
        .password(true)
        .font(fonts.regular(t::BODY.size))
        .text_color(p.text.color32())
        .desired_width(ui.available_width())
        .hint_text(hint)
        .frame(Frame::new().inner_margin(Margin::symmetric(10, 8)))
        .show(ui)
        .response
        .response;
    // `.password(true)` 让 egui 自己把可访问角色设为密码框并遮蔽内容，这里不再另设。
    let focused = response.has_focus();
    let rect = response.rect;
    ui.painter().set(
        background,
        egui::Shape::rect_filled(rect, t::RADIUS, p.surface.color32()),
    );
    ui.painter().rect_stroke(
        rect,
        t::RADIUS,
        Stroke::new(
            if focused { t::FOCUS_WIDTH } else { 1.0 },
            if focused {
                p.focus.color32()
            } else {
                p.outline.color32()
            },
        ),
        egui::StrokeKind::Inside,
    );
    response
}

fn pressed_enter(ui: &egui::Ui, response: &egui::Response) -> bool {
    response.has_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

fn busy_line(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, text: &str) {
    ui.add_space(t::SPACE[3]);
    caption(ui, p, fonts, text);
}

fn export_step(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    session: &Session,
    path: &Path,
    fresh: bool,
) -> Action {
    file_line(ui, p, fonts, "保存到", &file_name(path));
    ui.add_space(t::SPACE[3]);
    body(
        ui,
        p,
        fonts,
        "备份会把所有平台的登录凭据（含 Token）加密后写进这个文件。口令只由你保管：忘记后任何人都无法解开，栖木不会保存它。请使用足够长的口令，并把备份文件放在安全的位置。",
    );
    ui.add_space(t::SPACE[3]);
    field_label(ui, p, fonts, "备份口令");
    let ctx = ui.ctx().clone();
    let mut pass = draft(&ctx, pass_id());
    secret_field(ui, p, fonts, &mut pass, "至少 8 个字符");
    store(&ctx, pass_id(), &pass);
    ui.add_space(t::SPACE[2]);
    field_label(ui, p, fonts, "再输一次");
    let mut confirm = draft(&ctx, confirm_id());
    let second = secret_field(ui, p, fonts, &mut confirm, "重复一遍口令");
    store(&ctx, confirm_id(), &confirm);

    let check = check_export(&pass, &confirm);
    if let Some(error) = &session.error {
        ui.add_space(t::SPACE[2]);
        problem(ui, p, fonts, error);
    } else if !pass.is_empty() || !confirm.is_empty() {
        ui.add_space(t::SPACE[2]);
        caption(
            ui,
            p,
            fonts,
            match check {
                Check::TooShort => "口令至少需要 8 个字符。",
                Check::Mismatch => "两次输入的口令不一致。",
                Check::Ok => "两次输入一致。",
            },
        );
    }
    if session.busy {
        busy_line(ui, p, fonts, "正在导出…");
    }
    ui.add_space(t::SPACE[4]);
    let mut action = Action::Nothing;
    footer_row(ui, |ui| {
        let ok = widgets::button(
            ui,
            p,
            fonts,
            "导出",
            BtnKind::Primary,
            check == Check::Ok && !session.busy,
        );
        if widgets::activated(ui, &ok) {
            action = Action::Export(pass.clone());
        }
        // 这一步写出含明文凭据的文件：默认焦点放在「取消」上。
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if fresh {
            cancel.request_focus();
        }
        if widgets::activated(ui, &cancel) {
            action = Action::Close;
        }
    });
    // 在第二个输入框里按回车等同点「导出」，前提是两次输入都已有效。
    if action == Action::Nothing
        && check == Check::Ok
        && !session.busy
        && pressed_enter(ui, &second)
    {
        action = Action::Export(pass);
    }
    action
}

fn unlock_step(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    session: &Session,
    path: &Path,
    fresh: bool,
) -> Action {
    file_line(ui, p, fonts, "备份文件", &file_name(path));
    ui.add_space(t::SPACE[3]);
    body(
        ui,
        p,
        fonts,
        "输入这份备份的口令以查看内容。这一步只在本机解密并统计账号数量，不会写入任何账号。",
    );
    ui.add_space(t::SPACE[3]);
    field_label(ui, p, fonts, "备份口令");
    let ctx = ui.ctx().clone();
    let mut pass = draft(&ctx, pass_id());
    let field = secret_field(ui, p, fonts, &mut pass, "备份时设置的口令");
    store(&ctx, pass_id(), &pass);
    if fresh {
        field.request_focus();
    }
    if let Some(error) = &session.error {
        ui.add_space(t::SPACE[2]);
        problem(ui, p, fonts, error);
    }
    if session.busy {
        busy_line(ui, p, fonts, "正在解密…");
    }
    ui.add_space(t::SPACE[4]);
    let ready = !pass.is_empty() && !session.busy;
    let mut action = Action::Nothing;
    footer_row(ui, |ui| {
        let ok = widgets::button(ui, p, fonts, "解密预览", BtnKind::Primary, ready);
        if widgets::activated(ui, &ok) {
            action = Action::Unlock(pass.clone());
        }
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if widgets::activated(ui, &cancel) {
            action = Action::Close;
        }
    });
    if action == Action::Nothing && ready && pressed_enter(ui, &field) {
        action = Action::Unlock(pass);
    }
    action
}

/// 预览与结果共用的一行：左边是平台名，右边是数量或结论；失败原因另起一行完整显示。
fn row_line(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    name: &str,
    tail: &str,
    detail: Option<&str>,
) {
    let color = if detail.is_some() {
        p.danger.color32()
    } else {
        p.text.color32()
    };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 22.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(widgets::rich(tail, fonts.regular(t::CAPTION.size), color))
                    .truncate(),
            );
            ui.add(
                egui::Label::new(widgets::rich(
                    name,
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .truncate(),
            );
        },
    );
    if let Some(detail) = detail {
        ui.add(
            egui::Label::new(widgets::rich(
                detail,
                fonts.regular(t::CAPTION.size),
                p.danger.color32(),
            ))
            .wrap(),
        )
        .on_hover_text(detail);
    }
}

fn row_name(row: &crate::app::backup::Row) -> String {
    row.platform
        .map(platform_label)
        .unwrap_or_else(|| row.key.clone())
}

#[allow(clippy::too_many_arguments)]
fn preview_step(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    session: &Session,
    created_at: &str,
    app_version: &str,
    rows: &[crate::app::backup::Row],
    fresh: bool,
) -> Action {
    caption(
        ui,
        p,
        fonts,
        &format!("备份时间 {created_at} · 由栖木 {app_version} 导出"),
    );
    ui.add_space(t::SPACE[2]);
    for row in rows {
        let tail = match &row.outcome {
            Outcome::Pending(Some(count)) => format!("{count} 个账号"),
            _ => "账号数未知".to_owned(),
        };
        let unknown = (row.platform.is_none()).then_some(UNSUPPORTED_ROW);
        row_line(ui, p, fonts, &row_name(row), &tail, unknown);
    }
    ui.add_space(t::SPACE[3]);
    body(
        ui,
        p,
        fonts,
        "恢复只会新增或合并账号，不会删除或覆盖本机已有的账号。部分平台的登录凭据与设备或系统账户绑定，换到新电脑后可能需要在对应客户端重新登录。",
    );
    if session.busy {
        busy_line(ui, p, fonts, "正在恢复…");
    }
    ui.add_space(t::SPACE[4]);
    let mut action = Action::Nothing;
    footer_row(ui, |ui| {
        let ok = widgets::button(ui, p, fonts, "恢复", BtnKind::Primary, !session.busy);
        if widgets::activated(ui, &ok) {
            action = Action::Restore;
        }
        // 写入账号的确认：默认焦点放在「取消」上。
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if fresh {
            cancel.request_focus();
        }
        if widgets::activated(ui, &cancel) {
            action = Action::Close;
        }
    });
    action
}

fn report_step(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, report: &Report) -> Action {
    if let Some(failure) = &report.failure {
        problem(ui, p, fonts, failure);
    } else {
        if report.exported {
            file_line(ui, p, fonts, "已加密保存", &file_name(&report.path));
        } else {
            caption(ui, p, fonts, "已按平台导入；成功的平台会自动刷新账号列表。");
        }
        ui.add_space(t::SPACE[2]);
        for row in &report.rows {
            let (tail, detail) = match &row.outcome {
                Outcome::Done(count) => (format!("{count} 个账号"), None),
                Outcome::Failed(message) => ("未完成".to_owned(), Some(message.as_str())),
                Outcome::Pending(_) => (String::new(), None),
            };
            row_line(ui, p, fonts, &row_name(row), &tail, detail);
        }
        ui.add_space(t::SPACE[2]);
        if report.orders > 0 {
            caption(
                ui,
                p,
                fonts,
                &format!("已恢复 {} 个平台的账号排列。", report.orders),
            );
        }
        if report.exported {
            caption(
                ui,
                p,
                fonts,
                "换机时：在新电脑上安装栖木，在设置的「备份与迁移」里选择这份文件并输入同一口令。",
            );
        }
    }
    ui.add_space(t::SPACE[4]);
    let mut action = Action::Nothing;
    footer_row(ui, |ui| {
        let button = widgets::button(ui, p, fonts, "关闭", BtnKind::Secondary, true);
        if widgets::activated(ui, &button) {
            action = Action::Close;
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(step: Step) -> Session {
        Session {
            step,
            busy: false,
            error: None,
        }
    }

    fn report(exported: bool, failure: Option<&str>) -> Report {
        Report {
            path: Path::new("fixture/dir/backup.cadt-backup").to_path_buf(),
            exported,
            rows: Vec::new(),
            orders: 0,
            failure: failure.map(str::to_owned),
        }
    }

    #[test]
    fn export_requires_long_matching_passphrase() {
        assert_eq!(check_export("", ""), Check::TooShort);
        assert_eq!(check_export("1234567", "1234567"), Check::TooShort);
        assert_eq!(check_export("abcdefgh", "abcdefg"), Check::Mismatch);
        assert_eq!(check_export("abcdefgh", "abcdefgh"), Check::Ok);
        assert_eq!(
            check_export("口令口令口令口令", "口令口令口令口令"),
            Check::Ok
        );
    }

    #[test]
    fn titles_and_stage_keys_distinguish_steps() {
        let export = session(Step::Export {
            path: Path::new("a.bak").to_path_buf(),
        });
        assert_eq!(title(&export.step), "导出整库备份");
        assert_ne!(
            stage_key(&export.step),
            stage_key(&Step::Unlock {
                path: Path::new("a.bak").to_path_buf(),
            })
        );
        assert_eq!(title(&Step::Report(report(true, None))), "导出完成");
        assert_eq!(
            title(&Step::Report(report(false, Some("x")))),
            "恢复没有完成"
        );
        assert_eq!(
            file_name(Path::new("C:/tmp/整库.cadt-backup")),
            "整库.cadt-backup"
        );
    }

    #[test]
    fn every_step_renders_without_events_and_escape_closes() {
        let ctx = egui::Context::default();
        let fonts = Fonts {
            has_cjk: false,
            has_bold: false,
        };
        let p = &t::LIGHT;
        let id = crate::core::model::PlatformId::new(
            crate::core::model::PlatformKind::Codex,
            crate::core::model::Edition::International,
        );
        let rows = vec![
            crate::app::backup::Row {
                platform: Some(id),
                key: "codex-intl".to_owned(),
                outcome: Outcome::Pending(Some(3)),
            },
            crate::app::backup::Row {
                platform: None,
                key: "ghost-cn".to_owned(),
                outcome: Outcome::Pending(None),
            },
        ];
        let mut done = report(false, None);
        done.rows = vec![crate::app::backup::Row {
            platform: Some(id),
            key: "codex-intl".to_owned(),
            outcome: Outcome::Failed("没有找到客户端".to_owned()),
        }];
        done.orders = 2;
        let mut failed_export = session(Step::Report(report(true, Some("磁盘已满"))));
        failed_export.busy = true;
        let steps = [
            Step::Export {
                path: Path::new("out.cadt-backup").to_path_buf(),
            },
            Step::Unlock {
                path: Path::new("in.cadt-backup").to_path_buf(),
            },
            Step::Preview {
                path: Path::new("in.cadt-backup").to_path_buf(),
                created_at: "2026-12-19 10:00".to_owned(),
                app_version: "0.1.0".to_owned(),
                doc: Box::new(crate::app::backup::Document::empty()),
                rows: rows.clone(),
            },
            Step::Report(report(true, None)),
            Step::Report(done),
            failed_export.step,
        ];
        for step in steps {
            let view = session(step);
            let mut events = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                show(&ctx, p, fonts, None, &view, &mut events);
            });
            output.textures_delta.clear();
            assert!(
                matches!(events.as_slice(), [] | [UiEvent::BackupClose]),
                "空输入只可能产生关闭事件"
            );
        }
        let mut events = Vec::new();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            show(
                &ctx,
                p,
                fonts,
                None,
                &session(Step::Export {
                    path: Path::new("out.cadt-backup").to_path_buf(),
                }),
                &mut events,
            );
        });
        output.textures_delta.clear();
        assert!(matches!(events.as_slice(), [UiEvent::BackupClose]));
    }
}
