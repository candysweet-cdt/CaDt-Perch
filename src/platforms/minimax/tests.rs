//! 全部使用临时合成目录及截获命令的 runner；不执行任何外部程序。
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

// 仅匹配临时目录中的两个“mock”脚本和模拟运行时；从不执行测试安装。
const FIXTURE_PINS: integrity::Pins = integrity::Pins {
    cli: &[(
        "0.8.8",
        "c98349d49d65e599cbf604df4810b67c81a941fbf7ebd08366e0f65fe8fc4aac",
    )],
    node: &["ec864fe99b539704b8872ac591067ef22d836a8d942087f2dba274b301ebe6e5"],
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
        self.for_edition(Edition::China)
    }
    fn for_edition(&self, edition: Edition) -> (MiniMax, mpsc::Receiver<Vec<String>>) {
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
            runtime_overridden: || false,
            pins: &FIXTURE_PINS,
        };
        (
            MiniMax {
                id: PlatformId::new(PlatformKind::MiniMax, edition),
                paths,
                run,
                hooks: TestHooks::default(),
            },
            rx,
        )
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
            &release.join(if versioned {
                ".mcode-launcher.ps1"
            } else {
                "mcode.ps1"
            }),
            r"runtime\node-v24.2.0-win-x64\node.exe node_modules\@minimax-ai\code\cli.js",
        );
        let package = release.join(r"node_modules\@minimax-ai\code");
        write(
            &package.join("package.json"),
            r#"{"name":"@minimax-ai/code","version":"0.8.8","bin":{"mcode":"cli.js"}}"#,
        );
        let entry = package.join("cli.js");
        write(&entry, "mock");
        write(&package.join("chunks/main-EXAMPLE.js"), "mock");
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
fn explicit_cli_selection_is_verified_private_and_used_after_restart() {
    let f = Fixture::new();
    f.install(true);
    let path = f.0.join("自定义 MiniMax 终端");
    fs::rename(f.0.join(".minimax-code"), &path).unwrap();
    let (m, rx) = f.platform();
    assert_eq!(m.detect(), Err(PlatformError::NotInstalled));
    let launcher = path.join("mcode.cmd");
    assert!(m.paths.select(&launcher).is_ok());
    assert!(rx.try_recv().is_err());
    let receipt = fs::read(f.0.join(".cadt-perch/minimax-locations.v1.bin")).unwrap();
    assert!(
        !receipt
            .windows(b"mcode.cmd".len())
            .any(|w| w == b"mcode.cmd")
    );
    for edition in [Edition::China, Edition::International] {
        let (restarted, other_rx) = f.for_edition(edition);
        assert_eq!(restarted.detect().unwrap().version, "0.8.8");
        let cli = restarted.paths.detect().unwrap();
        let id = format!("{}0123456789abcdef01234567", profile::prefix(edition));
        let cmd = restarted
            .paths
            .command(&cli, edition, &id, Action::Create)
            .unwrap();
        assert_eq!(
            cmd.get_program(),
            path.join(r"runtime\node-v24.2.0-win-x64\node.exe")
        );
        assert_eq!(
            cmd.get_args().next().unwrap(),
            path.join(r"releases\0.8.8\node_modules\@minimax-ai\code\cli.js")
        );
        assert!(other_rx.try_recv().is_err());
    }
    fs::remove_file(&launcher).unwrap();
    f.install(false);
    assert!(
        f.platform().0.detect().is_err(),
        "失效的手选安装不能悄悄替换"
    );
    m.paths.restore_auto().unwrap();
    assert!(f.platform().0.detect().is_ok());
    assert!(rx.try_recv().is_err());
}

