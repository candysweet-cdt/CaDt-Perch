use super::*;
use crate::app::{PLATFORMS, types::StatusView};
use crate::core::{
    model::{Account, Edition},
    platform::Installation,
};

const CN: PlatformId = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
const INTL: PlatformId = PlatformId::new(PlatformKind::WorkBuddy, Edition::International);

fn fixture(keys: &[&str]) -> Workbench {
    let mut wb = Workbench::new(PLATFORMS);
    let s = wb.platforms.get_mut(&CN).unwrap();
    s.list_request = 1;
    s.accounts = keys
        .iter()
        .map(|&key| Account {
            id: key.into(),
            label: "同名".into(),
            detail: String::new(),
            current: key == "one",
            last_started_at: None,
            source: crate::core::model::AccountSource::Desktop,
            auth_platform: None,
        })
        .collect();
    s.selected = keys.last().map(|s| String::from(*s));
    wb
}

#[derive(Default)]
struct Fake {
    reads: Vec<String>,
    writes: Vec<String>,
}
impl Platform for Fake {
    fn id(&self) -> PlatformId {
        CN
    }
    fn refresh_checkin(&mut self, key: &str) -> Result<CheckinState, PlatformError> {
        self.reads.push(key.to_owned());
        match key {
            "already" => Ok(CheckinState::Claimed),
            "unknown" => Ok(CheckinState::Unknown),
            "inactive" => Ok(CheckinState::Unavailable),
            "expired" => Err(PlatformError::NotLoggedIn),
            "limit" => Err(PlatformError::RateLimited),
            _ => Ok(CheckinState::Available),
        }
    }
    fn claim_daily(&mut self, key: &str) -> Result<ClaimOutcome, PlatformError> {
        self.writes.push(key.to_owned());
        match key {
            "fail" => Err(PlatformError::Unavailable),
            "race" => Ok(ClaimOutcome::AlreadyClaimed),
            "limit_write" => Err(PlatformError::RateLimited),
            _ => Ok(ClaimOutcome::Claimed),
        }
    }
    fn refresh_credits(&mut self, key: &str) -> Result<CreditsState, PlatformError> {
        if key == "limit_balance" {
            Err(PlatformError::RateLimited)
        } else {
            Ok(CreditsState::Unknown)
        }
    }
    fn detect(&self) -> Result<Installation, PlatformError> {
        unreachable!()
    }
    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        unreachable!()
    }
    fn import_current(&mut self) -> Result<Account, PlatformError> {
        unreachable!()
    }
    fn switch(&mut self, _: &str) -> Result<(), PlatformError> {
        unreachable!()
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<(), PlatformError> {
        unreachable!()
    }
    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        unreachable!()
    }
    fn remove(&mut self, _: &str) -> Result<(), PlatformError> {
        unreachable!()
    }
}

fn run(wb: &mut Workbench) -> Fake {
    let mut fake = Fake::default();
    let mut next = wb.begin_claim_all(CN);
    while !next.is_empty() {
        assert_eq!(next.len(), 1);
        let cmd = &next[0];
        let result = execute(
            &mut fake,
            cmd.platform(),
            cmd.request(),
            cmd.account_id().unwrap(),
        );
        next = wb.apply(cmd.platform(), result);
    }
    assert!(wb.active_state().unwrap().global_busy.is_none());
    fake
}

