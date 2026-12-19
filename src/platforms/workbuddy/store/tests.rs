use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU32, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-store-{name}-{}-{}",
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

fn credential(uid: &str, token: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "account": {
            "uid": uid,
            "type": "personal",
            "enterpriseName": "测试企业",
            "nickname": "测试昵称",
        },
        "auth": { "accessToken": token, "domain": "www.workbuddy.cn" }
    }))
    .unwrap()
}

fn fixture(name: &str, edition: Edition) -> (TempDir, AccountStore) {
    let dir = TempDir::new(name);
    let locations = Locations {
        home: dir.0.join("home"),
        local: dir.0.join("local"),
        program_dirs: Vec::new(),
        state: dir.0.join("state"),
    };
    let store = AccountStore::new(locations, edition);
    (dir, store)
}

fn write_auth(store: &AccountStore, raw: &[u8]) {
    let path = store.auth_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, raw).unwrap();
}

#[test]
fn capture_sync_and_listing_roundtrip() {
    let (_dir, store) = fixture("roundtrip", Edition::China);
    let raw = credential("user-1", "token-1");
    write_auth(&store, &raw);

    assert_eq!(
        store.sync_current(false).unwrap().as_deref(),
        Some("user-1")
    );
    let accounts = store.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    let account = &accounts[0];
    assert_eq!(account.id, "user-1");
    assert_eq!(account.label, "测试企业");
    assert_eq!(account.detail, "");
    assert!(account.current);
    assert!(account.last_started_at.is_none());

    // 快照被 DPAPI 保护，不是明文
    let sealed = fs::read(store.locations().accounts_dir().join("user-1.dpapi")).unwrap();
    assert_ne!(sealed, raw);
    assert_eq!(secret::unprotect(&sealed).unwrap(), raw);

    // 原样再同步不重写元数据
    let meta_path = store.locations().accounts_dir().join("user-1.json");
    let before = fs::read(&meta_path).unwrap();
    assert_eq!(
        store.sync_current(false).unwrap().as_deref(),
        Some("user-1")
    );
    assert_eq!(fs::read(&meta_path).unwrap(), before);
    assert!(
        !store
            .locations()
            .accounts_dir()
            .join("user-1.json.1.bak")
            .exists()
    );
    let _ = _dir;
}

#[test]
fn token_refresh_recaptures_and_marker_hides_login() {
    let (_dir, store) = fixture("recapture", Edition::China);
    write_auth(&store, &credential("user-1", "token-1"));
    store.sync_current(false).unwrap();

    let updated = credential("user-1", "token-2");
    write_auth(&store, &updated);
    assert_eq!(
        store.sync_current(false).unwrap().as_deref(),
        Some("user-1")
    );
    assert_eq!(store.saved_raw("user-1").unwrap(), updated);

    // 登出标记：当前登录视为无
    fs::write(store.marker_path(), b"fixture").unwrap();
    assert_eq!(store.current_key(), None);
    assert_eq!(store.sync_current(false).unwrap(), None);
    assert!(!store.accounts().unwrap()[0].current);

    // 移除标记但凭据不完整：同步报错、当前为无
    fs::remove_file(store.marker_path()).unwrap();
    write_auth(
        &store,
        &serde_json::to_vec(&json!({ "account": { "uid": "user-1" }, "auth": {} })).unwrap(),
    );
    assert!(store.sync_current(true).is_err());
    assert_eq!(store.current_key(), None);
}

#[test]
fn rename_keeps_custom_label_and_validates_length() {
    let (_dir, store) = fixture("rename", Edition::China);
    write_auth(&store, &credential("user-1", "token-1"));
    store.sync_current(false).unwrap();

    store.rename("user-1", "  新别名  ").unwrap();
    assert_eq!(store.accounts().unwrap()[0].label, "新别名");

    // 重新捕获不清掉用户别名
    write_auth(&store, &credential("user-1", "token-2"));
    store.sync_current(false).unwrap();
    assert_eq!(store.accounts().unwrap()[0].label, "新别名");

    assert!(store.rename("user-1", "   ").is_err());
    assert!(store.rename("user-1", &"长".repeat(81)).is_err());
    assert!(store.rename("不存在", "别名").is_err());
}

#[test]
fn unbind_hides_account_and_rebind_revives_it() {
    let (_dir, store) = fixture("unbind", Edition::China);
    let raw = credential("user-1", "token-1");
    write_auth(&store, &raw);
    store.sync_current(false).unwrap();

    store.unbind("user-1").unwrap();
    assert!(store.accounts().unwrap().is_empty());
    let accounts_dir = store.locations().accounts_dir();
    assert!(!accounts_dir.join("user-1.dpapi").exists());
    assert!(accounts_dir.join("user-1.json").is_file());
    assert!(!accounts_dir.join("user-1.json.1.bak").exists());
    assert!(
        !store
            .locations()
            .backups_dir()
            .join("user-1.dpapi.bak")
            .exists()
    );
    assert_eq!(fs::read(store.auth_path()).unwrap(), raw);
    assert!(store.credential("user-1").is_err());

    // 客户端仍登录该账号时，普通同步不会自动复活它
    assert_eq!(store.sync_current(false).unwrap(), None);
    assert!(store.accounts().unwrap().is_empty());
    // 显式重新导入（rebind）才复活
    assert_eq!(store.sync_current(true).unwrap().as_deref(), Some("user-1"));
    assert_eq!(store.accounts().unwrap().len(), 1);
    assert!(store.saved_value("user-1").is_ok());
}

