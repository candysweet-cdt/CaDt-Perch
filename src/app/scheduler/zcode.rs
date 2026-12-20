//! ZCode 定时活动套餐领取子流程：查询可领套餐 → 准备 → 验证码（主窗可见直接弹窗；
//! 收进托盘先发托盘提醒并在用户打开主窗后自动续接，2 分钟超时跳过）→ 提交。

use super::{
    super::PlatformSlot,
    runner::{self, ZCodeOffersOutcome, ZCodePrepareOutcome, ZCodeSubmitOutcome},
};
use crate::{
    app::{AppEvent, JobQueue, types::CaptchaParam},
    captcha,
    core::tray,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime},
};

/// 主窗口收进托盘时，等待用户点开主窗口完成验证码的超时上限。
const TRAY_CAPTCHA_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) enum ZCodeEvent {
    Offers {
        request: u64,
        account_id: String,
        outcome: ZCodeOffersOutcome,
    },
    Prepared {
        request: u64,
        account_id: String,
        plan_id: String,
        outcome: Box<ZCodePrepareOutcome>,
    },
    Submitted {
        request: u64,
        account_id: String,
        plan_id: String,
        outcome: ZCodeSubmitOutcome,
    },
    Captcha {
        request: u64,
        outcome: captcha::Outcome,
    },
}

pub(super) enum Transition {
    Continue,
    WaitBackground,
    WaitCaptcha,
    WaitTrayWindow { since: Instant },
    Done(runner::AccountOutcome),
}

pub(super) struct Session {
    platform_slot: PlatformSlot,
    account_id: String,
    check_first: bool,
    force_foreground_captcha: bool,
    offers: VecDeque<(String, String)>,
    current_offer: Option<(String, String)>,
    captcha_retried: bool,
    claimed_any: bool,
    already_any: bool,
    last_skip: Option<String>,
    last_fail: Option<(String, bool, bool, bool, bool)>,
    pub(super) captcha_handle: Option<captcha::Handle>,
    pub(super) awaiting_tray_since: Option<Instant>,
}

impl Session {
    pub(super) fn new(platform_slot: PlatformSlot, account_id: String, check_first: bool) -> Self {
        Self {
            platform_slot,
            account_id,
            check_first,
            force_foreground_captcha: false,
            offers: VecDeque::new(),
            current_offer: None,
            captcha_retried: false,
            claimed_any: false,
            already_any: false,
            last_skip: None,
            last_fail: None,
            captcha_handle: None,
            awaiting_tray_since: None,
        }
    }

    pub(super) fn is_waiting_tray(&self) -> bool {
        self.awaiting_tray_since.is_some()
    }

    pub(super) fn tray_timed_out(&self, now: Instant) -> bool {
        self.awaiting_tray_since
            .is_some_and(|since| now.duration_since(since) >= TRAY_CAPTCHA_TIMEOUT)
    }

    pub(super) fn cancel_captcha(&mut self) {
        self.awaiting_tray_since = None;
        if let Some(handle) = self.captcha_handle.take() {
            handle.cancel();
        }
    }

    /// 发起后台查询当前账号可领活动套餐列表。
    pub(super) fn start_offers(&self, request: u64, queue: &JobQueue<AppEvent>) -> bool {
        let slot = self.platform_slot.clone();
        let account_id = self.account_id.clone();
        queue
            .spawn(move |sink| {
                let outcome = runner::run_zcode_offers(&slot, &account_id, SystemTime::now());
                sink.send(AppEvent::ScheduleZCodeOffers {
                    request,
                    account_id,
                    outcome,
                });
            })
            .is_ok()
    }

    pub(super) fn on_offers(
        &mut self,
        request: u64,
        outcome: ZCodeOffersOutcome,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        match outcome {
            ZCodeOffersOutcome::Offers(list) => {
                self.offers = list
                    .into_iter()
                    .map(|o| {
                        let name = if o.name.trim().is_empty() {
                            o.plan_id.clone()
                        } else {
                            o.name
                        };
                        (o.plan_id, name)
                    })
                    .collect();
                self.prepare_next_offer(request, queue)
            }
            ZCodeOffersOutcome::Skipped(reason) => {
                Transition::Done(runner::AccountOutcome::Skipped {
                    reason,
                    needs_login: false,
                })
            }
            ZCodeOffersOutcome::NeedsLogin => Transition::Done(runner::AccountOutcome::Skipped {
                reason: "需要重新登录".into(),
                needs_login: true,
            }),
            ZCodeOffersOutcome::Failed {
                reason,
                retryable,
                rate_limited,
            } => Transition::Done(runner::AccountOutcome::Failed {
                reason,
                retryable,
                rate_limited,
                uncertain: false,
                needs_login: false,
            }),
        }
    }

