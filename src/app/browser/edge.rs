//! Microsoft Edge Stable only. Do not read Local State, Preferences or account files.
use super::{Error, Profile, Site, valid_dir};
use crate::core::verified_image::{info, pin_dir, pin_image, pin_tree, product_matches, signed_by};
use std::{
    ffi::OsString,
    fs::{self, File},
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::Command,
    ptr, slice,
};
#[cfg(test)]
use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_32KEY,
                KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
            },
        },
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86,
            SHGetKnownFolderPath,
        },
    },
    core::{GUID, w},
};

const EDGE_EXE: &str = r"Microsoft\Edge\Application\msedge.exe";
const EDGE_USER_DATA: &str = r"Microsoft\Edge\User Data";

fn known(id: &GUID) -> Option<PathBuf> {
    let mut p = ptr::null_mut();
    // SAFETY: Shell owns output allocation; copy units before freeing it.
    unsafe {
        if SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut p) < 0 || p.is_null() {
            return None;
        }
        let mut len = 0;
        while len < 32768 && *p.add(len) != 0 {
            len += 1;
        }
        let value = (len < 32768)
            .then(|| PathBuf::from(OsString::from_wide(slice::from_raw_parts(p, len))));
        CoTaskMemFree(p.cast());
        value
    }
}

fn no_policy() -> bool {
    // SAFETY: Only queries the exact documented override, not browser contents or other policy values.
    unsafe {
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                let mut key = ptr::null_mut();
                let status = RegOpenKeyExW(
                    hive,
                    w!("SOFTWARE\\Policies\\Microsoft\\Edge"),
                    0,
                    KEY_QUERY_VALUE | view,
                    &mut key,
                );
                if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                    continue;
                }
                if status != ERROR_SUCCESS {
                    return false;
                }
                let allowed = [
                    w!("UserDataDir"),
                    w!("EdgeManagementEnrollmentToken"),
                    w!("CloudManagementEnrollmentToken"),
                ]
                .into_iter()
                .all(|name| {
                    let mut bytes = 0;
                    let status = RegQueryValueExW(
                        key,
                        name,
                        ptr::null(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        &mut bytes,
                    );
                    matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
                });
                RegCloseKey(key);
                if !allowed {
                    return false;
                }
            }
        }
    }
    true
}

fn edge_product(path: &Path) -> bool {
    product_matches(path, |props| {
        props("ProductName").is_some_and(|p| p == "Microsoft Edge")
            && props("OriginalFilename").is_some_and(|p| p.eq_ignore_ascii_case("msedge.exe"))
    })
}

struct Image {
    path: PathBuf,
    _dirs: Vec<File>,
    _file: File,
}
fn locate() -> Result<Image, Error> {
    for root in [FOLDERID_ProgramFilesX86, FOLDERID_ProgramFilesX64]
        .iter()
        .filter_map(known)
    {
        let path = root.join(EDGE_EXE);
        let Some(parent) = path.parent() else {
            continue;
        };
        if let (Ok(dirs), Ok(file)) = (pin_tree(parent), pin_image(&path))
            && edge_product(&path)
            && signed_by(&path, &file, "Microsoft Corporation")
        {
            return Ok(Image {
                path,
                _dirs: dirs,
                _file: file,
            });
        }
    }
    Err(Error::Browser)
}

fn user_data() -> Result<PathBuf, Error> {
    if !no_policy() {
        return Err(Error::Policy);
    }
    Ok(known(&FOLDERID_LocalAppData)
        .ok_or(Error::NoProfiles)?
        .join(EDGE_USER_DATA))
}

