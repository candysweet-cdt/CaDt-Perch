//! 模态对话框：二次确认与重命名。使用 egui 内置 Modal 阻断下层输入并居中显示。

use super::{
    actions::Confirmation,
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::{Modal, UiEvent},
};
use crate::core::model::PlatformId;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, Role, Sense, Stroke,
    StrokeKind, TextEdit, WidgetInfo, pos2, vec2,
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    modal: &mut Option<Modal>,
    oauth: Option<&(PlatformId, crate::app::minimax::OAuthView)>,
    generic_oauth: Option<&(PlatformId, crate::app::types::OAuthView)>,
    reset_cards: Option<&(PlatformId, crate::app::types::ResetCardsView)>,
    history: Option<&(PlatformId, &crate::app::history::Session)>,
    backup: Option<&crate::app::backup::Session>,
    oauth_input: &mut String,
    events: &mut Vec<UiEvent>,
) {
    if modal.is_none()
        && let Some(session) = backup
    {
        super::backup_dialog::show(ctx, p, fonts, icon, session, events);
        return;
    }
    if modal.is_none()
        && let Some((_, view)) = history
    {
        super::history_dialog::show(ctx, p, fonts, icon, view, events);
        return;
    }
    if modal.is_none()
        && let Some((platform, view)) = generic_oauth
    {
        generic_oauth_modal(ctx, p, fonts, icon, platform, view, oauth_input, events);
        return;
    }
    if modal.is_none()
        && let Some((platform, view)) = reset_cards
    {
        reset_cards_modal(ctx, p, fonts, icon, platform, view, events);
        return;
    }
    if modal.is_none()
        && let Some((platform, view)) = oauth
    {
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
        let limit = window - frame.total_margin().sum() - egui::Vec2::splat(2.0 * t::SPACE[3]);
        let mut cancel = false;
        let response = egui::Modal::new(Id::unique("perch-oauth-modal"))
            .backdrop_color(Color32::from_black_alpha(if p.surface.color32().r() < 80 {
                120
            } else {
                64
            }))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(limit.x.clamp(1.0, 372.0));
                let mut close = false;
                title_row(ui, p, fonts, icon, "添加 MiniMax 账号", &mut close);
                ui.add_space(t::SPACE[4]);
                if let Some(code) = &view.user_code {
                    ui.add(
                        egui::Label::new(widgets::rich(
                            "在浏览器打开的官方授权页中输入下面的验证码，并完成本人登录授权：",
                            fonts.regular(t::BODY.size),
                            p.text.color32(),
                        ))
                        .wrap(),
                    );
                    ui.add_space(t::SPACE[3]);
                    ui.horizontal(|ui| {
                        ui.add_space(t::SPACE[4]);
                        ui.label(widgets::rich(
                            code,
                            fonts.strong(t::HEADING.size),
                            p.accent.color32(),
                        ));
                    });
                    ui.add_space(t::SPACE[3]);
                    let remaining = view
                        .expires_at
                        .map(|at| at.saturating_duration_since(std::time::Instant::now()).as_secs())
                        .unwrap_or(0);
                    ui.add(
                        egui::Label::new(widgets::rich(
                            format!(
                                "验证码约 {} 分 {} 秒后过期。授权完成后会自动出现在桌面账号列表；不会切换当前登录。",
                                remaining / 60,
                                remaining % 60
                            ),
                            fonts.regular(t::CAPTION.size),
                            p.secondary.color32(),
                        ))
                        .wrap(),
                    );
                } else {
                    ui.add(
                        egui::Label::new(widgets::rich(
                            "正在向 MiniMax 官方账户站申请登录码…",
                            fonts.regular(t::BODY.size),
                            p.text.color32(),
                        ))
                        .wrap(),
                    );
                }
                ui.add_space(t::SPACE[4]);
                footer_row(ui, |ui| {
                    let cancel_button = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
                    if widgets::activated(ui, &cancel_button) {
                        cancel = true;
                    }
                    if let Some(code) = &view.user_code {
                        let copy = widgets::button(ui, p, fonts, "复制验证码", BtnKind::Secondary, true);
                        if widgets::activated(ui, &copy) {
                            ui.ctx().copy_text(code.clone());
                        }
                    }
                    if view.url.is_some() {
                        let open = widgets::button(ui, p, fonts, "打开授权页", BtnKind::Primary, true);
                        if widgets::activated(ui, &open) {
                            events.push(UiEvent::MiniMaxOAuthOpen(*platform));
                        }
                    }
                });
                close
            });
        if cancel || response.should_close() || response.inner {
            events.push(UiEvent::MiniMaxOAuthCancel(*platform));
        }
        return;
    }
    let Some(current) = modal.as_mut() else {
        return;
    };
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
    // 居中并不会自动缩小超宽的 Modal。预留窗边和边框，不能只限正文宽度。
    let limit = window - frame.total_margin().sum() - egui::Vec2::splat(2.0 * t::SPACE[3]);
    let response = egui::Modal::new(Id::unique("perch-modal"))
        .backdrop_color(Color32::from_black_alpha(if p.surface.color32().r() < 80 {
            120
        } else {
            64
        }))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, 372.0));
            match current {
                Modal::Confirm { conf, focus } => {
                    ui.set_max_height(limit.y.max(1.0));
                    confirm_content(ui, p, fonts, icon, conf, focus, events)
                }
                Modal::Rename {
                    target,
                    text,
                    focus,
                } => rename_content(ui, p, fonts, icon, target, text, focus, events),
                Modal::ClaimPlan {
                    platform,
                    account_id,
                    account_label,
                    offers,
                    focus,
                } => claim_plan_content(
                    ui,
                    p,
                    fonts,
                    icon,
                    *platform,
                    account_id,
                    account_label,
                    offers,
                    focus,
                    events,
                ),
                Modal::ApiAccount {
                    platform,
                    label,
                    base_url,
                    api_key,
                    model,
                    focus,
                } => api_account_content(
                    ui, p, fonts, icon, *platform, label, base_url, api_key, model, focus, events,
                ),
            }
        });
    if response.should_close() || response.inner {
        *modal = None;
    }
}

