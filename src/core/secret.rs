//! 本机凭据与状态文件：DPAPI 加解密、原子写、覆盖前备份轮转、随机标识。
//! 不打印路径以外的任何内容；错误信息不含凭据正文。

use super::wide_os;
use std::{
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
};

/// 栖木自己的状态目录名，位于 `%USERPROFILE%` 下。
const STATE_DIR: &str = ".cadt-perch";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// 找不到当前用户的主目录。
    NoHome,
    /// 创建目录或写入临时文件失败。
    Write,
    /// 替换目标文件失败（文件被占用或路径无效）。
    Replace,
    /// DPAPI 加密或解密失败（文件损坏，或换了 Windows 账户）。
    Protect,
    /// 系统随机数不可用。
    Random,
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoHome => "找不到当前用户的主目录，无法保存本机状态。",
            Self::Write => "无法写入本机状态文件，请检查磁盘空间与目录权限。",
            Self::Replace => "无法替换本机状态文件，请确认文件没有被其他程序占用。",
            Self::Protect => "无法加密或读取本机凭据；它只能由保存它的 Windows 账户解开。",
            Self::Random => "系统随机数发生器不可用，无法生成临时文件名。",
        })
    }
}

impl std::error::Error for SecretError {}

/// `%USERPROFILE%\.cadt-perch`：不沿用旧启动器的状态目录。
pub fn state_dir() -> Result<PathBuf, SecretError> {
    let profile = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty());
    let profile = profile.ok_or(SecretError::NoHome)?;
    Ok(PathBuf::from(profile).join(STATE_DIR))
}

/// 生成 `byte_len` 字节系统随机数的十六进制形式。
pub fn random_hex(byte_len: usize) -> Result<String, SecretError> {
    if byte_len == 0 {
        return Ok(String::new());
    }
    let mut bytes = vec![0u8; byte_len];
    let len = u32::try_from(bytes.len()).map_err(|_| SecretError::Random)?;
    // SAFETY: 输出缓冲区长度与传入字节数一致；使用系统首选 RNG，不需要算法句柄。
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(SecretError::Random);
    }
    let mut hex = String::with_capacity(byte_len * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// 生成一个系统级随机无符号 32 位整数，用于定时任务的错峰波动与退避抖动。
pub fn random_u32() -> Result<u32, SecretError> {
    let mut bytes = [0u8; 4];
    // SAFETY: 固定 4 字节栈缓冲区，使用系统首选 RNG。
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(SecretError::Random);
    }
    Ok(u32::from_le_bytes(bytes))
}

/// 用当前 Windows 用户的 DPAPI 加密；只有同一用户在本机才能解开。
pub fn protect(plain: &[u8]) -> Result<Vec<u8>, SecretError> {
    dpapi(plain, false)
}

/// 解开 [`protect`] 的结果；失败不区分原因，避免泄露细节。
pub fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, SecretError> {
    dpapi(cipher, true)
}

fn dpapi(data: &[u8], decrypt: bool) -> Result<Vec<u8>, SecretError> {
    let len = u32::try_from(data.len()).map_err(|_| SecretError::Protect)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: 输入缓冲区在调用期间有效；不传熵与提示窗口；输出由 DPAPI 分配，下面用 LocalFree 释放。
    let ok = unsafe {
        if decrypt {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(SecretError::Protect);
    }
    // SAFETY: 成功时 DPAPI 返回由 LocalFree 释放的缓冲区，长度由系统给出。
    let bytes = unsafe {
        let slice = if output.cbData == 0 || output.pbData.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize)
        };
        let copy = slice.to_vec();
        LocalFree(output.pbData as _);
        copy
    };
    Ok(bytes)
}

