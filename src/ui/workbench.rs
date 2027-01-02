//! 主窗口界面状态与事件分发：只读应用状态渲染，收集用户意图后再修改应用状态。

use super::{
    actions::{self, Actions, Confirmation, Target},
    analysis_page, auto_claim_page, board, capability, codex_config_page, dialogs, menu,
    proxy_page, schedule_dialog, settings_page, system, theme,
    theme::Fonts,
    tokens::{self as t, Palette},
    view::{self, Mode},
    widgets::{self, BtnKind},
};
use crate::{
    app::{App, Workbench, official},
    core::{
        model::{AccountSource, PlatformId, PlatformKind},
        window_drag::{Edge, WindowDrag},
    },
};
use eframe::egui::{
    self, Align, Align2, Frame, Key, Layout, Margin, Pos2, Rect, Role, Sense, TextureHandle,
    TextureOptions, Ui, ViewportCommand, WidgetInfo, pos2, vec2,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MenuKind {
    Installation,
    Picker,
    Manage,
    /// 主界面底部「更多」打开的菜单：只放平台级全局操作与设置，不针对某个账号。
    PlatformMore,
    /// 单个账号行最右侧「…」打开的菜单，`account_id` 指明操作对象。
    Account,
}

/// 与具体平台无关的顶层工具页面。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ToolPage {
    Overview,
    AutoClaim,
    Analysis,
    Proxy,
    Settings,
    /// 仅 Codex 分组下的专用配置页（保留会话、自动预热等）。
    CodexConfig,
}

pub(crate) struct OpenMenu {
    pub kind: MenuKind,
    pub state: menu::State,
    /// 账号行菜单对应的账号 ID；其他类型菜单为 None。
    pub account_id: Option<String>,
}

#[derive(Clone)]
pub(crate) enum Modal {
    Confirm {
        conf: Confirmation,
        focus: bool,
    },
    ClaimPlan {
        platform: PlatformId,
        account_id: String,
        account_label: String,
        offers: Vec<crate::core::model::ClaimOffer>,
        focus: bool,
    },
    Rename {
        target: Target,
        text: String,
        focus: bool,
    },
    ApiAccount {
        platform: PlatformId,
        label: String,
        base_url: String,
        api_key: String,
        model: String,
        focus: bool,
    },
}

pub(crate) struct RowDrag {
    pub platform: PlatformId,
    pub keys: Vec<String>,
    pub source: usize,
    pub start: Pos2,
    pub moved: bool,
    pub drop: Option<(usize, bool)>,
}

#[derive(Clone)]
pub(crate) enum UiEvent {
    SelectPlatform(PlatformId),
    SelectAccount(PlatformId, String),
    ToggleCodexNav,
    ClaimAll(PlatformId),
    ClaimChoose(PlatformId, String, String),
    CodexUsage(PlatformId, String),
    CodexDesktop(PlatformId),
    MiniMaxPage(PlatformId, official::MiniMaxPage),
    MiniMaxOAuth(PlatformId),
    MiniMaxOAuthCancel(PlatformId),
    MiniMaxOAuthOpen(PlatformId),
    OAuthOpen(PlatformId),
    OAuthCancel(PlatformId),
    OAuthSubmit(PlatformId, String),
    UseResetCredit(PlatformId, String, String),
    CloseResetCards(PlatformId),
    ApiAccountSubmit(PlatformId, String, String, String, String),
    SelectTool(ToolPage),
    SetTheme(crate::core::settings::ThemeChoice),
    SetMaskContacts(bool),
    SetWorkbuddyPreserveSessions(bool),
    SetCodexPreserveSessions(bool),
    SetCodexAutoWarmup(bool),
    SetCodexAutoWarmupSchedule(bool),
    SetCodexAutoWarmupTime(bool, String),
    ToggleCodexAutoWarmupAccount(String),
    SetCodexResetEnabled(bool),
    SetCodexResetMinutes(u64),
    ToggleCodexResetAccount(String),
    RefreshAnalysis,
    RefreshOverview,
    SetBudget(u32),
    SetPrice(String, Option<[u64; 3]>),
    ExportUsage,
    ViewAccount(PlatformId, String),
    SetQuotaAlert(u8),
    ProxyStart,
    ProxyStop,
    ProxySetStrategy(&'static str),
    ProxyNewKey,
    ProxySetPort(u16),
    Action(u32, Target),
    Reorder(PlatformId, crate::app::Place),
    Confirm(Confirmation),
    RenameCommit(Target, String),
    CloseHistory,
    SetReminders(bool),
    SetReminderTime(String),
    ProxyToggleAccount(String),
    SetAutostart(bool),
    BackupExportBegin,
    BackupImportBegin,
    BackupExport(String),
    BackupUnlock(String),
    BackupRestore,
    BackupClose,
    BindAsk(crate::app::bindings::Target, bool),
    BindConfirm(bool),
    TunnelPick,
    TunnelAsk,
    TunnelConfirm(bool),
    TunnelStop,
    CheckUpdate,
    SetAutoCheckUpdate(bool),
    OpenUpdatePage,
    ScheduleAdd,
    ScheduleEdit(String),
    ScheduleSave,
    ScheduleToggle(String, bool),
    ScheduleRunNow(String),
    ScheduleDeleteAsk(String, String),
    ScheduleDeleteConfirm(String),
    ScheduleClearHistory,
    ScheduleModalClose,
}

pub(crate) struct UiState {
    pub(crate) fonts: Fonts,
    icon: Option<TextureHandle>,
    brand: Option<TextureHandle>,
    pub(crate) menu: Option<OpenMenu>,
    /// 独立弹窗菜单关闭后主窗口会重新收到焦点；这之前的短窗口内不把这次焦点返回当作从客户端切回。
    pub(crate) menu_focus_guard: Option<std::time::Instant>,
    pub(crate) modal: Option<Modal>,
    pub(crate) drag: Option<RowDrag>,
    /// 左侧栏 Codex 分组是否展开（账号 / 配置 / 分析 / API 反代）。
    pub(super) codex_nav_expanded: bool,
    pub(crate) oauth_input: String,
    pub(crate) tool: Option<ToolPage>,
    overview: super::overview_page::State,
    analysis: analysis_page::State,
    proxy_port_text: String,
    proxy_port_synced: bool,
    schedule_modal: Option<schedule_dialog::ModalState>,
    schedule_notice: Option<String>,
    schedule_history_expanded: bool,
    last_poll: std::time::Instant,
    /// 主窗口句柄（0 表示未知）：标题栏拖动与贴边缩放直接向它投递系统消息。
    hwnd: isize,
    frame_drag: WindowDrag,
}

impl UiState {
    pub(crate) fn new(ctx: &egui::Context) -> Self {
        let fonts = theme::install_fonts(ctx);
        let icon = load_texture(
            ctx,
            "perch-mascot",
            include_bytes!("../../assets/perch.png"),
        );
        // 标题栏只画 24 DIP：用 96 px 小尺寸专稿，避免把 768 px 大图直接缩小后糊成一团。
        let brand = load_texture(
            ctx,
            "perch-brand",
            include_bytes!("../../assets/perch-small.png"),
        );
        Self {
            fonts,
            icon,
            brand,
            menu: None,
            menu_focus_guard: None,
            modal: None,
            drag: None,
            codex_nav_expanded: true,
            oauth_input: String::new(),
            tool: Some(ToolPage::Overview),
            overview: Default::default(),
            analysis: Default::default(),
            proxy_port_text: String::new(),
            proxy_port_synced: false,
            schedule_modal: None,
            schedule_notice: None,
            schedule_history_expanded: false,
            last_poll: std::time::Instant::now(),
            hwnd: 0,
            frame_drag: WindowDrag::default(),
        }
    }

    /// 登记主窗口句柄，供自绘标题栏的原生拖动 / 缩放使用。
    pub(crate) fn attach_window(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
    }

    pub(crate) fn icon_id(&self) -> Option<egui::TextureId> {
        self.icon.as_ref().map(TextureHandle::id)
    }

    pub(crate) fn brand_id(&self) -> Option<egui::TextureId> {
        self.brand.as_ref().map(TextureHandle::id)
    }