#[test]
fn bad_selections_never_erase_a_previous_choice_or_launch_a_shell() {
    let f = Fixture::new();
    f.install(false);
    let (m, rx) = f.platform();
    m.paths
        .select(&f.0.join(".minimax-code/mcode.ps1"))
        .unwrap();
    let receipt = f.0.join(".cadt-perch/minimax-locations.v1.bin");
    let before = fs::read(&receipt).unwrap();
    for name in [
        "mmc.exe",
        "mcode.cmd",
        "mcode.ps1",
        "MiniMax Code.exe",
        "Uninstall MiniMax Code.exe",
        "mcode.exe",
        "cli.js",
        "node.exe",
    ] {
        let wrong = f.0.join("wrong").join(name);
        write(&wrong, "not a trusted install");
        assert!(m.paths.select(&wrong).is_err());
        assert_eq!(fs::read(&receipt).unwrap(), before);
    }
    assert!(
        m.paths
            .select(Path::new(r"\\server\share\MiniMax Code.exe"))
            .is_err()
    );
    assert!(m.paths.select(Path::new(r".\mcode.cmd")).is_err());
    let entry = f.install(false);
    write(&entry, "modified bundle");
    assert!(
        m.paths
            .select(&f.0.join(".minimax-code/mcode.ps1"))
            .is_err()
    );
    assert_eq!(fs::read(&receipt).unwrap(), before);
    assert!(rx.try_recv().is_err());
}

#[test]
fn missing_install_does_not_write_or_run() {
    let f = Fixture::new();
    let (mut m, rx) = f.platform();
    assert_eq!(m.id().key(), "minimax-cn");
    assert_eq!(
        f.for_edition(Edition::International).0.id().key(),
        "minimax-intl"
    );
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
        assert!(profile::valid_id(id, Edition::China));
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
    // 数据位置冲突与仅运行时冲突（安装目录 / node 选项）都拒绝 CLI 配置的启动与新建。
    m.paths.overridden = || true;
    assert!(m.switch(&id).is_err());
    assert!(m.begin_add_account().is_err());
    m.paths.overridden = || false;
    m.paths.runtime_overridden = || true;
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
        &f.0.join(r".minimax-code\releases\0.8.8\.mcode-launcher.ps1"),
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
        runtime_overridden: || false,
        pins: &FIXTURE_PINS,
    };
    write(
        &launcher,
        &format!(r"{} node_modules\@minimax-ai\code\cli.js", node.display()),
    );
    let cli = paths.detect().unwrap();
    let id = "perchcn0123456789abcdef01234567";
    let command = paths
        .command(&cli, Edition::China, id, Action::Create)
        .unwrap();
    assert_eq!(command.get_program(), node.as_os_str());
    assert_eq!(command.get_args().next(), Some(entry.as_os_str()));
    write(&launcher, &format!(r"{} other.js", node.display()));
    assert!(paths.detect().is_err());
    paths.program_files = None;
    write(&launcher, r"node node_modules\@minimax-ai\code\cli.js");
    assert!(paths.detect().is_err());
}

