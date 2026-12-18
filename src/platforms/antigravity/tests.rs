//! 合成响应，不读取本机任何账号或凭据，也不启动 agy。
use super::{
    cli::{Reply, Step},
    quota::{ModelGroup, Window},
    *,
};
use serde_json::{Value, json};
use std::{io::Write, process::Command};

fn budget(cancel: &AtomicBool) -> Budget<'_> {
    Budget {
        cancel,
        deadline: Instant::now() + Duration::from_secs(10),
    }
}
fn reply(code: i32, out: &str, err: &str) -> Reply {
    Reply {
        code: Some(code),
        out: out.as_bytes().to_vec(),
        err: err.as_bytes().to_vec(),
    }
}
fn fixture() -> Value {
    json!({"status":"SUCCESS","num_turns":0,"response":"ignore-free-text",
        "command":{"name":"usage","data":{"groups":[
           {"name":"Claude and GPT models",
            "buckets":[{"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]},
           {"name":"Gemini Models","buckets":[
              {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.125,"reset_time":"2028-02-29T12:34:00Z"},
              {"id":"gemini-5h","window":"5h","remaining_fraction":0}]}]}}})
}
fn parse(v: Value) -> Result<UsageSnapshot, UsageError> {
    quota::parse(v.to_string().as_bytes())
}

#[test]
fn explicit_read_uses_only_status_then_usage_and_preserves_zero() {
    let cancel = AtomicBool::new(false);
    let mut calls = vec![];
    let result = cli::query([1, 5, 31], &budget(&cancel), |step| {
        calls.push(step.args());
        Ok(match step {
            Step::Status => reply(0, "do-not-display", ""),
            Step::Usage => reply(0, &fixture().to_string(), "untrusted-note"),
        })
    })
    .unwrap();
    assert_eq!(calls, [["login", "--status"], ["usage", "--json"]]);
    assert_eq!(result.windows.len(), 3);
    assert_eq!(result.windows[0].group, ModelGroup::Gemini);
    assert_eq!(result.windows[0].window, Window::FiveHours);
    assert_eq!(result.windows[0].remaining_fraction, 0.0);
    assert_eq!(result.windows[0].reset_utc, None);
    assert_eq!(result.windows[1].remaining_fraction, 0.125);
    assert_eq!(
        result.windows[1].reset_utc.as_deref(),
        Some("2028-02-29T12:34:00Z")
    );
    assert_eq!(result.windows[2].group, ModelGroup::ClaudeAndGpt);
    assert_eq!(result.windows[2].reset_utc, None);
    let rendered = format!("{result:?}");
    for s in ["do-not-display", "ignore-free-text", "untrusted-note"] {
        assert!(!rendered.contains(s));
    }
}

#[test]
fn incompatible_version_or_cancelled_never_invokes_cli() {
    let cancel = AtomicBool::new(false);
    for version in [[1, 5, 21], [1, 5, 22], [1, 5, 27], [1, 4, 99], [2, 0, 0]] {
        assert_eq!(
            cli::query(version, &budget(&cancel), |_| panic!()),
            Err(UsageError::UnsupportedVersion)
        );
    }
    let ended = Budget {
        cancel: &cancel,
        deadline: Instant::now(),
    };
    assert_eq!(
        cli::query([1, 5, 31], &ended, |_| panic!()),
        Err(UsageError::Timeout)
    );
    cancel.store(true, Ordering::Release);
    let adapter = Antigravity::new(Edition::International).unwrap();
    assert_eq!(adapter.query_current(&cancel), Err(UsageError::Cancelled));
    adapter.busy.store(true, Ordering::Release);
    assert_eq!(adapter.query_current(&cancel), Err(UsageError::Busy));
}

#[test]
fn distinct_unauthenticated_unsupported_and_unknown_outcomes() {
    for (step, code, err, expected) in [
        (Step::Status, 1, "", UsageError::NeedsLogin),
        (Step::Status, 2, "", UsageError::Unavailable),
        (
            Step::Status,
            1,
            "unknown flag: --status",
            UsageError::UnsupportedVersion,
        ),
        (Step::Status, 1, "test-net-down", UsageError::Unavailable),
        (
            Step::Usage,
            1,
            "Error: Please sign in to view account usage.",
            UsageError::NeedsLogin,
        ),
        (
            Step::Usage,
            1,
            "usage not supported with API key",
            UsageError::UnsupportedContext,
        ),
        (
            Step::Usage,
            1,
            "Error: unexpected argument \"usage\".",
            UsageError::UnsupportedVersion,
        ),
        (
            Step::Usage,
            1,
            "unrecognized arbitrary text",
            UsageError::Unavailable,
        ),
    ] {
        let mut calls = vec![];
        let error = cli::query([1, 5, 28], &budget(&AtomicBool::new(false)), |action| {
            calls.push(action);
            Ok(if step == action {
                reply(code, "unsafe-data", err)
            } else {
                reply(0, "", "")
            })
        })
        .unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(calls.last(), Some(&step));
        assert!(!error.to_string().contains("unsafe-data"));
    }
}

#[test]
fn unreadable_error_is_not_a_login_prompt_or_a_reason_to_retry() {
    let mut calls = vec![];
    let result = cli::query([1, 5, 31], &budget(&AtomicBool::new(false)), |step| {
        calls.push(step.args());
        Ok(Reply {
            code: Some(1),
            out: vec![],
            err: vec![0xff],
        })
    });
    assert_eq!(result, Err(UsageError::Unavailable));
    assert_eq!(calls, [["login", "--status"]]);
}

#[test]
fn manual_switch_warns_before_logout_and_never_reports_success() {
    assert_eq!(SWITCH_LABEL, "手动切换说明");
    assert_eq!(
        SWITCH_GUIDE_URL,
        "https://antigravity.google/docs/install/?tab=cli"
    );
    assert!(SWITCH_GUIDE[0].1.contains("共用"));
    assert!(SWITCH_GUIDE[1].0.contains("清除登录和缓存"));
    assert!(SWITCH_GUIDE[1].1.contains("/logout"));
    assert!(SWITCH_GUIDE[2].1.contains("/usage"));
    let mut adapter = Antigravity::new(Edition::International).unwrap();
    adapter.home = Some(isolated_home("manual"));
    let err = adapter.switch("synthetic-id").unwrap_err().to_string();
    assert!(!err.contains("synthetic-id"));
    let login = UsageError::NeedsLogin.to_string();
    assert!(login.contains("agy login"));
    assert!(!login.contains("logout"));
    assert!(adapter.accounts().unwrap().is_empty());
}

fn isolated_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cadt-agy-test-{tag}-{}",
        crate::core::secret::random_hex(6).unwrap()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn cancels_after_either_step_discard_all_data() {
    for when in [Step::Status, Step::Usage] {
        let cancel = AtomicBool::new(false);
        let mut last = None;
        let result = cli::query([1, 5, 31], &budget(&cancel), |s| {
            last = Some(s);
            if when == s {
                cancel.store(true, Ordering::Release);
            }
            Ok(reply(0, &fixture().to_string(), ""))
        });
        assert_eq!(last, Some(when));
        assert_eq!(result, Err(UsageError::Cancelled));
    }
}

#[test]
fn malformed_or_ambiguous_usage_is_never_credit() {
    for invalid in [
        "",
        "{}",
        r#"{"status":"SUCCESS"}"#,
        r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#,
    ] {
        assert_eq!(
            quota::parse(invalid.as_bytes()),
            Err(UsageError::UnknownFormat)
        );
    }
    for (field, value) in [
        ("/status", json!("ERROR")),
        ("/num_turns", json!(1)),
        ("/command/name", json!("chat")),
        (
            "/command/data/groups/0/buckets/0/remaining_fraction",
            json!(101),
        ),
        (
            "/command/data/groups/1/buckets/1/remaining_fraction",
            json!(-0.1),
        ),
        (
            "/command/data/groups/1/buckets/1/remaining_fraction",
            json!("42%"),
        ),
    ] {
        let mut v = fixture();
        *v.pointer_mut(field).unwrap() = value;
        assert_eq!(parse(v), Err(UsageError::UnknownFormat));
    }
    let mut v = fixture();
    let buckets = v
        .pointer_mut("/command/data/groups/0/buckets")
        .unwrap()
        .as_array_mut()
        .unwrap();
    buckets.push(buckets[0].clone());
    assert_eq!(parse(v), Err(UsageError::UnknownFormat));
    let duplicate = fixture().to_string().replace(
        r#""status":"SUCCESS""#,
        r#""status":"ERROR","status":"SUCCESS""#,
    );
    assert_eq!(
        quota::parse(duplicate.as_bytes()),
        Err(UsageError::UnknownFormat)
    );
}

#[test]
fn unknown_units_and_group_names_never_become_percentage_or_text() {
    let mut v = fixture();
    v["command"]["data"]["groups"][0]["name"] = json!("arbitrary-private-text");
    v["command"]["data"]["groups"][1]["buckets"][0] =
        json!({"id":"gemini-weekly","window":"weekly","unknown_unit":7});
    let result = parse(v.clone()).unwrap();
    assert_eq!(result.unknown_windows, 2);
    assert_eq!(result.windows.len(), 1);
    assert!(!format!("{result:?}").contains("arbitrary-private-text"));
    v["command"]["data"]["groups"][1]["buckets"][1]["window"] = Value::Null;
    assert_eq!(parse(v), Err(UsageError::UnknownFormat));
}

#[test]
fn invalid_reset_time_is_not_shown() {
    for t in [
        "2027-02-29T00:00:00Z",
        "2026-11-31T21:04:22Z",
        "2026-11-15T24:00:00Z",
        "2026-11-15T23:60:00Z",
        "2026-11-15T23:59:60Z",
        "bad-content",
        "格式有误",
    ] {
        let mut v = fixture();
        v["command"]["data"]["groups"][1]["buckets"][0]["reset_time"] = json!(t);
        assert!(parse(v).unwrap().windows[1].reset_utc.is_none());
    }
}

#[test]
fn no_implicit_network_or_account_operations() {
    assert!(Antigravity::new(Edition::China).is_err());
    let mut cli = Antigravity::new(Edition::International).unwrap();
    cli.home = Some(isolated_home("noimplicit"));
    assert_eq!(cli.id().key(), "antigravity-intl");
    assert!(cli.accounts().unwrap().is_empty());
    assert!(cli.refresh_credits("fake").is_err());
    assert_eq!(cli.refresh_checkin("fake"), Ok(CheckinState::Unavailable));
    assert!(cli.begin_add_account().is_err());
    assert!(cli.import_current().is_err());
    assert!(cli.switch("fake").is_err());
    assert!(cli.claim_daily("fake").is_err());
    assert!(cli.remove("fake").is_err());
    assert!(cli.rename("fake", "alias").is_err());
    if let Some(home) = cli.home.as_ref() {
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn windows_hash_and_untrusted_release() {
    let cancel = AtomicBool::new(false);
    let hash = install::sha512(&b"abc"[..], &budget(&cancel)).unwrap();
    let hex = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        hex,
        concat!(
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a",
            "2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        )
    );
    assert_eq!(install::release(&hash), None);
    cancel.store(true, Ordering::Release);
    assert_eq!(
        install::sha512(&b"abc"[..], &budget(&cancel)),
        Err(UsageError::Cancelled)
    );
    for path in [
        r"relative",
        r"\\host\share",
        r"\\?\C:\folder",
        r"C:\foo\..\back",
    ] {
        assert!(matches!(
            install::Image::open_at(path.as_ref()),
            Err(UsageError::Unverified)
        ));
    }
}

// 子进程只运行本测试程序的指定合成用例，不涉及 shell、平台安装或真实会话。
#[test]
fn synthetic_process() {
    match std::env::var("PERCH_TEST_PIPE_MODE").as_deref() {
        Ok("good") => {
            std::io::stdout().write_all(b"test-output").unwrap();
            std::io::stderr().write_all(b"test-warning").unwrap();
        }
        Ok("hang") => std::thread::sleep(Duration::from_secs(4)),
        Ok("large") => {
            let _ = std::io::stdout().write_all(&vec![b'x'; 140 * 1024]);
        }
        Ok("stderr") => {
            let _ = std::io::stderr().write_all(&vec![b'x'; 20 * 1024]);
        }
        _ => {}
    }
}

#[test]
fn process_limits_are_enforced_on_both_pipes() {
    let cmd = |mode: &str| {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.env_clear().env("PERCH_TEST_PIPE_MODE", mode).args([
            "--exact",
            "platforms::antigravity::tests::synthetic_process",
            "--nocapture",
        ]);
        c
    };
    let cancel = AtomicBool::new(false);
    let ok = cli::capture(&mut cmd("good"), &budget(&cancel)).unwrap();
    assert_eq!(ok.code, Some(0));
    assert!(String::from_utf8(ok.out).unwrap().contains("test-output"));
    assert!(String::from_utf8(ok.err).unwrap().contains("test-warning"));
    for mode in ["large", "stderr"] {
        assert_eq!(
            cli::capture(&mut cmd(mode), &budget(&cancel)).err(),
            Some(UsageError::OutputLimit)
        );
    }
    let limit = Budget {
        cancel: &cancel,
        deadline: Instant::now() + Duration::from_millis(150),
    };
    assert_eq!(
        cli::capture(&mut cmd("hang"), &limit).err(),
        Some(UsageError::Timeout)
    );
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::Release);
        });
        assert_eq!(
            cli::capture(&mut cmd("hang"), &budget(&cancel)).err(),
            Some(UsageError::Cancelled)
        );
    });
}
