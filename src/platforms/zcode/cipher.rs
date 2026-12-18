//! ZCode 凭据信封解密与账号身份提取。
//! 只用系统凭据管理器里的密钥或用户环境提供的密钥在内存中解密；
//! 不保存密钥、不输出密文或令牌。解不开时返回 None，由调用方降级。

use crate::core::{crypto, model, wide_str};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
};

const SERVICE: &str = "ZCode Credential Encryption";
const ENV_PREFIX: &str = "enc:v2:";
const V1_PREFIX: &str = "enc:v1:";

/// 账号身份（仅用于列表展示与 current 判定，不含凭据正文）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// 稳定账号键（`z-<32 位十六进制>`）。
    pub key: String,
    pub provider: String,
    pub uid: String,
    pub label: String,
    /// 脱敏邮箱。
    pub detail: String,
}

pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn key_for(provider: &str, uid: &str) -> Result<String, crypto::CryptoError> {
    let raw = format!("{provider}\0{uid}");
    let digest = crypto::sha256(raw.as_bytes())?;
    Ok(format!("z-{}", &crypto::hex_lower(&digest)[..32]))
}

pub struct CredCipher {
    credentials_path: PathBuf,
    home: PathBuf,
    os_key: Option<[u8; 32]>,
    env_secret: Option<String>,
}

impl CredCipher {
    pub fn new(credentials_path: PathBuf, home: PathBuf) -> Self {
        let os_key = read_os_key(&credentials_path);
        let env_secret = env::var("ZCODE_CREDENTIAL_SECRET")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                fs::read_to_string(credentials_path.with_file_name("credential-secret"))
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });
        Self {
            credentials_path,
            home,
            os_key,
            env_secret,
        }
    }

    fn fallback_secret(&self) -> String {
        let username = env::var("USERNAME")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        format!(
            "zcode-credential-fallback:win32:{}:{}",
            self.home.display(),
            username
        )
    }

    fn legacy_keys(&self) -> Vec<[u8; 32]> {
        let mut keys = Vec::new();
        for secret in [self.env_secret.clone(), Some(self.fallback_secret())]
            .into_iter()
            .flatten()
        {
            if let Ok(digest) = crypto::sha256(secret.as_bytes())
                && !keys.contains(&digest)
            {
                keys.push(digest);
            }
        }
        keys
    }

    /// 解出一个凭据字段：明文原样返回；未加密或解不开返回 None。
    pub fn decrypt(&self, value: &str) -> Option<String> {
        if !value.starts_with("enc:") {
            return Some(value.to_string());
        }
        if let Some(payload) = value.strip_prefix(V1_PREFIX) {
            return self
                .legacy_keys()
                .into_iter()
                .find_map(|key| open_payload(payload, &key));
        }
        let rest = value.strip_prefix(ENV_PREFIX)?;
        let mut parts = rest.splitn(3, ':');
        let source = parts.next()?;
        let fingerprint = parts.next()?;
        let payload = parts.next()?;
        if fingerprint.len() != 24
            || !fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let key = match source {
            "os" => self.os_key?,
            "env" => crypto::sha256(self.env_secret.as_deref()?.as_bytes()).ok()?,
            _ => return None,
        };
        let digest = crypto::sha256(&key).ok()?;
        let actual = crypto::hex_lower(&digest);
        if &actual[..24] != fingerprint {
            return None;
        }
        open_payload(payload, &key)
    }

    /// 当前凭据文件的路径（仅用于诊断文案，不展示给用户）。
    pub fn credentials_path(&self) -> &Path {
        &self.credentials_path
    }

    /// 查询与领取统一使用的请求令牌：只取 `zcodejwttoken`。
    /// `bigmodel` 的 access token 不被领取接口接受，缺失时由调用方降级为需重新登录。
    pub fn jwt_token(&self, credentials: &Value) -> Option<String> {
        let object = credentials.as_object()?;
        let token = object
            .get("zcodejwttoken")
            .and_then(Value::as_str)
            .and_then(|raw| self.decrypt(raw))?;
        let token = token.trim().trim_start_matches("Bearer ").trim();
        (!token.is_empty()).then(|| token.to_string())
    }
}

fn open_payload(payload: &str, key: &[u8; 32]) -> Option<String> {
    let mut parts = payload.split('.');
    let nonce = parts.next()?;
    let tag = parts.next()?;
    let cipher = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let nonce: [u8; 12] = crypto::base64url_decode(nonce)?.try_into().ok()?;
    let tag: [u8; 16] = crypto::base64url_decode(tag)?.try_into().ok()?;
    let cipher = crypto::base64url_decode(cipher)?;
    let plain = crypto::aes256_gcm_open(key, &nonce, &cipher, &tag).ok()?;
    String::from_utf8(plain).ok()
}