#[test]
fn unbind_cleans_known_account_slots_but_not_unattributed_legacy_or_other_accounts() {
    let (_dir, store) = fixture("forget-managed", Edition::China);
    write_auth(&store, &credential("other", "other-token"));
    store.sync_current(false).unwrap();
    let raw = credential("user-1", "original-token");
    write_auth(&store, &raw);
    store.sync_current(false).unwrap();
    let accounts = store.locations().accounts_dir();
    let backups = store.locations().backups_dir();
    fs::create_dir_all(&backups).unwrap();
    let expected_gone = [
        accounts.join("user-1.dpapi.1.bak"),
        accounts.join("user-1.nonce"),
        accounts.join("user-1.nonce.3.bak"),
        accounts.join("user-1.json.2.bak"),
        backups.join("user-1.dpapi.bak"),
        backups.join("user-1.dpapi.bak.2.bak"),
    ];
    let untouched = [
        backups.join("auth.1.bak"),
        backups.join("auth.5.bak"),
        accounts.join("other.dpapi.1.bak"),
        backups.join("user-10.dpapi.bak"),
        accounts.join("user-1.user-note"),
        store.data_dir().join("login-device-nonce"),
    ];
    for path in expected_gone.iter().chain(&untouched) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"synthetic fixture").unwrap();
    }
    store.unbind("user-1").unwrap();
    assert_eq!(store.sync_current(false).unwrap(), None);
    assert_eq!(fs::read(store.auth_path()).unwrap(), raw);
    for path in expected_gone {
        assert!(!path.exists());
    }
    for path in untouched {
        assert_eq!(fs::read(path).unwrap(), b"synthetic fixture");
    }
    assert_eq!(store.accounts().unwrap()[0].id, "other");
}

#[test]
fn unbind_refuses_wrong_target_type_before_removing_any_managed_data() {
    let (_dir, store) = fixture("forget-retry", Edition::China);
    write_auth(&store, &credential("user-1", "token-1"));
    store.sync_current(false).unwrap();
    let bad = store.locations().accounts_dir().join("user-1.dpapi.1.bak");
    fs::create_dir(&bad).unwrap();
    assert!(store.unbind("user-1").is_err());
    assert!(store.saved_raw("user-1").is_ok());
    fs::remove_dir(bad).unwrap();
    assert!(store.unbind("user-1").is_ok());
}

#[test]
fn legacy_auth_location_is_used_for_international_without_markers() {
    let (_dir, store) = fixture("legacy", Edition::International);
    let legacy = store
        .locations()
        .local
        .join("CodeBuddyExtension/Data/Public/auth/workbuddy-desktop-ai.info");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, credential("user-9", "token-9")).unwrap();
    assert_eq!(store.auth_path(), legacy);
    assert_eq!(
        store.marker_path(),
        legacy.with_file_name("workbuddy-desktop-ai.info.logged-out")
    );
    assert_eq!(
        store.sync_current(false).unwrap().as_deref(),
        Some("user-9")
    );
}

#[test]
fn encrypted_fields_are_surfaced_for_runtime_decryption() {
    let (_dir, store) = fixture("encrypted", Edition::International);
    let raw = serde_json::to_vec(&json!({
        "account": {
            "uid": "user-2",
            "type": "personal",
            "phoneNumber": { "$wbEncrypted": 1, "envelope": "ZW52" },
            "nickname": { "$wbEncrypted": 1, "envelope": "ZW52" },
        },
        "auth": {
            "accessToken": { "$wbEncrypted": 1, "envelope": "ZW52" },
            "domain": "www.workbuddy.ai"
        }
    }))
    .unwrap();
    write_auth(&store, &raw);
    store.sync_current(false).unwrap();
    let entry = store.entries().unwrap().remove(0);
    assert_eq!(entry.account.label, "");
    assert_eq!(entry.account.detail, "");
    assert!(entry.phone_field.is_some());
    assert!(entry.name_field.is_some());
}

#[test]
fn detail_keeps_plain_phone_and_email_only() {
    let phone = json!({ "account": { "phoneNumber": "13812345678" } });
    assert_eq!(value_detail(&phone), "13812345678");
    let spaced = json!({ "account": { "phoneNumber": "+86 138-1234-5678" } });
    assert_eq!(value_detail(&spaced), "+8613812345678");
    let email =
        json!({ "account": { "phoneNumber": "not-a-phone", "email": "alice@example.com" } });
    assert_eq!(value_detail(&email), "alice@example.com");
    let secret = json!({ "account": { "phoneNumber": { "$wbEncrypted": 1, "envelope": "ZW52" } } });
    assert_eq!(value_detail(&secret), "");
    assert_eq!(phone_detail("hello"), None);
}
