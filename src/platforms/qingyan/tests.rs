//! 智谱清言适配器的纯函数测试：JWT 解析、Cookie 行筛选、北京时间自然日、
//! 流水分类与账号库/导入一致性；全部使用合成夹具，不访问真实账号或网络。

use super::*;
use crate::core::{
    crypto,
    model::{AccountSource, CheckinState, CreditsState},
    platform::PlatformError,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cadt-perch-qingyan-{name}-{}-{}",
        std::process::id(),
        crypto::hex_lower(&crypto::random_bytes(6).unwrap())
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn jwt(payload: Value) -> String {
    let header = crypto::base64url_encode(br#"{"alg":"none","typ":"JWT"}"#);
    let body = crypto::base64url_encode(payload.to_string().as_bytes());
    format!("{header}.{body}.fixture-signature")
}

#[test]
fn jwt_extracts_uid_nickname_guest_and_expiry() {
    let token = jwt(json!({
        "sub": "uid-1001",
        "nickname": "合成用户",
        "email": "alice@example.com",
        "is_guest": false,
        "exp": 4_102_444_800u64
    }));
    let identity = identity::identify(&token, 1_800_000_000).unwrap();
    assert_eq!(identity.uid, "uid-1001");
    assert_eq!(identity.key, "uid-1001");
    assert_eq!(identity.nickname, "合成用户");
    assert_eq!(identity.detail, "alice@example.com");
    assert_eq!(identity.exp, Some(4_102_444_800));

    // uid 字段优先，其次才看 sub；数字 uid 也可用。
    let numeric = jwt(json!({"uid": 123456, "name": "数字"}));
    assert_eq!(identity::identify(&numeric, 1).unwrap().uid, "123456");

    let guest = jwt(json!({"sub": "uid-guest", "is_guest": true}));
    assert_eq!(
        identity::identify(&guest, 1).unwrap_err(),
        identity::IdentityError::Guest
    );
    let expired = jwt(json!({"sub": "uid-old", "exp": 100}));
    assert_eq!(
        identity::identify(&expired, 101).unwrap_err(),
        identity::IdentityError::Expired
    );
    let no_uid = jwt(json!({"nickname": "无标识"}));
    assert_eq!(
        identity::identify(&no_uid, 1).unwrap_err(),
        identity::IdentityError::MissingUid
    );
    assert_eq!(
        identity::identify("not-a-jwt", 1).unwrap_err(),
        identity::IdentityError::Malformed
    );
    assert_eq!(
        identity::identify("aaa.!!!.bbb", 1).unwrap_err(),
        identity::IdentityError::Malformed
    );
}

#[test]
fn unusual_uid_is_hashed_into_safe_key() {
    let key = identity::key_for("a/b:c").unwrap();
    assert!(key.starts_with("identity-"));
    assert!(key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    assert_eq!(identity::key_for("uid-1").unwrap(), "uid-1");
}

#[test]
fn cookie_rows_are_filtered_by_host_and_name() {
    use cookies::{CookieRow, select};
    let row = |host: &str, name: &str, value: &str, encrypted_len: usize| CookieRow {
        host: host.into(),
        name: name.into(),
        value: value.into(),
        encrypted_len,
    };
    let rows = vec![
        row("example.com", "chatglm_token", "wrong-host", 0),
        row(".chatglm.cn", "other_cookie", "ignored", 0),
        row(".chatglm.cn", "chatglm_token", "  token-a  ", 0),
        row("chatglm.cn", "chatglm_refresh_token", "refresh-a", 0),
        row("evilchatglm.cn", "chatglm_token", "bad-suffix", 0),
    ];
    let selected = select(&rows);
    assert_eq!(selected.token.as_deref(), Some("token-a"));
    assert_eq!(selected.refresh_token.as_deref(), Some("refresh-a"));
    assert!(!selected.encrypted_only);

    // 精确匹配 chatglm.cn 的主机优先于子域。
    let rows = vec![
        row("sub.chatglm.cn", "chatglm_token", "sub-token", 0),
        row(".chatglm.cn", "chatglm_token", "root-token", 0),
    ];
    assert_eq!(select(&rows).token.as_deref(), Some("root-token"));

    // 只有加密值：不解密，标记 encrypted_only。
    let rows = vec![
        row(".chatglm.cn", "chatglm_token", "", 128),
        row("evilchatglm.cn", "chatglm_token", "", 64),
    ];
    let selected = select(&rows);
    assert!(selected.token.is_none());
    assert!(selected.encrypted_only);

    // 值里带换行/分号不采用，避免请求头注入。
    let rows = vec![row(".chatglm.cn", "chatglm_token", "bad\r\ntoken", 0)];
    assert!(select(&rows).token.is_none());
}

#[test]
fn beijing_day_boundary_is_utc_plus_eight() {
    // 2026-12-21 15:59:59 UTC = 北京时间 2026-12-21 23:59:59
    // 2026-12-21 16:00:00 UTC = 北京时间 2026-12-22 00:00:00
    let before = 1_797_868_799i64;
    let after = 1_797_868_800i64;
    assert_eq!(
        api::beijing_day_from_unix_secs(after) - api::beijing_day_from_unix_secs(before),
        1
    );
    assert_eq!(
        api::parse_timestamp_day(&json!(after)),
        Some(api::beijing_day_from_unix_secs(after))
    );
    assert_eq!(
        api::parse_timestamp_day(&json!(after * 1000)),
        Some(api::beijing_day_from_unix_secs(after))
    );
}

#[test]
fn date_strings_are_interpreted_as_beijing_days() {
    let target = api::parse_beijing_day("2026-12-22").unwrap();
    assert_eq!(api::parse_beijing_day("2026-12-22 00:00:05"), Some(target));
    assert_eq!(api::parse_beijing_day("2026/12/22 12:30:00"), Some(target));
    assert_eq!(
        api::parse_beijing_day("2026-12-22T00:00:05+08:00"),
        Some(target)
    );
    assert_eq!(api::parse_beijing_day("2026-12-21T16:00:05Z"), Some(target));
    assert_eq!(
        api::parse_beijing_day("2026-12-21T16:00:05.123+00:00"),
        Some(target)
    );
    assert_eq!(
        api::parse_beijing_day("2026-12-21 15:59:59"),
        Some(target - 1)
    );
    assert_eq!(api::parse_beijing_day("not-a-date"), None);
    assert_eq!(api::parse_beijing_day("2026-02-30"), None);
}

#[test]
fn ledger_classifies_today_gift_as_claimed_and_keeps_amount_from_response() {
    let value = json!({
        "status": 0,
        "message": "success",
        "data": {
            "balance": 320,
            "list": [
                {"title": "登录赠送", "score": 200, "create_time": "2026-12-22 00:00:02"},
                {"title": "对话消耗", "score": -5, "create_time": "2026-12-22 09:00:00"}
            ]
        }
    });
    let ledger = api::parse_ledger(&value).unwrap();
    assert_eq!(ledger.total, Some(320.0));
    assert!(ledger.records_found);
    let today = api::parse_beijing_day("2026-12-22").unwrap();
    assert_eq!(api::checkin_state(&ledger, today), CheckinState::Claimed);
    assert_eq!(
        api::checkin_state(&ledger, today + 1),
        CheckinState::Available
    );
}

#[test]
fn ledger_without_today_gift_is_available_or_unavailable_not_claimed() {
    let today = api::parse_beijing_day("2026-12-22").unwrap();
    let yesterday = json!({
        "status": 0,
        "data": {"records": [
            {"title": "登录赠送", "create_time": "2026-12-21 00:00:01"}
        ]}
    });
    let ledger = api::parse_ledger(&yesterday).unwrap();
    assert_eq!(api::checkin_state(&ledger, today), CheckinState::Available);

    let empty = json!({"status": 0, "data": {"records": []}});
    let ledger = api::parse_ledger(&empty).unwrap();
    assert!(ledger.records_found);
    assert_eq!(api::checkin_state(&ledger, today), CheckinState::Available);

    // 有「登录赠送」但日期无法解析：不武断报可领。
    let undated = json!({"data": {"records": [{"title": "登录赠送"}]}});
    let ledger = api::parse_ledger(&undated).unwrap();
    assert_eq!(
        api::checkin_state(&ledger, today),
        CheckinState::Unavailable
    );

    // 只有余额、没有流水数组：签到状态不可用，但余额可读。
    let balance_only = json!({"status": 0, "data": {"balance": "88.5"}});
    let ledger = api::parse_ledger(&balance_only).unwrap();
    assert_eq!(ledger.total, Some(88.5));
    assert!(!ledger.records_found);
    assert_eq!(
        api::checkin_state(&ledger, today),
        CheckinState::Unavailable
    );
}

#[test]
fn ledger_rejects_failed_or_unrecognized_payloads() {
    assert!(api::parse_ledger(&json!({"status": 10001})).is_err());
    assert!(api::parse_ledger(&json!({"success": false, "data": {"balance": 1}})).is_err());
    assert!(api::parse_ledger(&json!({"status": 0, "data": {}})).is_err());
    assert!(api::parse_ledger(&json!([])).is_err());
    // 余额为负或非数字不当作读数。
    let bad =
        api::parse_ledger(&json!({"status": 0, "data": {"balance": -1, "records": []}})).unwrap();
    assert_eq!(bad.total, None);
}

#[test]
fn http_statuses_are_classified() {
    use api::FetchError;
    assert_eq!(api::classify_http(401), Err(FetchError::NeedsLogin));
    assert_eq!(api::classify_http(403), Err(FetchError::NeedsLogin));
    assert_eq!(api::classify_http(429), Err(FetchError::RateLimited));
    assert_eq!(api::classify_http(500), Err(FetchError::Unavailable));
    assert_eq!(api::classify_http(200), Ok(()));
}

#[test]
fn credits_state_maps_balance_or_reports_unavailable_not_zero() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let ledger =
        api::parse_ledger(&json!({"status": 0, "data": {"balance": 320, "list": []}})).unwrap();
    match api::credits_state(&ledger, now) {
        CreditsState::Ready(credits) => {
            assert_eq!(credits.total, 320.0);
            assert!(!credits.unlimited);
            assert_eq!(credits.updated_at, now);
        }
        other => panic!("unexpected {other:?}"),
    }
    let empty = api::parse_ledger(&json!({"status": 0, "data": {"list": []}})).unwrap();
    assert!(
        matches!(api::credits_state(&empty, now), CreditsState::Unavailable(message) if message.contains("余额"))
    );
}

#[test]
fn debug_output_never_prints_tokens() {
    let token = jwt(json!({"uid": "uid-debug", "nickname": "脱敏"}));
    let credentials = Credentials {
        uid: "uid-debug".into(),
        nickname: "脱敏".into(),
        detail: "alice@example.com".into(),
        token: token.clone(),
        refresh_token: Some("fixture-refresh-secret".into()),
        exp: None,
    };
    let debug = format!("{credentials:?}");
    assert!(!debug.contains(&token));
    assert!(!debug.contains("fixture-refresh-secret"));
    assert!(!debug.contains("alice@example.com"));

    let row = cookies::CookieRow {
        host: ".chatglm.cn".into(),
        name: "chatglm_token".into(),
        value: token.clone(),
        encrypted_len: 0,
    };
    assert!(!format!("{row:?}").contains(&token));
    let live = cookies::LiveCookies {
        token,
        refresh_token: Some("fixture-refresh-secret".into()),
    };
    let debug = format!("{live:?}");
    assert!(!debug.contains("fixture-signature"));
    assert!(!debug.contains("fixture-refresh-secret"));
}

#[test]
fn detection_uses_data_dir_and_cookie_db_candidates() {
    let scratch_empty = scratch("detect-empty");
    let empty = scratch_empty.join("chatglm");
    assert!(paths::detect_in(&empty, false).is_none());
    let running_only = paths::detect_in(&empty, true).unwrap();
    assert!(running_only.running);
    assert_eq!(running_only.version, "");

    let data = scratch("detect-data");
    let found = paths::detect_in(&data, false).unwrap();
    assert!(!found.running);
    assert_eq!(found.version, "");

    // 旧版 `Cookies` 路径作为回退。
    let old = scratch("detect-old");
    fs::write(old.join("Cookies"), b"placeholder").unwrap();
    assert_eq!(paths::cookie_db_in(&old), Some(old.join("Cookies")));
    // 新版 `Network\Cookies` 优先。
    fs::create_dir_all(old.join("Network")).unwrap();
    fs::write(old.join("Network").join("Cookies"), b"placeholder").unwrap();
    assert_eq!(
        paths::cookie_db_in(&old),
        Some(old.join("Network").join("Cookies"))
    );
    let _ = fs::remove_dir_all(&scratch_empty);
    let _ = fs::remove_dir_all(&data);
    let _ = fs::remove_dir_all(&old);
}

fn write_cookie_db(path: &Path, token: &str) -> bool {
    if path.exists() {
        fs::remove_file(path).unwrap();
    }
    let conn = match sqlite::Conn::open_for_test(path) {
        Ok(conn) => conn,
        Err(sqlite::SqlError::Unavailable) => return false,
        Err(_) => panic!("无法创建合成 Cookie 数据库"),
    };
    conn.exec_simple(
        "CREATE TABLE cookies (host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB)",
    )
    .unwrap();
    let sql =
        format!("INSERT INTO cookies VALUES ('.chatglm.cn', 'chatglm_token', '{token}', x'')");
    conn.exec_simple(&sql).unwrap();
    true
}

#[test]
fn import_current_matches_accounts_current_flag() {
    let data = scratch("import-data").join("chatglm");
    let state = scratch("import-state");
    let db = data.join("Network").join("Cookies");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let token_a = jwt(json!({"uid": "uid-a", "nickname": "甲"}));
    if !write_cookie_db(&db, &token_a) {
        // 本机没有 winsqlite3.dll 时跳过依赖 SQLite 的原生路径。
        let _ = fs::remove_dir_all(&data);
        let _ = fs::remove_dir_all(&state);
        return;
    }
    let mut platform = Qingyan::for_test(Locations::for_test(data.clone(), state.clone()));
    let imported = platform.import_current().unwrap();
    assert_eq!(imported.id, "uid-a");
    assert!(imported.current);
    let listed = platform.accounts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].current, imported.current);

    // 快照仍在但 meta 丢失：再次导入应重建 meta 并能看到账号。
    fs::remove_file(state.join("accounts").join("uid-a.json")).unwrap();
    assert!(platform.accounts().unwrap().is_empty());
    let rebuilt = platform.import_current().unwrap();
    assert_eq!(rebuilt.id, "uid-a");
    assert!(rebuilt.current);
    let listed = platform.accounts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "uid-a");
    assert_eq!(listed[0].current, rebuilt.current);

    // live Cookie 换成另一账号：旧账号不再 current，新导入与 accounts 口径一致。
    let token_b = jwt(json!({"uid": "uid-b", "nickname": "乙"}));
    assert!(write_cookie_db(&db, &token_b));
    let imported_b = platform.import_current().unwrap();
    assert_eq!(imported_b.id, "uid-b");
    assert!(imported_b.current);
    let listed = platform.accounts().unwrap();
    let old = listed.iter().find(|account| account.id == "uid-a").unwrap();
    let new = listed.iter().find(|account| account.id == "uid-b").unwrap();
    assert!(!old.current);
    assert_eq!(new.current, imported_b.current);

    // live Cookie 不可读时，accounts() 不报错且全部非当前。
    fs::remove_file(&db).unwrap();
    let listed = platform.accounts().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|account| !account.current));
    let _ = fs::remove_dir_all(&data);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn missing_client_files_degrade_without_panicking_or_network() {
    let data = scratch("missing-data").join("chatglm");
    let state = scratch("missing-state");
    let mut platform = Qingyan::for_test(Locations::for_test(data.clone(), state.clone()));
    assert_eq!(platform.detect(), Err(PlatformError::NotInstalled));
    assert!(platform.accounts().unwrap().is_empty());
    assert_eq!(platform.import_current(), Err(PlatformError::NotLoggedIn));
    assert!(matches!(
        platform.switch("missing"),
        Err(PlatformError::Message(_))
    ));
    assert_eq!(
        platform.refresh_credits("missing"),
        Err(PlatformError::AccountNotFound)
    );
    assert_eq!(
        platform.refresh_checkin("missing"),
        Err(PlatformError::AccountNotFound)
    );
    assert_eq!(
        platform.claim_daily("missing"),
        Err(PlatformError::AccountNotFound)
    );
    assert_eq!(
        platform.rename("missing", "x"),
        Err(PlatformError::AccountNotFound)
    );
    assert_eq!(
        platform.remove("missing"),
        Err(PlatformError::AccountNotFound)
    );
    assert!(platform.begin_add_account().is_err());
    assert!(platform.export_accounts().unwrap().contains("accounts"));
    // 不存在的 Cookie 数据库不会被 SQLite 创建。
    let conn = sqlite::Conn::open_read_only(&data.join("absent.db"));
    assert!(conn.is_err());
    assert!(!data.join("absent.db").exists());
    let _ = fs::remove_dir_all(&data);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn expired_saved_account_reports_needs_login_without_network() {
    let data = scratch("expired-data");
    let state = scratch("expired-state");
    let mut platform = Qingyan::for_test(Locations::for_test(data.clone(), state.clone()));
    let credentials = Credentials {
        uid: "uid-expired".into(),
        nickname: "过期账号".into(),
        detail: String::new(),
        token: jwt(json!({"uid": "uid-expired", "nickname": "过期账号"})),
        refresh_token: None,
        exp: Some(1),
    };
    let key = platform
        .store()
        .save_credentials(&credentials, true)
        .unwrap()
        .unwrap();
    let accounts = platform.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, key);
    assert_eq!(accounts[0].source, AccountSource::Desktop);
    assert!(!accounts[0].current);
    assert_eq!(platform.refresh_credits(&key), Ok(CreditsState::NeedsLogin));
    assert_eq!(
        platform.refresh_checkin(&key),
        Ok(CheckinState::Unavailable)
    );
    assert!(matches!(
        platform.claim_daily(&key),
        Err(PlatformError::Message(message)) if message.contains("签名")
    ));
    let _ = fs::remove_dir_all(&data);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn guide_and_constants_are_fixed_and_non_empty() {
    assert_eq!(GUIDE_URL, "https://chatglm.cn/");
    assert!(!GUIDE.is_empty());
    for edition in [Edition::China, Edition::International] {
        let rows = guide(edition);
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .all(|(title, body)| !title.is_empty() && !body.is_empty())
        );
    }
    assert_eq!(
        Qingyan::new(Edition::International).err(),
        Some(PlatformError::Unavailable)
    );
}
