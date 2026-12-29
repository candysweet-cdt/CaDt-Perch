use super::*;
use crate::app::types::{InstallView, JobResult};
use crate::core::model::{Account, CheckinState, ClaimOutcome, Credits, CreditsState};
use crate::core::platform::{Installation, PlatformError};
use std::time::SystemTime;

fn cn() -> PlatformId {
    PlatformId::new(PlatformKind::WorkBuddy, Edition::China)
}

fn intl() -> PlatformId {
    PlatformId::new(PlatformKind::WorkBuddy, Edition::International)
}

fn workbench() -> Workbench {
    Workbench::new([cn(), intl()])
}

fn account(id: &str, label: &str, current: bool) -> Account {
    Account {
        id: id.into(),
        label: label.into(),
        detail: String::new(),
        current,
        last_started_at: None,
        source: crate::core::model::AccountSource::Desktop,
        auth_platform: None,
    }
}

fn installation(running: bool) -> Installation {
    Installation {
        version: "5.13.1".into(),
        running,
    }
}

/// 发起刷新并喂入成功结果，返回刷新后的后续命令（通常是每个账号的 Status）。
fn load(wb: &mut Workbench, accounts: Vec<Account>) -> Vec<Command> {
    let refresh = wb.refresh();
    assert_eq!(refresh.len(), 1);
    let request = refresh[0].request();
    wb.apply(
        cn(),
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(accounts),
        },
    )
}

fn status_request(commands: &[Command], account_id: &str) -> u64 {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Status {
                account_id: id,
                request,
                ..
            } if id == account_id => Some(*request),
            _ => None,
        })
        .expect("应包含该账号的状态查询命令")
}

#[test]
fn codex_last_profile_preselection_never_launches_or_probes_until_manual_and_debounces() {
    let id = PlatformId::new(PlatformKind::Codex, Edition::International);
    let mut wb = Workbench::new([id]);
    let mut last = account("b", "B", false);
    last.source = crate::core::model::AccountSource::CliProfile;
    last.last_started_at = Some(SystemTime::now());
    let mut first = account("a", "A", false);
    first.source = crate::core::model::AccountSource::CliProfile;
    let list = vec![first, last];
    let req = wb.refresh()[0].request();
    assert!(
        wb.apply(
            id,
            JobResult::Refreshed {
                request: req,
                installation: Ok(installation(false)),
                accounts: Ok(list.clone())
            }
        )
        .is_empty()
    );
    assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("b"));
    assert!(wb.codex_usage("a").is_empty());
    let cmds = wb.codex_usage("b");
    let req = status_request(&cmds, "b");
    assert_eq!(cmds.len(), 1);
    assert!(wb.codex_usage("b").is_empty());
    assert!(wb.select_account(Some("a")));
    assert!(wb.codex_usage("a").is_empty());
    assert!(
        wb.apply(
            id,
            JobResult::Status {
                request: req,
                account_id: "b".into(),
                credits: Ok(CreditsState::NeedsLogin),
                checkin: Ok(CheckinState::Unavailable),
                offers: Ok(Vec::new()),
            }
        )
        .is_empty()
    );
    assert!(!wb.active_state().unwrap().statuses.contains_key("a"));
    assert!(wb.codex_usage("a").is_empty());
    let req = wb.refresh()[0].request();
    assert!(
        wb.apply(
            id,
            JobResult::Refreshed {
                request: req,
                installation: Ok(installation(false)),
                accounts: Ok(list)
            }
        )
        .is_empty()
    );
    assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("a"));
}

