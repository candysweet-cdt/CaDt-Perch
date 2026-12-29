//! 定时任务的后台执行步骤、错误分类与结果汇总。
//! 所有网络与平台写操作都在后台线程经 `PlatformSlot` 独占锁执行，不切号、不关闭客户端。

use super::super::{PlatformSlot, exclusive_account, new_platform};
use crate::core::{
    model::{
        CheckinState, ClaimDecision, ClaimOffer, ClaimOutcome, ClaimPreparation, PlatformId,
        PlatformKind,
    },
    platform::PlatformError,
    schedule::{RunStatus, RunTrigger},
};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AccountOutcome {
    Claimed,
    Already,
    Skipped {
        reason: String,
        needs_login: bool,
    },
    Failed {
        reason: String,
        retryable: bool,
        rate_limited: bool,
        /// 上次写请求可能已送达（读取超时等），下次重试前必须先只读核对状态。
        uncertain: bool,
        needs_login: bool,
    },
}

impl AccountOutcome {
    pub(super) fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                retryable: true,
                ..
            }
        )
    }

    pub(super) fn is_rate_limited(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                rate_limited: true,
                ..
            }
        )
    }

    pub(super) fn is_uncertain(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                uncertain: true,
                ..
            }
        )
    }

    pub(super) fn needs_login(&self) -> bool {
        match self {
            Self::Skipped { needs_login, .. } | Self::Failed { needs_login, .. } => *needs_login,
            _ => false,
        }
    }
}

pub(crate) enum ZCodePrepareOutcome {
    Ready(Box<ClaimPreparation>),
    Already(String),
    Skipped(String),
    Failed {
        reason: String,
        retryable: bool,
        rate_limited: bool,
        needs_login: bool,
    },
}

pub(crate) enum ZCodeSubmitOutcome {
    Claimed,
    Already,
    Skipped(String),
    CaptchaRejected,
    Failed {
        reason: String,
        retryable: bool,
        rate_limited: bool,
        uncertain: bool,
        needs_login: bool,
    },
}

pub(crate) enum ZCodeOffersOutcome {
    Offers(Vec<ClaimOffer>),
    Skipped(String),
    NeedsLogin,
    Failed {
        reason: String,
        retryable: bool,
        rate_limited: bool,
    },
}

/// 针对普通每日签到平台执行单个账号领取；`check_first` 为真时先只读核实，避免重发已成功的写请求。
pub(super) fn run_daily_account(
    slot: &PlatformSlot,
    _platform_id: PlatformId,
    account_id: &str,
    check_first: bool,
) -> AccountOutcome {
    exclusive_account(slot, account_id, |platform| {
        if check_first {
            match platform.refresh_checkin(account_id) {
                Ok(CheckinState::Claimed) => return AccountOutcome::Already,
                Ok(CheckinState::Unavailable) => {
                    return AccountOutcome::Skipped {
                        reason: "当前无可领项".into(),
                        needs_login: false,
                    };
                }
                Err(PlatformError::NotLoggedIn) => {
                    return AccountOutcome::Skipped {
                        reason: PlatformError::NotLoggedIn.to_string(),
                        needs_login: true,
                    };
                }
                Ok(CheckinState::Available) => {}
                Ok(CheckinState::Unknown) => {
                    return AccountOutcome::Skipped {
                        reason: "未能确认可领，已跳过".into(),
                        needs_login: false,
                    };
                }
                Err(error) => return classify_daily_error(error),
            }
        }
        match platform.claim_daily(account_id) {
            Ok(ClaimOutcome::Claimed) => AccountOutcome::Claimed,
            Ok(ClaimOutcome::AlreadyClaimed) => AccountOutcome::Already,
            Ok(ClaimOutcome::NotAvailable) => AccountOutcome::Skipped {
                reason: "当前无可领项".into(),
                needs_login: false,
            },
            Err(error) => classify_daily_error(error),
        }
    })
}

pub(super) fn run_zcode_offers(
    slot: &PlatformSlot,
    account_id: &str,
    now: SystemTime,
) -> ZCodeOffersOutcome {
    exclusive_account(slot, account_id, |platform| {
        match platform.claim_offers(account_id) {
            Ok(offers) => {
                let claimable: Vec<ClaimOffer> = offers
                    .into_iter()
                    .filter(|offer| offer.claimable_at(now))
                    .collect();
                if claimable.is_empty() {
                    ZCodeOffersOutcome::Skipped("当前无可领活动套餐".into())
                } else {
                    ZCodeOffersOutcome::Offers(claimable)
                }
            }
            Err(PlatformError::NotLoggedIn) => ZCodeOffersOutcome::NeedsLogin,
            Err(PlatformError::AccountNotFound) => {
                ZCodeOffersOutcome::Skipped(PlatformError::AccountNotFound.to_string())
            }
            Err(PlatformError::RateLimited) => ZCodeOffersOutcome::Failed {
                reason: PlatformError::RateLimited.to_string(),
                retryable: true,
                rate_limited: true,
            },
            Err(PlatformError::Unavailable) => ZCodeOffersOutcome::Failed {
                reason: PlatformError::Unavailable.to_string(),
                retryable: true,
                rate_limited: false,
            },
            Err(error) => ZCodeOffersOutcome::Failed {
                reason: error.to_string(),
                retryable: false,
                rate_limited: false,
            },
        }
    })
}

