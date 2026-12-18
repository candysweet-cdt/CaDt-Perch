//! Qoder 的本机路径、安装定位与状态目录（国内版与国际版分家）。
//! 安装定位优先用运行中进程的可执行路径，其次记住的上次位置与常见安装目录。

use super::detect;
use crate::core::{
    model::{Edition, PlatformId, PlatformKind},
    platform::PlatformError,
    process, secret,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Electron userData 目录名（`%APPDATA%` 下）。
pub fn app_dir_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "com.qodercn.app.stable",
        Edition::International => "com.qoder.app.stable",
    }
}

/// 桌面客户端主进程映像名。
pub fn exe_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "Qoder CN.exe",
        Edition::International => "Qoder.exe",
    }
}

pub fn edition_label(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "Qoder CN",
        Edition::International => "Qoder",
    }
}

fn install_folders(edition: Edition) -> &'static [&'static str] {
    match edition {
        Edition::China => &["Qoder CN", "QoderCN"],
        Edition::International => &["Qoder"],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locations {
    /// `%APPDATA%`
    pub roaming: PathBuf,
    /// `%USERPROFILE%\.cadt-perch\qoder-<cn|intl>`
    pub state: PathBuf,
    edition: Edition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub root: PathBuf,
    pub executable: PathBuf,
    pub version: String,
}

#[derive(Serialize, Deserialize)]
struct InstallRecord {
    executable: String,
}

impl Locations {
    pub fn for_edition(edition: Edition) -> Result<Self, PlatformError> {
        let home = env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::Message("找不到当前用户的主目录，无法定位 Qoder。".into())
            })?;
        let roaming = env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let state = secret::state_dir()?.join(PlatformId::new(PlatformKind::Qoder, edition).key());
        Ok(Self {
            roaming,
            state,
            edition,
        })
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    #[cfg(test)]
    pub(super) fn test_locations(roaming: PathBuf, state: PathBuf, edition: Edition) -> Self {
        Self {
            roaming,
            state,
            edition,
        }
    }

    pub fn app_dir(&self) -> PathBuf {
        self.roaming.join(app_dir_name(self.edition))
    }

    /// Electron safeStorage（`v10`）加密的桌面登录文件。
    pub fn auth_file(&self) -> PathBuf {
        self.app_dir().join("auth.v1.dat")
    }

    /// 存放 DPAPI 保护的 AES 密钥（`os_crypt.encrypted_key`）。
    pub fn local_state(&self) -> PathBuf {
        self.app_dir().join("Local State")
    }

    pub fn accounts_dir(&self) -> PathBuf {
        self.state.join("accounts")
    }

    pub fn install_record(&self) -> PathBuf {
        self.state.join("install.json")
    }

    /// 栖木状态目录内保存的客户端登录文件备份（覆盖前写入，轮转 3 份）。
    pub fn client_backup(&self) -> PathBuf {
        self.state.join("backups").join("auth.v1.dat")
    }

    /// 只读定位安装：运行中的进程 → 记住的位置 → 常见安装目录。
    pub fn locate(&self) -> Result<Option<Install>, PlatformError> {
        for info in process::list_processes()? {
            if let Some(exe) = info.executable.as_deref()
                && let Some(install) = install_from(exe, self.edition)
            {
                return Ok(Some(install));
            }
        }
        if let Some(install) = self.saved_install() {
            return Ok(Some(install));
        }
        for root in self.default_roots() {
            for folder in install_folders(self.edition) {
                let exe = root.join(folder).join(exe_name(self.edition));
                if let Some(install) = install_from(&exe, self.edition) {
                    return Ok(Some(install));
                }
            }
        }
        Ok(None)
    }

    fn saved_install(&self) -> Option<Install> {
        let raw = fs::read(self.install_record()).ok()?;
        let record: InstallRecord = serde_json::from_slice(&raw).ok()?;
        let executable = PathBuf::from(record.executable);
        install_from(&executable, self.edition)
    }

    pub fn remember_install(&self, install: &Install) -> Result<(), PlatformError> {
        let record = InstallRecord {
            executable: install.executable.to_string_lossy().into_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&record)
            .map_err(|_| PlatformError::Message("无法保存 Qoder 的安装位置。".into()))?;
        secret::write_with_backup(&self.install_record(), &bytes, 1)?;
        Ok(())
    }

    fn default_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = env::var_os(key).filter(|value| !value.is_empty()) {
                push_unique(&mut roots, PathBuf::from(dir));
            }
        }
        if let Some(local) = env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            let local = PathBuf::from(local);
            push_unique(&mut roots, local.join("Programs"));
        }
        for letter in b'A'..=b'Z' {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: 固定 NUL 结尾的盘符根路径；3 为 DRIVE_FIXED。
            if unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) } == 3
            {
                let drive = format!("{}:\\", letter as char);
                push_unique(&mut roots, Path::new(&drive).join("Program Files"));
                push_unique(&mut roots, Path::new(&drive).join("Program Files (x86)"));
            }
        }
        roots
    }
}

fn push_unique(roots: &mut Vec<PathBuf>, path: PathBuf) {
    if !roots.iter().any(|seen| {
        seen.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&path.as_os_str().to_string_lossy())
    }) {
        roots.push(path);
    }
}

/// 只接受文件名匹配且版本资源中的 ProductName 属于该区服的可执行文件。
fn install_from(exe: &Path, edition: Edition) -> Option<Install> {
    let name = exe.file_name().and_then(|name| name.to_str())?;
    if !name.eq_ignore_ascii_case(exe_name(edition)) || !exe.is_file() {
        return None;
    }
    let (_, version) = detect::product_of(edition, exe)?;
    Some(Install {
        root: exe.parent()?.to_path_buf(),
        executable: exe.to_path_buf(),
        version,
    })
}

/// 客户端是否在运行。枚举失败返回错误（由调用方 fail-closed 处理）。
pub fn client_running(edition: Edition) -> Result<bool, PlatformError> {
    let processes = process::find_by_image(exe_name(edition))?;
    Ok(!processes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editions_use_separate_directories_and_executables() {
        assert_ne!(
            app_dir_name(Edition::China),
            app_dir_name(Edition::International)
        );
        assert_ne!(exe_name(Edition::China), exe_name(Edition::International));
        assert_eq!(app_dir_name(Edition::China), "com.qodercn.app.stable");
        assert_eq!(app_dir_name(Edition::International), "com.qoder.app.stable");
    }

    #[test]
    fn install_requires_matching_file_name() {
        let missing = Path::new(r"C:\cadt-perch-does-not-exist\Qoder CN.exe");
        assert!(install_from(missing, Edition::China).is_none());
        let wrong = Path::new(r"C:\cadt-perch-does-not-exist\other.exe");
        assert!(install_from(wrong, Edition::International).is_none());
    }
}
