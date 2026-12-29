//! 扩展操作的状态机：OAuth 添加、API Key 账户、导入导出、预热与重置卡。
//! 与主状态机一样只做纯状态转换与命令生成；I/O 全部交给后台命令。

use super::super::types::{
    BusyKind, Command, GlobalBusy, Notice, NoticeKind, OAuthView, ResetCardsView,
};
use super::Workbench;
use crate::core::{
    model::{Account, PlatformId, ResetCredit},
    platform::{OAuthPrompt, PlatformError},
};
use std::path::PathBuf;

impl Workbench {
    pub(crate) fn notify(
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
        // 后台管理器只在持有当前窗口状态时由主线程调用。
    }

    fn oauth_idle(&self, id: PlatformId, state: &super::super::types::PlatformState) -> bool {
        id == self.active
            && state.oauth.is_none()
            && state.global_busy.is_none()
            && state.busy.is_empty()
            && !state.accounts_loading
    }

    pub(crate) fn begin_platform_oauth(&mut self, id: PlatformId) -> Vec<Command> {
        let Some(state) = self.platforms.get(&id) else {
            return Vec::new();
        };
        if !self.oauth_idle(id, state) {
            return Vec::new();
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&id) else {
            return Vec::new();
        };
        state.oauth = Some(OAuthView {
            request,
            url: None,
            busy: true,
            error: None,
        });
        state.notice = None;
        vec![Command::StartOAuth {
            platform: id,
            request,
        }]
    }

    pub(crate) fn submit_oauth(&mut self, id: PlatformId, code: String) -> Vec<Command> {
        if id != self.active {
            return Vec::new();
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&id) else {
            return Vec::new();
        };
        let Some(view) = state.oauth.as_mut() else {
            return Vec::new();
        };
        if view.url.is_none() || view.busy {
            return Vec::new();
        }
        view.request = request;
        view.busy = true;
        view.error = None;
        vec![Command::CompleteOAuth {
            platform: id,
            request,
            code: code.trim().to_owned(),
        }]
    }

    pub(crate) fn cancel_platform_oauth(&mut self, id: PlatformId) {
        if id != self.active {
            return;
        }
        if let Some(state) = self.platforms.get_mut(&id)
            && state.oauth.take().is_some()
        {
            state.notice = Some(Notice {
                kind: NoticeKind::Info,
                text: "已取消添加账号。".into(),
            });
        }
    }

