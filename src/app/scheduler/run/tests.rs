use super::*;
use crate::{
    app::PlatformSlot,
    core::{
        model::{
            Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind,
        },
        platform::{Installation, Platform, PlatformError},
        schedule::{JitterPolicy, RetryPolicy, ScheduleTask, TriggerRule},
        secret,
    },
};
use std::sync::{Arc, Mutex, RwLock};

const ID: PlatformId = PlatformId::new(PlatformKind::WorkBuddy, Edition::China);

struct Fake;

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
    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        match account_id {
            "unknown" => Ok(CheckinState::Unknown),
            "already" => Ok(CheckinState::Claimed),
            "limited" => Err(PlatformError::RateLimited),
            _ => Ok(CheckinState::Available),
        }
    }
    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Ok(ClaimOutcome::Claimed)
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
}

fn scheduler_with_task() -> (Scheduler, ScheduleTask, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "perch-sched-run-test-{}",
        secret::random_hex(4).unwrap_or_else(|_| "1".into())
    ));
    let _ = std::fs::create_dir_all(&dir);
    let mut scheduler = Scheduler::new(Some(dir.clone()));
    scheduler
        .save_task(super::super::TaskDraft {
            id: None,
            name: "测试任务".into(),
            platform: ID,
            account_ids: None,
            enabled: true,
            rule: TriggerRule::Daily { hour: 9, minute: 0 },
            catch_up: false,
            jitter: JitterPolicy::default(),
            retry: RetryPolicy {
                enabled: true,
                max_attempts: 3,
                base_interval_secs: 180,
            },
        })
        .unwrap();
    let task = scheduler.data.tasks[0].clone();
    (scheduler, task, dir)
}

fn active_run(task: &ScheduleTask) -> ActiveRun {
    ActiveRun {
        task_id: task.id.clone(),
        task_name: task.display_name(),
        platform: ID,
        trigger: RunTrigger::Scheduled,
        verify_first: false,
        started_at: 0,
        attempt: 0,
        max_attempts: 3,
        base_interval_secs: 180,
        step_request: 1,
        in_flight: true,
        gap_until: None,
        slot: PlatformSlot {
            id: ID,
            shared: Arc::new(Mutex::new(Box::new(Fake) as Box<dyn Platform + Send>)),
            gate: Arc::new(RwLock::new(())),
        },
        pending: VecDeque::new(),
        current_account: "acct-1".into(),
        total_in_round: 1,
        done_in_round: 0,
        claimed: 0,
        already: 0,
        skipped: 0,
        failed: 0,
        retry_accounts: Vec::new(),
        uncertain_accounts: Vec::new(),
        refreshed_accounts: Vec::new(),
        needs_attention: false,
        rate_limited_stop: false,
        notes: Vec::new(),
        zcode: None,
    }
}

