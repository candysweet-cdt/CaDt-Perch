//! 合成夹具：临时目录 + 本地加密凭据，不接触真实 ZCode 登录、进程或凭据管理器。

use super::*;
use crate::core::crypto;
use serde_json::{Value, json};
use std::{
    fs,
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
            "cadt-perch-zcode-{name}-{}",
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

const SECRET: &str = "cadt-perch-fixture-zcode-secret";

fn seal(plain: &str) -> String {
    let key = crypto::sha256(SECRET.as_bytes()).unwrap();
    let fingerprint = crypto::hex_lower(&crypto::sha256(&key).unwrap())[..24].to_string();
    let nonce: [u8; 12] = crypto::random_bytes(12).unwrap().try_into().unwrap();
    let (cipher, tag) = crypto::aes256_gcm_seal(&key, &nonce, plain.as_bytes()).unwrap();
    format!(
        "enc:v2:env:{fingerprint}:{}.{}.{}",
        crypto::base64url_encode(&nonce),
        crypto::base64url_encode(&tag),
        crypto::base64url_encode(&cipher)
    )
}

fn credentials_for(provider: &str, uid: &str, token: &str, name: &str, email: &str) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("oauth:active_provider".into(), json!(seal(provider)));
    object.insert("zcodejwttoken".into(), json!(seal(token)));
    object.insert(
        format!("oauth:{provider}:access_token"),
        json!(seal(&format!("access-{token}"))),
    );
    object.insert(
        format!("oauth:{provider}:user_info"),
        json!(seal(
            &json!({"user_id": uid, "name": name, "email": email}).to_string()
        )),
    );
    object.insert("oauth:session_revision".into(), json!("1"));
    if provider == "zai_cn" {
        // 真实 Z.ai 中国站登录会附带 linked bigmodel 信息。
        object.insert(
            "oauth:linked_bigmodel".into(),
            json!(seal(
                r#"{"customerId":"linked-1","accessToken":"linked-token"}"#
            )),
        );
    }
    Value::Object(object)
}

fn credentials(uid: &str, token: &str, name: &str, email: &str) -> Value {
    credentials_for("zai_cn", uid, token, name, email)
}

