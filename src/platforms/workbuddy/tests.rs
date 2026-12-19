//! 适配器行为测试：刷新自动捕获当前登录、尊重解绑墓碑与登出标记、失败降级。
//! 全部使用临时目录里的合成凭据，不读写真实客户端。

use super::{WorkBuddy, paths::Locations};
use crate::core::{
    model::{Edition, PlatformKind},
    platform::Platform,
};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-workbuddy-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> (TempDir, WorkBuddy) {
    let dir = TempDir::new(name);
    let locations = Locations {
        home: dir.0.join("home"),
        local: dir.0.join("local"),
        program_dirs: Vec::new(),
        state: dir.0.join("state"),
    };
    let mut platform = WorkBuddy::from_locations(locations, Edition::China);
    platform.fixture_preserve_sessions = Some(false);
    (dir, platform)
}

fn credential(uid: &str, token: &str, nickname: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "account": {
            "uid": uid,
            "type": "personal",
            "nickname": nickname,
            "enterpriseName": "测试企业",
        },
        "auth": { "accessToken": token, "domain": "www.workbuddy.cn" }
    }))
    .unwrap()
}

/// 写入国内版旧位置的客户端登录文件（与 `Locations::auth` 选出的路径一致）。
fn write_auth(platform: &WorkBuddy, raw: &[u8]) {
    let path = platform.store().auth_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, raw).unwrap();
}

#[test]
fn refresh_auto_captures_current_login_and_keeps_alias() {
    let (_dir, mut platform) = fixture("auto-capture");
    write_auth(&platform, &credential("user-1", "token-1", "昵称甲"));

    // 第一次刷新：自动捕获当前登录，无需手动导入
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "user-1");
    assert_eq!(accounts[0].label, "测试企业");
    assert!(accounts[0].current);
    let accounts_dir = platform.store().locations().accounts_dir();
    assert!(accounts_dir.join("user-1.dpapi").is_file());
    assert!(accounts_dir.join("user-1.json").is_file());

    // 用户改名后，客户端刷新 token：自动同步更新快照但保留别名
    platform.rename("user-1", "别名甲").unwrap();
    write_auth(&platform, &credential("user-1", "token-2", "昵称甲"));
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].label, "别名甲");
    assert!(accounts[0].current);
    let saved = platform.store().saved_raw("user-1").unwrap();
    assert!(String::from_utf8_lossy(&saved).contains("token-2"));

    // 再刷新不重复追加
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
}

#[test]
fn refresh_auto_imports_the_current_login_even_after_unbind() {
    let (_dir, mut platform) = fixture("unbound");
    write_auth(&platform, &credential("user-1", "token-1", "昵称甲"));
    assert_eq!(platform.accounts().unwrap().len(), 1);

    platform.remove("user-1").unwrap();
    // 客户端仍登录该账号：默认刷新会自动重新导入。
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "user-1");
    assert!(accounts[0].current);

    // 客户端已登出（有登出标记）：不会导入。
    platform.remove("user-1").unwrap();
    fs::write(platform.store().marker_path(), b"fixture").unwrap();
    assert!(platform.accounts().unwrap().is_empty());
}

#[test]
fn logged_out_marker_and_incomplete_login_do_not_capture() {
    let (_dir, mut platform) = fixture("logged-out");
    write_auth(&platform, &credential("user-1", "token-1", "昵称甲"));
    let marker = platform.store().marker_path();
    fs::write(&marker, b"fixture").unwrap();
    // 有登出标记：即使凭据文件仍在也不捕获
    assert!(platform.accounts().unwrap().is_empty());

    fs::remove_file(&marker).unwrap();
    // 客户端写到一半的凭据（缺 token）：静默忽略，不报错
    write_auth(
        &platform,
        &serde_json::to_vec(&json!({ "account": { "uid": "user-1" }, "auth": {} })).unwrap(),
    );
    assert!(platform.accounts().unwrap().is_empty());
    assert!(platform.import_current().is_err());

    // 凭据完整后下一次刷新自动捕获
    write_auth(&platform, &credential("user-2", "token-2", "昵称乙"));
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "user-2");
    assert!(accounts[0].current);
}