/// 先写同目录临时文件并刷盘，再用 `MoveFileExW` 原子替换目标。
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), SecretError> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or(SecretError::Write)?;
    fs::create_dir_all(parent).map_err(|_| SecretError::Write)?;
    let temp = temp_path(path)?;
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| SecretError::Write)?;
        file.write_all(data)
            .and_then(|()| file.sync_all())
            .map_err(|_| SecretError::Write)?;
        drop(file);
        let from = wide_os(temp.as_os_str()).ok_or(SecretError::Replace)?;
        let to = wide_os(path.as_os_str()).ok_or(SecretError::Replace)?;
        // SAFETY: 两个宽字符串都以 NUL 结尾并在调用期间存活。
        let moved = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            Err(SecretError::Replace)
        } else {
            Ok(())
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// 覆盖写：目标已存在时先做备份轮转，再原子写入。
pub fn write_with_backup(path: &Path, data: &[u8], keep_backups: usize) -> Result<(), SecretError> {
    if path.is_file() {
        backup(path, keep_backups)?;
    }
    write_atomic(path, data)
}

/// 把现有文件轮转为 `<文件名>.1.bak`（最新）…`.N.bak`（最旧），最多保留 `keep` 份。
/// 目标文件不存在时什么也不做。
pub fn backup(path: &Path, keep: usize) -> Result<(), SecretError> {
    if keep == 0 || !path.is_file() {
        return Ok(());
    }
    match fs::remove_file(backup_slot(path, keep)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(SecretError::Write),
    }
    for index in (1..keep).rev() {
        let from = backup_slot(path, index);
        if from.is_file() {
            fs::rename(&from, backup_slot(path, index + 1)).map_err(|_| SecretError::Write)?;
        }
    }
    fs::copy(path, backup_slot(path, 1)).map_err(|_| SecretError::Write)?;
    Ok(())
}

fn temp_path(path: &Path) -> Result<PathBuf, SecretError> {
    let name = path.file_name().ok_or(SecretError::Write)?;
    let mut temp = OsString::from(name);
    temp.push(format!(".{}.tmp", random_hex(6)?));
    let mut full = path.to_path_buf();
    full.set_file_name(temp);
    Ok(full)
}

fn backup_slot(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}.bak"));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-secret-{name}-{}",
                random_hex(6).unwrap()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dpapi_roundtrip_and_tamper_rejection() {
        let secret = br#"{"token":"fixture-only"}"#;
        let sealed = protect(secret).unwrap();
        assert_ne!(sealed.as_slice(), secret.as_slice());
        assert_eq!(unprotect(&sealed).unwrap(), secret);

        let mut broken = sealed;
        let last = broken.len() - 1;
        broken[last] ^= 0xff;
        assert_eq!(unprotect(&broken).unwrap_err(), SecretError::Protect);
        assert_eq!(
            unprotect(b"not a dpapi blob").unwrap_err(),
            SecretError::Protect
        );
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_files() {
        let dir = TempDir::new("atomic");
        let target = dir.0.join("nested").join("state.json");
        write_atomic(&target, b"one").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"one");
        write_atomic(&target, b"two").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");

        let names: Vec<OsString> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![OsString::from("state.json")]);
    }

    #[test]
    fn backups_rotate_and_keep_limit() {
        let dir = TempDir::new("backup");
        let file = dir.0.join("账号.json");

        write_with_backup(&file, b"v1", 2).unwrap();
        assert!(!backup_slot(&file, 1).exists());

        write_with_backup(&file, b"v2", 2).unwrap();
        write_with_backup(&file, b"v3", 2).unwrap();
        write_with_backup(&file, b"v4", 2).unwrap();

        assert_eq!(fs::read(&file).unwrap(), b"v4");
        assert_eq!(fs::read(backup_slot(&file, 1)).unwrap(), b"v3");
        assert_eq!(fs::read(backup_slot(&file, 2)).unwrap(), b"v2");
        assert!(!backup_slot(&file, 3).exists());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }

    #[test]
    fn backup_of_missing_file_is_a_noop() {
        let dir = TempDir::new("missing");
        let file = dir.0.join("absent.bin");
        backup(&file, 3).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn random_hex_is_hex_and_distinct() {
        let a = random_hex(8).unwrap();
        let b = random_hex(8).unwrap();
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert_eq!(random_hex(0).unwrap(), "");
    }

    #[test]
    fn state_dir_sits_under_user_profile() {
        match std::env::var_os("USERPROFILE") {
            Some(home) if !home.is_empty() => {
                assert_eq!(state_dir().unwrap(), PathBuf::from(home).join(STATE_DIR));
            }
            _ => assert_eq!(state_dir().unwrap_err(), SecretError::NoHome),
        }
    }
}
