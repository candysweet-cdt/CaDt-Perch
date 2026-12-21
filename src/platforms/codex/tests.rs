use super::{
    transport::{Channel, ReadError},
    *,
};
use serde_json::{Value, json};
use std::time::Instant;

const HELLO: &str =
    r#"{"id":0,"result":{"userAgent":"sample","platformFamily":"windows","platformOs":"windows"}}"#;
const CHATGPT: &str =
    r#"{"id":1,"result":{"account":{"type":"chatgpt","email":null},"requiresOpenaiAuth":true}}"#;
const OLD: &str = r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":25}}}}"#;

struct Fake<'a> {
    replies: std::slice::Iter<'a, &'a str>,
    commands: &'a mut Vec<Value>,
    deadline: Option<Instant>,
}

impl Fake<'_> {
    fn check(&mut self, deadline: Instant) {
        assert_eq!(*self.deadline.get_or_insert(deadline), deadline);
    }
}

impl Channel for Fake<'_> {
    fn send(&mut self, line: &[u8], deadline: Instant) -> Result<(), ReadError> {
        self.check(deadline);
        let data = line.strip_suffix(b"\n").unwrap();
        assert!(!data.contains(&b'\n'));
        self.commands.push(serde_json::from_slice(data).unwrap());
        Ok(())
    }

    fn read_line(&mut self, out: &mut [u8], deadline: Instant) -> Result<usize, ReadError> {
        self.check(deadline);
        let line = self.replies.next().ok_or(ReadError::Timeout)?;
        let len = line.len();
        if len + 1 > out.len() {
            return Err(ReadError::TooMuchOutput);
        }
        out[..len].copy_from_slice(line.as_bytes());
        out[len] = b'\n';
        Ok(len + 1)
    }
}

fn run(responses: &[&str], sent: &mut Vec<Value>) -> Result<limits::Snapshot, ReadError> {
    Codex::new(Edition::International)
        .unwrap()
        .read_limits(Fake {
            replies: responses.iter(),
            commands: sent,
            deadline: None,
        })
}

fn query(responses: &[&str]) -> Result<limits::Snapshot, ReadError> {
    run(responses, &mut Vec::new())
}

#[test]
fn no_standalone_install_never_falls_back_to_a_desktop_or_path_command() {
    assert!(Codex::new(Edition::China).is_err());
    let fixture = super::profile_tests::Fixture::new();
    let (mut c, rx) = fixture.adapter();
    assert_eq!(c.id().key(), "codex-intl");
    assert!(c.detect().is_err());
    assert!(c.accounts().unwrap().is_empty());
    assert!(c.import_current().is_err());
    assert!(c.begin_add_account().is_err());
    assert!(c.switch("fixture").is_err());
    assert!(c.rename("fixture", "name").is_err());
    assert!(c.remove("fixture").is_err());
    assert!(matches!(
        c.refresh_credits("fixture"),
        Err(PlatformError::AccountNotFound)
    ));
    assert_eq!(c.refresh_checkin("fixture"), Ok(CheckinState::Unavailable));
    assert!(c.claim_daily("fixture").is_err());
    assert!(rx.try_recv().is_err());
}

#[test]
fn only_stable_handshake_and_readonly_commands() {
    let mut sent = Vec::new();
    let result = run(&[HELLO, CHATGPT, OLD], &mut sent).unwrap();
    assert_eq!(
        sent,
        vec![
            json!({"method":"initialize","id":0,"params":{"clientInfo":{"name":"cadt_perch","title":"CaDt-Perch","version":env!("CARGO_PKG_VERSION")}}}),
            json!({"method":"initialized"}),
            json!({"method":"account/read","id":1,"params":{"refreshToken":false}}),
            json!({"method":"account/rateLimits/read","id":2}),
        ]
    );
    let window = result.buckets[0].primary.as_ref().unwrap();
    assert_eq!(window.used_percent, Some(25));
    assert_eq!(window.window_duration_mins, None);
    assert_eq!(window.resets_at, None);
    assert_eq!(result.available_resets, None);
}