#[test]
fn saved_accounts_stay_listed_when_current_login_is_incomplete() {
    let (_dir, platform) = fixture("degrade");
    write_auth(&platform, &credential("user-1", "token-1", "昵称甲"));
    assert_eq!(platform.accounts().unwrap().len(), 1);

    // 当前登录被写坏：已保存账号仍列出，只是没有“当前使用”标记
    write_auth(
        &platform,
        &serde_json::to_vec(&json!({ "account": { "uid": "user-1" }, "auth": {} })).unwrap(),
    );
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "user-1");
    assert!(!accounts[0].current);
    assert_eq!(
        platform.id(),
        crate::core::model::PlatformId::new(PlatformKind::WorkBuddy, Edition::China)
    );
}

#[test]
fn switch_restores_the_accounts_device_nonce_and_rolls_it_back() {
    let (_dir, mut wb) = fixture("nonce-switch");
    let nonce = wb.store.data_dir().join("login-device-nonce");
    fs::create_dir_all(wb.store.data_dir()).unwrap();
    fs::write(&nonce, b"nonce-target").unwrap();
    write_auth(&wb, &credential("target", "fixture-token-1", "目标"));
    wb.store.sync_current(false).unwrap();
    fs::write(&nonce, b"nonce-source").unwrap();
    let source = credential("source", "fixture-token-2", "起点");
    write_auth(&wb, &source);
    wb.store.sync_current(false).unwrap();

    // 启动失败回滚到切换前的 nonce 与登录文件。
    set_client(&mut wb, stopped, failed);
    assert_eq!(wb.switch("target"), Err(super::PlatformError::System));
    assert_eq!(fs::read(&nonce).unwrap(), b"nonce-source");
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), source);
    assert!(!recovery(&wb).exists());

    // 成功后写回目标账号的 nonce，且离场账号的 nonce 已保存。
    set_client(&mut wb, stopped, || Ok(()));
    wb.switch("target").unwrap();
    assert_eq!(fs::read(&nonce).unwrap(), b"nonce-target");
    let accounts = wb.store.locations().accounts_dir();
    assert_eq!(
        fs::read(accounts.join("target.nonce")).unwrap(),
        b"nonce-target"
    );
    assert_eq!(
        fs::read(accounts.join("source.nonce")).unwrap(),
        b"nonce-source"
    );
}

pub(super) struct FixtureClient {
    pub(super) install: super::Install,
    pub(super) presence:
        Box<dyn Fn() -> Result<super::ClientPresence, super::PlatformError> + Send>,
    pub(super) launch: Box<dyn Fn() -> Result<(), super::PlatformError> + Send>,
    pub(super) close: Box<dyn Fn() -> Result<(), super::PlatformError> + Send>,
}

fn set_client(
    wb: &mut WorkBuddy,
    state: impl Fn() -> Result<super::ClientPresence, super::PlatformError> + Send + 'static,
    launch: impl Fn() -> Result<(), super::PlatformError> + Send + 'static,
) {
    let root = wb.locations.local.join("OnlyASyntheticClient");
    wb.fixture_client = Some(FixtureClient {
        install: super::Install {
            executable: root.join("WorkBuddy.exe"),
            root,
        },
        presence: Box::new(state),
        launch: Box::new(launch),
        close: Box::new(|| Ok(())),
    });
}

fn stopped() -> Result<super::ClientPresence, super::PlatformError> {
    Ok(super::ClientPresence::Stopped)
}
fn failed() -> Result<(), super::PlatformError> {
    Err(super::PlatformError::System)
}
fn never() -> Result<(), super::PlatformError> {
    panic!("unexpected client launch");
}
fn recovery(wb: &WorkBuddy) -> PathBuf {
    wb.locations.state.join(super::transaction::RECOVERY_FILE)
}

