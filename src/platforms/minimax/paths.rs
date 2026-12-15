//! 固定目录探测与参数构造。安装器脚本只作为文件布局标识，从不交给 shell 执行。
use super::{PlatformError, profile::valid_id, secret};
use serde::Deserialize;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};
use windows_sys::Win32::{
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

pub(super) struct Locations {
    pub home: PathBuf,
    pub program_files: Option<PathBuf>,
    pub overridden: fn() -> bool,
}

pub(super) struct Cli {
    pub version: String,
    node: PathBuf,
    entry: PathBuf,
}

pub(super) enum Action {
    Login,
    Open,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    bin: Bin,
}
#[derive(Deserialize)]
struct Bin {
    mcode: String,
}

fn unsupported() -> PlatformError {
    PlatformError::Message(
        "未确认官方 CLI 版本或安装布局。请核对 Windows 官方安装，或在官方终端手动操作。".into(),
    )
}

fn unsafe_path() -> PlatformError {
    PlatformError::Message("路径不是普通本机文件或目录，已停止。请核对安装与配置位置。".into())
}

/// 不从 PATH、当前工作目录或自填命令寻找 node.exe。
fn program_files() -> Option<PathBuf> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: 系统写入以 NUL 结尾的已分配宽字符串，复制后用 CoTaskMemFree 释放一次。
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, std::ptr::null_mut(), &mut raw) < 0
            || raw.is_null()
        {
            return None;
        }
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        Some(PathBuf::from(path))
    }
}

/// 对候选文件及其父目录逐层拒绝重解析点，不解析网络共享、设备路径或上级目录。
fn local_entry(path: &Path, directory: bool) -> Result<bool, PlatformError> {
    let mut parts = path.components();
    if !matches!(parts.next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)))
        || !matches!(parts.next(), Some(Component::RootDir))
        || !parts.all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(unsafe_path());
    }
    let mut cursor = PathBuf::new();
    for part in path.components() {
        cursor.push(part.as_os_str());
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        let info = match fs::symlink_metadata(&cursor) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(PlatformError::System),
        };
        let want_dir = cursor != path || directory;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (want_dir && !info.is_dir())
            || (!want_dir && !info.is_file())
        {
            return Err(unsafe_path());
        }
    }
    Ok(true)
}

pub(super) fn local_file(path: &Path) -> Result<bool, PlatformError> {
    local_entry(path, false)
}

pub(super) fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>, PlatformError> {
    if !local_file(path)? {
        return Err(unsupported());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| PlatformError::System)?;
    if bytes.len() as u64 > limit {
        return Err(unsupported());
    }
    Ok(bytes)
}