fn floating_frame(p: &Palette, padding: f32) -> Frame {
    Frame::new()
        .fill(p.surface.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(padding as i8))
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(70),
        })
}

fn backdrop(p: &Palette) -> Color32 {
    Color32::from_black_alpha(if p.surface.color32().r() < 80 {
        120
    } else {
        64
    })
}

fn modal_padding(window: egui::Vec2) -> f32 {
    if window.x < 460.0 || window.y < 400.0 {
        t::SPACE[4]
    } else {
        t::SPACE[5]
    }
}

#[allow(clippy::too_many_arguments)]
fn generic_oauth_modal(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    platform: &PlatformId,
    view: &crate::app::types::OAuthView,
    oauth_input: &mut String,
    events: &mut Vec<UiEvent>,
) {
    let window = ctx.content_rect().size();
    let frame = floating_frame(p, modal_padding(window));
    let limit = window - frame.total_margin().sum() - egui::Vec2::splat(2.0 * t::SPACE[3]);
    let platform_id = *platform;
    let response = egui::Modal::new(Id::unique("perch-oauth-generic-modal"))
        .backdrop_color(backdrop(p))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, 384.0));
            ui.set_max_height(limit.y.max(1.0));
            let mut close = false;
            let mut cancel = false;
            let mut submit = false;
            let mut open = false;
            title_row(
                ui,
                p,
                fonts,
                icon,
                &format!("添加 {} 账号", platform_id.label()),
                &mut close,
            );
            ui.add_space(t::SPACE[4]);
            ui.add(
                egui::Label::new(widgets::rich(
                    "在浏览器打开的官方授权页完成登录，然后把页面显示的授权码或完整回调地址粘贴到下面。账号保存后不会切换当前登录。",
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .wrap(),
            );
            if let Some(url) = &view.url {
                ui.add_space(t::SPACE[2]);
                if oauth_link_block(ui, p, fonts, url) {
                    ui.ctx().copy_text(url.clone());
                }
            }
            if let Some(error) = &view.error {
                ui.add_space(t::SPACE[2]);
                ui.add(
                    egui::Label::new(widgets::rich(
                        error.as_str(),
                        fonts.regular(t::CAPTION.size),
                        p.warning.color32(),
                    ))
                    .wrap(),
                );
            }
            ui.add_space(t::SPACE[3]);
            let edit = paste_field(ui, p, fonts, oauth_input, Some("授权码或回调地址"));
            let busy_text = if view.busy {
                if view.url.is_some() {
                    "正在完成授权…"
                } else {
                    "正在准备授权页…"
                }
            } else if view.url.is_none() {
                "正在向官方服务申请授权…"
            } else {
                ""
            };
            if !busy_text.is_empty() {
                ui.add_space(t::SPACE[2]);
                ui.label(widgets::rich(
                    busy_text,
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            }
            let enabled = view.url.is_some() && !view.busy && !oauth_input.trim().is_empty();
            if edit.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && enabled {
                submit = true;
            }
            ui.add_space(18.0);
            footer_row(ui, |ui| {
                let submit_button =
                    widgets::button(ui, p, fonts, "完成授权", BtnKind::Primary, enabled);
                if widgets::activated(ui, &submit_button) {
                    submit = true;
                }
                let cancel_button =
                    widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
                if widgets::activated(ui, &cancel_button) {
                    cancel = true;
                }
                let open_button = widgets::button(
                    ui,
                    p,
                    fonts,
                    "打开授权页",
                    BtnKind::Secondary,
                    view.url.is_some() && !view.busy,
                );
                if widgets::activated(ui, &open_button) {
                    open = true;
                }
            });
            if close {
                cancel = true;
            }
            (cancel, open, submit)
        });
    let (cancel, open, submit) = response.inner;
    if cancel || response.should_close() {
        events.push(UiEvent::OAuthCancel(platform_id));
    } else if open {
        events.push(UiEvent::OAuthOpen(platform_id));
    } else if submit {
        events.push(UiEvent::OAuthSubmit(
            platform_id,
            oauth_input.trim().to_string(),
        ));
    }
}

fn reset_cards_modal(
    ctx: &egui::Context,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    platform: &PlatformId,
    view: &crate::app::types::ResetCardsView,
    events: &mut Vec<UiEvent>,
) {
    let window = ctx.content_rect().size();
    let frame = floating_frame(p, modal_padding(window));
    let limit = window - frame.total_margin().sum() - egui::Vec2::splat(2.0 * t::SPACE[3]);
    let platform_id = *platform;
    let response = egui::Modal::new(Id::unique("perch-reset-cards-modal"))
        .backdrop_color(backdrop(p))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(limit.x.clamp(1.0, 400.0));
            ui.set_max_height(limit.y.max(1.0));
            let mut close = false;
            title_row(ui, p, fonts, icon, "使用重置卡", &mut close);
            ui.add_space(t::SPACE[4]);
            ui.add(
                egui::Label::new(widgets::rich(
                    "选择一张可用重置卡重置当前账号的额度窗口。提交前会重新核对卡片状态；提交后无法撤销。",
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ))
                .wrap(),
            );
            ui.add_space(t::SPACE[3]);
            if view.loading {
                ui.label(widgets::rich(
                    "正在读取可用重置卡…",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            }
            if let Some(error) = &view.error {
                ui.add(
                    egui::Label::new(widgets::rich(
                        error.as_str(),
                        fonts.regular(t::CAPTION.size),
                        p.warning.color32(),
                    ))
                    .wrap(),
                );
            }
            if !view.loading && view.cards.is_empty() && view.error.is_none() {
                ui.label(widgets::rich(
                    "这个账号当前没有可用的重置卡。",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            }
            if !view.cards.is_empty() {
                egui::ScrollArea::vertical()
                    .max_height((limit.y - 190.0).clamp(80.0, 220.0))
                    .show(ui, |ui| {
                        for (index, card) in view.cards.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(widgets::rich(
                                    format!("重置卡 {}", index + 1),
                                    fonts.regular(t::BODY.size),
                                    p.text.color32(),
                                ));
                                let detail = match (card.available, card.expires_at) {
                                    (false, _) => "不可用".to_owned(),
                                    (true, Some(at)) => return_format(at),
                                    (true, None) => "可用 · 到期时间未知".to_owned(),
                                };
                                ui.label(widgets::rich(
                                    detail,
                                    fonts.regular(t::CAPTION.size),
                                    p.secondary.color32(),
                                ));
                                let row_height = ui.spacing().interact_size.y;
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width(), row_height),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        let use_button = widgets::button(
                                            ui,
                                            p,
                                            fonts,
                                            "使用",
                                            BtnKind::Secondary,
                                            card.available && !view.loading,
                                        );
                                        if widgets::activated(ui, &use_button)
                                            && let Some(account_id) = &view.account_id
                                        {
                                            events.push(UiEvent::UseResetCredit(
                                                platform_id,
                                                account_id.clone(),
                                                card.id.clone(),
                                            ));
                                        }
                                    },
                                );
                            });
                        }
                    });
            }
            ui.add_space(18.0);
            footer_row(ui, |ui| {
                let close_button = widgets::button(ui, p, fonts, "关闭", BtnKind::Secondary, true);
                if widgets::activated(ui, &close_button) {
                    close = true;
                }
            });
            close
        });
    if response.inner || response.should_close() {
        events.push(UiEvent::CloseResetCards(platform_id));
    }
}

