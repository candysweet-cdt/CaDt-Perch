//! Qoder 国际版活动提醒判定。纯函数与单个本地订阅对象，不读取账号、不触发通知或领取。

use crate::core::model::{Edition, PlatformId, PlatformKind};
use std::{
    num::NonZeroU64,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const INTERNATIONAL: PlatformId = PlatformId::new(PlatformKind::Qoder, Edition::International);
// 这是当前已核实套餐规则的生效时刻，不把 2026-11-19 前的历史规则混进来。
const CURRENT_POLICY_UNIX: u64 = 1_795_053_600; // 2026-11-19 10:00 新加坡（02:00 UTC）
const REVIEW_INTERVAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const DAY_SECONDS: i64 = 24 * 60 * 60;
const WINDOW_START_UTC_SECONDS: i64 = 2 * 60 * 60;

/// 只能由调用方在人工复核国际站官方公告后给出；没有复核记录时传 None。
#[derive(Clone, Copy)]
pub(crate) struct OfficialReview {
    pub(crate) checked_at: SystemTime,
    pub(crate) ends_at: Option<SystemTime>,
}

impl OfficialReview {
    fn current(self, now: SystemTime) -> bool {
        self.checked_at
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|checked| checked.as_secs() >= CURRENT_POLICY_UNIX)
            && now
                .duration_since(self.checked_at)
                .is_ok_and(|age| age < REVIEW_INTERVAL)
            && self.ends_at.is_none_or(|end| now < end)
    }
}

/// 本人从 Qoder 国际站确认并输入；不能把它当作平台回执。
#[derive(Clone, Copy)]
pub(crate) struct SelfReportedPlan {
    pub(crate) tier: PersonalTier,
    pub(crate) reported_at: SystemTime,
    /// 用户无法确认套餐有效期时为 None，不推提醒。
    pub(crate) valid_until: Option<SystemTime>,
}

#[derive(Clone, Copy)]
pub(crate) enum PersonalTier {
    ProTrial,
    Lite,
    Pro,
    ProPlus,
    Ultra,
    Free,
    Teams,
    Enterprise,
    Unknown,
}

impl SelfReportedPlan {
    fn fits(self, now: SystemTime) -> bool {
        matches!(
            self.tier,
            PersonalTier::ProTrial
                | PersonalTier::Lite
                | PersonalTier::Pro
                | PersonalTier::ProPlus
                | PersonalTier::Ultra
        ) && self.valid_until.is_some_and(|end| now < end)
            && now
                .duration_since(self.reported_at)
                .is_ok_and(|age| age < REVIEW_INTERVAL)
    }
}

/// 不能将平台账号 ID、邮箱、Cookie、路径作为本地订阅标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    profile: NonZeroU64,
    day: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reminder {
    /// 无推送，只保留静态查看指引。
    GuideOnly,
    /// 只提示「可去官网核对本轮活动」，不是「可领」或「未领」状态。
    VerifyInClient(Window),
}

/// 单个本地用户，必须由用户显式开启；不被 Qoder 客户端账户探测自动创建。
pub(crate) struct ReminderPreference {
    profile: NonZeroU64,
    plan: SelfReportedPlan,
    dismissed_through_day: Option<i64>,
}

impl ReminderPreference {
    pub(crate) fn opt_in(profile: NonZeroU64, plan: SelfReportedPlan) -> Self {
        Self {
            profile,
            plan,
            dismissed_through_day: None,
        }
    }

    /// 用户点「本轮不再提醒」。旧窗口的异步事件不能撤销新窗口已有的屏蔽。
    pub(crate) fn dismiss(&mut self, window: Window) {
        if self.profile == window.profile
            && self
                .dismissed_through_day
                .is_none_or(|day| window.day > day)
        {
            self.dismissed_through_day = Some(window.day);
        }
    }
}

