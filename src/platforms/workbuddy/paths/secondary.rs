//! 安装器允许把 Program Files 移到其他固定盘。仅检查指定目录，不遍历用户文件。
//! 扩展路径必须同时通过区服、产品、离线签名和完整载荷校验，不靠同名文件猜测。

use super::{
    Edition, Install, Path, PathBuf, PlatformError, electron_payload, exe_name, install_folders,
    ordinary_file, same_path,
};
use crate::core::verified_image::{pin_image, pin_tree, product_matches, signed_by};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

const PUBLISHER: &str = "Tencent Technology (Shenzhen) Company Limited";

fn roots(mask: u32, standard: &[PathBuf], edition: Edition) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for letter in b'A'..=b'Z' {
        if mask & (1 << (letter - b'A')) == 0 {
            continue;
        }
        for name in ["Program Files", "Program Files (x86)"] {
            let base = PathBuf::from(format!(r"{}:\{}", char::from(letter), name));
            if !standard.iter().any(|other| same_path(other, &base)) {
                roots.extend(install_folders(edition).iter().map(|part| base.join(part)));
            }
        }
    }
    roots
}

fn verified_image(path: &Path, edition: Edition) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    let Ok(_tree) = pin_tree(dir) else {
        return false;
    };
    let Ok(image) = pin_image(path) else {
        return false;
    };
    let product = match edition {
        Edition::China => "WorkBuddy",
        Edition::International => "WorkBuddy AI",
    };
    product_matches(path, |props| {
        props("ProductName").as_deref() == Some(product)
            && props("CompanyName").as_deref() == Some(PUBLISHER)
    }) && signed_by(path, &image, PUBLISHER)
}

fn verified(install: &Install, edition: Edition) -> bool {
    verified_image(&install.executable, edition)
        && electron_payload(install, edition).is_some_and(|payload| {
            payload.executable == install.executable || verified_image(&payload.executable, edition)
        })
}

fn choose(
    roots: Vec<PathBuf>,
    edition: Edition,
    check: impl Fn(&Install, Edition) -> bool,
) -> Result<Option<Install>, PlatformError> {
    let mut found = None;
    let mut unverified = false;
    for root in roots {
        let executable = root.join(exe_name(edition));
        // checked_entry 在第一次访问文件前排除网络盘、可移动盘及重解析点。
        if !ordinary_file(&executable) {
            continue;
        }
        let install = Install { root, executable };
        if !check(&install, edition) {
            unverified = true;
            continue;
        }
        if found.is_some() {
            return Err(PlatformError::Message(
                "检测到多个安装位置，请先打开要使用的 WorkBuddy，再刷新。".into(),
            ));
        }
        found = Some(install);
    }
    if found.is_none() && unverified {
        return Err(PlatformError::Message(
            "未能核验 WorkBuddy 的签名或版本，请核对官方安装后刷新。".into(),
        ));
    }
    Ok(found)
}

pub(super) fn locate(
    standard: &[PathBuf],
    edition: Edition,
) -> Result<Option<Install>, PlatformError> {
    // SAFETY: GetLogicalDrives 只返回盘符位图，不修改设备。
    let mask = unsafe { GetLogicalDrives() };
    choose(roots(mask, standard, edition), edition, verified)
}

#[cfg(test)]
mod tests {
    use super::super::tests::TempDir;
    use super::*;

    #[test]
    fn secondary_drive_is_visible_without_a_running_client_and_editions_do_not_cross() {
        let standard = [
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
        ];
        let cn = roots(0b1100, &standard, Edition::China);
        assert_eq!(cn.len(), 2);
        assert!(cn.contains(&PathBuf::from(r"D:\Program Files\WorkBuddy")));
        assert!(
            roots(0b1100, &standard, Edition::International)
                .contains(&PathBuf::from(r"D:\Program Files\WorkBuddyAI"))
        );
        let temp = TempDir::new("other-drive");
        let shim = temp.touch("other/WorkBuddy/WorkBuddy.exe");
        let dirs = vec![shim.parent().unwrap().to_owned()];
        assert!(
            choose(dirs.clone(), Edition::International, |_, _| true)
                .unwrap()
                .is_none()
        );
        assert!(choose(dirs.clone(), Edition::China, verified).is_err());
        assert_eq!(
            choose(dirs.clone(), Edition::China, |_, _| true)
                .unwrap()
                .unwrap()
                .executable,
            shim
        );
        let second = temp.touch("other2/WorkBuddy/WorkBuddy.exe");
        let mut both = dirs;
        both.push(second.parent().unwrap().to_owned());
        assert!(choose(both, Edition::China, |_, _| true).is_err());
    }
}
