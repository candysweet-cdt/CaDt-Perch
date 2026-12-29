//! 工作台正文：平台头部、账号/配置表、空态与手动指引、底部操作栏。

use super::{
    actions::{
        self, Actions, ID_ADD, ID_CLAIM, ID_IMPORT, ID_OFFICIAL_GUIDE, ID_REFRESH, ID_SWITCH,
        Target,
    },
    capability, menu,
    theme::Fonts,
    tokens::{self as t, Palette},
    view::{self, Mode},
    widgets::{self, BtnKind},
    workbench::{MenuKind, OpenMenu, RowDrag, UiEvent, UiState},
};
use crate::{
    app::{
        Workbench,
        types::{InstallView, NoticeKind, PlatformState},
    },
    core::{
        model::{Account, PlatformId},
        settings::ProxyRoute,
    },
};
use eframe::egui::{
    self, Align, Align2, Color32, Layout, Pos2, Rect, Role, ScrollArea, Sense, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

pub(super) fn status(
    id: PlatformId,
    state: &PlatformState,
    order: Option<&str>,
) -> (String, NoticeKind) {
    if let Some(text) = order.filter(|n| *n != "顺序已保存") {
        let kind = if text.starts_with("正在") {
            NoticeKind::Info
        } else {
            NoticeKind::Warning
        };
        return (text.into(), kind);
    }
    let (text, kind) = view::notice(id, state);
    if text.starts_with("方向键选择账号") {
        (order.unwrap_or("").to_string(), NoticeKind::Info)
    } else {
        (text, kind)
    }
}

fn wrapped(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    ui.painter().layout_job(job)
}

pub(super) struct Columns {
    pub(super) name_left: f32,
    pub(super) name_right: f32,
    pub(super) value_right: f32,
    pub(super) check_right: Option<f32>,
    /// 每行最右侧「…」账号菜单按钮的右边缘。
    pub(super) action_right: f32,
    pub(super) narrow: bool,
    pub(super) checkin: bool,
}

/// 每行最右侧的账号菜单按钮（固定 28×28 命中区）。
pub(super) fn row_menu_rect(col: &Columns, row: Rect) -> Rect {
    let side = 28.0;
    Rect::from_center_size(
        pos2(col.action_right - side / 2.0, row.center().y),
        vec2(side, side),
    )
}

/// 行尾「…」图标按钮：三枚矢量圆点，悬停/按下有底，键盘聚焦有焦点环。
pub(super) fn row_menu_button(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    id: egui::Id,
) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "账号操作"));
    if ui.is_rect_visible(rect) {
        let body = rect.shrink(2.0);
        if resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(body, t::RADIUS, p.selected.color32());
        } else if resp.hovered() {
            ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
        }
        let ink = if resp.hovered() {
            p.text.color32()
        } else {
            p.secondary.color32()
        };
        for dx in [-5.0, 0.0, 5.0] {
            ui.painter()
                .circle_filled(pos2(rect.center().x + dx, rect.center().y), 1.4, ink);
        }
        if widgets::focus_ring(&resp) {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                t::RADIUS,
                Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                egui::StrokeKind::Inside,
            );
        }
    }
    resp
}

pub(super) fn columns(left: f32, width: f32, mode: Mode, checkin: bool) -> Columns {
    let narrow = width < 480.0;
    let inset = if narrow { 12.0 } else { 16.0 };
    let b_left = left + inset;
    let b_right = left + width - inset;
    // 最右侧留出每行「…」菜单按钮（28 DIP）及与签到文字之间的 14 DIP 间距，
    // 右侧数据列整体左移 42 DIP，避免「查询中…」「已领取…」贴在一起。
    let action_right = b_right;
    let content_right = b_right - 42.0;
    let accounts = mode == Mode::Accounts && checkin;
    let check_right = (accounts && !narrow).then_some(content_right);
    let right = if check_right.is_some() {
        content_right - 106.0 - 24.0
    } else {
        content_right
    };
    let value_w = if narrow { 100.0 } else { 124.0 };
    Columns {
        name_left: left + 34.0,
        name_right: (right - value_w - 8.0).max(b_left),
        value_right: right,
        check_right,
        action_right,
        narrow,
        checkin: mode == Mode::Accounts && checkin,
    }
}

fn half_rects(cy: f32, left: f32, right: f32, top: f32, bottom: f32) -> (Rect, Rect) {
    let mid = cy;
    (
        Rect::from_min_max(
            pos2(left, top.max(mid - 21.0)),
            pos2(right, mid.min(mid + 1.0)),
        ),
        Rect::from_min_max(
            pos2(left, mid.max(mid + 1.0)),
            pos2(right, bottom.min(mid + 21.0)),
        ),
    )
}

/// 使用“额度窗口文本”（CreditsState::Usage）的桌面账号在行内单独展示额度行；
/// 返回行数供列表分配更高的行高，避免把多窗口额度挤在右侧单列被省略号截断。
pub(super) fn inline_usage<'a>(
    mode: Mode,
    account: &Account,
    status: Option<&'a crate::app::types::StatusView>,
) -> Option<&'a crate::core::model::Usage> {
    let desktop = account.source == crate::core::model::AccountSource::Desktop;
    let row_mode = mode == Mode::Accounts || mode == Mode::Overlay;
    if !desktop || !row_mode {
        return None;
    }
    match status.map(|value| &value.credits) {
        Some(crate::core::model::CreditsState::Usage(usage)) if !usage.lines.is_empty() => {
            Some(usage)
        }
        _ => None,
    }
}

pub(super) fn inline_usage_lines<'a>(
    mode: Mode,
    account: &Account,
    status: Option<&'a crate::app::types::StatusView>,
) -> Option<&'a [String]> {
    Some(inline_usage(mode, account, status)?.lines.as_slice())
}

