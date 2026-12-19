use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

pub(super) struct TempDir(PathBuf);

impl TempDir {
    pub(super) fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-paths-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub(super) fn touch(&self, relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, b"fixture").unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn auth_path_follows_migration_markers() {
    for (edition, file, data_dir) in [
        (Edition::China, "workbuddy-desktop.info", ".workbuddy"),
        (
            Edition::International,
            "workbuddy-desktop-ai.info",
            ".workbuddy-ai",
        ),
    ] {
        // 没有任何迁移痕迹 → 旧位置
        let dir = TempDir::new("auth-legacy");
        let home = dir.0.join("home");
        let local = dir.0.join("local");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&local).unwrap();
        let expected_legacy = local
            .join("CodeBuddyExtension")
            .join("Data")
            .join("Public")
            .join("auth")
            .join(file);
        assert_eq!(auth_path_from(&home, &local, edition), expected_legacy);

        let expected_new = home.join(data_dir).join("auth").join(file);
        // 新位置有登录文件
        dir.touch(&format!("home/{data_dir}/auth/{file}"));
        assert_eq!(auth_path_from(&home, &local, edition), expected_new);
        fs::remove_file(&expected_new).unwrap();
        // 新位置有迁移标记
        dir.touch(&format!("home/{data_dir}/auth/{file}.migrated"));
        assert_eq!(auth_path_from(&home, &local, edition), expected_new);
        fs::remove_file(
            home.join(data_dir)
                .join("auth")
                .join(format!("{file}.migrated")),
        )
        .unwrap();
        // 新位置有登出标记
        dir.touch(&format!("home/{data_dir}/auth/{file}.logged-out"));
        assert_eq!(auth_path_from(&home, &local, edition), expected_new);
    }
}

#[test]
fn logged_out_markers_do_not_collide_between_editions() {
    let legacy_dir = Path::new(r"C:\Users\x\AppData\Local\CodeBuddyExtension\Data\Public\auth");
    let cn = marker_for(&legacy_dir.join(auth_file_name(Edition::China)));
    let intl = marker_for(&legacy_dir.join(auth_file_name(Edition::International)));
    assert_ne!(cn, intl);
    assert!(cn.ends_with("workbuddy-desktop.info.logged-out"));
    assert!(intl.ends_with("workbuddy-desktop-ai.info.logged-out"));
}

#[test]
fn same_install_path_matches_shim_and_versioned_payloads() {
    let root = Path::new(r"D:\Program Files\WorkBuddy");
    assert!(same_install_path(
        Path::new(r"D:\Program Files\WorkBuddy\WorkBuddy.exe"),
        root,
        Edition::China
    ));
    assert!(same_install_path(
        Path::new(r"d:/program files/workbuddy/versions/5.13.1/WorkBuddy-app.exe"),
        root,
        Edition::China
    ));
    assert!(!same_install_path(
        Path::new(r"D:\Program Files\WorkBuddy\RepairApp.exe"),
        root,
        Edition::China
    ));
    assert!(!same_install_path(
        Path::new(r"D:\Program Files\WorkBuddyAI\versions\5.12.4\WorkBuddyAI-app.exe"),
        root,
        Edition::China
    ));
    assert!(!same_install_path(
        Path::new(r"D:\Program Files\WorkBuddy\versions-old\x.exe"),
        root,
        Edition::China
    ));
}

#[test]
fn ambiguous_process_names_and_foreign_installs_do_not_mean_stopped() {
    let root = PathBuf::from(r"D:\Apps\WorkBuddy");
    let install = Install {
        executable: root.join("WorkBuddy.exe"),
        root,
    };
    let process = |name: &str, exe: Option<&str>| ProcessInfo {
        pid: 4242,
        image_name: name.into(),
        executable: exe.map(PathBuf::from),
    };
    for (proc, expected) in [
        (process("WorkBuddy.exe", None), ClientPresence::Unverified),
        (
            process("WorkBuddy.exe", Some(r"D:\Other\WorkBuddy.exe")),
            ClientPresence::Unverified,
        ),
        (
            process(
                "WorkBuddy-app.exe",
                Some(r"D:\Apps\WorkBuddy\versions\5.13.1\WorkBuddy-app.exe"),
            ),
            ClientPresence::Running,
        ),
        (
            process(
                "Repair.exe",
                Some(r"D:\Apps\WorkBuddy\versions\5.13.1\Repair.exe"),
            ),
            ClientPresence::Stopped,
        ),
        (
            process(
                "WorkBuddyAI.exe",
                Some(r"D:\Apps\WorkBuddy\WorkBuddyAI.exe"),
            ),
            ClientPresence::Stopped,
        ),
    ] {
        assert_eq!(
            classify_processes(&install, Edition::China, &[proc]),
            expected
        );
    }
    assert!(!same_install_path(
        Path::new(r"D:\Apps\WorkBuddy\versions\5.13.1\Repair.exe"),
        &install.root,
        Edition::China
    ));
    assert!(!same_install_path(
        Path::new(r"D:\Apps\WorkBuddy\versions\unconfirmed\WorkBuddy-app.exe"),
        &install.root,
        Edition::China
    ));
}

