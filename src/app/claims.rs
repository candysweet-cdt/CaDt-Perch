//! ZCode 活动套餐领取流程：主线程编排准备 → 验证码辅助窗口 → 提交 → 结果/台账更新；
//! 同时负责默认关闭的自动检查调度。实际网络请求仍在后台线程通过 Platform 完成。

use super::{
    App, AppEvent, run_shared,
    types::{CaptchaParam, Command, NoticeKind, PlatformEvent},
};
use crate::{
    captcha,
    core::{
        model::{AutoClaimSettings, ClaimDecision, ClaimPreparation, PlatformId, PlatformKind},
        platform::PlatformError,
    },
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime},
};

#[derive(Default)]
pub(crate) struct ClaimFlow {
    state: Option<ActiveFlow>,
    next_request: u64,
}

struct ActiveFlow {
    platform: PlatformId,
    batch: bool,
    pending: VecDeque<ClaimTarget>,
    current: Option<CurrentClaim>,
    total: usize,
    done: usize,
    claimed: usize,
    already: usize,
    skipped: usize,
    failed: usize,
    single_account: Option<String>,
    last_single: Option<(NoticeKind, String)>,
    refresh_accounts: Vec<String>,
}

struct ClaimTarget {
    account_id: String,
    plan_id: String,
    plan_name: String,
}

struct CurrentClaim {
    account_id: String,
    plan_id: String,
    request: u64,
    phase: ClaimPhase,
    attempt: u8,
    captcha: Option<captcha::Handle>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaimPhase {
    Preparing,
    AwaitingCaptcha,
    Submitting,
}

#[derive(Clone, Copy)]
enum Tally {
    Claimed,
    Already,
    Skipped,
    Failed,
}

impl ClaimFlow {
    fn request(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    pub(crate) fn is_active(&self) -> bool {
        self.state.is_some()
    }

    fn cancel_current_captcha(&mut self) {
        if let Some(flow) = self.state.as_mut()
            && let Some(current) = flow.current.as_mut()
            && let Some(handle) = current.captcha.take()
        {
            handle.cancel();
        }
    }

    pub(crate) fn cancel_all(&mut self) {
        self.cancel_current_captcha();
        self.state = None;
    }
}

impl Drop for ClaimFlow {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

impl App {
    fn claim_dispatch(&mut self, command: Command) {
        let platform = command.platform();
        let Some(slot) = self.platforms.get(&platform).cloned() else {
            self.claim_spawn_failed(command.request());
            return;
        };
        let job = command.clone();
        let spawned = self.queue.spawn(move |sender| {
            let result = run_shared(&slot, &job);
            sender.send(AppEvent::Platform(Box::new(PlatformEvent {
                platform,
                result,
            })));
        });
        if spawned.is_err() {
            self.claim_spawn_failed(command.request());
        }
    }

    fn claim_spawn_failed(&mut self, _request: u64) {
        self.stop_claim_flow(NoticeKind::Danger, "后台任务没有启动，请稍后重试。".into());
    }

    fn claim_now() -> SystemTime {
        SystemTime::now()
    }

    fn pick_claim_target(
        &self,
        platform: PlatformId,
        account_id: &str,
        plan_id: Option<&str>,
    ) -> Option<ClaimTarget> {
        let state = self.workbench.state(platform)?;
        let status = state.statuses.get(account_id)?;
        let now = Self::claim_now();
        let offer = match plan_id {
            Some(plan_id) => status
                .offers
                .iter()
                .find(|offer| offer.plan_id == plan_id && offer.claimable_at(now)),
            None => status.offers.iter().find(|offer| offer.claimable_at(now)),
        }?;
        Some(ClaimTarget {
            account_id: account_id.to_string(),
            plan_id: offer.plan_id.clone(),
            plan_name: offer.name.clone(),
        })
    }

    fn collect_batch_targets(&self, platform: PlatformId) -> (Vec<ClaimTarget>, usize, usize) {
        let Some(state) = self.workbench.state(platform) else {
            return (Vec::new(), 0, 0);
        };
        let now = Self::claim_now();
        let mut targets = Vec::new();
        let mut skipped = 0usize;
        let mut total_accounts = 0usize;
        for account in &state.accounts {
            total_accounts += 1;
            // 冻结账号不参与批量领取；单账号手动领取不走这里。
            if self.workbench.is_frozen(platform, &account.id) {
                skipped += 1;
                continue;
            }
            let Some(status) = state.statuses.get(&account.id) else {
                skipped += 1;
                continue;
            };
            if matches!(status.credits, crate::core::model::CreditsState::NeedsLogin) {
                skipped += 1;
                continue;
            }
            if let Some(offer) = status.offers.iter().find(|offer| offer.claimable_at(now)) {
                targets.push(ClaimTarget {
                    account_id: account.id.clone(),
                    plan_id: offer.plan_id.clone(),
                    plan_name: offer.name.clone(),
                });
            } else {
                skipped += 1;
            }
        }
        (targets, skipped, total_accounts)
    }