fn write_setting(client: &ZCode, value: &Value) {
    let path = client.locations.setting();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn read_setting(client: &ZCode) -> Value {
    serde_json::from_slice(&fs::read(client.locations.setting()).unwrap()).unwrap()
}

fn fixture(name: &str, new_gen: bool) -> (ZCode, TempDir, Arc<AtomicUsize>) {
    let temp = TempDir::new(name);
    let home = temp.0.join("home");
    let data_dir = home.join(".zcode").join("v2");
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(data_dir.join("credential-secret"), SECRET).unwrap();
    if new_gen {
        fs::write(data_dir.join("provider_config.json"), b"{}").unwrap();
    }
    let locations = paths::Locations::test_locations(home, temp.0.join("state"), Edition::China);
    let launches = Arc::new(AtomicUsize::new(0));
    let install = paths::Install {
        root: temp.0.clone(),
        executable: temp.0.join("ZCode.exe"),
        version: "4.2.1".into(),
    };
    let mut client = ZCode::from_locations(locations);
    client.fixture = Some(Fixture {
        running: false,
        install: Some(install),
        launch_ok: true,
        launches: launches.clone(),
    });
    (client, temp, launches)
}

fn write_creds(client: &ZCode, value: &Value) {
    fs::create_dir_all(client.locations.credentials().parent().unwrap()).unwrap();
    fs::write(
        client.locations.credentials(),
        serde_json::to_vec_pretty(value).unwrap(),
    )
    .unwrap();
}

fn read_creds(client: &ZCode) -> Value {
    serde_json::from_slice(&fs::read(client.locations.credentials()).unwrap()).unwrap()
}

fn write_telemetry(client: &ZCode, mid: &str) {
    fs::write(
        client.locations.telemetry(),
        serde_json::to_vec(&json!({"deviceMid": mid, "lastDailyActiveDate": "2026-12-15"}))
            .unwrap(),
    )
    .unwrap();
}

fn read_telemetry(client: &ZCode) -> Value {
    serde_json::from_slice(&fs::read(client.locations.telemetry()).unwrap()).unwrap()
}

fn arms_file(client: &ZCode) -> PathBuf {
    client
        .locations
        .arms_store_dirs()
        .into_iter()
        .next()
        .map(|dir| dir.join("ZGVmYXVsdA.json"))
        .expect("appdata fixture")
}

fn write_arms(client: &ZCode, uid: &str, session: bool) {
    let path = arms_file(client);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut value = json!({"_arms_uid": uid, "other": 1});
    if session {
        value["_arms_session"] = json!("old-session");
    }
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn read_arms(client: &ZCode) -> Value {
    serde_json::from_slice(&fs::read(arms_file(client)).unwrap()).unwrap()
}

#[test]
fn per_account_device_mid_and_arms_uid_are_isolated_on_import_and_switch() {
    let (mut client, _temp, _launches) = fixture("ids", true);
    let creds_a = credentials("uid-a", "token-a", "合成甲", "a@example.com");
    let creds_b = credentials("uid-b", "token-b", "合成乙", "b@example.com");
    write_creds(&client, &creds_a);
    write_telemetry(&client, "mid-a");
    write_arms(&client, "uid_livea000000001", true);
    let a = client.import_current().expect("import a");

    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    write_arms(&client, "uid_liveb000000002", true);
    let b = client.import_current().expect("import b");
    let meta_a = client.store.test_meta(&a.id).unwrap();
    let meta_b = client.store.test_meta(&b.id).unwrap();
    assert_eq!(meta_a.device_mid.as_deref(), Some("mid-a"));
    assert_eq!(meta_b.device_mid.as_deref(), Some("mid-b"));
    assert_eq!(
        meta_a.virtual_arms_uid.as_deref(),
        Some("uid_livea000000001")
    );
    assert_eq!(
        meta_b.virtual_arms_uid.as_deref(),
        Some("uid_liveb000000002")
    );
    assert_ne!(meta_a.virtual_arms_uid, meta_b.virtual_arms_uid);

    // 当前 live 指向 B；切到 A 时凭据、telemetry deviceMid 与 ARMS uid 一起恢复。
    client.switch(&a.id).expect("switch a");
    assert_eq!(read_creds(&client), creds_a);
    assert_eq!(read_telemetry(&client)["deviceMid"], json!("mid-a"));
    let arms = read_arms(&client);
    assert_eq!(arms["_arms_uid"], json!("uid_livea000000001"));
    assert!(arms.get("_arms_session").is_none());
}

#[test]
fn live_arms_uid_already_owned_is_not_reused_by_another_account() {
    let (mut client, _temp, _launches) = fixture("arms-taken", true);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    write_arms(&client, "uid_shared00000001", false);
    let a = client.import_current().expect("import a");
    let uid_a = client
        .store
        .test_meta(&a.id)
        .unwrap()
        .virtual_arms_uid
        .unwrap();
    assert_eq!(uid_a, "uid_shared00000001");

    write_creds(
        &client,
        &credentials("uid-b", "token-b", "合成乙", "b@example.com"),
    );
    write_telemetry(&client, "mid-b");
    let b = client.import_current().expect("import b");
    let uid_b = client
        .store
        .test_meta(&b.id)
        .unwrap()
        .virtual_arms_uid
        .unwrap();
    assert_ne!(uid_a, uid_b);
    assert!(uid_b.starts_with("uid_"));
}

#[test]
fn invalid_arms_store_blocks_switch_and_restores_login_files() {
    let (mut client, _temp, launches) = fixture("arms-bad", true);
    let creds_a = credentials("uid-a", "token-a", "合成甲", "a@example.com");
    let creds_b = credentials("uid-b", "token-b", "合成乙", "b@example.com");
    write_creds(&client, &creds_a);
    write_telemetry(&client, "mid-a");
    write_arms(&client, "uid_a0000000000001", false);
    let a = client.import_current().expect("import a");
    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    write_arms(&client, "uid_b0000000000002", false);
    client.import_current().expect("import b");

    fs::write(arms_file(&client), b"{broken").unwrap();
    let error = client
        .switch(&a.id)
        .expect_err("must refuse malformed arms");
    assert!(error.to_string().contains("设备状态文件"), "{error}");
    assert_eq!(read_creds(&client), creds_b);
    assert_eq!(read_telemetry(&client)["deviceMid"], json!("mid-b"));
    assert_eq!(launches.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(arms_file(&client)).unwrap(), b"{broken");
}

#[test]
fn imports_decrypts_identity_and_switches_credentials_and_device_mid() {
    let (mut client, _temp, launches) = fixture("switch", true);
    let creds_a = credentials("uid-a", "token-a", "合成甲", "a@example.com");
    let creds_b = credentials("uid-b", "token-b", "合成乙", "b@example.com");
    write_creds(&client, &creds_a);
    write_telemetry(&client, "mid-a");

    let imported = client.import_current().expect("import a");
    assert_eq!(imported.label, "合成甲");
    assert_eq!(imported.detail, "a@example.com");
    assert_eq!(
        imported.auth_platform,
        Some(crate::core::model::AuthPlatform::ZaiCn)
    );
    assert!(imported.current);
    assert!(imported.id.starts_with("z-"));

    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    let imported_b = client.import_current().expect("import b");
    assert_eq!(imported_b.label, "合成乙");
    let accounts = client.accounts().expect("accounts");
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|a| a.id == imported.id && !a.current));
    assert!(accounts.iter().any(|a| a.id == imported_b.id && a.current));

    client.switch(&imported.id).expect("switch");
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    let live = read_creds(&client);
    assert_eq!(live, creds_a);
    assert_eq!(read_telemetry(&client)["deviceMid"], json!("mid-a"));
    let accounts = client.accounts().expect("after switch");
    assert!(accounts.iter().any(|a| a.id == imported.id && a.current));
    assert!(accounts.iter().any(|a| a.id == imported_b.id && !a.current));
    // 新代际不写 config.json。
    assert!(!client.locations.config().exists());
}