#[test]
fn opening_official_codex_profile_invalidates_its_inflight_read() {
    let id = PlatformId::new(PlatformKind::Codex, Edition::International);
    let mut wb = Workbench::new([id]);
    let request = wb.refresh()[0].request();
    let mut profile = account("a", "A", false);
    profile.source = crate::core::model::AccountSource::CliProfile;
    wb.apply(
        id,
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![profile]),
        },
    );
    let request = status_request(&wb.codex_usage("a"), "a");
    assert_eq!(wb.switch_account("a").len(), 1);
    wb.apply(
        id,
        JobResult::Status {
            request,
            account_id: "a".into(),
            credits: Ok(CreditsState::NeedsLogin),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    assert!(!wb.active_state().unwrap().statuses.contains_key("a"));
}

#[test]
fn refresh_loads_list_then_starts_status_for_each_account() {
    let mut wb = workbench();
    let first = wb.refresh();
    assert_eq!(
        first,
        vec![Command::Refresh {
            platform: cn(),
            request: 1
        }]
    );
    assert!(wb.active_state().unwrap().accounts_loading);

    let followups = wb.apply(
        cn(),
        JobResult::Refreshed {
            request: 1,
            installation: Ok(installation(true)),
            accounts: Ok(vec![account("a1", "甲", true), account("a2", "乙", false)]),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.accounts.len(), 2);
    assert_eq!(state.selected.as_deref(), Some("a1"));
    assert_eq!(state.install, InstallView::Present(installation(true)));
    assert!(!state.accounts_loading);
    assert!(state.accounts_error.is_none());
    assert_eq!(followups.len(), 2);
    let first_status = status_request(&followups, "a1");
    let second_status = status_request(&followups, "a2");
    assert_ne!(first_status, second_status);
    assert!(state.statuses["a1"].loading && state.statuses["a2"].loading);

    let ready = CreditsState::Ready(Credits {
        total: 12.5,
        unlimited: false,
        updated_at: SystemTime::UNIX_EPOCH,
    });
    wb.apply(
        cn(),
        JobResult::Status {
            request: first_status,
            account_id: "a1".into(),
            credits: Ok(ready.clone()),
            checkin: Ok(CheckinState::Claimed),
            offers: Ok(Vec::new()),
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert_eq!(status.credits, ready);
    assert_eq!(status.checkin, CheckinState::Claimed);
    assert!(!status.loading);
}

#[test]
fn transient_credit_failure_keeps_last_reading_and_records_reason() {
    let mut wb = workbench();
    let followups = load(&mut wb, vec![account("a1", "甲", true)]);
    let request = status_request(&followups, "a1");
    let ready = CreditsState::Ready(Credits {
        total: 12.5,
        unlimited: false,
        updated_at: SystemTime::UNIX_EPOCH,
    });
    wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a1".into(),
            credits: Ok(ready.clone()),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    // 一次瞬时失败不能把上一次可用的积分读数擦成「暂不可用」，只记下原因。
    let again = wb.auto_refresh_status(cn(), "a1");
    let request = status_request(&again, "a1");
    wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a1".into(),
            credits: Ok(CreditsState::Unavailable("额度接口暂时不可用".into())),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert_eq!(status.credits, ready);
    assert_eq!(status.credits_error.as_deref(), Some("额度接口暂时不可用"));

    // 成功查询后清空失败原因。
    let again = wb.auto_refresh_status(cn(), "a1");
    let request = status_request(&again, "a1");
    wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a1".into(),
            credits: Ok(ready.clone()),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert_eq!(status.credits, ready);
    assert!(status.credits_error.is_none());

    // 明确的「需重新登录」照常覆盖旧读数并清掉失败原因。
    let again = wb.auto_refresh_status(cn(), "a1");
    let request = status_request(&again, "a1");
    wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a1".into(),
            credits: Ok(CreditsState::NeedsLogin),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert_eq!(status.credits, CreditsState::NeedsLogin);
    assert!(status.credits_error.is_none());
}

#[test]
fn first_credit_failure_without_reading_stays_unavailable_with_reason() {
    let mut wb = workbench();
    let followups = load(&mut wb, vec![account("a1", "甲", true)]);
    let request = status_request(&followups, "a1");
    wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a1".into(),
            credits: Err(PlatformError::RateLimited),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert!(matches!(status.credits, CreditsState::Unavailable(_)));
    assert_eq!(
        status.credits_error.as_deref(),
        Some("请求受限，请稍后再试。")
    );
}

#[test]
fn in_flight_status_is_not_duplicated_but_replace_status_restarts_it() {
    let mut wb = workbench();
    let first = status_request(&load(&mut wb, vec![account("a1", "甲", true)]), "a1");
    assert!(
        wb.auto_refresh_status(cn(), "a1").is_empty(),
        "同一账号已有在途查询时不再重复发"
    );
    assert_eq!(wb.active_state().unwrap().status_requests.len(), 1);

    // 网络出口改变等必须立即生效的刷新会重新发起，旧回执因请求号不匹配被丢弃。
    let replaced = wb.replace_status(cn(), "a1");
    let second = status_request(&replaced, "a1");
    assert_ne!(first, second);
    wb.apply(
        cn(),
        JobResult::Status {
            request: first,
            account_id: "a1".into(),
            credits: Ok(CreditsState::NeedsLogin),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    let state = wb.active_state().unwrap();
    assert!(state.statuses["a1"].loading, "旧回执不得结束新查询的加载态");
    assert_eq!(state.statuses["a1"].credits, CreditsState::Unknown);
    wb.apply(
        cn(),
        JobResult::Status {
            request: second,
            account_id: "a1".into(),
            credits: Ok(CreditsState::NeedsLogin),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );
    assert!(!wb.active_state().unwrap().statuses["a1"].loading);
    // 查询结束后可以再次发起。
    assert_eq!(wb.auto_refresh_status(cn(), "a1").len(), 1);
}

#[test]
fn stale_refresh_and_status_results_are_ignored() {
    let mut wb = workbench();
    let first = wb.refresh();
    let second = wb.refresh();
    assert_ne!(first[0].request(), second[0].request());

    // 旧刷新结果作废，且不能清掉新请求的加载标志
    let stale_followups = wb.apply(
        cn(),
        JobResult::Refreshed {
            request: first[0].request(),
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("old", "旧", false)]),
        },
    );
    assert!(stale_followups.is_empty());
    let state = wb.active_state().unwrap();
    assert!(state.accounts.is_empty());
    assert!(state.accounts_loading);

    let followups = wb.apply(
        cn(),
        JobResult::Refreshed {
            request: second[0].request(),
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("a1", "甲", true)]),
        },
    );
    let old_status = status_request(&followups, "a1");
    wb.apply(
        cn(),
        JobResult::Status {
            request: old_status,
            account_id: "a1".into(),
            credits: Ok(CreditsState::NeedsLogin),
            checkin: Ok(CheckinState::Unavailable),
            offers: Ok(Vec::new()),
        },
    );

    // 再次刷新后，旧的状态结果不得覆盖新请求
    let again = load(&mut wb, vec![account("a1", "甲", true)]);
    let new_status = status_request(&again, "a1");
    assert_ne!(new_status, old_status);
    wb.apply(
        cn(),
        JobResult::Status {
            request: old_status,
            account_id: "a1".into(),
            credits: Ok(CreditsState::Unknown),
            checkin: Ok(CheckinState::Available),
            offers: Ok(Vec::new()),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.statuses["a1"].credits, CreditsState::NeedsLogin);
    assert!(state.statuses["a1"].loading);
}

#[test]
fn duplicate_switch_click_is_ignored_and_success_updates_state() {
    let mut wb = workbench();
    load(
        &mut wb,
        vec![account("a1", "甲", true), account("a2", "乙", false)],
    );

    let commands = wb.switch_account("a2");
    assert!(
        matches!(commands.as_slice(), [Command::Switch { account_id, .. }] if account_id == "a2")
    );
    let request = commands[0].request();
    // 忙碌期间重复点击不接受
    assert!(wb.switch_account("a2").is_empty());
    assert!(wb.claim_daily("a2").is_empty());
    assert_eq!(
        wb.active_state().unwrap().busy.get("a2"),
        Some(&BusyKind::Switching)
    );

    wb.apply(
        cn(),
        JobResult::Switched {
            request,
            account_id: "a2".into(),
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    assert!(state.busy.is_empty());
    assert!(
        state
            .accounts
            .iter()
            .all(|account| account.current == (account.id == "a2"))
    );
    assert_eq!(state.selected.as_deref(), Some("a2"));
    assert_eq!(state.install, InstallView::Present(installation(true)));
    let notice = state.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Success);
    assert!(notice.text.contains("乙"));

    // 迟到的旧结果不改变状态
    wb.apply(
        cn(),
        JobResult::Switched {
            request,
            account_id: "a2".into(),
            result: Err(PlatformError::System),
        },
    );
    assert_eq!(
        wb.active_state().unwrap().notice.clone().unwrap().kind,
        NoticeKind::Success
    );
}

#[test]
fn switch_failure_shows_notice_and_requests_readonly_refresh() {
    let mut wb = workbench();
    load(
        &mut wb,
        vec![account("a1", "甲", true), account("a2", "乙", false)],
    );
    let commands = wb.switch_account("a2");
    let request = commands[0].request();
    let followups = wb.apply(
        cn(),
        JobResult::Switched {
            request,
            account_id: "a2".into(),
            result: Err(PlatformError::Message(
                "客户端以管理员身份运行，请用相同权限打开栖木后再切换账号。".into(),
            )),
        },
    );
    let state = wb.active_state().unwrap();
    assert!(state.busy.is_empty());
    let notice = state.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Danger);
    assert!(notice.text.contains("切换账号未完成"));
    assert!(notice.text.contains("管理员"));
    // 未改变当前登录标记，改为只读刷新列表
    assert!(state.accounts[0].current);
    assert!(!state.accounts[1].current);
    assert_eq!(followups.len(), 1);
    assert!(matches!(followups[0], Command::Refresh { .. }));
    assert!(state.accounts_loading);
}

#[test]
fn claim_success_marks_claimed_and_refreshes_status() {
    let mut wb = workbench();
    load(&mut wb, vec![account("a1", "甲", true)]);

    let commands = wb.claim_daily("a1");
    let request = commands[0].request();
    let followups = wb.apply(
        cn(),
        JobResult::Claimed {
            request,
            account_id: "a1".into(),
            result: Ok(ClaimOutcome::Claimed),
        },
    );
    {
        let state = wb.active_state().unwrap();
        assert!(state.busy.is_empty());
        assert_eq!(state.statuses["a1"].checkin, CheckinState::Claimed);
        let notice = state.notice.clone().unwrap();
        assert_eq!(notice.kind, NoticeKind::Success);
        assert!(notice.text.contains("已领取"));
    }
    assert!(matches!(
        followups.as_slice(),
        [Command::Status { account_id, .. }] if account_id == "a1"
    ));

    // 重复领取按已提示处理
    let again = wb.claim_daily("a1");
    let request = again[0].request();
    let followups = wb.apply(
        cn(),
        JobResult::Claimed {
            request,
            account_id: "a1".into(),
            result: Ok(ClaimOutcome::AlreadyClaimed),
        },
    );
    let notice = wb.active_state().unwrap().notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Info);
    assert!(!followups.is_empty());

    // 失败不自动重试，也不触发状态刷新
    let failed = wb.claim_daily("a1");
    let request = failed[0].request();
    let followups = wb.apply(
        cn(),
        JobResult::Claimed {
            request,
            account_id: "a1".into(),
            result: Err(PlatformError::Unavailable),
        },
    );
    let state = wb.active_state().unwrap();
    assert!(state.busy.is_empty());
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Danger);
    assert!(followups.is_empty());
}

#[test]
fn removing_selected_account_moves_selection_to_neighbor() {
    let mut wb = workbench();
    load(
        &mut wb,
        vec![
            account("a1", "甲", true),
            account("a2", "乙", false),
            account("a3", "丙", false),
        ],
    );
    assert!(wb.select_account(Some("a2")));
    assert!(!wb.select_account(Some("missing")));
    assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("a2"));

    let commands = wb.remove_account("a2");
    let request = commands[0].request();
    wb.apply(
        cn(),
        JobResult::Removed {
            request,
            account_id: "a2".into(),
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    let ids: Vec<&str> = state
        .accounts
        .iter()
        .map(|account| account.id.as_str())
        .collect();
    assert_eq!(ids, vec!["a1", "a3"]);
    // 原位置现在是 a3
    assert_eq!(state.selected.as_deref(), Some("a3"));
    assert!(!state.statuses.contains_key("a2"));
    assert!(state.busy.is_empty());
    let notice = state.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Success);
    assert!(notice.text.contains("乙"));

    // 删除最后一个选中项（a3 已在选中状态）时回退到前一个
    let commands = wb.remove_account("a3");
    wb.apply(
        cn(),
        JobResult::Removed {
            request: commands[0].request(),
            account_id: "a3".into(),
            result: Ok(()),
        },
    );
    assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("a1"));

    // 删除唯一账号后没有选择
    let commands = wb.remove_account("a1");
    wb.apply(
        cn(),
        JobResult::Removed {
            request: commands[0].request(),
            account_id: "a1".into(),
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    assert!(state.accounts.is_empty());
    assert_eq!(state.selected, None);
}

#[test]
fn rename_validates_label_and_updates_only_on_success() {
    let mut wb = workbench();
    load(&mut wb, vec![account("a1", "甲", true)]);

    // 空别名与超长别名在本地拦截，不发命令
    assert!(wb.rename_account("a1", "   ").is_empty());
    let notice = wb.active_state().unwrap().notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Warning);
    assert!(notice.text.contains("1–80"));
    assert!(wb.rename_account("a1", &"长".repeat(81)).is_empty());

    let commands = wb.rename_account("a1", "  新名  ");
    let Command::Rename { request, label, .. } = &commands[0] else {
        panic!("应为重命名命令");
    };
    assert_eq!(label, "新名");
    let request = *request;
    assert_eq!(
        wb.active_state().unwrap().busy.get("a1"),
        Some(&BusyKind::Renaming)
    );
    assert!(wb.rename_account("a1", "另一个").is_empty());

    wb.apply(
        cn(),
        JobResult::Renamed {
            request,
            account_id: "a1".into(),
            label: "新名".into(),
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.accounts[0].label, "新名");
    assert!(state.busy.is_empty());
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Success);

    // 失败时保留旧别名并提示原因
    let commands = wb.rename_account("a1", "不会生效");
    let request = commands[0].request();
    wb.apply(
        cn(),
        JobResult::Renamed {
            request,
            account_id: "a1".into(),
            label: "不会生效".into(),
            result: Err(PlatformError::System),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.accounts[0].label, "新名");
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Danger);
}

#[test]
fn import_and_add_account_are_global_operations() {
    let mut wb = workbench();
    load(&mut wb, vec![account("a1", "甲", true)]);

    let commands = wb.import_current();
    assert!(matches!(
        commands.as_slice(),
        [Command::ImportCurrent { .. }]
    ));
    let request = commands[0].request();
    // 全局忙碌期间不接受重复导入或其他写操作
    assert!(wb.import_current().is_empty());
    assert!(wb.switch_account("a1").is_empty());
    assert_eq!(
        wb.active_state().unwrap().global_busy,
        Some(GlobalBusy::Importing)
    );

    // 请求号不匹配的结果被忽略
    wb.apply(
        cn(),
        JobResult::Imported {
            request: request + 99,
            result: Ok(account("a2", "乙", true)),
        },
    );
    assert_eq!(wb.active_state().unwrap().accounts.len(), 1);

    let followups = wb.apply(
        cn(),
        JobResult::Imported {
            request,
            result: Ok(account("a2", "乙", true)),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.global_busy, None);
    assert_eq!(state.accounts.len(), 2);
    assert!(!state.accounts[0].current && state.accounts[1].current);
    assert_eq!(state.selected.as_deref(), Some("a2"));
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Success);
    assert!(matches!(
        followups.as_slice(),
        [Command::Status { account_id, .. }] if account_id == "a2"
    ));

    // 添加账号：有账号级写操作进行中时拒绝
    let switching = wb.switch_account("a1");
    assert!(!switching.is_empty());
    assert!(wb.add_account().is_empty());
    wb.apply(
        cn(),
        JobResult::Switched {
            request: switching[0].request(),
            account_id: "a1".into(),
            result: Ok(()),
        },
    );

    let commands = wb.add_account();
    let request = commands[0].request();
    assert_eq!(
        wb.active_state().unwrap().global_busy,
        Some(GlobalBusy::Adding)
    );
    wb.apply(
        cn(),
        JobResult::Added {
            request,
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.global_busy, None);
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Info);

    let commands = wb.import_current();
    wb.apply(
        cn(),
        JobResult::Imported {
            request: commands[0].request(),
            result: Err(PlatformError::NotLoggedIn),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.global_busy, None);
    let notice = state.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Danger);
    assert!(notice.text.contains("导入当前账号未完成"));
}

#[test]
fn selecting_platform_loads_lazily_and_keeps_state_separate() {
    let mut wb = workbench();
    load(&mut wb, vec![account("a1", "甲", true)]);

    let commands = wb.select_platform(intl());
    assert_eq!(wb.active(), intl());
    assert!(
        matches!(commands.as_slice(), [Command::Refresh { platform, .. }] if *platform == intl())
    );
    assert!(wb.state(intl()).unwrap().accounts_loading);
    // 再次选择同一个已加载中的平台不再重复请求
    assert!(wb.select_platform(intl()).is_empty());
    // 国内版的状态不受影响
    assert_eq!(wb.state(cn()).unwrap().accounts.len(), 1);
    assert!(!wb.state(cn()).unwrap().accounts_loading);
    // 不存在的平台被忽略
    assert!(
        !wb.select_platform(PlatformId::new(PlatformKind::Qoder, Edition::China))
            .into_iter()
            .next()
            .is_some()
    );
}

#[test]
fn abort_command_resets_busy_or_loading_without_touching_data() {
    let mut wb = workbench();
    let followups = load(&mut wb, vec![account("a1", "甲", true)]);

    // 状态查询被中止：安静地结束加载，不弹提示
    let status_cmd = followups[0].clone();
    wb.abort_command(&status_cmd);
    let state = wb.active_state().unwrap();
    assert!(!state.statuses["a1"].loading);
    assert!(state.notice.is_none());

    // 账号写操作被中止：清掉忙碌并提示
    let switch = wb.switch_account("a1");
    wb.abort_command(&switch[0]);
    let state = wb.active_state().unwrap();
    assert!(state.busy.is_empty());
    assert_eq!(state.notice.clone().unwrap().kind, NoticeKind::Danger);
    assert!(
        state
            .notice
            .clone()
            .unwrap()
            .text
            .contains("后台任务没有启动")
    );

    // 刷新被中止：记录错误并结束加载
    let refresh = wb.refresh();
    wb.abort_command(&refresh[0]);
    let state = wb.active_state().unwrap();
    assert!(!state.accounts_loading);
    assert!(state.accounts_error.is_some());
}

#[test]
fn later_selection_survives_switch_callback() {
    let mut wb = workbench();
    load(
        &mut wb,
        vec![
            account("a", "甲", false),
            account("b", "乙", true),
            account("c", "丙", false),
        ],
    );
    assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("b"));
    let request = wb.switch_account("a")[0].request();
    wb.select_account(Some("c"));
    wb.apply(
        cn(),
        JobResult::Switched {
            request,
            account_id: "a".into(),
            result: Ok(()),
        },
    );
    let state = wb.active_state().unwrap();
    assert_eq!(state.selected.as_deref(), Some("c"));
    assert!(state.accounts[0].current && !state.accounts[1].current);
}

#[test]
fn profile_launch_never_asserts_login() {
    let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
    let mut wb = Workbench::new([id]);
    let request = wb.add_account()[0].request();
    let refresh = wb.apply(
        id,
        JobResult::Added {
            request,
            result: Ok(()),
        },
    );
    let request = refresh[0].request();
    let mut profile = account("p", "独立配置", false);
    profile.source = crate::core::model::AccountSource::CliProfile;
    wb.apply(
        id,
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![profile]),
        },
    );
    let request = wb.switch_account("p")[0].request();
    let next = wb.apply(
        id,
        JobResult::Switched {
            request,
            account_id: "p".into(),
            result: Ok(()),
        },
    );
    assert!(matches!(next.as_slice(), [Command::Refresh { .. }]));
    let state = wb.active_state().unwrap();
    assert!(!state.accounts[0].current);
    assert!(state.notice.as_ref().unwrap().text.contains("/status"));
    assert_eq!(state.install, InstallView::Present(installation(false)));
}

