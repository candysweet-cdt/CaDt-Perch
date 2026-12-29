//! 纯状态机：按稳定账号 ID 管理选择、忙碌、过期响应与提示；不做 I/O、不依赖 Win32。
//! 语义动作返回需要执行的后台命令；[`Workbench::apply`] 消费结果并给出后续命令。

use super::account_order::{self, Order, OrderError, Place, State as OrderState};
use super::types::{BusyKind, Command, GlobalBusy, Notice, NoticeKind, PlatformState};
use crate::core::{
    model::{Account, Edition, PlatformId, PlatformKind},
    settings::ProxyRoute,
};
use std::collections::{BTreeMap, BTreeSet};

mod apply;
pub(super) mod claim_all;
mod claims;
mod extras;
mod minimax;

use crate::platforms::codex::desktop::Presence;

impl Workbench {
    pub(in crate::app) fn begin_open_codex_desktop(&mut self, id: PlatformId) -> bool {
        if id != super::codex_desktop::ID || self.active() != id {
            return false;
        }
        let Some(s) = self.platforms.get_mut(&id) else {
            return false;
        };
        if s.accounts_loading || s.codex_desktop_opening || !s.codex_desktop.found() {
            return false;
        }
        s.codex_desktop_opening = true;
        s.notice = None;
        true
    }
    pub(in crate::app) fn apply_codex_scan(
        &mut self,
        id: PlatformId,
        r: u64,
        p: Presence,
        running: bool,
    ) {
        if id == super::codex_desktop::ID
            && let Some(s) = self.platforms.get_mut(&id)
            && s.list_request == r
            && s.accounts_loading
        {
            s.codex_desktop = p;
            s.codex_running = running;
        }
    }
    pub(in crate::app) fn finish_open_codex_desktop(
        &mut self,
        id: PlatformId,
        result: Result<(), crate::core::platform::PlatformError>,
    ) {
        if id == super::codex_desktop::ID
            && let Some(s) = self.platforms.get_mut(&id)
            && s.codex_desktop_opening
        {
            s.codex_desktop_opening = false;
            s.notice = Some(match result {
                Ok(()) => {
                    s.codex_running = true;
                    Notice {
                        kind: NoticeKind::Info,
                        text: "已请求打开桌面版。没有更改现有登录。".into(),
                    }
                }
                Err(e) => Notice {
                    kind: NoticeKind::Warning,
                    text: e.to_string(),
                },
            });
        }
    }
}
pub(crate) const MAX_LABEL_CHARS: usize = 80;
pub(crate) const LABEL_ERROR: &str = "别名应为 1–80 个字符。";
const SPAWN_ERROR: &str = "后台任务没有启动，请稍后重试。";

pub struct Workbench {
    platforms: BTreeMap<PlatformId, PlatformState>,
    active: PlatformId,
    // 导航只记住本次运行每个平台最后一次查看的区服；账号等数据仍严格按完整 ID 隔离。
    destinations: BTreeMap<PlatformKind, PlatformId>,
    next_request: u64,
    codex_query_at: Option<std::time::Instant>,
    orders: BTreeMap<PlatformId, OrderState>,
    pub(crate) browser: super::browser::Book,
    opening_guides: std::collections::BTreeSet<PlatformId>,
    batch: Option<claim_all::Batch>,
    /// 界面读取用的逐账号网络出口快照；只含与平台缺省不同的显式设置。
    account_proxy: BTreeMap<String, ProxyRoute>,
    /// 已冻结账号键（`"<平台键>|<账号 id>"`）快照；由应用层从设置同步。
    frozen: BTreeSet<String>,
}

