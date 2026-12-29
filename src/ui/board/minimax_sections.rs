//! MiniMax Studio 页面：同一页上下两个模块（桌面账号、CLI 独立配置）。
//! 桌面模块显示当前标记、额度与签到；CLI 模块只管理官方终端配置引用，不推断登录。

use super::*;
use crate::{
    app::official::MiniMaxPage,
    core::model::{Account, AccountSource},
};

#[derive(Clone, Copy)]
enum ModuleIcon {
    Desktop,
    Terminal,
}

fn module_icon(ui: &Ui, icon: ModuleIcon, mid: Pos2, ink: Color32) {
    match icon {
        ModuleIcon::Desktop => widgets::monitor_glyph(ui, mid, ink),
        ModuleIcon::Terminal => widgets::terminal_glyph(ui, mid, ink),
    }
}

/// 模块标题旁的状态标签与次要元数据（版本号等）。
struct Head {
    chip: &'static str,
    active: bool,
    meta: String,
}

fn desktop_head(st: &PlatformState) -> Head {
    if st.accounts_loading && st.minimax.version().is_none() {
        return Head {
            chip: "检测中",
            active: false,
            meta: String::new(),
        };
    }
    match st.minimax.version() {
        Some(version) => Head {
            chip: if st.minimax.running {
                "运行中"
            } else {
                "已退出"
            },
            active: st.minimax.running,
            meta: if version.is_empty() {
                "已核验".into()
            } else {
                format!("版本 {version}")
            },
        },
        None if st.minimax.issue.is_some() => Head {
            chip: "未通过核验",
            active: false,
            meta: String::new(),
        },
        None => Head {
            chip: "未找到",
            active: false,
            meta: String::new(),
        },
    }
}

fn cli_head(st: &PlatformState) -> Head {
    match &st.install {
        InstallView::Present(install) => Head {
            chip: "已安装",
            active: true,
            meta: if install.version.is_empty() {
                String::new()
            } else {
                format!("版本 {}", install.version)
            },
        },
        InstallView::Failed(_) => Head {
            chip: "未通过核验",
            active: false,
            meta: String::new(),
        },
        InstallView::Loading => Head {
            chip: "检测中",
            active: false,
            meta: String::new(),
        },
        InstallView::Missing => Head {
            chip: "未找到",
            active: false,
            meta: String::new(),
        },
    }
}

#[derive(Clone, Copy)]
enum Act {
    OAuth,
    Save,
    Open,
    PickDesktop,
    PickCli,
    Add,
    Page(MiniMaxPage),
    Guide,
}

struct ActionButton {
    label: String,
    kind: BtnKind,
    enabled: bool,
    act: Act,
}

fn emit(act: Act, id: PlatformId, target: &Target, events: &mut Vec<UiEvent>) {
    match act {
        Act::OAuth => events.push(UiEvent::MiniMaxOAuth(id)),
        Act::Save => events.push(UiEvent::Action(ID_IMPORT, target.clone())),
        Act::Open => events.push(UiEvent::Action(actions::ID_MINIMAX_OPEN, target.clone())),
        Act::PickDesktop => events.push(UiEvent::Action(
            actions::ID_MINIMAX_PICK_DESKTOP,
            target.clone(),
        )),
        Act::PickCli => events.push(UiEvent::Action(
            actions::ID_MINIMAX_PICK_CLI,
            target.clone(),
        )),
        Act::Add => events.push(UiEvent::Action(ID_ADD, target.clone())),
        Act::Page(page) => events.push(UiEvent::MiniMaxPage(id, page)),
        Act::Guide => events.push(UiEvent::Action(ID_OFFICIAL_GUIDE, target.clone())),
    }
}

fn select_action(a: &Actions) -> u32 {
    if a.switch_close {
        actions::ID_SWITCH_CLOSE
    } else {
        ID_SWITCH
    }
}