fn return_format(at: std::time::SystemTime) -> String {
    format!("可用 · 有效期至 {}", super::view::when(at))
}

/// 底部操作栏固定为一行按钮高度；避免在设定最大高度的模态里用 `with_layout`
/// 把按钮按剩余高度垂直居中，进而把整个弹层撑满窗口并留下大片空白。
pub(super) fn footer_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    let height = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        vec2(width, height),
        Layout::right_to_left(Align::Center),
        add,
    );
}

/// 单行输入框：去掉 egui 自带框线，只画一条与色板一致的描边（避免双层边框）。
fn input_field(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    text: &mut String,
    hint: Option<&str>,
    password: bool,
    width: f32,
) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let mut edit = TextEdit::singleline(text)
        .font(fonts.regular(t::BODY.size))
        .text_color(p.text.color32())
        .desired_width(width)
        .frame(Frame::new().inner_margin(Margin::symmetric(10, 8)));
    if let Some(hint) = hint {
        edit = edit.hint_text(hint);
    }
    if password {
        edit = edit.password(true);
    }
    let out = edit.show(ui);
    let response = out.response.response;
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
        StrokeKind::Inside,
    );
    response
}

/// 单行输入框 + 右侧「粘贴」按钮：给不方便按 Ctrl+V 的场景一个可点击入口。
/// 输入框占满剩余宽度；粘贴成功（剪贴板有非空文本）后焦点回到输入框，可直接按 Enter 提交。
fn paste_field(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    text: &mut String,
    hint: Option<&str>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let reserve = widgets::button_size(ui, fonts, "粘贴", BtnKind::Secondary).x
            + ui.spacing().item_spacing.x;
        let width = (ui.available_width() - reserve).max(80.0);
        let edit = input_field(ui, p, fonts, text, hint, false, width);
        let paste = widgets::button(ui, p, fonts, "粘贴", BtnKind::Secondary, true);
        if widgets::activated(ui, &paste) && fill_pasted(text, crate::core::clipboard::text()) {
            edit.request_focus();
        }
        edit
    })
    .inner
}

