use super::*;
use crate::app::{PLATFORMS, types::StatusView};
use crate::core::{
    model::{Account, Edition},
    platform::Installation,
};

const CN: PlatformId = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);
const INTL: PlatformId = PlatformId::new(PlatformKind::WorkBuddy, Edition::International);

fn fixture(keys: &[&str]) -> Workbench {
    fixture_at(CN, keys)
}

/// 账号列表已就绪的平台；`wb.active()` 仍是首个平台，需要时再切换。
fn fixture_at(id: PlatformId, keys: &[&str]) -> Workbench {
    let mut wb = Workbench::new(PLATFORMS);
    let s = wb.platforms.get_mut(&id).unwrap();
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
    /// 冒充的平台；None 表示 WorkBuddy 国内版。
    id: Option<PlatformId>,
    reads: Vec<String>,
    writes: Vec<String>,
}
impl Platform for Fake {
    fn id(&self) -> PlatformId {
        self.id.unwrap_or(CN)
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
fn frozen_accounts_are_skipped_in_batch_claim_but_counted() {
    let mut wb = fixture(&["one", "two"]);
    wb.set_frozen_account(CN, "one", true);
    let fake = run(&mut wb);
    assert_eq!(fake.reads, ["two"], "冻结账号不参与一键领取");
    assert_eq!(fake.writes, ["two"]);
    let s = wb.state(CN).unwrap();
    assert!(s.notice.as_ref().unwrap().text.contains("跳过 1"));
    // 单账号手动领取不受冻结限制。
    let single = wb.claim_daily("one");
    assert!(matches!(single.as_slice(), [Command::Claim { .. }]));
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
fn rejects_invalid_states_unsupported_platforms_and_wrong_adapter() {
    let mut wb = fixture(&["one"]);
    let s = wb.platforms.get_mut(&CN).unwrap();
    s.accounts_error = Some("fixture".into());
    assert!(!wb.can_claim_all(CN));

    // 尚未提供一键领取的平台，账号列表就绪也不能发起。
    let antigravity = PlatformId::new(PlatformKind::Antigravity, Edition::International);
    let mut ready = fixture_at(antigravity, &["one"]);
    ready.select_platform(antigravity);
    assert!(!ready.can_claim_all(antigravity));
    assert!(ready.begin_claim_all(antigravity).is_empty());

    // 适配器属于别的平台时不读也不写。
    let qoder = PlatformId::new(PlatformKind::Qoder, Edition::China);
    let mut fake = Fake::default();
    for wrong in [qoder, INTL] {
        let _ = execute(&mut fake, wrong, 1, "one");
    }
    assert!(fake.reads.is_empty() && fake.writes.is_empty());

    // ZCode 有一键领取入口，但由应用层改走验证码流程，不走这条通用路径。
    let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
    let mut zfake = Fake {
        id: Some(zcode),
        ..Default::default()
    };
    let _ = execute(&mut zfake, zcode, 1, "one");
    assert!(zfake.reads.is_empty() && zfake.writes.is_empty());
}

#[test]
fn qoder_batches_claim_each_account_through_the_verified_path() {
    let id = PlatformId::new(PlatformKind::Qoder, Edition::China);
    let mut wb = fixture_at(id, &["one", "already", "two", "one"]);
    wb.select_platform(id);
    assert!(wb.can_claim_all(id));
    assert!(Workbench::supports_claim_all(id));

    let mut fake = Fake {
        id: Some(id),
        ..Default::default()
    };
    let mut next = wb.begin_claim_all(id);
    while !next.is_empty() {
        assert_eq!(next.len(), 1);
        let cmd = &next[0];
        assert_eq!(cmd.platform(), id);
        let result = execute(&mut fake, id, cmd.request(), cmd.account_id().unwrap());
        next = wb.apply(id, result);
    }
    // 相同账号只提交一次；列表显示已领的仍先在线核实。
    assert_eq!(fake.reads, ["one", "already", "two"]);
    assert_eq!(fake.writes, ["one", "two"]);
    let s = wb.state(id).unwrap();
    assert!(s.global_busy.is_none());
    assert_eq!(
        s.notice.as_ref().unwrap().text,
        "新领 2 · 已领 1 · 跳过 0 · 失败 0"
    );
    // 国际版区服是另一批，不跟着混进来。
    let intl = wb
        .state(PlatformId::new(PlatformKind::Qoder, Edition::International))
        .unwrap();
    assert!(intl.statuses.is_empty() && intl.global_busy.is_none());
}

#[test]
fn minimax_batches_only_desktop_accounts_through_the_verified_path() {
    let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
    let mut wb = fixture_at(id, &["desk-a", "cli-a", "desk-b", "desk-a"]);
    for row in &mut wb.platforms.get_mut(&id).unwrap().accounts {
        if row.id == "cli-a" {
            row.source = crate::core::model::AccountSource::CliProfile;
        }
    }
    wb.select_platform(id);
    assert!(wb.can_claim_all(id));
    assert!(Workbench::supports_claim_all(id));
    // 国际版没有签到，不提供一键领取入口。
    assert!(!Workbench::supports_claim_all(PlatformId::new(
        PlatformKind::MiniMax,
        Edition::International
    )));

    let mut fake = Fake {
        id: Some(id),
        ..Default::default()
    };
    let mut next = wb.begin_claim_all(id);
    while !next.is_empty() {
        assert_eq!(next.len(), 1);
        let cmd = &next[0];
        assert_eq!(cmd.platform(), id);
        let result = execute(&mut fake, id, cmd.request(), cmd.account_id().unwrap());
        next = wb.apply(id, result);
    }
    // CLI 配置只是外部目录引用，不核实也不领取；相同桌面账号只提交一次。
    assert_eq!(fake.reads, ["desk-a", "desk-b"]);
    assert_eq!(fake.writes, ["desk-a", "desk-b"]);
    let s = wb.state(id).unwrap();
    assert!(s.global_busy.is_none());
    assert_eq!(
        s.notice.as_ref().unwrap().text,
        "新领 2 · 已领 0 · 跳过 0 · 失败 0"
    );
}