#[test]
fn old_or_failed_refresh_never_requeries_removed_accounts() {
    let mut wb = workbench();
    load(
        &mut wb,
        vec![account("a", "甲", true), account("b", "乙", false)],
    );
    let old = wb.refresh()[0].request();
    let removal = wb.remove_account("a")[0].request();
    wb.apply(
        cn(),
        JobResult::Removed {
            request: removal,
            account_id: "a".into(),
            result: Ok(()),
        },
    );
    let ignored = wb.apply(
        cn(),
        JobResult::Refreshed {
            request: old,
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("a", "甲", true)]),
        },
    );
    assert!(ignored.is_empty());
    let request = wb.refresh()[0].request();
    let failed = wb.apply(
        cn(),
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Err(PlatformError::System),
        },
    );
    assert!(failed.is_empty());
    let state = wb.active_state().unwrap();
    assert_eq!(state.accounts[0].id, "b");
    assert!(state.accounts_error.is_some());
}

#[test]
fn minimax_overlay_auto_queries_desktop_accounts_only() {
    let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
    let mut wb = Workbench::new([id]);
    let mut desk = account("desk00000000000000aa", "桌面", true);
    desk.source = crate::core::model::AccountSource::Desktop;
    let mut cli = account("perchcn0000000000000000000000", "配置", false);
    cli.source = crate::core::model::AccountSource::CliProfile;
    let req = wb.refresh()[0].request();
    let cmds = wb.apply(
        id,
        JobResult::Refreshed {
            request: req,
            installation: Ok(installation(false)),
            accounts: Ok(vec![desk, cli]),
        },
    );
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(&cmds[0], Command::Status { account_id, .. } if account_id == "desk00000000000000aa")
    );
    assert_eq!(
        wb.active_state().unwrap().selected.as_deref(),
        Some("desk00000000000000aa")
    );
}