pub(super) fn run_zcode_prepare(
    slot: &PlatformSlot,
    account_id: &str,
    plan_id: &str,
) -> ZCodePrepareOutcome {
    exclusive_account(slot, account_id, |platform| {
        match platform.prepare_claim(account_id, plan_id) {
            Ok(prep) => ZCodePrepareOutcome::Ready(Box::new(prep)),
            Err(PlatformError::RateLimited) => ZCodePrepareOutcome::Failed {
                reason: PlatformError::RateLimited.to_string(),
                retryable: true,
                rate_limited: true,
                needs_login: false,
            },
            Err(PlatformError::Unavailable) => ZCodePrepareOutcome::Failed {
                reason: PlatformError::Unavailable.to_string(),
                retryable: true,
                rate_limited: false,
                needs_login: false,
            },
            Err(PlatformError::NotLoggedIn) => ZCodePrepareOutcome::Failed {
                reason: PlatformError::NotLoggedIn.to_string(),
                retryable: false,
                rate_limited: false,
                needs_login: true,
            },
            Err(PlatformError::Message(msg))
                if msg.contains("已领取") || msg.contains("无需重复") =>
            {
                ZCodePrepareOutcome::Already(msg)
            }
            Err(PlatformError::AccountNotFound | PlatformError::NotInstalled) => {
                ZCodePrepareOutcome::Skipped("账号或客户端不可用".into())
            }
            Err(error) => ZCodePrepareOutcome::Failed {
                reason: error.to_string(),
                retryable: false,
                rate_limited: false,
                needs_login: false,
            },
        }
    })
}

pub(super) fn run_zcode_submit(
    slot: &PlatformSlot,
    account_id: &str,
    plan_id: &str,
    captcha_param: Option<String>,
    captcha_region: Option<String>,
) -> ZCodeSubmitOutcome {
    exclusive_account(slot, account_id, |platform| {
        match platform.submit_claim(
            account_id,
            plan_id,
            captcha_param.as_deref(),
            captcha_region.as_deref(),
        ) {
            Ok(ClaimDecision::Claimed(_)) => ZCodeSubmitOutcome::Claimed,
            Ok(ClaimDecision::AlreadyClaimed) => ZCodeSubmitOutcome::Already,
            Ok(ClaimDecision::NotAvailable(reason)) => ZCodeSubmitOutcome::Skipped(reason),
            Ok(ClaimDecision::CaptchaRejected) => ZCodeSubmitOutcome::CaptchaRejected,
            Err(PlatformError::RateLimited) => ZCodeSubmitOutcome::Failed {
                reason: PlatformError::RateLimited.to_string(),
                retryable: true,
                rate_limited: true,
                uncertain: false,
                needs_login: false,
            },
            Err(PlatformError::Unavailable) => ZCodeSubmitOutcome::Failed {
                reason: PlatformError::Unavailable.to_string(),
                retryable: true,
                rate_limited: false,
                uncertain: true,
                needs_login: false,
            },
            Err(PlatformError::NotLoggedIn) => ZCodeSubmitOutcome::Failed {
                reason: PlatformError::NotLoggedIn.to_string(),
                retryable: false,
                rate_limited: false,
                uncertain: false,
                needs_login: true,
            },
            Err(error) => ZCodeSubmitOutcome::Failed {
                reason: error.to_string(),
                retryable: false,
                rate_limited: false,
                uncertain: false,
                needs_login: false,
            },
        }
    })
}

/// 在独占锁下获取目标平台的已保存桌面账号 ID 列表（用于账号缓存尚未加载完成时兜底）。
pub(super) fn load_desktop_account_ids(platform_id: PlatformId) -> Result<Vec<String>, String> {
    let platform = new_platform(platform_id).map_err(|e| e.to_string())?;
    let accounts = platform.accounts().map_err(|e| e.to_string())?;
    Ok(accounts
        .into_iter()
        .filter(|a| a.source == crate::core::model::AccountSource::Desktop && !a.id.is_empty())
        .map(|a| a.id)
        .collect())
}

pub(super) fn platform_is_zcode(id: PlatformId) -> bool {
    id.kind == PlatformKind::ZCode
}