fn profile_at(root: &Path, name: &str) -> Option<(Profile, File)> {
    if !valid_dir(name) {
        return None;
    }
    let dir = root.join(name);
    let handle = pin_dir(&dir).ok()?;
    // Metadata only: never open/read Preferences.
    let marker = fs::symlink_metadata(dir.join("Preferences")).ok()?;
    if !marker.is_file() || marker.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return None;
    }
    let d = info(&handle).ok()?;
    let pair = |high, low| (u64::from(high) << 32) | u64::from(low);
    let profile = Profile {
        directory: name.into(),
        volume: d.dwVolumeSerialNumber,
        index: pair(d.nFileIndexHigh, d.nFileIndexLow),
        created: pair(
            d.ftCreationTime.dwHighDateTime,
            d.ftCreationTime.dwLowDateTime,
        ),
    };
    profile.valid().then_some((profile, handle))
}
fn inventory(root: &Path) -> Result<Vec<Profile>, Error> {
    let _dirs = pin_tree(root).map_err(|_| Error::NoProfiles)?;
    let mut profiles = Vec::new();
    for entry in fs::read_dir(root)
        .map_err(|_| Error::NoProfiles)?
        .take(4096)
        .flatten()
    {
        if let Some(name) = entry.file_name().to_str()
            && let Some((p, _)) = profile_at(root, name)
        {
            profiles.push(p);
        }
    }
    profiles.sort_by_key(|p| {
        p.directory
            .strip_prefix("Profile ")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0)
    });
    if profiles.is_empty() {
        Err(Error::NoProfiles)
    } else {
        Ok(profiles)
    }
}

pub(super) fn discover() -> Result<Vec<Profile>, Error> {
    let _image = locate()?;
    inventory(&user_data()?)
}

fn command(image: &Path, root: &Path, site: Site, profile: &Profile) -> Command {
    let mut root_arg = OsString::from("--user-data-dir=");
    root_arg.push(root);
    let mut command = Command::new(image);
    if let Some(base) = image.parent() {
        command.current_dir(base);
    }
    command
        .arg(root_arg)
        .arg(format!("--profile-directory={}", profile.directory))
        .arg("--new-window")
        .arg(site.url());
    command
}
pub(super) fn launch(site: Site, profile: &Profile) -> Result<(), Error> {
    let image = locate()?;
    let root = user_data()?;
    let _dirs = pin_tree(&root).map_err(|_| Error::Profile)?;
    let (actual, _profile_dir) = profile_at(&root, &profile.directory).ok_or(Error::Profile)?;
    if actual != *profile || !no_policy() {
        return Err(Error::Profile);
    }
    command(&image.path, &root, site, profile)
        .spawn()
        .map(drop)
        .map_err(|_| Error::Open)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Checks Edge program signature only; does not inspect any browser profile or launch it"]
    fn installed_edge_signature_only() {
        assert!(
            locate().is_ok(),
            "Edge Stable was not verifiable on this Windows computer"
        );
    }
    #[test]
    fn exact_fixed_arguments_reject_spoofed_identifiers() {
        for s in [
            "../Default",
            "Profile 0",
            "Profile 01",
            "--inprivate",
            "Profile 2\\Default",
            "Guest Profile",
        ] {
            assert!(!valid_dir(s));
        }
        let p = Profile {
            directory: "Profile 2".into(),
            volume: 1,
            index: 4,
            created: 1,
        };
        let cmd = command(
            Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            Path::new(r"C:\Example\User Data"),
            Site::QoderGlobal,
            &p,
        );
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                r"--user-data-dir=C:\Example\User Data",
                "--profile-directory=Profile 2",
                "--new-window",
                "https://qoder.com/users/sign-in"
            ]
        );
    }
    #[test]
    fn discovery_only_reads_markers_metadata_and_honors_directory_identity() {
        let root = std::env::temp_dir().join(format!(
            "perch-edge-test-{}",
            crate::core::secret::random_hex(8).unwrap()
        ));
        let dir = root.join("Default");
        fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("Preferences");
        fs::write(&marker, "fixture marker, never opened in discovery").unwrap();
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&marker)
            .unwrap();
        let found = inventory(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label(), "Default");
        drop(handle);
        fs::rename(&dir, root.join("Profile 3")).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(&marker, "replacement profile marker").unwrap();
        assert_ne!(profile_at(&root, "Default").unwrap().0, found[0]);
        let _ = fs::remove_dir_all(root);
    }
}
