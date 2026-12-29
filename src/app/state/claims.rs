//! 活动套餐领取/自动设置的状态机辅助：只改内存状态并生成命令，不做 I/O。

use super::super::types::{BusyKind, Command, GlobalBusy, Notice, NoticeKind, PlatformState};
use super::Workbench;
use crate::core::model::{AutoClaimSettings, CheckinState, PlatformId, PlatformKind};

impl Workbench {
    pub(crate) fn seed_claim_settings(
        &mut self,
        platform: PlatformId,
        settings: AutoClaimSettings,
    ) {
        if let Some(state) = self.platforms.get_mut(&platform) {
            state.claim_settings = Some(settings.normalized());
        }
    }

    pub(crate) fn claim_settings(&self, platform: PlatformId) -> Option<AutoClaimSettings> {
        self.platforms
            .get(&platform)
            .and_then(|state| state.claim_settings.clone())
    }

    pub(crate) fn begin_save_claim_settings(
        &mut self,
        platform: PlatformId,
        settings: AutoClaimSettings,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get(&platform) else {
            return Vec::new();
        };
        if state.global_busy.is_some()
            || state.oauth.is_some()
            || !state.busy.is_empty()
            || state.claim_settings.is_none()
        {
            return Vec::new();
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.claim_settings_request = request;
        state.notice = None;
        vec![Command::SaveClaimSettings {
            platform,
            request,
            settings: settings.normalized(),
        }]
    }

    pub(crate) fn apply_claim_settings_saved(
        &mut self,
        platform: PlatformId,
        request: u64,
        settings: AutoClaimSettings,
        result: Result<(), crate::core::platform::PlatformError>,
    ) {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return;
        };
        if state.claim_settings_request != request {
            return;
        }
        state.claim_settings_request = 0;
        match result {
            Ok(()) => {
                let settings = settings.normalized();
                let label = if settings.enabled {
                    format!(
                        "已开启自动领取，每 {} 分钟检查一次。",
                        settings.interval_minutes
                    )
                } else {
                    "已关闭自动领取。".into()
                };
                state.claim_settings = Some(settings);
                state.notice = Some(Notice {
                    kind: NoticeKind::Info,
                    text: label,
                });
            }
            Err(error) => {
                state.notice = Some(Notice {
                    kind: NoticeKind::Danger,
                    text: format!("保存自动领取设置未完成：{error}"),
                });
            }
        }
    }

    /// 开始一次 ZCode 活动套餐领取流程；单账号占账号忙碌，批量占平台全局忙碌。
    pub(crate) fn begin_claim_flow(
        &mut self,
        platform: PlatformId,
        account_ids: &[String],
        batch: bool,
    ) -> bool {
        if platform.kind != PlatformKind::ZCode || account_ids.is_empty() {
            return false;
        }
        let Some(state) = self.platforms.get(&platform) else {
            return false;
        };
        if state.global_busy.is_some()
            || state.oauth.is_some()
            || state.accounts_loading
            || state.accounts_error.is_some()
            || !state.busy.is_empty()
        {
            return false;
        }
        let Some(state) = self.platforms.get_mut(&platform) else {
            return false;
        };
        if let Some(account_id) = account_ids.first()
            && !state.accounts.iter().any(|a| a.id == *account_id)
        {
            return false;
        }
        if batch {
            state.global_busy = Some(GlobalBusy::ClaimAll {
                done: 0,
                total: account_ids.len(),
            });
        } else {
            state
                .busy
                .insert(account_ids[0].clone(), BusyKind::Claiming);
        }
        state.notice = None;
        true
    }

    pub(crate) fn claim_flow_for_platform(&self, platform: PlatformId) -> bool {
        self.platforms.get(&platform).is_some_and(|state| {
            state.busy.values().any(|kind| *kind == BusyKind::Claiming)
                || matches!(state.global_busy, Some(GlobalBusy::ClaimAll { .. }))
        })
    }

    pub(crate) fn claim_flow_ready_for_auto(&self, platform: PlatformId) -> bool {
        self.platforms.get(&platform).is_some_and(|state| {
            state.global_busy.is_none()
                && state.oauth.is_none()
                && state.busy.is_empty()
                && !state.accounts_loading
                && state.accounts_error.is_none()
                && state.statuses.values().all(|status| !status.loading)
        })
    }

