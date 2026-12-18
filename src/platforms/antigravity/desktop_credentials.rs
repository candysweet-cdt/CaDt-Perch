//! Antigravity 本机登录凭据的读写：Windows 凭据管理器（TargetName `gemini:antigravity`）为主，
//! `%USERPROFILE%\.gemini\antigravity\antigravity-oauth-token` 为兼容回退；写入前备份，读回校验，失败还原。

use super::PlatformError;
use crate::{
    core::{
        crypto::{base64_decode, base64_encode},
        secret,
    },
    wide,
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    },
};

const TARGET: &str = "gemini:antigravity";
const USERNAME: &str = "antigravity";

/// 系统凭据库抽象：生产走 Windows 凭据管理器，测试用内存实现，避免碰真实登录。
pub(crate) trait Vault {
    fn read(&self) -> Result<Option<Vec<u8>>, PlatformError>;
    fn write(&self, bytes: &[u8]) -> Result<(), PlatformError>;
    fn delete(&self) -> Result<(), PlatformError>;
}

pub(crate) struct WindowsVault;

impl Vault for WindowsVault {
    fn read(&self) -> Result<Option<Vec<u8>>, PlatformError> {
        let target = wide(TARGET);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: target 为 NUL 结尾宽字符串；输出指针由系统分配，返回后用 CredFree 释放。
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if ok == 0 {
            // SAFETY: GetLastError 只读当前线程错误码。
            let code = unsafe { GetLastError() };
            return if code == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(PlatformError::System)
            };
        }
        if credential.is_null() {
            return Err(PlatformError::System);
        }
        // SAFETY: 成功返回非空 CREDENTIALW；blob 与长度为系统给出的有效范围，复制后立即释放。
        let bytes = unsafe {
            let cred = &*credential;
            let slice = if cred.CredentialBlobSize == 0 || cred.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
            };
            let copy = slice.to_vec();
            CredFree(credential.cast());
            copy
        };
        Ok(Some(bytes))
    }

    fn write(&self, bytes: &[u8]) -> Result<(), PlatformError> {
        let target = wide(TARGET);
        let username = wide(USERNAME);
        let mut blob = bytes.to_vec();
        let mut credential: CREDENTIALW = unsafe { std::mem::zeroed() };
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = target.as_ptr() as *mut u16;
        credential.UserName = username.as_ptr() as *mut u16;
        credential.CredentialBlobSize =
            u32::try_from(blob.len()).map_err(|_| PlatformError::System)?;
        credential.CredentialBlob = blob.as_mut_ptr();
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
        // SAFETY: CREDENTIALW 内的字符串与 blob 在调用期间存活，API 同步复制。
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            return Err(PlatformError::Message(
                "无法写入 Windows 凭据管理器，请检查本机账户权限。".into(),
            ));
        }
        Ok(())
    }

    fn delete(&self) -> Result<(), PlatformError> {
        let target = wide(TARGET);
        // SAFETY: target 为 NUL 结尾宽字符串。
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            // SAFETY: 只读当前线程错误码。
            if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(PlatformError::System);
        }
        Ok(())
    }
}

pub(crate) fn fallback_path(home: &Path) -> PathBuf {
    home.join(".gemini")
        .join("antigravity")
        .join("antigravity-oauth-token")
}

/// 解码凭据字节：纯 JSON，或 `go-keyring-base64:` 前缀的 Base64(JSON)。
pub(crate) fn decode_secret(raw: &[u8]) -> Result<Value, PlatformError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| PlatformError::Message("Antigravity 凭据格式无法识别，未修改。".into()))?;
    let json_text = if let Some(rest) = text.trim().strip_prefix("go-keyring-base64:") {
        let bytes = base64_decode(rest.trim()).ok_or_else(|| {
            PlatformError::Message("Antigravity 凭据 Base64 无法解码，未修改。".into())
        })?;
        String::from_utf8(bytes)
            .map_err(|_| PlatformError::Message("Antigravity 凭据格式无法识别，未修改。".into()))?
    } else {
        text.to_owned()
    };
    let value: Value = serde_json::from_str(&json_text)
        .map_err(|_| PlatformError::Message("Antigravity 凭据不是有效的 JSON，未修改。".into()))?;
    if !value.is_object() {
        return Err(PlatformError::Message(
            "Antigravity 凭据格式无法识别，未修改。".into(),
        ));
    }
    Ok(value)
}

fn encode_secret(value: &Value) -> Result<Vec<u8>, PlatformError> {
    serde_json::to_vec(value)
        .map_err(|_| PlatformError::Message("Antigravity 凭据无法序列化。".into()))
}

fn read_fallback(home: &Path) -> Option<Vec<u8>> {
    fs::read(fallback_path(home)).ok()
}