#[test]
fn minimax_overlay_switch_messages_and_close_and_switch_command() {
    let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
    let mut wb = Workbench::new([id]);
    let req = wb.refresh()[0].request();
    let mut cli = account("perchcn0000000000000000000000", "独立配置", false);
    cli.source = crate::core::model::AccountSource::CliProfile;
    wb.apply(
        id,
        JobResult::Refreshed {
            request: req,
            installation: Ok(installation(false)),
            accounts: Ok(vec![
                account("desk-a", "甲", true),
                account("desk-b", "乙", false),
                cli,
            ]),
        },
    );
    let cmd = wb.switch_account("desk-b");
    assert!(matches!(cmd[0], Command::Switch { .. }));
    let request = cmd[0].request();
    wb.apply(
        id,
        JobResult::Switched {
            request,
            account_id: "desk-b".into(),
            result: Ok(()),
        },
    );
    let st = wb.active_state().unwrap();
    assert!(
        st.accounts
            .iter()
            .find(|a| a.id == "desk-b")
            .unwrap()
            .current
    );
    assert!(
        !st.accounts
            .iter()
            .find(|a| a.id == "desk-a")
            .unwrap()
            .current
    );
    assert!(st.notice.as_ref().unwrap().text.contains("请求启动"));

    let cmd = wb.close_and_switch_account("desk-a");
    assert!(matches!(cmd[0], Command::SwitchClose { .. }));
    wb.abort_command(&cmd[0]);
    assert!(wb.active_state().unwrap().busy.is_empty());

    let cmd = wb.switch_account("perchcn0000000000000000000000");
    assert!(matches!(cmd[0], Command::Switch { .. }));
    let request = cmd[0].request();
    let next = wb.apply(
        id,
        JobResult::Switched {
            request,
            account_id: "perchcn0000000000000000000000".into(),
            result: Ok(()),
        },
    );
    assert!(matches!(next.as_slice(), [Command::Refresh { .. }]));
    let st = wb.active_state().unwrap();
    assert!(
        !st.accounts
            .iter()
            .find(|a| a.id.starts_with("perch"))
            .unwrap()
            .current
    );
    assert!(st.notice.as_ref().unwrap().text.contains("/status"));
}

