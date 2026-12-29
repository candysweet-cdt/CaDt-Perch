//! 状态机的后台结果处理：按请求号识别过期响应，更新视图状态并给出后续命令。

use super::super::types::{Command, InstallView, JobResult, Notice, NoticeKind};
use super::{SPAWN_ERROR, Workbench};
use crate::core::model::{
    Account, AccountSource, CheckinState, ClaimOffer, ClaimOutcome, CreditsState, PlatformId,
    PlatformKind,
};
use crate::core::platform::{Installation, PlatformError};
use std::collections::BTreeSet;

/// 刷新后是否自动查询该账号的积分与签到：
/// 桌面账号可以查询；CLI 独立配置不查询；Codex 等仅按需查询的平台保持不自动查询。
fn auto_status(_platform: PlatformId, account: &Account) -> bool {
    matches!(account.source, AccountSource::Desktop)
}

impl Workbench {
    /// 消费后台结果；返回需要继续派发的命令。过期结果（请求号不匹配）直接丢弃。
    pub fn apply(&mut self, platform: PlatformId, result: JobResult) -> Vec<Command> {
        match result {
            JobResult::Refreshed {
                request,
                installation,
                accounts,
            } => self.apply_refreshed(platform, request, installation, accounts),
            JobResult::Status {
                request,
                account_id,
                credits,
                checkin,
                offers,
            } => self.apply_status(platform, request, account_id, credits, checkin, offers),
            JobResult::Switched {
                request,
                account_id,
                result,
            } => self.apply_switched(platform, request, account_id, result),
            JobResult::ProfileLogin {
                request,
                account_id,
                result,
            } => {
                if let Some(state) = self.platforms.get_mut(&platform)
                    && state.op_requests.get(&account_id) == Some(&request)
                {
                    state.op_requests.remove(&account_id);
                    state.busy.remove(&account_id);
                    state.notice = Some(match result {
                        Ok(()) => Notice {
                            kind: NoticeKind::Info,
                            text: "已打开官方登录入口，请本人授权；尚未确认登录。".into(),
                        },
                        Err(error) => Notice {
                            kind: NoticeKind::Danger,
                            text: format!("官方登录入口未打开：{error}"),
                        },
                    });
                }
                Vec::new()
            }
            JobResult::BatchClaimed {
                request,
                account_id,
                result,
                credits,
            } => self.apply_batch_claim(platform, request, account_id, result, credits),
            JobResult::Claimed {
                request,
                account_id,
                result,
            } => self.apply_claimed(platform, request, account_id, result),
            JobResult::Removed {
                request,
                account_id,
                result,
            } => self.apply_removed(platform, request, account_id, result),
            JobResult::Renamed {
                request,
                account_id,
                label,
                result,
            } => self.apply_renamed(platform, request, account_id, label, result),
            JobResult::Imported { request, result } => {
                self.apply_imported(platform, request, result)
            }
            JobResult::Added { request, result } => self.apply_added(platform, request, result),
            JobResult::OAuthStarted { request, result } => {
                self.apply_oauth_started(platform, request, result)
            }
            JobResult::OAuthCompleted { request, result } => {
                self.apply_oauth_completed(platform, request, result)
            }
            JobResult::Exported { request, result } => {
                self.apply_exported(platform, request, result);
                Vec::new()
            }
            JobResult::ImportedAccounts { request, result } => {
                self.apply_imported_accounts(platform, request, result)
            }
            JobResult::ApiAccountAdded { request, result } => {
                self.apply_api_added(platform, request, result)
            }
            JobResult::ResetCredits {
                request,
                account_id,
                result,
            } => {
                self.apply_reset_credits(platform, request, account_id, result);
                Vec::new()
            }
            JobResult::ResetCreditUsed {
                request,
                account_id,
                result,
            } => self.apply_reset_credit_used(platform, request, account_id, result),
            JobResult::WarmedUp {
                request,
                account_id,
                result,
            } => self.apply_warmed_up(platform, request, account_id, result),
            // 活动领取流程由 App 主线程编排；状态机只消费其状态更新结果。
            JobResult::ClaimPrepared { .. }
            | JobResult::ClaimSubmitted { .. }
            | JobResult::ClaimSettingsSaved { .. } => Vec::new(),
        }
    }

