//! OpenAI Windows 独立安装器把 current 联接到特定版本。只读联接的目标名，
//! 不经联接启动、也不执行安装器或 PATH 中的同名文件。摘要来源见 codex-cli.md。

use super::PlatformError;
use crate::core::wide_os;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Security::Cryptography::{
        BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
        BCryptFinishHash, BCryptHashData,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDriveTypeW, GetFileInformationByHandle,
    },
};

pub(super) const VERSION: &str = "0.177.4";
const RELEASES: &[(&str, &str)] = &[
    (
        "x86_64",
        "a7e945068d6eee4c2f6ffbaf0e7532fb1f2fbee787f87c967c0303d81a19b03b",
    ),
    (
        "aarch64",
        "c47721f18544b3b6c55f1a8da2ef9844ed5f7a47ca55882e4e8fb43818e46d43",
    ),
];

fn untrusted() -> PlatformError {
    PlatformError::Message(
        "未核验到支持的官方独立版。请手动打开 Codex CLI 登录，输入 /status 核对。".into(),
    )
}

fn path_error() -> PlatformError {
    PlatformError::Message("Codex 路径不是普通本机目录或文件，已停止。".into())
}

fn map_io(error: io::Error) -> PlatformError {
    match error.kind() {
        io::ErrorKind::NotFound => PlatformError::NotInstalled,
        _ => PlatformError::System,
    }
}

/// 将每级目录固定至本次操作结束。仅对本机固定盘，绝不跟随联接或软链。
pub(super) struct Dirs(Vec<File>);

impl Dirs {
    pub(super) fn open(path: &Path, create: bool) -> Result<Self, PlatformError> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(path_error());
        };
        if !matches!(prefix.kind(), Prefix::Disk(_))
            || !matches!(parts.next(), Some(Component::RootDir))
        {
            return Err(path_error());
        }
        let mut cursor = PathBuf::from(prefix.as_os_str());
        cursor.push(r"\");
        let drive = wide_os(cursor.as_os_str()).ok_or_else(path_error)?;
        // SAFETY: 传入 NUL 结尾的盘符根；3 是 DRIVE_FIXED。
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(path_error());
        }
        let mut guards = Self(Vec::new());
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(path_error());
            };
            cursor.push(name);
            let open = || {
                OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                    .open(&cursor)
            };
            let dir = match open() {
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&cursor).map_err(|_| PlatformError::System)?;
                    open().map_err(map_io)?
                }
                other => other.map_err(map_io)?,
            };
            let meta = dir.metadata().map_err(map_io)?;
            if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(path_error());
            }
            guards.0.push(dir);
        }
        Ok(guards)
    }
}

pub(super) fn ordinary(file: &File) -> Result<(), PlatformError> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file 在调用期间持有有效句柄；输出结构只在调用成功时使用。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(PlatformError::System);
    }
    if !file.metadata().map_err(map_io)?.is_file()
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
    {
        return Err(path_error());
    }
    Ok(())
}

pub(super) fn file(path: &Path) -> Result<File, PlatformError> {
    let opened = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(map_io)?;
    ordinary(&opened)?;
    Ok(opened)
}

pub(super) struct Image {
    pub path: PathBuf,
    _parents: Dirs,
    _exe: File,
}

fn same_target(target: &Path, expected: &Path) -> bool {
    let (Some(target), Some(expected)) = (target.to_str(), expected.to_str()) else {
        return false;
    };
    // read_link 返回的绝对本地目标也可能带 Win32 扩展前缀；不解析任意目标。
    let name = target
        .strip_prefix(r"\\?\")
        .or_else(|| target.strip_prefix(r"\??\"))
        .unwrap_or(target);
    name.eq_ignore_ascii_case(expected)
}

#[derive(Default)]
pub(super) struct Cli {
    #[cfg(test)]
    pub fixture: Option<(PathBuf, &'static str)>,
}

impl Cli {
    pub(super) fn verified(&self, user: &Path) -> Result<Image, PlatformError> {
        let base = user.join(r".codex\packages\standalone");
        let _root = Dirs::open(&base, false)?;
        let current = || fs::read_link(base.join("current")).map_err(map_io);
        #[cfg(test)]
        let current = || match &self.fixture {
            Some((target, _)) => Ok(target.clone()),
            None => current(),
        };
        let target = current()?;
        for &(arch, pin) in RELEASES {
            let dir = base
                .join("releases")
                .join(format!("{VERSION}-{arch}-pc-windows-msvc"));
            if !same_target(&target, &dir) {
                continue;
            }
            let bin = dir.join("bin");
            let parents = Dirs::open(&bin, false)?;
            let path = bin.join("codex.exe");
            let mut exe = file(&path)?;
            if !(1..=512 * 1024 * 1024).contains(&exe.metadata().map_err(map_io)?.len()) {
                return Err(untrusted());
            }
            #[cfg(test)]
            let pin = self.fixture.as_ref().map_or(pin, |(_, digest)| digest);
            if !matches_pin(&sha256(&mut exe)?, pin) {
                return Err(untrusted());
            }
            return Ok(Image {
                path,
                _parents: parents,
                _exe: exe,
            });
        }
        Err(untrusted())
    }
}

fn matches_pin(digest: &[u8; 32], hex: &str) -> bool {
    hex.len() == 64
        && hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .zip(digest)
            .all(|(pair, &byte)| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|s| u8::from_str_radix(s, 16).ok())
                    == Some(byte)
            })
}

struct Hash(BCRYPT_HASH_HANDLE);
impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: Hash 仅由创建成功的句柄构造，拥有唯一释放权。
        unsafe {
            BCryptDestroyHash(self.0);
        }
    }
}

fn sha256(input: &mut File) -> Result<[u8; 32], PlatformError> {
    let mut raw = null_mut();
    // SAFETY: Windows 10+ 预定义 SHA-256 算法，由系统分配上下文，不使用密钥。
    if unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut raw,
            null_mut(),
            0,
            null(),
            0,
            0,
        )
    } < 0
    {
        return Err(PlatformError::System);
    }
    let hash = Hash(raw);
    let mut block = vec![0; 128 * 1024];
    loop {
        let size = input.read(&mut block).map_err(map_io)?;
        if size == 0 {
            break;
        }
        // SAFETY: 同步读取有效前缀，长度不超过 128 KiB。
        if unsafe { BCryptHashData(hash.0, block.as_ptr(), size as u32, 0) } < 0 {
            return Err(PlatformError::System);
        }
    }
    let mut digest = [0; 32];
    // SAFETY: 输出为恰好 32 字节的 SHA-256 缓冲区。
    if unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0) } < 0 {
        return Err(PlatformError::System);
    }
    Ok(digest)
}
