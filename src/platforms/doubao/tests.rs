//! 合成夹具：全部使用临时目录与假凭据字段，不访问网络、不读取真实客户端文件。

use super::{
    DoubaoWork, detect, paths::Locations, store::AccountRecord, store::AccountStore, version::*,
};
use crate::core::{
    model::{AccountSource, CheckinState, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Platform, PlatformError},
    process::ProcessInfo,
    secret,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-doubao-{name}-{}",
            secret::random_hex(6).expect("random")
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_fixture(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, bytes).expect("fixture file");
}

fn fixture_locations(temp: &TempDir, name: &str) -> Locations {
    Locations::for_test(
        temp.0.join(format!("{name}-local")),
        temp.0.join(format!("{name}-roaming")),
        temp.0.join(format!("{name}-state")),
    )
}

#[test]
fn detect_uses_temp_candidates_and_requires_known_executable_names() {
    let temp = TempDir::new("detect");
    let locations = fixture_locations(&temp, "detect");
    let exe = locations
        .local
        .join("Programs")
        .join("DoubaoWork")
        .join("DoubaoWork.exe");
    write_fixture(&exe, b"fixture");

    let candidates = locations.candidate_installs();
    assert!(candidates.iter().any(|path| path == &exe));

    let stopped = detect::locate(candidates.clone(), &[], |path| {
        (path == exe).then(|| "2.39.13".into())
    })
    .expect("installed");
    assert_eq!(stopped.version, "2.39.13");
    assert!(!stopped.running);

    let processes = vec![ProcessInfo {
        pid: 42,
        image_name: "DoubaoWork.exe".into(),
        executable: Some(exe.clone()),
    }];
    let running = detect::locate(candidates.clone(), &processes, |path| {
        (path == exe).then(|| "2.39.13".into())
    })
    .expect("running");
    assert_eq!(running.version, "2.39.13");
    assert!(running.running);

    // 用户自定义位置的运行进程只按完整进程路径发现，不依赖默认安装目录。
    let custom = temp.0.join("custom").join("Doubao.exe");
    write_fixture(&custom, b"fixture");
    let custom_processes = vec![ProcessInfo {
        pid: 7,
        image_name: "Doubao.exe".into(),
        executable: Some(custom),
    }];
    let custom_install =
        detect::locate(Vec::new(), &custom_processes, |_| Some("2.39.14".into())).expect("custom");
    assert_eq!(custom_install.version, "2.39.14");
    assert!(custom_install.running);

    let wrong = temp.0.join("other.exe");
    write_fixture(&wrong, b"fixture");
    assert_eq!(
        detect::locate([wrong], &[], |_| Some("9".into())).unwrap_err(),
        PlatformError::NotInstalled
    );
    assert_eq!(
        detect::locate(Vec::new(), &[], |_| None).unwrap_err(),
        PlatformError::NotInstalled
    );
}