pub(super) fn row_height(
    base: f32,
    mode: Mode,
    account: &Account,
    status: Option<&crate::app::types::StatusView>,
    width: f32,
) -> f32 {
    let Some(usage) = inline_usage(mode, account, status) else {
        return base;
    };
    let display = view::usage_display(usage, std::time::SystemTime::now());
    if !display.meters.is_empty() {
        return usage_row::row_height(base, width, width < 480.0, &display);
    }
    base + usage.lines.len() as f32 * 20.0
}

/// 额度行的副信息：有别名时才带脱敏邮箱（名称本身是邮箱时不重复），再接计划与更新时间。
fn usage_meta(
    account: &Account,
    display: &view::UsageDisplay,
    status: Option<&crate::app::types::StatusView>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let label = view::label(account);
    let detail = view::detail(account);
    if !detail.is_empty() && !(label.contains('@') && detail.contains('@')) {
        parts.push(detail);
    }
    if let Some(plan) = display.plan.as_deref() {
        parts.push(format!("{plan} 计划"));
    }
    let updated = view::credits_meta_time(status);
    if !updated.is_empty() {
        parts.push(updated);
    }
    parts.join(" · ")
}

/// 网络出口徽标只标与平台缺省不同的那一档：境外平台（Codex / Claude / Antigravity）
/// 缺省跟随系统代理，改成直连才标「直连」；其余平台缺省直连，改成系统代理才标「系统代理」。
/// 与缺省相同不标——默认态不该每个账号都挂一枚徽标。
pub(super) fn proxy_badge(route: ProxyRoute, default: ProxyRoute) -> Option<&'static str> {
    if route == default {
        return None;
    }
    Some(match route {
        ProxyRoute::System => "系统代理",
        ProxyRoute::Direct => "直连",
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_person_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    row: Rect,
    state: &PlatformState,
    mode: Mode,
    account: &Account,
    selected: bool,
    hovered: bool,
    grip: bool,
    // 下一行是选中态时不再画行底分隔线：分隔线会紧贴选中底色，被看成选中块上方凸出的一截。
    separate: bool,
    checkin_enabled: bool,
    proxy_badge: Option<&'static str>,
    frozen: bool,
) {
    let col = columns(row.left(), row.width(), mode, checkin_enabled);
    let painter = ui.painter().clone();
    let surface = p.surface.color32();
    let row_bg = if selected {
        p.selected.color32()
    } else if hovered {
        p.hover.color32()
    } else {
        surface
    };
    if selected {
        painter.rect_filled(row, 0.0, row_bg);
        painter.rect_filled(
            Rect::from_min_size(
                pos2(row.left() + 4.0, row.top() + 12.0),
                vec2(3.0, row.height() - 24.0),
            ),
            2.0,
            p.accent.color32(),
        );
    } else {
        painter.rect_filled(row, 0.0, row_bg);
        if separate {
            painter.line_segment(
                [
                    pos2(row.left() + 16.0, row.bottom() - 0.5),
                    pos2(row.right() - 16.0, row.bottom() - 0.5),
                ],
                Stroke::new(1.0, p.divider.color32()),
            );
        }
    }
    let cy = row.center().y;
    let status = state.statuses.get(&account.id);
    let busy = state.busy.get(&account.id).copied();
    let usage = inline_usage(mode, account, status);
    let display = usage.map(|u| view::usage_display(u, std::time::SystemTime::now()));
    let meters = display.as_ref().filter(|d| !d.meters.is_empty());
    let inline_lines = inline_usage_lines(mode, account, status);
    // 旧路径（没有结构化窗口的额度文本）仍按文本行叠在名称下方；进度条行由 usage_row 定高。
    let header_bottom = match (meters, inline_lines) {
        (None, Some(lines)) => row.bottom() - lines.len() as f32 * 20.0,
        _ => row.bottom(),
    };
    let header_cy = (row.top() + header_bottom) / 2.0;
    let identity = match meters {
        Some(_) => usage_row::identity_rect(row, &col, row.width()),
        None => Rect::from_min_max(
            pos2(col.name_left, row.top()),
            pos2(col.name_right, header_bottom),
        ),
    };
    let grip_cy = identity.center().y;
    if grip {
        for dy in [-4.0, 0.0, 4.0] {
            for dx in [12.0, 17.0] {
                painter.rect_filled(
                    Rect::from_center_size(pos2(row.left() + dx, grip_cy + dy), vec2(2.0, 2.0)),
                    0.0,
                    p.secondary.color32(),
                );
            }
        }
    }
    let (top_area, sub_area) = half_rects(
        identity.center().y,
        identity.left(),
        identity.right(),
        identity.top(),
        identity.bottom(),
    );
    let marked = account.current
        && (mode == Mode::Accounts
            || (mode == Mode::Overlay
                && account.source == crate::core::model::AccountSource::Desktop));
    let special = if let Some(op) = busy {
        Some(view::busy(op).to_string())
    } else if let Some(summary) = view::offer_summary(status) {
        Some(summary)
    } else {
        status
            .and_then(|value| value.offers_error.as_deref())
            .map(str::to_owned)
    };
    let base = match (special.as_deref(), meters) {
        (Some(special), _) => special.to_string(),
        (None, Some(display)) => usage_meta(account, display, status),
        (None, None) => view::detail(account),
    };
    // 冻结后不再自动查询状态；从未查过时说明行明说原因，避免看起来像漏查。
    let base = if frozen && status.is_none() && base.is_empty() {
        "已冻结，未自动刷新".to_owned()
    } else {
        base
    };
    // 「当前使用」与登录入口徽标紧贴名称右侧；空间不足时退回说明行。
    let mut badges: Vec<&str> = Vec::new();
    if marked {
        badges.push("当前使用");
    }
    if frozen {
        badges.push("已冻结");
    }
    if let Some(platform) = view::auth_badge(account) {
        badges.push(platform);
    }
    if let Some(proxy) = proxy_badge {
        badges.push(proxy);
    }
    let badge_widths: Vec<f32> = badges
        .iter()
        .map(|text| widgets::badge_width(ui, p, fonts, text))
        .collect();
    let badges_width: f32 =
        badge_widths.iter().sum::<f32>() + 8.0 * badge_widths.len().saturating_sub(1) as f32;
    let badge_fits = !badges.is_empty() && top_area.width() >= badges_width + 8.0 + 28.0;
    let desc = if !badges.is_empty() && !badge_fits {
        let prefix = badges.join(" · ");
        if base.is_empty() {
            prefix
        } else {
            format!("{prefix} · {base}")
        }
    } else {
        base
    };
    let name_galley = widgets::elided(
        ui,
        view::label(account),
        if selected {
            fonts.strong(t::BODY.size)
        } else {
            fonts.regular(t::BODY.size)
        },
        p.text.color32(),
        if badge_fits {
            (top_area.width() - badges_width - 8.0).max(24.0)
        } else {
            top_area.width()
        },
    );
    let name_w = name_galley.size().x;
    painter.galley(
        pos2(
            top_area.left(),
            top_area.center().y - name_galley.size().y / 2.0,
        ),
        name_galley,
        p.text.color32(),
    );
    if badge_fits {
        let mut x = top_area.left() + name_w + 8.0;
        for (text, width) in badges.iter().zip(&badge_widths) {
            widgets::badge(
                ui,
                p,
                fonts,
                pos2(x, top_area.center().y - 10.0),
                text,
                selected,
            );
            x += *width + 8.0;
        }
    }
    if !desc.is_empty() {
        let desc_galley = widgets::elided(
            ui,
            &desc,
            fonts.regular(t::CAPTION.size),
            if marked {
                p.accent.color32()
            } else {
                p.secondary.color32()
            },
            sub_area.width(),
        );
        painter.galley(
            pos2(
                sub_area.left(),
                sub_area.center().y - desc_galley.size().y / 2.0,
            ),
            desc_galley,
            if marked {
                p.accent.color32()
            } else {
                p.secondary.color32()
            },
        );
    }
    let inset = if col.narrow { 12.0 } else { 16.0 };
    let b_right = row.right() - inset;
    let profile_row = mode == Mode::Profiles
        || (mode == Mode::Overlay
            && account.source == crate::core::model::AccountSource::CliProfile);
    if profile_row {
        let text = view::last_opened(account);
        let galley = widgets::elided(
            ui,
            &text,
            fonts.regular(t::BODY.size),
            p.secondary.color32(),
            (col.value_right - col.name_right).max(20.0),
        );
        painter.galley(
            pos2(
                col.value_right - galley.size().x,
                cy - galley.size().y / 2.0,
            ),
            galley,
            p.secondary.color32(),
        );
    } else if let Some(display) = meters {
        if col.checkin {
            let checkin = view::checkin(status);
            let checkin_ink = if checkin == "可领取" {
                p.accent.color32()
            } else {
                p.secondary.color32()
            };
            widgets::label_at(
                ui,
                pos2(col.check_right.unwrap_or(b_right), identity.center().y),
                Align2::RIGHT_CENTER,
                checkin,
                if col.narrow {
                    fonts.regular(t::CAPTION.size)
                } else {
                    fonts.regular(t::BODY.size)
                },
                checkin_ink,
            );
        }
        usage_row::paint(ui, p, fonts, row, &col, display, row_bg);
    } else if let Some(lines) = inline_lines {
        // 没有结构化窗口的额度文本仍逐行展开在账号名下方；顶行右侧保留签到列或最近刷新时间。
        if col.checkin {
            let checkin = view::checkin(status);
            let checkin_ink = if checkin == "可领取" {
                p.accent.color32()
            } else {
                p.secondary.color32()
            };
            widgets::label_at(
                ui,
                pos2(col.check_right.unwrap_or(col.value_right), header_cy),
                Align2::RIGHT_CENTER,
                checkin,
                if col.narrow {
                    fonts.regular(t::CAPTION.size)
                } else {
                    fonts.regular(t::BODY.size)
                },
                checkin_ink,
            );
        } else {
            let when = view::credits_time(status);
            if !when.is_empty() {
                widgets::label_at(
                    ui,
                    pos2(col.value_right, header_cy),
                    Align2::RIGHT_CENTER,
                    &when,
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                );
            }
        }
        let start_x = col.name_left;
        let line_width = (row.right() - inset - start_x).max(40.0);
        let mut y = header_bottom;
        // 行里的重置时间按当前时刻换算成倒计时；界面每秒重绘，所以会自己走动。
        let shown = inline_usage(mode, account, status)
            .map(|usage| view::usage_lines(usage, std::time::SystemTime::now()))
            .unwrap_or_else(|| lines.to_vec());
        for line in &shown {
            let galley = widgets::elided(
                ui,
                line,
                fonts.regular(t::BODY.size),
                p.text.color32(),
                line_width,
            );
            painter.galley(
                pos2(start_x, y + (20.0 - galley.size().y) / 2.0),
                galley,
                p.text.color32(),
            );
            y += 20.0;
        }
    } else {
        let (amount, kind) = view::credits(status);
        let ink = if kind == NoticeKind::Info {
            p.text.color32()
        } else {
            view::color(kind, p).color32()
        };
        let when = view::credits_time(status);
        let credits_galley = widgets::elided(
            ui,
            &amount,
            fonts.strong(t::BODY.size),
            ink,
            (col.value_right - col.name_right).max(20.0),
        );
        let credits_y = if col.narrow || !when.is_empty() {
            cy - 8.0
        } else {
            cy
        };
        painter.galley(
            pos2(
                col.value_right - credits_galley.size().x,
                credits_y - credits_galley.size().y / 2.0,
            ),
            credits_galley,
            ink,
        );
        if !col.narrow && !when.is_empty() {
            widgets::label_at(
                ui,
                pos2(col.value_right, cy + 12.0),
                Align2::RIGHT_CENTER,
                &when,
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            );
        }
        if col.checkin {
            let checkin = view::checkin(status);
            let checkin_ink = if checkin == "可领取" {
                p.accent.color32()
            } else {
                p.secondary.color32()
            };
            let font = if col.narrow {
                fonts.regular(t::CAPTION.size)
            } else {
                fonts.regular(t::BODY.size)
            };
            let (x, y) = if col.narrow {
                (col.value_right, cy + 12.0)
            } else {
                (col.check_right.unwrap_or(b_right), cy)
            };
            widgets::label_at(
                ui,
                pos2(x, y),
                Align2::RIGHT_CENTER,
                checkin,
                font,
                checkin_ink,
            );
        }
    }
}

fn guide_page(ui: &mut Ui, p: &Palette, fonts: Fonts, id: PlatformId, area: Rect) {
    let painter = ui.painter().clone();
    let small = area.height() < 270.0 || area.width() < 468.0;
    let step = if small {
        (area.height() / 3.0).min(64.0)
    } else {
        88.0
    };
    let start = area.top() + if small { 0.0 } else { 24.0 };
    for (i, (heading, body)) in view::guide(id).iter().enumerate() {
        let y = start + step * i as f32;
        let row = Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + step));
        if i > 0 {
            painter.line_segment(
                [
                    pos2(row.left(), row.top() + 0.5),
                    pos2(row.right(), row.top() + 0.5),
                ],
                Stroke::new(1.0, p.divider.color32()),
            );
        }
        let x = row.left() + if small { 32.0 } else { 52.0 };
        let middle = y + step / 2.0;
        widgets::label_at(
            ui,
            pos2(row.left() + if small { 4.0 } else { 0.0 }, middle - 10.0),
            Align2::LEFT_CENTER,
            &format!("0{}", i + 1),
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        );
        widgets::label_at(
            ui,
            pos2(x, middle - 10.0),
            Align2::LEFT_CENTER,
            heading,
            if small {
                fonts.strong(t::BODY.size)
            } else {
                fonts.strong(t::HEADING.size)
            },
            p.text.color32(),
        );
        let font = if small {
            fonts.regular(t::CAPTION.size)
        } else {
            fonts.regular(t::BODY.size)
        };
        let body_galley = wrapped(ui, body, font, p.secondary.color32(), row.right() - x - 8.0);
        painter.galley(pos2(x, middle + 6.0), body_galley, p.secondary.color32());
    }
}