/// 标题旁的小状态标签：圆点 + 文字，圆形只作装饰，含义由文字承担。
fn chip(ui: &mut Ui, p: &Palette, fonts: Fonts, text: &str, active: bool) {
    let ink = if active {
        p.accent.color32()
    } else {
        p.secondary.color32()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), fonts.regular(t::CAPTION.size), ink);
    let width = 27.0 + galley.size().x;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let fill = if active {
        p.selected.color32()
    } else {
        p.hover.color32()
    };
    ui.painter().rect_filled(rect, t::RADIUS - 2, fill);
    ui.painter()
        .circle_filled(pos2(rect.left() + 11.0, rect.center().y), 3.0, ink);
    ui.painter().galley(
        pos2(rect.left() + 19.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
}

fn draw_action(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    item: &ActionButton,
    id: PlatformId,
    target: &Target,
    events: &mut Vec<UiEvent>,
) {
    let resp = widgets::button(ui, p, fonts, &item.label, item.kind, item.enabled);
    if widgets::activated(ui, &resp) {
        emit(item.act, id, target, events);
    }
}

/// 模块标题行：图标 + 标题 + 状态标签 + 版本；操作按钮宽窗靠右、窄窗折到下一行。
#[allow(clippy::too_many_arguments)]
fn section_head(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    icon: ModuleIcon,
    title: &str,
    head: &Head,
    narrow: bool,
    items: &[ActionButton],
    id: PlatformId,
    target: &Target,
    events: &mut Vec<UiEvent>,
) {
    let title_row = |ui: &mut Ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        module_icon(ui, icon, rect.center(), p.secondary.color32());
        ui.label(widgets::rich(
            title,
            fonts.strong(t::BODY.size),
            p.text.color32(),
        ));
        chip(ui, p, fonts, head.chip, head.active);
        if !head.meta.is_empty() {
            ui.label(widgets::rich(
                head.meta.clone(),
                fonts.regular(t::CAPTION.size),
                p.secondary.color32(),
            ));
        }
    };
    if narrow {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[2];
            title_row(ui);
        });
        if !items.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(t::SPACE[2], t::SPACE[2]);
                for item in items {
                    draw_action(ui, p, fonts, item, id, target, events);
                }
            });
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t::SPACE[2];
        title_row(ui);
        if !items.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                for item in items.iter().rev() {
                    draw_action(ui, p, fonts, item, id, target, events);
                }
            });
        }
    });
}

/// 提示文字与官方链接：宽窗同一行（提示在左、链接靠右），窄窗上下排列。
#[allow(clippy::too_many_arguments)]
fn hint_and_links(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    hint: &str,
    links: &[ActionButton],
    narrow: bool,
    id: PlatformId,
    target: &Target,
    events: &mut Vec<UiEvent>,
) {
    let ink = p.secondary.color32();
    if narrow {
        ui.add_space(2.0);
        let width = ui.available_width();
        let galley = wrapped(ui, hint, fonts.regular(t::CAPTION.size), ink, width);
        let (rect, resp) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, hint));
        ui.painter().galley(rect.left_top(), galley, ink);
        if !links.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[1];
                for item in links {
                    let resp = widgets::link_button(ui, p, fonts, &item.label, item.enabled);
                    if widgets::activated(ui, &resp) {
                        emit(item.act, id, target, events);
                    }
                }
            });
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t::SPACE[1];
            for item in links.iter().rev() {
                let resp = widgets::link_button(ui, p, fonts, &item.label, item.enabled);
                if widgets::activated(ui, &resp) {
                    emit(item.act, id, target, events);
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let width = ui.available_width();
                if width < 8.0 {
                    return;
                }
                let galley = widgets::elided(ui, hint, fonts.regular(t::CAPTION.size), ink, width);
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
                resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, hint));
                if galley.elided {
                    resp.on_hover_text(hint);
                }
                ui.painter().galley(
                    pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
                    galley,
                    ink,
                );
            });
        });
    });
}