#[test]
fn explicit_login_retries_the_same_profile_without_assuming_identity() {
    let f = Fixture::new();
    let entry = f.install(true);
    for (edition, login, region) in [
        (Edition::China, "cn", "cn"),
        (Edition::International, "global", "en"),
    ] {
        let (mut m, rx) = f.for_edition(edition);
        m.begin_add_account().unwrap();
        let saved = m.accounts().unwrap();
        let id = &saved[0].id;
        let login_args = [
            entry.to_str().unwrap(),
            "login",
            "--region",
            login,
            "--profile",
            id,
        ];
        assert_eq!(rx.try_recv().unwrap(), login_args);
        assert!(profile::valid_id(id, edition));
        assert!(m.switch(id).is_err());
        assert!(rx.try_recv().is_err());
        m.begin_profile_login(id).unwrap();
        assert_eq!(rx.try_recv().unwrap(), login_args);
        assert_eq!(m.accounts().unwrap(), saved);
        f.region(id, region);
        m.switch(id).unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            [entry.to_str().unwrap(), "--profile", id]
        );
        let opened = m.accounts().unwrap();
        assert!(!opened[0].current && opened[0].last_started_at.is_some());
        m.begin_profile_login(id).unwrap();
        assert_eq!(rx.try_recv().unwrap(), login_args);
        assert_eq!(m.accounts().unwrap(), opened);
        m.remove(id).unwrap();
        assert_eq!(
            m.begin_profile_login(id),
            Err(PlatformError::AccountNotFound)
        );
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn editions_reject_each_others_ids_files_and_preferences() {
    let f = Fixture::new();
    f.install(true);
    let (mut cn, cn_rx) = f.platform();
    let (mut intl, intl_rx) = f.for_edition(Edition::International);
    cn.begin_add_account().unwrap();
    let a = cn.accounts().unwrap().remove(0).id;
    assert!(intl.accounts().unwrap().is_empty());
    intl.begin_add_account().unwrap();
    let b = intl.accounts().unwrap().remove(0).id;
    cn_rx.try_recv().unwrap();
    intl_rx.try_recv().unwrap();
    assert_ne!(a, b);
    for (m, own, other, wrong) in [(&mut cn, &a, &b, "en"), (&mut intl, &b, &a, "cn")] {
        f.region(own, wrong);
        for id in [other, own] {
            assert!(m.switch(id).is_err());
            assert!(m.begin_profile_login(id).is_err());
        }
        assert!(m.rename(other, "测试").is_err());
        assert!(m.remove(other).is_err());
        assert!(!m.accounts().unwrap()[0].current);
    }
    let base = f.0.join(".cadt-perch");
    let intl_path = base.join("minimax-intl/profiles.json");
    let cn_path = base.join("minimax-cn/profiles.json");
    let swapped = fs::read(&cn_path).unwrap();
    fs::write(&intl_path, &swapped).unwrap();
    assert!(intl.accounts().is_err());
    assert!(intl.begin_profile_login(&a).is_err());
    assert_eq!(fs::read(&intl_path).unwrap(), swapped);
    assert!(cn_rx.try_recv().is_err() && intl_rx.try_recv().is_err());
}

#[test]
fn malformed_region_conflicting_environment_and_cancelled_retry_never_overwrite_reference() {
    let f = Fixture::new();
    f.install(false);
    let (mut m, rx) = f.platform();
    m.begin_add_account().unwrap();
    rx.try_recv().unwrap();
    let before = m.accounts().unwrap();
    let id = &before[0].id;
    let pref =
        f.0.join(format!(".minimax-{id}/preferences/mcode-region.json"));
    for bad in [
        r#"{"version":2,"regions":{"prod":"cn"}}"#,
        r#"{"version":1,"regions":{"prod":"en","prod":"cn"}}"#,
        "broken",
    ] {
        write(&pref, bad);
        assert!(m.begin_profile_login(id).is_err());
        assert!(m.switch(id).is_err());
        assert_eq!(fs::read_to_string(&pref).unwrap(), bad);
    }
    f.region(id, "cn");
    m.paths.overridden = || true;
    assert!(m.begin_profile_login(id).is_err());
    m.paths.overridden = || false;
    m.paths.runtime_overridden = || true;
    assert!(m.begin_profile_login(id).is_err());
    m.paths.runtime_overridden = || false;
    assert!(rx.try_recv().is_err());
    m.run = Box::new(|_| Err(io::Error::from(io::ErrorKind::Interrupted)));
    assert!(m.begin_profile_login(id).is_err());
    assert_eq!(m.accounts().unwrap(), before);
}

#[test]
fn launch_verifies_pinned_runtime_entry_and_chunks_after_layout_detection() {
    let f = Fixture::new();
    let entry = f.install(true);
    let (mut m, rx) = f.platform();
    m.paths.pins = &integrity::RELEASES;
    assert!(m.detect().is_ok());
    assert!(m.begin_add_account().is_err());
    m.paths.pins = &FIXTURE_PINS;
    let chunk = entry.parent().unwrap().join("chunks/main-EXAMPLE.js");
    let node =
        f.0.join(r".minimax-code\runtime\node-v24.2.0-win-x64\node.exe");
    for file in [&node, &entry, &chunk] {
        write(file, "changed");
        assert!(m.begin_add_account().is_err());
        write(file, "mock");
    }
    let linked = f.0.join("linked");
    fs::hard_link(&entry, &linked).unwrap();
    assert!(m.begin_add_account().is_err());
    fs::remove_file(linked).unwrap();
    write(&chunk.with_file_name("unlisted.js"), "mock");
    assert!(m.begin_add_account().is_err());
    assert!(rx.try_recv().is_err());
    assert!(!f.0.join(".cadt-perch").exists());
}

#[test]
fn repair_installation_uses_only_the_selected_official_launcher() {
    let f = Fixture::new();
    f.install(true);
    let base = f.0.join(".minimax-code");
    let ptr = base.join("current");
    let original = base.join("releases/0.8.8");
    let repaired = "0.8.8-repair-123-0123456789abcdef0123456789abcdef";
    let dest = base.join("releases").join(repaired);
    fs::rename(&original, &dest).unwrap();
    write(&ptr, repaired);
    let ps = dest.join(".mcode-launcher.ps1");
    let cmd = dest.join(".mcode-launcher.cmd");
    fs::rename(&ps, &cmd).unwrap();
    let (mut m, rx) = f.platform();
    m.begin_add_account().unwrap();
    assert!(rx.try_recv().unwrap()[0].contains(repaired));
    let invalid = "0.8.8-repair-other";
    fs::rename(&dest, base.join("releases").join(invalid)).unwrap();
    write(&ptr, invalid);
    assert!(m.begin_add_account().is_err());
    assert!(rx.try_recv().is_err());
}

// ── 桌面账号库、快照切换与额度/签到规则（合成临时目录，不访问网络） ──

fn grant(access: &str, refresh: &str, expires_in: u64) -> super::auth::Grant {
    super::auth::Grant {
        access: access.into(),
        refresh: refresh.into(),
        expires_in,
    }
}

fn write_live_login(
    f: &Fixture,
    edition: Edition,
    epoch: &str,
    access: &str,
    refresh: &str,
    expires_in: u64,
) {
    let (auth_bytes, state_bytes) =
        super::auth::build_device_files(&f.0, edition, &grant(access, refresh, expires_in), epoch)
            .unwrap();
    let dir = super::auth::live_dir(&f.0, edition);
    super::auth::write_files(&dir, &auth_bytes, &state_bytes).unwrap();
}

fn desktop_platform(f: &Fixture, edition: Edition) -> MiniMax {
    let (mut m, _rx) = f.for_edition(edition);
    m.hooks.desktop = std::cell::RefCell::new(Some(super::desktop::Desktop::fixture()));
    m
}

#[test]
fn desktop_accounts_merge_with_cli_profiles_and_preserve_live_login() {
    let f = Fixture::new();
    f.install(true);
    write_live_login(&f, Edition::China, "epoch-a", "access-a", "refresh-a", 0);
    let (mut m, rx) = f.platform();
    m.hooks.desktop = std::cell::RefCell::new(Some(super::desktop::Desktop::fixture()));

    let saved = m.import_current().unwrap();
    assert!(saved.current);
    assert_eq!(saved.source, AccountSource::Desktop);
    assert!(!saved.label.trim().is_empty());

    // 快照文件是 DPAPI 密文，不包含明文令牌。
    let snapshot =
        f.0.join(".cadt-perch/minimax-cn/desktop/accounts")
            .join(format!("{}.dpapi", saved.id));
    let bytes = fs::read(&snapshot).unwrap();
    assert!(!bytes.windows(b"access-a".len()).any(|w| w == b"access-a"));

    // CLI 独立配置与桌面账号共存于列表；只有桌面账号可能标为当前。
    m.begin_add_account().unwrap();
    let _ = rx.try_recv().unwrap();
    let list = m.accounts().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, saved.id);
    assert!(list[0].current);
    assert_eq!(list[1].source, AccountSource::CliProfile);
    assert!(!list[1].current);

    m.rename(&saved.id, "我的桌面号").unwrap();
    assert_eq!(m.accounts().unwrap()[0].label, "我的桌面号");

    // 解绑只删除栖木快照，不改动官方登录文件。
    m.remove(&saved.id).unwrap();
    let list = m.accounts().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].source, AccountSource::CliProfile);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    assert_eq!(live.access, "access-a");
}