    fn apply_refreshed(
        &mut self,
        platform: PlatformId,
        request: u64,
        installation: Result<Installation, PlatformError>,
        accounts: Result<Vec<Account>, PlatformError>,
    ) -> Vec<Command> {
        {
            let Some(state) = self.platforms.get_mut(&platform) else {
                return Vec::new();
            };
            if request != state.list_request || !state.accounts_loading {
                return Vec::new();
            }
            state.accounts_loading = false;
            state.install = match installation {
                Ok(installation) => InstallView::Present(installation),
                Err(PlatformError::NotInstalled) => InstallView::Missing,
                Err(error) => InstallView::Failed(error.to_string()),
            };
            match accounts {
                Ok(list) => {
                    let keep: BTreeSet<String> =
                        list.iter().map(|account| account.id.clone()).collect();
                    if matches!(platform.kind, PlatformKind::ZCode | PlatformKind::WorkBuddy)
                        && let Some(current) = list.iter().find(|a| a.current)
                        && !state
                            .accounts
                            .iter()
                            .any(|a| a.current && a.id == current.id)
                    {
                        state.selected = Some(current.id.clone());
                    }
                    state.accounts = list;
                    state.accounts_error = None;
                    state.statuses.retain(|id, _| keep.contains(id));
                    state.status_requests.retain(|id, _| keep.contains(id));
                    // 进行中的写操作保留 busy，等它的结果回来再清理；其余账号的追踪信息清掉。
                    let busy: BTreeSet<String> = state.busy.keys().cloned().collect();
                    state
                        .op_requests
                        .retain(|id, _| keep.contains(id) || busy.contains(id));
                    let selection_valid = state
                        .selected
                        .as_deref()
                        .is_some_and(|id| keep.contains(id));
                    if !selection_valid {
                        state.selected = state
                            .accounts
                            .iter()
                            .find(|a| a.current)
                            .or_else(|| {
                                // Suggest continuity, not quota rotation. Only preselect if the prior selection is gone.
                                if platform.kind != PlatformKind::Codex {
                                    return None;
                                }
                                state
                                    .accounts
                                    .iter()
                                    .filter(|a| a.last_started_at.is_some())
                                    .max_by_key(|a| a.last_started_at)
                            })
                            .or_else(|| {
                                if platform.kind == PlatformKind::MiniMax {
                                    state.accounts.iter().find(|a| {
                                        a.source == crate::core::model::AccountSource::Desktop
                                    })
                                } else {
                                    None
                                }
                            })
                            .or_else(|| state.accounts.first())
                            .map(|account| account.id.clone());
                    }
                    if state.relist_only {
                        state.relist_only = false;
                        // 仅为刷新展示副标题的重读：状态数据与账号一一对应，无需重新查询积分/签到。
                        return Vec::new();
                    }
                }
                Err(error) => {
                    state.accounts_error = Some(error.to_string());
                    state.relist_only = false;
                    // 旧列表只能用于提示，失败后绝不能据此再发起一批查询。
                    return Vec::new();
                }
            }
        }
        // A saved local profile is not a confirmed remote session. Never read provider usage from there.
        // MiniMax 叠加页只自动查询桌面账号，CLI 配置不查询。
        let ids: Vec<String> = self
            .platforms
            .get(&platform)
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|account| {
                        auto_status(platform, account) && !self.is_frozen(platform, &account.id)
                    })
                    .map(|account| account.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut commands = Vec::new();
        for id in ids {
            if let Some(command) = self.start_status(platform, &id) {
                commands.push(command);
            }
        }
        commands
    }

    fn apply_status(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        credits: Result<CreditsState, PlatformError>,
        checkin: Result<CheckinState, PlatformError>,
        offers: Result<Vec<ClaimOffer>, PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.status_requests.get(&account_id) != Some(&request) {
            return Vec::new();
        }
        if !state
            .accounts
            .iter()
            .any(|account| account.id == account_id)
        {
            state.status_requests.remove(&account_id);
            state.statuses.remove(&account_id);
            return Vec::new();
        }
        state.status_requests.remove(&account_id);
        let status = state.statuses.entry(account_id).or_default();
        status.loading = false;
        // 瞬时失败保留上一次可用读数，只记下原因；详见 StatusView::apply_credits。
        status.apply_credits(credits);
        status.checkin_at = Some(std::time::SystemTime::now());
        status.checkin = match checkin {
            Ok(value) => value,
            Err(_) => CheckinState::Unavailable,
        };
        match offers {
            Ok(value) => {
                status.offers = value;
                status.offers_error = None;
            }
            Err(error) if platform.kind == PlatformKind::ZCode => {
                status.offers.clear();
                status.offers_error = Some(error.to_string());
            }
            Err(_) => {
                status.offers.clear();
                status.offers_error = None;
            }
        }
        Vec::new()
    }