impl Workbench {
    pub fn new(ids: impl IntoIterator<Item = PlatformId>) -> Self {
        let mut platforms = BTreeMap::new();
        let mut first = None;
        let mut destinations = BTreeMap::new();
        for id in ids {
            if first.is_none() {
                first = Some(id);
            }
            platforms.entry(id).or_default();
            destinations.entry(id.kind).or_insert(id);
        }
        let orders = platforms
            .keys()
            .copied()
            .filter(|id| account_order::local_support(*id))
            .map(|id| (id, OrderState::Loading))
            .collect();
        let browser = super::browser::Book::new(platforms.keys().copied());
        Self {
            browser,
            orders,
            opening_guides: Default::default(),
            batch: None,
            account_proxy: BTreeMap::new(),
            frozen: BTreeSet::new(),
            codex_query_at: None,
            active: first.unwrap_or(PlatformId::new(PlatformKind::WorkBuddy, Edition::China)),
            platforms,
            destinations,
            next_request: 0,
        }
    }

    pub fn platform_ids(&self) -> impl Iterator<Item = PlatformId> + '_ {
        self.platforms.keys().copied()
    }

    /// 宽屏侧栏和窄屏选择器共享同一份顺序和目标，不能拿分组后的下标去查原始注册表。
    pub(crate) fn navigation_ids(&self) -> impl ExactSizeIterator<Item = PlatformId> + '_ {
        self.destinations.values().copied()
    }

    pub(crate) fn active_editions(&self) -> Option<[PlatformId; 2]> {
        let ids = [Edition::China, Edition::International]
            .map(|edition| PlatformId::new(self.active.kind, edition));
        ids.iter()
            .all(|id| self.platforms.contains_key(id))
            .then_some(ids)
    }

    pub fn active(&self) -> PlatformId {
        self.active
    }

    pub fn state(&self, platform: PlatformId) -> Option<&PlatformState> {
        self.platforms.get(&platform)
    }

    pub(crate) fn display_state(&self) -> Option<&PlatformState> {
        self.browser
            .view(self.active)
            .or_else(|| self.active_state())
    }
    pub fn active_state(&self) -> Option<&PlatformState> {
        self.platforms.get(&self.active)
    }

    /// 可拖拽/移动的账号组：MiniMax 叠加页只排桌面账号，CLI 配置保持原顺序。
    pub(crate) fn reorder_rows<'a>(&self, state: &'a PlatformState) -> Vec<&'a Account> {
        if self.active.kind == PlatformKind::MiniMax {
            state
                .accounts
                .iter()
                .filter(|a| a.source == crate::core::model::AccountSource::Desktop)
                .collect()
        } else {
            state.accounts.iter().collect()
        }
    }

    pub(crate) fn can_reorder(&self) -> bool {
        self.orders.get(&self.active).is_some_and(OrderState::ready)
            && self.active_state().is_some_and(|s| {
                self.reorder_rows(s).len() > 1
                    && !s.accounts_loading
                    && s.accounts_error.is_none()
                    && s.global_busy.is_none()
            })
    }
    pub(crate) fn order_notice(&self) -> Option<&'static str> {
        self.orders.get(&self.active).and_then(OrderState::notice)
    }

    /// 同步逐账号网络出口快照（来自设置）。
    pub(crate) fn sync_account_proxy(&mut self, routes: &BTreeMap<String, ProxyRoute>) {
        self.account_proxy = routes.clone();
    }

    /// 指定账号的网络出口；未显式配置时按平台缺省（境外平台跟随系统代理）。
    pub(crate) fn account_proxy_route(&self, platform: PlatformId, account_id: &str) -> ProxyRoute {
        self.account_proxy
            .get(&crate::core::settings::account_proxy_key(
                platform, account_id,
            ))
            .copied()
            .unwrap_or_else(|| crate::core::settings::default_proxy_route(platform))
    }

    /// 更新单个账号的网络出口快照（持久化由应用层负责）。
    /// 与平台缺省相同的选择不留在快照里，和设置文件的存法一致。
    pub(crate) fn set_account_proxy_route(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        route: ProxyRoute,
    ) {
        let key = crate::core::settings::account_proxy_key(platform, account_id);
        if route == crate::core::settings::default_proxy_route(platform) {
            self.account_proxy.remove(&key);
        } else {
            self.account_proxy.insert(key, route);
        }
    }

    /// 同步已冻结账号快照（来自设置）。
    pub(crate) fn sync_frozen_accounts(&mut self, keys: &BTreeSet<String>) {
        self.frozen = keys.clone();
    }

    /// 指定账号是否已冻结；未同步或未配置时为未冻结。
    pub(crate) fn is_frozen(&self, platform: PlatformId, account_id: &str) -> bool {
        self.frozen
            .contains(&crate::core::settings::frozen_account_key(
                platform, account_id,
            ))
    }

    /// 更新单个账号的冻结快照（持久化由应用层负责）。
    pub(crate) fn set_frozen_account(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        frozen: bool,
    ) {
        let key = crate::core::settings::frozen_account_key(platform, account_id);
        if frozen {
            self.frozen.insert(key);
        } else {
            self.frozen.remove(&key);
        }
    }

    /// 全部冻结键快照；反代用它同步排除账号。
    pub(crate) fn frozen_keys(&self) -> &BTreeSet<String> {
        &self.frozen
    }

    /// 给指定平台设置一条操作反馈（覆盖旧提示）。
    pub(crate) fn set_notice(
        &mut self,
        platform: PlatformId,
        kind: NoticeKind,
        text: impl Into<String>,
    ) {
        if let Some(state) = self.platforms.get_mut(&platform) {
            state.notice = Some(Notice {
                kind,
                text: text.into(),
            });
        }
    }
    pub(super) fn begin_order(
        &mut self,
        platform: PlatformId,
        step: &Place,
    ) -> Option<Vec<String>> {
        if platform != self.active || !self.can_reorder() {
            return None;
        }
        let state = self.platforms.get(&platform)?;
        let visible: Vec<String> = self
            .reorder_rows(state)
            .into_iter()
            .map(|a| a.id.clone())
            .collect();
        let rows: Vec<&Account> = self.reorder_rows(state);
        if !Order::changes_refs(&rows, step) {
            return None;
        }
        let state = self.orders.get_mut(&platform)?;
        let OrderState::Ready { items, .. } = state else {
            return None;
        };
        *state = OrderState::Saving(std::mem::take(items));
        Some(visible)
    }
    pub(super) fn load_order(&mut self, id: PlatformId, result: Result<Order, OrderError>) {
        let Some(state) = self.orders.get_mut(&id) else {
            return;
        };
        if matches!(state, OrderState::Loading) {
            *state = match result {
                Ok(items) => OrderState::Ready {
                    items,
                    notice: None,
                },
                Err(e) => OrderState::Failed(e),
            };
            self.arrange(id);
        }
    }
    pub(super) fn finish_order(&mut self, id: PlatformId, result: Result<Order, OrderError>) {
        let Some(state) = self.orders.get_mut(&id) else {
            return;
        };
        if let OrderState::Saving(old) = state {
            let (items, notice) = match result {
                Ok(items) => (items, "顺序已保存"),
                Err(e) => (std::mem::take(old), e.notice()),
            };
            *state = OrderState::Ready {
                items,
                notice: Some(notice),
            };
            self.arrange(id);
        }
    }
    pub(super) fn arrange(&mut self, id: PlatformId) {
        if let Some(order) = self.orders.get(&id).and_then(OrderState::order)
            && let Some(s) = self.platforms.get_mut(&id)
        {
            order.arrange(&mut s.accounts);
        }
    }
    pub(super) fn order_pending(&self) -> bool {
        self.orders
            .values()
            .any(|s| matches!(s, OrderState::Loading | OrderState::Saving(_)))
    }

    fn advance(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    /// 切换侧栏平台；首次进入某平台时自动发起一次列表刷新。
    pub fn select_platform(&mut self, platform: PlatformId) -> Vec<Command> {
        if !self.platforms.contains_key(&platform) {
            return Vec::new();
        }
        if self.active != platform {
            self.browser.abandon_prompt(self.active);
        }
        self.active = platform;
        self.destinations.insert(platform.kind, platform);
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.overview_only {
            state.overview_only = false;
            if state.accounts_loading {
                state.relist_only = false;
                return Vec::new();
            }
            if state.accounts_error.is_none() {
                return self.refresh_in_background(platform);
            }
        }
        if state.list_request == 0 && !state.accounts_loading {
            self.refresh_platform(platform)
        } else {
            Vec::new()
        }
    }

    /// 后台刷新关闭时，总览只预读本机列表；首次进入平台仍按原约定查询状态。
    pub(super) fn preload_overview(&mut self, platform: PlatformId) -> Vec<Command> {
        let commands = self.ensure_warmup_accounts(platform);
        if !commands.is_empty()
            && let Some(state) = self.platforms.get_mut(&platform)
        {
            state.overview_only = true;
        }
        commands
    }

    fn refresh_platform(&mut self, platform: PlatformId) -> Vec<Command> {
        if self.claiming_all(platform) {
            return Vec::new();
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.overview_only = false;
        state.list_request = request;
        state.accounts_loading = true;
        state.accounts_error = None;
        // 「只重读列表」只属于发出它的那次请求：在途的重读被这里的刷新取代后，
        // 旧响应会因请求号不匹配被丢弃，这次刷新仍要查询积分与签到。
        state.relist_only = false;
        vec![Command::Refresh { platform, request }]
    }

    /// 从官方客户端返回时只重读本地列表，避免每次切回窗口都批量查询额度。
    pub(crate) fn resume_client_login(&mut self) -> Vec<Command> {
        let id = self.active;
        if !matches!(id.kind, PlatformKind::WorkBuddy | PlatformKind::ZCode)
            || !self
                .active_state()
                .is_some_and(|s| s.list_request != 0 && s.busy.is_empty())
        {
            return Vec::new();
        }
        let commands = self.relist(id);
        if !commands.is_empty()
            && let Some(state) = self.platforms.get_mut(&id)
        {
            state.relist_only = true;
        }
        commands
    }

    /// 刷新当前平台的账号列表；结果到达后会自动查询每个账号的积分与签到状态。
    pub fn refresh(&mut self) -> Vec<Command> {
        self.refresh_platform(self.active)
    }

    /// 脱敏显示设置变化后：当前平台立即重读账号列表，其余已加载的平台在下次进入时重读。
    pub fn refresh_details_after_privacy_change(&mut self) -> Vec<Command> {
        for (id, state) in self.platforms.iter_mut() {
            if *id != self.active {
                // 复位为“尚未加载”，让 select_platform 下次进入时重新读取列表；
                // 在途结果因请求号不匹配会被丢弃，同时清掉加载标记避免卡在“加载中”。
                state.overview_only = false;
                state.list_request = 0;
                state.accounts_loading = false;
            }
        }
        let commands = self.refresh_platform(self.active);
        if let Some(state) = self.platforms.get_mut(&self.active)
            && !commands.is_empty()
        {
            // 当前平台只重读列表，不因一次展示设置变化重新查询所有账号的积分与签到。
            state.relist_only = true;
        }
        commands
    }

    /// 选择账号（稳定 ID）；传入不存在的 ID 时保持原选择，返回是否发生变化。
    pub fn select_account(&mut self, account_id: Option<&str>) -> bool {
        let Some(state) = self.platforms.get_mut(&self.active) else {
            return false;
        };
        let next = account_id
            .filter(|id| state.accounts.iter().any(|account| account.id == *id))
            .map(str::to_string);
        if account_id.is_some() && next.is_none() {
            return false;
        }
        if state.selected == next {
            return false;
        }
        state.selected = next;
        true
    }

    fn begin_account_op(
        &mut self,
        account_id: &str,
        kind: BusyKind,
        make: impl FnOnce(PlatformId, u64, &str) -> Command,
    ) -> Vec<Command> {
        let platform = self.active;
        {
            let Some(state) = self.platforms.get(&platform) else {
                return Vec::new();
            };
            if state.global_busy.is_some()
                || state.oauth.is_some()
                || state.busy.contains_key(account_id)
            {
                return Vec::new();
            }
            if !state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
            {
                return Vec::new();
            }
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.busy.insert(account_id.to_string(), kind);
        state.op_requests.insert(account_id.to_string(), request);
        state.notice = None;
        vec![make(platform, request, account_id)]
    }

    pub fn switch_account(&mut self, account_id: &str) -> Vec<Command> {
        let commands =
            self.begin_account_op(account_id, BusyKind::Switching, |platform, request, id| {
                Command::Switch {
                    platform,
                    request,
                    account_id: id.to_string(),
                }
            });
        // 仅响应发起时的选择；异步回执不能再抢走用户后来选中的行。
        if !commands.is_empty() {
            if self.active.kind == PlatformKind::Codex
                && let Some(s) = self.platforms.get_mut(&self.active)
            {
                // Reopening the official terminal can change its authenticated account. Never carry
                // a cached or concurrently arriving quota across that boundary.
                s.status_requests.remove(account_id);
                s.statuses.remove(account_id);
            }
            self.select_account(Some(account_id));
        }
        commands
    }

    pub(super) fn begin_profile_login(&mut self, account_id: &str) -> Vec<Command> {
        if !super::official::profile(self.active).is_some_and(|p| p.can_login())
            || !self.active_state().is_some_and(|s| {
                matches!(s.install, super::types::InstallView::Present(_))
                    && !s.accounts_loading
                    && s.accounts_error.is_none()
            })
        {
            return Vec::new();
        }
        self.begin_account_op(
            account_id,
            BusyKind::ProfileLogin,
            |platform, request, id| Command::ProfileLogin {
                platform,
                request,
                account_id: id.to_string(),
            },
        )
    }
    pub(crate) fn guiding(&self) -> bool {
        self.opening_guides.contains(&self.active)
    }
    pub(super) fn begin_guide(&mut self, id: PlatformId) -> bool {
        self.active == id && self.opening_guides.insert(id)
    }
    pub(super) fn finish_guide(&mut self, id: PlatformId, opened: bool) {
        if super::browser::Site::active(id).is_some() {
            if self.opening_guides.remove(&id) && !opened {
                self.browser.guide_failed(id);
            }
            return;
        }
        if self.opening_guides.remove(&id)
            && !opened
            && let Some(state) = self.platforms.get_mut(&id)
        {
            state.notice = Some(Notice {
                kind: NoticeKind::Warning,
                text: "未能打开浏览器，请在官方客户端查看说明。".into(),
            });
        }
    }

    pub fn claim_daily(&mut self, account_id: &str) -> Vec<Command> {
        self.begin_account_op(account_id, BusyKind::Claiming, |platform, request, id| {
            Command::Claim {
                platform,
                request,
                account_id: id.to_string(),
            }
        })
    }

    pub fn remove_account(&mut self, account_id: &str) -> Vec<Command> {
        self.begin_account_op(account_id, BusyKind::Removing, |platform, request, id| {
            Command::Remove {
                platform,
                request,
                account_id: id.to_string(),
            }
        })
    }

    pub fn rename_account(&mut self, account_id: &str, label: &str) -> Vec<Command> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
            let platform = self.active;
            if let Some(state) = self.platforms.get_mut(&platform) {
                state.notice = Some(Notice {
                    kind: NoticeKind::Warning,
                    text: LABEL_ERROR.into(),
                });
            }
            return Vec::new();
        }
        self.begin_account_op(account_id, BusyKind::Renaming, |platform, request, id| {
            Command::Rename {
                platform,
                request,
                account_id: id.to_string(),
                label: label.to_string(),
            }
        })
    }

    fn begin_global_op(
        &mut self,
        busy: GlobalBusy,
        make: impl FnOnce(PlatformId, u64) -> Command,
    ) -> Vec<Command> {
        let platform = self.active;
        {
            let Some(state) = self.platforms.get(&platform) else {
                return Vec::new();
            };
            if state.global_busy.is_some() || state.oauth.is_some() || !state.busy.is_empty() {
                return Vec::new();
            }
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.global_busy = Some(busy);
        state.global_request = request;
        state.notice = None;
        vec![make(platform, request)]
    }

    /// 导入客户端当前登录（显式重新绑定已解绑账号）。
    pub fn import_current(&mut self) -> Vec<Command> {
        self.begin_global_op(GlobalBusy::Importing, |platform, request| {
            Command::ImportCurrent { platform, request }
        })
    }

    /// 添加账号：等待用户在客户端完成登录后再导入。
    pub fn add_account(&mut self) -> Vec<Command> {
        self.begin_global_op(GlobalBusy::Adding, |platform, request| {
            Command::AddAccount { platform, request }
        })
    }

    /// 经用户确认后：关闭正在运行的客户端，再准备添加新账号。
    pub fn close_and_add_account(&mut self) -> Vec<Command> {
        self.begin_global_op(GlobalBusy::Adding, |platform, request| {
            Command::AddAccountClose { platform, request }
        })
    }

    pub(crate) fn codex_query_ready(&self, now: std::time::Instant) -> bool {
        self.codex_query_at
            .is_none_or(|at| now.saturating_duration_since(at) >= std::time::Duration::from_secs(3))
    }

    /// Explicit action for one selected profile. Refreshing a list or opening a row never queries quota.
    pub(crate) fn codex_usage(&mut self, account_id: &str) -> Vec<Command> {
        let id = self.active;
        let now = std::time::Instant::now();
        if !self.codex_query_ready(now)
            || id.kind != PlatformKind::Codex
            || id.edition != Edition::International
            || !self.active_state().is_some_and(|s| {
                s.selected.as_deref() == Some(account_id)
                    && matches!(s.install, super::types::InstallView::Present(_))
                    && !s.accounts_loading
                    && s.accounts_error.is_none()
                    && s.busy.is_empty()
                    && s.global_busy.is_none()
                    && s.status_requests.is_empty()
            })
        {
            return Vec::new();
        }
        if let Some(s) = self.platforms.get_mut(&id) {
            s.notice = None;
        }
        let command = self.start_status(id, account_id);
        if command.is_some() {
            self.codex_query_at = Some(now);
        }
        command.into_iter().collect()
    }
    /// 定时/手动发起的单账号额度刷新；同一账号已有在途查询时跳过这次，
    /// 避免连点刷新叠出多个并发请求（更容易触发上游限流或令牌刷新竞态）。
    pub(crate) fn auto_refresh_status(
        &mut self,
        platform: PlatformId,
        account_id: &str,
    ) -> Vec<Command> {
        self.start_status_with(platform, account_id, false)
            .into_iter()
            .collect()
    }

    /// 写操作完成后、网络出口改变后等必须拿到最新读数的刷新：
    /// 即使已有在途查询也重新发起，旧回执因请求号不匹配被丢弃。
    pub(crate) fn replace_status(
        &mut self,
        platform: PlatformId,
        account_id: &str,
    ) -> Vec<Command> {
        self.start_status(platform, account_id)
            .into_iter()
            .collect()
    }

    fn start_status(&mut self, platform: PlatformId, account_id: &str) -> Option<Command> {
        self.start_status_with(platform, account_id, true)
    }

    fn start_status_with(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        replace: bool,
    ) -> Option<Command> {
        {
            let state = self.platforms.get(&platform)?;
            if state.global_busy.is_some() || state.busy.contains_key(account_id) {
                return None;
            }
            // 同一账号已有在途查询时不再重复发：连点刷新会叠出多个并发请求，
            // 更容易触发上游限流或令牌刷新竞态，随后又显示成「暂不可用」。
            if !replace && state.status_requests.contains_key(account_id) {
                return None;
            }
            if !state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
            {
                return None;
            }
        }
        let request = self.advance();
        let state = self.platforms.get_mut(&platform)?;
        state
            .status_requests
            .insert(account_id.to_string(), request);
        state
            .statuses
            .entry(account_id.to_string())
            .or_default()
            .loading = true;
        Some(Command::Status {
            platform,
            request,
            account_id: account_id.to_string(),
        })
    }

    /// 后台刷新一个平台（不一定是当前显示的那个）：列表还没加载过就先加载；
    /// 已加载则只重新查询桌面账号的额度，不改选择，也不碰 CLI 独立配置。
    /// 平台正忙（导入、切换、领取、加载中或上次读取失败）时什么都不做。
    pub(crate) fn refresh_in_background(&mut self, platform: PlatformId) -> Vec<Command> {
        {
            let Some(state) = self.platforms.get(&platform) else {
                return Vec::new();
            };
            let busy = state.global_busy.is_some()
                || state.oauth.is_some()
                || !state.busy.is_empty()
                || state.accounts_loading
                || state.accounts_error.is_some();
            if busy {
                return Vec::new();
            }
            if state.list_request == 0 {
                return self.refresh_platform(platform);
            }
        }
        let Some(state) = self.platforms.get(&platform) else {
            return Vec::new();
        };
        let ids: Vec<String> = state
            .accounts
            .iter()
            .filter(|account| matches!(account.source, crate::core::model::AccountSource::Desktop))
            .filter(|account| !self.is_frozen(platform, &account.id))
            .filter(|account| {
                !state
                    .statuses
                    .get(&account.id)
                    .is_some_and(|status| status.loading)
            })
            .map(|account| account.id.clone())
            .collect();
        ids.iter()
            .filter_map(|id| self.start_status(platform, id))
            .collect()
    }

    /// 是否还有账号列表或额度查询在途；提醒要等这一轮查询结束再汇总。
    pub(crate) fn any_status_loading(&self) -> bool {
        self.platforms
            .values()
            .any(|state| state.statuses.values().any(|status| status.loading))
    }

    /// 整库恢复后让一个平台重读账号列表（不改变当前选择）。
    /// 平台正忙（导入、切换、领取或列表读取中）时不动，新账号会在下次刷新时出现。
    pub(crate) fn relist(&mut self, platform: PlatformId) -> Vec<Command> {
        let quiet = self.platforms.get(&platform).is_some_and(|state| {
            state.global_busy.is_none() && state.oauth.is_none() && !state.accounts_loading
        });
        if quiet {
            self.refresh_platform(platform)
        } else {
            Vec::new()
        }
    }

    /// 后台定时任务（Codex 自动预热）的账号列表兜底：从未加载或上次加载失败时重读列表。
    /// 只重读账号列表，不发起一批额度查询（额度由预热完成后或后台刷新按需查询）；
    /// 平台正忙或正在加载时返回空，由调用方下一帧再试。
    pub(crate) fn ensure_warmup_accounts(&mut self, platform: PlatformId) -> Vec<Command> {
        let needs = self.platforms.get(&platform).is_some_and(|state| {
            !state.accounts_loading
                && (state.list_request == 0 || state.accounts_error.is_some())
                && state.global_busy.is_none()
                && state.busy.is_empty()
        });
        if !needs {
            return Vec::new();
        }
        let commands = self.refresh_platform(platform);
        if !commands.is_empty()
            && let Some(state) = self.platforms.get_mut(&platform)
        {
            state.relist_only = true;
        }
        commands
    }
}

#[cfg(test)]
mod tests;