    pub(super) fn apply_oauth_started(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<OAuthPrompt, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        let Some(view) = state.oauth.as_mut() else {
            return Vec::new();
        };
        if view.request != request {
            return Vec::new();
        }
        match result {
            Ok(prompt) => {
                view.url = Some(prompt.url);
                view.busy = false;
            }
            Err(error) => {
                state.oauth = None;
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: format!("添加账号未完成：{error}"),
                });
            }
        }
        Vec::new()
    }

    pub(super) fn apply_oauth_completed(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<Account, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        let Some(view) = state.oauth.as_ref() else {
            return Vec::new();
        };
        if view.request != request {
            return Vec::new();
        }
        match result {
            Ok(account) => {
                state.oauth = None;
                let label = account.label.trim();
                let name = if label.is_empty() { "未命名" } else { label };
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: format!(
                        "已添加账号「{name}」。桌面登录未切换，选择「切换并启动」后生效。"
                    ),
                });
                self.refresh_platform(platform)
            }
            Err(error) => {
                if let Some(view) = state.oauth.as_mut() {
                    view.busy = false;
                    view.error = Some(error.to_string());
                }
                Vec::new()
            }
        }
    }

    pub(crate) fn begin_export_accounts(&mut self, id: PlatformId, path: PathBuf) -> Vec<Command> {
        if id != self.active {
            return Vec::new();
        }
        if self
            .platforms
            .get(&id)
            .is_some_and(|state| state.oauth.is_some() || state.accounts_loading)
        {
            return Vec::new();
        }
        self.begin_global_op(GlobalBusy::Exporting, move |platform, request| {
            Command::ExportAccounts {
                platform,
                request,
                path,
            }
        })
    }

    pub(crate) fn begin_import_accounts(&mut self, id: PlatformId, path: PathBuf) -> Vec<Command> {
        if id != self.active {
            return Vec::new();
        }
        if self
            .platforms
            .get(&id)
            .is_some_and(|state| state.oauth.is_some() || state.accounts_loading)
        {
            return Vec::new();
        }
        self.begin_global_op(GlobalBusy::ImportingFile, move |platform, request| {
            Command::ImportAccounts {
                platform,
                request,
                path,
            }
        })
    }

    pub(crate) fn begin_add_api(
        &mut self,
        id: PlatformId,
        label: String,
        base_url: String,
        api_key: String,
        model: String,
    ) -> Vec<Command> {
        if id != self.active {
            return Vec::new();
        }
        if self
            .platforms
            .get(&id)
            .is_some_and(|state| state.oauth.is_some() || state.accounts_loading)
        {
            return Vec::new();
        }
        self.begin_global_op(GlobalBusy::AddingApi, move |platform, request| {
            Command::AddApiAccount {
                platform,
                request,
                label,
                base_url,
                api_key,
                model,
            }
        })
    }

    pub(super) fn apply_exported(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<(), PlatformError>,
    ) {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return;
        };
        if state.global_request != request || state.global_busy != Some(GlobalBusy::Exporting) {
            return;
        }
        state.global_busy = None;
        state.global_request = 0;
        state.notice = Some(match result {
            Ok(()) => Notice {
                kind: NoticeKind::Success,
                text: "已导出账号文件。文件内含登录凭据，请妥善保管。".into(),
            },
            Err(error) => Notice {
                kind: NoticeKind::Danger,
                text: format!("导出未完成：{error}"),
            },
        });
    }

    pub(super) fn apply_imported_accounts(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<usize, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.global_request != request || state.global_busy != Some(GlobalBusy::ImportingFile) {
            return Vec::new();
        }
        state.global_busy = None;
        state.global_request = 0;
        match result {
            Ok(count) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: format!("已导入 {count} 个账号。"),
                });
                self.refresh_platform(platform)
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: format!("导入未完成：{error}"),
                });
                Vec::new()
            }
        }
    }

    pub(super) fn apply_api_added(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<Account, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.global_request != request || state.global_busy != Some(GlobalBusy::AddingApi) {
            return Vec::new();
        }
        state.global_busy = None;
        state.global_request = 0;
        match result {
            Ok(account) => {
                let label = account.label.trim();
                let name = if label.is_empty() { "未命名" } else { label };
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: format!("已添加 API Key 账户「{name}」。选择「切换并启动」后生效。"),
                });
                self.refresh_platform(platform)
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: format!("添加 API Key 账户未完成：{error}"),
                });
                Vec::new()
            }
        }
    }

    pub(crate) fn begin_warmup(&mut self, account_id: &str) -> Vec<Command> {
        if self
            .platforms
            .get(&self.active)
            .is_some_and(|state| state.oauth.is_some() || state.reset_cards.open)
        {
            return Vec::new();
        }
        let commands =
            self.begin_account_op(account_id, BusyKind::Warming, |platform, request, id| {
                Command::Warmup {
                    platform,
                    request,
                    account_id: id.to_string(),
                }
            });
        if !commands.is_empty() {
            self.select_account(Some(account_id));
            self.set_notice(
                self.active,
                NoticeKind::Info,
                "正在核实 5 小时窗口，满额时会间隔 8 秒复查，请勿重复点击。",
            );
        }
        commands
    }

    pub(super) fn apply_warmed_up(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<String, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.op_requests.get(&account_id) != Some(&request) {
            return Vec::new();
        }
        state.op_requests.remove(&account_id);
        state.busy.remove(&account_id);
        match result {
            Ok(text) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Info,
                    text,
                });
                self.start_status(platform, &account_id)
                    .into_iter()
                    .collect()
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Warning,
                    text: error.to_string(),
                });
                Vec::new()
            }
        }
    }

    pub(crate) fn begin_list_reset_credits(&mut self, account_id: &str) -> Vec<Command> {
        let platform = self.active;
        let Some(state) = self.platforms.get(&platform) else {
            return Vec::new();
        };
        if state.oauth.is_some()
            || state.global_busy.is_some()
            || !state.busy.is_empty()
            || state.reset_cards.loading
            || !state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
        {
            return Vec::new();
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.reset_cards = ResetCardsView {
            open: true,
            loading: true,
            request,
            account_id: Some(account_id.to_string()),
            error: None,
            cards: Vec::new(),
        };
        state.notice = None;
        vec![Command::ListResetCredits {
            platform,
            request,
            account_id: account_id.to_string(),
        }]
    }

    pub(crate) fn close_reset_cards(&mut self, platform: PlatformId) {
        if platform != self.active {
            return;
        }
        if let Some(state) = self.platforms.get_mut(&platform) {
            state.reset_cards = ResetCardsView::default();
        }
    }

    pub(super) fn apply_reset_credits(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<Vec<ResetCredit>, PlatformError>,
    ) {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return;
        };
        if !state.reset_cards.open
            || state.reset_cards.request != request
            || state.reset_cards.account_id.as_deref() != Some(account_id.as_str())
        {
            return;
        }
        state.reset_cards.loading = false;
        match result {
            Ok(cards) => {
                state.reset_cards.cards = cards;
                state.reset_cards.error = None;
            }
            Err(error) => {
                state.reset_cards.cards.clear();
                state.reset_cards.error = Some(error.to_string());
            }
        }
    }

    pub(crate) fn begin_consume_reset_credit(
        &mut self,
        account_id: &str,
        credit_id: &str,
    ) -> Vec<Command> {
        let ready = self.platforms.get(&self.active).is_some_and(|state| {
            state.reset_cards.open
                && !state.reset_cards.loading
                && state.reset_cards.account_id.as_deref() == Some(account_id)
        });
        if !ready {
            return Vec::new();
        }
        let credit = credit_id.to_owned();
        let commands = self.begin_account_op(
            account_id,
            BusyKind::Resetting,
            move |platform, request, id| Command::ConsumeResetCredit {
                platform,
                request,
                account_id: id.to_string(),
                credit_id: credit,
            },
        );
        if !commands.is_empty()
            && let Some(state) = self.platforms.get_mut(&self.active)
        {
            state.reset_cards.loading = true;
            state.reset_cards.error = None;
        }
        commands
    }

    pub(super) fn apply_reset_credit_used(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<String, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.op_requests.get(&account_id) != Some(&request) {
            return Vec::new();
        }
        state.op_requests.remove(&account_id);
        state.busy.remove(&account_id);
        state.reset_cards = ResetCardsView::default();
        match result {
            Ok(text) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text,
                });
                self.start_status(platform, &account_id)
                    .into_iter()
                    .collect()
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: error.to_string(),
                });
                Vec::new()
            }
        }
    }
}