fn valid_release(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.as_bytes()[0].is_ascii_digit()
        && !name.contains("..")
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn managed_node(text: &str) -> Option<&str> {
    // 只取安装器的受限目录名，不提取任意路径或命令行，多个候选也不猜。
    let (_, suffix) = text.split_once(r"runtime\node-v")?;
    let (folder, rest) = suffix.split_once(r"\node.exe")?;
    if rest.contains(r"runtime\node-v") {
        return None;
    }
    let version = folder
        .strip_suffix("-win-x64")
        .or_else(|| folder.strip_suffix("-win-arm64"))?;
    let mut numbers = version.split('.');
    for _ in 0..3 {
        let value = numbers.next()?;
        if value.is_empty() || value.len() > 4 || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    numbers.next().is_none().then_some(folder)
}

fn environment_conflict() -> bool {
    // 仅判断覆盖项是否存在；禁止记录值或为图省事修改用户的全局环境。
    [
        "MINIMAX_PROFILE",
        "MINIMAX_DATA_DIR",
        "MAVIS_DATA_DIR",
        "__MAVIS_RUNTIME_MANAGED",
        "MCODE_INSTALL_DIR",
        "MINIMAX_API_KEY",
        "MINIMAX_BASE_URL",
        "MAVIS_REGION",
        "MINIMAX_REGION",
        "MAVIS_BUILD_ENV",
        "MAVIS_LANE",
        "MCODE_REGION",
        "MCODE_ENV",
        "NODE_PATH",
        "NODE_OPTIONS",
        "NODE_EXTRA_CA_CERTS",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some_and(|v| !v.is_empty()))
}

impl Locations {
    pub fn local() -> Result<Self, PlatformError> {
        let state = secret::state_dir()?;
        let home = state.parent().ok_or(PlatformError::System)?.to_owned();
        Ok(Self {
            home,
            program_files: program_files(),
            overridden: environment_conflict,
        })
    }

    pub fn detect(&self) -> Result<Cli, PlatformError> {
        let root = self.home.join(".minimax-code");
        if !local_file(&root.join("mcode.ps1"))? && !local_file(&root.join("mcode.cmd"))? {
            return Err(PlatformError::NotInstalled);
        }
        let current = root.join("current");
        let release = if local_file(&current)? {
            let bytes = read_small(&current, 128)?;
            let name = std::str::from_utf8(&bytes)
                .map_err(|_| unsupported())?
                .trim();
            if !valid_release(name) {
                return Err(unsupported());
            }
            Some(name.to_owned())
        } else {
            None
        };
        let prefix = match &release {
            Some(name) => root.join("releases").join(name),
            None => root.clone(),
        };
        let package = prefix.join(r"node_modules\@minimax-ai\code");
        let metadata: Package =
            serde_json::from_slice(&read_small(&package.join("package.json"), 128 * 1024)?)
                .map_err(|_| unsupported())?;
        if metadata.name != "@minimax-ai/code"
            || metadata.bin.mcode != "cli.js"
            || !matches!(
                metadata.version.as_str(),
                "0.8.5" | "0.8.6" | "0.8.7" | "0.8.8"
            )
            || release.is_some_and(|name| {
                name != metadata.version
                    && !name.starts_with(&format!("{}-repair-", metadata.version))
            })
        {
            return Err(unsupported());
        }
        let entry = package.join("cli.js");
        let mut launcher = prefix.join("mcode.ps1");
        if !local_file(&launcher)? {
            launcher = prefix.join("mcode.cmd");
        }
        let text = String::from_utf8(read_small(&launcher, 16 * 1024)?)
            .map_err(|_| unsupported())?
            .to_ascii_lowercase();
        // 包装器必须也指向同一个固定入口。只识别约定，不执行或转发其脚本内容。
        if !text.contains(r"node_modules\@minimax-ai\code\cli.js") {
            return Err(unsupported());
        }
        let node = if let Some(folder) = managed_node(&text) {
            root.join("runtime")
                .join(format!("node-v{folder}"))
                .join("node.exe")
        } else {
            let path = self
                .program_files
                .as_ref()
                .ok_or_else(unsupported)?
                .join(r"nodejs\node.exe");
            if !text.contains(&path.to_string_lossy().to_ascii_lowercase()) {
                return Err(unsupported());
            }
            path
        };
        if !local_file(&node)? || !local_file(&entry)? {
            return Err(unsupported());
        }
        Ok(Cli {
            node,
            entry,
            version: metadata.version,
        })
    }

    pub fn command(&self, cli: &Cli, id: &str, action: Action) -> Result<Command, PlatformError> {
        if !valid_id(id) {
            return Err(PlatformError::AccountNotFound);
        }
        if (self.overridden)() {
            return Err(PlatformError::Message(
                "启动环境已指定其他配置、目录或运行选项。请在官方终端核对，未打开默认账号。".into(),
            ));
        }
        let profile = self.home.join(format!(".minimax-{id}"));
        let mut command = Command::new(&cli.node);
        command.arg(&cli.entry).current_dir(&self.home);
        match action {
            Action::Login => {
                if local_entry(&profile, true)? {
                    return Err(PlatformError::Message(
                        "该配置已存在，未覆盖。请重新添加。".into(),
                    ));
                }
                command.args(["login", "--region", "cn"]);
            }
            Action::Open => {
                // 仅核对所选配置的公开区服偏好；无偏好或非国内版不猜、不切。
                let preference = profile.join(r"preferences\mcode-region.json");
                if !local_file(&preference)? {
                    return Err(PlatformError::Message(
                        "尚未确认国内版配置。请先完成浏览器授权；如已取消，可解绑后重新添加。"
                            .into(),
                    ));
                }
                let region: serde_json::Value =
                    serde_json::from_slice(&read_small(&preference, 8192)?)
                        .map_err(|_| unsupported())?;
                if region["version"] != 1 || region["regions"]["prod"] != "cn" {
                    return Err(PlatformError::Message(
                        "未确认该配置使用国内版，未启动。请在官方终端核对区服。".into(),
                    ));
                }
            }
        }
        command.args(["--profile", id]).env("MINIMAX_PROFILE", id);
        Ok(command)
    }
}