fn empty_page(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    id: PlatformId,
    state: &PlatformState,
    area: Rect,
    texture: Option<&egui::TextureId>,
) {
    let (title, desc) = view::empty(id, state);
    let size = if area.height() >= 232.0 { 88.0 } else { 0.0 };
    let y = area.top() + (area.height() - size - 82.0).max(0.0) / 2.0;
    if size > 0.0 {
        widgets::mascot(
            ui,
            texture,
            Rect::from_min_size(
                pos2((area.left() + area.right() - size) / 2.0, y),
                vec2(size, size),
            ),
            p,
        );
    }
    let ty = y + size + 12.0;
    widgets::label_at(
        ui,
        pos2((area.left() + area.right()) / 2.0, ty + 16.0),
        Align2::CENTER_CENTER,
        title,
        fonts.strong(t::HEADING.size),
        p.text.color32(),
    );
    widgets::label_at(
        ui,
        pos2((area.left() + area.right()) / 2.0, ty + 48.0),
        Align2::CENTER_CENTER,
        desc,
        fonts.regular(t::BODY.size),
        p.secondary.color32(),
    );
}

#[allow(clippy::too_many_arguments)]
fn toolbar(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    state: &PlatformState,
    a: &Actions,
    wb: &Workbench,
    id: PlatformId,
    narrow: bool,
    target: &Target,
    ui_state: &mut UiState,
    events: &mut Vec<UiEvent>,
) {
    if id.kind == crate::core::model::PlatformKind::MiniMax {
        let available = wb.minimax_ready();
        let resp = widgets::button(
            ui,
            p,
            fonts,
            if narrow { "位置" } else { "安装位置" },
            BtnKind::Menu,
            available,
        );
        if widgets::activated(ui, &resp) {
            ui_state.menu = Some(OpenMenu {
                kind: MenuKind::Installation,
                account_id: None,
                state: menu::State {
                    anchor: resp.rect,
                    ..Default::default()
                },
            });
        }
        let resp = widgets::button(
            ui,
            p,
            fonts,
            "刷新",
            if narrow {
                BtnKind::Quiet
            } else {
                BtnKind::Refresh
            },
            a.refresh,
        );
        if widgets::activated(ui, &resp) {
            events.push(UiEvent::Action(ID_REFRESH, target.clone()));
        }
        return;
    }
    let account = a.mode == Mode::Accounts;
    let guide = a.mode == Mode::Guide;
    let profile_fallback =
        a.mode == Mode::Profiles && !matches!(state.install, InstallView::Present(_));
    let official = if guide || profile_fallback {
        crate::app::official::guide(id).and_then(|g| g.link)
    } else {
        None
    };
    if id.kind == crate::core::model::PlatformKind::Codex && state.codex_desktop.found() {
        let desk = widgets::button(
            ui,
            p,
            fonts,
            if narrow {
                "桌面版"
            } else {
                "打开桌面版"
            },
            BtnKind::Secondary,
            !state.accounts_loading && !state.codex_desktop_opening,
        );
        if widgets::activated(ui, &desk) {
            events.push(UiEvent::CodexDesktop(id));
        }
    }
    let menu = account && narrow;
    if let Some(link) = official {
        let label = if narrow { link.compact } else { link.label };
        let resp = widgets::button(ui, p, fonts, label, BtnKind::Secondary, !wb.guiding());
        if widgets::activated(ui, &resp) {
            events.push(UiEvent::Action(ID_OFFICIAL_GUIDE, target.clone()));
        }
    }
    if !guide && !menu && official.is_none() {
        let label = if account {
            "添加账号"
        } else if narrow {
            "添加"
        } else {
            "添加配置"
        };
        let kind = if state.accounts.is_empty() {
            BtnKind::Primary
        } else {
            BtnKind::Add
        };
        let resp = widgets::button(ui, p, fonts, label, kind, a.add);
        if widgets::activated(ui, &resp) {
            events.push(UiEvent::Action(ID_ADD, target.clone()));
        } else if account && let Some(tip) = actions::add_hint(state) {
            resp.on_hover_text(tip);
        }
    }
    if menu {
        let resp = widgets::button(ui, p, fonts, "管理", BtnKind::Menu, a.add || a.import);
        if let Some(tip) = actions::add_hint(state) {
            resp.clone().on_hover_ui(|ui| {
                ui.set_max_width(280.0);
                ui.add(egui::Label::new(format!("添加账号：{tip}")).wrap());
            });
        }
        if widgets::activated(ui, &resp) {
            ui_state.menu = Some(OpenMenu {
                kind: MenuKind::Manage,
                account_id: None,
                state: menu::State {
                    anchor: resp.rect,
                    ..Default::default()
                },
            });
        }
    }
    if account && !narrow {
        let resp = widgets::button(ui, p, fonts, "导入当前账号", BtnKind::Quiet, a.import);
        if widgets::activated(ui, &resp) {
            events.push(UiEvent::Action(ID_IMPORT, target.clone()));
        }
    }
    let refresh_label = if a.refresh { "刷新" } else { "更新中" };
    let resp = widgets::button(ui, p, fonts, refresh_label, BtnKind::Refresh, a.refresh);
    if widgets::activated(ui, &resp) {
        events.push(UiEvent::Action(ID_REFRESH, target.clone()));
    }
}