#[test]
fn no_limit_query_for_api_key_bedrock_missing_account_or_unknown_provider() {
    for (account, required, error) in [
        (json!(null), true, ReadError::NeedsLogin),
        (json!(null), false, ReadError::NotApplicable),
        (json!({"type":"apiKey"}), true, ReadError::NotApplicable),
        (
            json!({"type":"amazonBedrock"}),
            false,
            ReadError::NotApplicable,
        ),
        (json!({"type":"chatgpt"}), false, ReadError::NotApplicable),
        (json!({"type":"future"}), true, ReadError::Incompatible),
    ] {
        let body =
            json!({"id":1,"result":{"account":account,"requiresOpenaiAuth":required}}).to_string();
        let mut sent = Vec::new();
        assert_eq!(run(&[HELLO, &body, OLD], &mut sent).err(), Some(error));
        assert_eq!(sent.len(), 3);
    }
    for body in [
        r#"{"id":1,"result":{"requiresOpenaiAuth":true}}"#,
        r#"{"id":1,"result":{"account":null}}"#,
    ] {
        assert_eq!(query(&[HELLO, body]).err(), Some(ReadError::Incompatible));
    }
}

#[test]
fn does_not_merge_workspace_balance_percent_and_resets_or_duplicate_legacy() {
    let body = json!({"id":2,"result":{
        "rateLimits":{"limitId":"codex","primary":{"usedPercent":99}},
        "rateLimitsByLimitId":{
            "other":{"primary":null,"secondary":{"usedPercent":0,"resetsAt":1783476077}},
            "codex":{"limitId":"codex","primary":{"usedPercent":42,"windowDurationMins":300},
                    "secondary":{"usedPercent":95,"windowDurationMins":10080},
                    "credits":{"hasCredits":true,"unlimited":false,"balance":"32.50"}}
        },
        "rateLimitResetCredits":{"availableCount":7,"credits":[]}
    }})
    .to_string();
    let snap = query(&[HELLO, CHATGPT, &body]).unwrap();
    assert_eq!(snap.buckets.len(), 2);
    let first = &snap.buckets[0];
    assert_eq!(first.limit_id.as_deref(), Some("codex"));
    assert_eq!(first.primary.as_ref().unwrap().used_percent, Some(42));
    assert_eq!(
        first.secondary.as_ref().unwrap().window_duration_mins,
        Some(10080)
    );
    assert_eq!(
        first.workspace_credits.as_ref().unwrap().balance.as_deref(),
        Some("32.50")
    );
    let other = &snap.buckets[1];
    assert!(other.primary.is_none());
    assert_eq!(other.secondary.as_ref().unwrap().used_percent, Some(0));
    assert_eq!(
        other.secondary.as_ref().unwrap().resets_at,
        Some(1783476077)
    );
    assert_eq!(snap.available_resets, Some(7));
}

#[test]
fn only_resets_is_valid_empty_map_never_reuses_legacy_or_invents_zero() {
    let body = r#"{"id":2,"result":{"rateLimitResetCredits":{"availableCount":0,"credits":null}}}"#;
    let snap = query(&[HELLO, CHATGPT, body]).unwrap();
    assert_eq!(snap.available_resets, Some(0));
    assert!(snap.buckets.is_empty());
    for malformed in [
        json!({}),
        json!({"rateLimitsByLimitId":{},"rateLimits":{"primary":{"usedPercent":10}}}),
        json!({"rateLimits":{"primary":{"usedPercent":101,"windowDurationMins":0,"resetsAt":1783476077000_u64},"credits":{"balance":"NaN"}}}),
    ] {
        let response = json!({"id":2,"result":malformed}).to_string();
        assert_eq!(
            query(&[HELLO, CHATGPT, &response]).err(),
            Some(ReadError::Unknown)
        );
    }
}