    fn prepare_next_offer(&mut self, request: u64, queue: &JobQueue<AppEvent>) -> Transition {
        let Some((plan_id, plan_name)) = self.offers.pop_front() else {
            return Transition::Done(self.summarize_account());
        };
        self.current_offer = Some((plan_id.clone(), plan_name));
        self.captcha_retried = false;
        let slot = self.platform_slot.clone();
        let account_id = self.account_id.clone();
        if queue
            .spawn(move |sink| {
                let outcome = runner::run_zcode_prepare(&slot, &account_id, &plan_id);
                sink.send(AppEvent::ScheduleZCodePrepared {
                    request,
                    account_id,
                    plan_id,
                    outcome: Box::new(outcome),
                });
            })
            .is_ok()
        {
            Transition::WaitBackground
        } else {
            Transition::Done(runner::AccountOutcome::Failed {
                reason: "后台任务未能启动".into(),
                retryable: true,
                rate_limited: false,
                uncertain: false,
                needs_login: false,
            })
        }
    }

    pub(super) fn on_prepared(
        &mut self,
        request: u64,
        outcome: ZCodePrepareOutcome,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        let (_plan_id, plan_name) = match self.current_offer.clone() {
            Some(pair) => pair,
            None => return Transition::Done(self.summarize_account()),
        };
        match outcome {
            ZCodePrepareOutcome::Ready(prep) => {
                if !prep.captcha.enabled {
                    return self.dispatch_submit(request, None, None, queue);
                }
                // 主窗口在前台可见时直接弹独立验证窗；收进托盘时先发托盘气泡提醒，不打断当前窗口。
                let allow_popup = self.force_foreground_captcha || tray::main_window_visible();
                self.force_foreground_captcha = false;
                if allow_popup {
                    self.spawn_captcha(request, prep.captcha, queue)
                } else {
                    tray::notify(
                        "定时自动领取 · 需要验证",
                        &format!(
                            "ZCode 定时领取「{plan_name}」需要完成验证码，请点击托盘图标打开主窗口继续（2 分钟内有效）。"
                        ),
                    );
                    Transition::WaitTrayWindow {
                        since: Instant::now(),
                    }
                }
            }
            ZCodePrepareOutcome::Already(_) => {
                self.already_any = true;
                self.prepare_next_offer(request, queue)
            }
            ZCodePrepareOutcome::Skipped(reason) => {
                self.last_skip = Some(reason);
                self.prepare_next_offer(request, queue)
            }
            ZCodePrepareOutcome::Failed {
                reason,
                retryable,
                rate_limited,
                needs_login,
            } => {
                if needs_login {
                    return Transition::Done(runner::AccountOutcome::Failed {
                        reason,
                        retryable: false,
                        rate_limited: false,
                        uncertain: false,
                        needs_login: true,
                    });
                }
                self.record_fail(reason, retryable, rate_limited, false, false);
                if rate_limited {
                    return Transition::Done(self.summarize_account());
                }
                self.prepare_next_offer(request, queue)
            }
        }
    }

    /// 用户在托盘提醒后打开主窗口时，由主线程调用以继续弹出验证码辅助小窗。
    pub(super) fn resume_from_tray(
        &mut self,
        request: u64,
        queue: &JobQueue<AppEvent>,
    ) -> Option<Transition> {
        self.awaiting_tray_since?;
        self.awaiting_tray_since = None;
        let (plan_id, _) = self.current_offer.clone()?;
        let slot = self.platform_slot.clone();
        let account_id = self.account_id.clone();
        // 重新 prepare 获取新鲜验证码配置再弹窗，避免旧验证码会话超时。
        self.force_foreground_captcha = true;
        if queue
            .spawn(move |sink| {
                let outcome = runner::run_zcode_prepare(&slot, &account_id, &plan_id);
                sink.send(AppEvent::ScheduleZCodePrepared {
                    request,
                    account_id,
                    plan_id,
                    outcome: Box::new(outcome),
                });
            })
            .is_ok()
        {
            Some(Transition::WaitBackground)
        } else {
            Some(Transition::Done(runner::AccountOutcome::Failed {
                reason: "后台任务未能启动".into(),
                retryable: false,
                rate_limited: false,
                uncertain: false,
                needs_login: false,
            }))
        }
    }

    fn spawn_captcha(
        &mut self,
        request: u64,
        spec: crate::core::model::CaptchaSpec,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        let sender_clone = queue.sender();
        match captcha::start(spec, move |outcome| {
            sender_clone.send(AppEvent::ScheduleCaptcha(request, outcome));
        }) {
            Ok(handle) => {
                self.captcha_handle = Some(handle);
                Transition::WaitCaptcha
            }
            Err(message) => {
                self.record_fail(message, false, false, false, false);
                Transition::Done(self.summarize_account())
            }
        }
    }

    pub(super) fn on_captcha(
        &mut self,
        request: u64,
        outcome: captcha::Outcome,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        let _ = self.captcha_handle.take();
        match outcome {
            captcha::Outcome::Success { param, region } => {
                if param.trim().is_empty() {
                    self.record_fail(
                        "验证码参数为空，请手动领取".into(),
                        false,
                        false,
                        false,
                        false,
                    );
                    return Transition::Done(self.summarize_account());
                }
                self.dispatch_submit(request, Some(param), Some(region), queue)
            }
            captcha::Outcome::Cancelled => {
                self.last_skip = Some("已取消验证码".into());
                Transition::Done(self.summarize_account())
            }
            captcha::Outcome::Failed(message) => {
                self.record_fail(message, false, false, false, false);
                Transition::Done(self.summarize_account())
            }
        }
    }