#[test]
fn retryable_failure_records_real_account_id_for_retry() {
    let (mut scheduler, task, dir) = scheduler_with_task();
    scheduler.active = Some(active_run(&task));
    let workbench = Workbench::new([ID]);
    let queue = JobQueue::new();
    scheduler.finish_current_account(
        AccountOutcome::Failed {
            reason: "平台接口暂时不可用".into(),
            retryable: true,
            rate_limited: false,
            uncertain: false,
            needs_login: false,
        },
        &workbench,
        &queue,
    );
    let retry = scheduler.data.tasks[0]
        .pending_retry
        .as_ref()
        .expect("可重试失败应安排重试");
    assert_eq!(retry.account_ids, vec!["acct-1".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn claimed_result_queues_refresh_for_non_zcode_account() {
    let (mut scheduler, task, dir) = scheduler_with_task();
    scheduler.active = Some(active_run(&task));
    let workbench = Workbench::new([ID]);
    let queue = JobQueue::new();
    scheduler.finish_current_account(AccountOutcome::Claimed, &workbench, &queue);
    assert_eq!(
        scheduler.take_refreshes(),
        vec![(ID, vec!["acct-1".to_string()])]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn frozen_accounts_are_skipped_and_counted_in_scheduled_runs() {
    let (mut scheduler, _task, dir) = scheduler_with_task();
    let mut wb = Workbench::new([ID]);
    let req = wb.refresh()[0].request();
    let _ = wb.apply(
        ID,
        crate::app::types::JobResult::Refreshed {
            request: req,
            installation: Ok(Installation {
                version: "4.2.1".into(),
                running: false,
            }),
            accounts: Ok(vec![
                Account {
                    id: "a1".into(),
                    label: "甲".into(),
                    detail: String::new(),
                    current: false,
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                },
                Account {
                    id: "a2".into(),
                    label: "乙".into(),
                    detail: String::new(),
                    current: false,
                    last_started_at: None,
                    source: crate::core::model::AccountSource::Desktop,
                    auth_platform: None,
                },
            ]),
        },
    );
    let task = super::super::TaskDraft {
        id: None,
        name: "测试任务".into(),
        platform: ID,
        account_ids: None,
        enabled: true,
        rule: TriggerRule::Daily { hour: 9, minute: 0 },
        catch_up: false,
        jitter: JitterPolicy::default(),
        retry: RetryPolicy {
            enabled: true,
            max_attempts: 3,
            base_interval_secs: 180,
        },
    };
    scheduler.save_task(task).unwrap();
    let task = scheduler.data.tasks[0].clone();
    wb.set_frozen_account(ID, "a1", true);
    let platforms = std::collections::BTreeMap::from([(
        ID,
        PlatformSlot {
            id: ID,
            shared: Arc::new(Mutex::new(Box::new(Fake) as Box<dyn Platform + Send>)),
            gate: Arc::new(RwLock::new(())),
        },
    )]);
    let queue = JobQueue::new();
    scheduler.start_run(
        &wb,
        &platforms,
        &queue,
        &task,
        RunTrigger::Manual,
        0,
        None,
        (0, 0, 0),
        Vec::new(),
    );
    let run = scheduler.active.as_ref().expect("任务应创建运行状态");
    assert_eq!(run.current_account, "a2", "冻结账号不应被派发");
    assert_eq!(run.total_in_round, 1);
    assert_eq!(run.skipped, 1);
    assert!(run.notes.iter().any(|note| note.contains("冻结账号 1 个")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn frozen_only_forced_retry_finishes_with_skip_without_requests() {
    let (mut scheduler, task, dir) = scheduler_with_task();
    let mut wb = Workbench::new([ID]);
    let req = wb.refresh()[0].request();
    let _ = wb.apply(
        ID,
        crate::app::types::JobResult::Refreshed {
            request: req,
            installation: Ok(Installation {
                version: "4.2.1".into(),
                running: false,
            }),
            accounts: Ok(vec![Account {
                id: "a1".into(),
                label: "甲".into(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            }]),
        },
    );
    wb.set_frozen_account(ID, "a1", true);
    let platforms = std::collections::BTreeMap::from([(
        ID,
        PlatformSlot {
            id: ID,
            shared: Arc::new(Mutex::new(Box::new(Fake) as Box<dyn Platform + Send>)),
            gate: Arc::new(RwLock::new(())),
        },
    )]);
    let queue = JobQueue::new();
    scheduler.start_run(
        &wb,
        &platforms,
        &queue,
        &task,
        RunTrigger::Manual,
        1,
        Some(vec!["a1".into()]),
        (0, 0, 0),
        Vec::new(),
    );
    assert!(scheduler.active.is_none(), "全部冻结时直接收尾");
    let record = scheduler.data.history.last().expect("应写入运行记录");
    assert_eq!(record.skipped, 1);
    assert!(record.note.contains("冻结账号 1 个"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn account_filter_uses_the_running_task_not_the_first_one() {
    let (_, first, dir) = scheduler_with_task();
    let mut other = first.clone();
    other.id = "sch-other".into();
    other.account_ids = Some(vec!["keep".into()]);
    let mut first = first;
    first.account_ids = Some(vec!["zzz".into()]);
    let tasks = vec![first, other];
    let ids = vec!["keep".to_string(), "zzz".to_string()];
    assert_eq!(
        filter_account_ids("sch-other", ids.clone(), &tasks),
        vec!["keep".to_string()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missed_claim_only_submits_after_confirmed_availability() {
    let slot = PlatformSlot {
        id: ID,
        shared: Arc::new(Mutex::new(Box::new(Fake))),
        gate: Arc::new(RwLock::new(())),
    };
    let run = |id| runner::run_daily_account(&slot, ID, id, true);
    assert!(matches!(run("unknown"), AccountOutcome::Skipped { .. }));
    assert!(matches!(
        run("limited"),
        AccountOutcome::Failed {
            rate_limited: true,
            ..
        }
    ));
    assert!(matches!(run("already"), AccountOutcome::Already));
    assert!(matches!(run("ready"), AccountOutcome::Claimed));
}

#[test]
fn delayed_run_commits_one_slot_before_dispatch_and_survives_restart() {
    use crate::core::{
        clock::{self, LocalDateTime},
        schedule::RunTrigger,
    };
    let at = |hour| {
        clock::local_to_unix_secs(LocalDateTime {
            year: 2027,
            month: 1,
            day: 8,
            weekday: 4,
            hour,
            minute: 0,
            second: 0,
        })
        .unwrap()
    };
    let (mut scheduler, task, dir) = scheduler_with_task();
    scheduler.data.tasks[0].created_at = at(7);
    scheduler.data.tasks[0].catch_up_since = Some(at(7));
    let mut wb = Workbench::new([ID]);
    let request = wb.refresh()[0].request();
    wb.apply(
        ID,
        crate::app::types::JobResult::Refreshed {
            request,
            installation: Err(PlatformError::NotInstalled),
            accounts: Ok(vec![Account {
                id: "held".into(),
                label: "示例".into(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: AccountSource::Desktop,
                auth_platform: None,
            }]),
        },
    );
    wb.set_frozen_account(ID, "held", true);
    // 冻结后清掉测试中已发出的查询回执，平台空闲时只应记录跳过。
    let pending = wb.state(ID).unwrap().status_requests["held"];
    wb.apply(
        ID,
        crate::app::types::JobResult::Status {
            request: pending,
            account_id: "held".into(),
            credits: Ok(CreditsState::Unknown),
            checkin: Ok(CheckinState::Unknown),
            offers: Ok(vec![]),
        },
    );
    let slots = std::collections::BTreeMap::from([(ID, active_run(&task).slot)]);
    let queue = JobQueue::new();
    scheduler.tick(at(11), &wb, &slots, &queue);
    let mut restarted = Scheduler::new(Some(dir.clone()));
    assert_eq!(restarted.data.tasks[0].last_scheduled_at, Some(at(9)));
    assert_eq!(restarted.data.history.len(), 1);
    assert_eq!(restarted.data.history[0].trigger, RunTrigger::CatchUp);
    assert_eq!(restarted.data.history[0].skipped, 1);
    restarted.tick(at(12), &wb, &slots, &queue);
    assert_eq!(restarted.data.history.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}
