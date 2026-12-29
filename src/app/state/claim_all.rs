//! 账号列表的「一键领取」（WorkBuddy / Qoder / MiniMax 国内版；ZCode 另走验证码流程）：只处理
//! 用户本次点击时的当前区服账号，绝不切换登录。
//! 每收到一个回执才投递下一项；关闭程序、请求限流或任务未启动时不续跑。
//! MiniMax 只处理桌面账号：刷新令牌一次性轮换，批量流程与定时任务一样逐个串行，
//! 桌面客户端运行中且需要刷新令牌时跳过该账号。
use super::{Command, GlobalBusy, Notice, NoticeKind, Workbench};
use crate::{
    app::types::JobResult,
    core::{
        model::{
            AccountSource, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId,
            PlatformKind,
        },
        platform::{Platform, PlatformError},
    },
};
use std::collections::{BTreeSet, VecDeque};

pub(super) struct Batch {
    id: PlatformId,
    request: u64,
    pending: VecDeque<String>,
    total: usize,
    claimed: usize,
    already: usize,
    skipped: usize,
    failed: usize,
}

impl Batch {
    fn next(&self) -> Option<Command> {
        Some(Command::BatchClaim {
            platform: self.id,
            request: self.request,
            account_id: self.pending.front()?.clone(),
        })
    }

    fn progress(&self) -> GlobalBusy {
        GlobalBusy::ClaimAll {
            done: self.total - self.pending.len(),
            total: self.total,
        }
    }

    fn summary(&self, reason: &str) -> Notice {
        let kind = if self.failed > 0 || self.skipped > 0 || !reason.is_empty() {
            NoticeKind::Warning
        } else if self.claimed > 0 {
            NoticeKind::Success
        } else {
            NoticeKind::Info
        };
        let mut text = format!(
            "新领 {} · 已领 {} · 跳过 {} · 失败 {}",
            self.claimed, self.already, self.skipped, self.failed
        );
        if !reason.is_empty() {
            text.push_str(reason);
        } else if self.failed > 0 || self.skipped > 0 {
            text.push_str("，请刷新核对");
        }
        Notice { kind, text }
    }
}

impl Workbench {
    pub(crate) fn claiming_all(&self, id: PlatformId) -> bool {
        self.batch.as_ref().is_some_and(|b| b.id == id)
            || self.state(id).is_some_and(|state| {
                matches!(
                    state.global_busy,
                    Some(super::super::types::GlobalBusy::ClaimAll { .. })
                )
            })
    }

    /// 账号列表是否提供「一键领取」入口。这里只按平台判定，能否点击另见 [`Self::can_claim_all`]。
    /// MiniMax 只有国内版提供签到；刷新令牌为一次性轮换，批量流程与定时任务一样逐个串行，
    /// 客户端运行中且需要刷新令牌时跳过，不并发刷新。
    pub(crate) fn supports_claim_all(id: PlatformId) -> bool {
        matches!(
            (id.kind, id.edition),
            (
                PlatformKind::WorkBuddy | PlatformKind::Qoder | PlatformKind::ZCode,
                _
            ) | (PlatformKind::MiniMax, Edition::China)
        )
    }

    pub(crate) fn can_claim_all(&self, id: PlatformId) -> bool {
        self.active == id
            && Self::supports_claim_all(id)
            && self.batch.is_none()
            && self.state(id).is_some_and(|s| {
                !s.accounts.is_empty()
                    && !s.accounts_loading
                    && s.accounts_error.is_none()
                    && s.global_busy.is_none()
                    && s.busy.is_empty()
                    && s.status_requests.is_empty()
                    && !s.statuses.values().any(|v| v.loading)
            })
    }

    pub(crate) fn begin_claim_all(&mut self, id: PlatformId) -> Vec<Command> {
        if !self.can_claim_all(id) {
            return Vec::new();
        }
        let request = self.advance();
        // 冻结账号不参与批量领取，但计入跳过；单独领取仍可在行菜单手动发起。
        let frozen_ids: BTreeSet<String> = self
            .platforms
            .get(&id)
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|row| self.is_frozen(id, &row.id))
                    .map(|row| row.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let Some(state) = self.platforms.get_mut(&id) else {
            return Vec::new();
        };
        // 不按显示名称或下标去重。相同账号重复出现在列表时也只允许提交一次。
        let mut seen = BTreeSet::new();
        let mut pending = VecDeque::new();
        let mut skipped = 0;
        for row in &state.accounts {
            if !seen.insert(&row.id) {
                continue;
            }
            // MiniMax 的 CLI 配置只是外部目录引用，没有可领取的签到；不提交也不计入跳过。
            if id.kind == PlatformKind::MiniMax && row.source != AccountSource::Desktop {
                continue;
            }
            if frozen_ids.contains(&row.id) {
                skipped += 1;
                continue;
            }
            if row.id.is_empty()
                || state
                    .statuses
                    .get(&row.id)
                    .is_some_and(|s| s.credits == CreditsState::NeedsLogin)
            {
                skipped += 1;
                continue;
            }
            pending.push_back(row.id.clone());
        }
        let batch = Batch {
            id,
            request,
            total: pending.len() + skipped,
            pending,
            claimed: 0,
            already: 0,
            skipped,
            failed: 0,
        };
        let Some(first) = batch.next() else {
            state.notice = Some(batch.summary("，请登录后刷新"));
            return Vec::new();
        };
        state.global_busy = Some(batch.progress());
        state.global_request = request;
        state.notice = None;
        self.batch = Some(batch);
        vec![first]
    }