#[test]
fn desktop_switch_round_trips_and_rolls_back_when_launch_fails() {
    let f = Fixture::new();
    write_live_login(&f, Edition::China, "epoch-a", "access-a", "refresh-a", 0);
    let mut m = desktop_platform(&f, Edition::China);
    let a = m.import_current().unwrap();
    let store = super::desktop_store::DesktopStore::new(&f.0, Edition::China);
    let b = store
        .add_from_grant(&grant("access-b", "refresh-b", 0), None)
        .unwrap();

    m.switch(&b.id).unwrap();
    assert_eq!(m.hooks.launches.get(), 1);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    assert_eq!(live.access, "access-b");
    let list = m.accounts().unwrap();
    assert!(list.iter().find(|x| x.id == b.id).unwrap().current);
    assert!(!list.iter().find(|x| x.id == a.id).unwrap().current);
    // 切走前当前登录已回写快照 A。
    let snap_a = store.read_snapshot(&a.id).unwrap();
    let parsed_a = super::auth::parse_snapshot_files(
        &f.0,
        Edition::China,
        snap_a.auth_bytes,
        snap_a.state_bytes,
    )
    .unwrap()
    .unwrap();
    assert_eq!(parsed_a.access, "access-a");

    m.hooks.fail_launch.set(true);
    assert!(m.switch(&a.id).is_err());
    assert_eq!(m.hooks.launches.get(), 2);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    assert_eq!(live.access, "access-b");
    assert!(!store.root().join("switch-recovery-v1.dpapi").exists());
}

