//! 豆包工作 / 豆包电脑版的本机安装候选、客户端数据目录与栖木状态目录。
//! 所有路径只用于只读探测与本机状态存储，不启动、不关闭客户端。

use crate::core::{
    model::{Edition, PlatformId, PlatformKind},
    platform::PlatformError,
    secret,
};
use std::{env, path::PathBuf};

/// 豆包工作与豆包电脑版的主进程映像名。两者共用同一字节账号与积分池。
pub(crate) const CLIENT_EXES: [&str; 2] = ["DoubaoWork.exe", "Doubao.exe"];

const INSTALL_FOLDERS: [(&str, &str); 4] = [
    ("DoubaoWork", "DoubaoWork.exe"),
    ("豆包工作", "DoubaoWork.exe"),
    ("Doubao", "Doubao.exe"),
    ("豆包", "Doubao.exe"),
];

const DATA_FOLDERS: [&str; 4] = ["DoubaoWork", "Doubao", "豆包工作", "豆包"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Locations {
    pub(crate) local: PathBuf,
    pub(crate) roaming: PathBuf,
    pub(crate) program_dirs: Vec<PathBuf>,
    pub(crate) state: PathBuf,
}

impl Locations {
    pub(crate) fn for_china() -> Result<Self, PlatformError> {
        let home = env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::Message("找不到当前用户的主目录，无法定位豆包客户端。".into())
            })?;
        let local = env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let roaming = env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let mut program_dirs = Vec::new();
        for key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(dir) = env::var_os(key).filter(|value| !value.is_empty()) {
                push_unique(&mut program_dirs, PathBuf::from(dir));
            }
        }
        let state = secret::state_dir()?
            .join("platforms")
            .join(PlatformId::new(PlatformKind::DoubaoWork, Edition::China).key());
        Ok(Self {
            local,
            roaming,
            program_dirs,
            state,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(local: PathBuf, roaming: PathBuf, state: PathBuf) -> Self {
        Self {
            local,
            roaming,
            program_dirs: Vec::new(),
            state,
        }
    }

    /// 常见安装位置候选，按豆包工作优先、豆包电脑版其次排列。
    pub(crate) fn candidate_installs(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        push_unique(&mut roots, self.local.join("Programs"));
        push_unique(&mut roots, self.local.clone());
        for dir in &self.program_dirs {
            push_unique(&mut roots, dir.clone());
        }
        let mut out = Vec::new();
        for root in roots {
            for (folder, exe) in INSTALL_FOLDERS {
                let base = root.join(folder);
                push_unique(&mut out, base.join(exe));
                push_unique(&mut out, base.join("Application").join(exe));
            }
        }
        out
    }

    /// Chromium 壳的 `User Data` 目录候选；只做只读存在性检查。
    pub(crate) fn user_data_roots(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for base in [&self.local, &self.roaming] {
            for folder in DATA_FOLDERS {
                push_unique(&mut out, base.join(folder).join("User Data"));
            }
        }
        out
    }

    pub(crate) fn accounts_dir(&self) -> PathBuf {
        self.state.join("accounts")
    }
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|seen| {
        seen.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&path.as_os_str().to_string_lossy())
    }) {
        paths.push(path);
    }
}