#[allow(clippy::too_many_arguments)]
fn header(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    wb: &Workbench,
    id: PlatformId,
    state: &PlatformState,
    a: &Actions,
    target: &Target,
    wide: bool,
    narrow: bool,
    ui_state: &mut UiState,
    events: &mut Vec<UiEvent>,
) {
    let editions = wb.active_editions();
    let compact_actions = narrow || (editions.is_some() && ui.available_width() < 648.0);
    let install = view::install(id, state);
    let separate_status = id.kind == crate::core::model::PlatformKind::Codex;
    let show_actions = |ui: &mut Ui, ui_state: &mut UiState, events: &mut Vec<UiEvent>| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[1];
            toolbar(
                ui,
                p,
                fonts,
                state,
                a,
                wb,
                id,
                compact_actions,
                target,
                ui_state,
                events,
            );
            if narrow && !separate_status && id.kind != crate::core::model::PlatformKind::MiniMax {
                install_caption(ui, p, fonts, &install);
            }
        });
    };
    ui.horizontal(|ui| {
        if wide {
            ui.label(widgets::rich(
                id.label(),
                fonts.strong(t::HEADING.size),
                p.text.color32(),
            ));
        } else {
            let resp = widgets::button(ui, p, fonts, id.label(), BtnKind::Picker, true);
            if widgets::activated(ui, &resp) {
                ui_state.menu = Some(OpenMenu {
                    kind: MenuKind::Picker,
                    account_id: None,
                    state: menu::State {
                        anchor: resp.rect,
                        active: wb.navigation_ids().position(|entry| entry == id),
                        ..Default::default()
                    },
                });
            }
        }
        if let Some(ids) = editions {
            let interactive =
                ui_state.menu.is_none() && ui_state.modal.is_none() && ui_state.drag.is_none();
            if let Some(next) = super::navigation::selector(ui, p, fonts, ids, id, interactive) {
                events.push(UiEvent::SelectPlatform(next));
            }
        } else if id.kind != crate::core::model::PlatformKind::ZCode {
            ui.label(widgets::rich(
                id.edition_label(),
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
        }
        if !narrow {
            show_actions(ui, ui_state, events);
        }
    });
    if narrow {
        ui.horizontal(|ui| show_actions(ui, ui_state, events));
    }
    if (!narrow || separate_status) && id.kind != crate::core::model::PlatformKind::MiniMax {
        install_caption(ui, p, fonts, &install);
        ui.add_space(t::SPACE[1]);
    }
}

fn install_caption(ui: &mut Ui, p: &Palette, fonts: Fonts, install: &str) {
    let width = ui.available_width();
    if width < t::CAPTION.size {
        return;
    }
    let ink = p.secondary.color32();
    let galley = widgets::elided(ui, install, fonts.regular(t::CAPTION.size), ink, width);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, install));
    if galley.elided {
        resp.on_hover_text(install);
    }
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
}