#[test]
fn account_order_applies_and_reorders_for_every_registered_platform() {
    for id in crate::app::PLATFORMS {
        let mut wb = Workbench::new([id]);
        let order: Order = serde_json::from_str(r#"["b","a"]"#).unwrap();
        wb.load_order(id, Ok(order));
        let request = wb.refresh()[0].request();
        let _ = wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Ok(installation(false)),
                accounts: Ok(vec![
                    account("a", "A", false),
                    account("b", "B", false),
                    account("c", "C", false),
                ]),
            },
        );
        wb.arrange(id);
        let ids = |wb: &Workbench| -> Vec<String> {
            wb.active_state()
                .unwrap()
                .accounts
                .iter()
                .map(|a| a.id.clone())
                .collect()
        };
        assert_eq!(ids(&wb), ["b", "a", "c"], "{id:?}");
        assert!(wb.can_reorder(), "{id:?}");
        let step = Place {
            moved: "c".into(),
            anchor: "a".into(),
            after: false,
        };
        assert!(wb.begin_order(id, &step).is_some(), "{id:?}");
        let next: Order = serde_json::from_str(r#"["b","c","a"]"#).unwrap();
        wb.finish_order(id, Ok(next));
        assert_eq!(ids(&wb), ["b", "c", "a"], "{id:?}");
    }
}