#[test]
fn version_falls_back_to_adjacent_version_file_and_rejects_free_text() {
    let temp = TempDir::new("version");
    let root = temp.0.join("DoubaoWork");
    let exe = root.join("DoubaoWork.exe");
    write_fixture(&exe, b"not a portable executable fixture");
    let package = root.join("resources").join("app").join("package.json");
    write_fixture(&package, br#"{"version":"2.40.1"}"#);
    assert_eq!(read(&exe), Some("2.40.1".into()));

    write_fixture(&package, br#"{"version":"bad version"}"#);
    write_fixture(&root.join("version"), b"v2.41.0\n");
    assert_eq!(read(&exe), Some("2.41.0".into()));

    write_fixture(&root.join("version"), b"bad version");
    assert_eq!(read(&exe), None);
}

#[test]
fn platform_capabilities_fail_truthfully_without_fake_accounts_or_claims() {
    let temp = TempDir::new("platform");
    let locations = fixture_locations(&temp, "platform");
    let mut platform = DoubaoWork::from_locations(locations);

    assert_eq!(
        platform.id(),
        PlatformId::new(PlatformKind::DoubaoWork, Edition::China)
    );
    assert!(platform.accounts().expect("accounts").is_empty());

    let import = platform.import_current().unwrap_err();
    assert!(
        matches!(import, PlatformError::Message(ref message) if message.contains("首版不读取加密登录文件"))
    );
    let switch = platform.switch("fixture-account").unwrap_err();
    assert!(matches!(switch, PlatformError::Message(ref message) if message.contains("User Data")));
    let close_switch = platform.close_and_switch("fixture-account").unwrap_err();
    assert!(
        matches!(close_switch, PlatformError::Message(ref message) if message.contains("User Data"))
    );

    match platform
        .refresh_credits("fixture-account")
        .expect("credits")
    {
        CreditsState::Unavailable(reason) => assert!(reason.contains("加密登录态")),
        other => panic!("unexpected credits state: {other:?}"),
    }
    assert_eq!(
        platform
            .refresh_checkin("fixture-account")
            .expect("checkin"),
        CheckinState::Unknown
    );
    let claim = platform.claim_daily("fixture-account").unwrap_err();
    assert!(matches!(claim, PlatformError::Message(ref message)
        if message.contains("官方页面完成签到") && message.contains("不代点")));
    let add = platform.begin_add_account().unwrap_err();
    assert!(matches!(add, PlatformError::Message(ref message) if message.contains("手动登录")));
    assert_eq!(
        platform.rename("missing", "新别名").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        platform.remove("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        DoubaoWork::new(Edition::International).err(),
        Some(PlatformError::Unavailable)
    );
}

#[test]
fn store_roundtrip_is_encrypted_and_supports_backup_rename_remove() {
    let temp = TempDir::new("store");
    let locations = fixture_locations(&temp, "store");
    let store = AccountStore::new(locations.clone());
    assert!(store.accounts().expect("empty store").is_empty());

    store
        .upsert(AccountRecord {
            id: "fixture-acct-1".into(),
            label: "合成账号".into(),
            detail: "a***e@example.com".into(),
            saved_at: 100,
            last_started_at: Some(200),
        })
        .expect("upsert");
    let accounts = store.accounts().expect("accounts");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "fixture-acct-1");
    assert_eq!(accounts[0].label, "合成账号");
    assert_eq!(accounts[0].detail, "a***e@example.com");
    assert!(!accounts[0].current);
    assert_eq!(accounts[0].source, AccountSource::Desktop);
    assert_eq!(
        accounts[0].last_started_at,
        Some(UNIX_EPOCH + Duration::from_secs(200))
    );

    let file = locations.accounts_dir().join("fixture-acct-1.dpapi");
    let sealed = fs::read(&file).expect("sealed record");
    let label = "合成账号".as_bytes();
    assert!(!sealed.windows(label.len()).any(|window| window == label));

    store
        .upsert(AccountRecord {
            id: "fixture-acct-1".into(),
            label: "合成账号二".into(),
            detail: String::new(),
            saved_at: 101,
            last_started_at: None,
        })
        .expect("update");
    let mut backup_name = file.as_os_str().to_os_string();
    backup_name.push(".1.bak");
    let backup = PathBuf::from(backup_name);
    assert!(backup.is_file());

    store
        .rename("fixture-acct-1", "  新别名  ")
        .expect("rename");
    assert_eq!(store.accounts().expect("renamed")[0].label, "新别名");
    assert!(
        matches!(store.rename("fixture-acct-1", "  ").unwrap_err(), PlatformError::Message(message) if message.contains("别名"))
    );
    assert_eq!(
        store.rename("missing", "新名").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert!(matches!(
        store
            .upsert(AccountRecord {
                id: "bad/id".into(),
                label: String::new(),
                detail: String::new(),
                saved_at: 0,
                last_started_at: None,
            })
            .unwrap_err(),
        PlatformError::Message(_)
    ));

    store.remove("fixture-acct-1").expect("remove");
    assert!(store.accounts().expect("after remove").is_empty());
    assert!(!file.exists());
    assert!(!backup.exists());
    assert_eq!(
        store.remove("fixture-acct-1").unwrap_err(),
        PlatformError::AccountNotFound
    );
}
