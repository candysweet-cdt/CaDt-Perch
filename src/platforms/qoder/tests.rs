//! 合成夹具：临时目录 + 真实 DPAPI/CNG 封装，不接触真实 Qoder 登录或进程。

use super::*;
use crate::core::crypto;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-qoder-{name}-{}",
            crypto::hex_lower(&crypto::random_bytes(4).unwrap_or_default())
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

fn write_fixture_key(app_dir: &Path) -> [u8; 32] {
    fs::create_dir_all(app_dir).expect("app dir");
    let key: [u8; 32] = crypto::random_bytes(32)
        .expect("random")
        .try_into()
        .expect("32 bytes");
    let sealed = secret::protect(&key).expect("dpapi");
    let mut blob = b"DPAPI".to_vec();
    blob.extend_from_slice(&sealed);
    let state = json!({"os_crypt": {"encrypted_key": crypto::base64_encode(&blob)}});
    fs::write(
        app_dir.join("Local State"),
        serde_json::to_vec(&state).unwrap(),
    )
    .expect("local state");
    key
}

fn write_live(app_dir: &Path, key: &[u8; 32], value: &Value) {
    let plain = serde_json::to_vec(value).unwrap();
    let sealed = secure::seal_with_key(&plain, key);
    fs::write(app_dir.join("auth.v1.dat"), sealed).expect("auth file");
}

fn read_live(app_dir: &Path, key: &[u8; 32]) -> Value {
    let blob = fs::read(app_dir.join("auth.v1.dat")).expect("auth read");
    let plain = secure::decrypt_auth(&blob, key).expect("decrypt");
    serde_json::from_slice(&plain).expect("json")
}

fn auth(uid: &str, token: &str, name: &str, email: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "authenticationContext": {"mode": "fixture"},
        "token": token,
        "tokenType": "Bearer",
        "refreshToken": format!("refresh-{token}"),
        "expiresAt": "2099-01-01T00:00:00Z",
        "refreshTokenExpiresAt": "2099-02-01T00:00:00Z",
        "user": {"id": uid, "name": name, "email": email, "phone": ""}
    })
}

fn fixture(name: &str) -> (Qoder, [u8; 32], Arc<AtomicUsize>, TempDir) {
    let temp = TempDir::new(name);
    let roaming = temp.0.join("roaming");
    let state = temp.0.join("state");
    let locations = paths::Locations::test_locations(roaming, state, Edition::China);
    let app_dir = locations.app_dir();
    let key = write_fixture_key(&app_dir);
    let launches = Arc::new(AtomicUsize::new(0));
    // 夹具中的可执行文件路径不必存在：launch_client 在测试下不调用真实进程。
    let install = paths::Install {
        root: temp.0.clone(),
        executable: temp.0.join("Qoder CN.exe"),
        version: "0.2.5".into(),
    };
    let mut qoder = Qoder::from_locations(locations);
    qoder.fixture = Some(Fixture {
        running: false,
        install: Some(install),
        launch_ok: true,
        launches: launches.clone(),
    });
    (qoder, key, launches, temp)
}

#[test]
fn imports_current_and_switches_between_two_accounts() {
    let (mut qoder, key, launches, _temp) = fixture("switch");
    let app_dir = qoder.locations.app_dir();
    write_live(
        &app_dir,
        &key,
        &auth("user-a", "token-a", "合成甲", "a@example.com"),
    );

    let imported = qoder.import_current().expect("import");
    assert_eq!(imported.id, "user-a");
    assert_eq!(imported.label, "合成甲");
    assert_eq!(imported.detail, "a***@example.com");
    assert!(imported.current);

    // 客户端里换成账号 B 并登录；B 的明文带一个当前版本新增字段。
    let mut b = auth("user-b", "token-b", "合成乙", "b@example.com");
    b["clientOnlyField"] = json!({"keep": true});
    write_live(&app_dir, &key, &b);
    let imported_b = qoder.import_current().expect("import b");
    assert_eq!(imported_b.id, "user-b");
    let accounts = qoder.accounts().expect("accounts");
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|a| a.id == "user-a" && !a.current));
    assert!(accounts.iter().any(|a| a.id == "user-b" && a.current));

    // 切回 A：写回应包含 A 的身份字段，同时保留当前明文里的未知字段。
    qoder.switch("user-a").expect("switch");
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    let live = read_live(&app_dir, &key);
    assert_eq!(live["token"], json!("token-a"));
    assert_eq!(live["refreshToken"], json!("refresh-token-a"));
    assert_eq!(live["user"]["id"], json!("user-a"));
    assert_eq!(live["user"]["name"], json!("合成甲"));
    assert_eq!(live["user"]["email"], json!("a@example.com"));
    assert_eq!(live["clientOnlyField"], json!({"keep": true}));
    let accounts = qoder.accounts().expect("accounts after switch");
    assert!(accounts.iter().any(|a| a.id == "user-a" && a.current));
    assert!(accounts.iter().any(|a| a.id == "user-b" && !a.current));
}