#[test]
fn minimax_oauth_session_transitions_clear_and_refresh() {
    let id = PlatformId::new(PlatformKind::MiniMax, Edition::China);
    let mut wb = Workbench::new([id]);
    let req = wb.refresh()[0].request();
    crate::app::minimax::stage_fixture(&mut wb, id, req);
    wb.apply(
        id,
        JobResult::Refreshed {
            request: req,
            installation: Err(PlatformError::NotInstalled),
            accounts: Ok(vec![]),
        },
    );
    assert!(wb.begin_oauth(id, 1));
    assert!(!wb.begin_oauth(id, 2));
    assert!(!wb.minimax_ready());
    wb.oauth_prompt(
        id,
        1,
        crate::platforms::minimax::DevicePrompt {
            user_code: "ABCD-EFGH".into(),
            url: "https://account.minimax.cn/oauth-authorize?user_code=ABCD-EFGH".into(),
            expires_in: 300,
        },
    );
    let view = wb.active_state().unwrap().minimax.oauth().unwrap();
    assert_eq!(view.session, 1);
    assert_eq!(view.user_code.as_deref(), Some("ABCD-EFGH"));

    assert!(
        wb.oauth_finished(id, 2, Ok(account("x", "x", false)))
            .is_empty()
    );
    assert!(wb.active_state().unwrap().minimax.oauth().is_some());
    let cmds = wb.oauth_finished(id, 1, Ok(account("desk-new", "新号", false)));
    assert!(matches!(cmds.as_slice(), [Command::Refresh { .. }]));
    assert!(wb.active_state().unwrap().minimax.oauth().is_none());
    assert!(
        wb.active_state()
            .unwrap()
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("新号")
    );
    let request = cmds[0].request();
    wb.apply(
        id,
        JobResult::Refreshed {
            request,
            installation: Err(PlatformError::NotInstalled),
            accounts: Ok(vec![]),
        },
    );

    assert!(wb.begin_oauth(id, 3));
    wb.cancel_oauth(id);
    assert!(wb.active_state().unwrap().minimax.oauth().is_none());
    assert!(
        wb.oauth_finished(id, 3, Ok(account("y", "y", false)))
            .is_empty()
    );
}

