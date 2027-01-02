//! 固定目录探测与参数构造。安装器脚本只作为文件布局标识，从不交给 shell 执行。
use super::{
    Edition, PlatformError,
    integrity::{Pins, RELEASES},
    profile::valid_id,
};
use serde::Deserialize;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetDriveTypeW, GetFileInformationByHandle,
    },
    System::{Com::CoTaskMemFree, Environment::GetEnvironmentVariableW},
    UI::Shell::{FOLDERID_Profile, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

pub(super) struct Locations {
    pub home: PathBuf,
    pub program_files: Option<PathBuf>,
    /// 账号数据位置被环境改写：桌面账号操作与 CLI 启动都拒绝。
    pub overridden: fn() -> bool,
    /// 在 overridden 之上还包含只影响 node / CLI 安装的运行时覆盖：仅 CLI 启动拒绝。
    pub runtime_overridden: fn() -> bool,
    pub pins: &'static Pins,
}

pub(super) struct Cli {
    pub version: String,
    pub(super) node: PathBuf,
    pub(super) entry: PathBuf,
}

pub(super) enum Action {
    Create,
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

#[derive(Deserialize)]
struct RegionPreference {
    version: u8,
    regions: Regions,
}

#[derive(Deserialize)]
struct Regions {
    prod: String,
}

fn region_error() -> PlatformError {
    PlatformError::Message("未确认该配置属于所选区服。请在官方终端核对，未启动。".into())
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
pub(super) fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: 系统写入以 NUL 结尾的已分配宽字符串，复制后用 CoTaskMemFree 释放一次。
    unsafe {
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) < 0 || raw.is_null() {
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
pub(super) fn local_entry(path: &Path, directory: bool) -> Result<bool, PlatformError> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(unsafe_path());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(unsafe_path());
    };
    const DRIVE_FIXED: u32 = 3;
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: 传入 NUL 结尾的盘符根路径。盘符也可能映射到网络共享。
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED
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

pub(super) fn open_checked(path: &Path) -> Result<fs::File, PlatformError> {
    if !local_file(path)? {
        return Err(unsupported());
    }
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| PlatformError::System)?;
    // SAFETY: 查询的是本次实际读取的句柄，file 全程存活，info 是可写的完整结构。
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(unsafe_path());
    }
    Ok(file)
}

pub(super) fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>, PlatformError> {
    let mut bytes = Vec::new();
    open_checked(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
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

fn matches_release(name: &str, version: &str) -> bool {
    if name == version {
        return true;
    }
    let Some((pid, guid)) = name
        .strip_prefix(&format!("{version}-repair-"))
        .and_then(|v| v.split_once('-'))
    else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|c| c.is_ascii_digit())
        && pid.parse::<u32>().is_ok()
        && guid.len() == 32
        && guid.bytes().all(|c| c.is_ascii_hexdigit())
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

/// 会让官方客户端把账号数据放到别处、或改变区服与鉴权来源的覆盖项。
/// 桌面账号操作与 CLI 启动都拒绝：栖木只按主目录下的固定布局读写登录文件，不猜环境指向哪里。
/// 仅判断覆盖项是否存在；禁止记录值或为图省事修改用户的全局环境。
const DATA_OVERRIDES: &[&str] = &[
    "MINIMAX_PROFILE",
    "MINIMAX_DATA_DIR",
    "MAVIS_DATA_DIR",
    "MAVIS_PROFILE",
    "MAVIS_PARENT_DATA_DIR",
    "MAVIS_RUNTIME_DATA_DIR",
    "MAVIS_RUNTIME_PROFILE",
    "MAVIS_ALLOW_LEGACY_RUNTIME_ENV",
    "MAVIS_MANAGED_BACKEND_LANE",
    "__MAVIS_RUNTIME_MANAGED",
    "MINIMAX_API_KEY",
    "MINIMAX_CN_API_KEY",
    "MCODE_PROVIDER_API_KEY",
    "MCODE_AUTH_PROVIDER",
    "MCODE_RELEASE_PUBLIC_KEY_FILE",
    "MINIMAX_BASE_URL",
    "MAVIS_REGION",
    "MINIMAX_REGION",
    "MAVIS_BUILD_ENV",
    "MAVIS_LANE",
    "MCODE_REGION",
    "MCODE_ENV",
];

/// 只影响 CLI 安装位置或 node.exe 运行方式的覆盖项。栖木直接拉起 node 执行 CLI 入口，
/// 这些项可能改写被加载的代码，所以启动 CLI 配置前拒绝。桌面账号操作不运行 node，
/// 不读写 CLI 安装目录，不受其影响；官方安装器装到别的目录正需要设置 MCODE_INSTALL_DIR。
const RUNTIME_OVERRIDES: &[&str] = &[
    "MCODE_INSTALL_DIR",
    "NODE_PATH",
    "NODE_OPTIONS",
    "NODE_EXTRA_CA_CERTS",
    "NODE_COMPILE_CACHE",
    "NODE_REPL_EXTERNAL_MODULE",
    "OPENSSL_CONF",
];

fn has_override(key: &str) -> bool {
    let name: Vec<_> = key.encode_utf16().chain([0]).collect();
    // SAFETY: 仅请求所需长度，不分配输出，也不读取任何覆盖项的实际值。
    unsafe { GetEnvironmentVariableW(name.as_ptr(), std::ptr::null_mut(), 0) > 0 }
}

fn any_override(keys: &[&str]) -> bool {
    keys.iter().any(|key| has_override(key))
}

fn home_conflict() -> bool {
    let Some(home) = known_folder(&FOLDERID_Profile) else {
        return true;
    };
    env::var_os("USERPROFILE").is_none_or(|v| Path::new(&v) != home)
        || env::var_os("HOME").is_some_and(|v| !v.is_empty() && Path::new(&v) != home)
}

/// 账号数据位置可能被环境改写：主目录不符，或存在数据目录 / 区服 / 鉴权覆盖项。
pub(super) fn data_conflict() -> bool {
    home_conflict() || any_override(DATA_OVERRIDES)
}

/// 数据位置冲突，或存在只影响 node 与 CLI 安装的运行时覆盖项。
pub(super) fn runtime_conflict() -> bool {
    data_conflict() || any_override(RUNTIME_OVERRIDES)
}

impl Locations {
    pub fn local() -> Result<Self, PlatformError> {
        // 不信任进程环境提供的安装根；缺少系统主目录时以非法空路径使本适配器单独降级。
        let home = known_folder(&FOLDERID_Profile).unwrap_or_default();
        Ok(Self {
            home,
            program_files: known_folder(&FOLDERID_ProgramFiles),
            pins: &RELEASES,
            overridden: data_conflict,
            runtime_overridden: runtime_conflict,
        })
    }

    pub fn detect(&self) -> Result<Cli, PlatformError> {
        self.detect_at(&self.selected_root()?)
    }

    pub(super) fn detect_at(&self, root: &Path) -> Result<Cli, PlatformError> {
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
            None => root.to_owned(),
        };
        let package = prefix.join(r"node_modules\@minimax-ai\code");
        let metadata: Package =
            serde_json::from_slice(&read_small(&package.join("package.json"), 128 * 1024)?)
                .map_err(|_| unsupported())?;
        if metadata.name != "@minimax-ai/code"
            || metadata.bin.mcode != "cli.js"
            || !self
                .pins
                .cli
                .iter()
                .any(|(version, _)| *version == metadata.version)
            || release
                .as_deref()
                .is_some_and(|name| !matches_release(name, &metadata.version))
        {
            return Err(unsupported());
        }
        let entry = package.join("cli.js");
        // 新安装器在根目录分发 current；真正的版本内包装器以点开头。
        let wrapper = if release.is_some() {
            ".mcode-launcher"
        } else {
            "mcode"
        };
        let mut launcher = prefix.join(format!("{wrapper}.ps1"));
        if !local_file(&launcher)? {
            launcher = prefix.join(format!("{wrapper}.cmd"));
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
            if text.contains(r"runtime\node-v") {
                return Err(unsupported());
            }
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

    pub fn command(
        &self,
        cli: &Cli,
        edition: Edition,
        id: &str,
        action: Action,
    ) -> Result<Command, PlatformError> {
        if !valid_id(id, edition) {
            return Err(PlatformError::AccountNotFound);
        }
        // 数据位置冲突与运行时覆盖都拒绝 CLI 启动；两者分别判断，不依赖一个包含另一个的实现细节。
        if (self.overridden)() || (self.runtime_overridden)() {
            return Err(PlatformError::Message(
                "启动环境已指定其他配置、目录或运行选项。请在官方终端核对，未打开默认账号。".into(),
            ));
        }
        let profile = self.home.join(format!(".minimax-{id}"));
        let mut command = Command::new(&cli.node);
        command.arg(&cli.entry).current_dir(&self.home);
        let (login_region, stored_region) = match edition {
            Edition::China => ("cn", "cn"),
            Edition::International => ("global", "en"),
        };
        match action {
            Action::Create if local_entry(&profile, true)? => {
                return Err(PlatformError::Message(
                    "该配置已存在，未覆盖。请重新添加。".into(),
                ));
            }
            Action::Create => {}
            Action::Login | Action::Open => {
                // 区服只用于阻止串区，不是凭据或身份。取消首次授权后可明确重试，普通打开不能触发登录。
                let preference = profile.join(r"preferences\mcode-region.json");
                if local_file(&preference)? {
                    let pref: RegionPreference =
                        serde_json::from_slice(&read_small(&preference, 8192)?)
                            .map_err(|_| region_error())?;
                    if pref.version != 1 || pref.regions.prod != stored_region {
                        return Err(region_error());
                    }
                } else if matches!(action, Action::Open) {
                    return Err(PlatformError::Message(
                        "尚未确认区服。请为此配置启动官方登录，在浏览器完成授权。".into(),
                    ));
                }
            }
        }
        self.pins.verify(&cli.version, &cli.node, &cli.entry)?;
        if matches!(action, Action::Create | Action::Login) {
            command.args(["login", "--region", login_region]);
        }
        command.args(["--profile", id]).env("MINIMAX_PROFILE", id);
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_tiers_are_disjoint_and_cover_every_former_key() {
        // 两组不能重叠：Windows 环境变量名不区分大小写，按大写比较。
        for data in DATA_OVERRIDES {
            assert!(
                !RUNTIME_OVERRIDES
                    .iter()
                    .any(|runtime| runtime.eq_ignore_ascii_case(data)),
                "{data} 不应同时属于两组"
            );
        }
        // 拆分前拒绝全部操作的清单；拆分后每一项都必须仍留在某一组里，不得悄悄放行。
        let former = [
            "MINIMAX_PROFILE",
            "MINIMAX_DATA_DIR",
            "MAVIS_DATA_DIR",
            "MAVIS_PROFILE",
            "MAVIS_PARENT_DATA_DIR",
            "MAVIS_RUNTIME_DATA_DIR",
            "MAVIS_RUNTIME_PROFILE",
            "MAVIS_ALLOW_LEGACY_RUNTIME_ENV",
            "MAVIS_MANAGED_BACKEND_LANE",
            "__MAVIS_RUNTIME_MANAGED",
            "MCODE_INSTALL_DIR",
            "MINIMAX_API_KEY",
            "MINIMAX_CN_API_KEY",
            "MCODE_PROVIDER_API_KEY",
            "MCODE_AUTH_PROVIDER",
            "MCODE_RELEASE_PUBLIC_KEY_FILE",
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
            "NODE_COMPILE_CACHE",
            "NODE_REPL_EXTERNAL_MODULE",
            "OPENSSL_CONF",
        ];
        for key in former {
            assert!(
                DATA_OVERRIDES.contains(&key) || RUNTIME_OVERRIDES.contains(&key),
                "{key} 被遗漏"
            );
        }
        assert_eq!(DATA_OVERRIDES.len() + RUNTIME_OVERRIDES.len(), former.len());
    }

    #[test]
    fn install_dir_and_node_options_only_block_cli_launch() {
        // 官方安装器装到别的目录要设置 MCODE_INSTALL_DIR；Node 开发者常驻 NODE_PATH / NODE_OPTIONS。
        // 它们不改变桌面登录文件的位置，只能进运行时组。
        for key in ["MCODE_INSTALL_DIR", "NODE_PATH", "NODE_OPTIONS"] {
            assert!(RUNTIME_OVERRIDES.contains(&key), "{key}");
            assert!(!DATA_OVERRIDES.contains(&key), "{key}");
        }
        // 会改写账号数据位置或鉴权来源的仍是数据组，桌面操作照旧拒绝。
        for key in [
            "MINIMAX_DATA_DIR",
            "MAVIS_DATA_DIR",
            "MINIMAX_PROFILE",
            "MCODE_AUTH_PROVIDER",
            "MINIMAX_BASE_URL",
        ] {
            assert!(DATA_OVERRIDES.contains(&key), "{key}");
            assert!(!RUNTIME_OVERRIDES.contains(&key), "{key}");
        }
    }
}
