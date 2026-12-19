//! WorkBuddy 的本机路径与安装探测：国内版与 WorkBuddy AI 国际版的凭据、数据目录、
//! 登出标记与版本化 Electron 载荷都按区服区分，不写死单一版本目录。

mod secondary;

use crate::core::{
    model::Edition,
    platform::PlatformError,
    process::{self, ProcessInfo},
    secret,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 登录文件迁移到 `<home>\<data dir>\auth` 后留下的标记后缀。
const MIGRATED_SUFFIX: &str = ".migrated";
/// 登出标记后缀，按各自凭据文件名派生（两版可能共用旧目录）。
const LOGGED_OUT_SUFFIX: &str = ".logged-out";
/// asar 内可能放置凭据加密导出的模块（5.13+ 拆成独立文件，旧版为 src2.js / dist.js）。
const CREDENTIAL_MODULES: [&str; 3] = ["credential-protection.js", "src2.js", "dist.js"];

pub fn exe_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "WorkBuddy.exe",
        Edition::International => "WorkBuddyAI.exe",
    }
}

pub fn app_exe_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "WorkBuddy-app.exe",
        Edition::International => "WorkBuddyAI-app.exe",
    }
}

pub fn data_dir_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => ".workbuddy",
        Edition::International => ".workbuddy-ai",
    }
}

pub fn auth_file_name(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "workbuddy-desktop.info",
        Edition::International => "workbuddy-desktop-ai.info",
    }
}

pub fn state_tag(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "cn",
        Edition::International => "intl",
    }
}

/// 凭据缺少 `auth.domain` 时的兜底域名。
pub fn default_domain(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "www.workbuddy.cn",
        Edition::International => "www.workbuddy.ai",
    }
}

/// 常见安装目录名（相对 Program Files / 本地应用目录）。
fn install_folders(edition: Edition) -> &'static [&'static str] {
    match edition {
        Edition::China => &["WorkBuddy"],
        Edition::International => &[
            "WorkBuddy国际版/WorkBuddyAI",
            "WorkBuddy AI",
            "WorkBuddyAI",
            "WorkBuddy",
        ],
    }
}

/// 当前用户的环境路径与本平台自己的状态目录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locations {
    pub home: PathBuf,
    pub local: PathBuf,
    pub program_dirs: Vec<PathBuf>,
    /// `%USERPROFILE%\.cadt-perch\workbuddy\<cn|intl>`
    pub state: PathBuf,
}

impl Locations {
    pub fn for_edition(edition: Edition) -> Result<Self, PlatformError> {
        let home = std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::Message("找不到当前用户的主目录，无法定位 WorkBuddy。".into())
            })?;
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let mut program_dirs = Vec::new();
        for key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(key).filter(|value| !value.is_empty()) {
                let path = PathBuf::from(dir);
                if !program_dirs
                    .iter()
                    .any(|seen: &PathBuf| same_path(seen, &path))
                {
                    program_dirs.push(path);
                }
            }
        }
        let state = secret::state_dir()?
            .join("workbuddy")
            .join(state_tag(edition));
        Ok(Self {
            home,
            local,
            program_dirs,
            state,
        })
    }

    /// 当前生效的登录凭据文件路径（按迁移标记在新旧位置间选择）。
    pub fn auth(&self, edition: Edition) -> PathBuf {
        auth_path_from(&self.home, &self.local, edition)
    }

    pub fn data_dir(&self, edition: Edition) -> PathBuf {
        data_directory(&self.home, edition)
    }

    /// 登出标记：按当前凭据文件名派生。
    pub fn marker(&self, edition: Edition) -> PathBuf {
        marker_for(&self.auth(edition))
    }

    pub fn accounts_dir(&self) -> PathBuf {
        self.state.join("accounts")
    }

    pub fn install_record(&self) -> PathBuf {
        self.state.join("install.json")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.state.join("backups")
    }
}

/// 目录联接（Junction）与符号链接的重解析标签：只有这两种会指向另一个本机目录。
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xa000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xa000_000c;