/// 把剪贴板文本填进输入框：去掉首尾空白；剪贴板为空或只有空白时不覆盖已输入的内容。
fn fill_pasted(target: &mut String, clipboard: Option<String>) -> bool {
    let Some(text) = clipboard.as_deref().map(str::trim) else {
        return false;
    };
    if text.is_empty() {
        return false;
    }
    *target = text.to_owned();
    true
}

/// 授权链接只占一行：省略显示、悬停可看全文，并提供不依赖弹层宽度的复制入口。
fn oauth_link_block(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, url: &str) -> bool {
    let mut copy = false;
    Frame::new()
        .fill(p.canvas.color32())
        .stroke(Stroke::new(1.0, p.divider.color32()))
        .corner_radius(CornerRadius::same(t::RADIUS))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if inline_action(ui, p, fonts, "复制链接") {
                        copy = true;
                    }
                    let label = ui.add(
                        egui::Label::new(widgets::rich(
                            url,
                            fonts.regular(t::CAPTION.size),
                            p.secondary.color32(),
                        ))
                        .truncate(),
                    );
                    label.on_hover_text(url);
                },
            );
        });
    copy
}

fn inline_action(ui: &mut egui::Ui, p: &Palette, fonts: Fonts, label: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        fonts.regular(t::CAPTION.size),
        p.accent.color32(),
    );
    let size = vec2(galley.size().x + 16.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if ui.is_rect_visible(rect) {
        let pressed = response.is_pointer_button_down_on();
        if pressed {
            ui.painter()
                .rect_filled(rect, t::RADIUS, p.selected.color32());
        } else if response.hovered() {
            ui.painter().rect_filled(rect, t::RADIUS, p.hover.color32());
        }
        ui.painter().galley(
            pos2(
                rect.center().x - galley.size().x / 2.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            p.accent.color32(),
        );
        if widgets::focus_ring(&response) {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                StrokeKind::Inside,
            );
        }
    }
    widgets::activated(ui, &response)
}

#[allow(clippy::too_many_arguments)]
fn api_account_content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    platform: PlatformId,
    label: &mut String,
    base_url: &mut String,
    api_key: &mut String,
    model: &mut String,
    focus: &mut bool,
    events: &mut Vec<UiEvent>,
) -> bool {
    let mut close = false;
    title_row(ui, p, fonts, icon, "添加 API Key 账户", &mut close);
    ui.add_space(t::SPACE[4]);
    ui.add(
        egui::Label::new(widgets::rich(
            "保存前会验证 Base URL 的 /v1/models 是否可达；API Key 只保存在本机 DPAPI 加密快照中。",
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        ))
        .wrap(),
    );
    ui.add_space(t::SPACE[3]);
    let label_focus = labelled_field(ui, p, fonts, "别名（可选）", label, false, focus);
    ui.add_space(t::SPACE[2]);
    let base_focus = labelled_field(ui, p, fonts, "Base URL", base_url, false, focus);
    ui.add_space(t::SPACE[2]);
    let key_focus = labelled_field(ui, p, fonts, "API Key", api_key, true, focus);
    ui.add_space(t::SPACE[2]);
    let model_focus = labelled_field(ui, p, fonts, "模型（可选）", model, false, focus);
    let enabled = !base_url.trim().is_empty() && !api_key.trim().is_empty();
    let mut accept = false;
    if ui.input(|i| i.key_pressed(Key::Enter))
        && (label_focus || base_focus || key_focus || model_focus)
        && enabled
    {
        accept = true;
    }
    ui.add_space(18.0);
    footer_row(ui, |ui| {
        let ok = widgets::button(ui, p, fonts, "验证并保存", BtnKind::Primary, enabled);
        if widgets::activated(ui, &ok) {
            accept = true;
        }
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if widgets::activated(ui, &cancel) {
            close = true;
        }
    });
    if accept && !close {
        events.push(UiEvent::ApiAccountSubmit(
            platform,
            label.trim().to_owned(),
            base_url.trim().to_owned(),
            api_key.trim().to_owned(),
            model.trim().to_owned(),
        ));
        close = true;
    }
    close
}