#[test]
fn install_from_process_handles_shim_and_payload() {
    let dir = TempDir::new("process");
    let root = dir.0.join("WorkBuddy");
    dir.touch("WorkBuddy/WorkBuddy.exe");
    dir.touch("WorkBuddy/versions/5.13.1/WorkBuddy-app.exe");

    let from_payload = install_from_process(
        &root
            .join("versions")
            .join("5.13.1")
            .join("WorkBuddy-app.exe"),
        Edition::China,
    )
    .unwrap();
    assert_eq!(from_payload.root, root);
    assert_eq!(from_payload.executable, root.join("WorkBuddy.exe"));

    let from_shim = install_from_process(&root.join("WorkBuddy.exe"), Edition::China).unwrap();
    assert_eq!(from_shim.root, root);

    // 另一个区服的名字不能匹配
    assert!(
        install_from_process(
            &root
                .join("versions")
                .join("5.13.1")
                .join("WorkBuddy-app.exe"),
            Edition::International
        )
        .is_none()
    );
    // 路径形状不对（缺少 versions 目录）
    assert!(
        install_from_process(
            &root.join("5.13.1").join("WorkBuddy-app.exe"),
            Edition::China
        )
        .is_none()
    );
}

#[test]
fn electron_payload_picks_highest_version_then_flat_layout() {
    let dir = TempDir::new("payload");
    let root = dir.0.join("WorkBuddy");
    dir.touch("WorkBuddy/WorkBuddy.exe");
    dir.touch("WorkBuddy/versions/5.9.0/resources/app.asar");
    dir.touch("WorkBuddy/versions/5.9.0/WorkBuddy-app.exe");
    dir.touch("WorkBuddy/versions/5.13.1/resources/app.asar");
    dir.touch("WorkBuddy/versions/5.13.1/WorkBuddy-app.exe");
    dir.touch("WorkBuddy/versions/5.13.10/resources/app.asar");
    dir.touch("WorkBuddy/versions/5.13.10/WorkBuddy-app.exe");
    // 没有 app exe 的版本目录应被跳过
    dir.touch("WorkBuddy/versions/9.9.9/resources/app.asar");
    // 没有 app.asar 的目录也应被跳过
    dir.touch("WorkBuddy/versions/10.0.0/WorkBuddy-app.exe");

    let install = Install {
        root: root.clone(),
        executable: root.join("WorkBuddy.exe"),
    };
    let payload = electron_payload(&install, Edition::China).unwrap();
    assert_eq!(payload.version, "5.13.10");
    assert_eq!(
        payload.executable,
        root.join("versions")
            .join("5.13.10")
            .join("WorkBuddy-app.exe")
    );
    assert!(payload.modules.contains("credential-protection.js"));
    assert!(payload.modules.contains("|"));
    assert_eq!(payload.modules.split('|').count(), 3);

    // 扁平布局回退
    let flat_dir = TempDir::new("flat");
    let flat_root = flat_dir.0.join("WorkBuddyAI");
    flat_dir.touch("WorkBuddyAI/WorkBuddyAI.exe");
    flat_dir.touch("WorkBuddyAI/resources/app.asar");
    let flat = Install {
        root: flat_root.clone(),
        executable: flat_root.join("WorkBuddyAI.exe"),
    };
    let payload = electron_payload(&flat, Edition::International).unwrap();
    assert_eq!(payload.executable, flat_root.join("WorkBuddyAI.exe"));
    assert_eq!(payload.version, "");
    assert!(payload.modules.contains("app.asar"));
}

#[test]
fn migrated_data_junction_uses_physical_files_only() {
    use super::super::transaction::checked_entry;
    use crate::core::test_junction as junction;
    let tmp = TempDir::new("junction");
    let home = tmp.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let file = tmp.touch("data/auth/workbuddy-desktop.info");
    let root = home.join(".workbuddy");
    junction(&root, &tmp.0.join("data"));
    let path = auth_path_from(&home, &tmp.0, Edition::China);
    assert_eq!(path, file);
    assert!(checked_entry(&path).unwrap());
    assert!(checked_entry(&root.join("auth/workbuddy-desktop.info")).is_err());
    junction(&tmp.0.join("data/nested"), &home);
    assert!(checked_entry(&tmp.0.join("data/nested/file")).is_err());
}

#[test]
fn only_directory_junctions_and_symlinks_are_followed() {
    use super::super::transaction::checked_directory;

    assert!(follows_reparse_tag(IO_REPARSE_TAG_MOUNT_POINT));
    assert!(follows_reparse_tag(IO_REPARSE_TAG_SYMLINK));
    // 应用执行链接、云文件、Linux 子系统套接字等其余重解析点一律不跟随。
    for tag in [0x8000_001b, 0x9000_001f, 0x8000_0023, 0, u32::MAX] {
        assert!(!follows_reparse_tag(tag), "{tag:#010x}");
    }
    // 符号链接的相对目标与网络目标没有可核实的本机固定盘盘符，过不了目标校验。
    assert!(!checked_directory(Path::new(r"..\moved")));
    assert!(!checked_directory(Path::new(r"\\server\share\moved")));
}

#[test]
fn migrated_data_symlink_uses_physical_files_only() {
    use super::super::transaction::checked_entry;
    let tmp = TempDir::new("symlink");
    let home = tmp.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let file = tmp.touch("data/auth/workbuddy-desktop.info");
    let root = home.join(".workbuddy");
    // 创建符号链接需要开发者模式或提权。没有权限时这条原生行为在本机测不了，
    // 只跳过这一项；标签判定与目标校验由上一个用例覆盖。
    if let Err(error) = std::os::windows::fs::symlink_dir(tmp.0.join("data"), &root) {
        assert_eq!(error.raw_os_error(), Some(1314), "{error}");
        eprintln!("未实测：本机没有创建符号链接的权限（需要开发者模式或提权）。");
        return;
    }
    let path = auth_path_from(&home, &tmp.0, Edition::China);
    assert_eq!(path, file);
    assert!(checked_entry(&path).unwrap());
    assert!(checked_entry(&root.join("auth/workbuddy-desktop.info")).is_err());
}