#[test]
fn old_generation_switches_config_and_clears_plan_cache() {
    let (mut client, _temp, _launches) = fixture("old-gen", false);
    let config_a = json!({"provider": {"builtin:bigmodel": {"enabled": true}}});
    let config_b = json!({"provider": {"builtin:zai": {"enabled": false}}});
    let creds_a = credentials("uid-a", "token-a", "合成甲", "a@example.com");
    let creds_b = credentials("uid-b", "token-b", "合成乙", "b@example.com");
    write_creds(&client, &creds_a);
    write_telemetry(&client, "mid-a");
    fs::write(
        client.locations.config(),
        serde_json::to_vec(&config_a).unwrap(),
    )
    .unwrap();
    let imported = client.import_current().expect("import a");

    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    fs::write(
        client.locations.config(),
        serde_json::to_vec(&config_b).unwrap(),
    )
    .unwrap();
    client.import_current().expect("import b");
    fs::write(client.locations.plan_cache(), b"{}").unwrap();

    client.switch(&imported.id).expect("switch");
    assert_eq!(read_creds(&client), creds_a);
    let config: Value =
        serde_json::from_slice(&fs::read(client.locations.config()).unwrap()).unwrap();
    assert_eq!(config, config_a);
    assert!(!client.locations.plan_cache().exists());
}

#[test]
fn auth_platform_badge_maps_each_login_entry() {
    use crate::core::model::AuthPlatform;
    for (provider, expected) in [
        ("zai_cn", AuthPlatform::ZaiCn),
        ("zai", AuthPlatform::Zai),
        ("bigmodel", AuthPlatform::BigModel),
    ] {
        let (mut client, _temp, _launches) = fixture(&format!("badge-{provider}"), true);
        write_creds(
            &client,
            &credentials_for(provider, "uid-x", "token-x", "合成账号", "x@example.com"),
        );
        write_telemetry(&client, "mid-x");
        let imported = client.import_current().expect("import");
        assert_eq!(imported.auth_platform, Some(expected));
        let accounts = client.accounts().expect("accounts");
        assert_eq!(accounts[0].auth_platform, Some(expected));
    }
    assert_eq!(AuthPlatform::Zai.label(), "Z.ai");
    assert_eq!(AuthPlatform::ZaiCn.label(), "Z.ai (CN)");
    assert_eq!(AuthPlatform::BigModel.label(), "BigModel");
    assert_eq!(AuthPlatform::Zai.family_domain(), "zai");
    assert_eq!(AuthPlatform::ZaiCn.family_domain(), "bigmodel");
    assert_eq!(AuthPlatform::BigModel.family_domain(), "bigmodel");
    assert_eq!(AuthPlatform::from_provider("unknown"), None);
}