    fn start_claim_targets(
        &mut self,
        platform: PlatformId,
        targets: Vec<ClaimTarget>,
        batch: bool,
        skipped: usize,
    ) -> bool {
        if targets.is_empty() {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "当前没有可领取的活动套餐；可稍后刷新状态。".into(),
            );
            return false;
        }
        let ids: Vec<String> = targets
            .iter()
            .map(|target| target.account_id.clone())
            .collect();
        if !self.workbench.begin_claim_flow(platform, &ids, batch) {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "已有其他操作正在进行，请稍后再领取。".into(),
            );
            return false;
        }
        let total = targets.len() + skipped;
        let single_account = (!batch)
            .then(|| targets.first().map(|target| target.account_id.clone()))
            .flatten();
        self.claim_flow.state = Some(ActiveFlow {
            platform,
            batch,
            pending: targets.into_iter().collect(),
            current: None,
            total,
            done: skipped,
            claimed: 0,
            already: 0,
            skipped,
            failed: 0,
            single_account,
            last_single: None,
            refresh_accounts: Vec::new(),
        });
        if batch {
            self.workbench.claim_flow_progress(platform, skipped, total);
        }
        self.advance_claim_flow();
        true
    }

    pub(crate) fn claim_offer(&mut self, account_id: &str, plan_id: &str) {
        let platform = self.workbench.active();
        if platform.kind != PlatformKind::ZCode {
            return;
        }
        let Some(target) = self.pick_claim_target(platform, account_id, Some(plan_id)) else {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "该礼包当前不可领取，请刷新状态后再试。".into(),
            );
            return;
        };
        self.start_claim_targets(platform, vec![target], false, 0);
    }

