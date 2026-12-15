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
        },
    );
    let status = &wb.active_state().unwrap().statuses["a1"];
    assert_eq!(status.credits, ready);
    assert_eq!(status.checkin, CheckinState::Claimed);
    assert!(!status.loading);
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
    wb.apply(
        id,
        JobResult::Refreshed {
            request,
            installation: Ok(installation(false)),
            accounts: Ok(vec![account("p", "独立配置", false)]),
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