#[test]
fn cross_platform_switch_aligns_provider_family_domain_and_preserves_settings() {
    let (mut client, _temp, launches) = fixture("cross-platform", true);
    let creds_a = credentials_for("zai_cn", "uid-a", "token-a", "中国站甲", "a@example.com");
    let creds_b = credentials_for("zai", "uid-b", "token-b", "国际站乙", "b@example.com");
    let creds_c = credentials_for(
        "bigmodel",
        "uid-c",
        "token-c",
        "BigModel丙",
        "c@example.com",
    );
    write_setting(
        &client,
        &json!({
            "providerFamilyDomain": "zai",
            "providerFamilyConnectionSelections": {
                "zai": {"kind": "individual-coding-plan"},
                "bigmodel": {"kind": "individual-coding-plan"}
            },
            "unrelatedSetting": true
        }),
    );
    write_creds(&client, &creds_a);
    let a = client.import_current().expect("import a");
    write_creds(&client, &creds_b);
    let b = client.import_current().expect("import b");
    write_creds(&client, &creds_c);
    let c = client.import_current().expect("import c");
    // 当前登录 C（BigModel）；将 setting 改回旧入口 zai，模拟跨入口切换前状态。
    write_setting(
        &client,
        &json!({
            "providerFamilyDomain": "zai",
            "providerFamilyConnectionSelections": {
                "zai": {"kind": "individual-coding-plan"},
                "bigmodel": {"kind": "individual-coding-plan"}
            },
            "unrelatedSetting": true
        }),
    );

    client.switch(&a.id).expect("switch to zai_cn");
    let setting = read_setting(&client);
    assert_eq!(setting["providerFamilyDomain"], json!("bigmodel"));
    assert_eq!(setting["providerFamilyDomainMigrated"], json!(true));
    assert!(setting["providerFamilyDomainUpdatedAt"].as_u64().is_some());
    assert_eq!(setting["unrelatedSetting"], json!(true));
    assert_eq!(
        setting["providerFamilyConnectionSelections"]["zai"]["kind"],
        json!("individual-coding-plan")
    );
    assert_eq!(read_creds(&client), creds_a);

    client.switch(&b.id).expect("switch to zai");
    let setting = read_setting(&client);
    assert_eq!(setting["providerFamilyDomain"], json!("zai"));
    assert_eq!(read_creds(&client), creds_b);

    client.switch(&c.id).expect("switch to bigmodel");
    let setting = read_setting(&client);
    assert_eq!(setting["providerFamilyDomain"], json!("bigmodel"));
    assert_eq!(read_creds(&client), creds_c);
    assert_eq!(launches.load(Ordering::SeqCst), 3);
}

#[test]
fn invalid_setting_json_blocks_cross_platform_switch_without_touching_login_files() {
    let (mut client, _temp, launches) = fixture("cross-bad-setting", true);
    let creds_a = credentials_for("zai_cn", "uid-a", "token-a", "中国站甲", "a@example.com");
    let creds_b = credentials_for("zai", "uid-b", "token-b", "国际站乙", "b@example.com");
    write_creds(&client, &creds_a);
    write_telemetry(&client, "mid-a");
    let a = client.import_current().expect("import a");
    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    client.import_current().expect("import b");
    let setting_path = client.locations.setting();
    fs::create_dir_all(setting_path.parent().unwrap()).unwrap();
    fs::write(&setting_path, b"{broken").unwrap();

    let error = client
        .switch(&a.id)
        .expect_err("malformed setting must block");
    assert!(error.to_string().contains("界面设置文件"), "{error}");
    assert_eq!(read_creds(&client), creds_b);
    assert_eq!(read_telemetry(&client)["deviceMid"], json!("mid-b"));
    assert_eq!(fs::read(&setting_path).unwrap(), b"{broken");
    assert_eq!(launches.load(Ordering::SeqCst), 0);
}

