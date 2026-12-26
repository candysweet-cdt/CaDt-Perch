//! API 反代页面：显示本机监听状态、Base URL / 本地 Key、端口与策略设置、运行统计。
//! 所有启停与设置变更都通过 UiEvent 交给应用层执行，不在渲染帧内做 I/O。

use super::{
    segmented,
    theme::Fonts,
    tokens::{self as t, Palette},
    widgets::{self, BtnKind},
    workbench::UiEvent,
};
use crate::app::types::ProxyView;
use eframe::egui::{self, Align, Layout, Margin, ScrollArea, TextEdit, Ui};

fn mask_key(key: &str) -> String {
    if key.chars().count() <= 10 {
        "••••••••".into()
    } else {
        let head: String = key.chars().take(6).collect();
        let tail: String = key
            .chars()
            .rev()
            .take(4)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        format!("{head}…{tail}")
    }
}

fn section(ui: &mut Ui, p: &Palette, fonts: Fonts, title: &str) {
    ui.add_space(t::SPACE[4]);
    ui.label(widgets::rich(
        title,
        fonts.strong(t::BODY.size),
        p.text.color32(),
    ));
    ui.add_space(t::SPACE[1]);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    view: &ProxyView,
    bindings: &crate::app::bindings::Snapshot,
    fresh_ask: bool,
    tunnel: &crate::app::tunnel::View,
    fresh_tunnel: bool,
    port_text: &mut String,
    port_synced: &mut bool,
    events: &mut Vec<UiEvent>,
) {
    if !*port_synced {
        *port_text = view.port.to_string();
        *port_synced = true;
    }
    ScrollArea::vertical()
        .id_salt("proxy-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "API 反代",
                    fonts.strong(t::HEADING.size),
                    p.text.color32(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, event, kind) = if view.running {
                        ("停止服务", UiEvent::ProxyStop, BtnKind::Secondary)
                    } else {
                        ("启动服务", UiEvent::ProxyStart, BtnKind::Primary)
                    };
                    let button = widgets::button(ui, p, fonts, label, kind, true);
                    if widgets::activated(ui, &button) {
                        events.push(event);
                    }
                });
            });
            ui.add(
                egui::Label::new(widgets::rich(
                    "只监听 127.0.0.1，由本机客户端使用应用内生成的 sk- Key；上游是账号库中的 Codex 桌面账号。不会把订阅令牌交给客户端，也不会对外网开放。",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ))
                .wrap(),
            );
            ui.add_space(t::SPACE[2]);
            let status = if view.running {
                format!("服务运行中 · http://127.0.0.1:{}/v1", view.port)
            } else {
                "服务未启动".to_string()
            };
            ui.label(widgets::rich(
                status,
                fonts.strong(t::BODY.size),
                if view.running {
                    p.accent.color32()
                } else {
                    p.secondary.color32()
                },
            ));
            if let Some(error) = &view.last_error {
                ui.add(
                    egui::Label::new(widgets::rich(
                        format!("最近错误：{error}"),
                        fonts.regular(t::CAPTION.size),
                        p.warning.color32(),
                    ))
                    .wrap(),
                );
            }

            section(ui, p, fonts, "连接信息");
            let base_url = format!("http://127.0.0.1:{}/v1", view.port);
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "Base URL",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                ui.label(widgets::rich(
                    base_url.as_str(),
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                let copy = widgets::button(ui, p, fonts, "复制", BtnKind::Secondary, view.running);
                if widgets::activated(ui, &copy) {
                    ui.ctx().copy_text(base_url.clone());
                }
            });
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "API Key",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                ui.label(widgets::rich(
                    mask_key(&view.api_key),
                    fonts.regular(t::BODY.size),
                    p.text.color32(),
                ));
                let copy = widgets::button(ui, p, fonts, "复制 Key", BtnKind::Secondary, true);
                if widgets::activated(ui, &copy) {
                    ui.ctx().copy_text(view.api_key.clone());
                }
                let renew = widgets::button(ui, p, fonts, "重新生成 Key", BtnKind::Secondary, true);
                if widgets::activated(ui, &renew) {
                    events.push(UiEvent::ProxyNewKey);
                }
            });
            ui.add(
                egui::Label::new(widgets::rich(
                    "OpenAI 兼容客户端填写上面的 Base URL 与 API Key；Anthropic Messages 客户端请求地址为同一主机的 /v1/messages，并带 anthropic-version: 2023-06-01。Codex CLI 的配置可在下方「客户端绑定」里一键指向本机反代；图片接口尚未包含。",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ))
                .wrap(),
            );

            section(ui, p, fonts, "服务设置");
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "监听端口",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                let edit = TextEdit::singleline(port_text)
                    .font(fonts.regular(t::BODY.size))
                    .text_color(p.text.color32())
                    .margin(Margin::symmetric(8, 6))
                    .desired_width(72.0)
                    .show(ui);
                let _ = edit;
                let apply = widgets::button(ui, p, fonts, "应用端口", BtnKind::Secondary, true);
                if widgets::activated(ui, &apply) {
                    match port_text.trim().parse::<u16>() {
                        Ok(port) => events.push(UiEvent::ProxySetPort(port)),
                        Err(_) => *port_text = "无效端口".into(),
                    }
                }
                ui.label(widgets::rich(
                    format!("当前：{}", view.port),
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            });
            ui.horizontal(|ui| {
                ui.label(widgets::rich(
                    "账号选择策略",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
                // 读屏名称带上设置项，单听“平均”不知道是在选什么。
                let options: Vec<_> = view
                    .strategies
                    .iter()
                    .map(|(_, label)| (*label, format!("账号选择策略：{label}")))
                    .collect();
                let picked = segmented::show(
                    ui,
                    p,
                    fonts,
                    "strategy",
                    &options,
                    view.strategy,
                    true,
                )
                .and_then(|index| view.strategies.get(index))
                .map(|(key, _)| *key);
                if let Some(key) = picked {
                    events.push(UiEvent::ProxySetStrategy(key));
                }
            });
            ui.add(
                egui::Label::new(widgets::rich(
                    "平均：按请求轮询账号；逐个：同一会话优先绑定同一账号（最多 512 条内存记录）；优先级：按账号列表从上到下的顺序（可在账号列表拖动调整）；按余量：额度剩余多的排前面。任何策略都会先跳过被上游限流、正在冷却的账号。设置修改后若服务正在运行会自动重启监听。",
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ))
                .wrap(),
            );

            super::proxy_pool_section::section(ui, p, fonts, view, events);

            super::proxy_bind_section::section(ui, p, fonts, bindings, fresh_ask, events);

            super::proxy_tunnel_section::section(ui, p, fonts, tunnel, fresh_tunnel, events);

            section(ui, p, fonts, "运行统计");
            ui.label(widgets::rich(
                format!(
                    "已转发请求 {} · 错误 {} · 在途 {}",
                    view.stats.requests, view.stats.errors, view.stats.active
                ),
                fonts.regular(t::BODY.size),
                p.text.color32(),
            ));
            ui.label(widgets::rich(
                "统计只覆盖本次运行；不记录对话正文、请求头或完整响应内容。每个成功请求的模型与 Token 估算会追加到本地用量记录，供「分析」页统计。",
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));

            section(ui, p, fonts, "本地接口");
            for line in [
                "GET /health",
                "GET /v1/models",
                "POST /v1/chat/completions（OpenAI Chat Completions 兼容）",
                "POST /v1/responses（OpenAI Responses 兼容）",
                "POST /v1/messages（Anthropic Messages 兼容）",
            ] {
                ui.label(widgets::rich(
                    line,
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            }
            ui.add_space(t::SPACE[4]);
        });
}