    fn matches_batch(&self, id: PlatformId, request: u64, key: &str) -> bool {
        self.batch.as_ref().is_some_and(|b| {
            b.id == id && b.request == request && b.pending.front().is_some_and(|next| next == key)
        })
    }

    pub(super) fn abort_batch_claim(&mut self, id: PlatformId, request: u64, key: &str) {
        if self.matches_batch(id, request, key) {
            self.finish_batch("，未启动，已停止");
        }
    }

    fn finish_batch(&mut self, reason: &str) {
        if let Some(mut batch) = self.batch.take()
            && let Some(state) = self.platforms.get_mut(&batch.id)
        {
            batch.skipped += batch.pending.len();
            state.global_request = 0;
            state.global_busy = None;
            state.notice = Some(batch.summary(reason));
        }
    }

    pub(super) fn apply_batch_claim(
        &mut self,
        id: PlatformId,
        request: u64,
        key: String,
        result: Result<ClaimOutcome, PlatformError>,
        credits: Option<Result<CreditsState, PlatformError>>,
    ) -> Vec<Command> {
        if !self.matches_batch(id, request, &key) {
            return Vec::new();
        }
        let (Some(batch), Some(state)) = (self.batch.as_mut(), self.platforms.get_mut(&id)) else {
            return Vec::new();
        };
        batch.pending.pop_front();
        let limited = matches!(result, Err(PlatformError::RateLimited))
            || matches!(credits, Some(Err(PlatformError::RateLimited)));
        let status = state.statuses.entry(key).or_default();
        status.checkin_at = Some(std::time::SystemTime::now());
        status.checkin = match result {
            Ok(ClaimOutcome::Claimed) => {
                batch.claimed += 1;
                CheckinState::Claimed
            }
            Ok(ClaimOutcome::AlreadyClaimed) => {
                batch.already += 1;
                CheckinState::Claimed
            }
            Ok(ClaimOutcome::NotAvailable) | Err(PlatformError::AccountNotFound) => {
                batch.skipped += 1;
                CheckinState::Unavailable
            }
            Err(PlatformError::NotLoggedIn) => {
                batch.skipped += 1;
                status.credits = CreditsState::NeedsLogin;
                status.credits_error = None;
                CheckinState::Unavailable
            }
            Err(_) => {
                batch.failed += 1;
                // 无法判断写入是否成功时不再显示“可领取”，也绝不重试。
                CheckinState::Unknown
            }
        };
        if let Some(credits) = credits {
            status.apply_credits(credits);
        }
        if !limited && let Some(next) = batch.next() {
            state.global_busy = Some(batch.progress());
            return vec![next];
        }
        self.finish_batch(if limited { "，受限已停止" } else { "" });
        Vec::new()
    }
}

/// 在线查询是唯一领取依据。即使列表显示已领（可能隔夜），也只信本次重新核实的结果。
/// 只有走「先核实再领取」通用路径的平台能到这里；ZCode 由应用层改走验证码流程。
pub(in crate::app) fn execute(
    platform: &mut dyn Platform,
    id: PlatformId,
    request: u64,
    key: &str,
) -> JobResult {
    let daily = matches!(
        id.kind,
        PlatformKind::WorkBuddy | PlatformKind::Qoder | PlatformKind::MiniMax
    );
    let result = if platform.id() != id || !daily || key.is_empty() {
        Err(PlatformError::AccountNotFound)
    } else {
        match platform.refresh_checkin(key) {
            Ok(CheckinState::Available) => platform.claim_daily(key),
            Ok(CheckinState::Claimed) => Ok(ClaimOutcome::AlreadyClaimed),
            Ok(CheckinState::Unknown | CheckinState::Unavailable) => Ok(ClaimOutcome::NotAvailable),
            Err(error) => Err(error),
        }
    };
    let credits =
        matches!(result, Ok(ClaimOutcome::Claimed)).then(|| platform.refresh_credits(key));
    JobResult::BatchClaimed {
        request,
        account_id: key.to_owned(),
        result,
        credits,
    }
}

#[cfg(test)]
mod tests;
