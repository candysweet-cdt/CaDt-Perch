//! 合成普通文件 + 截获进程请求。测试不启动 Codex 或接触真实用户配置。
use super::*;
use std::{fs, sync::mpsc};

pub(super) struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const MOCK_PIN: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
impl Fixture {
    pub(super) fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("栖木 codex {}", secret::random_hex(8).unwrap()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn release(&self) -> PathBuf {
        self.0
            .join(r".codex\packages\standalone\releases\0.177.4-x86_64-pc-windows-msvc")
    }
    fn install(&self) -> PathBuf {
        let bin = self.release().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let path = bin.join("codex.exe");
        fs::write(&path, b"abc").unwrap();
        path
    }
    fn index(&self) -> PathBuf {
        self.0.join(r".cadt-perch\codex-intl\profiles.json")
    }
    pub(super) fn adapter(&self) -> (Codex, mpsc::Receiver<terminal::Request>) {
        let (tx, rx) = mpsc::channel();
        let mut cli = Codex::new(Edition::International).unwrap();
        cli.user = Some(self.0.clone());
        cli.cli.fixture = Some((self.release(), MOCK_PIN));
        cli.run = Box::new(move |request| {
            tx.send(request).unwrap();
            Ok(())
        });
        (cli, rx)
    }
}

fn decode(data: &[u16]) -> String {
    String::from_utf16(data.strip_suffix(&[0]).unwrap()).unwrap()
}

fn check(request: terminal::Request, exe: &Path, base: &Path) {
    assert_eq!(Path::new(&decode(&request.exe)), exe);
    assert_eq!(decode(&request.args), "codex.exe --no-daemon");
    assert_eq!(Path::new(&decode(&request.cwd)), base.join("work"));
    assert!(request.env.ends_with(&[0, 0]));
    let block = decode(&request.env);
    let entries: Vec<_> = block
        .split_terminator('\0')
        .map(|x| x.split_once('=').unwrap())
        .collect();
    assert_eq!(
        entries.iter().map(|x| x.0).collect::<Vec<_>>(),
        [
            "APPDATA",
            "CODEX_HOME",
            "COMSPEC",
            "LOCALAPPDATA",
            "PATH",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "SYSTEMROOT",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "WINDIR"
        ]
    );
    assert_eq!(Path::new(entries[1].1), base.join("home"));
    assert!(base.join("home").is_dir() && base.join("work").is_dir());
}

#[test]
fn add_then_open_a_b_a_separates_homes_never_claims_current_or_copies_labels_into_launch() {
    let f = Fixture::new();
    let exe = f.install();
    let (mut c, rx) = f.adapter();
    assert!(c.detect().is_ok() && c.accounts().unwrap().is_empty());
    assert!(!f.index().exists() && rx.try_recv().is_err());
    for _ in 0..2 {
        c.begin_add_account().unwrap();
    }
    let entries = c.accounts().unwrap();
    assert_eq!(entries.len(), 2);
    let a = &entries[0].id;
    let b = &entries[1].id;
    assert_ne!(a, b);
    let base = |id: &str| f.0.join(".codex-perch").join(id);
    for id in [a, b] {
        check(rx.try_recv().unwrap(), &exe, &base(id));
    }
    c.rename(a, "测试 & --config 只显示").unwrap();
    assert_eq!(
        f.adapter().0.accounts().unwrap()[0].label,
        "测试 & --config 只显示"
    );
    for id in [a, b, a] {
        c.switch(id).unwrap();
        check(rx.try_recv().unwrap(), &exe, &base(id));
    }
    assert!(
        c.accounts()
            .unwrap()
            .iter()
            .all(|row| !row.current && row.last_started_at.is_some())
    );
    let marker = base(a).join("home").join("marker");
    fs::write(&marker, b"untouched").unwrap();
    let before = fs::read(f.index()).unwrap();
    assert!(c.import_current().is_err());
    assert_eq!(
        {
            c.probe = |_, _, _| Err(transport::ReadError::NeedsLogin);
            c.refresh_credits(a)
        },
        Ok(CreditsState::NeedsLogin)
    );
    assert_eq!(c.refresh_checkin(a), Ok(CheckinState::Unavailable));
    assert!(c.claim_daily(a).is_err());
    assert_eq!(fs::read(f.index()).unwrap(), before);
    c.remove(a).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), b"untouched");
    assert_eq!(c.switch(a), Err(PlatformError::AccountNotFound));
    assert!(rx.try_recv().is_err());
}

#[test]
fn pin_checked_at_each_launch_selection_must_be_a_supported_absolute_release() {
    let f = Fixture::new();
    let exe = f.install();
    let (mut c, rx) = f.adapter();
    c.cli.fixture = None;
    assert!(c.detect().is_err());
    for dir in [
        PathBuf::from("current"),
        f.0.join("desktop"),
        f.release()
            .join("..")
            .join(f.release().file_name().unwrap()),
    ] {
        c.cli.fixture = Some((dir, MOCK_PIN));
        assert!(c.begin_add_account().is_err());
    }
    c.cli.fixture = Some((f.release(), "not-an-official-digest"));
    assert!(c.detect().is_err());
    assert!(c.begin_add_account().is_err());
    c.cli.fixture = Some((f.release(), MOCK_PIN));
    assert!(c.detect().is_ok());
    fs::write(&exe, b"abd").unwrap();
    assert!(c.detect().is_err());
    assert!(c.begin_add_account().is_err());
    assert!(rx.try_recv().is_err() && !f.index().exists());
    fs::write(&exe, b"abc").unwrap();
    c.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    fs::write(&exe, b"replaced").unwrap();
    assert!(c.switch(&c.accounts().unwrap()[0].id).is_err());
    assert!(rx.try_recv().is_err());
}

