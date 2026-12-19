//! ZCode 的本机路径：登录/设备状态位于 `~/.zcode/v2`（支持设置与 ZCODE_DATA_BASE_DIR 重定向），
//! 安装位置优先取运行中的进程，其次上次记住的位置与常见安装目录。

use super::version;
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

const EXE: &str = "ZCode.exe";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locations {
    pub home: PathBuf,
    pub data_root: PathBuf,
    pub state: PathBuf,
    edition: Edition,
    appdata: Option<PathBuf>,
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

fn resolve_data_root(home: &Path, env_base: Option<&str>) -> PathBuf {
    let setting = home.join(".zcode").join("v2").join("setting.json");
    let base = fs::read(setting)
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
        .and_then(|value| {
            value
                .get("dataBaseDir")
                .and_then(|dir| dir.as_str())
                .map(str::trim)
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
        })
        .filter(|dir| dir.is_absolute());
    // 客户端先用显式迁移设置，再用环境指定的基目录。登录文件缺失时
    // 仍须使用同一路径，不能回退到可能残留其他账号的旧目录。
    base.or_else(|| {
        env_base
            .map(str::trim)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    })
    .unwrap_or_else(|| home.to_path_buf())
}

impl Locations {
    pub fn for_edition(edition: Edition) -> Result<Self, PlatformError> {
        let home = env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::Message("找不到当前用户的主目录，无法定位 ZCode。".into())
            })?;
        let data_root = resolve_data_root(&home, env::var("ZCODE_DATA_BASE_DIR").ok().as_deref());
        let state = secret::state_dir()?.join(PlatformId::new(PlatformKind::ZCode, edition).key());
        let appdata = env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Ok(Self {
            home,
            data_root,
            state,
            edition,
            appdata,
        })
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    #[cfg(test)]
    pub(super) fn test_locations(home: PathBuf, state: PathBuf, edition: Edition) -> Self {
        let data_root = resolve_data_root(&home, None);
        let appdata = home.join("appdata");
        Self {
            home,
            data_root,
            state,
            edition,
            appdata: Some(appdata),
        }
    }

    /// 客户端 ARMS 设备身份存储目录；按当前存在目录探测，兼容预览版/开发版。
    pub(super) fn arms_store_dirs(&self) -> Vec<PathBuf> {
        const NAMES: [&str; 4] = ["ZCode", "zcode", "ZCode Preview", "ZCode Dev"];
        let Some(appdata) = self.appdata.as_deref() else {
            return Vec::new();
        };
        let mut candidates: Vec<PathBuf> = Vec::new();
        for name in NAMES {
            let path = appdata.join(name).join("rum-electron-store");
            if !candidates.iter().any(|seen| {
                seen.to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            }) {
                candidates.push(path);
            }
        }
        let existing: Vec<PathBuf> = candidates
            .iter()
            .filter(|path| path.is_dir())
            .cloned()
            .collect();
        if existing.is_empty() {
            candidates.truncate(1);
            candidates
        } else {
            existing
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.data_root.join(".zcode").join("v2")
    }

    /// 某个数据根目录下的凭据文件位置。系统密钥按这个路径字符串绑定，
    /// 换过数据根目录的旧快照要按它当初的路径取密钥。
    pub(super) fn credentials_under(root: &Path) -> PathBuf {
        root.join(".zcode").join("v2").join("credentials.json")
    }

    pub fn credentials(&self) -> PathBuf {
        Self::credentials_under(&self.data_root)
    }

    /// 旧版 provider 配置；新版（存在 `provider_config.json`）不随账号切换。
    pub fn config(&self) -> PathBuf {
        self.data_dir().join("config.json")
    }

    pub fn provider_config(&self) -> PathBuf {
        self.data_dir().join("provider_config.json")
    }

    pub fn telemetry(&self) -> PathBuf {
        self.data_dir().join("telemetry-state.json")
    }

    pub fn plan_cache(&self) -> PathBuf {
        self.data_dir().join("coding-plan-cache.json")
    }

    /// 桌面客户端全局界面设置（始终位于默认 `~/.zcode/v2/setting.json`，即使数据目录被重定向）。
    pub fn setting(&self) -> PathBuf {
        self.home.join(".zcode").join("v2").join("setting.json")
    }

    pub(super) fn runtime_provider_dir(&self) -> PathBuf {
        self.data_dir().join("runtime").join("provider")
    }

    pub fn accounts_dir(&self) -> PathBuf {
        self.state.join("accounts")
    }

    pub fn install_record(&self) -> PathBuf {
        self.state.join("install.json")
    }

    pub fn backup_file(&self, name: &str) -> PathBuf {
        self.state.join("backups").join(name)
    }

    /// 只读定位安装：运行中的进程 → 记住的位置 → 常见安装目录。
    pub fn locate(&self) -> Result<Option<Install>, PlatformError> {
        let processes = process::list_processes()?;
        let mut uncertain = false;
        for info in processes
            .iter()
            .filter(|info| info.image_name.eq_ignore_ascii_case(EXE))
        {
            match info.executable.as_deref().map(install_from) {
                Some(Ok(Some(install))) => return Ok(Some(install)),
                Some(Ok(None)) => {}
                Some(Err(())) | None => uncertain = true,
            }
        }
        if let Some(install) = self.saved_install() {
            return Ok(Some(install));
        }
        for root in self.default_roots() {
            let exe = root.join("ZCode").join(EXE);
            if let Ok(Some(install)) = install_from(&exe) {
                return Ok(Some(install));
            }
        }
        if uncertain {
            Err(PlatformError::Message(
                "无法核实 ZCode 的安装位置，请从开始菜单打开客户端后刷新。".into(),
            ))
        } else {
            Ok(None)
        }
    }

    fn saved_install(&self) -> Option<Install> {
        let raw = fs::read(self.install_record()).ok()?;
        let record: InstallRecord = serde_json::from_slice(&raw).ok()?;
        install_from(Path::new(&record.executable)).ok().flatten()
    }

    pub fn remember_install(&self, install: &Install) -> Result<(), PlatformError> {
        let record = InstallRecord {
            executable: install.executable.to_string_lossy().into_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&record)
            .map_err(|_| PlatformError::Message("无法保存 ZCode 的安装位置。".into()))?;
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
            push_unique(&mut roots, PathBuf::from(local).join("Programs"));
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

fn install_from(exe: &Path) -> Result<Option<Install>, ()> {
    if !exe.is_file()
        || !exe
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(EXE))
    {
        return Ok(None);
    }
    let Some(version) = version::zcode_version(exe)? else {
        return Ok(None);
    };
    Ok(Some(Install {
        root: exe.parent().ok_or(())?.to_path_buf(),
        executable: exe.to_path_buf(),
        version,
    }))
}

pub fn client_running() -> Result<bool, PlatformError> {
    Ok(!process::find_by_image(EXE)?.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_root_follows_absolute_setting_only() {
        let temp = env::temp_dir().join(format!(
            "cadt-perch-zcode-paths-{}",
            crate::core::crypto::hex_lower(&crate::core::crypto::random_bytes(4).unwrap())
        ));
        let home = temp.join("home");
        let v2 = home.join(".zcode").join("v2");
        fs::create_dir_all(&v2).unwrap();
        fs::write(
            v2.join("setting.json"),
            br#"{"dataBaseDir":"relative/path"}"#,
        )
        .unwrap();
        assert_eq!(resolve_data_root(&home, None), home);
        assert_eq!(resolve_data_root(&home, Some("relative")), home);
        let env_base = temp.join("env-data");
        let value = format!("  {}  ", env_base.display());
        assert_eq!(resolve_data_root(&home, Some(&value)), env_base);
        let custom = temp.join("custom-data");
        fs::write(
            v2.join("setting.json"),
            serde_json::to_vec(&serde_json::json!({"dataBaseDir": custom})).unwrap(),
        )
        .unwrap();
        assert_eq!(resolve_data_root(&home, None), custom);
        assert_eq!(resolve_data_root(&home, Some(&value)), custom);
        let _ = fs::remove_dir_all(&temp);
    }
}