    pub(crate) fn show(&mut self, app: &mut App, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // 原生移动 / 缩放循环会吞掉左键松开：左键已抬而 egui 仍认为按着时补发一次释放。
        if self
            .frame_drag
            .sync(self.hwnd, ctx.input(|i| i.pointer.primary_down()))
        {
            ctx.request_repaint();
        }
        // 用户可在设置里固定浅色 / 深色；跟随系统时按系统应用主题解析，高对比度优先。
        let choice = match app.theme_preference() {
            crate::core::settings::ThemeChoice::System => t::Theme::System,
            crate::core::settings::ThemeChoice::Light => t::Theme::Light,
            crate::core::settings::ThemeChoice::Dark => t::Theme::Dark,
        };
        let system_dark = ctx
            .system_theme()
            .map_or_else(system::apps_dark, |theme| theme == egui::Theme::Dark);
        let dark = match choice {
            t::Theme::System => system_dark,
            t::Theme::Light => false,
            t::Theme::Dark => true,
        };
        // 系统主题、高对比度与动画开关每秒重读一次；appearance 按主题选择比对缓存。
        let polled = self.last_poll.elapsed() >= std::time::Duration::from_secs(1);
        if polled {
            self.last_poll = std::time::Instant::now();
            system::refresh();
        }
        let p = system::appearance(choice).palette;
        theme::apply(&ctx, &p, dark, self.fonts);
        let oauth_active = app.workbench().active_state().is_some_and(|state| {
            state.minimax.oauth().is_some() || state.oauth.is_some() || state.reset_cards.open
        });
        if self.modal.is_none()
            && self.schedule_modal.is_none()
            && self.menu.is_none()
            && !oauth_active
            && let Some(edge) = resize_edge(&ctx)
        {
            self.frame_drag.resize(self.hwnd, edge);
        }
        let mut events: Vec<UiEvent> = Vec::new();
        // 菜单打开时先消费导航/确认键，避免仍持有焦点的背景按钮先抢到 Enter/空格。
        let menu_keys = if self.menu.is_some() {
            let mut keys = menu::Keys::default();
            ctx.input_mut(|i| {
                keys.escape = i.consume_key(egui::Modifiers::NONE, Key::Escape);
                keys.enter = i.consume_key(egui::Modifiers::NONE, Key::Enter);
                keys.space = i.consume_key(egui::Modifiers::NONE, Key::Space);
                keys.up = i.consume_key(egui::Modifiers::NONE, Key::ArrowUp);
                keys.down = i.consume_key(egui::Modifiers::NONE, Key::ArrowDown);
                keys.left = i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft);
                keys.right = i.consume_key(egui::Modifiers::NONE, Key::ArrowRight);
                keys.home = i.consume_key(egui::Modifiers::NONE, Key::Home);
                keys.end = i.consume_key(egui::Modifiers::NONE, Key::End);
            });
            keys
        } else {
            menu::Keys::default()
        };
        // 反代页显示期间读取 Codex 配置的绑定状态；快照在下面以只读方式传给页面。
        let on_proxy = self.tool == Some(ToolPage::Proxy);
        // 普通额度倒计时只显示到分钟，授权码过期时间显示到秒。
        ctx.request_repaint_after(std::time::Duration::from_secs(if oauth_active {
            1
        } else {
            60
        }));
        if on_proxy {
            app.request_bindings();
        }
        let fresh_bind_focus = app.take_bind_focus();
        // 公网隧道的快照每帧取一次：阶段由后台线程推进，没有事件可等。
        let fresh_tunnel_focus = app.take_tunnel_focus();
        let tunnel_view = on_proxy.then(|| app.tunnel_view());
        let bind_snapshot = on_proxy.then(|| app.bindings_view()).flatten();
        {
            let wb = app.workbench();
            let screen = ctx.content_rect();
            let wide = rail_visible(screen.width(), screen.height());
            let compact = screen.width() < 640.0 || screen.height() < 480.0;
            let margin = if compact { 16 } else { 24 };
            // 顶部留白与侧栏首行（标题栏下 10 DIP、行高 40 DIP）对齐：内容首行高 36 DIP，
            // 取 12 DIP 时两者中线同在标题栏下 30 DIP，页面标题不再比左侧导航低一截。
            let top = if compact { 8 } else { 12 };
            let tool_page = self.tool;
            egui::Panel::top("perch-titlebar")
                .exact_size(t::TITLEBAR)
                .show_separator_line(false)
                .frame(Frame::new().fill(p.surface.color32()))
                .show(ui, |ui| self.titlebar(ui, &p, wide));
            let schedule_enabled = app.scheduler_enabled_count();
            let update_latest = app.update_available().map(str::to_owned);
            if wide {
                egui::Panel::left("perch-rail")
                    .exact_size(t::RAIL_WIDTH)
                    .resizable(false)
                    .frame(Frame::new().fill(p.canvas.color32()))
                    .show(ui, |ui| {
                        self.rail(
                            ui,
                            &p,
                            wb,
                            tool_page,
                            schedule_enabled,
                            update_latest.as_deref(),
                            &mut events,
                        )
                    });
            }
            egui::CentralPanel::no_frame()
                .frame(Frame::new().fill(p.surface.color32()).inner_margin(Margin {
                    left: margin,
                    right: margin,
                    top,
                    bottom: 12,
                }))
                .show(ui, |ui| {
                    if let Some(page) = tool_page {
                        if !wide {
                            let resp = widgets::button(
                                ui,
                                &p,
                                self.fonts,
                                "选择平台",
                                BtnKind::Picker,
                                true,
                            );
                            if widgets::activated(ui, &resp) {
                                self.menu = Some(OpenMenu {
                                    kind: MenuKind::Picker,
                                    account_id: None,
                                    state: menu::State {
                                        anchor: resp.rect,
                                        ..Default::default()
                                    },
                                });
                            }
                            ui.add_space(t::SPACE[2]);
                        }
                        match page {
                            ToolPage::Overview => super::overview_page::show(
                                ui,
                                &p,
                                self.fonts,
                                app,
                                &mut self.overview,
                                &mut events,
                            ),
                            ToolPage::AutoClaim => {
                                let view = app.scheduler_page_view();
                                if view
                                    .tasks
                                    .iter()
                                    .any(|t| t.running || t.active_status.is_some())
                                {
                                    ctx.request_repaint_after(std::time::Duration::from_secs(1));
                                }
                                auto_claim_page::show(
                                    ui,
                                    &p,
                                    self.fonts,
                                    &view,
                                    self.schedule_notice.as_deref(),
                                    &mut self.schedule_history_expanded,
                                    &mut events,
                                );
                            }
                            ToolPage::Analysis => analysis_page::show(
                                ui,
                                &p,
                                self.fonts,
                                app,
                                &mut self.analysis,
                                &mut events,
                            ),
                            ToolPage::Proxy => {
                                let view = app.proxy_view();
                                // 空闲时只需按绑定快照的检查周期唤醒。
                                let live = view.running
                                    || tunnel_view.as_ref().is_some_and(|v| v.phase.is_some());
                                ctx.request_repaint_after(std::time::Duration::from_secs(
                                    if live { 1 } else { 10 },
                                ));
                                if let (Some(bindings), Some(tunnel)) =
                                    (bind_snapshot, tunnel_view.as_ref())
                                {
                                    proxy_page::show(
                                        ui,
                                        &p,
                                        self.fonts,
                                        &view,
                                        bindings,
                                        fresh_bind_focus,
                                        tunnel,
                                        fresh_tunnel_focus,
                                        &mut self.proxy_port_text,
                                        &mut self.proxy_port_synced,
                                        &mut events,
                                    );
                                }
                            }
                            ToolPage::Settings => settings_page::show(
                                ui,
                                &p,
                                self.fonts,
                                app.mask_contacts(),
                                app.workbuddy_preserve_sessions(),
                                app.preserve_status(),
                                &app.settings_more(),
                                app.settings_error(),
                                &mut events,
                            ),
                            ToolPage::CodexConfig => {
                                let view = codex_config_page::View {
                                    preserve_sessions: app.codex_preserve_sessions(),
                                    auto_warmup: app.codex_auto_warmup(),
                                    schedule: app.codex_auto_warmup_schedule(),
                                    start: app.codex_auto_warmup_window().0.to_owned(),
                                    end: app.codex_auto_warmup_window().1.to_owned(),
                                    accounts: app.codex_warmup_accounts(),
                                    reset_enabled: app.reset_enabled(),
                                    reset_minutes: app.reset_minutes(),
                                    reset_accounts: app.reset_accounts(),
                                    reset_status: app.reset_status(),
                                    reset_history: app.reset_history(),
                                    status: app.codex_auto_warmup_status().map(str::to_owned),
                                    error: app.settings_error().map(str::to_owned),
                                };
                                codex_config_page::show(ui, &p, self.fonts, &view, &mut events);
                            }
                        }
                    } else {
                        board::central(ui, &p, wb, self, &mut events, wide, compact)
                    }
                });
            if tool_page == Some(ToolPage::Overview)
                && self.menu.is_none()
                && ctx.input(|i| i.key_pressed(Key::F5))
            {
                events.push(UiEvent::RefreshOverview);
            }
            if tool_page.is_none()
                && self.modal.is_none()
                && self.menu.is_none()
                && !oauth_active
                && ctx.input(|i| i.key_pressed(Key::F5))
                && let Some(target) = Target::read(wb)
            {
                events.push(UiEvent::Action(actions::ID_REFRESH, target));
            }
            if self.menu.is_some() {
                self.show_menu(&ctx, &p, wb, menu_keys, &mut events);
            }
            if tool_page.is_none() {
                let icon = self.icon_id();
                let oauth = app
                    .workbench()
                    .active_state()
                    .and_then(|state| state.minimax.oauth().cloned())
                    .map(|view| (wb.active(), view));
                let generic_oauth = app
                    .workbench()
                    .active_state()
                    .and_then(|state| state.oauth.clone())
                    .map(|view| (wb.active(), view));
                let reset_cards = app
                    .workbench()
                    .active_state()
                    .filter(|state| state.reset_cards.open)
                    .map(|state| (wb.active(), state.reset_cards.clone()));
                let history = app.history_view();
                let backup = app.backup_view();
                dialogs::show(
                    &ctx,
                    &p,
                    self.fonts,
                    icon.as_ref(),
                    &mut self.modal,
                    oauth.as_ref(),
                    generic_oauth.as_ref(),
                    reset_cards.as_ref(),
                    history.as_ref(),
                    backup,
                    &mut self.oauth_input,
                    &mut events,
                );
            }
            if self.modal.is_none()
                && let Some(schedule_state) = self.schedule_modal.as_mut()
            {
                let view = app.scheduler_page_view();
                schedule_dialog::show(
                    &ctx,
                    &p,
                    self.fonts,
                    &view.platforms,
                    schedule_state,
                    &mut events,
                );
            }
        }
        if !events.is_empty() {
            for event in events {
                self.apply(app, event);
            }
            ctx.request_repaint();
        }
    }