    pub(crate) fn claim_flow_progress(&mut self, platform: PlatformId, done: usize, total: usize) {
        if let Some(state) = self.platforms.get_mut(&platform)
            && matches!(state.global_busy, Some(GlobalBusy::ClaimAll { .. }))
        {
            state.global_busy = Some(GlobalBusy::ClaimAll { done, total });
        }
    }

    pub(crate) fn claim_flow_note(&mut self, platform: PlatformId, kind: NoticeKind, text: String) {
        if let Some(state) = self.platforms.get_mut(&platform) {
            state.notice = Some(Notice { kind, text });
        }
    }

    pub(crate) fn claim_flow_finish(
        &mut self,
        platform: PlatformId,
        account_id: Option<&str>,
        batch: bool,
        kind: NoticeKind,
        text: String,
    ) {
        let Some(state) = self.platforms.get_mut(&platform) else {
            return;
        };
        if batch {
            state.global_busy = None;
        } else if let Some(account_id) = account_id {
            state.busy.remove(account_id);
            state.op_requests.remove(account_id);
        }
        state.notice = Some(Notice { kind, text });
    }

    pub(crate) fn claim_flow_offer_claimed(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        plan_id: &str,
        already: bool,
    ) {
        if let Some(state) = self.platforms.get_mut(&platform)
            && let Some(status) = state.statuses.get_mut(account_id)
        {
            status.offers.retain(|offer| offer.plan_id != plan_id);
            status.checkin_at = Some(std::time::SystemTime::now());
            status.checkin = CheckinState::Claimed;
            status.offers_error = None;
            let _ = already;
        }
    }

    pub(crate) fn claim_flow_needs_login(&mut self, platform: PlatformId, account_id: &str) {
        if let Some(state) = self.platforms.get_mut(&platform)
            && let Some(status) = state.statuses.get_mut(account_id)
        {
            status.credits = crate::core::model::CreditsState::NeedsLogin;
            status.credits_error = None;
            status.offers_error = Some("登录状态已失效，请在客户端重新登录。".into());
        }
    }

    pub(crate) fn claim_flow_drop_offer(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        plan_id: &str,
    ) {
        if let Some(state) = self.platforms.get_mut(&platform)
            && let Some(status) = state.statuses.get_mut(account_id)
        {
            status.offers.retain(|offer| offer.plan_id != plan_id);
        }
    }

    /// 自动领取需要账号列表但平台尚未加载时，发起一次后台刷新。
    pub(crate) fn auto_claim_refresh(&mut self, platform: PlatformId) -> Vec<Command> {
        let Some(state) = self.platforms.get(&platform) else {
            return Vec::new();
        };
        if state.list_request != 0 || state.accounts_loading {
            return Vec::new();
        }
        self.refresh_platform(platform)
    }

    /// 状态刷新后取得该平台当前有效的自动领取设置；用于首次加载。
    pub(crate) fn claim_settings_after_load(
        &mut self,
        platform: PlatformId,
        settings: AutoClaimSettings,
    ) {
        if let Some(state) = self.platforms.get_mut(&platform)
            && state.claim_settings.is_none()
        {
            state.claim_settings = Some(settings.normalized());
        }
    }

    pub(crate) fn active_claim_settings(&self, state: &PlatformState) -> Option<AutoClaimSettings> {
        state.claim_settings.clone()
    }

    /// 自动检查时对全部账号发起只读状态查询；已有进行中查询则跳过该账号。
    pub(crate) fn auto_probe_claim_status(&mut self, platform: PlatformId) -> Vec<Command> {
        let ids: Vec<String> = self
            .platforms
            .get(&platform)
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|account| {
                        state
                            .statuses
                            .get(&account.id)
                            .is_none_or(|status| !status.loading)
                            && !state.status_requests.contains_key(&account.id)
                            && !self.is_frozen(platform, &account.id)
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

    pub(crate) fn claim_flow_status_command(
        &mut self,
        platform: PlatformId,
        account_id: &str,
    ) -> Option<Command> {
        self.start_status(platform, account_id)
    }
}
