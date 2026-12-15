//! 离线夹具：既不枚举真实进程或账号，也不启动应用、浏览器或发起授权。
use super::*;
use crate::core::process::ProcessInfo;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{VFT_APP, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO};

fn process(executable: Option<&str>) -> ProcessInfo {
    ProcessInfo {
        pid: 42,
        image_name: "ZCode.exe".into(),
        executable: executable.map(PathBuf::from),
    }
}

fn product(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn english_ui_does_not_override_china_target_or_imply_an_identity() {
    let mut client = ZCode::new(Edition::China);
    assert_eq!(client.id().key(), "zcode-cn");
    let steps = client.begin_add_account().unwrap_err().to_string();
    assert!(steps.contains("英文界面") && steps.contains("中国区"));
    assert!(steps.contains("BigModel") && steps.contains("浏览器授权"));
    assert!(client.accounts().unwrap().is_empty());
    assert!(client.import_current().is_err());
}

#[test]
fn dismissing_region_guide_changes_neither_region_and_leaves_no_pending_login() {
    let mut china = ZCode::new(Edition::China);
    let mut global = ZCode::new(Edition::International);
    let before = (china.id(), global.id());
    assert_ne!(before.0, before.1);
    // 指引不是写请求；用户关闭浏览器时无需成功回执或补偿性切号。
    let first = china.switch("same-local-label").unwrap_err();
    assert!(first.to_string().contains("中国区"));
    assert!(
        global
            .switch("same-local-label")
            .unwrap_err()
            .to_string()
            .contains("全球站")
    );
    assert_eq!(china.switch("same-local-label").unwrap_err(), first);
    assert_eq!((china.id(), global.id()), before);
    assert!(china.accounts().unwrap().is_empty());
    assert!(global.accounts().unwrap().is_empty());
}

#[test]
fn cannot_claim_or_infer_rewards_even_for_paid_plan_labels() {
    let mut client = ZCode::new(Edition::China);
    for id in ["paid-plan", "no-start-plan", "unknown"] {
        assert_eq!(
            client.refresh_credits(id),
            Ok(CreditsState::Unavailable(USAGE_STEPS.into()))
        );
        assert_eq!(client.refresh_checkin(id), Ok(CheckinState::Unavailable));
        let claim = client.claim_daily(id).unwrap_err().to_string();
        assert!(claim.contains("Start Plan") && !claim.contains(id));
        assert_eq!(
            client.rename(id, "other"),
            Err(PlatformError::AccountNotFound)
        );
        assert_eq!(client.remove(id), Err(PlatformError::AccountNotFound));
    }
    assert!(USAGE_STEPS.contains("个人套餐") && USAGE_STEPS.contains("组织"));
    assert!(USAGE_STEPS.contains("应用用量") && USAGE_STEPS.contains("无需退出"));
}

#[test]
fn only_fixed_official_guides_no_identity_parameters() {
    let pages = [INSTALL_URL, LOGIN_URL, USAGE_URL, HELP_URL];
    for (page, slug) in pages
        .into_iter()
        .zip(["install", "configuration", "usage-stats", "qa"])
    {
        assert_eq!(page, format!("https://zcode.z.ai/cn/docs/{slug}"));
    }
}

#[test]
fn custom_install_requires_matching_image_and_version_metadata() {
    let custom = r"D:\工具\ZCode\ZCODE.EXE";
    let other = process(Some(r"C:\Temp\ZCode.exe"));
    let processes = [other.clone(), other, process(Some(custom))];
    let mut attempts = 0;
    let result = detect::locate(&processes, [], |path| {
        attempts += 1;
        Ok((path == Path::new(custom)).then(|| "4.2.1".into()))
    });
    assert_eq!(attempts, 2);
    assert_eq!(
        result,
        Ok(Installation {
            version: "4.2.1".into(),
            running: true
        })
    );
}

#[test]
fn no_current_directory_unc_or_other_executable_probes() {
    for path in [
        "ZCode.exe",
        r"\\server\share\ZCode.exe",
        r"\\?\C:\Tools\ZCode.exe",
        r"C:\Tools\..\ZCode.exe",
        r"C:\Tools\Other.exe",
    ] {
        let result = detect::locate(&[process(Some(path))], [], |_| panic!("不应访问候选文件"));
        assert!(matches!(result, Err(PlatformError::Message(_))));
    }
}

#[test]
fn installed_without_visible_process_does_not_mean_logged_in() {
    let result = detect::locate(&[], [PathBuf::from(r"C:\Programs")], |path| {
        assert_eq!(path, Path::new(r"C:\Programs\ZCode\ZCode.exe"));
        Ok(Some(String::new()))
    });
    assert_eq!(
        result,
        Ok(Installation {
            version: String::new(),
            running: false
        })
    );
}

#[test]
fn missing_product_denied_access_and_unknown_running_are_distinct() {
    let roots = [PathBuf::from(r"C:\Programs")];
    assert_eq!(
        detect::locate(&[], roots.clone(), |_| Ok(None)),
        Err(PlatformError::NotInstalled)
    );
    assert!(matches!(
        detect::locate(&[], roots.clone(), |_| Err(())),
        Err(PlatformError::Message(_))
    ));
    let hidden = detect::locate(&[process(None)], roots, |_| Ok(Some("1.0.0".into())));
    assert!(matches!(hidden, Err(PlatformError::Message(_))));
}

#[test]
fn exact_utf16_product_not_a_filename_or_substring() {
    for name in ["ZCode", "zcode\0", "ZCODE\0"] {
        assert!(version::is_zcode(&product(name)));
    }
    for name in [
        "",
        "ZCode_Copy",
        "ZCode\0extra",
        "ZCode.exe",
        "ZCode\0\0",
        "ZCodé",
    ] {
        assert!(!version::is_zcode(&product(name)));
    }
}

#[test]
fn version_is_numeric_only_or_unknown_never_arbitrary_file_text() {
    let mut info = VS_FIXEDFILEINFO {
        dwSignature: VS_FFI_SIGNATURE as u32,
        dwFileType: VFT_APP as u32,
        ..Default::default()
    };
    assert_eq!(version::product_version(info).as_deref(), Some(""));
    info.dwProductVersionMS = (4 << 16) | 2;
    info.dwProductVersionLS = 1 << 16;
    assert_eq!(version::product_version(info).as_deref(), Some("4.2.1"));
    info.dwProductVersionLS |= 7;
    assert_eq!(version::product_version(info).as_deref(), Some("4.2.1.7"));
    info.dwSignature = 0;
    assert_eq!(version::product_version(info), None);
}