#[test]
fn file_locked_until_request_delivered_and_no_fallback_when_session_missing() {
    let f = Fixture::new();
    let exe = f.install();
    let (mut c, _) = f.adapter();
    c.run = Box::new(move |_| {
        assert!(fs::write(&exe, b"not allowed").is_err());
        assert!(fs::rename(&exe, exe.with_extension("old")).is_err());
        Ok(())
    });
    c.begin_add_account().unwrap();
    let id = c.accounts().unwrap().remove(0).id;
    let home = f.0.join(".codex-perch").join(&id).join("home");
    fs::remove_dir(&home).unwrap();
    c.run = Box::new(|_| panic!("must never open an absent profile"));
    assert!(c.switch(&id).is_err());
    assert!(!home.exists());
}

#[test]
fn quota_result_is_fetched_only_from_selected_managed_fixture_and_never_opens_a_terminal() {
    let fixture = Fixture::new();
    fixture.install();
    let (mut c, rx) = fixture.adapter();
    c.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let id = c.accounts().unwrap().remove(0).id;
    c.probe = |exe, user, session| {
        assert!(exe.starts_with(user.join(r".codex\packages\standalone")));
        assert!(session.work.starts_with(user.join(".codex-perch")));
        assert_eq!(session.home.parent(), session.work.parent());
        let marker = session.work.join("probe-called");
        std::fs::write(marker, b"offline").unwrap();
        Ok(limits::Snapshot {
            buckets: vec![],
            available_resets: Some(2),
        })
    };
    assert!(
        matches!(c.refresh_credits(&id),Ok(CreditsState::Usage(v)) if v.lines==["可用重置次数：2"])
    );
    assert!(
        fixture
            .0
            .join(".codex-perch")
            .join(&id)
            .join(r"work\probe-called")
            .exists()
    );
    assert_eq!(
        c.refresh_credits("../unknown"),
        Err(PlatformError::AccountNotFound)
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn failed_delivery_rolls_back_only_new_reference_and_ignores_real_login_outcome() {
    let f = Fixture::new();
    f.install();
    let (mut c, rx) = f.adapter();
    c.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let entries = c.accounts().unwrap();
    c.run = Box::new(|_| Err(PlatformError::System));
    assert_eq!(c.begin_add_account(), Err(PlatformError::System));
    assert_eq!(c.switch(&entries[0].id), Err(PlatformError::System));
    assert_eq!(c.accounts().unwrap(), entries);
}

#[test]
fn malformed_or_oversized_index_cannot_be_used_as_a_directory_selector() {
    let f = Fixture::new();
    f.install();
    let (mut c, rx) = f.adapter();
    let index = f.index();
    fs::create_dir_all(index.parent().unwrap()).unwrap();
    let row =
        serde_json::json!({"id":"cdx-0123456789abcdef01234567","label":"fixture","last_ms":null});
    for bad in [
        serde_json::json!({"version":1,"entries":[row,row]}).to_string(),
        serde_json::json!({"version":1,"entries":[{"id":"../other","label":"x"}]}).to_string(),
        serde_json::json!({"version":2,"entries":[]}).to_string(),
        serde_json::json!({"version":1,"path":"other","entries":[]}).to_string(),
        "x".repeat(256 * 1024 + 1),
    ] {
        fs::write(&index, &bad).unwrap();
        assert!(c.accounts().is_err() && c.begin_add_account().is_err());
        assert!(c.switch("../other").is_err());
        assert_eq!(fs::read_to_string(&index).unwrap(), bad);
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn concurrent_edits_and_existing_directories_never_replace_a_profile() {
    let f = Fixture::new();
    f.install();
    let (mut c, rx) = f.adapter();
    let guard = profiles::Store::edit(&f.0).unwrap();
    assert!(c.begin_add_account().is_err());
    drop(guard);
    c.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let original = c.accounts().unwrap();
    assert!(profiles::Session::open(&f.0, &original[0].id, true).is_err());
    assert_eq!(c.accounts().unwrap(), original);
    assert!(rx.try_recv().is_err());
}

#[test]
fn invalid_alias_and_hard_linked_index_or_backup_rejected_before_writes() {
    let f = Fixture::new();
    f.install();
    let (mut c, rx) = f.adapter();
    c.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let id = c.accounts().unwrap().remove(0).id;
    let index = f.index();
    let before = fs::read(&index).unwrap();
    for label in [" ", "test\ninvisible", &"字".repeat(81)] {
        assert!(c.rename(&id, label).is_err());
    }
    let bak = index.with_file_name("profiles.json.2.bak");
    let other = f.0.join("marker");
    fs::write(&other, b"untouched").unwrap();
    fs::hard_link(&other, &bak).unwrap();
    assert!(c.rename(&id, "new").is_err());
    assert_eq!(fs::read(other).unwrap(), b"untouched");
    assert_eq!(fs::read(&index).unwrap(), before);
    fs::hard_link(&index, f.0.join("linked")).unwrap();
    assert!(c.accounts().is_err());
    assert!(rx.try_recv().is_err());
}
