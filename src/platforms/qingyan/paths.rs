//! 智谱清言本机路径与只读探测。
//! 客户端用户数据位于 `%APPDATA%\chatglm`，Cookie 库优先 `Network\Cookies`、回退旧版 `Cookies`。
//! 不启动、不关闭客户端，不写任何客户端文件。

use crate::core::{platform::Installation, platform::PlatformError, process, secret};
use std::{env, path::PathBuf};

/// 桌面客户端镜像名（社区未集中核实进程名，只做精确匹配，找不到不误报）。
const CLIENT_IMAGE: &str = "chatglm.exe";
/// 栖木状态目录下的账号库目录名（任务书约定）。
const STATE_NAME: &str = "qingyan-cn";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locations {
    data_dir: PathBuf,
    state: PathBuf,
}

impl Locations {
    pub fn for_edition() -> Result<Self, PlatformError> {
        let home = env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::Message("找不到当前用户的主目录，无法定位智谱清言。".into())
            })?;
        let roaming = env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let state = secret::state_dir()?.join("platforms").join(STATE_NAME);
        Ok(Self {
            data_dir: roaming.join("chatglm"),
            state,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(data_dir: PathBuf, state: PathBuf) -> Self {
        Self { data_dir, state }
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    pub fn state_dir(&self) -> &std::path::Path {
        &self.state
    }

    /// Cookie 数据库候选：先新版 `Network\Cookies`，再旧版 `Cookies`。
    pub fn cookie_db(&self) -> Option<PathBuf> {
        cookie_db_in(&self.data_dir)
    }

    /// 只读探测：用户数据目录或 Cookie 库存在，或客户端进程正在运行。
    pub fn detect(&self) -> Result<Installation, PlatformError> {
        let running = process::find_by_image(CLIENT_IMAGE)
            .map(|processes| !processes.is_empty())
            .unwrap_or(false);
        detect_in(&self.data_dir, running).ok_or(PlatformError::NotInstalled)
    }
}

pub(super) fn cookie_db_in(data_dir: &std::path::Path) -> Option<PathBuf> {
    let candidates = [
        data_dir.join("Network").join("Cookies"),
        data_dir.join("Cookies"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// 纯函数形式的安装判定，便于用临时目录测试；找不到安装迹象时返回 `None`。
pub(super) fn detect_in(data_dir: &std::path::Path, running: bool) -> Option<Installation> {
    let has_data = data_dir.is_dir();
    let has_db = cookie_db_in(data_dir).is_some();
    if !has_data && !has_db && !running {
        return None;
    }
    Some(Installation {
        // 版本号来源未核实，宁可留空也不编造。
        version: String::new(),
        running,
    })
}