fn labelled_field(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    title: &str,
    text: &mut String,
    password: bool,
    focus: &mut bool,
) -> bool {
    ui.label(widgets::rich(
        title,
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
    ));
    ui.add_space(4.0);
    let response = input_field(ui, p, fonts, text, None, password, f32::INFINITY);
    let focused = response.has_focus();
    if *focus {
        response.request_focus();
        *focus = false;
    }
    focused
}

pub(super) fn title_row(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    title: &str,
    close: &mut bool,
) {
    ui.horizontal(|ui| {
        if icon.is_some() {
            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            widgets::mascot(ui, icon, rect, p);
        }
        ui.label(widgets::rich(
            title,
            fonts.strong(t::HEADING.size),
            p.text.color32(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "关闭"));
            if resp.hovered() {
                ui.painter().rect_filled(rect, 4.0, p.hover.color32());
            }
            widgets::close_glyph(ui, rect.center(), p.secondary.color32());
            if widgets::activated(ui, &resp) {
                *close = true;
            }
        });
    });
}

fn confirm_content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    conf: &Confirmation,
    focus_cancel: &mut bool,
    events: &mut Vec<UiEvent>,
) -> bool {
    let mut close = false;
    let mut accept = false;
    title_row(ui, p, fonts, icon, &conf.title, &mut close);
    ui.add_space(t::SPACE[4]);
    // 账号别名和说明可能跨行。只滚动正文，始终保留关闭和操作按钮。
    let footer = t::SPACE[4] + ui.spacing().item_spacing.y + ui.spacing().interact_size.y;
    let body_height = (ui.available_height() - footer).max(1.0);
    ui.horizontal_top(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        widgets::warning_sign(ui, icon_rect.center(), p.warning.color32());
        ui.vertical(|ui| {
            let mut scroll = egui::ScrollArea::vertical()
                .max_height(body_height)
                .min_scrolled_height(1.0)
                .auto_shrink([false, true]);
            if *focus_cancel {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                ui.add(
                    egui::Label::new(widgets::rich(
                        &conf.body,
                        fonts.regular(t::BODY.size),
                        p.text.color32(),
                    ))
                    .wrap(),
                );
            });
        });
    });
    ui.add_space(t::SPACE[4]);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), ui.spacing().interact_size.y),
        Layout::right_to_left(Align::Center),
        |ui| {
            let ok = widgets::button(ui, p, fonts, "确定", BtnKind::Primary, true);
            if widgets::activated(ui, &ok) {
                accept = true;
            }
            let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
            if *focus_cancel {
                cancel.request_focus();
                *focus_cancel = false;
            }
            if widgets::activated(ui, &cancel) {
                close = true;
            }
        },
    );
    if accept && !close {
        events.push(UiEvent::Confirm(conf.clone()));
        close = true;
    }
    close
}

#[allow(clippy::too_many_arguments)]
fn claim_plan_content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    platform: PlatformId,
    account_id: &str,
    account_label: &str,
    offers: &[crate::core::model::ClaimOffer],
    focus: &mut bool,
    events: &mut Vec<UiEvent>,
) -> bool {
    let mut close = false;
    title_row(ui, p, fonts, icon, "选择可领套餐", &mut close);
    ui.add_space(t::SPACE[4]);
    ui.add(
        egui::Label::new(widgets::rich(
            format!("为「{account_label}」选择要领取的礼包；只提交所选的一项："),
            fonts.regular(t::BODY.size),
            p.text.color32(),
        ))
        .wrap(),
    );
    ui.add_space(t::SPACE[3]);
    egui::ScrollArea::vertical()
        .max_height(280.0)
        .show(ui, |ui| {
            for offer in offers {
                let line = super::view::offer_line(offer);
                let resp = widgets::button(ui, p, fonts, &line, BtnKind::Secondary, true);
                if *focus {
                    resp.request_focus();
                    *focus = false;
                }
                if widgets::activated(ui, &resp) {
                    events.push(UiEvent::ClaimChoose(
                        platform,
                        account_id.to_string(),
                        offer.plan_id.clone(),
                    ));
                    close = true;
                }
                ui.add_space(t::SPACE[2]);
            }
        });
    ui.add_space(t::SPACE[3]);
    footer_row(ui, |ui| {
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if widgets::activated(ui, &cancel) {
            close = true;
        }
    });
    close
}