#[test]
fn desktop_switch_refuses_running_client_and_close_and_switch_needs_confirmation() {
    let f = Fixture::new();
    write_live_login(&f, Edition::China, "epoch-a", "access-a", "refresh-a", 0);
    let mut m = desktop_platform(&f, Edition::China);
    let _a = m.import_current().unwrap();
    let store = super::desktop_store::DesktopStore::new(&f.0, Edition::China);
    let b = store
        .add_from_grant(&grant("access-b", "refresh-b", 0), None)
        .unwrap();

    m.hooks.running.set(true);
    assert!(m.switch(&b.id).is_err());
    assert_eq!(m.hooks.launches.get(), 0);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    assert_eq!(live.access, "access-a");

    m.hooks.close_ok.set(false);
    assert!(m.close_and_switch(&b.id).is_err());
    assert!(m.hooks.running.get());
    assert_eq!(m.hooks.launches.get(), 0);

    m.hooks.close_ok.set(true);
    m.close_and_switch(&b.id).unwrap();
    assert!(!m.hooks.running.get());
    assert_eq!(m.hooks.launches.get(), 1);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    assert_eq!(live.access, "access-b");
    // CLI 配置或未知 id 不能走关闭并切换。
    assert!(
        m.close_and_switch("perchcn000000000000000000000000")
            .is_err()
    );
}