    fn titlebar(&mut self, ui: &mut Ui, p: &Palette, wide: bool) {
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        if wide {
            ui.painter().rect_filled(
                Rect::from_min_max(bar.min, pos2(bar.left() + t::RAIL_WIDTH, bar.bottom())),
                0.0,
                p.canvas.color32(),
            );
            ui.painter().line_segment(
                [
                    pos2(bar.left() + t::RAIL_WIDTH - 0.5, bar.top()),
                    pos2(bar.left() + t::RAIL_WIDTH - 0.5, bar.bottom()),
                ],
                egui::Stroke::new(1.0, p.divider.color32()),
            );
        }
        // 宽窗时品牌（图标 + 「栖木」）在左侧栏整幅宽度内水平居中、标题栏内垂直居中；
        // 窄窗没有侧栏，靠左留白即可。先量文字宽度，再按整体宽度求居中起点。
        // 名称用 BRAND（20 / 600），图标 36 DIP：做成明确的侧栏垛头，上下各留 18 DIP。
        let ink = p.text.color32();
        let title =
            ui.painter()
                .layout_no_wrap("栖木".to_owned(), self.fonts.strong(t::BRAND.size), ink);
        let gap = t::SPACE[3];
        let cluster = t::BRAND_MARK + gap + title.size().x;
        let left = if wide {
            bar.left() + ((t::RAIL_WIDTH - cluster) / 2.0).max(t::SPACE[4])
        } else {
            bar.left() + t::SPACE[4]
        };
        let mark = Rect::from_min_size(
            pos2(left, bar.center().y - t::BRAND_MARK / 2.0),
            vec2(t::BRAND_MARK, t::BRAND_MARK),
        );
        widgets::mascot(ui, self.brand_id().as_ref(), mark, p);
        // 雅黑中文字形墨迹中心比行盒中心低约 1 DIP，上移一点做视觉居中。
        ui.painter().galley(
            pos2(
                mark.right() + gap,
                bar.center().y - 1.0 - title.size().y / 2.0,
            ),
            title,
            ink,
        );
        let buttons_left = bar.right() - 3.0 * t::CAPTION_BUTTON;
        let drag_rect =
            Rect::from_min_max(bar.min, pos2(buttons_left.max(bar.left()), bar.bottom()));
        let drag = ui.interact(
            drag_rect,
            ui.make_persistent_id("perch-titlebar-drag"),
            Sense::click_and_drag(),
        );
        if drag.drag_started_by(egui::PointerButton::Primary) {
            self.frame_drag.move_window(self.hwnd);
        }
        if drag.double_clicked() {
            let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed));
        }
        let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let close_rect =
            Rect::from_min_max(pos2(bar.right() - t::CAPTION_BUTTON, bar.top()), bar.max);
        let max_rect = Rect::from_min_max(
            pos2(bar.right() - 2.0 * t::CAPTION_BUTTON, bar.top()),
            pos2(bar.right() - t::CAPTION_BUTTON, bar.bottom()),
        );
        let min_rect = Rect::from_min_max(
            pos2(bar.right() - 3.0 * t::CAPTION_BUTTON, bar.top()),
            pos2(bar.right() - 2.0 * t::CAPTION_BUTTON, bar.bottom()),
        );
        if widgets::caption_button(ui, p, min_rect, 0, "最小化").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let max_label = if maxed { "还原" } else { "最大化" };
        if widgets::caption_button(ui, p, max_rect, if maxed { 3 } else { 1 }, max_label).clicked()
        {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed));
        }
        if widgets::caption_button(ui, p, close_rect, 2, "关闭").clicked() {
            // 点击关闭收进系统托盘（反代/分析等继续运行）；真正退出在托盘右键菜单。
            if crate::core::tray::active() {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                crate::core::tray::notify_hidden();
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rail(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        wb: &Workbench,
        tool_page: Option<ToolPage>,
        schedule_enabled: usize,
        update_latest: Option<&str>,
        events: &mut Vec<UiEvent>,
    ) {
        let fonts = self.fonts;
        let codex_expanded = self.codex_nav_expanded;
        // 底部只包住版本号与齿轮按钮这一行（无中文字体时多一行提示），尽量把高度让给平台导航。
        let footer_h = if fonts.has_cjk { 52.0 } else { 72.0 };
        let outer = ui.max_rect();
        let nav_rect = Rect::from_min_max(
            outer.min,
            pos2(outer.right(), (outer.bottom() - footer_h).max(outer.top())),
        );
        let footer_rect = Rect::from_min_max(pos2(outer.left(), nav_rect.bottom()), outer.max);
        let mut nav_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(nav_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        egui::ScrollArea::vertical()
            .id_salt("rail-nav-scroll")
            .auto_shrink([false, false])
            .show(&mut nav_ui, |ui| {
                ui.add_space(10.0);
                for (page, title, rail_id, count) in [
                    (ToolPage::Overview, "总览", "rail-overview", 0),
                    (
                        ToolPage::AutoClaim,
                        "定时任务",
                        "rail-auto-claim",
                        schedule_enabled,
                    ),
                ] {
                    let active = tool_page == Some(page);
                    let (rect, _) = ui.allocate_exact_size(vec2(216.0, 40.0), Sense::hover());
                    let row_id = ui.make_persistent_id(rail_id);
                    let resp = ui.interact(rect, row_id, Sense::click());
                    let mut accessible = String::from(title);
                    if count > 0 {
                        accessible.push_str(&format!("，已启用 {count} 项"));
                    }
                    if active {
                        accessible.push_str("，当前页面");
                    }
                    resp.widget_info(move || {
                        WidgetInfo::selected(Role::ListItem, true, active, &accessible)
                    });
                    let body = rect.shrink2(vec2(8.0, 2.0));
                    if active {
                        ui.painter()
                            .rect_filled(body, t::RADIUS, p.selected.color32());
                    } else if resp.hovered() {
                        ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
                    }
                    if active {
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                pos2(body.left() + 2.0, rect.center().y - 9.0),
                                vec2(3.0, 18.0),
                            ),
                            2.0,
                            p.accent.color32(),
                        );
                    }
                    let ink = if active {
                        p.accent.color32()
                    } else {
                        p.text.color32()
                    };
                    widgets::label_at(
                        ui,
                        pos2(rect.left() + 24.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        title,
                        if active {
                            fonts.strong(t::BODY.size)
                        } else {
                            fonts.regular(t::BODY.size)
                        },
                        ink,
                    );
                    if count > 0 {
                        let count_text = format!("{count}");
                        widgets::label_at(
                            ui,
                            pos2(rect.right() - 22.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            &count_text,
                            fonts.regular(t::CAPTION.size),
                            p.accent.color32(),
                        );
                    }
                    if widgets::activated(ui, &resp) {
                        resp.request_focus();
                        if !active {
                            events.push(UiEvent::SelectTool(page));
                        }
                    }
                }
                ui.add_space(t::SPACE[2]);
                let (line_rect, _) = ui.allocate_exact_size(vec2(216.0, 1.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_min_max(
                        pos2(line_rect.left() + 16.0, line_rect.top()),
                        pos2(line_rect.right() - 16.0, line_rect.bottom()),
                    ),
                    0.0,
                    p.divider.color32(),
                );
                ui.add_space(t::SPACE[2]);

                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.label(widgets::rich(
                        "平台",
                        fonts.regular(t::CAPTION.size),
                        p.secondary.color32(),
                    ));
                });
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let active = wb.active();
                for id in wb.navigation_ids() {
                    if id.kind == PlatformKind::Codex {
                        let account_active = tool_page.is_none() && active == id;
                        let child_active = account_active
                            || matches!(
                                tool_page,
                                Some(ToolPage::Analysis | ToolPage::Proxy | ToolPage::CodexConfig)
                            );
                        // Codex 分组标题：点击折叠/展开子页面，不直接切换平台。
                        let (rect, _) = ui.allocate_exact_size(vec2(216.0, 40.0), Sense::hover());
                        let row_id = ui.make_persistent_id(("rail-group", id.kind));
                        let resp = ui.interact(rect, row_id, Sense::click());
                        let mut label = String::from("Codex 分组");
                        label.push_str(if codex_expanded {
                            "，已展开"
                        } else {
                            "，已折叠"
                        });
                        resp.widget_info(move || WidgetInfo::labeled(Role::Button, true, &label));
                        let body = rect.shrink2(vec2(8.0, 2.0));
                        if resp.hovered() {
                            ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
                        }
                        let ink = if child_active {
                            p.accent.color32()
                        } else {
                            p.text.color32()
                        };
                        widgets::label_at(
                            ui,
                            pos2(rect.left() + 24.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            "Codex",
                            if child_active {
                                fonts.strong(t::BODY.size)
                            } else {
                                fonts.regular(t::BODY.size)
                            },
                            ink,
                        );
                        let arrow = pos2(rect.right() - 22.0, rect.center().y);
                        let arrow_ink = if child_active || resp.hovered() {
                            p.accent.color32()
                        } else {
                            p.secondary.color32()
                        };
                        if codex_expanded {
                            widgets::arrow_down(ui, arrow, arrow_ink);
                        } else {
                            widgets::arrow_right(ui, arrow, arrow_ink);
                        }
                        if widgets::activated(ui, &resp) {
                            resp.request_focus();
                            events.push(UiEvent::ToggleCodexNav);
                        }
                        if codex_expanded {
                            let children: [(&str, Option<ToolPage>, &str); 4] = [
                                ("账号", None, "Codex 账号"),
                                ("配置", Some(ToolPage::CodexConfig), "Codex 配置"),
                                ("分析", Some(ToolPage::Analysis), "Codex 分析"),
                                ("API 反代", Some(ToolPage::Proxy), "Codex API 反代"),
                            ];
                            for (index, (child_label, page, accessible_name)) in
                                children.into_iter().enumerate()
                            {
                                let is_active = match page {
                                    None => account_active,
                                    Some(page) => tool_page == Some(page),
                                };
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(216.0, 36.0), Sense::hover());
                                let row_id = ui.make_persistent_id(("rail-codex-child", index));
                                let resp = ui.interact(rect, row_id, Sense::click());
                                let mut accessible = accessible_name.to_string();
                                if is_active {
                                    accessible.push_str("，当前页面");
                                }
                                resp.widget_info(move || {
                                    WidgetInfo::selected(
                                        Role::ListItem,
                                        true,
                                        is_active,
                                        &accessible,
                                    )
                                });
                                let body = rect.shrink2(vec2(8.0, 2.0));
                                if is_active {
                                    ui.painter()
                                        .rect_filled(body, t::RADIUS, p.selected.color32());
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
                                }
                                if is_active {
                                    ui.painter().rect_filled(
                                        Rect::from_min_size(
                                            pos2(body.left() + 2.0, rect.center().y - 8.0),
                                            vec2(3.0, 16.0),
                                        ),
                                        2.0,
                                        p.accent.color32(),
                                    );
                                }
                                let ink = if is_active {
                                    p.accent.color32()
                                } else {
                                    p.text.color32()
                                };
                                widgets::label_at(
                                    ui,
                                    pos2(rect.left() + 42.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    child_label,
                                    if is_active {
                                        fonts.strong(t::BODY.size)
                                    } else {
                                        fonts.regular(t::BODY.size)
                                    },
                                    ink,
                                );
                                if widgets::activated(ui, &resp) {
                                    resp.request_focus();
                                    if !is_active {
                                        match page {
                                            None => events.push(UiEvent::SelectPlatform(id)),
                                            Some(page) => events.push(UiEvent::SelectTool(page)),
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    let is_active = tool_page.is_none() && id == active;
                    let (rect, _) = ui.allocate_exact_size(vec2(216.0, 40.0), Sense::hover());
                    let row_id = ui.make_persistent_id(("rail-row", id.kind));
                    let resp = ui.interact(rect, row_id, Sense::click());
                    let mut label = view::platform_label(id);
                    if is_active {
                        label.push_str("，当前平台");
                    }
                    resp.widget_info(move || {
                        WidgetInfo::selected(Role::ListItem, true, is_active, &label)
                    });
                    let body = rect.shrink2(vec2(8.0, 2.0));
                    if is_active {
                        ui.painter()
                            .rect_filled(body, t::RADIUS, p.selected.color32());
                    } else if resp.hovered() {
                        ui.painter().rect_filled(body, t::RADIUS, p.hover.color32());
                    }
                    if is_active {
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                pos2(body.left() + 2.0, rect.center().y - 9.0),
                                vec2(3.0, 18.0),
                            ),
                            2.0,
                            p.accent.color32(),
                        );
                    }
                    let ink = if is_active {
                        p.accent.color32()
                    } else {
                        p.text.color32()
                    };
                    widgets::label_at(
                        ui,
                        pos2(rect.left() + 24.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        id.label(),
                        if is_active {
                            fonts.strong(t::BODY.size)
                        } else {
                            fonts.regular(t::BODY.size)
                        },
                        ink,
                    );
                    if widgets::activated(ui, &resp) {
                        resp.request_focus();
                        if !is_active {
                            events.push(UiEvent::SelectPlatform(id));
                        }
                    }
                }
            });
        // 侧栏底部左侧版本号（可点击检查更新），右下角齿轮设置入口，二者之间在有新版本时显示「更新」。
        let settings_rect = settings_button_rect(footer_rect);
        let row_y = settings_rect.center().y;
        let version_text = concat!("栖木 ", env!("CARGO_PKG_VERSION"));
        let version_pos = pos2(footer_rect.left() + 24.0, row_y);
        let version_font = fonts.regular(t::CAPTION.size);
        let measured = ui.painter().layout_no_wrap(
            version_text.to_owned(),
            version_font.clone(),
            egui::Color32::PLACEHOLDER,
        );
        let version_rect =
            Rect::from_center_size(version_pos, vec2(measured.size().x + 12.0, 28.0));
        let version_resp = ui.interact(
            version_rect,
            ui.make_persistent_id("rail-version-check"),
            Sense::click(),
        );
        let accessible = format!("{version_text}，点击检查更新");
        version_resp.widget_info(move || WidgetInfo::labeled(Role::Button, true, &accessible));
        let version_ink = if version_resp.hovered() || version_resp.is_pointer_button_down_on() {
            p.accent.color32()
        } else {
            p.secondary.color32()
        };
        widgets::label_at(
            ui,
            version_pos,
            Align2::LEFT_CENTER,
            // 版本号只在 Cargo.toml 维护，避免发版时与界面显示脱节。
            version_text,
            version_font,
            version_ink,
        );
        if widgets::focus_ring(&version_resp) {
            ui.painter().rect_stroke(
                version_rect,
                t::RADIUS,
                egui::Stroke::new(t::FOCUS_WIDTH, p.focus.color32()),
                egui::StrokeKind::Inside,
            );
        }
        if widgets::activated(ui, &version_resp) {
            version_resp.request_focus();
            events.push(UiEvent::CheckUpdate);
        }
        if let Some(latest) = update_latest {
            let size = widgets::button_size(ui, fonts, "更新", BtnKind::Primary);
            let update_rect = update_button_rect(footer_rect, size);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(update_rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    let update = widgets::button(ui, p, fonts, "更新", BtnKind::Primary, true)
                        .on_hover_text(format!("更新到 v{latest}"));
                    if widgets::activated(ui, &update) {
                        update.request_focus();
                        events.push(UiEvent::OpenUpdatePage);
                    }
                },
            );
        }
        if !fonts.has_cjk {
            widgets::label_at(
                ui,
                pos2(footer_rect.left() + 24.0, row_y - 24.0),
                Align2::LEFT_CENTER,
                "未找到系统中文字体",
                fonts.regular(t::CAPTION.size),
                p.warning.color32(),
            );
        }
        let active = self.tool == Some(ToolPage::Settings);
        let resp = widgets::icon_button(
            ui,
            p,
            settings_rect,
            active,
            "设置",
            widgets::settings_glyph,
        )
        .on_hover_text("设置");
        if widgets::activated(ui, &resp) {
            resp.request_focus();
            if !active {
                events.push(UiEvent::SelectTool(ToolPage::Settings));
            }
        }
    }

    fn show_menu(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        wb: &Workbench,
        keys: menu::Keys,
        events: &mut Vec<UiEvent>,
    ) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let kind = open.kind;
        let account_id = open.account_id.clone();
        let target = match &account_id {
            Some(account_id) => Target {
                platform: wb.active(),
                account: wb.active_state().and_then(|state| {
                    state
                        .accounts
                        .iter()
                        .find(|account| &account.id == account_id)
                        .cloned()
                }),
            },
            None => Target::read(wb).unwrap_or(Target {
                platform: wb.active(),
                account: None,
            }),
        };
        let mut items = menu_items(kind, wb, account_id.as_deref());
        if kind == MenuKind::Picker
            && let Some(tool) = self.tool
        {
            let id = match tool {
                ToolPage::Overview => actions::ID_TOOL_OVERVIEW,
                ToolPage::AutoClaim => actions::ID_TOOL_AUTO_CLAIM,
                ToolPage::Analysis => actions::ID_TOOL_ANALYSIS,
                ToolPage::Proxy => actions::ID_TOOL_PROXY,
                ToolPage::Settings => actions::ID_TOOL_SETTINGS,
                ToolPage::CodexConfig => actions::ID_TOOL_CODEX_CONFIG,
            };
            for item in &mut items {
                item.selected = item.id == id;
            }
        }
        let fonts = self.fonts;
        let window = ctx.content_rect();
        let outcome = menu::show(ctx, p, fonts, &mut open.state, &items, window, keys);
        if !ctx.embed_viewports() {
            self.menu_focus_guard =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
        }
        match outcome {
            menu::Outcome::Stay => {}
            menu::Outcome::Dismiss => self.menu = None,
            menu::Outcome::Choose(id) => {
                self.menu = None;
                if kind == MenuKind::Picker {
                    if id == actions::ID_TOOL_OVERVIEW {
                        events.push(UiEvent::SelectTool(ToolPage::Overview));
                    } else if id == actions::ID_TOOL_AUTO_CLAIM {
                        events.push(UiEvent::SelectTool(ToolPage::AutoClaim));
                    } else if id == actions::ID_TOOL_ANALYSIS {
                        events.push(UiEvent::SelectTool(ToolPage::Analysis));
                    } else if id == actions::ID_TOOL_PROXY {
                        events.push(UiEvent::SelectTool(ToolPage::Proxy));
                    } else if id == actions::ID_TOOL_SETTINGS {
                        events.push(UiEvent::SelectTool(ToolPage::Settings));
                    } else if id == actions::ID_TOOL_CODEX_CONFIG {
                        events.push(UiEvent::SelectTool(ToolPage::CodexConfig));
                    } else if let Some(index) = id
                        .checked_sub(actions::ID_PLATFORM_BASE)
                        .map(|i| i as usize)
                        && let Some(platform) = wb.navigation_ids().nth(index)
                    {
                        events.push(UiEvent::SelectPlatform(platform));
                    }
                } else {
                    events.push(UiEvent::Action(id, target));
                }
            }
        }
    }

    fn apply(&mut self, app: &mut App, event: UiEvent) {
        match event {
            UiEvent::SelectPlatform(platform) => {
                self.drag = None;
                self.menu = None;
                self.tool = None;
                app.select_platform(platform);
            }
            UiEvent::SelectTool(page) => {
                self.drag = None;
                self.menu = None;
                self.tool = Some(page);
                self.schedule_notice = None;
                if page == ToolPage::Analysis
                    && app.analysis_snapshot().is_none()
                    && !app.analysis_loading()
                {
                    app.request_analysis();
                }
                if page == ToolPage::Settings {
                    app.request_preserve_status();
                    app.request_autostart_status();
                }
            }
            UiEvent::SetTheme(theme) => app.set_theme(theme),
            UiEvent::SetMaskContacts(on) => app.set_mask_contacts(on),
            UiEvent::SetWorkbuddyPreserveSessions(on) => app.set_workbuddy_preserve_sessions(on),
            UiEvent::SetCodexPreserveSessions(on) => app.set_codex_preserve_sessions(on),
            UiEvent::SetCodexAutoWarmup(on) => app.set_codex_auto_warmup(on),
            UiEvent::SetCodexAutoWarmupSchedule(on) => app.set_codex_auto_warmup_schedule(on),
            UiEvent::SetCodexAutoWarmupTime(start, text) => {
                app.set_codex_auto_warmup_time(start, &text)
            }
            UiEvent::ToggleCodexAutoWarmupAccount(id) => app.toggle_codex_auto_warmup_account(&id),
            UiEvent::SetCodexResetEnabled(on) => app.set_reset_enabled(on),
            UiEvent::SetCodexResetMinutes(minutes) => app.set_reset_minutes(minutes),
            UiEvent::ToggleCodexResetAccount(id) => app.toggle_reset_account(&id),
            UiEvent::RefreshAnalysis => app.request_analysis(),
            UiEvent::RefreshOverview => app.refresh_dashboard(),
            UiEvent::SetBudget(usd) => app.set_monthly_budget(usd),
            UiEvent::SetPrice(key, price) => app.set_price(key, price),
            UiEvent::ExportUsage => app.export_usage(),
            UiEvent::SetQuotaAlert(percent) => app.set_quota_alert(percent),
            UiEvent::ViewAccount(platform, id) => {
                self.apply(app, UiEvent::SelectPlatform(platform));
                app.select_account(Some(&id));
            }
            UiEvent::CloseHistory => app.close_history(),
            UiEvent::BackupExportBegin => app.backup_export_begin(),
            UiEvent::BackupImportBegin => app.backup_import_begin(),
            UiEvent::BackupExport(text) => app.backup_export(text),
            UiEvent::BackupUnlock(text) => app.backup_unlock(text),
            UiEvent::BackupRestore => app.backup_restore(),
            UiEvent::BackupClose => app.backup_close(),
            UiEvent::BindAsk(target, bind) => app.bind_ask(&target, bind),
            UiEvent::BindConfirm(proceed) => {
                if proceed {
                    app.bind_confirm(true);
                } else {
                    app.bind_cancel();
                }
            }
            UiEvent::TunnelPick => app.tunnel_pick(),
            UiEvent::TunnelAsk => app.tunnel_ask(),
            UiEvent::TunnelConfirm(proceed) => app.tunnel_confirm(proceed),
            UiEvent::TunnelStop => app.tunnel_stop(),
            UiEvent::CheckUpdate => app.check_update(),
            UiEvent::SetAutoCheckUpdate(on) => app.set_auto_check_update(on),
            UiEvent::OpenUpdatePage => app.open_update_page(),
            UiEvent::SetReminders(on) => app.set_reminders(on),
            UiEvent::SetReminderTime(time) => app.set_reminder_time(&time),
            UiEvent::ProxyStart => app.proxy_start(),
            UiEvent::ProxyStop => app.proxy_stop(),
            UiEvent::ProxySetStrategy(key) => app.proxy_set_strategy(key),
            UiEvent::ProxyNewKey => app.proxy_new_key(),
            UiEvent::ProxyToggleAccount(id) => app.proxy_toggle_account(&id),
            UiEvent::SetAutostart(on) => app.set_autostart(on),
            UiEvent::ProxySetPort(port) => {
                self.proxy_port_synced = false;
                app.proxy_set_port(port);
            }
            UiEvent::SelectAccount(platform, id) => {
                // 同一帧可能还有切换平台或区服的意图；相同账号 ID 不代表相同账号。
                if app.workbench().active() == platform {
                    app.select_account(Some(&id));
                }
            }
            UiEvent::ToggleCodexNav => {
                self.codex_nav_expanded = !self.codex_nav_expanded;
            }
            UiEvent::MiniMaxPage(platform, page) => {
                if self.modal.is_none() && self.menu.is_none() && self.drag.is_none() {
                    app.open_minimax_page(platform, page);
                }
            }
            UiEvent::MiniMaxOAuth(platform) => {
                if self.modal.is_none() && self.menu.is_none() && self.drag.is_none() {
                    app.start_minimax_oauth(platform);
                }
            }
            UiEvent::MiniMaxOAuthCancel(platform) => app.cancel_minimax_oauth(platform),
            UiEvent::MiniMaxOAuthOpen(platform) => app.open_minimax_oauth_page(platform),
            UiEvent::CodexDesktop(platform) => {
                if self.modal.is_none() && self.menu.is_none() && self.drag.is_none() {
                    app.open_codex_desktop(platform);
                }
            }
            UiEvent::CodexUsage(platform, id) => {
                if app.workbench().active() == platform
                    && self.modal.is_none()
                    && self.menu.is_none()
                    && self.drag.is_none()
                {
                    app.codex_usage(&id);
                }
            }
            UiEvent::OAuthOpen(platform) => app.open_oauth_url(platform),
            UiEvent::OAuthCancel(platform) => {
                self.oauth_input.clear();
                app.cancel_oauth(platform);
            }
            UiEvent::OAuthSubmit(platform, code) => {
                self.oauth_input.clear();
                app.submit_oauth(platform, code);
            }
            UiEvent::UseResetCredit(platform, account_id, credit_id) => {
                if app.workbench().active() == platform
                    && self.modal.is_none()
                    && self.menu.is_none()
                {
                    app.use_reset_credit(&account_id, &credit_id);
                }
            }
            UiEvent::CloseResetCards(platform) => app.close_reset_cards(platform),
            UiEvent::ApiAccountSubmit(platform, label, base_url, api_key, model) => {
                app.add_api_account(platform, label, base_url, api_key, model);
            }
            UiEvent::ClaimAll(id) => {
                if self.menu.is_none() && self.modal.is_none() && self.drag.is_none() {
                    app.claim_all(id);
                }
            }
            UiEvent::ClaimChoose(platform, account_id, plan_id) => {
                if app.workbench().active() == platform && app.workbench().display_state().is_some()
                {
                    app.claim_offer(&account_id, &plan_id);
                }
            }
            UiEvent::Reorder(platform, place) => app.reorder(platform, place),
            UiEvent::Action(id, target) => self.dispatch_action(app, id, target),
            UiEvent::Confirm(conf) => {
                self.modal = None;
                let valid = actions::still_valid(app.workbench(), &conf).is_some();
                if !valid {
                    return;
                }
                match conf.action {
                    actions::ID_ADD | actions::ID_PROFILE_ADD => app.add_account(),
                    actions::ID_ADD_CLOSE => app.close_and_add_account(),
                    actions::ID_EXPORT_ACCOUNTS => app.export_accounts(conf.target.platform),
                    id => {
                        if let Some(account) = &conf.target.account {
                            match id {
                                actions::ID_SWITCH => app.switch_account(&account.id),
                                actions::ID_SWITCH_CLOSE => {
                                    app.close_and_switch_account(&account.id)
                                }
                                actions::ID_CLAIM => app.claim_daily(&account.id),
                                actions::ID_REMOVE => app.remove_account(&account.id),
                                actions::ID_PROFILE_LOGIN => app.begin_profile_login(&account.id),
                                actions::ID_WARMUP => app.warmup_account(&account.id),
                                _ => {}
                            }
                        }
                    }
                }
            }
            UiEvent::RenameCommit(target, text) => {
                self.modal = None;
                let valid = {
                    let wb = app.workbench();
                    wb.active() == target.platform
                        && Target::read(wb).as_ref() == Some(&target)
                        && wb.active_state().is_some_and(|s| {
                            Actions::for_account(target.platform, s, target.account.as_ref()).manage
                        })
                };
                if valid && let Some(account) = &target.account {
                    app.rename_account(&account.id, &text);
                }
            }
            UiEvent::ScheduleAdd => {
                let view = app.scheduler_page_view();
                let now_secs = crate::core::clock::unix_secs(std::time::SystemTime::now());
                self.schedule_notice = None;
                self.schedule_modal = Some(schedule_dialog::ModalState::Edit(Box::new(
                    schedule_dialog::FormState::new_for_add(&view.platforms, now_secs),
                )));
            }
            UiEvent::ScheduleEdit(task_id) => {
                let view = app.scheduler_page_view();
                if let Some(row) = view.tasks.iter().find(|t| t.id == task_id) {
                    self.schedule_notice = None;
                    self.schedule_modal = Some(schedule_dialog::ModalState::Edit(Box::new(
                        schedule_dialog::FormState::from_task(row),
                    )));
                }
            }
            UiEvent::ScheduleSave => {
                let Some(schedule_dialog::ModalState::Edit(form)) = self.schedule_modal.as_ref()
                else {
                    return;
                };
                let now_secs = crate::core::clock::unix_secs(std::time::SystemTime::now());
                match form.build_draft(now_secs) {
                    Ok(draft) => {
                        self.schedule_modal = None;
                        self.schedule_notice = app.save_schedule_task(draft).err();
                    }
                    Err(err) => {
                        if let Some(schedule_dialog::ModalState::Edit(form)) =
                            self.schedule_modal.as_mut()
                        {
                            form.error = Some(err);
                        }
                    }
                }
            }
            UiEvent::ScheduleToggle(task_id, enabled) => {
                self.schedule_notice = app.toggle_schedule_task(&task_id, enabled).err();
            }
            UiEvent::ScheduleRunNow(task_id) => {
                self.schedule_notice = app.run_schedule_task_now(&task_id).err();
            }
            UiEvent::ScheduleDeleteAsk(task_id, task_name) => {
                self.schedule_notice = None;
                self.schedule_modal = Some(schedule_dialog::ModalState::Delete {
                    task_id,
                    task_name,
                    focus: true,
                });
            }
            UiEvent::ScheduleDeleteConfirm(task_id) => {
                self.schedule_modal = None;
                self.schedule_notice = app.delete_schedule_task(&task_id).err();
            }
            UiEvent::ScheduleClearHistory => {
                self.schedule_notice = app.clear_schedule_history().err();
            }
            UiEvent::ScheduleModalClose => {
                self.schedule_modal = None;
            }
        }
    }

    fn dispatch_action(&mut self, app: &mut App, id: u32, target: Target) {
        let platform = app.workbench().active();
        if target.platform != platform {
            return;
        }
        use crate::app::minimax::Operation;
        let installation = match id {
            actions::ID_MINIMAX_PICK => Some(Operation::Pick),
            actions::ID_MINIMAX_PICK_DESKTOP => Some(Operation::PickDesktop),
            actions::ID_MINIMAX_PICK_CLI => Some(Operation::PickCli),
            actions::ID_MINIMAX_RESET => Some(Operation::Reset),
            actions::ID_MINIMAX_OPEN => Some(Operation::Open),
            _ => None,
        };
        if let Some(action) = installation {
            app.minimax_action(platform, action);
            return;
        }
        match id {
            actions::ID_CLAIM if capability::activity_claim(platform) => {
                let selection = app.workbench().active_state().and_then(|state| {
                    let a = Actions::for_account(platform, state, target.account.as_ref());
                    if !a.claim {
                        return None;
                    }
                    let account = target.account.as_ref()?;
                    let status = state.statuses.get(&account.id)?;
                    let now = std::time::SystemTime::now();
                    let offers: Vec<_> = status
                        .offers
                        .iter()
                        .filter(|offer| offer.claimable_at(now))
                        .cloned()
                        .collect();
                    (offers.len() > 1).then(|| Modal::ClaimPlan {
                        platform,
                        account_id: account.id.clone(),
                        account_label: view::label(account).to_string(),
                        offers,
                        focus: true,
                    })
                });
                if let Some(modal) = selection {
                    self.modal = Some(modal);
                    return;
                }
            }
            actions::ID_AUTO_CLAIM => {
                if capability::auto_claim(platform) {
                    app.toggle_auto_claim(platform);
                }
                return;
            }
            actions::ID_AUTO_INTERVAL => {
                if capability::auto_claim(platform)
                    && let Some(settings) = app.workbench().claim_settings(platform)
                {
                    const PRESETS: [u64; 7] = [5, 10, 20, 30, 60, 120, 180];
                    let index = PRESETS
                        .iter()
                        .position(|value| *value == settings.interval_minutes)
                        .unwrap_or(1);
                    let next = PRESETS[(index + 1) % PRESETS.len()];
                    app.set_auto_claim_interval(platform, next);
                }
                return;
            }
            actions::ID_IMPORT_ACCOUNTS => {
                if app
                    .workbench()
                    .active_state()
                    .is_some_and(|s| Actions::new(platform, s).import_accounts)
                {
                    app.import_accounts_file(platform);
                }
                return;
            }
            actions::ID_RESET_CREDITS => {
                if app.workbench().active_state().is_some_and(|s| {
                    Actions::for_account(platform, s, target.account.as_ref()).reset_cards
                }) && let Some(account) = target.account.as_ref()
                {
                    app.list_reset_credits(&account.id);
                }
                return;
            }
            actions::ID_HISTORY => {
                // 打开「额度历史」只读取本机样本，不触发任何平台查询。
                let allowed = app.workbench().active_state().is_some_and(|s| {
                    Actions::for_account(platform, s, target.account.as_ref()).history
                });
                if allowed && let Some(account) = target.account.as_ref() {
                    app.request_history(platform, &account.id);
                }
                return;
            }
            actions::ID_REFRESH_ACCOUNT => {
                let allowed = app.workbench().active_state().is_some_and(|s| {
                    Actions::for_account(platform, s, target.account.as_ref()).manage
                });
                if allowed && let Some(account) = target.account.as_ref() {
                    app.refresh_account(&account.id);
                }
                return;
            }
            actions::ID_TOGGLE_FROZEN => {
                // 只改本机设置，不读写平台文件；账号仍存在即可切换，不受忙碌状态限制。
                let exists = app.workbench().active_state().is_some_and(|s| {
                    target
                        .account
                        .as_ref()
                        .is_some_and(|account| s.accounts.iter().any(|row| row.id == account.id))
                });
                if exists && let Some(account) = target.account.as_ref() {
                    let frozen = app.workbench().is_frozen(platform, &account.id);
                    app.set_account_frozen(platform, &account.id, !frozen);
                }
                return;
            }
            actions::ID_PROXY_SYSTEM | actions::ID_PROXY_DIRECT => {
                let allowed = app.workbench().active_state().is_some_and(|s| {
                    Actions::for_account(platform, s, target.account.as_ref()).manage
                });
                if allowed && let Some(account) = target.account.as_ref() {
                    let route = if id == actions::ID_PROXY_DIRECT {
                        crate::core::settings::ProxyRoute::Direct
                    } else {
                        crate::core::settings::ProxyRoute::System
                    };
                    app.set_account_proxy_route(platform, &account.id, route);
                }
                return;
            }
            actions::ID_API_ADD => {
                if app
                    .workbench()
                    .active_state()
                    .is_some_and(|s| Actions::new(platform, s).api_add)
                {
                    self.oauth_input.clear();
                    self.modal = Some(Modal::ApiAccount {
                        platform,
                        label: String::new(),
                        base_url: String::new(),
                        api_key: String::new(),
                        model: String::new(),
                        focus: true,
                    });
                }
                return;
            }
            _ => {}
        }
        let mut confirmation: Option<Confirmation> = None;
        let mut direct: Option<u32> = None;
        let mut rename: Option<Target> = None;
        let mut guide = false;
        let mut reorder: Option<crate::app::Place> = None;
        {
            let wb = app.workbench();
            let Some(state) = wb.active_state() else {
                return;
            };
            let a = Actions::for_account(platform, state, target.account.as_ref());
            match id {
                actions::ID_REFRESH => {
                    if a.refresh {
                        direct = Some(id);
                    }
                }
                actions::ID_IMPORT => {
                    if a.import {
                        direct = Some(id);
                    }
                }
                actions::ID_OFFICIAL_GUIDE => {
                    if !wb.guiding() && official::guide(platform).and_then(|g| g.link).is_some() {
                        guide = true;
                    }
                }
                actions::ID_ORDER_UP | actions::ID_ORDER_DOWN => {
                    let down = id == actions::ID_ORDER_DOWN;
                    reorder = match target.account.as_ref() {
                        Some(account) => actions::move_place_of(wb, &account.id, down),
                        None => actions::move_place(wb, down),
                    };
                }
                actions::ID_RENAME => {
                    if a.manage {
                        rename = Some(target.clone());
                    }
                }
                _ => {
                    let action = if id == actions::ID_ADD && a.add_close {
                        actions::ID_ADD_CLOSE
                    } else {
                        id
                    };
                    if actions::permitted(action, &a) {
                        confirmation =
                            actions::confirmation_for(action, &target, a.mode, a.unverified);
                        if confirmation.is_none() {
                            direct = Some(action);
                        }
                    }
                }
            }
        }
        if guide {
            app.open_official_guide(platform);
            return;
        }
        if let Some(place) = reorder {
            app.reorder(platform, place);
            return;
        }
        if let Some(target) = rename {
            let text = target
                .account
                .as_ref()
                .map(|a| a.label.trim().to_string())
                .unwrap_or_default();
            self.modal = Some(Modal::Rename {
                target,
                text,
                focus: true,
            });
            return;
        }
        if let Some(conf) = confirmation {
            self.modal = Some(Modal::Confirm { conf, focus: true });
            return;
        }
        let Some(id) = direct else { return };
        match id {
            actions::ID_ADD => {
                if capability::oauth_add(platform) {
                    self.oauth_input.clear();
                    app.start_oauth_login(platform);
                } else {
                    app.add_account();
                }
            }
            actions::ID_ADD_CLOSE => app.close_and_add_account(),
            actions::ID_REFRESH => app.refresh(),
            actions::ID_IMPORT => app.import_current(),
            other => {
                if let Some(account) = &target.account {
                    match other {
                        actions::ID_SWITCH => app.switch_account(&account.id),
                        actions::ID_SWITCH_CLOSE => app.close_and_switch_account(&account.id),
                        actions::ID_CLAIM => app.claim_daily(&account.id),
                        actions::ID_REMOVE => app.remove_account(&account.id),
                        actions::ID_PROFILE_LOGIN => app.begin_profile_login(&account.id),
                        _ => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn account_row_menu_is_scoped_to_that_row_only() {
    use crate::app::types::PlatformState;
    use crate::core::model::Account;
    fn collect<'a>(items: &'a [menu::Item], out: &mut Vec<&'a str>) {
        for item in items {
            out.push(item.label.as_str());
            collect(item.children(), out);
        }
    }
    let id = PlatformId::new(PlatformKind::WorkBuddy, crate::core::model::Edition::China);
    let wb = Workbench::new([id]);
    let desktop = |account_id: &str| Account {
        id: account_id.into(),
        label: account_id.into(),
        detail: String::new(),
        current: false,
        last_started_at: None,
        source: AccountSource::Desktop,
        auth_platform: None,
    };
    let mut state = PlatformState::default();
    state.accounts = vec![desktop("a"), desktop("b")];
    // 不预先设置 selected：行菜单必须按传入的行账号判定可用状态。
    let items = account_menu_items(id, &wb, &state, &state.accounts[0]);
    let mut labels = Vec::new();
    collect(&items, &mut labels);
    for expected in [
        "刷新此账号",
        "冻结账号",
        "网络",
        "直连（默认）",
        "跟随系统代理",
        "额度历史…",
        "排序",
        "向上移动",
        "向下移动",
        "重命名…",
        "解绑账号…",
    ] {
        assert!(
            labels.contains(&expected),
            "缺少菜单项 {expected}: {labels:?}"
        );
    }
    let network = items
        .iter()
        .find(|item| item.label == "网络")
        .expect("网络二级菜单");
    assert_eq!(network.children().len(), 2);
    assert!(
        items.len() <= 8,
        "一级菜单应收敛为少量分组项: {:?}",
        items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>()
    );
    let rename = items
        .iter()
        .find(|item| item.label == "重命名…")
        .expect("重命名项");
    assert!(rename.enabled, "行账号的菜单项不应依赖全局选中");
}

#[cfg(test)]
#[test]
fn platform_global_items_live_in_bottom_more_not_row_menu() {
    use crate::app::types::PlatformState;
    use crate::core::model::{Account, Edition};
    fn collect<'a>(items: &'a [menu::Item], out: &mut Vec<&'a str>) {
        for item in items {
            out.push(item.label.as_str());
            collect(item.children(), out);
        }
    }
    let id = PlatformId::new(PlatformKind::Codex, Edition::International);
    let wb = Workbench::new([id]);
    let mut state = PlatformState::default();
    state.accounts = vec![Account {
        id: "cdx-desktop".into(),
        label: "desk".into(),
        detail: String::new(),
        current: false,
        last_started_at: None,
        source: AccountSource::Desktop,
        auth_platform: None,
    }];
    // 平台级全局项不再塞进账号行的「账号管理」分组。
    let row = account_menu_items(id, &wb, &state, &state.accounts[0]);
    let mut row_labels = Vec::new();
    collect(&row, &mut row_labels);
    assert!(row.iter().all(|item| item.label != "账号管理"));
    for hidden in [
        "导入账号文件…",
        "导出账号（含凭据）…",
        "添加 API Key 账户…",
        "添加独立 CLI 配置…",
    ] {
        assert!(
            !row_labels.contains(&hidden),
            "账号行菜单不应出现平台级项 {hidden}: {row_labels:?}"
        );
    }
    // 底部「更多」菜单承载平台级全局项，且全部平铺，不再嵌套二级菜单。
    let more = menu_items(MenuKind::PlatformMore, &wb, None);
    let mut more_labels = Vec::new();
    collect(&more, &mut more_labels);
    for expected in ["导入账号文件…", "导出账号（含凭据）…"] {
        assert!(
            more_labels.contains(&expected),
            "更多菜单缺少 {expected}: {more_labels:?}"
        );
    }
    assert!(
        more.iter().all(|item| item.children().is_empty()),
        "平台级项应平铺: {more_labels:?}"
    );
    assert!(platform_more_available(&wb, id, &state));
}

#[cfg(test)]
#[test]
fn navigation_picker_restores_the_same_edition_as_the_rail() {
    let mut wb = Workbench::new(crate::app::PLATFORMS);
    let intl = wb.active_editions().unwrap()[1];
    wb.select_platform(intl);
    let items = menu_items(MenuKind::Picker, &wb, None);
    assert_eq!(items.len(), wb.navigation_ids().len() + 5);
    assert_eq!(items[0].label, "总览");
    assert_eq!(items[0].id, actions::ID_TOOL_OVERVIEW);
    assert_eq!(items[1].label, "定时任务");
    assert_eq!(items[1].id, actions::ID_TOOL_AUTO_CLAIM);
    assert_eq!(items.iter().filter(|item| item.selected).count(), 1);
    for (item, platform) in items
        .iter()
        .skip(2)
        .take(wb.navigation_ids().len())
        .zip(wb.navigation_ids())
    {
        assert_eq!(item.label, platform.label());
        assert_eq!(item.selected, platform == intl);
        let index = (item.id - actions::ID_PLATFORM_BASE) as usize;
        assert_eq!(wb.navigation_ids().nth(index), Some(platform));
    }
}

#[cfg(test)]
#[test]
fn update_button_sits_left_of_settings_icon() {
    let footer = Rect::from_min_max(pos2(0.0, 548.0), pos2(t::RAIL_WIDTH, 600.0));
    let size = vec2(52.0, 36.0);
    let update = update_button_rect(footer, size);
    let settings = settings_button_rect(footer);
    assert!(
        update.right() <= settings.left(),
        "更新按钮应在设置图标左侧"
    );
    assert!(
        (update.center().y - settings.center().y).abs() < 0.01,
        "应与设置图标垂直居中"
    );
    assert!(
        update.left() > footer.left() + 24.0 + 60.0,
        "不应压住版本号"
    );
}

#[cfg(test)]
#[test]
fn settings_icon_sits_in_the_rail_footer_right_side() {
    for height in [600.0, 340.0] {
        let footer = Rect::from_min_max(pos2(0.0, height - 52.0), pos2(t::RAIL_WIDTH, height));
        let r = settings_button_rect(footer);
        assert!(
            (r.right() - (footer.right() - t::SPACE[3])).abs() < 0.01,
            "应贴侧栏右下留白：{r:?}"
        );
        assert!(
            (r.bottom() - (footer.bottom() - t::SPACE[2])).abs() < 0.01,
            "应位于侧栏底部：{r:?}"
        );
        assert!(r.top() >= footer.top() && r.left() >= footer.left());
        assert!(
            (r.center().y - footer.center().y).abs() < 0.01,
            "应与底部版本号行垂直居中：{r:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn default_window_keeps_the_platform_rail_regardless_of_platform_count() {
    // 初始客户区 920×600 必须显示侧栏；新增平台不应把侧栏挤成头部下拉。
    assert!(rail_visible(t::CLIENT.0, t::CLIENT.1));
    assert!(!rail_visible(t::MIN_CLIENT.0, t::MIN_CLIENT.1));
    assert!(!rail_visible(839.0, 600.0));
    assert!(!rail_visible(920.0, 575.0));
}

/// 把一组相关项收进二级菜单；只有一个可用相关项时直接平铺，避免单击一次多余的层级。
fn push_menu_group(items: &mut Vec<menu::Item>, label: &str, children: Vec<menu::Item>) {
    match children.len() {
        0 => {}
        1 => items.extend(children),
        _ => {
            let enabled = children.iter().any(|item| item.enabled);
            items.push(menu::Item::submenu(label, enabled, children));
        }
    }
}

/// 单个账号行「…」菜单：常用项放在一级，其余按分组收进二级菜单，均按这一行账号判定。
fn account_menu_items(
    id: PlatformId,
    wb: &Workbench,
    state: &crate::app::types::PlatformState,
    account: &crate::core::model::Account,
) -> Vec<menu::Item> {
    let a = Actions::for_account(id, state, Some(account));
    let route = wb.account_proxy_route(id, &account.id);
    let frozen = wb.is_frozen(id, &account.id);
    let mut items = vec![
        menu::Item::new(actions::ID_REFRESH_ACCOUNT, "刷新此账号", a.manage, false),
        menu::Item::new(
            actions::ID_TOGGLE_FROZEN,
            if frozen {
                "取消冻结"
            } else {
                "冻结账号"
            },
            true,
            frozen,
        ),
    ];
    // 「（默认）」标在平台缺省那一项上：Codex / Claude / Antigravity 缺省跟随系统代理。
    let default_route = crate::core::settings::default_proxy_route(id);
    let direct_label = if default_route == crate::core::settings::ProxyRoute::Direct {
        "直连（默认）"
    } else {
        "直连"
    };
    let system_label = if default_route == crate::core::settings::ProxyRoute::System {
        "跟随系统代理（默认）"
    } else {
        "跟随系统代理"
    };
    push_menu_group(
        &mut items,
        "网络",
        vec![
            menu::Item::new(
                actions::ID_PROXY_DIRECT,
                direct_label,
                a.manage,
                route == crate::core::settings::ProxyRoute::Direct,
            ),
            menu::Item::new(
                actions::ID_PROXY_SYSTEM,
                system_label,
                a.manage,
                route == crate::core::settings::ProxyRoute::System,
            ),
        ],
    );
    // 导入/导出账号文件、添加 API Key 账户、添加独立 CLI 配置与自动领取设置都是平台级全局项，
    // 不依附某一行账号，放在底部「更多」菜单（`platform_more_items`）；账号行菜单只保留对这一个账号的操作。
    let desktop_selected = a.mode == Mode::Accounts
        || (a.mode == Mode::Overlay && account.source == AccountSource::Desktop);
    let profile_selected = a.mode == Mode::Profiles
        || (a.mode == Mode::Overlay && account.source == AccountSource::CliProfile);
    if profile_selected && official::profile(id).is_some_and(|p| p.can_login()) {
        items.push(menu::Item::new(
            actions::ID_PROFILE_LOGIN,
            "启动官方登录…",
            a.profile_login,
            false,
        ));
    }

    let mut maintenance = Vec::new();
    if a.warmup {
        maintenance.push(menu::Item::new(
            actions::ID_WARMUP,
            "预热账号…",
            true,
            false,
        ));
    }
    if a.history {
        maintenance.push(menu::Item::new(
            actions::ID_HISTORY,
            "额度历史…",
            true,
            false,
        ));
    }
    if a.reset_cards {
        maintenance.push(menu::Item::new(
            actions::ID_RESET_CREDITS,
            "使用重置卡…",
            true,
            false,
        ));
    }
    push_menu_group(&mut items, "额度与维护", maintenance);

    let reorder_ready = wb.can_reorder();
    let rows = wb.reorder_rows(state);
    let position = rows.iter().position(|row| row.id == account.id);
    push_menu_group(
        &mut items,
        "排序",
        vec![
            menu::Item::new(
                actions::ID_ORDER_UP,
                "向上移动   Ctrl+↑",
                reorder_ready && position.is_some_and(|index| index > 0),
                false,
            ),
            menu::Item::new(
                actions::ID_ORDER_DOWN,
                "向下移动   Ctrl+↓",
                reorder_ready && position.is_some_and(|index| index + 1 < rows.len()),
                false,
            ),
        ],
    );
    items.push(menu::Item::new(
        actions::ID_RENAME,
        "重命名…",
        a.manage,
        false,
    ));
    items.push(menu::Item::new(
        actions::ID_REMOVE,
        if desktop_selected {
            "解绑账号…"
        } else {
            "移除配置…"
        },
        a.manage,
        false,
    ));
    items
}

/// 平台级「更多」菜单（主界面底部操作区）：整个平台共用的全局操作与设置，不依赖当前选中/某一行账号。
fn platform_more_items(
    id: PlatformId,
    wb: &Workbench,
    state: &crate::app::types::PlatformState,
) -> Vec<menu::Item> {
    let a = Actions::new(id, state);
    let mut items = Vec::new();
    if a.import_accounts {
        items.push(menu::Item::new(
            actions::ID_IMPORT_ACCOUNTS,
            "导入账号文件…",
            true,
            false,
        ));
    }
    if a.export {
        items.push(menu::Item::new(
            actions::ID_EXPORT_ACCOUNTS,
            "导出账号（含凭据）…",
            true,
            false,
        ));
    }
    if a.api_add {
        items.push(menu::Item::new(
            actions::ID_API_ADD,
            "添加 API Key 账户…",
            true,
            false,
        ));
    }
    if a.profile_add {
        items.push(menu::Item::new(
            actions::ID_PROFILE_ADD,
            "添加独立 CLI 配置…",
            true,
            false,
        ));
    }
    if capability::auto_claim(id)
        && let Some(settings) = wb.claim_settings(id)
    {
        let editable =
            state.global_busy.is_none() && state.oauth.is_none() && state.busy.is_empty();
        items.push(menu::Item::new(
            actions::ID_AUTO_CLAIM,
            if settings.enabled {
                "自动领取：已开启"
            } else {
                "自动领取：已关闭"
            },
            editable,
            settings.enabled,
        ));
        items.push(menu::Item::new(
            actions::ID_AUTO_INTERVAL,
            &format!("自动领取间隔：{} 分钟", settings.interval_minutes),
            editable,
            false,
        ));
    }
    items
}

/// 底部「更多」按钮是否有可用的平台级项目。
pub(crate) fn platform_more_available(
    wb: &Workbench,
    id: PlatformId,
    state: &crate::app::types::PlatformState,
) -> bool {
    let a = Actions::new(id, state);
    a.import_accounts
        || a.export
        || a.api_add
        || a.profile_add
        || (capability::auto_claim(id) && wb.claim_settings(id).is_some())
}

fn menu_items(kind: MenuKind, wb: &Workbench, account_id: Option<&str>) -> Vec<menu::Item> {
    let id = wb.active();
    match kind {
        MenuKind::PlatformMore => match wb.active_state() {
            Some(state) => platform_more_items(id, wb, state),
            None => Vec::new(),
        },
        MenuKind::Account => {
            let Some(state) = wb.active_state() else {
                return Vec::new();
            };
            let Some(account) = account_id
                .and_then(|wanted| state.accounts.iter().find(|account| account.id == wanted))
            else {
                return Vec::new();
            };
            account_menu_items(id, wb, state, account)
        }
        MenuKind::Picker => {
            let mut items: Vec<menu::Item> = vec![
                menu::Item::new(actions::ID_TOOL_OVERVIEW, "总览", true, false),
                menu::Item::new(actions::ID_TOOL_AUTO_CLAIM, "定时任务", true, false),
            ];
            items.extend(wb.navigation_ids().enumerate().map(|(i, p)| {
                menu::Item::new(
                    actions::ID_PLATFORM_BASE + i as u32,
                    p.label(),
                    true,
                    p == id,
                )
            }));
            items.push(menu::Item::new(
                actions::ID_TOOL_ANALYSIS,
                "账号分析",
                true,
                false,
            ));
            items.push(menu::Item::new(
                actions::ID_TOOL_PROXY,
                "API 反代",
                true,
                false,
            ));
            if id.kind == PlatformKind::Codex {
                items.push(menu::Item::new(
                    actions::ID_TOOL_CODEX_CONFIG,
                    "Codex 配置",
                    true,
                    false,
                ));
            }
            items.push(menu::Item::new(
                actions::ID_TOOL_SETTINGS,
                "设置",
                true,
                false,
            ));
            items
        }
        MenuKind::Installation => {
            let ready = wb.minimax_ready();
            let desktop = wb
                .active_state()
                .and_then(|s| s.minimax.version())
                .is_some();
            vec![
                menu::Item::new(
                    actions::ID_MINIMAX_PICK,
                    "手动选择桌面版或 CLI…",
                    ready,
                    false,
                ),
                menu::Item::new(actions::ID_MINIMAX_RESET, "恢复自动检测", ready, false),
                menu::Item::new(
                    actions::ID_MINIMAX_OPEN,
                    "打开桌面版",
                    ready && desktop,
                    false,
                ),
                menu::Item::new(
                    actions::ID_OFFICIAL_GUIDE,
                    "CLI 安装说明",
                    !wb.guiding(),
                    false,
                ),
            ]
        }
        MenuKind::Manage => {
            let Some(state) = wb.active_state() else {
                return Vec::new();
            };
            let a = Actions::new(id, state);
            let mut items = vec![
                menu::Item::new(actions::ID_IMPORT, "导入当前账号", a.import, false),
                menu::Item::new(actions::ID_ADD, "添加账号…", a.add, false),
            ];
            if a.api_add {
                items.push(menu::Item::new(
                    actions::ID_API_ADD,
                    "添加 API Key 账户…",
                    true,
                    false,
                ));
            }
            if a.import_accounts {
                items.push(menu::Item::new(
                    actions::ID_IMPORT_ACCOUNTS,
                    "导入账号文件…",
                    true,
                    false,
                ));
            }
            if a.export {
                items.push(menu::Item::new(
                    actions::ID_EXPORT_ACCOUNTS,
                    "导出账号（含凭据）…",
                    true,
                    false,
                ));
            }
            items
        }
    }
}

/// 宽窗（显示左侧平台栏）判定。平台栏自身可滚动，高度门槛固定，不随平台数量上涨，
/// 否则新增平台会让原本显示侧栏的窗口退化成头部下拉选择。
const WIDE_MIN: (f32, f32) = (840.0, 576.0);

fn rail_visible(width: f32, height: f32) -> bool {
    width >= WIDE_MIN.0 && height >= WIDE_MIN.1
}

/// 侧栏底部右下角的设置图标命中区：36×36，距右侧 12 DIP、距底边 8 DIP，与版本号同一行。
fn settings_button_rect(footer: Rect) -> Rect {
    let side = 36.0;
    Rect::from_min_size(
        pos2(
            footer.right() - t::SPACE[3] - side,
            footer.bottom() - t::SPACE[2] - side,
        ),
        vec2(side, side),
    )
}

/// 有新版本时在设置图标左侧显示的「更新」按钮命中区；右缘紧邻设置图标留白。
fn update_button_rect(footer: Rect, size: egui::Vec2) -> Rect {
    let settings = settings_button_rect(footer);
    Rect::from_min_size(
        pos2(
            settings.left() - t::SPACE[2] - size.x,
            settings.center().y - size.y / 2.0,
        ),
        size,
    )
}

/// 按住窗口外圈 4 DIP 时命中的边 / 角；没有按住或落在右上窗控按钮上时为 None。
fn resize_edge(ctx: &egui::Context) -> Option<Edge> {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return None;
    }
    if !ctx.input(|i| i.pointer.primary_pressed()) {
        return None;
    }
    let pos = ctx.input(|i| i.pointer.interact_pos())?;
    let r = ctx.content_rect();
    let edge = 4.0;
    let left = pos.x < r.left() + edge;
    let right = pos.x > r.right() - edge;
    let top = pos.y < r.top() + edge;
    let bottom = pos.y > r.bottom() - edge;
    if !(left || right || top || bottom) {
        return None;
    }
    // 标题栏右上的窗口按钮不能被窗口缩放区吞掉。
    if top && pos.x > r.right() - 3.0 * t::CAPTION_BUTTON - 8.0 {
        return None;
    }
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(Edge::NorthWest),
        (_, true, true, _) => Some(Edge::NorthEast),
        (true, _, _, true) => Some(Edge::SouthWest),
        (_, true, _, true) => Some(Edge::SouthEast),
        (true, _, _, _) => Some(Edge::West),
        (_, true, _, _) => Some(Edge::East),
        (_, _, true, _) => Some(Edge::North),
        (_, _, _, true) => Some(Edge::South),
        _ => None,
    }
}

/// 把内嵌 PNG 解码为 egui 纹理；带 mipmap 以平滑缩小到标题栏尺寸。
fn load_texture(ctx: &egui::Context, name: &'static str, bytes: &[u8]) -> Option<TextureHandle> {
    image::load_from_memory(bytes).ok().map(|img| {
        let rgba = img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let options = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        ctx.load_texture(name, color, options)
    })
}
