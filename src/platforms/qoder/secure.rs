//! Electron safeStorage（Windows）：`Local State` 的 DPAPI 密钥 + `v10` AES-256-GCM 信封。
//! 只在本机内存中持有密钥；错误文案不包含密文、密钥或令牌。

use crate::core::{crypto, platform::PlatformError, secret};
use serde_json::Value;
use std::{fs, path::Path};

const PREFIX: &[u8] = b"v10";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

fn unreadable() -> PlatformError {
    PlatformError::Message(
        "无法解开 Qoder 的本机登录文件。若客户端刚升级或尚未登录，请先在 Qoder 里登录一次再试。"
            .into(),
    )
}

/// 读取 `Local State` 的 `os_crypt.encrypted_key`，经 DPAPI 解出 32 字节 AES key。
pub fn read_key(app_dir: &Path) -> Result<[u8; 32], PlatformError> {
    let raw = fs::read(app_dir.join("Local State")).map_err(|_| unreadable())?;
    let value: Value = serde_json::from_slice(&raw).map_err(|_| unreadable())?;
    let encoded = value["os_crypt"]["encrypted_key"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(unreadable)?;
    let blob = crypto::base64_decode(encoded).ok_or_else(unreadable)?;
    let protected = blob.strip_prefix(b"DPAPI").ok_or_else(unreadable)?;
    let key = secret::unprotect(protected)?;
    key.try_into().map_err(|_| unreadable())
}

/// 解开 `v10` + nonce(12) + AES-256-GCM 密文 + tag(16)。
pub fn decrypt_auth(blob: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, PlatformError> {
    if blob.len() < PREFIX.len() + NONCE_LEN + TAG_LEN || &blob[..PREFIX.len()] != PREFIX {
        return Err(unreadable());
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&blob[PREFIX.len()..PREFIX.len() + NONCE_LEN]);
    let tag_start = blob.len() - TAG_LEN;
    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&blob[tag_start..]);
    let cipher = &blob[PREFIX.len() + NONCE_LEN..tag_start];
    crypto::aes256_gcm_open(key, &nonce, cipher, &tag).map_err(|_| unreadable())
}

/// 用当前密钥重新封装为客户端可读的 `v10` 信封（随机 nonce）。
pub fn encrypt_auth(plain: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, PlatformError> {
    let nonce_vec = crypto::random_bytes(NONCE_LEN).map_err(|_| unreadable())?;
    let nonce: [u8; NONCE_LEN] = nonce_vec.try_into().map_err(|_| unreadable())?;
    let (cipher, tag) = crypto::aes256_gcm_seal(key, &nonce, plain).map_err(|_| unreadable())?;
    let mut out = Vec::with_capacity(PREFIX.len() + NONCE_LEN + cipher.len() + TAG_LEN);
    out.extend_from_slice(PREFIX);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&cipher);
    out.extend_from_slice(&tag);
    Ok(out)
}

#[cfg(test)]
pub(super) fn seal_with_key(plain: &[u8], key: &[u8; 32]) -> Vec<u8> {
    encrypt_auth(plain, key).expect("fixture seal")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v10_round_trips_and_rejects_tampering() {
        let key = [3u8; 32];
        let plain = br#"{"token":"fixture-only"}"#;
        let sealed = encrypt_auth(plain, &key).unwrap();
        assert_eq!(&sealed[..3], b"v10");
        assert_eq!(decrypt_auth(&sealed, &key).unwrap(), plain);

        let mut broken = sealed.clone();
        *broken.last_mut().unwrap() ^= 0xff;
        assert!(decrypt_auth(&broken, &key).is_err());
        let mut wrong = key;
        wrong[0] ^= 1;
        assert!(decrypt_auth(&sealed, &wrong).is_err());
        assert!(decrypt_auth(b"v11short", &key).is_err());
    }
}
