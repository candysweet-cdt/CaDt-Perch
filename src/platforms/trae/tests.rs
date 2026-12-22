use super::{
    Trae,
    api::{
        ClaimReply, CreditsReply, StatusReply, interpret_claim, interpret_credits, interpret_status,
    },
    guide, identity,
    identity::{LiveAccount, Origin},
    paths::{self, Locations},
    store::{self, AccountStore},
};
use crate::core::{
    crypto,
    model::{AccountSource, CheckinState, ClaimOutcome, CreditsState, Edition},
    platform::{Platform, PlatformError},
    process::ProcessInfo,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-trae-{name}-{}-{}",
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

fn test_locations(root: &Path) -> Locations {
    Locations::for_test(
        root.join("roaming"),
        root.join("local"),
        root.join("home"),
        root.join("state"),
    )
}

fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn synthetic_jwt(claims: serde_json::Value) -> String {
    let header = crypto::base64url_encode(br#"{"alg":"none"}"#);
    let payload = crypto::base64url_encode(claims.to_string().as_bytes());
    format!("{header}.{payload}.fixture-signature")
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn synthetic_live(uid: &str, token: &str) -> LiveAccount {
    LiveAccount {
        uid: uid.to_owned(),
        token: token.to_owned(),
        refresh_token: Some("fixture-refresh".into()),
        device_id: Some("144812348571".into()),
        nickname: Some("合成昵称".into()),
        phone: Some("13812345678".into()),
        email: Some("bob@example.com".into()),
        origin: Origin::Cli,
        raw_storage: None,
    }
}

#[test]
fn cli_auth_import_masks_contact_and_stores_encrypted_snapshot() {
    let dir = TempDir::new("cli-import");
    let locations = test_locations(&dir.0);
    let token = synthetic_jwt(serde_json::json!({
        "sub": "uid-fixture-1",
        "name": "合成用户",
        "email": "alice@example.com"
    }));
    let auth = serde_json::json!({
        "access_token": token,
        "refresh_token": "fixture-refresh"
    });
    write_file(
        &locations
            .home
            .join(".trae-cn")
            .join("cli")
            .join("auth.json"),
        &auth.to_string(),
    );

    let mut trae = Trae::from_locations(locations.clone());
    let account = trae.import_current().unwrap();
    assert_eq!(account.id, "uid-fixture-1");
    assert_eq!(account.label, "合成用户");
    assert!(account.detail.contains('*'));
    assert!(account.detail.contains('@'));
    assert!(!account.detail.contains("alice@example.com"));
    assert!(account.current);
    assert_eq!(account.source, AccountSource::Desktop);

    let listed = trae.accounts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, account.id);

    let secret = fs::read(locations.accounts_dir().join("uid-fixture-1.dpapi")).unwrap();
    assert!(!contains_bytes(&secret, token.as_bytes()));
    let meta = fs::read_to_string(locations.accounts_dir().join("uid-fixture-1.json")).unwrap();
    assert!(!meta.contains(&token));
    assert!(!meta.contains("alice@example.com"));

    // 未核到余额接口：对不存在账号不发起网络请求，直接返回账号不存在。
    assert_eq!(
        trae.refresh_credits("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );

    trae.remove("uid-fixture-1").unwrap();
    assert!(trae.accounts().unwrap().is_empty());
    assert!(
        !locations
            .accounts_dir()
            .join("uid-fixture-1.dpapi")
            .exists()
    );

    // 解绑后显式重新导入可以重新绑定。
    let rebound = trae.import_current().unwrap();
    assert_eq!(rebound.id, "uid-fixture-1");
    assert_eq!(trae.accounts().unwrap().len(), 1);
}

#[test]
fn encrypted_desktop_storage_degrades_without_fabricating_identity() {
    let dir = TempDir::new("encrypted-storage");
    let locations = test_locations(&dir.0);
    let storage_path = locations
        .roaming
        .join("Trae CN")
        .join("User")
        .join("globalStorage")
        .join("storage.json");
    let fixture = serde_json::json!({
        "iCubeAuthInfo://icube-dc:144812348571": {"privateKeyPEM": "fixture", "publicKeyPEM": "fixture"},
        "iCubeAuthInfo://icube.cloudide": "dGMHEA-fixture-encrypted-envelope",
        "iCubeAuthInfo://usertag": {"userId": "cn"}
    });
    write_file(&storage_path, &fixture.to_string());

    let parsed = identity::parse_storage(&fs::read(&storage_path).unwrap());
    assert_eq!(parsed.device_id.as_deref(), Some("144812348571"));
    assert!(parsed.account.is_none());

    let mut trae = Trae::from_locations(locations.clone());
    assert!(trae.accounts().unwrap().is_empty());
    match trae.import_current().unwrap_err() {
        PlatformError::Message(message) => {
            assert!(
                message.contains("加密")
                    || message.contains("无法读取")
                    || message.contains("不解析")
            );
            assert!(!message.contains("fixture-encrypted-envelope"));
            assert!(!message.contains("144812348571"));
        }
        other => panic!("unexpected import error: {other:?}"),
    }
}

#[test]
fn storage_with_readable_token_is_imported_with_device_and_raw_bytes() {
    let dir = TempDir::new("readable-storage");
    let locations = test_locations(&dir.0);
    let token = synthetic_jwt(serde_json::json!({"sub": "u-storage", "name": "桌面合成"}));
    let storage_path = locations
        .roaming
        .join("TRAE SOLO CN")
        .join("User")
        .join("globalStorage")
        .join("storage.json");
    let fixture = serde_json::json!({
        "iCubeAuthInfo://icube-dc:144812348571": {"privateKeyPEM": "fixture"},
        "iCubeAuthInfo://icube.cloudide": {"token": token, "refreshToken": "fixture-refresh"}
    });
    let raw = fixture.to_string();
    write_file(&storage_path, &raw);

    let mut trae = Trae::from_locations(locations.clone());
    let account = trae.import_current().unwrap();
    assert_eq!(account.id, "u-storage");
    assert_eq!(account.label, "桌面合成");
    assert!(account.detail.starts_with("ID "));

    let creds = trae.store.saved_credentials("u-storage").unwrap();
    assert_eq!(creds.device_id.as_deref(), Some("144812348571"));
    assert_eq!(creds.origin.as_deref(), Some("storage"));
    let encoded = creds.raw_storage.as_deref().expect("raw storage saved");
    assert_eq!(crypto::base64_decode(encoded).unwrap(), raw.as_bytes());
    assert!(!creds.token.is_empty());
}

#[test]
fn device_id_extraction_rejects_ambiguous_or_invalid_values() {
    let single = serde_json::json!({"iCubeAuthInfo://icube-dc:144812348571": {}});
    assert_eq!(
        identity::parse_storage(single.to_string().as_bytes())
            .device_id
            .as_deref(),
        Some("144812348571")
    );
    let ambiguous = serde_json::json!({
        "iCubeAuthInfo://icube-dc:111111111111": {},
        "iCubeAuthInfo://icube-dc:222222222222": {}
    });
    assert!(
        identity::parse_storage(ambiguous.to_string().as_bytes())
            .device_id
            .is_none()
    );
    let invalid = serde_json::json!({"iCubeAuthInfo://icube-dc:bad device": {}});
    assert!(
        identity::parse_storage(invalid.to_string().as_bytes())
            .device_id
            .is_none()
    );
    let bad_json = identity::parse_storage(b"not json");
    assert!(bad_json.device_id.is_none() && bad_json.account.is_none());
}

#[test]
fn api_status_classification_covers_states_and_ignores_reward_amount() {
    assert_eq!(
        interpret_status(
            200,
            br#"{"code":0,"enable":true,"checked_in":true,"credits":100}"#
        ),
        StatusReply::Claimed
    );
    assert_eq!(
        interpret_status(
            200,
            br#"{"code":0,"enable":true,"checked_in":false,"credits":100}"#
        ),
        StatusReply::Available
    );
    assert_eq!(
        interpret_status(
            200,
            br#"{"code":0,"enable":true,"checked_in":false,"credits":99999}"#
        ),
        StatusReply::Available
    );
    assert_eq!(
        interpret_status(200, br#"{"enable":false,"checked_in":false}"#),
        StatusReply::Disabled
    );
    assert_eq!(
        interpret_status(200, br#"{"code":0,"checked_in":true}"#),
        StatusReply::Claimed
    );
    assert_eq!(
        interpret_status(200, br#"{"code":0,"enable":true}"#),
        StatusReply::Unavailable
    );
    assert_eq!(
        interpret_status(200, br#"{"code":7,"enable":true,"checked_in":false}"#),
        StatusReply::Unavailable
    );
    assert_eq!(
        interpret_status(
            200,
            br#"{"code":"0","data":{"enable":true,"checked_in":false}}"#
        ),
        StatusReply::Available
    );
    assert_eq!(interpret_status(401, b""), StatusReply::NeedsLogin);
    assert_eq!(interpret_status(403, b""), StatusReply::NeedsLogin);
    assert_eq!(interpret_status(429, b""), StatusReply::RateLimited);
    assert_eq!(interpret_status(500, b"oops"), StatusReply::Unavailable);
    assert_eq!(interpret_status(200, b""), StatusReply::Unavailable);
    assert_eq!(interpret_status(200, b"not json"), StatusReply::Unavailable);
}

#[test]
fn api_credits_classification_sums_general_packs_and_rejects_missing_numbers() {
    let body = br#"{
        "code": 0,
        "user_entitlement_pack_list": [
            {"entitlement_base_info": {"available_endpoint": 0, "quota": {"credits_limit": 2500.0}}, "usage": {"credits_amount": 1200.0}},
            {"entitlement_base_info": {"available_endpoint": 1, "quota": {"credits_limit": 500.0}}, "usage": {"credits_amount": 100.0}},
            {"entitlement_base_info": {"quota": {"credits_limit": "10"}}, "usage": {"credits_amount": "0"}}
        ]
    }"#;
    assert_eq!(interpret_credits(200, body), CreditsReply::Ready(1310.0));

    let zero = br#"{"code":0,"user_entitlement_pack_list":[
        {"entitlement_base_info":{"quota":{"credits_limit":5}},"usage":{"credits_amount":5}}
    ]}"#;
    assert_eq!(interpret_credits(200, zero), CreditsReply::Ready(0.0));

    let missing = br#"{"code":0,"user_entitlement_pack_list":[
        {"entitlement_base_info":{"quota":{}},"usage":{}}
    ]}"#;
    assert_eq!(interpret_credits(200, missing), CreditsReply::Unavailable);
    assert_eq!(
        interpret_credits(200, br#"{"code":0,"user_entitlement_pack_list":[]}"#),
        CreditsReply::Unavailable
    );
    assert_eq!(
        interpret_credits(
            200,
            br#"{"code":0,"data":{"user_entitlement_pack_list":[
            {"entitlement_base_info":{"quota":{"credits_limit":20}},"usage":{"credits_amount":4}}
        ]}}"#
        ),
        CreditsReply::Ready(16.0)
    );
    assert_eq!(
        interpret_credits(200, br#"{"code":401,"message":"login"}"#),
        CreditsReply::NeedsLogin
    );
    assert_eq!(
        interpret_credits(200, br#"{"code":9,"message":"fail"}"#),
        CreditsReply::Unavailable
    );
    assert_eq!(interpret_credits(401, b""), CreditsReply::NeedsLogin);
    assert_eq!(interpret_credits(403, b""), CreditsReply::NeedsLogin);
    assert_eq!(interpret_credits(429, b""), CreditsReply::RateLimited);
    assert_eq!(interpret_credits(500, b"oops"), CreditsReply::Unavailable);
    assert_eq!(interpret_credits(200, b""), CreditsReply::Unavailable);
    assert_eq!(interpret_credits(200, b"bad"), CreditsReply::Unavailable);
}

#[test]
fn api_claim_classification_covers_success_device_limit_and_failures() {
    // 只有 code:0 的空响应不构成成功证据，不能当作已领取。
    assert_eq!(
        interpret_claim(200, br#"{"code":0}"#),
        ClaimReply::Unavailable
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"checked_in":false}"#),
        ClaimReply::Unavailable
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"message":"success"}"#),
        ClaimReply::Claimed
    );
    assert_eq!(
        interpret_claim(
            200,
            br#"{"code":"0","enable":true,"checked_in":true,"credits":42}"#
        ),
        ClaimReply::Claimed
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"success":true}"#),
        ClaimReply::Claimed
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"data":{"credits":100}}"#),
        ClaimReply::Claimed
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"data":{"checked_in":true}}"#),
        ClaimReply::Claimed
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":9074}"#),
        ClaimReply::DeviceLimit
    );
    assert_eq!(
        interpret_claim(
            200,
            br#"{"code":123,"message":"\u672c\u8bbe\u5907\u4eca\u65e5\u5df2\u7b7e\u5230"}"#
        ),
        ClaimReply::DeviceLimit
    );
    assert_eq!(
        interpret_claim(400, br#"{"code":9074,"msg":"device limit"}"#),
        ClaimReply::DeviceLimit
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":0,"enable":false}"#),
        ClaimReply::NotAvailable
    );
    assert_eq!(
        interpret_claim(200, br#"{"code":5,"message":"\u5df2\u9886\u53d6"}"#),
        ClaimReply::AlreadyClaimed
    );
    assert_eq!(interpret_claim(200, br#"{}"#), ClaimReply::Unavailable);
    assert_eq!(interpret_claim(200, b""), ClaimReply::Unavailable);
    assert_eq!(interpret_claim(200, b"bad"), ClaimReply::Unavailable);
    assert_eq!(interpret_claim(401, b""), ClaimReply::NeedsLogin);
    assert_eq!(interpret_claim(429, b""), ClaimReply::RateLimited);
}

#[test]
fn store_roundtrip_backup_rename_export_import_and_unbind() {
    let dir = TempDir::new("store");
    let locations = test_locations(&dir.0);
    let store = AccountStore::new(locations.clone());
    let first_token = synthetic_jwt(serde_json::json!({"sub": "user-1"}));
    let first = synthetic_live("user-1", &first_token);

    assert_eq!(
        store.save_live(&first, false).unwrap().as_deref(),
        Some("user-1")
    );
    let entries = store.entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].label, "合成昵称");
    assert!(entries[0].detail.contains('*'));
    assert!(!entries[0].detail.contains("bob@example.com"));
    assert!(!entries[0].detail.contains("13812345678"));
    assert!(!entries[0].current);
    assert_eq!(entries[0].source, AccountSource::Desktop);

    let secret_path = locations.accounts_dir().join("user-1.dpapi");
    let meta_path = locations.accounts_dir().join("user-1.json");
    let secret = fs::read(&secret_path).unwrap();
    assert!(!contains_bytes(&secret, first_token.as_bytes()));
    assert!(
        !fs::read_to_string(&meta_path)
            .unwrap()
            .contains(&first_token)
    );

    // 同一快照重复保存不轮转备份；内容变化时覆盖前留备份。
    assert!(!locations.accounts_dir().join("user-1.dpapi.1.bak").exists());
    store.save_live(&first, false).unwrap();
    assert!(!locations.accounts_dir().join("user-1.dpapi.1.bak").exists());

    let second_token = synthetic_jwt(serde_json::json!({"sub": "user-1", "v": 2}));
    let second = synthetic_live("user-1", &second_token);
    store.save_live(&second, false).unwrap();
    assert!(locations.accounts_dir().join("user-1.dpapi.1.bak").exists());
    assert_eq!(
        store.saved_credentials("user-1").unwrap().token,
        second_token
    );

    store.rename("user-1", "新别名").unwrap();
    assert_eq!(store.entries().unwrap()[0].label, "新别名");
    assert!(store.rename("user-1", "  ").is_err());
    assert!(store.rename("user-1", &"字".repeat(81)).is_err());
    assert_eq!(store.entries().unwrap()[0].label, "新别名");

    let exported = store.export_accounts().unwrap();
    let doc: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(doc["platform"], "trae-cn");
    assert_eq!(doc["version"], 1);
    assert_eq!(doc["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(
        doc["accounts"][0]["credentials"]["token"].as_str(),
        Some(second_token.as_str())
    );

    let other_dir = TempDir::new("store-import");
    let other_store = AccountStore::new(test_locations(&other_dir.0));
    assert_eq!(other_store.import_accounts(&exported).unwrap(), 1);
    let imported = other_store.entries().unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].label, "新别名");
    assert_eq!(
        other_store.saved_credentials("user-1").unwrap().token,
        second_token
    );

    let before = other_store.entries().unwrap().len();
    assert!(other_store.import_accounts("not json").is_err());
    assert!(other_store.import_accounts("[]").is_err());
    assert!(
        other_store
            .import_accounts(r#"{"platform":"qoder","accounts":[]}"#)
            .is_err()
    );
    let bad_row = r#"{"platform":"trae-cn","version":1,"accounts":[{"credentials":{"v":1,"uid":"x","token":""}}]}"#;
    let error = other_store.import_accounts(bad_row).unwrap_err();
    assert!(!error.to_string().contains("fixture"));
    assert_eq!(other_store.entries().unwrap().len(), before);

    other_store.unbind("user-1").unwrap();
    assert!(other_store.entries().unwrap().is_empty());
    assert!(
        !other_dir
            .0
            .join("state")
            .join("accounts")
            .join("user-1.dpapi")
            .exists()
    );
    assert_eq!(other_store.import_accounts(&exported).unwrap(), 1);
    assert_eq!(other_store.entries().unwrap().len(), 1);
}

#[test]
fn install_discovery_handles_new_and_legacy_layouts() {
    let dir = TempDir::new("install");
    let root = dir.0.join("Programs");
    write_file(
        &root
            .join("Trae CN")
            .join("resources")
            .join("app")
            .join("package.json"),
        r#"{"version":"1.107.1"}"#,
    );
    fs::write(root.join("Trae CN").join("Trae CN.exe"), b"fixture").unwrap();
    let install = paths::locate_in(&[], std::slice::from_ref(&root)).unwrap();
    assert_eq!(install.version, "1.107.1");
    assert_eq!(install.executable.file_name().unwrap(), "Trae CN.exe");

    let legacy_root = dir.0.join("LegacyPrograms");
    write_file(
        &legacy_root
            .join("TRAE SOLO CN")
            .join("resources")
            .join("app")
            .join("product.json"),
        r#"{"version":"1.106.0"}"#,
    );
    fs::write(
        legacy_root.join("TRAE SOLO CN").join("Trae.exe"),
        b"fixture",
    )
    .unwrap();
    let legacy = paths::locate_in(&[], &[legacy_root]).unwrap();
    assert_eq!(legacy.version, "1.106.0");

    let unknown_root = dir.0.join("Other");
    write_file(
        &unknown_root
            .join("Trae")
            .join("resources")
            .join("app")
            .join("package.json"),
        r#"{"version":"1.0.0"}"#,
    );
    fs::write(unknown_root.join("Trae").join("Trae.exe"), b"fixture").unwrap();
    assert!(paths::locate_in(&[], &[unknown_root]).is_none());

    let process = ProcessInfo {
        pid: 1,
        image_name: "Trae CN.exe".into(),
        executable: Some(install.executable.clone()),
    };
    assert_eq!(
        paths::locate_in(&[process], &[]).unwrap().version,
        "1.107.1"
    );

    let broken_root = dir.0.join("Broken");
    write_file(
        &broken_root
            .join("TraeWork CN")
            .join("resources")
            .join("app")
            .join("package.json"),
        r#"{"version":"not-a-version"}"#,
    );
    fs::write(broken_root.join("TraeWork CN").join("Trae.exe"), b"fixture").unwrap();
    let broken = paths::locate_in(&[], &[broken_root]).unwrap();
    assert!(broken.version.is_empty());
}

#[test]
fn paths_cover_legacy_directories_and_cli_auth_files() {
    let dir = TempDir::new("paths");
    let locations = test_locations(&dir.0);
    let storage = locations.storage_candidates();
    assert_eq!(storage.len(), 3);
    assert!(
        storage[0].ends_with(
            Path::new("Trae CN")
                .join("User")
                .join("globalStorage")
                .join("storage.json")
        )
    );
    assert!(
        storage[1].ends_with(
            Path::new("TRAE SOLO CN")
                .join("User")
                .join("globalStorage")
                .join("storage.json")
        )
    );
    assert!(
        storage[2].ends_with(
            Path::new("TraeWork CN")
                .join("User")
                .join("globalStorage")
                .join("storage.json")
        )
    );
    let cli = locations.cli_auth_candidates();
    assert_eq!(cli.len(), 2);
    assert!(cli[0].ends_with(Path::new(".trae-cn").join("cli").join("auth.json")));
    assert!(cli[1].ends_with(Path::new(".trae").join("cli").join("auth.json")));
    assert_eq!(
        locations.accounts_dir(),
        dir.0.join("state").join("accounts")
    );
}

#[test]
fn guide_rows_are_manual_and_do_not_hardcode_reward_amounts() {
    for edition in [Edition::China, Edition::International] {
        let rows = guide(edition);
        for (title, body) in rows {
            assert!(!title.is_empty());
            assert!(!body.is_empty());
            for forbidden in ["100", "200", "500", "已领取"] {
                assert!(!title.contains(forbidden));
                assert!(!body.contains(forbidden));
            }
        }
    }
    let china = guide(Edition::China);
    assert!(china.iter().any(|(_, body)| body.contains("签到")));
    assert!(super::GUIDE.contains("签到"));
    assert!(!super::GUIDE.contains("100"));
    assert!(super::DEVICE_LIMIT_NOTE.contains("同一设备"));
}

#[test]
fn missing_files_and_unknown_accounts_do_not_fabricate_success() {
    let dir = TempDir::new("missing");
    let mut trae = Trae::from_locations(test_locations(&dir.0));
    assert!(trae.accounts().unwrap().is_empty());
    assert_eq!(
        trae.import_current().unwrap_err(),
        PlatformError::NotLoggedIn
    );
    assert_eq!(
        trae.switch("missing").unwrap_err(),
        PlatformError::Unavailable
    );
    assert_eq!(
        trae.refresh_checkin("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        trae.refresh_credits("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        trae.claim_daily("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        trae.rename("missing", "x").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        trae.remove("missing").unwrap_err(),
        PlatformError::AccountNotFound
    );
    assert_eq!(
        trae.begin_add_account().unwrap_err(),
        PlatformError::Unavailable
    );
    assert!(matches!(
        Trae::new(Edition::International),
        Err(PlatformError::Unavailable)
    ));
}

#[test]
fn stored_snapshot_can_be_queried_without_network_and_unusual_uid_is_hashed() {
    let dir = TempDir::new("saved-login");
    let locations = test_locations(&dir.0);
    let store = AccountStore::new(locations);
    let key = store::key_for("a/b:c").unwrap();
    assert!(key.starts_with("identity-"));
    assert!(store::valid_key(&key));
    let token = synthetic_jwt(serde_json::json!({"sub": "a/b:c"}));
    let live = synthetic_live("a/b:c", &token);
    assert_eq!(
        store.save_live(&live, false).unwrap().as_deref(),
        Some(key.as_str())
    );
    let (saved_token, device) = store.saved_login(&key).unwrap();
    assert_eq!(saved_token, token);
    assert_eq!(device.as_deref(), Some("144812348571"));
    store.ensure_bound(&key).unwrap();
}

fn account_files(dir: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    let mut rows = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return rows;
    };
    for entry in entries {
        let entry = entry.unwrap();
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let meta = fs::metadata(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = fs::read(&path).unwrap();
        rows.push((name, bytes, meta.modified().unwrap()));
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows
}

#[test]
fn accounts_is_read_only_and_import_current_writes_snapshots_only_on_explicit_call() {
    let dir = TempDir::new("accounts-readonly");
    let locations = test_locations(&dir.0);
    let token = synthetic_jwt(serde_json::json!({"sub": "readonly-user"}));
    write_file(
        &locations
            .home
            .join(".trae-cn")
            .join("cli")
            .join("auth.json"),
        &serde_json::json!({"access_token": token}).to_string(),
    );

    let mut trae = Trae::from_locations(locations.clone());
    assert!(trae.accounts().unwrap().is_empty());
    assert!(!locations.accounts_dir().exists());

    let imported = trae.import_current().unwrap();
    assert_eq!(imported.id, "readonly-user");
    let before = account_files(&locations.accounts_dir());
    assert!(!before.is_empty());

    let listed = trae.accounts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "readonly-user");
    assert!(listed[0].current);

    let after = account_files(&locations.accounts_dir());
    assert_eq!(before, after);
    assert!(
        !locations
            .accounts_dir()
            .join("readonly-user.dpapi.1.bak")
            .exists()
    );
    assert!(
        !locations
            .accounts_dir()
            .join("readonly-user.json.1.bak")
            .exists()
    );
}

#[test]
fn cli_auth_does_not_inherit_desktop_device_id() {
    let dir = TempDir::new("cli-device");
    let locations = test_locations(&dir.0);
    let storage = serde_json::json!({
        "iCubeAuthInfo://icube-dc:144812348571": {"privateKeyPEM": "fixture"},
        "iCubeAuthInfo://icube.cloudide": "dGMHEA-fixture-encrypted-envelope"
    });
    write_file(
        &locations
            .roaming
            .join("Trae CN")
            .join("User")
            .join("globalStorage")
            .join("storage.json"),
        &storage.to_string(),
    );
    let token = synthetic_jwt(serde_json::json!({"sub": "cli-user"}));
    let cli_path = locations
        .home
        .join(".trae-cn")
        .join("cli")
        .join("auth.json");
    write_file(
        &cli_path,
        &serde_json::json!({"access_token": token}).to_string(),
    );
    match identity::live_lookup(&locations) {
        identity::LiveLookup::Found(account) => {
            assert_eq!(account.origin, Origin::Cli);
            assert!(account.device_id.is_none());
        }
        _ => panic!("expected readable CLI identity"),
    }

    write_file(
        &cli_path,
        &serde_json::json!({"access_token": token, "device_id": "cli-device-01"}).to_string(),
    );
    match identity::live_lookup(&locations) {
        identity::LiveLookup::Found(account) => {
            assert_eq!(account.origin, Origin::Cli);
            assert_eq!(account.device_id.as_deref(), Some("cli-device-01"));
        }
        _ => panic!("expected readable CLI identity with explicit device"),
    }

    // 导入保存的快照也不带桌面端设备号。
    write_file(
        &cli_path,
        &serde_json::json!({"access_token": token}).to_string(),
    );
    let mut trae = Trae::from_locations(locations);
    trae.import_current().unwrap();
    let creds = trae.store.saved_credentials("cli-user").unwrap();
    assert!(creds.device_id.is_none());
}

#[test]
fn adapter_maps_status_claim_and_device_limit_without_network() {
    let dir = TempDir::new("adapter-behavior");
    let locations = test_locations(&dir.0);
    let key = {
        let trae = Trae::from_locations(locations.clone());
        let token = synthetic_jwt(serde_json::json!({"sub": "behavior-user"}));
        let live = synthetic_live("behavior-user", &token);
        trae.store.save_live(&live, false).unwrap().unwrap()
    };
    assert_eq!(key, "behavior-user");
    let fixture = |status, claim, credits| {
        Trae::from_locations(locations.clone()).with_api_fixture(status, claim, credits)
    };

    // 未开启：签到不可用，领取跳过，不报成功。
    let mut trae = fixture(
        StatusReply::Disabled,
        ClaimReply::Claimed,
        CreditsReply::Unavailable,
    );
    assert_eq!(
        trae.refresh_checkin(&key).unwrap(),
        CheckinState::Unavailable
    );
    assert_eq!(trae.claim_daily(&key).unwrap(), ClaimOutcome::NotAvailable);

    // 已签：状态已领，领取直接 AlreadyClaimed（fixture 的 claim=Claimed 若被误用会暴露）。
    let mut trae = fixture(
        StatusReply::Claimed,
        ClaimReply::Claimed,
        CreditsReply::Unavailable,
    );
    assert_eq!(trae.refresh_checkin(&key).unwrap(), CheckinState::Claimed);
    assert_eq!(
        trae.claim_daily(&key).unwrap(),
        ClaimOutcome::AlreadyClaimed
    );

    // 可领：状态可领；领取成功。
    let mut trae = fixture(
        StatusReply::Available,
        ClaimReply::Claimed,
        CreditsReply::Unavailable,
    );
    assert_eq!(trae.refresh_checkin(&key).unwrap(), CheckinState::Available);
    assert_eq!(trae.claim_daily(&key).unwrap(), ClaimOutcome::Claimed);

    // 可领但设备已有限制：返回说明，绝不映射成 Claimed/AlreadyClaimed。
    let mut trae = fixture(
        StatusReply::Available,
        ClaimReply::DeviceLimit,
        CreditsReply::Unavailable,
    );
    assert_eq!(trae.refresh_checkin(&key).unwrap(), CheckinState::Available);
    match trae.claim_daily(&key) {
        Err(PlatformError::Message(message)) => {
            assert!(message.contains("同一设备"));
            assert!(!message.contains("已成功"));
        }
        other => panic!("DeviceLimit must not become a claimed outcome: {other:?}"),
    }

    // 可领但回执无法确认：返回 Unavailable，不当作已领。
    let mut trae = fixture(
        StatusReply::Available,
        ClaimReply::Unavailable,
        CreditsReply::Unavailable,
    );
    assert_eq!(
        trae.claim_daily(&key).unwrap_err(),
        PlatformError::Unavailable
    );

    // 可领但回执重复领取：AlreadyClaimed。
    let mut trae = fixture(
        StatusReply::Available,
        ClaimReply::AlreadyClaimed,
        CreditsReply::Unavailable,
    );
    assert_eq!(
        trae.claim_daily(&key).unwrap(),
        ClaimOutcome::AlreadyClaimed
    );

    // 状态 401 / 429 / 不可用映射。
    let mut trae = fixture(
        StatusReply::NeedsLogin,
        ClaimReply::Unavailable,
        CreditsReply::NeedsLogin,
    );
    assert_eq!(
        trae.refresh_checkin(&key).unwrap(),
        CheckinState::Unavailable
    );
    assert_eq!(
        trae.claim_daily(&key).unwrap_err(),
        PlatformError::NotLoggedIn
    );
    match trae.refresh_credits(&key).unwrap() {
        CreditsState::NeedsLogin => {}
        other => panic!("unexpected credits state: {other:?}"),
    }

    let mut trae = fixture(
        StatusReply::RateLimited,
        ClaimReply::RateLimited,
        CreditsReply::RateLimited,
    );
    assert_eq!(
        trae.refresh_checkin(&key).unwrap(),
        CheckinState::Unavailable
    );
    assert_eq!(
        trae.claim_daily(&key).unwrap_err(),
        PlatformError::RateLimited
    );
    match trae.refresh_credits(&key).unwrap() {
        CreditsState::Unavailable(reason) => assert!(reason.contains("频繁")),
        other => panic!("unexpected credits state: {other:?}"),
    }

    let mut trae = fixture(
        StatusReply::Unavailable,
        ClaimReply::Unavailable,
        CreditsReply::Unavailable,
    );
    assert_eq!(
        trae.refresh_checkin(&key).unwrap(),
        CheckinState::Unavailable
    );
    assert_eq!(
        trae.claim_daily(&key).unwrap_err(),
        PlatformError::Unavailable
    );

    // 余额映射：0 才是 0；不可用不伪装 0。
    let mut trae = fixture(
        StatusReply::Unavailable,
        ClaimReply::Unavailable,
        CreditsReply::Ready(0.0),
    );
    match trae.refresh_credits(&key).unwrap() {
        CreditsState::Ready(credits) => {
            assert_eq!(credits.total, 0.0);
            assert!(!credits.unlimited);
        }
        other => panic!("unexpected credits state: {other:?}"),
    }
    let mut trae = fixture(
        StatusReply::Unavailable,
        ClaimReply::Unavailable,
        CreditsReply::Ready(12.5),
    );
    match trae.refresh_credits(&key).unwrap() {
        CreditsState::Ready(credits) => assert_eq!(credits.total, 12.5),
        other => panic!("unexpected credits state: {other:?}"),
    }
    let mut trae = fixture(
        StatusReply::Unavailable,
        ClaimReply::Unavailable,
        CreditsReply::Unavailable,
    );
    match trae.refresh_credits(&key).unwrap() {
        CreditsState::Unavailable(reason) => assert!(!reason.is_empty()),
        other => panic!("unexpected credits state: {other:?}"),
    }

    // 快照缺失（token 不可读）：不能把状态/领取/余额当作成功。
    let broken_dir = TempDir::new("adapter-broken");
    let broken_locations = test_locations(&broken_dir.0);
    let broken_trae = Trae::from_locations(broken_locations.clone());
    let token = synthetic_jwt(serde_json::json!({"sub": "broken-user"}));
    let live = synthetic_live("broken-user", &token);
    broken_trae.store.save_live(&live, false).unwrap();
    fs::remove_file(broken_locations.accounts_dir().join("broken-user.dpapi")).unwrap();
    let mut broken = Trae::from_locations(broken_locations).with_api_fixture(
        StatusReply::Claimed,
        ClaimReply::Claimed,
        CreditsReply::Ready(9.0),
    );
    assert!(broken.refresh_checkin("broken-user").is_err());
    assert!(broken.claim_daily("broken-user").is_err());
    match broken.refresh_credits("broken-user").unwrap() {
        CreditsState::Unavailable(_) => {}
        other => panic!("unexpected credits state: {other:?}"),
    }
}