#[test]
fn privacy_change_reloads_details_without_new_status_queries() {
    let mut wb = workbench();
    let followups = load(&mut wb, vec![account("a1", "甲", true)]);
    assert!(!followups.is_empty(), "常规刷新后应自动查询状态");

    // 切到国际版并加载一次，模拟“其他平台已加载”。
    let refresh = wb.select_platform(intl());
    let request = refresh[0].request();
    wb.apply(
        intl(),
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("b1", "乙", true)]),
        },
    );

    let commands = wb.refresh_details_after_privacy_change();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].platform(), intl());
    // 当前平台只重读列表：结果到达后不再自动发起积分/签到查询。
    let request = commands[0].request();
    let followups = wb.apply(
        intl(),
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("b1", "乙", true)]),
        },
    );
    assert!(followups.is_empty(), "仅重算副标题时不应重新查询状态");
    // 其他平台复位为未加载，下次进入时重新读取账号列表。
    let state = wb.state(cn()).unwrap();
    assert_eq!(state.list_request, 0);
    assert!(!state.accounts_loading);
}

#[test]
fn returning_from_client_follows_new_login_but_keeps_manual_selection() {
    for id in [cn(), PlatformId::new(PlatformKind::ZCode, Edition::China)] {
        let mut wb = Workbench::new([id]);
        wb.select_platform(id);
        let initial = wb.refresh()[0].request();
        let reply = |request, second: bool| JobResult::Refreshed {
            request,
            installation: Ok(installation(true)),
            accounts: Ok(vec![
                account("a", "甲", !second),
                account("b", "乙", second),
            ]),
        };
        wb.apply(id, reply(initial, false));
        let request = wb.resume_client_login()[0].request();
        assert!(wb.resume_client_login().is_empty());
        assert!(wb.apply(id, reply(request, true)).is_empty());
        assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("b"));
        wb.select_account(Some("a"));
        let request = wb.resume_client_login()[0].request();
        wb.apply(id, reply(request, true));
        assert_eq!(wb.active_state().unwrap().selected.as_deref(), Some("a"));
        let request = wb.import_current()[0].request();
        wb.apply(
            id,
            JobResult::Imported {
                request,
                result: Ok(account("b", "乙", true)),
            },
        );
        let state = wb.active_state().unwrap();
        assert_eq!(state.accounts.len(), 2);
        assert!(state.notice.as_ref().unwrap().text.contains("已在列表中"));
    }
}

#[test]
fn explicit_refresh_after_a_superseded_focus_relist_still_queries_status() {
    for id in [cn(), PlatformId::new(PlatformKind::ZCode, Edition::China)] {
        let mut wb = Workbench::new([id]);
        wb.select_platform(id);
        let reply = |request, current_b: bool| JobResult::Refreshed {
            request,
            installation: Ok(installation(true)),
            accounts: Ok(vec![
                account("a", "甲", !current_b),
                account("b", "乙", current_b),
            ]),
        };
        let initial = wb.refresh()[0].request();
        let expected = wb.apply(id, reply(initial, false));
        assert!(!expected.is_empty(), "首次加载会查询状态");

        // 回到窗口触发的重读尚未返回，用户又点了刷新：这次显式刷新仍要查询状态。
        let relist = wb.resume_client_login()[0].request();
        let explicit = wb.refresh()[0].request();
        assert_ne!(relist, explicit);
        assert!(
            wb.apply(id, reply(relist, false)).is_empty(),
            "被取代的重读结果丢弃"
        );
        assert_eq!(wb.apply(id, reply(explicit, true)).len(), expected.len());
    }
}