    fn dispatch_submit(
        &mut self,
        request: u64,
        param: Option<String>,
        region: Option<String>,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        let (plan_id, _) = match self.current_offer.clone() {
            Some(pair) => pair,
            None => return Transition::Done(self.summarize_account()),
        };
        let slot = self.platform_slot.clone();
        let account_id = self.account_id.clone();
        let captcha_param = param.map(CaptchaParam::new);
        if queue
            .spawn(move |sink| {
                let outcome = runner::run_zcode_submit(
                    &slot,
                    &account_id,
                    &plan_id,
                    captcha_param.as_ref().map(|p| p.as_str().to_owned()),
                    region,
                );
                sink.send(AppEvent::ScheduleZCodeSubmitted {
                    request,
                    account_id,
                    plan_id,
                    outcome,
                });
            })
            .is_ok()
        {
            Transition::WaitBackground
        } else {
            Transition::Done(runner::AccountOutcome::Failed {
                reason: "后台任务未能启动".into(),
                retryable: true,
                rate_limited: false,
                uncertain: false,
                needs_login: false,
            })
        }
    }

    pub(super) fn on_submitted(
        &mut self,
        request: u64,
        outcome: ZCodeSubmitOutcome,
        queue: &JobQueue<AppEvent>,
    ) -> Transition {
        match outcome {
            ZCodeSubmitOutcome::Claimed => {
                self.claimed_any = true;
                self.prepare_next_offer(request, queue)
            }
            ZCodeSubmitOutcome::Already => {
                self.already_any = true;
                self.prepare_next_offer(request, queue)
            }
            ZCodeSubmitOutcome::Skipped(reason) => {
                self.last_skip = Some(reason);
                self.prepare_next_offer(request, queue)
            }
            ZCodeSubmitOutcome::CaptchaRejected if !self.captcha_retried => {
                self.captcha_retried = true;
                let (plan_id, _) = match self.current_offer.clone() {
                    Some(pair) => pair,
                    None => return Transition::Done(self.summarize_account()),
                };
                let slot = self.platform_slot.clone();
                let account_id = self.account_id.clone();
                if queue
                    .spawn(move |sink| {
                        let outcome = runner::run_zcode_prepare(&slot, &account_id, &plan_id);
                        sink.send(AppEvent::ScheduleZCodePrepared {
                            request,
                            account_id,
                            plan_id,
                            outcome: Box::new(outcome),
                        });
                    })
                    .is_ok()
                {
                    Transition::WaitBackground
                } else {
                    Transition::Done(self.summarize_account())
                }
            }
            ZCodeSubmitOutcome::CaptchaRejected => {
                self.record_fail(
                    "验证码未通过，请手动领取".into(),
                    false,
                    false,
                    false,
                    false,
                );
                Transition::Done(self.summarize_account())
            }
            ZCodeSubmitOutcome::Failed {
                reason,
                retryable,
                rate_limited,
                uncertain,
                needs_login,
            } => {
                if needs_login {
                    return Transition::Done(runner::AccountOutcome::Failed {
                        reason,
                        retryable: false,
                        rate_limited: false,
                        uncertain: false,
                        needs_login: true,
                    });
                }
                self.record_fail(reason, retryable, rate_limited, uncertain, false);
                if rate_limited {
                    return Transition::Done(self.summarize_account());
                }
                self.prepare_next_offer(request, queue)
            }
        }
    }

    pub(super) fn timeout_outcome(&mut self) -> runner::AccountOutcome {
        self.cancel_captcha();
        if self.claimed_any || self.already_any {
            self.last_skip = Some("其余套餐等待验证超时".into());
            self.summarize_account()
        } else {
            runner::AccountOutcome::Skipped {
                reason: "等待验证超时，已跳过".into(),
                needs_login: false,
            }
        }
    }

    fn record_fail(
        &mut self,
        reason: String,
        retryable: bool,
        rate_limited: bool,
        uncertain: bool,
        needs_login: bool,
    ) {
        self.last_fail = Some((reason, retryable, rate_limited, uncertain, needs_login));
    }

    fn summarize_account(&self) -> runner::AccountOutcome {
        if self.claimed_any {
            runner::AccountOutcome::Claimed
        } else if self.already_any {
            runner::AccountOutcome::Already
        } else if let Some((reason, retryable, rate_limited, uncertain, needs_login)) =
            self.last_fail.clone()
        {
            runner::AccountOutcome::Failed {
                reason,
                retryable,
                rate_limited,
                uncertain,
                needs_login,
            }
        } else {
            runner::AccountOutcome::Skipped {
                reason: self
                    .last_skip
                    .clone()
                    .unwrap_or_else(|| "当前无可领活动套餐".into()),
                needs_login: false,
            }
        }
    }

    pub(super) fn check_first(&self) -> bool {
        self.check_first
    }

    pub(super) fn account_id(&self) -> &str {
        &self.account_id
    }
}
