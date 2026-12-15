//! 全部使用临时合成目录及截获命令的 runner；不执行任何外部程序。
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "perch mini test {}",
            secret::random_hex(8).unwrap()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn platform(&self) -> (MiniMax, mpsc::Receiver<Vec<String>>) {
        let (tx, rx) = mpsc::channel();
        let node = self
            .0
            .join(r".minimax-code\runtime\node-v24.2.0-win-x64\node.exe");
        let home = self.0.clone();
        let run = Box::new(move |cmd: &mut Command| {
            assert_eq!(cmd.get_program(), node.as_os_str());
            assert_eq!(cmd.get_current_dir(), Some(home.as_path()));
            let args: Vec<_> = cmd
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_string())
                .collect();
            let env: Vec<_> = cmd.get_envs().collect();
            assert_eq!(
                env,
                vec![(
                    std::ffi::OsStr::new("MINIMAX_PROFILE"),
                    Some(std::ffi::OsStr::new(args.last().unwrap()))
                )]
            );
            tx.send(args).unwrap();
            Ok(())
        });
        let paths = Locations {
            home: self.0.clone(),
            program_files: None,
            overridden: || false,
        };
        (MiniMax { paths, run }, rx)
    }

    fn install(&self, versioned: bool) -> PathBuf {
        let base = self.0.join(".minimax-code");
        write(&base.join(r"runtime\node-v24.2.0-win-x64\node.exe"), "mock");
        let release = if versioned {
            write(&base.join("current"), "0.8.8\r\n");
            write(&base.join("mcode.cmd"), "mock");
            base.join(r"releases\0.8.8")
        } else {
            base
        };
        write(
            &release.join("mcode.ps1"),
            r"runtime\node-v24.2.0-win-x64\node.exe node_modules\@minimax-ai\code\cli.js",
        );
        let package = release.join(r"node_modules\@minimax-ai\code");
        write(
            &package.join("package.json"),
            r#"{"name":"@minimax-ai/code","version":"0.8.8","bin":{"mcode":"cli.js"}}"#,
        );
        let entry = package.join("cli.js");
        write(&entry, "mock");
        entry
    }

    fn region(&self, id: &str, region: &str) {
        let path = self
            .0
            .join(format!(".minimax-{id}"))
            .join(r"preferences\mcode-region.json");
        write(
            &path,
            &serde_json::json!({"version":1,"regions":{"prod":region}}).to_string(),
        );
    }
}
fn write(path: &Path, s: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, s).unwrap();
}

#[test]
fn missing_install_does_not_write_or_run() {
    let f = Fixture::new();
    let (mut m, rx) = f.platform();
    assert_eq!(m.id().key(), "minimax-cn");
    assert!(MiniMax::new(Edition::International).is_err());
    assert_eq!(m.detect(), Err(PlatformError::NotInstalled));
    assert_eq!(m.begin_add_account(), Err(PlatformError::NotInstalled));
    assert!(m.accounts().unwrap().is_empty());
    assert!(!f.0.join(".cadt-perch").exists());
    assert!(rx.try_recv().is_err());
}

#[test]
fn domestic_profiles_a_b_a_are_independent() {
    let f = Fixture::new();
    let entry = f.install(true);
    let cli = entry.to_str().unwrap();
    let (mut m, rx) = f.platform();
    assert_eq!(m.detect().unwrap().version, "0.8.8");
    assert!(rx.try_recv().is_err());
    for _ in 0..2 {
        m.begin_add_account().unwrap();
    }
    let accounts = m.accounts().unwrap();
    let a = accounts[0].id.as_str();
    let b = accounts[1].id.as_str();
    assert_ne!(a, b);
    for id in [a, b] {
        assert!(profile::valid_id(id));
        assert_eq!(
            rx.try_recv().unwrap(),
            [cli, "login", "--region", "cn", "--profile", id]
        );
        f.region(id, "cn");
    }
    m.rename(a, "会话 A & 同步").unwrap();
    for id in [a, b, a] {
        m.switch(id).unwrap();
        assert_eq!(rx.try_recv().unwrap(), [cli, "--profile", id]);
    }
    assert!(
        m.accounts()
            .unwrap()
            .iter()
            .all(|v| !v.current && v.last_started_at.is_some())
    );
    assert_eq!(f.platform().0.accounts().unwrap()[0].label, "会话 A & 同步");
    assert!(m.rename(a, "").is_err());
    assert!(m.rename(a, &"字".repeat(81)).is_err());
    let marker = f.0.join(format!(".minimax-{a}")).join("preserve");
    write(&marker, "keep");
    m.remove(a).unwrap();
    assert_eq!(fs::read_to_string(marker).unwrap(), "keep");
    assert_eq!(m.switch(a), Err(PlatformError::AccountNotFound));
    assert_eq!(m.accounts().unwrap()[0].id, b);
    assert!(rx.try_recv().is_err());
}