#[test]
fn live_client_blocks_switch_and_add_without_changing_auth() {
    let (_dir, mut wb) = fixture("process-gate");
    let target = credential("target", "secret-fixture-1", "目标");
    let current = credential("source", "secret-fixture-2", "起点");
    write_auth(&wb, &target);
    wb.store.sync_current(false).unwrap();
    write_auth(&wb, &current);

    for presence in [
        super::ClientPresence::Running,
        super::ClientPresence::Unverified,
    ] {
        set_client(&mut wb, move || Ok(presence), never);
        assert!(
            wb.switch("target")
                .unwrap_err()
                .to_string()
                .contains("手动退出")
        );
        assert!(wb.begin_add_account().is_err());
        assert_eq!(fs::read(wb.store.auth_path()).unwrap(), current);
        assert!(!wb.store.marker_path().exists());
        assert!(!recovery(&wb).exists());
    }
}

#[test]
fn switching_success_and_launch_failure_only_touch_the_pinned_login_files() {
    let (_dir, mut wb) = fixture("switch-rollback");
    let target = credential("target", "fixture-token-1", "目标");
    let current = credential("source", "fixture-token-2", "起点");
    write_auth(&wb, &target);
    wb.store.sync_current(false).unwrap();
    write_auth(&wb, &current);
    let path = wb.store.auth_path();
    let marker = wb.store.marker_path();
    fs::write(&marker, b"preexisting").unwrap();
    set_client(&mut wb, stopped, failed);
    assert_eq!(wb.switch("target"), Err(super::PlatformError::System));
    assert_eq!(fs::read(&path).unwrap(), current);
    assert_eq!(fs::read(&marker).unwrap(), b"preexisting");
    assert!(!recovery(&wb).exists());

    fs::remove_file(&marker).unwrap();
    let observe = path.clone();
    let expected = target.clone();
    set_client(&mut wb, stopped, move || {
        assert_eq!(fs::read(&observe).unwrap(), expected);
        Ok(())
    });
    wb.switch("target").unwrap();
    assert_eq!(fs::read(&path).unwrap(), target);
    assert_eq!(wb.store.saved_raw("source").unwrap(), current);
    assert!(!marker.exists());
    assert!(!recovery(&wb).exists());
    assert!(!wb.locations.backups_dir().join("auth.1.bak").exists());
}

#[test]
fn close_and_switch_closes_a_running_client_before_writing() {
    let (_dir, mut wb) = fixture("close-switch");
    let target = credential("target", "fixture-token-1", "目标");
    let current = credential("source", "fixture-token-2", "起点");
    write_auth(&wb, &target);
    wb.store.sync_current(false).unwrap();
    write_auth(&wb, &current);

    let running = Arc::new(AtomicBool::new(true));
    let presence_flag = running.clone();
    let launches = Arc::new(AtomicU32::new(0));
    let launch_flag = launches.clone();
    let observe = wb.store.auth_path();
    let expected = target.clone();
    set_client(
        &mut wb,
        move || {
            Ok(if presence_flag.load(Ordering::SeqCst) {
                super::ClientPresence::Running
            } else {
                super::ClientPresence::Stopped
            })
        },
        move || {
            assert_eq!(fs::read(&observe).unwrap(), expected);
            launch_flag.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    );
    let close_flag = running.clone();
    wb.fixture_client.as_mut().unwrap().close = Box::new(move || {
        close_flag.store(false, Ordering::SeqCst);
        Ok(())
    });

    // 普通切换仍拒绝运行中的客户端，也不会写文件。
    assert!(wb.switch("target").is_err());
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), current);
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    wb.close_and_switch("target").unwrap();
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), target);
    assert_eq!(launches.load(Ordering::SeqCst), 1);
}