#[test]
fn ensure_warmup_accounts_loads_missing_or_failed_list_once() {
    let id = PlatformId::new(PlatformKind::Codex, Edition::International);
    let mut wb = Workbench::new([id]);
    // 从未加载：只读重读账号列表（不批量查询额度）。
    let commands = wb.ensure_warmup_accounts(id);
    assert_eq!(commands.len(), 1);
    assert!(matches!(commands[0], Command::Refresh { platform, .. } if platform == id));
    {
        let state = wb.state(id).unwrap();
        assert!(state.accounts_loading);
        assert!(state.relist_only);
    }
    // 加载中不重复发起。
    assert!(wb.ensure_warmup_accounts(id).is_empty());

    // 加载失败：accounts_error 记下后，预热兜底会再发起一次。
    let request = commands[0].request();
    assert!(
        wb.apply(
            id,
            JobResult::Refreshed {
                request,
                installation: Ok(installation(false)),
                accounts: Err(PlatformError::System),
            }
        )
        .is_empty()
    );
    {
        let state = wb.state(id).unwrap();
        assert!(state.accounts_error.is_some());
        assert!(!state.accounts_loading);
    }
    let retry = wb.ensure_warmup_accounts(id);
    assert_eq!(retry.len(), 1);
    assert!(matches!(retry[0], Command::Refresh { .. }));

    // 成功加载后不再触发；只重读列表，不返回额度查询命令。
    let request = retry[0].request();
    let followups = wb.apply(
        id,
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("cxa-a", "甲", false)]),
        },
    );
    assert!(followups.is_empty(), "兜底加载只重读列表，不批量查询额度");
    let state = wb.state(id).unwrap();
    assert!(state.accounts_error.is_none());
    assert!(!state.relist_only);
    assert!(wb.ensure_warmup_accounts(id).is_empty());
}

#[test]
fn frozen_account_skips_auto_status_and_background_refresh_but_allows_manual_single() {
    let mut wb = workbench();
    wb.set_frozen_account(cn(), "a1", true);
    let followups = load(
        &mut wb,
        vec![account("a1", "甲", true), account("a2", "乙", false)],
    );
    assert!(
        followups
            .iter()
            .all(|command| command.account_id() != Some("a1")),
        "刷新列表后不应自动查询冻结账号"
    );
    let request = status_request(&followups, "a2");
    let _ = wb.apply(
        cn(),
        JobResult::Status {
            request,
            account_id: "a2".into(),
            credits: Ok(CreditsState::Unknown),
            checkin: Ok(CheckinState::Unknown),
            offers: Ok(Vec::new()),
        },
    );
    let background = wb.refresh_in_background(cn());
    assert!(
        background
            .iter()
            .any(|command| command.account_id() == Some("a2"))
    );
    assert!(
        background
            .iter()
            .all(|command| command.account_id() != Some("a1"))
    );
    let manual = wb.auto_refresh_status(cn(), "a1");
    assert!(
        matches!(manual.as_slice(), [Command::Status { account_id, .. }] if account_id == "a1"),
        "手动单次刷新冻结账号仍应发出查询"
    );
}

#[test]
fn freezing_does_not_change_account_order() {
    let mut wb = workbench();
    let order: Order = serde_json::from_str(r#"["b","a"]"#).unwrap();
    wb.load_order(cn(), Ok(order));
    let _ = load(
        &mut wb,
        vec![account("a", "甲", false), account("b", "乙", false)],
    );
    wb.arrange(cn());
    let ids = |wb: &Workbench| -> Vec<String> {
        wb.active_state()
            .unwrap()
            .accounts
            .iter()
            .map(|account| account.id.clone())
            .collect()
    };
    assert_eq!(ids(&wb), ["b", "a"]);
    wb.set_frozen_account(cn(), "b", true);
    wb.arrange(cn());
    assert_eq!(ids(&wb), ["b", "a"], "冻结不改变排序");
    wb.set_frozen_account(cn(), "b", false);
    wb.arrange(cn());
    assert_eq!(ids(&wb), ["b", "a"], "解冻也不改变排序");
}

#[test]
fn overview_preload_stays_local_until_selected_and_does_not_repeat() {
    for during_load in [false, true] {
        let mut wb = workbench();
        let id = intl();
        let commands = wb.preload_overview(id);
        if during_load {
            assert!(wb.select_platform(id).is_empty());
        }
        let result = wb.apply(
            id,
            JobResult::Refreshed {
                request: commands[0].request(),
                installation: Ok(installation(false)),
                accounts: Ok(vec![account("one", "示例", true)]),
            },
        );
        let after = wb.select_platform(id);
        assert_eq!(result.len(), usize::from(during_load));
        assert_eq!(after.len(), usize::from(!during_load));
        assert!(matches!(
            result.first().or(after.first()),
            Some(Command::Status { .. })
        ));
        assert!(wb.select_platform(id).is_empty());
    }
}