#[test]
fn refuses_to_write_while_client_is_running() {
    let (mut client, _temp, launches) = fixture("running", true);
    let creds_b = credentials("uid-b", "token-b", "合成乙", "b@example.com");
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    let imported = client.import_current().expect("import a");
    write_creds(&client, &creds_b);
    write_telemetry(&client, "mid-b");
    client.import_current().expect("import b");

    client.fixture.as_mut().unwrap().running = true;
    let error = client.switch(&imported.id).expect_err("must refuse");
    assert!(error.to_string().contains("正在运行"), "{error}");
    assert_eq!(read_creds(&client), creds_b);
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    // 用户确认关闭并切换：先关闭客户端，再写回账号 A 并启动。
    client
        .close_and_switch(&imported.id)
        .expect("close and switch");
    assert!(!client.fixture.as_ref().unwrap().running);
    let saved = client.store.saved_snapshot(&imported.id).unwrap();
    assert_eq!(read_creds(&client), saved.credentials);
    assert_ne!(read_creds(&client), creds_b);
    assert_eq!(launches.load(Ordering::SeqCst), 1);
}

#[test]
fn add_account_clears_login_and_keeps_backup_and_snapshot() {
    let (mut client, _temp, launches) = fixture("add", true);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    client.import_current().expect("import");

    client.begin_add_account().expect("begin add");
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(!client.locations.credentials().exists());
    assert!(client.locations.backup_file("credentials.json").is_file());
    let accounts = client.accounts().expect("accounts");
    assert_eq!(accounts.len(), 1);
    assert!(!accounts[0].current);
}

#[test]
fn close_and_add_account_closes_running_client_and_clears_login() {
    let (mut client, _temp, launches) = fixture("close-add", true);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    client.import_current().expect("import");

    client.fixture.as_mut().unwrap().running = true;
    let error = client.begin_add_account().expect_err("must refuse");
    assert!(error.to_string().contains("正在运行"), "{error}");
    assert!(client.locations.credentials().exists());
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    client.close_and_add_account().expect("close and add");
    assert!(!client.fixture.as_ref().unwrap().running);
    assert!(!client.locations.credentials().exists());
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert!(client.locations.backup_file("credentials.json").is_file());
    assert_eq!(client.accounts().expect("accounts").len(), 1);
}

#[test]
fn rename_and_unbind_do_not_resurrect_account() {
    let (mut client, _temp, _launches) = fixture("unbind", true);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    let imported = client.import_current().expect("import");
    client.rename(&imported.id, "工作号").expect("rename");
    assert_eq!(client.accounts().unwrap()[0].label, "工作号");

    client.remove(&imported.id).expect("unbind");
    // 客户端仍登录该账号：默认刷新会自动重新导入。
    let accounts = client.accounts().expect("auto reimport");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, imported.id);
    let rebound = client.import_current().expect("rebind");
    assert_eq!(rebound.id, imported.id);
}

#[test]
fn accounts_without_readable_identity_fall_back_to_content_key() {
    let (mut client, _temp, _launches) = fixture("anon", true);
    // 删除密钥文件，使身份无法解密；仍应能按内容哈希收录并切回。
    fs::remove_file(
        client
            .locations
            .credentials()
            .with_file_name("credential-secret"),
    )
    .unwrap();
    let opaque = json!({"zcodejwttoken": "opaque-token", "oauth:active_provider": "enc:v2:env:000000000000000000000000:aa.bb.cc"});
    write_creds(&client, &opaque);
    write_telemetry(&client, "mid-x");
    let imported = client.import_current().expect("import anonymous");
    assert!(imported.id.starts_with("cred-"));
    assert_eq!(imported.label, "ZCode 账号");
    write_creds(&client, &json!({"zcodejwttoken": "another-token"}));
    client.import_current().expect("import second");
    client.switch(&imported.id).expect("switch");
    assert_eq!(read_creds(&client), opaque);
}