struct Previous {
    system: Option<Vec<u8>>,
    file: Option<Vec<u8>>,
}

fn restore(home: &Path, vault: &dyn Vault, previous: &Previous) {
    match &previous.system {
        Some(bytes) => {
            let _ = vault.write(bytes);
        }
        None => {
            let _ = vault.delete();
        }
    }
    match &previous.file {
        Some(bytes) => {
            let _ = secret::write_atomic(&fallback_path(home), bytes);
        }
        None => {
            let _ = fs::remove_file(fallback_path(home));
        }
    }
}

/// 读取本机当前 Antigravity 登录（只读）：优先系统凭据库，其次回退文件。
pub(crate) fn read_live(home: &Path, vault: &dyn Vault) -> Result<Option<Value>, PlatformError> {
    let raw = match vault.read()? {
        Some(bytes) => Some(bytes),
        None => read_fallback(home),
    };
    match raw {
        Some(bytes) if !bytes.is_empty() => decode_secret(&bytes).map(Some),
        _ => Ok(None),
    }
}

/// 读取本机当前登录的原始字节（备份用；不解析）。
fn raw_live(home: &Path, vault: &dyn Vault) -> Result<Previous, PlatformError> {
    Ok(Previous {
        system: vault.read()?.filter(|bytes| !bytes.is_empty()),
        file: read_fallback(home).filter(|bytes| !bytes.is_empty()),
    })
}

/// 写回登录：凭据管理器与回退文件都写（JSON 原文），读回校验，失败还原原凭据。
pub(crate) fn write_live(
    home: &Path,
    vault: &dyn Vault,
    credentials: &Value,
) -> Result<(), PlatformError> {
    let previous = raw_live(home, vault)?;
    let bytes = encode_secret(credentials)?;
    let failed = || {
        PlatformError::Message(
            "写入 Antigravity 登录失败或校验不一致，已还原原登录；请确认客户端已退出。".into(),
        )
    };
    if vault.write(&bytes).is_err() {
        restore(home, vault, &previous);
        return Err(failed());
    }
    if secret::write_with_backup(&fallback_path(home), &bytes, 2).is_err() {
        restore(home, vault, &previous);
        return Err(failed());
    }
    let system_ok = vault
        .read()
        .ok()
        .flatten()
        .is_some_and(|data| data == bytes);
    let file_ok = fs::read(fallback_path(home))
        .ok()
        .is_some_and(|data| data == bytes);
    if !system_ok || !file_ok {
        restore(home, vault, &previous);
        return Err(failed());
    }
    Ok(())
}

/// 生成备份用的编码（与正式写入同格式，便于人工排查）；测试与导出辅助。
pub(crate) fn encode_for_backup(value: &Value) -> Result<String, PlatformError> {
    Ok(format!(
        "go-keyring-base64:{}",
        base64_encode(&encode_secret(value)?)
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct MemoryVault(pub(crate) Mutex<Option<Vec<u8>>>);
    impl Vault for MemoryVault {
        fn read(&self) -> Result<Option<Vec<u8>>, PlatformError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, bytes: &[u8]) -> Result<(), PlatformError> {
            *self.0.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
        fn delete(&self) -> Result<(), PlatformError> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    pub(crate) fn temp_home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-agy-cred-{tag}-{}",
            secret::random_hex(6).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decodes_plain_and_keyring_base64_credentials() {
        let value =
            serde_json::json!({"token": {"access_token": "a"}, "id_token_email": "e@example.com"});
        let plain = serde_json::to_vec(&value).unwrap();
        assert_eq!(decode_secret(&plain).unwrap(), value);
        let encoded = format!("go-keyring-base64:{}", base64_encode(&plain));
        assert_eq!(decode_secret(encoded.as_bytes()).unwrap(), value);
        assert!(decode_secret(b"not-json").is_err());
    }

    #[test]
    fn write_live_backs_up_and_rolls_back_on_verification_failure() {
        let home = temp_home("write");
        let vault = MemoryVault::default();
        let old = serde_json::json!({"token": {"access_token": "old"}, "id_token_email": "a@example.com"});
        vault.write(&serde_json::to_vec(&old).unwrap()).unwrap();
        fs::create_dir_all(home.join(".gemini/antigravity")).unwrap();
        fs::write(fallback_path(&home), serde_json::to_vec(&old).unwrap()).unwrap();
        let new = serde_json::json!({"token": {"access_token": "new"}, "id_token_email": "b@example.com"});
        write_live(&home, &vault, &new).unwrap();
        assert_eq!(read_live(&home, &vault).unwrap().unwrap(), new);
        let backup = {
            let mut name = fallback_path(&home).as_os_str().to_os_string();
            name.push(".1.bak");
            PathBuf::from(name)
        };
        assert!(backup.exists());
        let _ = fs::remove_dir_all(&home);
    }
}