#[test]
fn close_and_add_account_closes_a_running_client_then_prepares_login() {
    let (_dir, mut wb) = fixture("close-add");
    let current = credential("source", "fixture-token", "起点");
    write_auth(&wb, &current);

    let running = Arc::new(AtomicBool::new(true));
    let presence_flag = running.clone();
    let launches = Arc::new(AtomicU32::new(0));
    let launch_flag = launches.clone();
    let marker = wb.store.marker_path();
    let auth = wb.store.auth_path();
    set_client(
        &mut wb,
        move || {
            Ok(if presence_flag.load(Ordering::SeqCst) {
                super::ClientPresence::Running
            } else {
                super::ClientPresence::Stopped
            })
        },
        move || {
            assert!(marker.is_file());
            assert!(!auth.exists());
            launch_flag.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    );
    let close_flag = running.clone();
    wb.fixture_client.as_mut().unwrap().close = Box::new(move || {
        close_flag.store(false, Ordering::SeqCst);
        Ok(())
    });

    // 普通添加仍拒绝运行中的客户端，不改登录文件。
    assert!(wb.begin_add_account().is_err());
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), current);
    assert!(!wb.store.marker_path().exists());
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    wb.close_and_add_account().unwrap();
    assert!(!wb.store.auth_path().exists());
    assert!(wb.store.marker_path().is_file());
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(wb.store.saved_raw("source").is_ok());
}

#[test]
fn adding_on_current_layout_uses_its_marker_even_when_auth_was_the_only_path_evidence() {
    let (_dir, mut wb) = fixture("new-layout-marker");
    let file = super::paths::auth_file_name(Edition::China);
    let path = wb.store.data_dir().join("auth").join(file);
    let marker = super::paths::marker_for(&path);
    let legacy_marker = wb.store.marker_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let current = credential("source", "fixture-token", "起点");
    fs::write(&path, &current).unwrap();

    set_client(&mut wb, stopped, failed);
    assert_eq!(wb.begin_add_account(), Err(super::PlatformError::System));
    assert_eq!(fs::read(&path).unwrap(), current);
    assert!(!marker.exists());
    assert!(!legacy_marker.exists());
    assert!(!recovery(&wb).exists());

    let pinned = marker.clone();
    set_client(&mut wb, stopped, move || {
        assert!(pinned.is_file());
        Ok(())
    });
    wb.begin_add_account().unwrap();
    assert!(!path.exists());
    assert!(marker.is_file());
    assert!(!legacy_marker.exists());
    assert_eq!(wb.store.saved_raw("source").unwrap(), current);
    assert!(!recovery(&wb).exists());
}

#[test]
fn unclear_layout_or_unsavable_current_stops_without_replacing_auth() {
    let (_dir, mut wb) = fixture("unclear-layout");
    let current = credential("source", "fixture-token", "起点");
    let legacy = wb.store.auth_path();
    write_auth(&wb, &current);
    let current_path = wb
        .store
        .data_dir()
        .join("auth")
        .join(super::paths::auth_file_name(Edition::China));
    fs::create_dir_all(current_path.parent().unwrap()).unwrap();
    fs::write(&current_path, &current).unwrap();
    set_client(&mut wb, stopped, never);
    assert!(wb.begin_add_account().is_err());
    assert_eq!(fs::read(&legacy).unwrap(), current);
    assert_eq!(fs::read(&current_path).unwrap(), current);
    fs::remove_file(&current_path).unwrap();
    fs::write(&legacy, b"incomplete").unwrap();
    assert!(wb.begin_add_account().is_err());
    assert_eq!(fs::read(&legacy).unwrap(), b"incomplete");
    assert!(!recovery(&wb).exists());
}

#[test]
fn competing_change_after_write_is_preserved_and_recovery_is_encrypted() {
    let (_dir, mut wb) = fixture("pending-recovery");
    let old = credential("source", "original-fixture", "旧状态");
    let newest = credential("new", "new-fixture", "并发变化");
    write_auth(&wb, &old);
    let path = wb.store.auth_path();
    let observe = path.clone();
    let write = newest.clone();
    set_client(&mut wb, stopped, move || {
        fs::write(&observe, &write).unwrap();
        failed()
    });
    assert!(
        wb.begin_add_account()
            .unwrap_err()
            .to_string()
            .contains("恢复记录")
    );
    assert_eq!(fs::read(path).unwrap(), newest);
    let sealed = fs::read(recovery(&wb)).unwrap();
    let clear = crate::core::secret::unprotect(&sealed).unwrap();
    let journal: serde_json::Value = serde_json::from_slice(&clear).unwrap();
    assert_eq!(journal["version"], 2);
    assert_eq!(journal["before"]["auth"], json!(old));
    assert!(serde_json::from_slice::<serde_json::Value>(&sealed).is_err());
    assert!(wb.begin_add_account().is_err());
    assert!(wb.store.rename("source", "blocked").is_err());
}

