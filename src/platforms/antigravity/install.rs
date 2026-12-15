//! 固定目录只负责定位。允许执行的依据是官方 Windows 单文件发行版 SHA-512，
//! 不是文件名、图标、版本资源或程序自己报告的版本。清单来源与维护见调研文档。
use super::{Budget, UsageError};
use crate::core::{wide_os, wide_str};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Security::Cryptography::{
            BCRYPT_HASH_HANDLE, BCRYPT_SHA512_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
            BCryptFinishHash, BCryptHashData,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
        },
        System::{Com::CoTaskMemFree, Environment::GetEnvironmentVariableW},
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    },
    core::GUID,
};

pub(super) type Version = [u16; 3];
// 2026-12-16: windows_amd64.json / windows_arm64.json 的单文件摘要，非压缩包摘要。
const RELEASES: &[(&str, Version)] = &[
    (
        "3908c615d207cade5a119d94c91dfd00de7e23013fffa5fc7892911991de0fe9a24bd4b0a68a191fdf0cc510d44eb03dfd1ddd801973ee62bc5218986782a65f",
        [1, 5, 31],
    ),
    (
        "e9f3d0af2140893a09ce23d8d636b40ce84602fdd8dae3a678f3322a5639ab7d9add53beb5d0e9b864cd78b1ef77135635992ec8f380d022053d8899363db2b6",
        [1, 5, 31],
    ),
];

pub(super) fn folder(id: &GUID) -> Result<PathBuf, UsageError> {
    let mut raw = null_mut();
    // SAFETY: 成功后取得系统分配的 NUL 结尾 UTF-16；复制后只释放一次。
    unsafe {
        let result = SHGetKnownFolderPath(id, 0, null_mut(), &mut raw);
        if result < 0 || raw.is_null() {
            CoTaskMemFree(raw.cast());
            return Err(UsageError::System);
        }
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)));
        CoTaskMemFree(raw.cast());
        Ok(path)
    }
}

/// 仅检查是否有非默认身份来源，不取环境变量的值，也不替用户移除它后查询另一账号。
pub(super) fn check_context() -> Result<(), UsageError> {
    for name in [
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AGY_ADC_AUTH",
        "GEMINI_HOME",
        "GEMINI_DIR",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        "GOOGLE_APPLICATION_CREDENTIALS",
    ] {
        let key = wide_str(name).ok_or(UsageError::System)?;
        // SAFETY: key 已终止；空输出缓冲与 0 长度仅请求所需尺寸，绝不取得变量正文。
        if unsafe { GetEnvironmentVariableW(key.as_ptr(), null_mut(), 0) } != 0 {
            return Err(UsageError::UnsupportedContext);
        }
    }
    Ok(())
}

fn map_io(err: io::Error) -> UsageError {
    if err.kind() == io::ErrorKind::NotFound {
        UsageError::NotInstalled
    } else {
        UsageError::System
    }
}

pub(super) struct Image {
    pub path: PathBuf,
    // 保留至两个进程退出；防止校验后经改名或写入替换目标文件。
    _parents: Vec<File>,
    exe: File,
}

impl Image {
    pub fn locate() -> Result<Self, UsageError> {
        Self::open_at(&folder(&FOLDERID_LocalAppData)?)
    }

    pub(super) fn open_at(local: &Path) -> Result<Self, UsageError> {
        let path = local.join(r"agy\bin\agy.exe");
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(UsageError::Unverified);
        };
        if !matches!(prefix.kind(), Prefix::Disk(_))
            || !matches!(parts.next(), Some(Component::RootDir))
            || !parts.all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(UsageError::Unverified);
        }
        let mut cursor = PathBuf::from(prefix.as_os_str());
        cursor.push(r"\");
        let drive = wide_os(cursor.as_os_str()).ok_or(UsageError::Unverified)?;
        // SAFETY: 只传入 NUL 结尾的盘符根路径。DRIVE_FIXED = 3，拒绝映射网络盘。
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(UsageError::Unverified);
        }
        let mut parents = Vec::new();
        for part in path.components().skip(2) {
            cursor.push(part);
            if cursor == path {
                break;
            }
            let dir = OpenOptions::new()
                .read(true)
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(&cursor)
                .map_err(map_io)?;
            let meta = dir.metadata().map_err(map_io)?;
            if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(UsageError::Unverified);
            }
            parents.push(dir);
        }
        let exe = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .map_err(map_io)?;
        let meta = exe.metadata().map_err(map_io)?;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !(1..=2_147_483_648).contains(&meta.len())
        {
            return Err(UsageError::Unverified);
        }
        Ok(Self {
            path,
            _parents: parents,
            exe,
        })
    }

    pub fn verify(&mut self, budget: &Budget<'_>) -> Result<Version, UsageError> {
        let digest = sha512(&mut self.exe, budget)?;
        release(&digest).ok_or(UsageError::Unverified)
    }
}

pub(super) fn release(digest: &[u8; 64]) -> Option<Version> {
    RELEASES.iter().find_map(|(pin, version)| {
        let same = pin.len() == 128
            && pin
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .zip(digest)
                .all(|(pair, actual)| {
                    std::str::from_utf8(pair)
                        .ok()
                        .and_then(|s| u8::from_str_radix(s, 16).ok())
                        == Some(*actual)
                });
        same.then_some(*version)
    })
}

struct Hash(BCRYPT_HASH_HANDLE);
impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: 仅持有 BCryptCreateHash 成功返回的句柄，未转让所有权。
        unsafe {
            BCryptDestroyHash(self.0);
        }
    }
}

pub(super) fn sha512(mut input: impl Read, budget: &Budget<'_>) -> Result<[u8; 64], UsageError> {
    let mut raw = null_mut();
    // SAFETY: 使用 Windows 10+ 预定义 SHA-512 句柄；由 CNG 分配哈希上下文，非 HMAC。
    if unsafe {
        BCryptCreateHash(
            BCRYPT_SHA512_ALG_HANDLE,
            &mut raw,
            null_mut(),
            0,
            std::ptr::null(),
            0,
            0,
        )
    } < 0
    {
        return Err(UsageError::System);
    }
    let hash = Hash(raw);
    let mut block = vec![0u8; 128 * 1024];
    loop {
        budget.check()?;
        let n = input.read(&mut block).map_err(map_io)?;
        if n == 0 {
            break;
        }
        // SAFETY: n 不超过 128 KiB；CNG 同步读取块的有效前缀。
        if unsafe { BCryptHashData(hash.0, block.as_ptr(), n as u32, 0) } < 0 {
            return Err(UsageError::System);
        }
    }
    let mut digest = [0u8; 64];
    // SAFETY: SHA-512 固定写入 64 字节，digest 在本次调用期间有效。
    if unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 64, 0) } < 0 {
        return Err(UsageError::System);
    }
    Ok(digest)
}