/// 必须把 UI 当前本地选择传入；无选择、跨区、跨平台、换号或缺资料时停止提醒。
pub(crate) fn evaluate(
    platform: PlatformId,
    selected_profile: Option<NonZeroU64>,
    rules: Option<OfficialReview>,
    preference: Option<&ReminderPreference>,
    now: SystemTime,
) -> Reminder {
    let Some(pref) = preference else {
        return Reminder::GuideOnly;
    };
    if platform != INTERNATIONAL
        || selected_profile != Some(pref.profile)
        || !rules.is_some_and(|review| review.current(now))
        || !pref.plan.fits(now)
    {
        return Reminder::GuideOnly;
    }
    let Some(day) = window_day(now) else {
        return Reminder::GuideOnly;
    };
    if pref.dismissed_through_day.is_some_and(|muted| day <= muted) {
        return Reminder::GuideOnly;
    }
    Reminder::VerifyInClient(Window {
        profile: pref.profile,
        day,
    })
}

fn window_day(now: SystemTime) -> Option<i64> {
    let seconds = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    Some(
        seconds
            .checked_sub(WINDOW_START_UTC_SECONDS)?
            .div_euclid(DAY_SECONDS),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESET_UNIX: u64 = 1_797_386_400; // 2026-12-16 10:00 新加坡 / 02:00 UTC

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn focus() -> NonZeroU64 {
        NonZeroU64::new(11).unwrap()
    }

    fn rules() -> OfficialReview {
        OfficialReview {
            checked_at: at(RESET_UNIX - 3600),
            ends_at: None,
        }
    }

    fn plan(tier: PersonalTier) -> SelfReportedPlan {
        SelfReportedPlan {
            tier,
            reported_at: at(RESET_UNIX - 3600),
            valid_until: Some(at(RESET_UNIX) + REVIEW_INTERVAL * 2),
        }
    }

    fn current(pref: &ReminderPreference, now: SystemTime) -> Reminder {
        evaluate(INTERNATIONAL, Some(focus()), Some(rules()), Some(pref), now)
    }

    fn window(candidate: Reminder) -> Window {
        match candidate {
            Reminder::VerifyInClient(win) => win,
            Reminder::GuideOnly => panic!("expected an invitation to verify"),
        }
    }

    #[test]
    fn resets_at_ten_singapore_time_not_at_machine_midnight() {
        let pref = ReminderPreference::opt_in(focus(), plan(PersonalTier::ProTrial));
        let before = window(current(&pref, at(RESET_UNIX - 1)));
        let at_reset = window(current(&pref, at(RESET_UNIX)));
        assert_eq!(before.day + 1, at_reset.day);
        assert_eq!(at_reset, window(current(&pref, at(RESET_UNIX + 1))));
        let local_midnight = at(RESET_UNIX + 14 * 3600);
        assert_eq!(at_reset, window(current(&pref, local_midnight)));
    }

    #[test]
    fn international_only_one_selected_profile_and_explicit_opt_in() {
        let pref = ReminderPreference::opt_in(focus(), plan(PersonalTier::Lite));
        let now = at(RESET_UNIX);
        let china = PlatformId::new(PlatformKind::Qoder, Edition::China);
        let other = PlatformId::new(PlatformKind::WorkBuddy, Edition::International);
        for (platform, selected, opt_in) in [
            (china, Some(focus()), Some(&pref)),
            (other, Some(focus()), Some(&pref)),
            (INTERNATIONAL, None, Some(&pref)),
            (INTERNATIONAL, NonZeroU64::new(22), Some(&pref)),
            (INTERNATIONAL, Some(focus()), None),
        ] {
            assert_eq!(
                evaluate(platform, selected, Some(rules()), opt_in, now),
                Reminder::GuideOnly
            );
        }
    }

    #[test]
    fn only_matching_current_individual_plan_can_prompt_verification() {
        for tier in [
            PersonalTier::ProTrial,
            PersonalTier::Lite,
            PersonalTier::Pro,
            PersonalTier::ProPlus,
            PersonalTier::Ultra,
        ] {
            let pref = ReminderPreference::opt_in(focus(), plan(tier));
            assert!(matches!(
                current(&pref, at(RESET_UNIX)),
                Reminder::VerifyInClient(_)
            ));
        }
        for tier in [
            PersonalTier::Free,
            PersonalTier::Teams,
            PersonalTier::Enterprise,
            PersonalTier::Unknown,
        ] {
            let pref = ReminderPreference::opt_in(focus(), plan(tier));
            assert_eq!(current(&pref, at(RESET_UNIX)), Reminder::GuideOnly);
        }
        for until in [None, Some(at(RESET_UNIX)), Some(at(RESET_UNIX - 1))] {
            let pref = ReminderPreference::opt_in(
                focus(),
                SelfReportedPlan {
                    valid_until: until,
                    ..plan(PersonalTier::Pro)
                },
            );
            assert_eq!(current(&pref, at(RESET_UNIX)), Reminder::GuideOnly);
        }
        for reported_at in [at(RESET_UNIX) - REVIEW_INTERVAL, at(RESET_UNIX + 1)] {
            let pref = ReminderPreference::opt_in(
                focus(),
                SelfReportedPlan {
                    reported_at,
                    ..plan(PersonalTier::Pro)
                },
            );
            assert_eq!(current(&pref, at(RESET_UNIX)), Reminder::GuideOnly);
        }
    }

    #[test]
    fn absent_stale_future_or_ended_rule_is_silent() {
        let pref = ReminderPreference::opt_in(focus(), plan(PersonalTier::Pro));
        let now = at(RESET_UNIX);
        for snapshot in [
            None,
            Some(OfficialReview {
                checked_at: now - REVIEW_INTERVAL,
                ends_at: None,
            }),
            Some(OfficialReview {
                checked_at: at(CURRENT_POLICY_UNIX - 1),
                ends_at: None,
            }),
            Some(OfficialReview {
                checked_at: at(RESET_UNIX + 1),
                ends_at: None,
            }),
            Some(OfficialReview {
                ends_at: Some(now),
                ..rules()
            }),
        ] {
            assert_eq!(
                evaluate(INTERNATIONAL, Some(focus()), snapshot, Some(&pref), now),
                Reminder::GuideOnly
            );
        }
    }

    #[test]
    fn dismissal_is_per_profile_and_expiring_without_fabricating_a_claim() {
        let mut pref = ReminderPreference::opt_in(focus(), plan(PersonalTier::ProPlus));
        let other_profile = NonZeroU64::new(22).unwrap();
        let mut other = ReminderPreference::opt_in(other_profile, plan(PersonalTier::ProTrial));
        let yesterday = at(RESET_UNIX - 1);
        let today = at(RESET_UNIX);
        let old_key = window(current(&pref, yesterday));
        pref.dismiss(old_key);
        assert_eq!(current(&pref, yesterday), Reminder::GuideOnly);
        let key = window(current(&pref, today));
        let now_review = OfficialReview {
            checked_at: today,
            ..rules()
        };
        // 刷新规则时间不换本轮键；换本地用户后旧卡不能屏蔽新用户。
        assert_eq!(
            window(evaluate(
                INTERNATIONAL,
                Some(focus()),
                Some(now_review),
                Some(&pref),
                today
            )),
            key
        );
        other.dismiss(key);
        assert!(matches!(
            evaluate(
                INTERNATIONAL,
                Some(other_profile),
                Some(now_review),
                Some(&other),
                today
            ),
            Reminder::VerifyInClient(_)
        ));
        pref.dismiss(key);
        pref.dismiss(old_key);
        assert_eq!(current(&pref, today), Reminder::GuideOnly);
    }

    #[test]
    fn clock_before_epoch_cannot_offer_a_window() {
        let before_epoch = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(window_day(before_epoch), None);
        let pref = ReminderPreference::opt_in(focus(), plan(PersonalTier::Ultra));
        assert_eq!(current(&pref, before_epoch), Reminder::GuideOnly);
    }
}