#[test]
fn refuses_to_write_while_client_is_running() {
    let (mut qoder, key, launches, _temp) = fixture("running");
    let app_dir = qoder.locations.app_dir();
    write_live(
        &app_dir,
        &key,
        &auth("user-a", "token-a", "合成甲", "a@example.com"),
    );
    qoder.import_current().expect("import a");
    write_live(
        &app_dir,
        &key,
        &auth("user-b", "token-b", "合成乙", "b@example.com"),
    );
    qoder.import_current().expect("import b");

    qoder.fixture.as_mut().expect("fixture").running = true;
    let error = qoder.switch("user-a").expect_err("must refuse");
    assert!(error.to_string().contains("正在运行"), "{error}");
    assert_eq!(read_live(&app_dir, &key)["token"], json!("token-b"));
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    // 用户确认关闭并切换：先关闭客户端，再写回账号 A 并启动。
    qoder.close_and_switch("user-a").expect("close and switch");
    assert!(!qoder.fixture.as_ref().expect("fixture").running);
    assert_eq!(read_live(&app_dir, &key)["token"], json!("token-a"));
    assert_eq!(launches.load(Ordering::SeqCst), 1);
}

#[test]
fn rejects_expired_snapshot_without_touching_live_login() {
    let (mut qoder, key, _launches, _temp) = fixture("expired");
    let app_dir = qoder.locations.app_dir();
    let mut expired = auth("user-old", "token-old", "过期账号", "old@example.com");
    expired["expiresAt"] = json!("2000-01-01T00:00:00Z");
    write_live(&app_dir, &key, &expired);
    qoder.import_current().expect("import old");
    write_live(
        &app_dir,
        &key,
        &auth("user-b", "token-b", "合成乙", "b@example.com"),
    );
    qoder.import_current().expect("import b");

    let error = qoder.switch("user-old").expect_err("expired");
    assert!(error.to_string().contains("已过期"), "{error}");
    assert_eq!(read_live(&app_dir, &key)["token"], json!("token-b"));
}

#[test]
fn add_account_clears_login_and_keeps_snapshot() {
    let (mut qoder, key, launches, _temp) = fixture("add");
    let app_dir = qoder.locations.app_dir();
    write_live(
        &app_dir,
        &key,
        &auth("user-a", "token-a", "合成甲", "a@example.com"),
    );
    qoder.import_current().expect("import");

    qoder.begin_add_account().expect("begin add");
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(!qoder.store.auth_path().exists());
    let accounts = qoder.accounts().expect("accounts");
    assert_eq!(accounts.len(), 1);
    assert!(!accounts[0].current);
    // 原登录文件已备份到栖木状态目录，可用于人工恢复；未在客户端目录留备份。
    assert!(qoder.locations.client_backup().is_file());
    assert!(fs::read_dir(app_dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".bak")
    }));
}

#[test]
fn close_and_add_account_closes_running_client_and_clears_login() {
    let (mut qoder, key, launches, _temp) = fixture("close-add");
    let app_dir = qoder.locations.app_dir();
    write_live(
        &app_dir,
        &key,
        &auth("user-a", "token-a", "合成甲", "a@example.com"),
    );
    qoder.import_current().expect("import");

    qoder.fixture.as_mut().expect("fixture").running = true;
    let error = qoder.begin_add_account().expect_err("must refuse");
    assert!(error.to_string().contains("正在运行"), "{error}");
    assert!(qoder.store.auth_path().exists());
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    qoder.close_and_add_account().expect("close and add");
    assert!(!qoder.fixture.as_ref().expect("fixture").running);
    assert!(!qoder.store.auth_path().exists());
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(qoder.locations.client_backup().is_file());
    assert_eq!(qoder.accounts().expect("accounts").len(), 1);
}

#[test]
fn rename_and_unbind_do_not_resurrect_account() {
    let (mut qoder, key, _launches, _temp) = fixture("unbind");
    let app_dir = qoder.locations.app_dir();
    write_live(
        &app_dir,
        &key,
        &auth("user-a", "token-a", "合成甲", "a@example.com"),
    );
    qoder.import_current().expect("import");
    qoder.rename("user-a", "工作号").expect("rename");
    assert_eq!(qoder.accounts().unwrap()[0].label, "工作号");

    qoder.remove("user-a").expect("unbind");
    // 客户端仍登录该账号：默认刷新会自动重新导入。
    let accounts = qoder.accounts().expect("auto reimport");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "user-a");
    let rebound = qoder.import_current().expect("rebind");
    assert_eq!(rebound.id, "user-a");
}

#[test]
fn editions_keep_separate_state_and_app_dirs() {
    let cn = paths::Locations::for_edition(Edition::China).expect("cn");
    let intl = paths::Locations::for_edition(Edition::International).expect("intl");
    assert_ne!(cn.state, intl.state);
    assert_ne!(cn.app_dir(), intl.app_dir());
    assert!(
        cn.auth_file()
            .ends_with("com.qodercn.app.stable/auth.v1.dat")
    );
    assert!(
        intl.auth_file()
            .ends_with("com.qoder.app.stable/auth.v1.dat")
    );
}