    fn apply_switched(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    ) -> Vec<Command> {
        let needs_refresh;
        {
            let Some(state) = self.platforms.get_mut(&platform) else {
                return Vec::new();
            };
            if state.op_requests.get(&account_id) != Some(&request) {
                return Vec::new();
            }
            state.op_requests.remove(&account_id);
            state.busy.remove(&account_id);
            let source = state
                .accounts
                .iter()
                .find(|account| account.id == account_id)
                .map(|account| account.source);
            let is_profile = match source {
                Some(crate::core::model::AccountSource::CliProfile) => true,
                Some(crate::core::model::AccountSource::Desktop) => false,
                None => crate::app::official::profile(platform).is_some(),
            };
            match result {
                Ok(()) => {
                    if is_profile {
                        // 启动独立终端不等于认证成功；各配置可以同时打开。
                        state.notice = Some(Notice {
                            kind: NoticeKind::Info,
                            text: "已打开独立终端，请用 /status 核对登录。".into(),
                        });
                        return self.refresh_platform(platform);
                    }
                    needs_refresh = false;
                    state.accounts_loading = false;
                    for account in &mut state.accounts {
                        account.current = account.id == account_id;
                    }
                    if platform.kind == PlatformKind::MiniMax {
                        state.minimax.running = true;
                    } else {
                        if platform.kind == PlatformKind::Codex {
                            state.codex_running = true;
                        }
                        if let InstallView::Present(install) = &mut state.install {
                            install.running = true;
                        }
                    }
                    let label = state
                        .accounts
                        .iter()
                        .find(|account| account.id == account_id)
                        .map(|account| account.label.trim().to_string())
                        .filter(|label| !label.is_empty());
                    let requested = match label {
                        Some(label) => format!("已为「{label}」请求启动，请在客户端核对登录。"),
                        None => "已请求启动，请在客户端核对登录。".into(),
                    };
                    state.notice = Some(Notice {
                        kind: NoticeKind::Success,
                        text: if platform.kind == PlatformKind::MiniMax {
                            match state.accounts.iter().find(|a| a.id == account_id) {
                                Some(account) if !account.label.trim().is_empty() => {
                                    format!(
                                        "已切换到「{}」并请求启动，请在客户端核对登录。",
                                        account.label.trim()
                                    )
                                }
                                _ => "已切换并请求启动，请在客户端核对登录。".into(),
                            }
                        } else {
                            requested
                        },
                    });
                }
                Err(error) => {
                    needs_refresh = true;
                    state.notice = Some(Notice {
                        kind: NoticeKind::Danger,
                        text: if is_profile {
                            format!("打开终端未完成：{error}")
                        } else {
                            format!("切换账号未完成：{error}")
                        },
                    });
                }
            }
        }
        // 写操作结果未知（例如已关闭客户端但启动失败）时只刷新列表，不自动重试切换。
        if needs_refresh {
            self.refresh_platform(platform)
        } else {
            Vec::new()
        }
    }

    fn apply_claimed(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<ClaimOutcome, PlatformError>,
    ) -> Vec<Command> {
        let refresh_status;
        {
            let Some(state) = self.platforms.get_mut(&platform) else {
                return Vec::new();
            };
            if state.op_requests.get(&account_id) != Some(&request) {
                return Vec::new();
            }
            state.op_requests.remove(&account_id);
            state.busy.remove(&account_id);
            match result {
                Ok(outcome) => {
                    let (kind, text) = match outcome {
                        ClaimOutcome::Claimed => (NoticeKind::Success, "已领取今日积分。"),
                        ClaimOutcome::AlreadyClaimed => {
                            (NoticeKind::Info, "今日已领取，无需重复领取。")
                        }
                        ClaimOutcome::NotAvailable => {
                            (NoticeKind::Warning, "当前没有可领取的积分。")
                        }
                    };
                    state.notice = Some(Notice {
                        kind,
                        text: text.into(),
                    });
                    if matches!(
                        outcome,
                        ClaimOutcome::Claimed | ClaimOutcome::AlreadyClaimed
                    ) && let Some(status) = state.statuses.get_mut(&account_id)
                    {
                        status.checkin_at = Some(std::time::SystemTime::now());
                        status.checkin = CheckinState::Claimed;
                    }
                    refresh_status = true;
                }
                Err(error) => {
                    refresh_status = false;
                    state.notice = Some(Notice {
                        kind: NoticeKind::Danger,
                        text: format!("领取今日积分未完成：{error}"),
                    });
                }
            }
        }
        if refresh_status {
            self.start_status(platform, &account_id)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        }
    }