#[test]
fn concurrent_perch_instance_lock_prevents_mutation_until_holder_releases_it() {
    let (_dir, mut wb) = fixture("locked");
    set_client(&mut wb, stopped, never);
    let held = super::transaction::acquire(&wb.locations).unwrap();
    assert!(
        wb.begin_add_account()
            .unwrap_err()
            .to_string()
            .contains("锁定")
    );
    assert!(wb.store.sync_current(false).is_err());
    drop(held);
    assert!(super::transaction::acquire(&wb.locations).is_ok());
}

#[test]
fn intermediate_failure_restores_first_changed_file_without_spawning() {
    let (_dir, mut wb) = fixture("partial");
    let original = credential("source", "token-fixture", "旧状态");
    write_auth(&wb, &original);
    let calls = AtomicU32::new(0);
    set_client(
        &mut wb,
        move || {
            if calls.fetch_add(1, Ordering::Relaxed) == 3 {
                failed().map(|_| super::ClientPresence::Stopped)
            } else {
                stopped()
            }
        },
        never,
    );
    let marker = wb.store.marker_path();
    assert_eq!(wb.begin_add_account(), Err(super::PlatformError::System));
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), original);
    assert!(!marker.exists());
    assert!(!recovery(&wb).exists());
}

fn create_preserve_sessions_db(wb: &WorkBuddy, source: &str, target: &str) -> PathBuf {
    use super::sqlite::{Conn, OPEN_CREATE, OPEN_READ_WRITE, Param};
    let path = wb.locations.data_dir(Edition::China).join("workbuddy.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = Conn::open(&path, OPEN_READ_WRITE | OPEN_CREATE).unwrap();
    let columns = super::sessions::SESSION_COLUMNS
        .iter()
        .map(|name| match *name {
            "id" => "\"id\" TEXT PRIMARY KEY NOT NULL".to_string(),
            "user_id" | "transport" => format!("\"{name}\" TEXT NOT NULL"),
            "deleted_at" => "\"deleted_at\" INTEGER".to_string(),
            _ => format!("\"{name}\" TEXT"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    conn.exec(&format!("CREATE TABLE sessions ({columns})"))
        .unwrap();
    conn.exec("CREATE TABLE spaces (id TEXT PRIMARY KEY NOT NULL, user_id TEXT NOT NULL)")
        .unwrap();
    for (space, owner) in [("sp-source", source), ("sp-target", target)] {
        conn.execute(
            "INSERT INTO spaces (id, user_id) VALUES (?1, ?2)",
            &[Param::Text(space), Param::Text(owner)],
        )
        .unwrap();
    }
    for (session, owner, space) in [
        ("s-source", source, "sp-source"),
        ("s-target", target, "sp-target"),
    ] {
        conn.execute(
            "INSERT INTO sessions (id, user_id, transport, deleted_at, space_id) \
             VALUES (?1, ?2, 'local', NULL, ?3)",
            &[Param::Text(session), Param::Text(owner), Param::Text(space)],
        )
        .unwrap();
    }
    path
}

fn session_uid(path: &std::path::Path, id: &str) -> Option<String> {
    use super::sqlite::{Conn, OPEN_READ_ONLY, Param};
    let conn = Conn::open(path, OPEN_READ_ONLY).ok()?;
    conn.query(
        "SELECT user_id FROM sessions WHERE id = ?1",
        &[Param::Text(id)],
    )
    .ok()?
    .first()?
    .first()?
    .text()
    .map(str::to_owned)
}

#[test]
fn preserve_sessions_setting_records_owner_and_repairs_drift_on_switch() {
    let (_dir, mut wb) = fixture("preserve-switch");
    let target = credential("target", "fixture-token-1", "目标");
    let current = credential("source", "fixture-token-2", "起点");
    write_auth(&wb, &target);
    wb.store.sync_current(false).unwrap();
    write_auth(&wb, &current);
    let db_path = create_preserve_sessions_db(&wb, "source", "target");
    set_client(&mut wb, stopped, || Ok(()));
    let archive = super::sessions::archive_path(&wb.locations);
    let backups = super::sessions::backups_dir(&wb.locations);

    // 默认关闭：不创建档案也不备份。
    wb.switch("target").unwrap();
    assert!(!archive.exists());
    assert!(!backups.exists());
    wb.switch("source").unwrap();

    // 开启后：切号前捕获并备份，切号后把本地会话归位到档案 owner。
    wb.fixture_preserve_sessions = Some(true);
    wb.switch("target").unwrap();
    assert!(archive.is_file());
    assert_eq!(fs::read_dir(&backups).unwrap().count(), 1);
    assert_eq!(session_uid(&db_path, "s-target").as_deref(), Some("target"));
    assert_eq!(session_uid(&db_path, "s-source").as_deref(), Some("source"));

    // 模拟别的工具把 target 的会话改挂到 source；切回 source 时应由档案 owner 归位。
    {
        use super::sqlite::{Conn, OPEN_READ_WRITE, Param};
        let conn = Conn::open(&db_path, OPEN_READ_WRITE).unwrap();
        conn.execute(
            "UPDATE sessions SET user_id = ?1 WHERE id = ?2",
            &[Param::Text("source"), Param::Text("s-target")],
        )
        .unwrap();
    }
    wb.switch("source").unwrap();
    assert_eq!(session_uid(&db_path, "s-target").as_deref(), Some("target"));
    assert_eq!(session_uid(&db_path, "s-source").as_deref(), Some("source"));
    assert_eq!(fs::read_dir(&backups).unwrap().count(), 2);
    let status: serde_json::Value =
        serde_json::from_slice(&fs::read(super::sessions::status_path(&wb.locations)).unwrap())
            .unwrap();
    assert_eq!(status["ok"], true);
}

#[test]
fn preserve_sessions_failures_degrade_to_ordinary_switch() {
    let (_dir, mut wb) = fixture("preserve-degrade");
    let target = credential("target", "fixture-token-1", "目标");
    let current = credential("source", "fixture-token-2", "起点");
    write_auth(&wb, &target);
    wb.store.sync_current(false).unwrap();
    write_auth(&wb, &current);
    set_client(&mut wb, stopped, || Ok(()));
    wb.fixture_preserve_sessions = Some(true);

    // 客户端会话库不存在：会话保留失败，但登录切换照常完成并留下简短结果。
    wb.switch("target").unwrap();
    assert_eq!(fs::read(wb.store.auth_path()).unwrap(), target);
    assert!(!super::sessions::archive_path(&wb.locations).exists());
    let status: serde_json::Value =
        serde_json::from_slice(&fs::read(super::sessions::status_path(&wb.locations)).unwrap())
            .unwrap();
    assert_eq!(status["ok"], false);
    assert!(
        status["detail"]
            .as_str()
            .is_some_and(|text| text.contains("未找到客户端会话数据库"))
    );
}

#[test]
fn junction_import_saves_snapshot_and_add_prepares_login() {
    let (dir, mut platform) = fixture("data-link");
    let home = dir.0.join("home");
    let data = dir.0.join("moved");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(data.join("auth")).unwrap();
    crate::core::test_junction(&home.join(".workbuddy"), &data);
    let auth = data.join("auth/workbuddy-desktop.info");
    fs::write(&auth, credential("user-1", "token-1", "fixture")).unwrap();
    let account = platform.import_current().unwrap();
    assert!(
        platform
            .store()
            .locations()
            .accounts_dir()
            .join("user-1.dpapi")
            .is_file()
    );
    assert_eq!(account.id, "user-1");
    set_client(&mut platform, stopped, || Ok(()));
    platform.begin_add_account().unwrap();
    assert!(!auth.exists());
    assert!(platform.store.marker_path().is_file());
    assert!(platform.store.saved_raw("user-1").is_ok());
}