/// 正文页面：由平台状态推导所有可交互控件，并把用户意图收集为 `UiEvent`。
pub(crate) fn central(
    ui: &mut Ui,
    p: &Palette,
    wb: &Workbench,
    state: &mut UiState,
    events: &mut Vec<UiEvent>,
    wide: bool,
    compact: bool,
) {
    let fonts = state.fonts;
    let id = wb.active();
    let Some(st) = wb.active_state() else { return };
    let a = Actions::new(id, st);
    let target = Target::read(wb).unwrap_or(Target {
        platform: id,
        account: None,
    });
    let width = ui.available_width();
    let narrow = width < 528.0;
    header(
        ui, p, fonts, wb, id, st, &a, &target, wide, narrow, state, events,
    );
    if id.kind == crate::core::model::PlatformKind::MiniMax && a.mode == Mode::Overlay {
        minimax_sections::page(
            ui, p, fonts, wb, st, state, &a, &target, events, compact, narrow,
        );
        return;
    }
    let rows_visible = a.mode != Mode::Guide && !st.accounts.is_empty();

    if !rows_visible {
        let remaining = ui.available_rect_before_wrap();
        let notice_h = 28.0;
        let (msg, kind) = status(id, st, wb.order_notice());
        let ink = view::color(kind, p).color32();
        let notice_galley = widgets::elided(
            ui,
            &msg,
            fonts.regular(t::CAPTION.size),
            ink,
            remaining.width(),
        );
        ui.painter().galley(
            pos2(remaining.left(), remaining.bottom() - 16.0),
            notice_galley,
            ink,
        );
        let area = Rect::from_min_max(
            remaining.min,
            pos2(remaining.right(), remaining.bottom() - notice_h),
        );
        if a.mode == Mode::Guide {
            guide_page(ui, p, fonts, id, area);
        } else {
            let icon = state.icon_id();
            empty_page(ui, p, fonts, id, st, area, icon.as_ref());
        }
        return;
    }

    // 桌面账号的额度窗口已逐行展示在账号行内；这里只为 CLI 独立配置保留快照折叠面板。
    if id.kind == crate::core::model::PlatformKind::Codex
        && let Some(account) = view::selected(st)
        && account.source == crate::core::model::AccountSource::CliProfile
        && let Some(s) = st.statuses.get(&account.id)
    {
        if s.loading {
            ui.label("正在查询所选配置的额度…");
        } else {
            match &s.credits {
                crate::core::model::CreditsState::Usage(u) => {
                    let stale = u.stale(std::time::SystemTime::now());
                    let caption = if stale {
                        "额度快照已过期 · 展开上次结果"
                    } else if u.exhausted {
                        "额度快照 · 有窗口已用尽，请等待重置"
                    } else {
                        "额度快照 · 展开所有窗口"
                    };
                    ui.push_id(("quota", &account.id), |ui| {
                        egui::CollapsingHeader::new(caption)
                            .default_open(true)
                            .show(ui, |ui| {
                                ScrollArea::vertical()
                                    .id_salt("windows")
                                    .max_height(82.0)
                                    .show(ui, |ui| {
                                        for line in
                                            view::usage_lines(u, std::time::SystemTime::now())
                                        {
                                            ui.label(line);
                                        }
                                    });
                            });
                    });
                }
                crate::core::model::CreditsState::NeedsLogin => {
                    ui.label("请先在这份独立终端登录，再查额度。");
                }
                crate::core::model::CreditsState::Unavailable(reason) => {
                    ui.label(reason);
                }
                _ => {}
            }
        }
    }
    // 表头
    let row_h = if compact { 48.0 } else { 56.0 };
    let checkin_enabled = capability::of(id).checkin;
    let col = columns(0.0, width, a.mode, checkin_enabled);
    let (header_rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let header_left = header_rect.left();
    let what = if a.mode == Mode::Profiles {
        "本机配置"
    } else {
        "本机账号"
    };
    widgets::label_at(
        ui,
        pos2(header_left + 8.0, header_rect.center().y),
        Align2::LEFT_CENTER,
        &format!("{what}  {}", st.accounts.len()),
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
    );
    // 入口是否出现只由一处平台判定决定；能否点击由 `can_claim_all` 按当前状态决定。
    if Workbench::supports_claim_all(id) && a.mode == Mode::Accounts {
        let interactive = state.menu.is_none() && state.modal.is_none() && state.drag.is_none();
        if super::claim_button::show(ui, p, fonts, wb, header_rect, interactive) {
            events.push(UiEvent::ClaimAll(id));
        }
    }
    let value_label = if a.mode == Mode::Profiles {
        "上次打开"
    } else if !checkin_enabled {
        // 窄窗的额度表头由进度条自身说明，省出宽度给名称。
        if col.narrow { "" } else { "剩余额度" }
    } else if col.narrow {
        "积分 / 签到"
    } else {
        "剩余积分"
    };
    if !value_label.is_empty() {
        widgets::label_at(
            ui,
            pos2(header_left + col.value_right, header_rect.center().y),
            Align2::RIGHT_CENTER,
            value_label,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        );
    }
    let checkin_label = if capability::activity_claim(id) {
        "礼包状态"
    } else {
        "今日签到"
    };
    if let Some(right) = col.check_right {
        widgets::label_at(
            ui,
            pos2(header_left + right, header_rect.center().y),
            Align2::RIGHT_CENTER,
            checkin_label,
            fonts.regular(t::CAPTION.size),
            p.secondary.color32(),
        );
    }
    widgets::rule(ui, p, width);

    // 窄窗头部分两行。最小高度优先留下一个完整账号行，不把底部操作挤出窗口。
    let list_height = (ui.available_height() - 96.0).max(row_h);
    let can_reorder = wb.can_reorder();
    let mut row_rects: Vec<Rect> = Vec::new();
    let mut focused_row: Option<usize> = None;
    let mut row_ids: Vec<egui::Id> = Vec::new();
    let grip_press = state.drag.is_some();
    let mut press_grip: Option<(usize, Pos2)> = None;
    let pointer = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed()));
    // 列表区域滚动
    ScrollArea::vertical()
        .id_salt(("accounts", id))
        .auto_shrink([false, false])
        .max_height(list_height)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let list_w = ui.available_width();
            for (i, account) in st.accounts.iter().enumerate() {
                let this_row_h =
                    row_height(row_h, a.mode, account, st.statuses.get(&account.id), list_w);
                let (rect, _) = ui.allocate_exact_size(vec2(list_w, this_row_h), Sense::hover());
                let row_id = ui.make_persistent_id(("row", id, &account.id));
                let resp = ui.interact(rect, row_id, Sense::click());
                let selected = st.selected.as_deref() == Some(account.id.as_str());
                let accessible = view::accessible_row(
                    a.mode,
                    account,
                    st.statuses.get(&account.id),
                    st.busy.get(&account.id).copied(),
                    wb.is_frozen(id, &account.id),
                );
                resp.widget_info(|| {
                    WidgetInfo::selected(Role::ListItem, true, selected, &accessible)
                });
                // 额度查询失败时把原因透到悬停提示里（行内只显示读数或“暂不可用”）。
                let resp = match view::credits_failure_tip(st.statuses.get(&account.id)) {
                    Some(tip) => resp.on_hover_text(tip),
                    None => resp,
                };
                row_rects.push(rect);
                row_ids.push(row_id);
                if resp.has_focus() {
                    focused_row = Some(i);
                }
                let next_selected = st
                    .accounts
                    .get(i + 1)
                    .is_some_and(|next| st.selected.as_deref() == Some(next.id.as_str()));
                let proxy_badge = proxy_badge(
                    wb.account_proxy_route(id, &account.id),
                    crate::core::settings::default_proxy_route(id),
                );
                let frozen = wb.is_frozen(id, &account.id);
                paint_person_row(
                    ui,
                    p,
                    fonts,
                    rect,
                    st,
                    a.mode,
                    account,
                    selected,
                    resp.hovered() && !grip_press,
                    can_reorder,
                    !next_selected,
                    checkin_enabled,
                    proxy_badge,
                    frozen,
                );
                // 行内的列坐标必须按行自身的 left/width 计算，否则「…」会错位到列中间。
                let row_col = columns(rect.left(), rect.width(), a.mode, checkin_enabled);
                let menu_rect = row_menu_rect(&row_col, rect);
                let menu_resp = row_menu_button(
                    ui,
                    p,
                    menu_rect,
                    ui.make_persistent_id(("row-menu", id, &account.id)),
                );
                let menu_open = widgets::activated(ui, &menu_resp);
                if menu_open {
                    menu_resp.request_focus();
                    events.push(UiEvent::SelectAccount(id, account.id.clone()));
                    state.menu = Some(OpenMenu {
                        kind: MenuKind::Account,
                        account_id: Some(account.id.clone()),
                        state: menu::State {
                            anchor: menu_rect,
                            ..Default::default()
                        },
                    });
                }
                let on_menu = ui.input(|i| {
                    i.pointer
                        .interact_pos()
                        .is_some_and(|pos| menu_rect.contains(pos))
                });
                if on_menu || menu_open {
                    continue;
                }
                if let (Some(pos), true) = pointer
                    && can_reorder
                    && rect.contains(pos)
                    && pos.x < rect.left() + 32.0
                {
                    press_grip = Some((i, pos));
                }
                if grip_press {
                    continue;
                }
                let in_grip = ui.input(|i| {
                    i.pointer.interact_pos().is_some_and(|pos| {
                        can_reorder && rect.contains(pos) && pos.x < rect.left() + 32.0
                    })
                });
                if in_grip {
                    continue;
                }
                if resp.double_clicked() {
                    if selected {
                        events.push(UiEvent::Action(
                            if a.switch_close {
                                actions::ID_SWITCH_CLOSE
                            } else {
                                ID_SWITCH
                            },
                            Target {
                                platform: id,
                                account: Some(account.clone()),
                            },
                        ));
                    } else {
                        events.push(UiEvent::SelectAccount(id, account.id.clone()));
                    }
                } else if resp.clicked() {
                    resp.request_focus();
                    events.push(UiEvent::SelectAccount(id, account.id.clone()));
                }
            }
        });

    if let Some((source, start)) = press_grip {
        state.drag = Some(RowDrag {
            platform: id,
            keys: st.accounts.iter().map(|a| a.id.clone()).collect(),
            source,
            start,
            moved: false,
            drop: None,
        });
    }
    // 拖拽进行中：阈值、插入线、取消与释放
    let mut release: Option<RowDrag> = None;
    if let Some(drag) = state.drag.as_mut() {
        let still_same = drag.platform == id
            && drag.keys.len() == st.accounts.len()
            && drag
                .keys
                .iter()
                .zip(st.accounts.iter())
                .all(|(key, account)| *key == account.id);
        let pointer_down = ui.input(|i| i.pointer.primary_down());
        let pos = ui.input(|i| i.pointer.interact_pos());
        let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape)) || !still_same;
        if cancel {
            state.drag = None;
        } else if !pointer_down {
            release = state.drag.take();
        } else if let Some(pos) = pos {
            if !drag.moved && (pos - drag.start).length() > 4.0 {
                drag.moved = true;
            }
            if drag.moved {
                drag.drop = drop_target(&row_rects, pos, drag.source, drag.keys.len());
            }
        }
    }
    if let Some(drag) = release
        && drag.moved
        && let Some(drop) = drag.drop
        && let Some(place) = place_from(&drag.keys, drag.source, drop)
    {
        events.push(UiEvent::Reorder(drag.platform, place));
    }
    if let Some(drag) = state.drag.as_ref()
        && let Some((index, after)) = drag.drop
        && let Some(rect) = row_rects.get(index)
    {
        let y = if after {
            rect.bottom() - 2.0
        } else {
            rect.top()
        };
        let clip = row_rects.iter().fold(Rect::NOTHING, |acc, r| {
            if acc == Rect::NOTHING {
                *r
            } else {
                acc.union(*r)
            }
        });
        let painter = ui.painter().with_clip_rect(clip.expand2(vec2(0.0, 4.0)));
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 8.0, y),
                pos2(rect.right() - 8.0, y + 2.0),
            ),
            0.0,
            p.accent.color32(),
        );
    }
    // 列表键盘：方向键移动选中行，Enter 触发主操作，Ctrl+↑/↓ 排序
    if let Some(index) = focused_row
        && !grip_press
    {
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));
        if key(egui::Key::ArrowDown) && !ctrl {
            if let Some(next) = st.accounts.get(index + 1) {
                events.push(UiEvent::SelectAccount(id, next.id.clone()));
                if let Some(id_next) = row_ids.get(index + 1) {
                    ui.ctx().memory_mut(|m| m.request_focus(*id_next));
                }
            }
        } else if key(egui::Key::ArrowUp) && !ctrl {
            if let Some(prev) = index.checked_sub(1).and_then(|i| st.accounts.get(i)) {
                events.push(UiEvent::SelectAccount(id, prev.id.clone()));
                if let Some(id_prev) = row_ids.get(index - 1) {
                    ui.ctx().memory_mut(|m| m.request_focus(*id_prev));
                }
            }
        } else if key(egui::Key::Home) {
            if let Some(first) = st.accounts.first() {
                events.push(UiEvent::SelectAccount(id, first.id.clone()));
                if let Some(first_id) = row_ids.first() {
                    ui.ctx().memory_mut(|m| m.request_focus(*first_id));
                }
            }
        } else if key(egui::Key::End) {
            if let Some(last) = st.accounts.last() {
                events.push(UiEvent::SelectAccount(id, last.id.clone()));
                if let Some(last_id) = row_ids.last() {
                    ui.ctx().memory_mut(|m| m.request_focus(*last_id));
                }
            }
        } else if ctrl && (key(egui::Key::ArrowUp) || key(egui::Key::ArrowDown)) {
            let down = key(egui::Key::ArrowDown);
            if let Some(place) = actions::move_place(wb, down) {
                events.push(UiEvent::Reorder(id, place));
            }
        } else if key(egui::Key::Enter)
            && !ctrl
            && let Some(account) = view::selected(st).cloned()
        {
            events.push(UiEvent::Action(
                if a.switch_close {
                    actions::ID_SWITCH_CLOSE
                } else {
                    ID_SWITCH
                },
                Target {
                    platform: id,
                    account: Some(account),
                },
            ));
        }
    }

    // 底部操作区
    let detail = if narrow {
        String::new()
    } else if let Some(account) = view::selected(st) {
        if let Some(op) = st.busy.get(&account.id) {
            view::busy(*op).to_string()
        } else {
            format!("已选：{}", view::label(account))
        }
    } else {
        String::new()
    };
    let footer_bottom = ui.max_rect().bottom();
    let footer_left = ui.max_rect().left();
    let footer_width = ui.max_rect().width();
    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
        ui.add_space(26.0);
        ui.horizontal(|ui| {
            if !detail.is_empty() {
                ui.label(widgets::rich(
                    detail,
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[1];
                let switch =
                    widgets::button(ui, p, fonts, a.open_label, BtnKind::Primary, a.switch);
                if widgets::activated(ui, &switch) {
                    events.push(UiEvent::Action(
                        if a.switch_close {
                            actions::ID_SWITCH_CLOSE
                        } else {
                            ID_SWITCH
                        },
                        target.clone(),
                    ));
                }
                if id.kind == crate::core::model::PlatformKind::Codex {
                    let allowed = a.switch
                        && wb.codex_query_ready(std::time::Instant::now())
                        && !st.statuses.values().any(|s| s.loading);
                    let button =
                        widgets::button(ui, p, fonts, "查额度", BtnKind::Secondary, allowed)
                            .on_hover_text(
                                "仅这一次：由所选配置的官方 CLI 查询 ChatGPT 额度，不启动对话。",
                            );
                    if widgets::activated(ui, &button)
                        && let Some(account) = &target.account
                    {
                        events.push(UiEvent::CodexUsage(id, account.id.clone()));
                    }
                }
                if a.mode == Mode::Accounts && capability::of(id).claim {
                    let claim =
                        widgets::button(ui, p, fonts, a.claim_label, BtnKind::Secondary, a.claim);
                    if widgets::activated(ui, &claim) {
                        events.push(UiEvent::Action(ID_CLAIM, target.clone()));
                    }
                }
                // 平台级全局设置（导入/导出账号文件、API Key 账户、独立 CLI 配置、自动领取）只在这里，
                // 不塞进某个账号行的菜单。
                let more = widgets::button(
                    ui,
                    p,
                    fonts,
                    "更多",
                    BtnKind::Menu,
                    super::workbench::platform_more_available(wb, id, st),
                );
                if widgets::activated(ui, &more) {
                    state.menu = Some(OpenMenu {
                        kind: MenuKind::PlatformMore,
                        account_id: None,
                        state: menu::State {
                            anchor: more.rect,
                            ..Default::default()
                        },
                    });
                }
            });
        });
        ui.add_space(12.0);
        widgets::rule(ui, p, ui.available_width());
    });
    let (msg, kind) = status(id, st, wb.order_notice());
    let ink = view::color(kind, p).color32();
    let notice = widgets::elided(ui, &msg, fonts.regular(t::CAPTION.size), ink, footer_width);
    let notice_h = notice.size().y;
    ui.painter().galley(
        pos2(footer_left, footer_bottom - notice_h - 2.0),
        notice,
        ink,
    );
}