#[test]
fn one_click_checks_each_unique_id_and_never_claims_unverified_or_switches() {
    let mut wb = fixture(&[
        "one", "already", "expired", "unknown", "inactive", "race", "fail", "one", "offline", "two",
    ]);
    let s = wb.platforms.get_mut(&CN).unwrap();
    s.statuses.insert(
        "offline".into(),
        StatusView {
            credits: CreditsState::NeedsLogin,
            ..Default::default()
        },
    );
    s.statuses.insert(
        "one".into(),
        StatusView {
            checkin: CheckinState::Claimed,
            ..Default::default()
        },
    );
    let fake = run(&mut wb);
    assert_eq!(
        fake.reads,
        [
            "one", "already", "expired", "unknown", "inactive", "race", "fail", "two"
        ]
    );
    assert_eq!(fake.writes, ["one", "race", "fail", "two"]);
    let s = wb.state(CN).unwrap();
    assert_eq!(s.selected.as_deref(), Some("two"));
    assert!(s.accounts[0].current);
    assert_eq!(s.statuses["expired"].credits, CreditsState::NeedsLogin);
    assert_eq!(s.statuses["fail"].checkin, CheckinState::Unknown);
    assert_eq!(s.statuses["one"].checkin, CheckinState::Claimed);
    assert_eq!(
        s.notice.as_ref().unwrap().text,
        "新领 2 · 已领 2 · 跳过 4 · 失败 1，请刷新核对"
    );
}

#[test]
fn stale_receipts_busy_controls_and_edition_change_never_redirect_a_batch() {
    let mut wb = fixture(&["one", "two"]);
    let first = wb.begin_claim_all(CN).remove(0);
    let ticket = first.request();
    assert!(wb.begin_claim_all(CN).is_empty());
    assert!(wb.refresh().is_empty());
    assert!(wb.claim_daily("two").is_empty());
    assert!(wb.remove_account("one").is_empty());
    assert!(wb.switch_account("one").is_empty());
    assert!(wb.import_current().is_empty());
    wb.select_platform(INTL);
    let receipt = |request, key: &str| JobResult::BatchClaimed {
        request,
        account_id: key.into(),
        result: Ok(ClaimOutcome::Claimed),
        credits: None,
    };
    assert!(wb.apply(INTL, receipt(ticket, "one")).is_empty());
    assert!(wb.apply(CN, receipt(ticket, "two")).is_empty());
    assert!(wb.apply(CN, receipt(ticket + 1, "one")).is_empty());
    let next = wb.apply(CN, receipt(ticket, "one"));
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].platform(), CN);
    assert_eq!(next[0].account_id(), Some("two"));
    assert!(wb.apply(CN, receipt(ticket, "one")).is_empty());
    wb.abort_command(&first);
    assert!(wb.claiming_all(CN));
    wb.abort_command(&next[0]);
    assert!(!wb.claiming_all(CN));
    assert!(
        wb.state(CN)
            .unwrap()
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("未启动")
    );
    assert!(wb.state(INTL).unwrap().statuses.is_empty());
    assert!(wb.apply(CN, receipt(ticket, "two")).is_empty());
}

#[test]
fn rate_limit_stops_even_after_a_confirmed_success() {
    for key in ["limit", "limit_write", "limit_balance"] {
        let mut wb = fixture(&[key, "never"]);
        let fake = run(&mut wb);
        assert_eq!(fake.reads, [key]);
        let s = wb.active_state().unwrap();
        assert!(s.notice.as_ref().unwrap().text.contains("受限已停止"));
        assert!(s.notice.as_ref().unwrap().text.contains("跳过 1"));
        assert_eq!(
            s.statuses[key].checkin == CheckinState::Claimed,
            key == "limit_balance"
        );
    }
}

#[test]
fn rejects_invalid_states_non_workbuddy_and_wrong_adapter() {
    let mut wb = fixture(&["one"]);
    let s = wb.platforms.get_mut(&CN).unwrap();
    s.accounts_error = Some("fixture".into());
    assert!(!wb.can_claim_all(CN));
    let id = PlatformId::new(PlatformKind::Qoder, Edition::China);
    wb.select_platform(id);
    assert!(wb.begin_claim_all(CN).is_empty());
    assert!(wb.begin_claim_all(id).is_empty());
    let mut fake = Fake::default();
    for wrong in [id, INTL] {
        let _ = execute(&mut fake, wrong, 1, "one");
    }
    assert!(fake.reads.is_empty() && fake.writes.is_empty());
}