/// 用户可能把平台数据根目录迁到本机固定盘：目录联接，或指向本机固定盘的目录符号链接。
/// 仅解析这一层，后续操作使用核实后的实际路径，其他重解析点仍由逐级检查拒绝。
fn data_directory(home: &Path, edition: Edition) -> PathBuf {
    let root = home.join(data_dir_name(edition));
    redirected_target(home, &root).unwrap_or(root)
}

/// 是否跟随这个重解析点。应用执行链接、DFS 等其余名称代理类重解析点
/// 没有可核实的本机目标，一律不跟随。
fn follows_reparse_tag(tag: u32) -> bool {
    matches!(tag, IO_REPARSE_TAG_MOUNT_POINT | IO_REPARSE_TAG_SYMLINK)
}

fn redirected_target(home: &Path, root: &Path) -> Option<PathBuf> {
    use super::transaction::checked_directory;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW},
    };
    if !fs::symlink_metadata(root).ok()?.is_symlink() || !checked_directory(home) {
        return None;
    }
    let wide = crate::core::wide_os(root.as_os_str())?;
    // SAFETY: 文件名以 NUL 结尾，输出缓冲区完整，成功后立即关闭查找句柄。
    let mut info = std::mem::MaybeUninit::<WIN32_FIND_DATAW>::uninit();
    let info = unsafe {
        let handle = FindFirstFileW(wide.as_ptr(), info.as_mut_ptr());
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        FindClose(handle);
        info.assume_init()
    };
    if !follows_reparse_tag(info.dwReserved0) {
        return None;
    }
    // 符号链接的目标还可能是相对路径或网络路径：它们没有可核实的本机固定盘盘符，
    // 会被 checked_directory 拒绝，按原路径回到逐级检查。
    let target = fs::read_link(root).ok()?;
    (target.file_name().is_some() && checked_directory(&target)).then_some(target)
}

/// 凭据路径规则：新位置存在登录文件、登出标记或迁移标记任一项时用新位置，否则回退旧位置。
pub fn auth_path_from(home: &Path, local: &Path, edition: Edition) -> PathBuf {
    let file = auth_file_name(edition);
    let legacy = local
        .join("CodeBuddyExtension")
        .join("Data")
        .join("Public")
        .join("auth")
        .join(file);
    let dir = data_directory(home, edition).join("auth");
    let current = dir.join(file);
    let migrated = dir.join(format!("{file}{MIGRATED_SUFFIX}"));
    if current.exists() || marker_for(&current).exists() || migrated.exists() {
        current
    } else {
        legacy
    }
}

/// 登出标记路径：`<凭据文件名>.logged-out`，两版在共用旧目录时不会互相误判。
pub fn marker_for(auth: &Path) -> PathBuf {
    let mut name = auth.file_name().unwrap_or_default().to_os_string();
    name.push(LOGGED_OUT_SUFFIX);
    auth.with_file_name(name)
}

/// 找到的 WorkBuddy 安装目录与启动器（shim）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    /// 安装根目录，例如 `D:\Program Files\WorkBuddy`。
    pub root: PathBuf,
    /// 根目录下的启动器可执行文件。
    pub executable: PathBuf,
}

/// 负责执行内嵌 JS 助手的 Electron 载荷。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payload {
    pub executable: PathBuf,
    /// 以 `|` 连接的凭据加密模块候选路径（位于 app.asar/main 下）。
    pub modules: String,
    pub version: String,
}

#[derive(Serialize, Deserialize)]
struct InstallRecord {
    executable: String,
}

impl Locations {
    /// 只读查找安装：运行中的进程 → 已保存位置 → 常见安装目录 → 其他固定盘的已核验安装。不写任何文件。
    pub fn locate(&self, edition: Edition) -> Result<Option<Install>, PlatformError> {
        for info in process::list_processes()? {
            if let Some(exe) = info.executable.as_deref()
                && let Some(install) = install_from_process(exe, edition)
            {
                return Ok(Some(install));
            }
        }
        if let Some(install) = self.saved_install(edition) {
            return Ok(Some(install));
        }
        for root in self.default_roots(edition) {
            let executable = root.join(exe_name(edition));
            if ordinary_file(&executable) {
                return Ok(Some(Install { root, executable }));
            }
        }
        if self.program_dirs.is_empty() {
            return Ok(None);
        }
        secondary::locate(&self.program_dirs, edition)
    }