fn classify_daily_error(error: PlatformError) -> AccountOutcome {
    match error {
        PlatformError::RateLimited => AccountOutcome::Failed {
            reason: error.to_string(),
            retryable: true,
            rate_limited: true,
            uncertain: false,
            needs_login: false,
        },
        PlatformError::Unavailable => AccountOutcome::Failed {
            reason: error.to_string(),
            retryable: true,
            rate_limited: false,
            uncertain: false,
            needs_login: false,
        },
        PlatformError::NotLoggedIn => AccountOutcome::Failed {
            reason: error.to_string(),
            retryable: false,
            rate_limited: false,
            uncertain: false,
            needs_login: true,
        },
        PlatformError::NotInstalled | PlatformError::AccountNotFound => AccountOutcome::Skipped {
            reason: error.to_string(),
            needs_login: false,
        },
        PlatformError::Retry(_, _) | PlatformError::ResetUncertain(_) | PlatformError::System => {
            AccountOutcome::Failed {
                reason: error.to_string(),
                retryable: false,
                rate_limited: false,
                uncertain: true,
                needs_login: false,
            }
        }
        PlatformError::Message(text) => {
            let retryable = text.contains("未送达") || text.contains("网络");
            let uncertain = text.contains("未送达") || text.contains("超时");
            AccountOutcome::Failed {
                reason: text,
                retryable,
                rate_limited: false,
                uncertain,
                needs_login: false,
            }
        }
    }
}

/// 生成最终中文摘要与状态（不包含任何凭据或完整账号）。
pub(super) fn summarize_run(
    claimed: usize,
    already: usize,
    skipped: usize,
    failed: usize,
    extra_note: Option<&str>,
) -> (RunStatus, String) {
    let status = if failed == 0 {
        if claimed > 0 || already > 0 {
            RunStatus::Success
        } else if skipped > 0 {
            RunStatus::Skipped
        } else {
            RunStatus::Success
        }
    } else if claimed > 0 || already > 0 {
        RunStatus::Partial
    } else {
        RunStatus::Failed
    };
    let mut text = format!("新领 {claimed} · 已领 {already} · 跳过 {skipped} · 失败 {failed}");
    if let Some(note) = extra_note
        && !note.trim().is_empty()
    {
        text.push('（');
        text.push_str(note.trim());
        text.push('）');
    }
    (status, text)
}

pub(super) fn trigger_label(trigger: RunTrigger) -> &'static str {
    match trigger {
        RunTrigger::Scheduled => "定时",
        RunTrigger::CatchUp => "补执行",
        RunTrigger::Manual => "手动",
    }
}

/// 仅在新领成功、发生失败或需要人工介入时发托盘气泡；全部已领过保持静默。
pub(super) fn should_notify(claimed: usize, failed: usize, needs_attention: bool) -> bool {
    claimed > 0 || failed > 0 || needs_attention
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_classification_separates_retryable_and_terminal() {
        let rl = classify_daily_error(PlatformError::RateLimited);
        assert!(rl.is_retryable() && rl.is_rate_limited() && !rl.is_uncertain());

        let unavail = classify_daily_error(PlatformError::Unavailable);
        assert!(unavail.is_retryable() && !unavail.is_rate_limited());

        let login = classify_daily_error(PlatformError::NotLoggedIn);
        assert!(!login.is_retryable() && login.needs_login());

        let missing = classify_daily_error(PlatformError::NotInstalled);
        assert!(matches!(missing, AccountOutcome::Skipped { .. }));

        let desktop_running = classify_daily_error(PlatformError::Message(
            "MiniMax 桌面端运行中，已跳过".into(),
        ));
        assert!(!desktop_running.is_retryable());

        let undelivered = classify_daily_error(PlatformError::Message(
            "领取请求未送达，请稍后再试。".into(),
        ));
        assert!(undelivered.is_retryable() && undelivered.is_uncertain());
    }

    #[test]
    fn summary_and_notification_policy_avoid_noise() {
        assert_eq!(
            summarize_run(2, 1, 0, 0, None),
            (
                RunStatus::Success,
                "新领 2 · 已领 1 · 跳过 0 · 失败 0".into()
            )
        );
        assert_eq!(
            summarize_run(0, 0, 2, 0, Some("无可领项")),
            (
                RunStatus::Skipped,
                "新领 0 · 已领 0 · 跳过 2 · 失败 0（无可领项）".into()
            )
        );
        assert_eq!(
            summarize_run(1, 0, 0, 1, Some("请求受限")).0,
            RunStatus::Partial
        );
        assert_eq!(summarize_run(0, 0, 0, 2, None).0, RunStatus::Failed);
        assert!(!should_notify(0, 0, false), "全部已领时不打扰用户");
        assert!(should_notify(1, 0, false), "有新领成功时提醒");
        assert!(should_notify(0, 1, false), "发生失败时提醒");
        assert!(should_notify(0, 0, true), "需重新登录或超时验证时提醒");
    }
}
