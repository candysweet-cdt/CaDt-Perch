//! TRAE 中国版本机路径与只读安装探测。
//! 不启动客户端、不写客户端目录；旧目录名只用于只读发现。

use crate::core::{
    model::{Edition, PlatformId, PlatformKind},
    platform::{Installation, PlatformError},
    process::{self, ProcessInfo},
    secret,
};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// 进程映像名：新版 `Trae CN.exe`，旧版/其他构建可能使用 `Trae.exe`。
pub(super) const EXE_NAMES: [&str; 2] = ["Trae CN.exe", "Trae.exe"];

/// `%APPDATA%` 下的用户数据目录名（按新版到旧名顺序）。
pub(super) const APP_DIR_NAMES: [&str; 3] = ["Trae CN", "TRAE SOLO CN", "TraeWork CN"];

/// 安装目录名（`%LOCALAPPDATA%\Programs\<name>` 或 Program Files 下）。
pub(super) const INSTALL_FOLDERS: [&str; 3] = ["Trae CN", "TRAE SOLO CN", "TraeWork CN"];

const VERSION_FILE_MAX: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Locations {
    pub roaming: PathBuf,
    pub local: PathBuf,
    pub home: PathBuf,
    pub state: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Install {
    pub root: PathBuf,
    pub executable: PathBuf,
    pub version: String,
}

impl Locations {
    pub(super) fn for_china() -> Result<Self, PlatformError> {
        let home = env_dir("USERPROFILE").ok_or_else(|| {
            PlatformError::Message("找不到当前用户的主目录，无法定位 TRAE。".into())
        })?;
        let roaming = env_dir("APPDATA").unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let local = env_dir("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData").join("Local"));
        let state = secret::state_dir()?
            .join("platforms")
            .join(PlatformId::new(PlatformKind::Trae, Edition::China).key());
        Ok(Self {
            roaming,
            local,
            home,
            state,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(
        roaming: PathBuf,
        local: PathBuf,
        home: PathBuf,
        state: PathBuf,
    ) -> Self {
        Self {
            roaming,
            local,
            home,
            state,
        }
    }

    /// 桌面端 `storage.json` 候选取向：新版目录优先，同时兼容旧目录名。
    pub(super) fn storage_candidates(&self) -> Vec<PathBuf> {
        APP_DIR_NAMES
            .iter()
            .map(|name| {
                self.roaming
                    .join(name)
                    .join("User")
                    .join("globalStorage")
                    .join("storage.json")
            })
            .collect()
    }

    pub(super) fn accounts_dir(&self) -> PathBuf {
        self.state.join("accounts")
    }

    /// 旧版 Trae CLI 登录文件候选；只读其 access token，不续期、不写回。
    pub(super) fn cli_auth_candidates(&self) -> Vec<PathBuf> {
        vec![
            self.home.join(".trae-cn").join("cli").join("auth.json"),
            self.home.join(".trae").join("cli").join("auth.json"),
        ]
    }

    fn install_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        push_unique(&mut roots, self.local.join("Programs"));
        for key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(dir) = env_dir(key) {
                push_unique(&mut roots, dir);
            }
        }
        roots
    }
}

fn env_dir(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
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

fn is_exe_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| EXE_NAMES.iter().any(|exe| name.eq_ignore_ascii_case(exe)))
}

fn in_install_folder(path: &Path) -> bool {
    path.ancestors().skip(1).any(|ancestor| {
        ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                INSTALL_FOLDERS
                    .iter()
                    .any(|folder| name.eq_ignore_ascii_case(folder))
            })
    })
}

fn install_from(executable: &Path) -> Option<Install> {
    if !is_exe_name(executable) || !executable.is_file() || !in_install_folder(executable) {
        return None;
    }
    let root = executable.parent()?.to_path_buf();
    let version = read_version(&root);
    Some(Install {
        root,
        executable: executable.to_path_buf(),
        version,
    })
}

/// 只读定位：先看运行进程的已核验路径，再检查常见安装根目录下的新版/旧名目录。
pub(super) fn locate_in(processes: &[ProcessInfo], roots: &[PathBuf]) -> Option<Install> {
    for info in processes {
        let Some(executable) = info.executable.as_deref() else {
            continue;
        };
        if let Some(install) = install_from(executable) {
            return Some(install);
        }
    }
    for root in roots {
        for folder in INSTALL_FOLDERS {
            for exe in EXE_NAMES {
                if let Some(install) = install_from(&root.join(folder).join(exe)) {
                    return Some(install);
                }
            }
        }
    }
    None
}

/// 只读探测安装与运行状态；不修改文件、不启动进程。
pub(super) fn detect(locations: &Locations) -> Result<Installation, PlatformError> {
    let processes = process::list_processes()?;
    let running = processes.iter().any(|info| {
        EXE_NAMES
            .iter()
            .any(|exe| info.image_name.eq_ignore_ascii_case(exe))
    });
    match locate_in(&processes, &locations.install_roots()) {
        Some(install) => Ok(Installation {
            version: install.version,
            running,
        }),
        // 进程在运行但路径不可读：只报告运行状态，不编造版本。
        None if running => Ok(Installation {
            version: String::new(),
            running: true,
        }),
        None => Err(PlatformError::NotInstalled),
    }
}

fn read_text_limited(path: &Path, max: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn read_version(root: &Path) -> String {
    for relative in [
        ["resources", "app", "package.json"].as_slice(),
        ["resources", "app", "product.json"].as_slice(),
        ["package.json"].as_slice(),
    ] {
        let mut path = root.to_path_buf();
        for part in relative {
            path.push(part);
        }
        let Some(text) = read_text_limited(&path, VERSION_FILE_MAX) else {
            continue;
        };
        if let Some(version) = parse_version(&text) {
            return version;
        }
    }
    String::new()
}

fn parse_version(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let version = value.get("version")?.as_str()?;
    valid_version(version).map(str::to_owned)
}

/// 只接受 2–4 段纯数字版本号（如 `1.107.1`），避免把任意文本当版本展示。
fn valid_version(text: &str) -> Option<&str> {
    let text = text.trim();
    let mut parts = 0usize;
    for part in text.split('.') {
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        parts += 1;
    }
    (2..=4).contains(&parts).then_some(text)
}