    fn saved_install(&self, edition: Edition) -> Option<Install> {
        let raw = fs::read(self.install_record()).ok()?;
        let record: InstallRecord = serde_json::from_slice(&raw).ok()?;
        let executable = PathBuf::from(record.executable);
        let valid_name = executable.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case(exe_name(edition))
        });
        if valid_name && ordinary_file(&executable) {
            let root = executable.parent()?.to_path_buf();
            Some(Install { root, executable })
        } else {
            None
        }
    }

    /// 记住找到的安装位置，供下次无需运行进程也能找到。
    pub fn remember_install(&self, install: &Install) -> Result<(), PlatformError> {
        let record = InstallRecord {
            executable: install.executable.to_string_lossy().into_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&record)
            .map_err(|_| PlatformError::Message("无法保存安装位置。".into()))?;
        secret::write_with_backup(&self.install_record(), &bytes, 1)?;
        Ok(())
    }

    fn default_roots(&self, edition: Edition) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for base in self
            .program_dirs
            .iter()
            .chain([self.local.join("Programs"), self.local.clone()].iter())
        {
            for folder in install_folders(edition) {
                let root = base.join(folder);
                if !roots.iter().any(|seen: &PathBuf| same_path(seen, &root)) {
                    roots.push(root);
                }
            }
        }
        roots
    }
}

/// 从进程可执行路径推断安装目录（shim 本身或 `versions\<ver>\<app>.exe` 载荷）。
pub fn install_from_process(executable: &Path, edition: Edition) -> Option<Install> {
    let name = executable.file_name()?.to_string_lossy();
    let root = if name.eq_ignore_ascii_case(exe_name(edition)) {
        executable.parent()?.to_path_buf()
    } else if name.eq_ignore_ascii_case(app_exe_name(edition)) {
        let version_dir = executable.parent()?;
        if !is_version_name(version_dir.file_name()?.to_str()?) {
            return None;
        }
        let versions = version_dir.parent()?;
        if !versions
            .file_name()
            .is_some_and(|dir| dir.to_string_lossy().eq_ignore_ascii_case("versions"))
        {
            return None;
        }
        versions.parent()?.to_path_buf()
    } else {
        return None;
    };
    let shim = root.join(exe_name(edition));
    ordinary_file(&shim).then_some(Install {
        root,
        executable: shim,
    })
}