#[test]
fn account_change_discards_pending_limits_and_login_is_rechecked_on_fresh_query() {
    let update = r#"{"method":"account/updated","params":{"authMode":"apikey"}}"#;
    for lines in [
        &[HELLO, CHATGPT, update, OLD],
        &[HELLO, update, CHATGPT, OLD],
    ] {
        assert_eq!(query(lines).err(), Some(ReadError::IdentityChanged));
    }
    let api = r#"{"id":1,"result":{"account":{"type":"apiKey"},"requiresOpenaiAuth":true}}"#;
    assert_eq!(
        query(&[HELLO, api, OLD]).err(),
        Some(ReadError::NotApplicable)
    );
}

#[test]
fn notification_invalidates_inflight_only_one_reread_and_two_late_ids_ignored() {
    let update =
        r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"limitId":"other"}}}"#;
    let current = r#"{"id":3,"result":{"rateLimits":{"secondary":{"usedPercent":17}}}}"#;
    let mut sent = Vec::new();
    let snap = run(
        &[HELLO, update, CHATGPT, update, OLD, CHATGPT, current],
        &mut sent,
    )
    .unwrap();
    assert_eq!(sent.len(), 5);
    assert_eq!(sent[4], json!({"method":"account/rateLimits/read","id":3}));
    assert_eq!(
        snap.buckets[0].secondary.as_ref().unwrap().used_percent,
        Some(17)
    );
    assert_eq!(
        query(&[HELLO, CHATGPT, update, update, OLD]).err(),
        Some(ReadError::Changed)
    );
}

#[test]
fn reject_wrong_ids_server_requests_bad_handshakes_or_ambiguous_messages() {
    for bad in [
        CHATGPT,
        "not-json",
        r#"{"id":0,"result":{}}"#,
        r#"{"id":0,"result":{"userAgent":"x","platformFamily":"unix","platformOs":"linux"}}"#,
        r#"{"id":0,"method":"item/tool/call"}"#,
        r#"{"id":1,"method":"account/chatgptAuthTokens/refresh"}"#,
        r#"{"id":null,"method":"other"}"#,
        r#"{"id":0,"result":{},"error":{}}"#,
        r#"{"id":0,"id":0,"result":{}}"#,
    ] {
        let mut sent = Vec::new();
        assert_eq!(
            run(&[bad, HELLO, CHATGPT, OLD], &mut sent).err(),
            Some(ReadError::Incompatible)
        );
        assert_eq!(sent.len(), 1);
    }
    let error = r#"{"id":2,"error":{"code":-32601,"message":"fixture diagnostics hidden"}}"#;
    assert_eq!(
        query(&[HELLO, CHATGPT, error]).err(),
        Some(ReadError::Server)
    );
}

#[test]
fn duplicate_bad_or_excess_bucket_keys_are_rejected() {
    for body in [
        r#"{"id":2,"result":{"rateLimitsByLimitId":{"a":{},"a":{}}}}"#,
        r#"{"id":2,"result":{"rateLimitsByLimitId":{"a":{"limitId":"b"}}}}"#,
        r#"{"id":2,"result":{"rateLimitsByLimitId":{"x\n":{}}}}"#,
    ] {
        assert_eq!(
            query(&[HELLO, CHATGPT, body]).err(),
            Some(ReadError::Incompatible)
        );
    }
    let buckets: serde_json::Map<_, _> = (0..65).map(|i| (format!("b{i}"), json!({}))).collect();
    let json = json!({"id":2,"result":{"rateLimitsByLimitId":buckets}}).to_string();
    assert_eq!(
        query(&[HELLO, CHATGPT, &json]).err(),
        Some(ReadError::Incompatible)
    );
}

#[test]
fn bounded_frame_stream_and_timeout() {
    assert_eq!(query(&[HELLO]).err(), Some(ReadError::Timeout));
    assert_eq!(
        query(&[&"x".repeat(65536)]).err(),
        Some(ReadError::TooMuchOutput)
    );
    let noise = r#"{"method":"configWarning"}"#;
    assert_eq!(query(&[noise; 33]).err(), Some(ReadError::TooMuchOutput));
    let large = json!({"method":"future","params":"x".repeat(60000)}).to_string();
    assert_eq!(
        query(&[large.as_str(); 5]).err(),
        Some(ReadError::TooMuchOutput)
    );
}