#[test]
fn runtime_overrides_block_cli_launch_but_not_desktop_accounts() {
    // 用户把官方 CLI 装到别的目录需要设置 MCODE_INSTALL_DIR；Node 开发者常驻 NODE_PATH / NODE_OPTIONS。
    // 它们只影响 node 与 CLI 安装，不该再拦住桌面账号的保存、切换与签到。
    let f = Fixture::new();
    f.install(false);
    write_live_login(&f, Edition::China, "epoch-a", "access-a", "refresh-a", 0);
    let (mut m, rx) = f.platform();
    m.hooks.desktop = std::cell::RefCell::new(Some(super::desktop::Desktop::fixture()));

    // CLI 独立配置：新建与打开仍被运行时覆盖拒绝，且不启动任何进程。
    m.paths.runtime_overridden = || true;
    assert!(m.begin_add_account().is_err());
    assert!(rx.try_recv().is_err());
    assert!(m.profiles().load().unwrap().entries.is_empty());

    // 桌面账号：保存当前与切换不再因运行时覆盖而拒绝。
    let _a = m.import_current().unwrap();
    let store = super::desktop_store::DesktopStore::new(&f.0, Edition::China);
    let b = store
        .add_from_grant(&grant("access-b", "refresh-b", 0), None)
        .unwrap();
    m.switch(&b.id).unwrap();
    assert_eq!(m.hooks.launches.get(), 1);

    // 签到入口：客户端运行中且令牌过期时在联网前就返回“运行中”提示；若仍被环境闸门拦下，
    // 这里拿到的会是“启动环境已指定其他 MiniMax 配置”。
    m.hooks.running.set(true);
    let refused = m.claim_daily(&b.id).unwrap_err().to_string();
    assert!(refused.contains("正在运行"), "{refused}");
    match m.refresh_credits(&b.id).unwrap() {
        CreditsState::Unavailable(reason) => assert!(reason.contains("正在运行"), "{reason}"),
        other => panic!("应在联网前返回运行中提示，得到 {other:?}"),
    }

    // 数据目录 / 区服类覆盖仍然同时拒绝桌面操作与 CLI 启动。
    m.paths.overridden = || true;
    m.hooks.running.set(false);
    for outcome in [m.switch(&b.id).map(|_| ()), m.import_current().map(|_| ())] {
        assert!(outcome.unwrap_err().to_string().contains("启动环境已指定"));
    }
    let refused = m.claim_daily(&b.id).unwrap_err().to_string();
    assert!(refused.contains("启动环境已指定"), "{refused}");
    assert_eq!(m.hooks.launches.get(), 1);
}

#[test]
fn quota_token_rules_never_refresh_running_current_login() {
    let f = Fixture::new();
    write_live_login(&f, Edition::China, "epoch-a", "access-a", "refresh-a", 0);
    let store = super::desktop_store::DesktopStore::new(&f.0, Edition::China);
    let live = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    let saved = store.save_live(&live, None).unwrap();

    // 尚未过期时不刷新、不访问网络。
    write_live_login(
        &f,
        Edition::China,
        "epoch-a",
        "access-fresh",
        "refresh-a",
        3600,
    );
    let fresh = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    let saved_fresh = store.save_live(&fresh, None).unwrap();
    assert_eq!(saved_fresh.id, saved.id);
    assert!(matches!(
        super::quota::ensure_token(&store, &saved.id, true).unwrap(),
        super::quota::TokenOutcome::Ready(token) if token == "access-fresh"
    ));

    // 已过期的当前登录且客户端运行中：不刷新，只报不可用。
    write_live_login(&f, Edition::China, "epoch-a", "access-old", "refresh-a", 0);
    let stale = super::auth::read_live(&f.0, Edition::China)
        .unwrap()
        .unwrap();
    let _ = store.save_live(&stale, None).unwrap();
    match super::quota::ensure_token(&store, &saved.id, true).unwrap() {
        super::quota::TokenOutcome::Unavailable(reason) => assert!(reason.contains("正在运行")),
        _ => panic!("expected unavailable while client is running"),
    }
}

#[test]
fn international_checkin_is_not_claimed_and_has_no_network_side_effect() {
    let f = Fixture::new();
    write_live_login(
        &f,
        Edition::International,
        "epoch-i",
        "access-i",
        "refresh-i",
        0,
    );
    let mut m = desktop_platform(&f, Edition::International);
    let saved = m.import_current().unwrap();
    m.hooks.running.set(true);
    assert_eq!(
        m.refresh_checkin(&saved.id).unwrap(),
        CheckinState::Unavailable
    );
    assert!(matches!(
        m.claim_daily(&saved.id),
        Err(PlatformError::Message(msg)) if msg.contains("国际版")
    ));
    assert!(matches!(
        m.refresh_credits(&saved.id).unwrap(),
        CreditsState::Unavailable(reason) if reason.contains("正在运行")
    ));
}