/// 解析当前安装的 Electron 载荷（最高版本目录；没有版本目录时用扁平布局）。
pub fn electron_payload(install: &Install, edition: Edition) -> Option<Payload> {
    let versions = install.root.join("versions");
    let mut best: Option<(Vec<u32>, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(&versions) {
        let app_name = app_exe_name(edition);
        for entry in entries.flatten() {
            let dir = entry.path();
            let complete = dir.is_dir()
                && ordinary_file(&dir.join("resources").join("app.asar"))
                && ordinary_file(&dir.join(app_name));
            if !complete {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_version_name(&name) {
                continue;
            }
            let parts = version_parts(&name);
            if best.as_ref().is_none_or(|(current, _)| parts > *current) {
                best = Some((parts, dir));
            }
        }
    }
    if let Some((parts, dir)) = best {
        let exe = dir.join(app_exe_name(edition));
        let asar = dir.join("resources").join("app.asar");
        return Some(payload_for(&asar, exe, parts));
    }
    // 升级中途可能残留缺少 app exe 的新版本目录，回退到扁平布局或返回 None。
    let asar = install.root.join("resources").join("app.asar");
    ordinary_file(&asar).then(|| payload_for(&asar, install.executable.clone(), version_parts("")))
}

fn payload_for(asar: &Path, executable: PathBuf, parts: Vec<u32>) -> Payload {
    let main = asar.join("main");
    let modules = CREDENTIAL_MODULES
        .iter()
        .map(|name| main.join(name).to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("|");
    let version = parts
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    Payload {
        executable,
        modules,
        version,
    }
}

fn version_parts(name: &str) -> Vec<u32> {
    if name.is_empty() {
        return Vec::new();
    }
    name.split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

/// 同一区服的可见实例。无法验证同名实例时，写操作应当拒绝，而不是把未知当成未运行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientPresence {
    Stopped,
    Running,
    Unverified,
}

pub(super) fn client_presence(
    install: &Install,
    edition: Edition,
) -> Result<ClientPresence, PlatformError> {
    Ok(classify_processes(
        install,
        edition,
        &process::list_processes()?,
    ))
}

/// 当前区服正在运行的客户端可执行文件路径（去重）。任何同名但无法核实位置的进程都返回错误，
/// 由调用方拒绝关闭，不按名称或 PID 猜测。
pub(super) fn client_executables(
    install: &Install,
    edition: Edition,
) -> Result<Vec<PathBuf>, PlatformError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for info in process::list_processes()? {
        let name_matches = [exe_name(edition), app_exe_name(edition)]
            .iter()
            .any(|name| info.image_name.eq_ignore_ascii_case(name));
        if !name_matches {
            continue;
        }
        let executable = info.executable.as_deref().ok_or_else(|| {
            PlatformError::Message("无法核实运行中的客户端位置，未关闭。请手动退出后重试。".into())
        })?;
        if !same_install_path(executable, &install.root, edition) {
            return Err(PlatformError::Message(
                "检测到其他位置或无法核实的客户端进程，未关闭。请手动退出后重试。".into(),
            ));
        }
        if !paths.iter().any(|seen| same_path(seen, executable)) {
            paths.push(executable.to_path_buf());
        }
    }
    Ok(paths)
}

pub(super) fn classify_processes(
    install: &Install,
    edition: Edition,
    processes: &[ProcessInfo],
) -> ClientPresence {
    let mut running = false;
    for info in processes {
        let name_matches = [exe_name(edition), app_exe_name(edition)]
            .iter()
            .any(|name| info.image_name.eq_ignore_ascii_case(name));
        if !name_matches {
            continue;
        }
        if info
            .executable
            .as_deref()
            .is_some_and(|exe| same_install_path(exe, &install.root, edition))
        {
            running = true;
        } else {
            // 另一处安装、未知路径或非标准载荷都不尝试接管，优先保护当前会话。
            return ClientPresence::Unverified;
        }
    }
    if running {
        ClientPresence::Running
    } else {
        ClientPresence::Stopped
    }
}

fn is_version_name(version: &str) -> bool {
    let mut parts = version.split('.');
    parts.by_ref().take(5).all(|p| {
        !p.is_empty()
            && p.len() <= 10
            && p.parse::<u32>().is_ok()
            && p.bytes().all(|b| b.is_ascii_digit())
    }) && parts.next().is_none()
        && (1..=3).contains(&version.bytes().filter(|b| *b == b'.').count())
}

pub(super) fn same_install_path(actual: &Path, root: &Path, edition: Edition) -> bool {
    // 比较组件而非字符串前缀；只匹配指定区服的启动器、扁平载荷和版本化载荷。
    let name_is = |value: Option<&std::ffi::OsStr>, expected: &str| {
        value.is_some_and(|s| s.eq_ignore_ascii_case(expected))
    };
    let Some(parent) = actual.parent() else {
        return false;
    };
    let file = actual.file_name();
    if same_path(parent, root) {
        return name_is(file, exe_name(edition)) || name_is(file, app_exe_name(edition));
    }
    name_is(file, app_exe_name(edition))
        && parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_version_name)
        && parent.parent().is_some_and(|versions| {
            name_is(versions.file_name(), "versions")
                && versions.parent().is_some_and(|base| same_path(base, root))
        })
}

/// 定位只是识别文件，不代表对官方签名或版本的验证。
fn ordinary_file(path: &Path) -> bool {
    super::transaction::checked_entry(path).is_ok_and(|present| present)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let normal = |p: &Path| p.to_string_lossy().replace('/', "\\");
    normal(left).eq_ignore_ascii_case(&normal(right))
}

#[cfg(test)]
mod tests;