#[test]
fn legacy_duplicate_fields_fail_closed_but_irrelevant_legacy_data_is_not_decoded() {
    let bad = r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":0,"usedPercent":100}}}}"#;
    assert_eq!(
        query(&[HELLO, CHATGPT, bad]).err(),
        Some(ReadError::Incompatible)
    );
    let body = r#"{"id":2,"result":{"rateLimits":"obsolete","rateLimitsByLimitId":{"codex":{"secondary":{"usedPercent":100}}}}}"#;
    let limits = query(&[HELLO, CHATGPT, body]).unwrap();
    assert_eq!(
        limits.buckets[0].secondary.as_ref().unwrap().used_percent,
        Some(100)
    );
}

#[test]
fn incompatible_scalar_does_not_hide_other_valid_windows() {
    let body = r#"{"id":2,"result":{"rateLimitsByLimitId":null,"rateLimits":{"primary":{"usedPercent":-1,"windowDurationMins":false},"secondary":{"usedPercent":21}}}}"#;
    let s = query(&[HELLO, CHATGPT, body]).unwrap();
    assert_eq!(s.buckets[0].primary.as_ref().unwrap().used_percent, None);
    assert_eq!(
        s.buckets[0].primary.as_ref().unwrap().window_duration_mins,
        None
    );
    assert_eq!(
        s.buckets[0].secondary.as_ref().unwrap().used_percent,
        Some(21)
    );
}

#[test]
fn warmup_anchor_matches_only_the_window_the_warmup_started() {
    let epoch = std::time::UNIX_EPOCH;
    let warmed = epoch + std::time::Duration::from_secs(1_000);
    let reset = |secs: u64| epoch + std::time::Duration::from_secs(secs);
    // 新记录：直接比对预热完成后记下的窗口 reset_at（允许几秒取整偏差）。
    let opened = WarmupAnchor::for_test(warmed, Some(reset(1_000 + 18_000 - 21)));
    assert!(opened.matches_reset(reset(1_000 + 18_000 - 21)));
    assert!(opened.matches_reset(reset(1_000 + 18_000 - 21 + 4)));
    assert!(!opened.matches_reset(reset(1_000 + 18_000 - 21 + 6)));
    // 本地时钟明显偏移时仍按 reset_at 精确匹配，不受 warmed_at 影响。
    let skewed = WarmupAnchor::for_test(
        epoch + std::time::Duration::from_secs(500_000),
        Some(reset(800 + 18_000)),
    );
    assert!(skewed.matches_reset(reset(800 + 18_000)));
    // 空闲窗口每次查询都是“此刻 + 5 小时”，与记录里的 reset_at 对不上。
    assert!(!opened.matches_reset(reset(5_600 + 18_000)));
    assert!(!opened.matches_reset(reset(1_000)));

    // 旧记录（没有 opened_reset_at）退回时间差近似判断：
    // 流在请求开始后 21 秒结束：reset_at = 开始 + 5 小时，比记录时刻早 21 秒。
    let legacy = WarmupAnchor::for_test(warmed, None);
    assert!(legacy.matches_reset(reset(1_000 + 18_000 - 21)));
    assert!(legacy.matches_reset(reset(1_000 + 18_000 - 300)));
    assert!(!legacy.matches_reset(reset(5_600 + 18_000)));
    assert!(!legacy.matches_reset(reset(1_000 + 18_000 + 61)));
    assert!(!legacy.matches_reset(reset(1_000)));
}

#[test]
fn window_tolerance_rejects_unrelated_durations() {
    assert!(window_near(18_000, 18_000));
    assert!(window_near(18_060, 18_000));
    assert!(window_near(17_400, 18_000));
    assert!(!window_near(604_800, 18_000));
    assert!(!window_near(0, 18_000));
    assert!(window_near(604_800, 604_800));
}