#[test]
fn checkin_reports_claimed_when_server_balance_has_active_offer_plan() {
    let (mut client, _temp, _launches) = fixture("server-claimed", true);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "合成甲", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    let account = client.import_current().expect("import");
    // 模拟刚查完余额：服务端已有一笔生效中的一次性活动礼包，且活动投递已为空。
    client.balance_claimed = Some((account.id.clone(), true));
    client.offer_cache = Some((account.id.clone(), Instant::now(), Ok(Vec::new())));
    assert_eq!(
        client.refresh_checkin(&account.id),
        Ok(CheckinState::Claimed)
    );

    client.balance_claimed = Some((account.id.clone(), false));
    assert_eq!(
        client.refresh_checkin(&account.id),
        Ok(CheckinState::Unavailable)
    );
}

#[test]
fn guides_stay_fixed_official_pages() {
    let pages = [INSTALL_URL, LOGIN_URL, USAGE_URL, HELP_URL];
    for (page, slug) in pages
        .into_iter()
        .zip(["install", "configuration", "usage-stats", "qa"])
    {
        assert_eq!(page, format!("https://zcode.z.ai/cn/docs/{slug}"));
    }
    let steps = guide(Edition::China);
    assert!(steps[0].1.contains("退出登录"));
}

#[test]
fn custom_install_requires_matching_image_and_version_metadata() {
    use crate::core::process::ProcessInfo;
    fn process(executable: Option<&str>) -> ProcessInfo {
        ProcessInfo {
            pid: 42,
            image_name: "ZCode.exe".into(),
            executable: executable.map(PathBuf::from),
        }
    }
    let custom = r"D:\工具\ZCode\ZCODE.EXE";
    let other = process(Some(r"C:\Temp\ZCode.exe"));
    let processes = [other.clone(), other, process(Some(custom))];
    let result = detect::locate(&processes, [], |path| {
        Ok((path == Path::new(custom)).then(|| "4.2.1".into()))
    });
    assert_eq!(
        result,
        Ok(Installation {
            version: "4.2.1".into(),
            running: true
        })
    );
}

#[test]
fn moved_data_directory_imports_and_captures_next_login() {
    let (mut client, temp, _) = fixture("data-link", true);
    let data = client.locations.credentials().parent().unwrap().to_owned();
    let moved = temp.0.join("moved");
    fs::rename(&data, &moved).unwrap();
    crate::core::test_junction(&data, &moved);
    write_creds(
        &client,
        &credentials("uid-a", "token-a", "A", "a@example.com"),
    );
    write_telemetry(&client, "mid-a");
    let first = client.import_current().unwrap();
    client.begin_add_account().unwrap();
    assert!(!moved.join("credentials.json").exists());
    write_creds(
        &client,
        &credentials("uid-b", "token-b", "B", "b@example.com"),
    );
    let accounts = client.accounts().unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|a| a.current && a.id != first.id));
    client.switch(&first.id).unwrap();
    assert!(
        client
            .accounts()
            .unwrap()
            .iter()
            .any(|a| a.current && a.id == first.id)
    );
}

#[test]
fn redirected_login_ignores_stale_default_file_even_during_add() {
    let (mut client, temp, _) = fixture("redirect", true);
    let stale = client.locations.credentials();
    let first = credentials("first", "a", "A", "a@example.com");
    write_creds(&client, &first);
    client.import_current().unwrap();
    let root = temp.0.join("redirect");
    write_setting(&client, &json!({"dataBaseDir":root}));
    let loc = paths::Locations::test_locations(
        client.locations.home.clone(),
        temp.0.join("state"),
        Edition::China,
    );
    let mut redirected = ZCode::from_locations(loc);
    redirected.fixture = client.fixture.take();
    assert!(matches!(
        redirected.import_current(),
        Err(PlatformError::NotLoggedIn)
    ));
    write_creds(
        &redirected,
        &credentials("second", "b", "B", "b@example.com"),
    );
    fs::write(
        redirected
            .locations
            .credentials()
            .with_file_name("credential-secret"),
        SECRET,
    )
    .unwrap();
    assert_eq!(redirected.import_current().unwrap().label, "B");
    assert_eq!(redirected.accounts().unwrap().len(), 2);
    redirected.begin_add_account().unwrap();
    assert!(!redirected.locations.credentials().exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(stale).unwrap()).unwrap(),
        first
    );
}