#[allow(clippy::too_many_arguments)]
fn rename_content(
    ui: &mut egui::Ui,
    p: &Palette,
    fonts: Fonts,
    icon: Option<&egui::TextureId>,
    target: &super::actions::Target,
    text: &mut String,
    focus: &mut bool,
    events: &mut Vec<UiEvent>,
) -> bool {
    let mut close = false;
    let mut accept = false;
    title_row(ui, p, fonts, icon, "重命名", &mut close);
    ui.add_space(14.0);
    ui.label(widgets::rich(
        "输入新名称（1–80 个字符）",
        fonts.regular(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(8.0);
    let edit = TextEdit::singleline(text)
        .font(fonts.regular(t::BODY.size))
        .text_color(p.text.color32())
        .margin(Margin::symmetric(10, 8))
        .desired_width(f32::INFINITY)
        .show(ui);
    let field = edit.response.rect.expand2(vec2(1.0, 1.0));
    let focused = edit.response.has_focus();
    ui.painter().rect_stroke(
        field,
        t::RADIUS,
        Stroke::new(
            if focused { t::FOCUS_WIDTH } else { 1.0 },
            if focused {
                p.focus.color32()
            } else {
                p.outline.color32()
            },
        ),
        StrokeKind::Inside,
    );
    if *focus {
        edit.response.request_focus();
        *focus = false;
    }
    if edit.response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        accept = true;
    }
    ui.add_space(18.0);
    footer_row(ui, |ui| {
        let ok = widgets::button(ui, p, fonts, "保存", BtnKind::Primary, true);
        if widgets::activated(ui, &ok) {
            accept = true;
        }
        let cancel = widgets::button(ui, p, fonts, "取消", BtnKind::Secondary, true);
        if widgets::activated(ui, &cancel) {
            close = true;
        }
    });
    if accept && !close {
        events.push(UiEvent::RenameCommit(
            target.clone(),
            text.trim().to_string(),
        ));
        close = true;
    }
    close
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::model::{Edition, PlatformId, PlatformKind},
        ui::{
            actions::{Confirmation, Target},
            tokens::{self, Palette},
        },
    };

    fn input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(920.0, 600.0),
            )),
            ..Default::default()
        }
    }

    fn fonts() -> Fonts {
        Fonts {
            has_cjk: false,
            has_bold: false,
        }
    }

    #[test]
    fn long_confirm_fits_the_smallest_window_and_enter_cancels() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx, &tokens::LIGHT, false, fonts());
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(t::MIN_CLIENT.0, t::MIN_CLIENT.1));
        let mut raw = input();
        raw.screen_rect = Some(screen);
        let mut modal = Some(Modal::Confirm {
            conf: Confirmation {
                action: crate::ui::actions::ID_SWITCH,
                target: Target {
                    platform: PlatformId::new(PlatformKind::ZCode, Edition::China),
                    account: None,
                },
                unverified: false,
                title: "确认切换或启动".into(),
                body: "ZCode · 国内版\n\n".to_owned() + &"示例说明\n".repeat(30),
            },
            focus: true,
        });
        let mut events = Vec::new();
        let mut oauth_input = String::new();
        for _ in 0..4 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                show(
                    ui.ctx(),
                    &tokens::LIGHT,
                    fonts(),
                    None,
                    &mut modal,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &mut oauth_input,
                    &mut events,
                );
            });
            out.textures_delta.clear();
        }
        assert!(modal.is_some());
        let rect = ctx
            .memory(|m| m.area_rect(Id::unique("perch-modal")))
            .unwrap();
        assert!(screen.shrink(8.0).contains_rect(rect), "{rect:?}");
        raw.events.push(egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut out = ctx.run_ui(raw, |ui| {
            show(
                ui.ctx(),
                &tokens::LIGHT,
                fonts(),
                None,
                &mut modal,
                None,
                None,
                None,
                None,
                None,
                &mut oauth_input,
                &mut events,
            );
        });
        out.textures_delta.clear();
        assert!(events.is_empty());
        assert!(modal.is_none());
    }

    #[test]
    fn oauth_modal_is_compact_and_keeps_long_url_on_one_line() {
        fn text_rect(shape: &egui::Shape, prefix: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text.starts_with(prefix) => {
                    Some(text.visual_bounding_rect())
                }
                egui::Shape::Vec(parts) => parts.iter().find_map(|s| text_rect(s, prefix)),
                _ => None,
            }
        }
        let ctx = egui::Context::default();
        let p: Palette = tokens::LIGHT;
        crate::ui::theme::apply(&ctx, &p, false, fonts());
        let platform = PlatformId::new(PlatformKind::Codex, Edition::International);
        let url = format!(
            "https://auth.openai.com/oauth/authorize?{}",
            "x=1&".repeat(120)
        );
        let view = crate::app::types::OAuthView {
            request: 1,
            url: Some(url.clone()),
            busy: false,
            error: None,
        };
        for size in [vec2(920.0, 600.0), vec2(t::MIN_CLIENT.0, t::MIN_CLIENT.1)] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut raw = input();
            raw.screen_rect = Some(screen);
            let mut modal: Option<Modal> = None;
            let mut events = Vec::new();
            let mut oauth_input = String::new();
            let mut last = None;
            for _ in 0..3 {
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    show(
                        ui.ctx(),
                        &p,
                        fonts(),
                        None,
                        &mut modal,
                        None,
                        Some(&(platform, view.clone())),
                        None,
                        None,
                        None,
                        &mut oauth_input,
                        &mut events,
                    );
                });
                out.textures_delta.clear();
                last = Some(out);
            }
            let out = last.unwrap();
            let rect = ctx
                .memory(|m| m.area_rect(Id::unique("perch-oauth-generic-modal")))
                .expect("oauth modal rect");
            assert!(
                screen.shrink(8.0).contains_rect(rect),
                "{screen:?} -> {rect:?}"
            );
            assert!(rect.height() <= 330.0, "弹层被撑高：{screen:?} -> {rect:?}");
            let url_rect = out
                .shapes
                .iter()
                .find_map(|clipped| {
                    text_rect(&clipped.shape, "https://auth.openai.com/oauth/authorize?")
                })
                .expect("授权链接文本");
            assert!(
                url_rect.height() <= 20.0,
                "授权链接应限制为单行：{url_rect:?}"
            );
            let paste = out
                .shapes
                .iter()
                .find_map(|clipped| text_rect(&clipped.shape, "粘贴"))
                .expect("粘贴按钮");
            assert!(
                paste.center().y > url_rect.bottom(),
                "粘贴按钮应位于授权码输入框那一行：{paste:?}"
            );
        }
    }

    #[test]
    fn paste_only_replaces_text_with_non_blank_clipboard_content() {
        let mut target = String::from("已输入");
        assert!(!fill_pasted(&mut target, None));
        assert!(!fill_pasted(&mut target, Some("  \n ".into())));
        assert_eq!(target, "已输入");
        assert!(fill_pasted(&mut target, Some("  code=abc \r\n".into())));
        assert_eq!(target, "code=abc");
    }

    #[test]
    fn confirm_modal_renders_and_stays_open_without_input() {
        let ctx = egui::Context::default();
        let platform = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        let mut modal = Some(Modal::Confirm {
            conf: Confirmation {
                action: crate::ui::actions::ID_ADD,
                target: Target {
                    platform,
                    account: None,
                },
                unverified: false,
                title: "添加账号".into(),
                body: "合成说明：请先保存工作并退出客户端。".into(),
            },
            focus: true,
        });
        let mut events = Vec::new();
        let mut oauth_input = String::new();
        let p: Palette = tokens::LIGHT;
        for _ in 0..2 {
            let mut out = ctx.run_ui(input(), |ui| {
                show(
                    ui.ctx(),
                    &p,
                    fonts(),
                    None,
                    &mut modal,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &mut oauth_input,
                    &mut events,
                );
            });
            out.textures_delta.clear();
        }
        assert!(events.is_empty());
        assert!(modal.is_some());
    }

    #[test]
    fn primary_button_focus_ring_differs_from_its_fill() {
        // 主按钮底色是松针绿，焦点环若同色就看不见；渲染后必须能找到与底色不同的环。
        fn rings(shape: &egui::Shape, out: &mut Vec<(Color32, f32)>) {
            match shape {
                egui::Shape::Rect(r) => {
                    if r.stroke.width >= t::FOCUS_WIDTH {
                        out.push((r.stroke.color.to_opaque(), r.stroke.width));
                    }
                }
                egui::Shape::Vec(parts) => parts.iter().for_each(|s| rings(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let p: Palette = tokens::LIGHT;
        let mut raw = input();
        let mut found = None;
        for _ in 0..4 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let _ = widgets::button(ui, &p, fonts(), "确定", BtnKind::Primary, true);
            });
            out.textures_delta.clear();
            let mut all = Vec::new();
            for clipped in &out.shapes {
                rings(&clipped.shape, &mut all);
            }
            if let Some(ring) = all.iter().find(|(ink, _)| *ink != p.accent.color32()) {
                found = Some(*ring);
                break;
            }
            raw.events.push(egui::Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let (ink, _) = found.expect("主按钮获得键盘焦点后应绘制与底色不同的焦点环");
        assert_eq!(ink, p.on_accent.color32());
    }

    #[test]
    fn confirm_modal_focus_ring_only_follows_keyboard() {
        // 淡入动画会把焦点环染成半透明，只比较还原 alpha 后的 RGB。
        fn focus_ring(shape: &egui::Shape, inks: [Color32; 2]) -> bool {
            match shape {
                egui::Shape::Rect(r) => {
                    r.stroke.width >= t::FOCUS_WIDTH && inks.contains(&r.stroke.color.to_opaque())
                }
                egui::Shape::Vec(parts) => parts.iter().any(|s| focus_ring(s, inks)),
                _ => false,
            }
        }
        fn frame(ctx: &egui::Context, raw: &egui::RawInput, modal: &mut Option<Modal>) -> bool {
            let p: Palette = tokens::LIGHT;
            let mut events = Vec::new();
            let mut oauth_input = String::new();
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                show(
                    ui.ctx(),
                    &p,
                    fonts(),
                    None,
                    modal,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &mut oauth_input,
                    &mut events,
                );
            });
            out.textures_delta.clear();
            // 「取消」用 focus 环，「确定」是主按钮、用 on_accent 环，两者都算焦点环。
            let inks = [p.focus.color32(), p.on_accent.color32()];
            out.shapes
                .iter()
                .any(|clipped| focus_ring(&clipped.shape, inks))
        }
        let ctx = egui::Context::default();
        let mut modal = Some(Modal::Confirm {
            conf: Confirmation {
                action: crate::ui::actions::ID_ADD,
                target: Target {
                    platform: PlatformId::new(PlatformKind::ZCode, Edition::China),
                    account: None,
                },
                unverified: false,
                title: "关闭并添加账号".into(),
                body: "ZCode · 国内版\n\n将先请求关闭正在运行的 ZCode。".into(),
            },
            focus: true,
        });
        let mut raw = input();
        // 淡入动画会把描边染成半透明，推进时间到动画结束再比较颜色。
        let mut time = 0.0;
        let mut advance = |raw: &mut egui::RawInput| {
            time += 1.0;
            raw.time = Some(time);
        };
        // 默认焦点落在「取消」上，但弹层刚出现时不应套焦点环。
        for _ in 0..6 {
            advance(&mut raw);
            assert!(!frame(&ctx, &raw, &mut modal), "默认焦点不应绘制焦点环");
        }
        // 键盘 Tab 移动焦点后仍要能看见焦点环。
        let mut ring = false;
        for _ in 0..3 {
            advance(&mut raw);
            raw.events.push(egui::Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            ring |= frame(&ctx, &raw, &mut modal);
            raw.events.clear();
        }
        assert!(ring, "键盘移动焦点后应绘制焦点环");
    }

    #[test]
    fn rename_modal_renders_with_text_edit() {
        let ctx = egui::Context::default();
        let platform = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
        let mut modal = Some(Modal::Rename {
            target: Target {
                platform,
                account: None,
            },
            text: "设计组".into(),
            focus: true,
        });
        let mut events = Vec::new();
        let mut oauth_input = String::new();
        let p: Palette = tokens::DARK;
        for _ in 0..2 {
            let mut out = ctx.run_ui(input(), |ui| {
                show(
                    ui.ctx(),
                    &p,
                    fonts(),
                    None,
                    &mut modal,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &mut oauth_input,
                    &mut events,
                );
            });
            out.textures_delta.clear();
        }
        assert!(events.is_empty());
        assert!(modal.is_some());
    }

    #[test]
    fn claim_plan_modal_renders_options_and_escape_closes_without_claiming() {
        let ctx = egui::Context::default();
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let offer = crate::core::model::ClaimOffer {
            plan_id: "zcode-v3-start-plan-gb-1104".into(),
            name: "Global Build".into(),
            description: String::new(),
            priority: 9,
            grants: vec![crate::core::model::Grant {
                name: "GLM".into(),
                units: 300_000_000.0,
                period: "one_time".into(),
            }],
            starts_at: None,
            ends_at: None,
            effective_at: None,
            source: crate::core::model::ClaimSource::Marketing,
            campaign_id: Some("camp-1".into()),
        };
        let mut modal = Some(Modal::ClaimPlan {
            platform,
            account_id: "z-fixture".into(),
            account_label: "合成账号".into(),
            offers: vec![offer],
            focus: true,
        });
        let mut events = Vec::new();
        let mut oauth_input = String::new();
        let p: Palette = tokens::LIGHT;
        let mut raw = input();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(t::MIN_CLIENT.0, t::MIN_CLIENT.1),
        ));
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                show(
                    ui.ctx(),
                    &p,
                    fonts(),
                    None,
                    &mut modal,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &mut oauth_input,
                    &mut events,
                );
            });
            out.textures_delta.clear();
        }
        assert!(modal.is_some());
        assert!(events.is_empty());
        raw.events.push(egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut out = ctx.run_ui(raw, |ui| {
            show(
                ui.ctx(),
                &p,
                fonts(),
                None,
                &mut modal,
                None,
                None,
                None,
                None,
                None,
                &mut oauth_input,
                &mut events,
            );
        });
        out.textures_delta.clear();
        assert!(modal.is_none());
        assert!(events.is_empty());
    }
}