    pub(crate) fn start_zcode_claim_daily(&mut self, account_id: &str) {
        let platform = self.workbench.active();
        if platform.kind != PlatformKind::ZCode {
            return;
        }
        let Some(target) = self.pick_claim_target(platform, account_id, None) else {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "当前没有可领取的活动套餐，正在刷新该账号状态。".into(),
            );
            // 单账号领取没有可领礼包时只刷新这一个账号，不连带刷新整页全部账号；
            // 必须拿到领取之后的新读数，所以在途查询也作废重查。
            let commands = self.workbench.replace_status(platform, account_id);
            self.dispatch(commands);
            return;
        };
        self.start_claim_targets(platform, vec![target], false, 0);
    }

    pub(crate) fn start_zcode_claim_all(&mut self, platform: PlatformId) -> bool {
        if platform.kind != PlatformKind::ZCode {
            return false;
        }
        let (targets, skipped, _) = self.collect_batch_targets(platform);
        if targets.is_empty() {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "当前没有可领取的活动套餐；可稍后刷新状态。".into(),
            );
            return false;
        }
        self.start_claim_targets(platform, targets, true, skipped)
    }

    fn advance_claim_flow(&mut self) {
        let next = {
            let Some(flow) = self.claim_flow.state.as_mut() else {
                return;
            };
            if flow.current.is_some() {
                return;
            }
            let platform = flow.platform;
            flow.pending.pop_front().map(|target| (platform, target))
        };
        let Some((platform, target)) = next else {
            self.finish_claim_flow(None);
            return;
        };
        let request = self.claim_flow.request();
        if let Some(flow) = self.claim_flow.state.as_mut() {
            flow.current = Some(CurrentClaim {
                account_id: target.account_id.clone(),
                plan_id: target.plan_id.clone(),
                request,
                phase: ClaimPhase::Preparing,
                attempt: 0,
                captcha: None,
            });
        }
        self.claim_dispatch(Command::PrepareClaim {
            platform,
            request,
            account_id: target.account_id,
            plan_id: target.plan_id,
        });
    }

    fn finish_current_claim(&mut self, tally: Tally, single: Option<(NoticeKind, String)>) {
        let Some(flow) = self.claim_flow.state.as_mut() else {
            return;
        };
        let Some(current) = flow.current.take() else {
            return;
        };
        if let Some(handle) = current.captcha {
            // 成功/失败路径上窗口通常已自行关闭；取消仍幂等。
            handle.cancel();
        }
        flow.done += 1;
        flow.refresh_accounts.push(current.account_id);
        match tally {
            Tally::Claimed => flow.claimed += 1,
            Tally::Already => flow.already += 1,
            Tally::Skipped => flow.skipped += 1,
            Tally::Failed => flow.failed += 1,
        }
        if let Some(single) = single {
            flow.last_single = Some(single);
        }
        let platform = flow.platform;
        let batch = flow.batch;
        let done = flow.done;
        let total = flow.total;
        let has_more = !flow.pending.is_empty();
        if batch {
            self.workbench.claim_flow_progress(platform, done, total);
        }
        if has_more {
            self.advance_claim_flow();
        } else {
            self.finish_claim_flow(None);
        }
    }

    fn stop_claim_flow(&mut self, kind: NoticeKind, text: String) {
        let Some(flow) = self.claim_flow.state.as_mut() else {
            return;
        };
        if let Some(current) = flow.current.take()
            && let Some(handle) = current.captcha
        {
            handle.cancel();
        }
        flow.skipped += flow.pending.len();
        flow.pending.clear();
        self.finish_claim_flow(Some((kind, text)));
    }

    fn finish_claim_flow(&mut self, forced: Option<(NoticeKind, String)>) {
        let Some(flow) = self.claim_flow.state.take() else {
            return;
        };
        let platform = flow.platform;
        let summary = if flow.batch {
            let mut text = format!(
                "新领 {} · 已领 {} · 跳过 {} · 失败 {}",
                flow.claimed, flow.already, flow.skipped, flow.failed
            );
            if let Some((_, reason)) = &forced {
                text.push('，');
                text.push_str(reason);
            }
            let kind = if forced.is_some() || flow.failed > 0 || flow.skipped > 0 {
                NoticeKind::Warning
            } else if flow.claimed > 0 {
                NoticeKind::Success
            } else {
                NoticeKind::Info
            };
            (kind, text)
        } else if let Some((kind, text)) = forced.or(flow.last_single) {
            (kind, text)
        } else {
            (NoticeKind::Info, "本轮领取已结束。".into())
        };
        let account_id = flow.single_account.clone();
        self.workbench.claim_flow_finish(
            platform,
            account_id.as_deref(),
            flow.batch,
            summary.0,
            summary.1,
        );
        for account_id in flow.refresh_accounts {
            if let Some(command) = self
                .workbench
                .claim_flow_status_command(platform, &account_id)
            {
                self.dispatch(vec![command]);
            }
        }
    }

    pub(crate) fn handle_claim_prepared(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        plan_id: String,
        result: Result<ClaimPreparation, PlatformError>,
    ) {
        let matches = self.claim_flow.state.as_ref().is_some_and(|flow| {
            flow.platform == platform
                && flow.current.as_ref().is_some_and(|current| {
                    current.request == request
                        && current.account_id == account_id
                        && current.plan_id == plan_id
                        && current.phase == ClaimPhase::Preparing
                })
        });
        if !matches {
            return;
        }
        match result {
            Ok(prep) => {
                if !prep.offer.plan_id.is_empty() && prep.offer.plan_id != plan_id {
                    self.stop_claim_flow(
                        NoticeKind::Warning,
                        "可领套餐已变化，请刷新状态后重试。".into(),
                    );
                    return;
                }
                if prep.captcha.enabled {
                    let sender = self.queue.sender();
                    let started = captcha::start(prep.captcha, move |outcome| {
                        sender.send(AppEvent::Captcha(request, outcome));
                    });
                    match started {
                        Ok(handle) => {
                            if let Some(flow) = self.claim_flow.state.as_mut()
                                && let Some(current) = flow.current.as_mut()
                                && current.request == request
                            {
                                current.phase = ClaimPhase::AwaitingCaptcha;
                                current.captcha = Some(handle);
                                self.workbench.claim_flow_note(
                                    platform,
                                    NoticeKind::Info,
                                    "请在新打开的验证码窗口完成确认；无痕通过会自动继续。".into(),
                                );
                            } else {
                                handle.cancel();
                            }
                        }
                        Err(message) => self.stop_claim_flow(NoticeKind::Warning, message),
                    }
                } else {
                    self.dispatch_claim_submit(platform, account_id, plan_id, None, None);
                }
            }
            Err(error) => self.handle_claim_error(error, Tally::Skipped, Some(plan_id)),
        }
    }

    fn dispatch_claim_submit(
        &mut self,
        platform: PlatformId,
        account_id: String,
        plan_id: String,
        captcha_param: Option<CaptchaParam>,
        captcha_region: Option<String>,
    ) {
        let has_current = self
            .claim_flow
            .state
            .as_ref()
            .is_some_and(|flow| flow.current.is_some());
        if !has_current {
            return;
        }
        let request = self.claim_flow.request();
        let Some(flow) = self.claim_flow.state.as_mut() else {
            return;
        };
        let Some(current) = flow.current.as_mut() else {
            return;
        };
        current.request = request;
        current.phase = ClaimPhase::Submitting;
        current.captcha = None;
        self.claim_dispatch(Command::SubmitClaim {
            platform,
            request,
            account_id,
            plan_id,
            captcha_param,
            captcha_region,
        });
    }

    pub(crate) fn handle_captcha_outcome(&mut self, request: u64, outcome: captcha::Outcome) {
        let Some(flow) = self.claim_flow.state.as_mut() else {
            return;
        };
        let Some(current) = flow.current.as_mut() else {
            return;
        };
        if current.request != request || current.phase != ClaimPhase::AwaitingCaptcha {
            return;
        }
        let account_id = current.account_id.clone();
        let plan_id = current.plan_id.clone();
        let platform = flow.platform;
        let _ = current.captcha.take();
        match outcome {
            captcha::Outcome::Success { param, region } => {
                if param.trim().is_empty() {
                    self.stop_claim_flow(
                        NoticeKind::Warning,
                        "验证码参数为空，请在 ZCode 客户端领取。".into(),
                    );
                } else {
                    self.dispatch_claim_submit(
                        platform,
                        account_id,
                        plan_id,
                        Some(CaptchaParam::new(param)),
                        Some(region),
                    );
                }
            }
            captcha::Outcome::Cancelled => {
                self.stop_claim_flow(NoticeKind::Info, "已取消领取。".into());
            }
            captcha::Outcome::Failed(message) => {
                self.stop_claim_flow(NoticeKind::Warning, message);
            }
        }
    }

    pub(crate) fn handle_claim_submitted(
        &mut self,
        platform: PlatformId,
        request: u64,
        account_id: String,
        plan_id: String,
        result: Result<ClaimDecision, PlatformError>,
    ) {
        let matches = self.claim_flow.state.as_ref().is_some_and(|flow| {
            flow.platform == platform
                && flow.current.as_ref().is_some_and(|current| {
                    current.request == request
                        && current.account_id == account_id
                        && current.plan_id == plan_id
                        && current.phase == ClaimPhase::Submitting
                })
        });
        if !matches {
            return;
        }
        match result {
            Ok(decision) => match decision {
                ClaimDecision::Claimed(receipt) => {
                    self.workbench
                        .claim_flow_offer_claimed(platform, &account_id, &plan_id, false);
                    let name = if receipt.name.trim().is_empty() {
                        receipt.plan_id
                    } else {
                        receipt.name
                    };
                    self.finish_current_claim(
                        Tally::Claimed,
                        Some((NoticeKind::Success, format!("已领取「{name}」。"))),
                    );
                }
                ClaimDecision::AlreadyClaimed => {
                    self.workbench
                        .claim_flow_offer_claimed(platform, &account_id, &plan_id, true);
                    self.finish_current_claim(
                        Tally::Already,
                        Some((NoticeKind::Info, "该礼包已领取过，无需重复领取。".into())),
                    );
                }
                ClaimDecision::NotAvailable(reason) => {
                    self.workbench
                        .claim_flow_drop_offer(platform, &account_id, &plan_id);
                    self.finish_current_claim(Tally::Skipped, Some((NoticeKind::Warning, reason)));
                }
                ClaimDecision::CaptchaRejected => {
                    let retry = {
                        let attempt_zero = self
                            .claim_flow
                            .state
                            .as_ref()
                            .and_then(|flow| flow.current.as_ref())
                            .is_some_and(|current| current.attempt == 0);
                        if attempt_zero {
                            let next_request = self.claim_flow.request();
                            self.claim_flow.state.as_mut().and_then(|flow| {
                                let current = flow.current.as_mut()?;
                                current.attempt = 1;
                                current.phase = ClaimPhase::Preparing;
                                current.request = next_request;
                                Some((
                                    flow.platform,
                                    next_request,
                                    account_id.clone(),
                                    plan_id.clone(),
                                ))
                            })
                        } else {
                            None
                        }
                    };
                    if let Some((platform, request, account_id, plan_id)) = retry {
                        self.workbench.claim_flow_note(
                            platform,
                            NoticeKind::Info,
                            "验证码未通过，正在重新获取验证码并重试一次。".into(),
                        );
                        self.claim_dispatch(Command::PrepareClaim {
                            platform,
                            request,
                            account_id,
                            plan_id,
                        });
                    } else {
                        self.stop_claim_flow(
                            NoticeKind::Warning,
                            "验证码未通过，请在 ZCode 客户端领取。".into(),
                        );
                    }
                }
            },
            Err(error) => self.handle_claim_error(error, Tally::Failed, Some(plan_id)),
        }
    }

    fn handle_claim_error(&mut self, error: PlatformError, tally: Tally, _plan_id: Option<String>) {
        let account_id = self
            .claim_flow
            .state
            .as_ref()
            .and_then(|flow| flow.current.as_ref())
            .map(|current| current.account_id.clone());
        let platform = self.claim_flow.state.as_ref().map(|flow| flow.platform);
        match error {
            PlatformError::RateLimited => self.stop_claim_flow(
                NoticeKind::Warning,
                "请求受限，已停止本轮领取，请稍后再试。".into(),
            ),
            PlatformError::Unavailable => self.stop_claim_flow(
                NoticeKind::Warning,
                "ZCode 接口暂时不可用，已停止本轮领取。".into(),
            ),
            PlatformError::NotLoggedIn => {
                if let (Some(platform), Some(account_id)) = (platform, account_id) {
                    self.workbench.claim_flow_needs_login(platform, &account_id);
                }
                self.finish_current_claim(tally, Some((NoticeKind::Warning, error.to_string())));
            }
            PlatformError::AccountNotFound => {
                self.finish_current_claim(Tally::Skipped, None);
            }
            PlatformError::ResetUncertain(_)
            | PlatformError::NotInstalled
            | PlatformError::System
            | PlatformError::Retry(_, _)
            | PlatformError::Message(_) => {
                let message = error.to_string();
                let single_message = message.clone();
                self.finish_current_claim(tally, Some((NoticeKind::Warning, single_message)));
            }
        }
    }

    pub(crate) fn tick_auto_claim(&mut self) {
        let now = Instant::now();
        for platform in super::PLATFORMS {
            if platform.kind != PlatformKind::ZCode {
                continue;
            }
            let Some(settings) = self.workbench.claim_settings(platform) else {
                continue;
            };
            if !settings.enabled {
                self.auto_next_probe.remove(&platform);
                continue;
            }
            if self.claim_flow.is_active() {
                continue;
            }
            let Some(state) = self.workbench.state(platform) else {
                continue;
            };
            if state.global_busy.is_some()
                || state.oauth.is_some()
                || !state.busy.is_empty()
                || state.accounts_loading
                || state.accounts_error.is_some()
            {
                continue;
            }
            let interval = Duration::from_secs(settings.interval_minutes.max(5) * 60);
            if state.accounts.is_empty() && state.list_request == 0 {
                let commands = self.workbench.auto_claim_refresh(platform);
                if !commands.is_empty() {
                    self.dispatch(commands);
                }
                self.auto_next_probe.insert(platform, now + interval);
                continue;
            }
            if state.statuses.values().any(|status| status.loading) {
                continue;
            }
            let (targets, skipped, _) = self.collect_batch_targets(platform);
            if targets.is_empty() {
                let due = self
                    .auto_next_probe
                    .get(&platform)
                    .is_none_or(|at| now >= *at);
                if due {
                    self.auto_next_probe.insert(platform, now + interval);
                    let commands = self.workbench.auto_probe_claim_status(platform);
                    if !commands.is_empty() {
                        self.dispatch(commands);
                    }
                }
                continue;
            }
            let due = self
                .auto_last_attempt
                .get(&platform)
                .is_none_or(|at| now.duration_since(*at) >= interval);
            if !due {
                continue;
            }
            self.auto_last_attempt.insert(platform, now);
            self.auto_next_probe.insert(platform, now + interval);
            self.start_claim_targets(platform, targets, true, skipped);
        }
    }

    pub(crate) fn set_auto_claim_settings(
        &mut self,
        platform: PlatformId,
        settings: AutoClaimSettings,
    ) {
        let settings = settings.normalized();
        let commands = self.workbench.begin_save_claim_settings(platform, settings);
        if commands.is_empty() {
            self.workbench.claim_flow_note(
                platform,
                NoticeKind::Warning,
                "当前有其他操作进行中，请稍后再修改自动领取设置。".into(),
            );
            return;
        }
        self.dispatch(commands);
    }

    pub(crate) fn toggle_auto_claim(&mut self, platform: PlatformId) {
        let Some(mut settings) = self.workbench.claim_settings(platform) else {
            return;
        };
        settings.enabled = !settings.enabled;
        self.set_auto_claim_settings(platform, settings);
    }

    pub(crate) fn set_auto_claim_interval(&mut self, platform: PlatformId, minutes: u64) {
        let Some(mut settings) = self.workbench.claim_settings(platform) else {
            return;
        };
        settings.interval_minutes = minutes;
        self.set_auto_claim_settings(platform, settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{PlatformSlot, Workbench, account_order, browser, types::JobResult},
        core::{
            model::{
                Account, AutoClaimSettings, CaptchaSpec, CheckinState, ClaimOffer, ClaimOutcome,
                ClaimReceipt, ClaimSource, CreditsState, Grant, PlatformId, PlatformKind,
            },
            platform::{Installation, Platform},
            secret,
        },
    };
    use std::{
        collections::BTreeMap,
        fs,
        sync::{
            Arc, Mutex, RwLock,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    const ID: PlatformId = PlatformId::new(PlatformKind::ZCode, crate::core::model::Edition::China);

    fn offer(plan_id: &str, priority: i64) -> ClaimOffer {
        let now = SystemTime::now();
        ClaimOffer {
            plan_id: plan_id.into(),
            name: format!("套餐 {plan_id}"),
            description: "合成活动".into(),
            priority,
            grants: vec![Grant {
                name: "GLM".into(),
                units: 300_000_000.0,
                period: "one_time".into(),
            }],
            starts_at: Some(now - Duration::from_secs(3600)),
            ends_at: Some(now + Duration::from_secs(3600)),
            effective_at: Some(now),
            source: ClaimSource::Billing,
            campaign_id: None,
        }
    }

    fn account(id: &str) -> Account {
        Account {
            id: id.into(),
            label: format!("账号 {id}"),
            detail: String::new(),
            current: id == "a1",
            last_started_at: None,
            source: crate::core::model::AccountSource::Desktop,
            auth_platform: None,
        }
    }

    #[derive(Default)]
    struct Calls {
        prepare: AtomicUsize,
        submit: AtomicUsize,
        offers: AtomicUsize,
    }

    enum Script {
        Claimed,
        RateLimited,
        RejectThenClaim,
        TwoRejects,
    }

    struct Fake {
        calls: Arc<Calls>,
        script: Mutex<Script>,
        plan_id: String,
        settings: AutoClaimSettings,
    }

    impl Fake {
        fn receipt(&self) -> ClaimReceipt {
            ClaimReceipt {
                plan_id: self.plan_id.clone(),
                name: "套餐 p1".into(),
                source: ClaimSource::Billing,
                effective_at: None,
                ends_at: None,
                total_units: 300_000_000.0,
            }
        }
    }

    impl Platform for Fake {
        fn id(&self) -> PlatformId {
            ID
        }
        fn detect(&self) -> Result<Installation, PlatformError> {
            Ok(Installation {
                version: "4.2.1".into(),
                running: false,
            })
        }
        fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
            Ok(Vec::new())
        }
        fn import_current(&mut self) -> Result<Account, PlatformError> {
            Err(PlatformError::NotLoggedIn)
        }
        fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn refresh_credits(&mut self, _account_id: &str) -> Result<CreditsState, PlatformError> {
            Ok(CreditsState::Unknown)
        }
        fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
            Ok(CheckinState::Available)
        }
        fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
            Err(PlatformError::Unavailable)
        }
        fn rename(&mut self, _account_id: &str, _label: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn begin_add_account(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
        fn remove(&mut self, _account_id: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn claim_offers(&mut self, _account_id: &str) -> Result<Vec<ClaimOffer>, PlatformError> {
            self.calls.offers.fetch_add(1, Ordering::SeqCst);
            Ok(vec![offer(&self.plan_id, 3)])
        }
        fn prepare_claim(
            &mut self,
            _account_id: &str,
            plan_id: &str,
        ) -> Result<ClaimPreparation, PlatformError> {
            self.calls.prepare.fetch_add(1, Ordering::SeqCst);
            Ok(ClaimPreparation {
                offer: offer(plan_id, 3),
                captcha: CaptchaSpec::default(),
            })
        }
        fn submit_claim(
            &mut self,
            _account_id: &str,
            _plan_id: &str,
            _captcha_param: Option<&str>,
            _captcha_region: Option<&str>,
        ) -> Result<ClaimDecision, PlatformError> {
            let n = self.calls.submit.fetch_add(1, Ordering::SeqCst);
            let mut script = self.script.lock().unwrap();
            match &mut *script {
                Script::Claimed => Ok(ClaimDecision::Claimed(self.receipt())),
                Script::RateLimited => Err(PlatformError::RateLimited),
                Script::RejectThenClaim => {
                    if n == 0 {
                        Ok(ClaimDecision::CaptchaRejected)
                    } else {
                        Ok(ClaimDecision::Claimed(self.receipt()))
                    }
                }
                Script::TwoRejects => Ok(ClaimDecision::CaptchaRejected),
            }
        }
        fn claim_settings(&self) -> Result<AutoClaimSettings, PlatformError> {
            Ok(self.settings.clone())
        }
        fn set_claim_settings(&mut self, settings: AutoClaimSettings) -> Result<(), PlatformError> {
            self.settings = settings.normalized();
            Ok(())
        }
    }

    fn app_with(
        plan_id: &str,
        script: Script,
        accounts: Vec<Account>,
        statuses: Vec<(&str, Vec<ClaimOffer>)>,
    ) -> (App, Arc<Calls>) {
        let calls = Arc::new(Calls::default());
        let fake = Fake {
            calls: Arc::clone(&calls),
            script: Mutex::new(script),
            plan_id: plan_id.to_string(),
            settings: AutoClaimSettings::default(),
        };
        let slot = PlatformSlot {
            id: ID,
            shared: Arc::new(Mutex::new(Box::new(fake) as Box<dyn Platform + Send>)),
            gate: Arc::new(RwLock::new(())),
        };
        let home = std::env::temp_dir().join(format!(
            "cadt-perch-claims-{}",
            secret::random_hex(4).unwrap_or_default()
        ));
        let _ = fs::create_dir_all(&home);
        let mut app = App {
            workbench: Workbench::new([ID]),
            platforms: BTreeMap::from([(ID, slot)]),
            queue: crate::core::jobs::JobQueue::new(),
            orders: account_order::Store::new(None),
            guide_opener: |_| false,
            browser_store: browser::Store::new(None),
            edge: browser::Engine::production(),
            minimax_oauth: BTreeMap::new(),
            next_oauth_session: 1,
            analysis: None,
            analysis_loading: false,
            analysis_error: None,
            proxy: crate::proxy::ProxyController::new(&home),
            claim_flow: ClaimFlow::default(),
            auto_next_probe: BTreeMap::new(),
            auto_last_attempt: BTreeMap::new(),
            settings: crate::core::settings::Settings::default(),
            settings_error: None,
            codex_auto_warmup_next: BTreeMap::new(),
            codex_auto_warmup_inflight: None,
            codex_auto_warmup_status: None,
            codex_auto_warmup_needs_login: std::collections::BTreeSet::new(),
            codex_auto_warmup_failures: BTreeMap::new(),
            codex_auto_warmup_refresh_pending: None,
            codex_warmup_anchors: BTreeMap::new(),
            reset: Default::default(),
            codex_warmup_last_tick: None,
            codex_warmup_accounts_retry_at: None,
            preserve_status: None,
            history: None,
            background: crate::app::background::State::default(),
            proxy_pool: Vec::new(),
            proxy_pool_at: None,
            proxy_pool_updated: None,
            proxy_pool_loading: false,
            autostart_loading: false,
            backup: None,
            bindings: Default::default(),
            tunnel: Default::default(),
            update: Default::default(),
            scheduler: crate::app::scheduler::Scheduler::new(None),
        };
        let commands = app.workbench.refresh();
        let request = commands[0].request();
        let followups = app.workbench.apply(
            ID,
            JobResult::Refreshed {
                request,
                installation: Ok(Installation {
                    version: "4.2.1".into(),
                    running: false,
                }),
                accounts: Ok(accounts),
            },
        );
        for followup in followups {
            if let Command::Status {
                request,
                account_id,
                ..
            } = followup
            {
                let offers = statuses
                    .iter()
                    .find(|(id, _)| *id == account_id)
                    .map(|(_, offers)| offers.clone())
                    .unwrap_or_default();
                app.workbench.apply(
                    ID,
                    JobResult::Status {
                        request,
                        account_id,
                        credits: Ok(CreditsState::Ready(crate::core::model::Credits {
                            total: 1.0,
                            unlimited: false,
                            updated_at: SystemTime::now(),
                        })),
                        checkin: Ok(CheckinState::Available),
                        offers: Ok(offers),
                    },
                );
            }
        }
        let _ = followups;
        (app, calls)
    }

    fn pump(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            app.drain();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(done(app), "claim flow did not finish");
    }

    #[test]
    fn single_claim_prepares_submits_and_updates_status() {
        let (mut app, calls) = app_with(
            "p1",
            Script::Claimed,
            vec![account("a1")],
            vec![("a1", vec![offer("p1", 3)])],
        );
        app.claim_daily("a1");
        pump(&mut app, |app| !app.claim_flow.is_active());
        assert_eq!(calls.prepare.load(Ordering::SeqCst), 1);
        assert_eq!(calls.submit.load(Ordering::SeqCst), 1);
        let state = app.workbench.active_state().unwrap();
        assert!(state.busy.is_empty());
        assert!(state.statuses["a1"].offers.is_empty());
        assert_eq!(state.statuses["a1"].checkin, CheckinState::Claimed);
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("已领取"))
        );
    }

    #[test]
    fn batch_claims_accounts_serially() {
        let accounts = vec![account("a1"), account("a2")];
        let statuses = vec![("a1", vec![offer("p1", 3)]), ("a2", vec![offer("p1", 3)])];
        let (mut app, calls) = app_with("p1", Script::Claimed, accounts, statuses);
        assert!(app.start_zcode_claim_all(ID));
        pump(&mut app, |app| !app.claim_flow.is_active());
        assert_eq!(calls.prepare.load(Ordering::SeqCst), 2);
        assert_eq!(calls.submit.load(Ordering::SeqCst), 2);
        let state = app.workbench.active_state().unwrap();
        assert!(state.global_busy.is_none());
        assert!(state.statuses["a1"].offers.is_empty());
        assert!(state.statuses["a2"].offers.is_empty());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("新领 2"))
        );
    }

    #[test]
    fn rate_limit_stops_remaining_accounts() {
        let accounts = vec![account("a1"), account("a2")];
        let statuses = vec![("a1", vec![offer("p1", 3)]), ("a2", vec![offer("p1", 3)])];
        let (mut app, calls) = app_with("p1", Script::RateLimited, accounts, statuses);
        app.start_zcode_claim_all(ID);
        pump(&mut app, |app| !app.claim_flow.is_active());
        assert_eq!(calls.submit.load(Ordering::SeqCst), 1);
        let state = app.workbench.active_state().unwrap();
        assert!(state.global_busy.is_none());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("受限"))
        );
        assert!(!state.statuses["a2"].offers.is_empty());
    }

    #[test]
    fn captcha_rejected_retries_only_once() {
        let (mut app, calls) = app_with(
            "p1",
            Script::RejectThenClaim,
            vec![account("a1")],
            vec![("a1", vec![offer("p1", 3)])],
        );
        app.claim_daily("a1");
        pump(&mut app, |app| !app.claim_flow.is_active());
        assert_eq!(calls.prepare.load(Ordering::SeqCst), 2);
        assert_eq!(calls.submit.load(Ordering::SeqCst), 2);
        assert!(
            app.workbench.active_state().unwrap().statuses["a1"]
                .offers
                .is_empty()
        );

        let (mut app, calls) = app_with(
            "p1",
            Script::TwoRejects,
            vec![account("a1")],
            vec![("a1", vec![offer("p1", 3)])],
        );
        app.claim_daily("a1");
        pump(&mut app, |app| !app.claim_flow.is_active());
        assert_eq!(calls.prepare.load(Ordering::SeqCst), 2);
        assert_eq!(calls.submit.load(Ordering::SeqCst), 2);
        let state = app.workbench.active_state().unwrap();
        assert!(state.busy.is_empty());
        assert!(
            state
                .notice
                .as_ref()
                .is_some_and(|n| n.text.contains("验证码未通过"))
        );
    }

    #[test]
    fn zcode_batch_targets_skip_frozen_but_single_claim_remains_available() {
        let statuses = vec![("a1", vec![offer("p1", 3)]), ("a2", vec![offer("p2", 2)])];
        let (mut app, _calls) = app_with(
            "p1",
            Script::Claimed,
            vec![account("a1"), account("a2")],
            statuses,
        );
        app.workbench.set_frozen_account(ID, "a2", true);
        let (targets, skipped, total) = app.collect_batch_targets(ID);
        assert_eq!(total, 2);
        assert_eq!(skipped, 1, "冻结账号计入跳过");
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].account_id, "a1");
        // 单账号手动领取仍可选冻结账号。
        assert!(app.pick_claim_target(ID, "a2", None).is_some());
    }

    #[test]
    fn auto_claim_is_off_by_default_and_runs_when_enabled() {
        let statuses = vec![("a1", vec![offer("p1", 3)])];
        let (mut app, calls) =
            app_with("p1", Script::Claimed, vec![account("a1")], statuses.clone());
        app.drain();
        assert_eq!(calls.prepare.load(Ordering::SeqCst), 0);

        let (mut app, calls) = app_with("p1", Script::Claimed, vec![account("a1")], statuses);
        app.workbench.seed_claim_settings(
            ID,
            AutoClaimSettings {
                enabled: true,
                interval_minutes: 5,
            },
        );
        app.drain();
        pump(&mut app, |app| {
            !app.claim_flow.is_active() && calls.submit.load(Ordering::SeqCst) == 1
        });
        assert_eq!(calls.submit.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn claim_settings_toggle_persists_through_command() {
        let (mut app, _calls) = app_with("p1", Script::Claimed, Vec::new(), Vec::new());
        // App::new 在真实启动时读取设置；这里手工提供默认关闭配置。
        app.workbench
            .seed_claim_settings(ID, AutoClaimSettings::default());
        app.toggle_auto_claim(ID);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            app.drain();
            if app.workbench.claim_settings(ID).is_some_and(|s| s.enabled) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let settings = app.workbench.claim_settings(ID).unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.interval_minutes, 10);
        app.set_auto_claim_interval(ID, 180);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            app.drain();
            if app
                .workbench
                .claim_settings(ID)
                .is_some_and(|s| s.interval_minutes == 180)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            app.workbench.claim_settings(ID).unwrap().interval_minutes,
            180
        );
    }
}