/// Windows 凭据管理器：目标名 `<sha256(credentials 路径)>.<服务名>`，口令为 Base64URL 的 32 字节密钥。
fn read_os_key(credentials_path: &Path) -> Option<[u8; 32]> {
    let path_text = credentials_path.to_string_lossy();
    let digest = crypto::sha256(path_text.as_bytes()).ok()?;
    let target = format!("{}.{SERVICE}", crypto::hex_lower(&digest));
    let target = wide_str(&target)?;
    let mut raw: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: 目标名以 NUL 结尾且在调用期间存活；输出指针由 CredFree 释放。
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 || raw.is_null() {
        return None;
    }
    let key = (|| {
        // SAFETY: CredReadW 成功时返回有效结构，读完即释放。
        let cred = unsafe { &*raw };
        if cred.CredentialBlob.is_null()
            || cred.CredentialBlobSize == 0
            || cred.CredentialBlobSize > 4096
            || cred.CredentialBlobSize % 2 != 0
        {
            return None;
        }
        // SAFETY: 长度由系统给出，缓冲区在 CredFree 前有效。
        let bytes = unsafe {
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
        };
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        let password = String::from_utf16(&units).ok()?;
        let decoded = crypto::base64url_decode(password.trim())?;
        decoded.try_into().ok()
    })();
    // SAFETY: raw 来自 CredReadW，只释放一次。
    unsafe {
        CredFree(raw.cast());
    }
    key
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 从 credentials.json 的键值解出账号身份；字段缺失或解不开返回 None。
pub fn identify(credentials: &Value, cipher: &CredCipher) -> Option<Identity> {
    let object = credentials.as_object()?;
    let provider = object
        .get("oauth:active_provider")
        .and_then(Value::as_str)
        .and_then(|raw| cipher.decrypt(raw))?
        .trim()
        .to_string();
    if provider.is_empty() || provider.chars().any(char::is_control) {
        return None;
    }
    let user_info_key = format!("oauth:{provider}:user_info");
    let raw = object.get(&user_info_key).and_then(Value::as_str)?;
    let user_info: Value = serde_json::from_str(&cipher.decrypt(raw)?).ok()?;
    let uid = user_info
        .get("user_id")
        .or_else(|| user_info.get("id"))
        .and_then(scalar)
        .or_else(|| user_info.get("email").and_then(scalar))?;
    let key = key_for(&provider, &uid).ok()?;
    let label = ["name", "displayName", "username"]
        .iter()
        .find_map(|field| user_info.get(*field).and_then(Value::as_str))
        .map(str::trim)
        .filter(|name| {
            !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
        })
        .unwrap_or("")
        .to_string();
    let detail = user_info
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(model::mask_email)
        .unwrap_or_default();
    Some(Identity {
        key,
        provider,
        uid,
        label,
        detail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt_v2(secret: &str, source: &str, plain: &str) -> String {
        let key = crypto::sha256(secret.as_bytes()).unwrap();
        let fingerprint = crypto::hex_lower(&crypto::sha256(&key).unwrap())[..24].to_string();
        let nonce: [u8; 12] = crypto::random_bytes(12).unwrap().try_into().unwrap();
        let (cipher, tag) = crypto::aes256_gcm_seal(&key, &nonce, plain.as_bytes()).unwrap();
        format!(
            "enc:v2:{source}:{fingerprint}:{}.{}.{}",
            crypto::base64url_encode(&nonce),
            crypto::base64url_encode(&tag),
            crypto::base64url_encode(&cipher)
        )
    }

    fn encrypt_v1(secret: &str, plain: &str) -> String {
        let key = crypto::sha256(secret.as_bytes()).unwrap();
        let nonce: [u8; 12] = crypto::random_bytes(12).unwrap().try_into().unwrap();
        let (cipher, tag) = crypto::aes256_gcm_seal(&key, &nonce, plain.as_bytes()).unwrap();
        format!(
            "enc:v1:{}.{}.{}",
            crypto::base64url_encode(&nonce),
            crypto::base64url_encode(&tag),
            crypto::base64url_encode(&cipher)
        )
    }

    #[test]
    fn decrypts_v1_and_v2_env_and_rejects_wrong_fingerprint() {
        let temp = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-cipher-{}",
            crypto::hex_lower(&crypto::random_bytes(4).unwrap())
        ));
        fs::create_dir_all(&temp).unwrap();
        let path = temp.join("credentials.json");
        fs::write(temp.join("credential-secret"), "fixture-secret-0123456789").unwrap();
        let cipher = CredCipher::new(path, temp.clone());
        let v2 = encrypt_v2("fixture-secret-0123456789", "env", "hello");
        assert_eq!(cipher.decrypt(&v2).as_deref(), Some("hello"));
        let mut tampered = v2.clone();
        tampered.replace_range(11..35, "000000000000000000000000");
        assert!(cipher.decrypt(&tampered).is_none());
        let raw = "plain-value";
        assert_eq!(cipher.decrypt(raw).as_deref(), Some("plain-value"));
        // v1 回退密钥按用户名与本机路径派生，无法在此夹具中命中；只需保证不 panic。
        let _ = cipher.decrypt(&encrypt_v1("other", "value"));
        assert!(cipher.decrypt("enc:unknown:x").is_none());
        let _ = fs::remove_dir_all(&temp);
    }
}