    fn apply_removed(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.op_requests.get(&account_id) != Some(&request) {
            return Vec::new();
        }
        state.op_requests.remove(&account_id);
        state.busy.remove(&account_id);
        let was_profile = state
            .accounts
            .iter()
            .find(|account| account.id == account_id)
            .map(|account| account.source == crate::core::model::AccountSource::CliProfile)
            .unwrap_or_else(|| crate::app::official::profile(platform).is_some());
        match result {
            Ok(()) => {
                // 列表请求可能在解绑之前已读到旧数据，但比写入更晚送达。
                state.accounts_loading = false;
                let label = state
                    .accounts
                    .iter()
                    .find(|account| account.id == account_id)
                    .map(|account| account.label.trim().to_string())
                    .filter(|label| !label.is_empty());
                if let Some(index) = state
                    .accounts
                    .iter()
                    .position(|account| account.id == account_id)
                {
                    state.accounts.remove(index);
                    if state.selected.as_deref() == Some(account_id.as_str()) {
                        let next_index = index.min(state.accounts.len().saturating_sub(1));
                        state.selected = state
                            .accounts
                            .get(next_index)
                            .map(|account| account.id.clone());
                        if state.accounts.is_empty() {
                            state.selected = None;
                        }
                    }
                }
                state.statuses.remove(&account_id);
                state.status_requests.remove(&account_id);
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: if was_profile {
                        "已移除配置引用，终端登录未改变。".into()
                    } else {
                        match label {
                            Some(label) => format!("已解绑「{label}」。"),
                            None => "已解绑账号。".into(),
                        }
                    },
                });
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: if was_profile {
                        format!("移除配置失败：{error}")
                    } else {
                        format!("解绑未完成：{error}")
                    },
                });
            }
        }
        Vec::new()
    }

    fn apply_renamed(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        label: String,
        result: Result<(), PlatformError>,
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
            Ok(()) => {
                state.accounts_loading = false;
                if let Some(account) = state
                    .accounts
                    .iter_mut()
                    .find(|account| account.id == account_id)
                {
                    account.label = label;
                }
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: "已重命名。".into(),
                });
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: format!("重命名未完成：{error}"),
                });
            }
        }
        Vec::new()
    }

    fn apply_imported(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<Account, PlatformError>,
    ) -> Vec<Command> {
        let imported_id;
        {
            let Some(state) = self.platforms.get_mut(&platform) else {
                return Vec::new();
            };
            if state.global_request != request
                || state.global_busy != Some(super::GlobalBusy::Importing)
            {
                return Vec::new();
            }
            state.global_busy = None;
            state.global_request = 0;
            match result {
                Ok(account) => {
                    state.accounts_loading = false;
                    imported_id = Some(account.id.clone());
                    if account.current {
                        for previous in &mut state.accounts {
                            previous.current = false;
                        }
                    }
                    let updated = if let Some(existing) = state
                        .accounts
                        .iter_mut()
                        .find(|existing| existing.id == account.id)
                    {
                        *existing = account;
                        true
                    } else {
                        state.accounts.push(account);
                        false
                    };
                    state.selected = imported_id.clone();
                    state.notice = Some(Notice {
                        kind: NoticeKind::Success,
                        text: if updated && matches!(platform.kind, PlatformKind::WorkBuddy | PlatformKind::ZCode) {
                            "当前账号已在列表中，已更新登录凭据。请点「添加账号」并在客户端登录其他账号。"
                        } else {
                            "已导入当前登录账号。"
                        }.into(),
                    });
                }
                Err(error) => {
                    imported_id = None;
                    state.notice = Some(Notice {
                        kind: NoticeKind::Danger,
                        text: format!("导入当前账号未完成：{error}"),
                    });
                }
            }
        }
        match imported_id {
            Some(id) => self.start_status(platform, &id).into_iter().collect(),
            None => Vec::new(),
        }
    }

    fn apply_added(
        &mut self,
        platform: PlatformId,
        request: u64,
        result: Result<(), PlatformError>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        if state.global_request != request || state.global_busy != Some(super::GlobalBusy::Adding) {
            return Vec::new();
        }
        state.global_busy = None;
        state.global_request = 0;
        match result {
            Ok(()) => {
                state.accounts_loading = false;
                if crate::app::official::profile(platform).is_some() {
                    state.notice = Some(Notice {
                        kind: NoticeKind::Info,
                        text: "配置已创建，请在终端完成授权。".into(),
                    });
                    return self.refresh_platform(platform);
                }
                for account in &mut state.accounts {
                    account.current = false;
                }
                if let InstallView::Present(install) = &mut state.install {
                    install.running = true;
                }
                state.notice = Some(Notice {
                    kind: NoticeKind::Info,
                    text: if platform.kind == PlatformKind::WorkBuddy {
                        "客户端已打开，请在客户端完成登录；刷新会自动导入当前账号。切号请用栖木，勿点客户端的「登录其他账号」。"
                    } else {
                        "客户端已打开，请在客户端完成登录；登录后刷新列表会自动导入当前账号。"
                    }
                    .into(),
                });
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: if crate::app::official::profile(platform).is_some() {
                        format!("添加配置未完成：{error}")
                    } else {
                        format!("添加账号未完成：{error}")
                    },
                });
            }
        }
        Vec::new()
    }

    /// 后台线程没能创建时复位对应的忙碌/加载状态并提示用户。
    pub fn abort_command(&mut self, command: &Command) {
        let platform = command.platform();
        let request = command.request();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return;
        };
        let quiet = matches!(command, Command::Status { .. });
        match command {
            Command::Refresh { .. } => {
                if state.list_request == request {
                    state.accounts_loading = false;
                    state.accounts_error = Some(SPAWN_ERROR.into());
                }
            }
            Command::Status { account_id, .. } => {
                if state.status_requests.get(account_id) == Some(&request) {
                    state.status_requests.remove(account_id);
                    if let Some(status) = state.statuses.get_mut(account_id) {
                        status.loading = false;
                    }
                }
            }
            Command::Switch { account_id, .. }
            | Command::SwitchClose { account_id, .. }
            | Command::ProfileLogin { account_id, .. }
            | Command::Claim { account_id, .. }
            | Command::PrepareClaim { account_id, .. }
            | Command::SubmitClaim { account_id, .. }
            | Command::Remove { account_id, .. }
            | Command::Rename { account_id, .. }
            | Command::Warmup { account_id, .. } => {
                if state.op_requests.get(account_id) == Some(&request) {
                    state.op_requests.remove(account_id);
                    state.busy.remove(account_id);
                }
            }
            Command::ConsumeResetCredit { account_id, .. } => {
                if state.op_requests.get(account_id) == Some(&request) {
                    state.op_requests.remove(account_id);
                    state.busy.remove(account_id);
                }
                state.reset_cards.loading = false;
            }
            Command::BatchClaim { account_id, .. } => {
                self.abort_batch_claim(platform, request, account_id);
                return;
            }
            Command::StartOAuth { .. } => {
                if state
                    .oauth
                    .as_ref()
                    .is_some_and(|view| view.request == request)
                {
                    state.oauth = None;
                }
            }
            Command::CompleteOAuth { .. } => {
                if let Some(view) = state.oauth.as_mut()
                    && view.request == request
                {
                    view.busy = false;
                }
            }
            Command::ListResetCredits { .. } => {
                if state.reset_cards.request == request {
                    state.reset_cards.loading = false;
                    state.reset_cards.error = Some(SPAWN_ERROR.into());
                }
            }
            Command::ImportCurrent { .. }
            | Command::AddAccount { .. }
            | Command::AddAccountClose { .. }
            | Command::ExportAccounts { .. }
            | Command::ImportAccounts { .. }
            | Command::AddApiAccount { .. } => {
                if state.global_request == request {
                    state.global_busy = None;
                }
            }
            Command::SaveClaimSettings { .. } => {
                if state.claim_settings_request == request {
                    state.claim_settings_request = 0;
                }
            }
        }
        if !quiet {
            state.notice = Some(Notice {
                kind: NoticeKind::Danger,
                text: SPAWN_ERROR.into(),
            });
        }
    }
}
