//! 只查本机常规安装位置。一个区服的路径/产品名不能作为另一区服的安装证据。

use super::version;
use crate::core::{
    model::Edition,
    platform::{Installation, PlatformError},
    process,
};
use std::{
    env, fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

// 路径只是候选，国区归属另由文件的 ProductName 确认。未验证的发行名宁可漏报。
pub(super) const CN_NAMES: &[&str] = &[
    "Qoder CN",
    "QoderCN",
    "Qoder CN IDE",
    "QoderCN IDE",
    "Qoder IDE CN",
];
pub(super) const CN_EXES: &[&str] = &[
    "Qoder CN.exe",
    "QoderCN.exe",
    "Qoder CN IDE.exe",
    "QoderCN IDE.exe",
    "Qoder IDE CN.exe",
    "Qoder.exe",
];

pub(super) const INTL_NAMES: &[&str] = &["Qoder", "Qoder IDE"];
pub(super) const INTL_EXES: &[&str] = &["Qoder.exe", "Qoder IDE.exe"];

pub(super) fn edition_candidates(
    edition: Edition,
) -> (&'static [&'static str], &'static [&'static str]) {
    match edition {
        Edition::China => (CN_NAMES, CN_EXES),
        Edition::International => (INTL_NAMES, INTL_EXES),
    }
}

fn local_root(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && !path.components().any(|c| c == Component::ParentDir)
}

/// 核对可执行文件的 ProductName 属于该区服；返回（产品名，版本）。
pub(super) fn product_of(edition: Edition, exe: &Path) -> Option<(String, String)> {
    let (products, _) = edition_candidates(edition);
    let (name, version) = version::read(exe)?;
    products
        .iter()
        .any(|expected| name.eq_ignore_ascii_case(expected))
        .then_some((name, version))
}

pub(super) fn candidates(edition: Edition) -> impl Iterator<Item = PathBuf> {
    let (folders, executables) = edition_candidates(edition);
    let user = env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs"));
    let system = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from);
    let mut roots = Vec::new();
    for root in user.into_iter().chain(system) {
        if local_root(&root) && !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
        .into_iter()
        .filter(|path| ordinary_entry(path, true))
        .flat_map(|root| folders.iter().map(move |name| root.join(name)))
        .filter(|path| ordinary_entry(path, true))
        .flat_map(|folder| executables.iter().map(move |exe| folder.join(exe)))
        .filter(|path| ordinary_entry(path, false))
}

fn ordinary_entry(path: &Path, directory: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory { m.is_dir() } else { m.is_file() }
    })
}

pub(super) fn installed(edition: Edition) -> Result<Installation, PlatformError> {
    locate(edition, candidates(edition), version::read, |exe| {
        Ok(!process::find_by_executable(exe)?.is_empty())
    })
}

fn locate(
    edition: Edition,
    paths: impl IntoIterator<Item = PathBuf>,
    product: impl Fn(&Path) -> Option<(String, String)>,
    running: impl Fn(&Path) -> Result<bool, PlatformError>,
) -> Result<Installation, PlatformError> {
    let (products, _) = edition_candidates(edition);
    let mut found = None;
    for exe in paths {
        let Some((name, version)) = product(&exe) else {
            continue;
        };
        if !products.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            continue;
        }
        // 用户版和系统版并存时，状态和版本必须来自同一份安装。
        let install = Installation {
            version,
            running: running(&exe)?,
        };
        if install.running {
            return Ok(install);
        }
        found.get_or_insert(install);
    }
    found.ok_or(PlatformError::NotInstalled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_roots_are_absolute_local_windows_paths() {
        assert!(local_root(Path::new(r"C:\Program Files")));
        for path in [
            r"\\server\share",
            r"C:Programs",
            r".\Programs",
            r"D:\Apps\..\Other",
            r"\\?\C:\Apps",
        ] {
            assert!(!local_root(Path::new(path)));
        }
    }

    #[test]
    fn name_only_and_unrelated_products_do_not_trigger_process_checks() {
        for name in [
            None,
            Some("Qoder"),
            Some("Qoder CLI"),
            Some("QoderWork CN"),
            Some("Qoder CN Preview"),
        ] {
            let result = locate(
                Edition::China,
                [PathBuf::from(r"C:\Programs\Qoder CN\QoderCN.exe")],
                |_| name.map(|n| (n.into(), "1.2.3".into())),
                |_| panic!("没有证实是国区客户端，不应查询进程"),
            );
            assert_eq!(result, Err(PlatformError::NotInstalled));
        }
    }

    #[test]
    fn user_and_system_installs_prefer_running_version_without_combining_fields() {
        let user = PathBuf::from(r"C:\UserApps\Qoder CN\QoderCN.exe");
        let system = PathBuf::from(r"C:\Program Files\Qoder CN IDE\Qoder CN IDE.exe");
        let product = |path: &Path| {
            Some(if path == user {
                ("Qoder CN".to_owned(), "1.0".to_owned())
            } else {
                ("Qoder CN IDE".to_owned(), "2.1".to_owned())
            })
        };
        let paths = [user.clone(), system.clone()];
        let present = locate(Edition::China, paths.clone(), product, |exe| {
            Ok(exe == system)
        });
        assert_eq!(
            present,
            Ok(Installation {
                version: "2.1".into(),
                running: true
            })
        );
        let stopped = locate(Edition::China, paths.clone(), product, |_| Ok(false));
        assert_eq!(
            stopped,
            Ok(Installation {
                version: "1.0".into(),
                running: false
            })
        );
        assert_eq!(
            locate(Edition::China, paths, product, |_| Err(
                PlatformError::System
            )),
            Err(PlatformError::System)
        );
    }

    #[test]
    fn international_does_not_reuse_china_folders_or_brand_signals() {
        let (cn_folders, _) = edition_candidates(Edition::China);
        let (intl_folders, _) = edition_candidates(Edition::International);
        assert!(cn_folders.iter().all(|f| !intl_folders.contains(f)));
        let path = PathBuf::from(r"C:\Program Files\Qoder\Qoder.exe");
        let local_path = path.as_path();
        for (product, matches) in [
            ("Qoder", true),
            ("Qoder IDE", true),
            ("Qoder CN", false),
            ("Qoder CN IDE", false),
            ("QoderWork", false),
            ("Qoder CLI", false),
            ("Qoder Preview", false),
        ] {
            let result = locate(
                Edition::International,
                [path.clone()],
                |_| Some((product.into(), "2.1".into())),
                |p| {
                    assert!(matches);
                    Ok(p == local_path)
                },
            );
            if matches {
                assert_eq!(
                    result,
                    Ok(Installation {
                        version: "2.1".into(),
                        running: true
                    })
                );
            } else {
                assert_eq!(result, Err(PlatformError::NotInstalled));
            }
        }
    }
}
