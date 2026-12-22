use super::transfer::EXPORT_FORMAT;
use super::*;
use crate::core::crypto;

pub(super) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cadt-perch-qingyan-{name}-{}-{}",
        std::process::id(),
        crypto::hex_lower(&crypto::random_bytes(6).unwrap())
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_jwt(uid: &str, nickname: &str) -> String {
    let header = crypto::base64url_encode(br#"{"alg":"none"}"#);
    let payload = crypto::base64url_encode(
        serde_json::json!({"uid": uid, "nickname": nickname})
            .to_string()
            .as_bytes(),
    );
    format!("{header}.{payload}.fixture")
}

#[test]
fn save_list_rename_unbind_roundtrip() {
    let dir = scratch("store");
    let store = AccountStore::new(dir.clone());
    let creds = Credentials {
        uid: "uid-1".into(),
        nickname: "合成昵称".into(),
        detail: "13812345678".into(),
        token: sample_jwt("uid-1", "合成昵称"),
        refresh_token: Some("fixture-refresh".into()),
        exp: Some(4_102_444_800),
    };
    let key = store.save_credentials(&creds, true).unwrap().unwrap();
    assert_eq!(key, "uid-1");
    assert_eq!(store.snapshot(&key).unwrap(), creds);
    let accounts = store.accounts(Some("uid-1"));
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].label, "合成昵称");
    assert_eq!(accounts[0].detail, "13812345678");
    assert!(accounts[0].current);
    assert!(!store.accounts(Some("other"))[0].current);

    store.rename(&key, "  新别名  ").unwrap();
    assert_eq!(store.accounts(None)[0].label, "新别名");
    assert!(store.rename(&key, "   ").is_err());
    assert!(store.rename(&key, &"长".repeat(81)).is_err());

    store.unbind(&key).unwrap();
    assert!(store.accounts(Some("uid-1")).is_empty());
    assert_eq!(
        store.snapshot(&key).unwrap_err(),
        PlatformError::AccountNotFound
    );
    // 解绑后重新导入需要显式 rebind。
    assert_eq!(store.save_credentials(&creds, false).unwrap(), None);
    assert!(store.save_credentials(&creds, true).unwrap().is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_rebuilds_missing_meta_without_rewriting_secret() {
    let dir = scratch("rebuild-meta");
    let store = AccountStore::new(dir.clone());
    let creds = Credentials {
        uid: "uid-meta".into(),
        nickname: "重建".into(),
        detail: String::new(),
        token: sample_jwt("uid-meta", "重建"),
        refresh_token: None,
        exp: None,
    };
    store.save_credentials(&creds, true).unwrap();
    let secret_path = dir.join("accounts").join("uid-meta.dpapi");
    let meta_path = dir.join("accounts").join("uid-meta.json");
    let sealed_before = fs::read(&secret_path).unwrap();
    fs::remove_file(&meta_path).unwrap();
    assert!(store.accounts(None).is_empty());

    let key = store.save_credentials(&creds, true).unwrap().unwrap();
    assert_eq!(key, "uid-meta");
    assert!(meta_path.is_file());
    // 密文没有变化时不重写快照文件（也不产生多余备份）。
    assert_eq!(fs::read(&secret_path).unwrap(), sealed_before);
    assert_eq!(fs::read_dir(dir.join("accounts")).unwrap().count(), 2);
    let listed = store.accounts(Some("uid-meta"));
    assert_eq!(listed.len(), 1);
    assert!(listed[0].current);
    assert_eq!(store.snapshot("uid-meta").unwrap(), creds);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn update_creates_backup_and_missing_store_is_empty() {
    let dir = scratch("backup");
    let missing = AccountStore::new(dir.join("absent"));
    assert!(missing.accounts(None).is_empty());
    assert!(missing.export_text().unwrap().contains(EXPORT_FORMAT));

    let store = AccountStore::new(dir.clone());
    let mut creds = Credentials {
        uid: "uid-2".into(),
        nickname: "甲".into(),
        detail: String::new(),
        token: sample_jwt("uid-2", "甲"),
        refresh_token: None,
        exp: None,
    };
    store.save_credentials(&creds, true).unwrap();
    creds.token = sample_jwt("uid-2", "新");
    store.save_credentials(&creds, true).unwrap();
    let secret_path = dir.join("accounts").join("uid-2.dpapi");
    let backup = backup_slot(&secret_path, 1);
    assert!(backup.is_file());
    assert_eq!(store.snapshot("uid-2").unwrap(), creds);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_and_import_roundtrip_between_stores() {
    let dir = scratch("export");
    let source = AccountStore::new(dir.join("a"));
    let creds = Credentials {
        uid: "uid-3".into(),
        nickname: "乙".into(),
        detail: "a***b@example.com".into(),
        token: sample_jwt("uid-3", "乙"),
        refresh_token: Some("fixture-refresh".into()),
        exp: Some(4_102_444_800),
    };
    source.save_credentials(&creds, true).unwrap();
    let text = source.export_text().unwrap();
    assert!(text.contains(EXPORT_FORMAT));

    let target = AccountStore::new(dir.join("b"));
    assert_eq!(target.import_text(&text).unwrap(), 1);
    assert_eq!(target.snapshot("uid-3").unwrap(), creds);
    assert_eq!(target.import_text(&text).unwrap(), 0);
    assert!(target.import_text("not json").is_err());
    assert!(
        target
            .import_text(r#"{"format":"other","version":1,"accounts":[]}"#)
            .is_err()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_metadata_and_snapshot_do_not_panic() {
    let dir = scratch("corrupt");
    let store = AccountStore::new(dir.clone());
    let accounts_dir = dir.join("accounts");
    fs::create_dir_all(&accounts_dir).unwrap();
    fs::write(accounts_dir.join("broken.json"), b"{").unwrap();
    fs::write(
        accounts_dir.join("orphan.json"),
        br#"{"key":"orphan","uid":"u","label":"x"}"#,
    )
    .unwrap();
    assert!(
        store.accounts(None).is_empty() || store.accounts(None).iter().all(|a| a.id == "orphan")
    );
    // 元数据存在但密文缺失：列表仍可返回（不 panic），快照读取给出短句。
    assert!(store.snapshot("orphan").is_err());
    let _ = fs::remove_dir_all(&dir);
}