#[test]
fn missing_or_foreign_region_and_environment_overrides_fail_closed() {
    let f = Fixture::new();
    f.install(false);
    let (mut m, rx) = f.platform();
    m.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let id = m.accounts().unwrap().remove(0).id;
    assert!(m.switch(&id).is_err());
    f.region(&id, "en");
    assert!(m.switch(&id).is_err());
    f.region(&id, "cn");
    m.paths.overridden = || true;
    assert!(m.switch(&id).is_err());
    assert!(m.begin_add_account().is_err());
    assert_eq!(m.accounts().unwrap().len(), 1);
    assert!(rx.try_recv().is_err());
}

#[test]
fn status_usage_and_checkin_are_guides_not_writes() {
    let f = Fixture::new();
    f.install(false);
    let (mut m, rx) = f.platform();
    m.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let id = m.accounts().unwrap().remove(0).id;
    let path = f.0.join(r".cadt-perch\minimax-cn\profiles.json");
    let before = fs::read(&path).unwrap();
    assert!(m.import_current().is_err());
    assert_eq!(
        m.refresh_credits(&id),
        Ok(CreditsState::Unavailable(STATUS.into()))
    );
    assert_eq!(m.refresh_checkin(&id), Ok(CheckinState::Unavailable));
    assert_eq!(
        m.claim_daily(&id),
        Err(PlatformError::Message(CHECKIN.into()))
    );
    assert_eq!(
        m.claim_daily("missing"),
        Err(PlatformError::AccountNotFound)
    );
    assert_eq!(fs::read(path).unwrap(), before);
    assert!(rx.try_recv().is_err());
}

#[test]
fn failed_or_cancelled_start_does_not_leave_an_account() {
    let f = Fixture::new();
    f.install(false);
    let (mut m, _) = f.platform();
    for kind in [
        io::ErrorKind::Interrupted,
        io::ErrorKind::NotFound,
        io::ErrorKind::PermissionDenied,
    ] {
        m.run = Box::new(move |_| Err(io::Error::new(kind, "fixture marker")));
        let err = m.begin_add_account().unwrap_err();
        assert!(!err.to_string().contains("fixture marker"));
        assert!(m.accounts().unwrap().is_empty());
    }
}

#[test]
fn unknown_layout_no_path_fallback_or_second_command() {
    let f = Fixture::new();
    let entry = f.install(true);
    let (mut m, rx) = f.platform();
    let pointer = f.0.join(r".minimax-code\current");
    for value in ["../other", r"C:\other", "0.8.8 & rem", "0.8.8/..", "0.8.8."] {
        write(&pointer, value);
        assert!(m.begin_add_account().is_err());
    }
    write(&pointer, "0.8.8");
    let metadata = entry.with_file_name("package.json");
    for (name, version, bin) in [
        ("@other/tool", "0.8.8", "cli.js"),
        ("@minimax-ai/code", "0.1.0", "cli.js"),
        ("@minimax-ai/code", "0.8.8", "other.js"),
    ] {
        write(
            &metadata,
            &serde_json::json!({"name":name,"version":version,"bin":{"mcode":bin}}).to_string(),
        );
        assert!(m.begin_add_account().is_err());
    }
    f.install(true);
    write(
        &f.0.join(r".minimax-code\releases\0.8.8\mcode.ps1"),
        "node.exe @args",
    );
    assert!(m.begin_add_account().is_err());
    assert!(rx.try_recv().is_err());
    assert!(!f.0.join(".cadt-perch").exists());
}

#[test]
fn untrusted_config_is_preserved_and_never_forwarded() {
    let f = Fixture::new();
    f.install(false);
    let (mut m, rx) = f.platform();
    let path = f.0.join(r".cadt-perch\minimax-cn\profiles.json");
    for id in [
        "default",
        "perchcn..",
        "--region",
        "perchglobal0123456789abcdef01234567",
        "a & b",
    ] {
        let contents =
            serde_json::json!({"version":1,"entries":[{"id":id,"label":"Example","last_ms":null}]})
                .to_string();
        write(&path, &contents);
        assert!(m.switch(id).is_err());
        assert!(m.begin_add_account().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn fixed_system_runtime_is_not_a_path_search_or_shell() {
    let f = Fixture::new();
    let entry = f.install(false);
    let program_files = f.0.join("Program Files");
    let node = program_files.join(r"nodejs\node.exe");
    write(&node, "mock");
    let launcher = f.0.join(r".minimax-code\mcode.ps1");
    let mut paths = Locations {
        home: f.0.clone(),
        program_files: Some(program_files),
        overridden: || false,
    };
    write(
        &launcher,
        &format!(r"{} node_modules\@minimax-ai\code\cli.js", node.display()),
    );
    let cli = paths.detect().unwrap();
    let id = "perchcn0123456789abcdef01234567";
    let command = paths.command(&cli, id, Action::Login).unwrap();
    assert_eq!(command.get_program(), node.as_os_str());
    assert_eq!(command.get_args().next(), Some(entry.as_os_str()));
    write(&launcher, &format!(r"{} other.js", node.display()));
    assert!(paths.detect().is_err());
    paths.program_files = None;
    write(&launcher, r"node node_modules\@minimax-ai\code\cli.js");
    assert!(paths.detect().is_err());
}