/// 空态与进行中提示的浅底块，和模块标题、操作按钮组成完整的一节。
fn empty_state(ui: &mut Ui, p: &Palette, fonts: Fonts, icon: ModuleIcon, text: &str) {
    let width = ui.available_width();
    let text_left = 14.0 + 18.0 + 10.0;
    let max_text = (width - text_left - 14.0).max(40.0);
    let galley = wrapped(
        ui,
        text,
        fonts.regular(t::CAPTION.size),
        p.secondary.color32(),
        max_text,
    );
    let height = galley.size().y.max(18.0) + 24.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter()
        .rect_filled(rect, t::RADIUS, p.canvas.color32());
    module_icon(
        ui,
        icon,
        pos2(rect.left() + 14.0 + 9.0, rect.center().y),
        p.secondary.color32(),
    );
    ui.painter().galley(
        pos2(
            rect.left() + text_left,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        p.secondary.color32(),
    );
}

/// 列表表头与主列表同一套列：左侧名称计数，右侧额度列与今日签到列（窄窗合并）。
#[allow(clippy::too_many_arguments)]
fn list_head(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    wb: &Workbench,
    id: PlatformId,
    ui_state: &UiState,
    events: &mut Vec<UiEvent>,
    row_mode: Mode,
    count: usize,
) {
    let width = ui.available_width();
    let col = columns(0.0, width, row_mode, true);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let cy = rect.center().y;
    let ink = p.secondary.color32();
    let what = if row_mode == Mode::Profiles {
        "本机配置"
    } else {
        "桌面账号"
    };
    widgets::label_at(
        ui,
        pos2(rect.left() + 8.0, cy),
        Align2::LEFT_CENTER,
        &format!("{what}  {count}"),
        fonts.regular(t::CAPTION.size),
        ink,
    );
    // 与主列表共用一键领取入口；CLI 配置没有签到，不显示。
    if row_mode == Mode::Accounts && Workbench::supports_claim_all(id) {
        let interactive =
            ui_state.menu.is_none() && ui_state.modal.is_none() && ui_state.drag.is_none();
        if super::super::claim_button::show(ui, p, fonts, wb, rect, interactive) {
            events.push(UiEvent::ClaimAll(id));
        }
    }
    let value_label = if row_mode == Mode::Profiles {
        "上次打开"
    } else if col.narrow {
        "额度 / 签到"
    } else {
        "额度"
    };
    widgets::label_at(
        ui,
        pos2(rect.left() + col.value_right, cy),
        Align2::RIGHT_CENTER,
        value_label,
        fonts.regular(t::CAPTION.size),
        ink,
    );
    if let Some(right) = col.check_right {
        widgets::label_at(
            ui,
            pos2(rect.left() + right, cy),
            Align2::RIGHT_CENTER,
            "今日签到",
            fonts.regular(t::CAPTION.size),
            ink,
        );
    }
    widgets::rule(ui, p, width);
}

/// 账号行与主列表同一套列布局：左侧名称与说明（当前使用 / 详情），
/// 右侧额度（上方数值、下方最近查询时间）与今日签到；窄窗时签到叠在额度下方。
#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    row: Rect,
    st: &PlatformState,
    row_mode: Mode,
    account: &Account,
    selected: bool,
    hovered: bool,
    grip: bool,
    focused: bool,
    separate: bool,
    proxy_badge: Option<&'static str>,
    frozen: bool,
) {
    let col = columns(row.left(), row.width(), row_mode, true);
    let painter = ui.painter().clone();
    let status = st.statuses.get(&account.id);
    let busy = st.busy.get(&account.id).copied();
    let cy = row.center().y;
    if selected {
        painter.rect_filled(row, 0.0, p.selected.color32());
        painter.rect_filled(
            Rect::from_min_size(
                pos2(row.left() + 4.0, row.top() + 12.0),
                vec2(3.0, (row.height() - 24.0).max(12.0)),
            ),
            2.0,
            p.accent.color32(),
        );
    } else {
        if hovered {
            painter.rect_filled(row, 0.0, p.hover.color32());
        } else {
            painter.rect_filled(row, 0.0, p.surface.color32());
        }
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
    if focused {
        painter.rect_stroke(
            row.shrink(1.0),
            0.0,
            Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
            egui::StrokeKind::Inside,
        );
    }
    if grip {
        for dy in [-4.0, 0.0, 4.0] {
            for dx in [12.0, 17.0] {
                painter.rect_filled(
                    Rect::from_center_size(pos2(row.left() + dx, cy + dy), vec2(2.0, 2.0)),
                    0.0,
                    p.secondary.color32(),
                );
            }
        }
    }

    // 右侧列与主列表同位置；额度文字过长时向左让出空间，名称仍优先保留。
    let mut name_right = col.name_right;
    if row_mode == Mode::Profiles {
        let value_w = (col.value_right - col.name_right).max(20.0);
        let when = view::last_opened(account);
        let when_galley = widgets::elided(
            ui,
            &when,
            fonts.regular(t::BODY.size),
            p.secondary.color32(),
            value_w,
        );
        painter.galley(
            pos2(
                col.value_right - when_galley.size().x,
                cy - when_galley.size().y / 2.0,
            ),
            when_galley,
            p.secondary.color32(),
        );
    } else {
        let (text, ink) = match super::inline_usage(Mode::Accounts, account, status) {
            Some(usage) => (
                view::usage_lines(usage, std::time::SystemTime::now()).join(" · "),
                p.text.color32(),
            ),
            None => {
                let (amount, kind) = view::credits(status);
                let ink = if kind == NoticeKind::Info {
                    p.text.color32()
                } else {
                    view::color(kind, p).color32()
                };
                (amount, ink)
            }
        };
        let value_font = if col.narrow {
            fonts.regular(t::CAPTION.size)
        } else {
            fonts.strong(t::BODY.size)
        };
        let val_max = if col.narrow {
            (col.value_right - col.name_left - 84.0).max(70.0)
        } else {
            (col.value_right - col.name_left - 140.0).max(120.0)
        };
        let value = widgets::elided(ui, &text, value_font, ink, val_max);
        let value_left = col.value_right - value.size().x;
        name_right = name_right.min(value_left - 12.0);
        let when = view::credits_time(status);
        if col.narrow {
            painter.galley(
                pos2(value_left, cy - 8.0 - value.size().y / 2.0),
                value,
                ink,
            );
        } else {
            let show_time = !when.is_empty();
            let value_cy = if show_time { cy - 8.0 } else { cy };
            painter.galley(
                pos2(value_left, value_cy - value.size().y / 2.0),
                value,
                ink,
            );
            if show_time {
                widgets::label_at(
                    ui,
                    pos2(col.value_right, cy + 12.0),
                    Align2::RIGHT_CENTER,
                    &when,
                    fonts.regular(t::CAPTION.size),
                    p.secondary.color32(),
                );
            }
        }
        let checkin = view::checkin(status);
        let checkin_ink = if checkin == "可领取" {
            p.accent.color32()
        } else {
            p.secondary.color32()
        };
        let checkin_font = if col.narrow {
            fonts.regular(t::CAPTION.size)
        } else {
            fonts.regular(t::BODY.size)
        };
        let checkin_galley = painter.layout_no_wrap(checkin.to_owned(), checkin_font, checkin_ink);
        let (x, y) = if col.narrow {
            (col.value_right, cy + 12.0)
        } else {
            (col.check_right.unwrap_or(col.value_right), cy)
        };
        painter.galley(
            pos2(
                x - checkin_galley.size().x,
                y - checkin_galley.size().y / 2.0,
            ),
            checkin_galley,
            checkin_ink,
        );
    }

    let marked = account.current && row_mode == Mode::Accounts;
    let desc = match busy {
        Some(op) => view::busy(op).to_string(),
        None if frozen && status.is_none() => {
            let detail = view::detail(account);
            if detail.is_empty() {
                "已冻结，未自动刷新".to_owned()
            } else {
                detail
            }
        }
        None => view::detail(account),
    };
    let name_cy = cy - 10.0;
    let name_w = (name_right - col.name_left).max(20.0);
    let name_font = if selected {
        fonts.strong(t::BODY.size)
    } else {
        fonts.regular(t::BODY.size)
    };
    // 「当前使用」与网络出口徽标紧贴名称右侧；空间不够时整块不画，由下方说明行退回完整写法。
    let mut badges: Vec<&str> = Vec::new();
    if marked {
        badges.push("当前使用");
    }
    if frozen {
        badges.push("已冻结");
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
    let badge_fits = !badges.is_empty() && name_w >= badges_width + 8.0 + 28.0;
    let name_limit = if badge_fits {
        (name_w - badges_width - 8.0).max(24.0)
    } else {
        name_w
    };
    let name = widgets::elided(
        ui,
        view::label(account),
        name_font,
        p.text.color32(),
        name_limit,
    );
    let name_width = name.size().x;
    painter.galley(
        pos2(col.name_left, name_cy - name.size().y / 2.0),
        name,
        p.text.color32(),
    );
    let badge_shown = badge_fits
        && col.name_left + name_width + 8.0 + badges_width <= col.name_left + name_w + 0.5;
    if badge_shown {
        let mut x = col.name_left + name_width + 8.0;
        for (text, width) in badges.iter().zip(badge_widths.iter()) {
            widgets::badge(ui, p, fonts, pos2(x, name_cy - 10.0), text, selected);
            x += width + 8.0;
        }
    }
    // 有徽标时说明行只放详情/忙碌原因；徽标放不下时说明行回到完整写法。
    let desc = if !badges.is_empty() && !badge_shown {
        let prefix = badges.join(" · ");
        if desc.is_empty() {
            prefix
        } else {
            format!("{prefix} · {desc}")
        }
    } else {
        desc
    };
    if !desc.is_empty() {
        let ink = if marked {
            p.accent.color32()
        } else {
            p.secondary.color32()
        };
        let desc_galley = widgets::elided(ui, &desc, fonts.regular(t::CAPTION.size), ink, name_w);
        painter.galley(
            pos2(col.name_left, cy + 11.0 - desc_galley.size().y / 2.0),
            desc_galley,
            ink,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn row_list(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    wb: &Workbench,
    st: &PlatformState,
    rows: &[&Account],
    row_mode: Mode,
    row_h: f32,
    id: PlatformId,
    _target: &Target,
    ui_state: &mut UiState,
    events: &mut Vec<UiEvent>,
    allow_reorder: bool,
) {
    let width = ui.available_width();
    list_head(ui, p, fonts, wb, id, ui_state, events, row_mode, rows.len());

    let mut row_ids = Vec::new();
    let mut row_rects: Vec<Rect> = Vec::new();
    let mut focused: Option<usize> = None;
    let can_reorder = allow_reorder && wb.can_reorder();
    let grip_press = allow_reorder && ui_state.drag.is_some();
    let pointer = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed()));
    let mut press_grip: Option<(usize, Pos2)> = None;
    for (i, account) in rows.iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
        row_rects.push(rect);
        let row_id = ui.make_persistent_id(("mm-row", id, &account.id));
        let resp = ui.interact(rect, row_id, Sense::click());
        let selected = st.selected.as_deref() == Some(account.id.as_str());
        let accessible = view::accessible_row(
            row_mode,
            account,
            st.statuses.get(&account.id),
            st.busy.get(&account.id).copied(),
            wb.is_frozen(id, &account.id),
        );
        resp.widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, &accessible));
        // 额度查询失败时把原因透到悬停提示里（行内只显示读数或“暂不可用”）。
        let resp = match view::credits_failure_tip(st.statuses.get(&account.id)) {
            Some(tip) => resp.on_hover_text(tip),
            None => resp,
        };
        row_ids.push(row_id);
        if resp.has_focus() {
            focused = Some(i);
        }
        let next_selected = rows
            .get(i + 1)
            .is_some_and(|next| st.selected.as_deref() == Some(next.id.as_str()));
        paint_row(
            ui,
            p,
            fonts,
            rect,
            st,
            row_mode,
            account,
            selected,
            resp.hovered() && !grip_press,
            can_reorder,
            resp.has_focus(),
            !next_selected,
            proxy_badge(
                wb.account_proxy_route(id, &account.id),
                crate::core::settings::default_proxy_route(id),
            ),
            wb.is_frozen(id, &account.id),
        );
        let col = columns(rect.left(), rect.width(), row_mode, true);
        let menu_rect = row_menu_rect(&col, rect);
        let menu_resp = row_menu_button(
            ui,
            p,
            menu_rect,
            ui.make_persistent_id(("mm-row-menu", id, &account.id)),
        );
        let menu_open = widgets::activated(ui, &menu_resp);
        if menu_open {
            menu_resp.request_focus();
            events.push(UiEvent::SelectAccount(id, account.id.clone()));
            ui_state.menu = Some(OpenMenu {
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
            && pos.x < rect.left() + 24.0
        {
            press_grip = Some((i, pos));
        }
        if grip_press {
            continue;
        }
        let in_grip = ui.input(|i| {
            i.pointer
                .interact_pos()
                .is_some_and(|pos| can_reorder && rect.contains(pos) && pos.x < rect.left() + 24.0)
        });
        if in_grip {
            continue;
        }
        if resp.double_clicked() {
            if selected {
                let action = if row_mode == Mode::Accounts {
                    select_action(&Actions::new(id, st))
                } else {
                    ID_SWITCH
                };
                events.push(UiEvent::Action(
                    action,
                    Target {
                        platform: id,
                        account: Some((*account).clone()),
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

    if let Some((source, start)) = press_grip {
        ui_state.drag = Some(RowDrag {
            platform: id,
            keys: rows.iter().map(|account| account.id.clone()).collect(),
            source,
            start,
            moved: false,
            drop: None,
        });
    }
    // 拖拽进行中：阈值、插入线、取消与释放（与主列表同一套手势）。
    if allow_reorder {
        let mut release: Option<RowDrag> = None;
        if let Some(drag) = ui_state.drag.as_mut() {
            let still_same = drag.platform == id
                && drag.keys.len() == rows.len()
                && drag
                    .keys
                    .iter()
                    .zip(rows.iter())
                    .all(|(key, account)| *key == account.id);
            let pointer_down = ui.input(|i| i.pointer.primary_down());
            let pos = ui.input(|i| i.pointer.interact_pos());
            let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape)) || !still_same;
            if cancel {
                ui_state.drag = None;
            } else if !pointer_down {
                release = ui_state.drag.take();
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
        if let Some(drag) = ui_state.drag.as_ref()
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
    }

    if let Some(index) = focused {
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));
        if key(egui::Key::ArrowDown) && !ctrl {
            if let Some(next) = rows.get(index + 1) {
                events.push(UiEvent::SelectAccount(id, next.id.clone()));
                if let Some(next_id) = row_ids.get(index + 1) {
                    ui.ctx().memory_mut(|m| m.request_focus(*next_id));
                }
            }
        } else if key(egui::Key::ArrowUp) && !ctrl {
            if let Some(prev) = index.checked_sub(1).and_then(|i| rows.get(i)) {
                events.push(UiEvent::SelectAccount(id, prev.id.clone()));
                if let Some(prev_id) = row_ids.get(index - 1) {
                    ui.ctx().memory_mut(|m| m.request_focus(*prev_id));
                }
            }
        } else if ctrl && can_reorder && (key(egui::Key::ArrowUp) || key(egui::Key::ArrowDown)) {
            if let Some(place) = actions::move_place(wb, key(egui::Key::ArrowDown)) {
                events.push(UiEvent::Reorder(id, place));
            }
        } else if key(egui::Key::Enter)
            && !ctrl
            && let Some(account) = rows.get(index)
        {
            events.push(UiEvent::SelectAccount(id, account.id.clone()));
            let action = if row_mode == Mode::Accounts {
                select_action(&Actions::new(id, st))
            } else {
                ID_SWITCH
            };
            events.push(UiEvent::Action(
                action,
                Target {
                    platform: id,
                    account: Some((*account).clone()),
                },
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn page(
    ui: &mut Ui,
    p: &Palette,
    fonts: Fonts,
    wb: &Workbench,
    st: &PlatformState,
    ui_state: &mut UiState,
    a: &Actions,
    target: &Target,
    events: &mut Vec<UiEvent>,
    compact: bool,
    narrow: bool,
) {
    let id = target.platform;
    let unlocked = !st.minimax.busy
        && st.minimax.oauth.is_none()
        && st.global_busy.is_none()
        && st.busy.is_empty()
        && !st.accounts_loading;
    let ready = unlocked && st.accounts_error.is_none();
    let verified = st.minimax.version().is_some();
    let install_ready = wb.minimax_ready();
    let installed = matches!(st.install, InstallView::Present(_));
    let row_h = if compact { 48.0 } else { 56.0 };
    let desktop_rows: Vec<&Account> = st
        .accounts
        .iter()
        .filter(|account| account.source == AccountSource::Desktop)
        .collect();
    let cli_rows: Vec<&Account> = st
        .accounts
        .iter()
        .filter(|account| account.source == AccountSource::CliProfile)
        .collect();
    let list_height = (ui.available_height() - 96.0).max(row_h * 3.0);

    egui::ScrollArea::vertical()
        .id_salt(("minimax-sections", id))
        .auto_shrink([false, false])
        .max_height(list_height)
        .show(ui, |ui| {
            // 模块一：桌面客户端
            let mut actions = Vec::new();
            if verified {
                actions.push(ActionButton {
                    label: "添加账号".into(),
                    kind: BtnKind::Add,
                    enabled: ready && st.minimax.oauth.is_none(),
                    act: Act::OAuth,
                });
                actions.push(ActionButton {
                    label: "保存当前".into(),
                    kind: BtnKind::Secondary,
                    enabled: a.import,
                    act: Act::Save,
                });
            }
            let (open_label, open_kind, open_act) = if verified {
                (
                    "打开桌面版",
                    BtnKind::Secondary,
                    Act::Open,
                )
            } else {
                (
                    "选择桌面版",
                    BtnKind::Primary,
                    Act::PickDesktop,
                )
            };
            actions.push(ActionButton {
                label: open_label.into(),
                kind: open_kind,
                enabled: install_ready && (verified || st.accounts_error.is_none()),
                act: open_act,
            });
            section_head(
                ui,
                p,
                fonts,
                ModuleIcon::Desktop,
                "桌面客户端",
                &desktop_head(st),
                narrow,
                &actions,
                id,
                target,
                events,
            );
            let desktop_hint = if verified {
                "快照存于本机，切换前会先关闭客户端；添加账号走官方网页授权，不影响当前登录。"
            } else if st.minimax.issue.is_some() {
                "桌面版未通过核验。可重新选择官方 MiniMax Code.exe；网页与用量说明仍可打开。"
            } else {
                "未找到桌面版。可手动选择官方 MiniMax Code.exe；网页与用量说明仍可打开。"
            };
            let mut links = Vec::new();
            for page in [MiniMaxPage::Account, MiniMaxPage::UsageGuide] {
                if let Some(link_spec) = page.link(id) {
                    links.push(ActionButton {
                        label: link_spec.label.into(),
                        kind: BtnKind::Quiet,
                        enabled: !wb.guiding(),
                        act: Act::Page(page),
                    });
                }
            }
            hint_and_links(
                ui,
                p,
                fonts,
                desktop_hint,
                &links,
                narrow,
                id,
                target,
                events,
            );
            if st.accounts_loading && desktop_rows.is_empty() {
                ui.add_space(t::SPACE[2]);
                empty_state(ui, p, fonts, ModuleIcon::Desktop, "正在读取账号库…");
            } else if desktop_rows.is_empty() {
                ui.add_space(t::SPACE[2]);
                empty_state(
                    ui,
                    p,
                    fonts,
                    ModuleIcon::Desktop,
                    "还没有桌面账号：在桌面客户端登录后点「保存当前」，或点「添加账号」用官方网页授权。",
                );
            } else {
                ui.add_space(t::SPACE[1]);
                row_list(
                    ui,
                    p,
                    fonts,
                    wb,
                    st,
                    &desktop_rows,
                    Mode::Accounts,
                    row_h,
                    id,
                    target,
                    ui_state,
                    events,
                    true,
                );
            }

            ui.add_space(t::SPACE[4]);
            widgets::rule(ui, p, ui.available_width());
            ui.add_space(t::SPACE[4]);

            // 模块二：CLI 独立配置
            let mut actions = Vec::new();
            if installed {
                actions.push(ActionButton {
                    label: "添加配置".into(),
                    kind: BtnKind::Add,
                    enabled: a.add,
                    act: Act::Add,
                });
            } else {
                actions.push(ActionButton {
                    label: "选择 CLI".into(),
                    kind: BtnKind::Secondary,
                    enabled: install_ready,
                    act: Act::PickCli,
                });
                actions.push(ActionButton {
                    label: "安装说明".into(),
                    kind: BtnKind::Quiet,
                    enabled: !wb.guiding(),
                    act: Act::Guide,
                });
            }
            section_head(
                ui,
                p,
                fonts,
                ModuleIcon::Terminal,
                "CLI 独立配置",
                &cli_head(st),
                narrow,
                &actions,
                id,
                target,
                events,
            );
            if st.accounts_loading && cli_rows.is_empty() {
                ui.add_space(t::SPACE[2]);
                empty_state(ui, p, fonts, ModuleIcon::Terminal, "正在读取配置…");
            } else if cli_rows.is_empty() {
                let text = if installed {
                    "还没有独立配置：添加配置后，在官方终端完成登录。"
                } else {
                    "未找到独立 CLI：安装后可在此添加配置，桌面客户端不受影响。"
                };
                ui.add_space(t::SPACE[2]);
                empty_state(ui, p, fonts, ModuleIcon::Terminal, text);
            } else {
                ui.add_space(t::SPACE[1]);
                row_list(
                    ui,
                    p,
                    fonts,
                    wb,
                    st,
                    &cli_rows,
                    Mode::Profiles,
                    row_h,
                    id,
                    target,
                    ui_state,
                    events,
                    false,
                );
            }
        });

    // 底部操作区：左已选 / 重要提示，右 领取 · 切换或启动。
    let (msg, kind) = status(id, st, wb.order_notice());
    let important = !msg.is_empty() && !(kind == NoticeKind::Info && msg.starts_with("方向键选择"));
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
    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if !detail.is_empty() {
                // 右侧按钮宽度主按钮 + 领取约 200 DIP，左侧信息占用剩余宽度。
                let left_w = (ui.available_width() - 212.0).max(0.0);
                if left_w > 24.0 {
                    let galley = widgets::elided(
                        ui,
                        &detail,
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                        left_w,
                    );
                    let (rect, resp) = ui.allocate_exact_size(vec2(left_w, 36.0), Sense::hover());
                    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, detail.as_str()));
                    ui.painter().galley(
                        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
                        galley,
                        p.secondary.color32(),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t::SPACE[2];
                let switch =
                    widgets::button(ui, p, fonts, a.open_label, BtnKind::Primary, a.switch);
                if widgets::activated(ui, &switch) {
                    events.push(UiEvent::Action(select_action(a), target.clone()));
                }
                let desktop_selected = view::selected(st)
                    .is_some_and(|account| account.source == AccountSource::Desktop);
                if desktop_selected {
                    let claim =
                        widgets::button(ui, p, fonts, a.claim_label, BtnKind::Secondary, a.claim);
                    if widgets::activated(ui, &claim) {
                        events.push(UiEvent::Action(ID_CLAIM, target.clone()));
                    }
                }
            });
        });
        if important {
            ui.add_space(t::SPACE[1]);
            let ink = view::color(kind, p).color32();
            let width = ui.available_width();
            let galley = widgets::elided(ui, &msg, fonts.regular(t::CAPTION.size), ink, width);
            let (rect, resp) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
            resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, msg.as_str()));
            ui.painter().galley(
                pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
                galley,
                ink,
            );
        }
        ui.add_space(t::SPACE[3]);
        widgets::rule(ui, p, ui.available_width());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::types::JobResult,
        core::{
            model::{Edition, PlatformKind},
            platform::{Installation, PlatformError},
        },
    };
    use egui::{Context, Event, Modifiers, PointerButton, RawInput, Shape};

    fn position(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(x) if x.galley.job.text == label => Some(x.pos + x.galley.size() * 0.5),
            Shape::Vec(xs) => xs.iter().find_map(|s| position(s, label)),
            _ => None,
        }
    }

    #[test]
    fn native_page_actions_are_independent_and_follow_displayed_edition() {
        for edition in [Edition::China, Edition::International] {
            for width in [360., 920.] {
                for (desktop, cli) in [(false, false), (true, false), (false, true), (true, true)] {
                    let id = PlatformId::new(PlatformKind::MiniMax, edition);
                    let mut wb = Workbench::new([id]);
                    let req = wb.refresh()[0].request();
                    if desktop {
                        crate::app::minimax::stage_fixture(&mut wb, id, req);
                    }
                    wb.apply(
                        id,
                        JobResult::Refreshed {
                            request: req,
                            installation: if cli {
                                Ok(Installation {
                                    version: "fixture".into(),
                                    running: false,
                                })
                            } else {
                                Err(PlatformError::NotInstalled)
                            },
                            accounts: Ok(vec![]),
                        },
                    );
                    let ctx = Context::default();
                    let mut state = UiState::new(&ctx);
                    let mut frame = |input: Vec<Event>| {
                        let mut emitted = Vec::new();
                        let raw = RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                            events: input,
                            ..Default::default()
                        };
                        let mut out = ctx.run_ui(raw, |ui| {
                            central(
                                ui,
                                &t::LIGHT,
                                &wb,
                                &mut state,
                                &mut emitted,
                                width > 800.,
                                width < 500.,
                            )
                        });
                        out.textures_delta.clear();
                        (out, emitted)
                    };
                    let (base, idle) = frame(vec![]);
                    assert!(idle.is_empty());
                    let find =
                        |label: &str| base.shapes.iter().find_map(|s| position(&s.shape, label));
                    assert!(find("领取积分").is_none());
                    let mut expected = vec!["网页账号", "用量说明"];
                    expected.push(if desktop {
                        "打开桌面版"
                    } else {
                        "选择桌面版"
                    });
                    expected.push(if cli { "添加配置" } else { "选择 CLI" });
                    if desktop {
                        expected.push("添加账号");
                        expected.push("保存当前");
                    }
                    if !cli {
                        expected.push("安装说明");
                    }
                    for label in expected {
                        let pos =
                            find(label).unwrap_or_else(|| panic!("missing {label} at {width}"));
                        assert!(pos.x >= 0. && pos.x < width && pos.y >= 0. && pos.y < 620.);
                        let button = |pressed| Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        };
                        frame(vec![Event::PointerMoved(pos), button(true)]);
                        let (_, evt) = frame(vec![button(false)]);
                        match label {
                            "网页账号" => assert!(
                                matches!(evt.as_slice(),[UiEvent::MiniMaxPage(p,MiniMaxPage::Account)] if *p==id)
                            ),
                            "用量说明" => assert!(
                                matches!(evt.as_slice(),[UiEvent::MiniMaxPage(p,MiniMaxPage::UsageGuide)] if *p==id)
                            ),
                            "添加账号" => assert!(
                                matches!(evt.as_slice(),[UiEvent::MiniMaxOAuth(p)] if *p==id)
                            ),
                            "保存当前" => assert!(
                                matches!(evt.as_slice(),[UiEvent::Action(a,_)] if *a==ID_IMPORT)
                            ),
                            _ => {
                                let expected = match label {
                                    "打开桌面版" => actions::ID_MINIMAX_OPEN,
                                    "选择桌面版" => actions::ID_MINIMAX_PICK_DESKTOP,
                                    "添加配置" => ID_ADD,
                                    "选择 CLI" => actions::ID_MINIMAX_PICK_CLI,
                                    _ => ID_OFFICIAL_GUIDE,
                                };
                                assert!(
                                    matches!(evt.as_slice(),[UiEvent::Action(a,t)] if *a==expected && t.platform==id),
                                    "{label}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn desktop_and_cli_rows_follow_shared_account_columns() {
        use crate::{
            app::types::Command,
            core::model::{CheckinState, CreditsState, Usage},
        };
        use std::time::{Duration, SystemTime};
        for width in [360., 920.] {
            let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
            let mut wb = Workbench::new([id]);
            let req = wb.refresh()[0].request();
            crate::app::minimax::stage_fixture(&mut wb, id, req);
            let followups = wb.apply(
                id,
                JobResult::Refreshed {
                    request: req,
                    installation: Err(PlatformError::NotInstalled),
                    accounts: Ok(vec![
                        Account {
                            id: "desk-a".into(),
                            label: "橙天赪".into(),
                            detail: String::new(),
                            current: true,
                            last_started_at: None,
                            source: AccountSource::Desktop,
                            auth_platform: None,
                        },
                        Account {
                            id: "cli-a".into(),
                            label: "终端配置".into(),
                            detail: String::new(),
                            current: false,
                            last_started_at: None,
                            source: AccountSource::CliProfile,
                            auth_platform: None,
                        },
                    ]),
                },
            );
            let now = SystemTime::now();
            for command in followups {
                if let Command::Status {
                    request,
                    account_id,
                    ..
                } = command
                {
                    wb.apply(
                        id,
                        JobResult::Status {
                            request,
                            account_id,
                            credits: Ok(CreditsState::Usage(Usage {
                                lines: vec!["5小时剩 55%".into(), "积分 3999.58".into()],
                                windows: Vec::new(),
                                observed_at: now,
                                valid_until: now + Duration::from_secs(3600),
                                exhausted: false,
                            })),
                            checkin: Ok(CheckinState::Claimed),
                            offers: Ok(Vec::new()),
                        },
                    );
                }
            }
            let ctx = Context::default();
            let mut state = UiState::new(&ctx);
            let mut frame = |input: Vec<Event>| {
                let mut emitted = Vec::new();
                let raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                    events: input,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    central(
                        ui,
                        &t::LIGHT,
                        &wb,
                        &mut state,
                        &mut emitted,
                        width > 800.,
                        width < 500.,
                    );
                });
                out.textures_delta.clear();
                (out, emitted)
            };
            let (base, idle) = frame(vec![]);
            assert!(idle.is_empty());
            for label in [
                "橙天赪",
                "当前使用",
                "已领取",
                "5小时剩 55% · 积分 3999.58",
                "终端配置",
                "暂无记录",
            ] {
                let pos = base
                    .shapes
                    .iter()
                    .find_map(|s| position(&s.shape, label))
                    .unwrap_or_else(|| panic!("missing {label} at {width}"));
                assert!(
                    pos.x >= 0. && pos.x < width && pos.y >= 0. && pos.y < 620.,
                    "{label} 越界：{pos:?}（宽 {width}）"
                );
            }
            // 桌面账号表头提供一键领取；点击只发出事件，不在帧内执行 I/O。
            let pos = base
                .shapes
                .iter()
                .find_map(|s| position(&s.shape, "一键领取"))
                .unwrap_or_else(|| panic!("missing 一键领取 at {width}"));
            assert!(pos.x >= 0. && pos.x < width && pos.y >= 0. && pos.y < 620.);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), button(true)]);
            let (_, evt) = frame(vec![button(false)]);
            assert!(
                matches!(evt.as_slice(), [UiEvent::ClaimAll(p)] if *p == id),
                "点击一键领取未发出 ClaimAll 事件"
            );
        }
    }
}