mod minimax_sections;
mod usage_row;

#[cfg(test)]
mod account_row_tests;
#[cfg(test)]
mod desktop_ui_tests;
#[cfg(test)]
mod quota_ui_tests;

fn drop_target(rows: &[Rect], pos: Pos2, source: usize, count: usize) -> Option<(usize, bool)> {
    if rows.is_empty() || count == 0 {
        return None;
    }
    for (i, rect) in rows.iter().enumerate() {
        if pos.y >= rect.top() && pos.y < rect.bottom() {
            let after = pos.y >= rect.center().y;
            let noop = i == source || (after && i + 1 == source) || (!after && source + 1 == i);
            return (!noop).then_some((i, after));
        }
    }
    let last = rows.len() - 1;
    if pos.y >= rows[last].bottom() && source != last {
        return Some((last, true));
    }
    if pos.y < rows[0].top() && source != 0 {
        return Some((0, false));
    }
    None
}

fn place_from(keys: &[String], source: usize, drop: (usize, bool)) -> Option<crate::app::Place> {
    let (i, after) = drop;
    if i == source || (after && i + 1 == source) || (!after && source + 1 == i) {
        return None;
    }
    Some(crate::app::Place {
        moved: keys.get(source)?.clone(),
        anchor: keys.get(i)?.clone(),
        after,
    })
}
