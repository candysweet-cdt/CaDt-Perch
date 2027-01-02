//! 桌面端是 Electron 应用，不具备 mcode 独立配置能力。仅显式打开，绝不后台执行。
use super::{
    PlatformError,
    paths::{known_folder, local_file},
};
use crate::core::verified_image::{pin_image, pin_tree, product_matches, signed_by};
use std::{
    fmt,
    fs::File,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::{
    Storage::FileSystem::GetLogicalDrives,
    UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86},
};

pub(super) const EXE: &str = "MiniMax Code.exe";
const PRODUCT: &str = "MiniMax Code";
const PUBLISHER: &str = "上海稀宇科技有限公司";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Desktop {
    path: PathBuf,
    pub(crate) version: String,
}

impl fmt::Debug for Desktop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Desktop")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

fn invalid() -> PlatformError {
    PlatformError::Message(
        "未核验桌面版。请选官方 MiniMax Code.exe，不是快捷方式或卸载程序。".into(),
    )
}

struct Checked {
    version: String,
    _dirs: Vec<File>,
    _exe: File,
}

fn checked(path: &Path) -> Result<Checked, PlatformError> {
    if !path
        .file_name()
        .is_some_and(|file| file.eq_ignore_ascii_case(EXE))
    {
        return Err(invalid());
    }
    let parent = path.parent().ok_or_else(invalid)?;
    let dirs = pin_tree(parent).map_err(|_| invalid())?;
    let image = pin_image(path).map_err(|_| invalid())?;
    if !local_file(&parent.join(r"resources\app.asar"))? {
        return Err(invalid());
    }
    let mut version = String::new();
    let known = product_matches(path, |props| {
        if props("ProductName").as_deref() != Some(PRODUCT)
            || props("CompanyName").as_deref() != Some("MiniMax")
        {
            return false;
        }
        if let Some(v) = props("ProductVersion").filter(|v| {
            !v.is_empty() && v.len() <= 32 && v.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        }) {
            version = v;
        }
        true
    });
    if !known || !signed_by(path, &image, PUBLISHER) {
        return Err(invalid());
    }
    Ok(Checked {
        version,
        _dirs: dirs,
        _exe: image,
    })
}

impl Desktop {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        // Empty path cannot pass verification, even if a test misroutes its synthetic event.
        Self {
            path: PathBuf::new(),
            version: "fixture".into(),
        }
    }

    pub(super) fn verify(path: &Path) -> Result<Self, PlatformError> {
        Ok(Self {
            path: path.to_owned(),
            version: checked(path)?.version,
        })
    }

    /// 已核验的桌面版可执行文件路径；仅用于关闭与重新拉起同一目标。
    pub(crate) fn executable(&self) -> &Path {
        &self.path
    }

    /// 重验同一目标，不从失效位置回退到别处。保留目录、映像句柄直至创建子进程。
    pub(crate) fn open(&self) -> Result<(), PlatformError> {
        let pinned = checked(&self.path)?;
        if pinned.version != self.version {
            return Err(PlatformError::Message(
                "桌面版已更新，请刷新后再打开。".into(),
            ));
        }
        let mut command = Command::new(&self.path);
        command.current_dir(self.path.parent().ok_or_else(invalid)?);
        // 桌面账号操作不再因 node / CLI 安装相关的环境变量而拒绝，拉起桌面版时统一清除这些
        // 可能改变子进程加载代码或信任配置的项，保持与此前相同的启动环境。
        for key in [
            "ELECTRON_RUN_AS_NODE",
            "ELECTRON_EXTRA_LAUNCH_ARGS",
            "NODE_OPTIONS",
            "NODE_PATH",
            "NODE_EXTRA_CA_CERTS",
            "NODE_COMPILE_CACHE",
            "NODE_REPL_EXTERNAL_MODULE",
            "OPENSSL_CONF",
        ] {
            command.env_remove(key);
        }
        command
            .spawn()
            .map(drop)
            .map_err(|_| PlatformError::Message("未能打开桌面版，请检查安装位置。".into()))
    }
}

/// 候选位置只访问系统已知目录、各固定盘下的安装相对路径和卸载登记，不遍历文件树，不搜索 PATH 或当前目录。
/// 卸载登记覆盖用户自选目录的安装，排在固定位置之前；登记只提供线索，核验仍由 verify 完成。
fn candidates() -> Vec<PathBuf> {
    let mut roots: Vec<_> = [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86]
        .iter()
        .filter_map(known_folder)
        .collect();
    if let Some(local) = known_folder(&FOLDERID_LocalAppData) {
        roots.extend([local.join("Programs"), local]);
    }
    // SAFETY: 只读取盘符位图。local_file 在访问文件前通过 GetDriveTypeW 排除映射盘和可移动盘。
    let mask = unsafe { GetLogicalDrives() };
    for letter in b'A'..=b'Z' {
        if mask & (1 << (letter - b'A')) == 0 {
            continue;
        }
        for name in ["Program Files", "Program Files (x86)"] {
            let root = PathBuf::from(format!(r"{}:\{}", char::from(letter), name));
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for path in super::registry::install_dirs()
        .into_iter()
        .map(|dir| dir.join(EXE))
        .chain(roots.into_iter().map(|base| base.join(PRODUCT).join(EXE)))
    {
        // 登记可能在多个视图下重复，或与固定位置重合；每个位置只核验一次。
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }
    candidates
}

pub(super) fn find(manual: Option<&Path>) -> Result<Option<Desktop>, PlatformError> {
    if let Some(path) = manual {
        return Desktop::verify(path).map(Some).map_err(|_| {
            PlatformError::Message("所选桌面版已失效，请重新选择或恢复自动检测。".into())
        });
    }
    let mut unknown = false;
    for candidate in candidates() {
        if !matches!(local_file(&candidate), Ok(true)) {
            continue;
        }
        match Desktop::verify(&candidate) {
            Ok(found) => return Ok(Some(found)),
            Err(_) => unknown = true,
        }
    }
    if unknown { Err(invalid()) } else { Ok(None) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "本机安装元数据探测：不启动、不读取账号、不写偏好"]
    fn installed_desktop_signature_only() {
        let desktop = find(None).unwrap().expect("未找到已核验的桌面版");
        assert!(desktop.path.ends_with(EXE));
        println!("MiniMax Code: {}", desktop.version);
        assert_eq!(find(Some(&desktop.path)).unwrap(), Some(desktop.clone()));
        // 已安装时，卸载登记应给出同一位置作为候选（固定位置之外的安装靠它发现）。
        let registered: Vec<_> = super::super::registry::install_dirs()
            .into_iter()
            .map(|dir| dir.join(EXE))
            .collect();
        assert!(
            registered.contains(&desktop.path),
            "卸载登记 {} 未包含 {}",
            registered
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("; "),
            desktop.path.display()
        );
    }
}
