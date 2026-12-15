//! WorkBuddy 凭据 JSON 的校验与账号标识派生。
//! 普通个人账号直接用 uid 作为键；企业或其他身份按作用域做 SHA-256，
//! 使同一 uid 的个人与企业登录可以共存、互不覆盖。

use crate::{
    core::{model::Edition, platform::PlatformError},
    platforms::workbuddy::paths,
};
use serde_json::{Value, json};
use std::ptr;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_OBJECT_LENGTH, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash,
    BCryptDestroyHash, BCryptFinishHash, BCryptGetProperty, BCryptHashData,
    BCryptOpenAlgorithmProvider,
};

const MAX_UID_LEN: usize = 100;
const MAX_KEY_LEN: usize = 128;
const BOM: &[u8] = &[0xef, 0xbb, 0xbf];

/// 已解析的凭据与稳定标识。
#[derive(Clone, Debug)]
pub struct Identity {
    /// 状态目录中的账号键（也是文件名前缀）。
    pub key: String,
    /// 凭据中的 `account.uid`。
    pub uid: String,
    pub value: Value,
}

/// uid 只允许 ASCII 字母数字、`-`、`_`，防止路径穿越与不可见字符。
pub fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= MAX_UID_LEN
        && uid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// 账号键：uid 或 `identity-<64 位小写十六进制>`，同样只能作为安全文件名。
pub fn valid_key(key: &str) -> bool {
    if let Some(digest) = key.strip_prefix("identity-") {
        return digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    }
    key.len() <= MAX_KEY_LEN && valid_uid(key)
}

pub fn account_kind(value: &Value) -> String {
    value["account"]["type"]
        .as_str()
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or("personal")
        .to_ascii_lowercase()
}

pub fn enterprise_id(value: &Value) -> &str {
    ["enterpriseId", "enterprise_id"]
        .iter()
        .find_map(|key| value["account"].get(*key).and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .unwrap_or("")
}

/// 参与旧版会话共享池的普通个人账号（只用于判断键规则与积分/签到资格）。
pub fn plain_personal(value: &Value) -> bool {
    let account = &value["account"];
    let deployment = account["accountType"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    let domain = value["auth"]["domain"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    account_kind(value) == "personal"
        && enterprise_id(value).is_empty()
        && account["isIOA"] != true
        && account["isCurrentOneIdEnterprise"] != true
        && !["enterprise", "team", "ultimate", "exclusive", "ioa", "vpc"]
            .contains(&deployment.as_str())
        && [
            "",
            "www.workbuddy.cn",
            "www.codebuddy.cn",
            "www.workbuddy.ai",
        ]
        .contains(&domain.as_str())
}

/// 账号最近一次登录使用的域名（小写）；缺失时按区服兜底。
pub fn domain_of(value: &Value, edition: Edition) -> String {
    value["auth"]["domain"]
        .as_str()
        .filter(|domain| !domain.trim().is_empty())
        .unwrap_or(paths::default_domain(edition))
        .trim()
        .to_ascii_lowercase()
}

/// 登录是否完整：必须有合法 uid、auth 对象和 accessToken（明文或 `$wbEncrypted` 信封）。
pub fn identify(raw: &[u8], edition: Edition) -> Result<Identity, PlatformError> {
    let raw = raw.strip_prefix(BOM).unwrap_or(raw);
    let value: Value = serde_json::from_slice(raw).map_err(|_| {
        PlatformError::Message("登录凭据正在写入或格式损坏，请在客户端确认登录状态后重试。".into())
    })?;
    let uid = value["account"]["uid"]
        .as_str()
        .filter(|uid| valid_uid(uid))
        .ok_or_else(|| {
            PlatformError::Message("登录信息中的账号标识无效，请在客户端重新登录。".into())
        })?
        .to_string();
    if !value["auth"].is_object() || !token_present(&value["auth"]["accessToken"]) {
        return Err(PlatformError::NotLoggedIn);
    }
    let kind = &value["account"]["type"];
    if !kind.is_null() && !kind.is_string() {
        return Err(PlatformError::Message(
            "登录信息中的账号类型格式无效，请在客户端重新登录。".into(),
        ));
    }
    let key = if plain_personal(&value) {
        uid.clone()
    } else {
        let account = &value["account"];
        let enterprise = enterprise_id(&value).to_string();
        let deployment = account["accountType"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        let scope = json!([
            uid,
            account_kind(&value),
            enterprise,
            if enterprise.is_empty() && account_kind(&value) == "personal" {
                json!([
                    deployment,
                    account["isIOA"] == true,
                    account["isCurrentOneIdEnterprise"] == true,
                ])
            } else {
                Value::Null
            },
            domain_of(&value, edition),
        ]);
        let bytes = serde_json::to_vec(&scope)
            .map_err(|_| PlatformError::Message("无法生成账号身份标识。".into()))?;
        format!("identity-{}", sha256_hex(&bytes)?)
    };
    Ok(Identity { key, uid, value })
}

fn token_present(token: &Value) -> bool {
    match token {
        Value::String(text) => !text.trim().is_empty(),
        Value::Object(map) => {
            map.get("$wbEncrypted").and_then(Value::as_i64) == Some(1)
                && map
                    .get("envelope")
                    .and_then(Value::as_str)
                    .is_some_and(|envelope| !envelope.is_empty())
        }
        _ => false,
    }
}

fn sha256_hex(data: &[u8]) -> Result<String, PlatformError> {
    let failed = || PlatformError::Message("无法生成账号身份标识。".into());
    let mut algorithm = ptr::null_mut();
    // SAFETY: 算法句柄由本函数打开、在结束时关闭。
    if unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, ptr::null(), 0)
    } < 0
    {
        return Err(failed());
    }
    let outcome = (|| {
        let mut object_len: u32 = 0;
        let mut returned: u32 = 0;
        // SAFETY: 输出缓冲区为 u32，长度与类型一致。
        if unsafe {
            BCryptGetProperty(
                algorithm,
                BCRYPT_OBJECT_LENGTH,
                (&mut object_len as *mut u32).cast(),
                4,
                &mut returned,
                0,
            )
        } < 0
        {
            return Err(failed());
        }
        let mut object = vec![0u8; object_len as usize];
        let mut hash = ptr::null_mut();
        // SAFETY: 哈希对象缓冲区在哈希生命周期内保持有效，不使用密钥。
        if unsafe {
            BCryptCreateHash(
                algorithm,
                &mut hash,
                object.as_mut_ptr(),
                object_len,
                ptr::null(),
                0,
                0,
            )
        } < 0
        {
            return Err(failed());
        }
        let result = (|| {
            let len = u32::try_from(data.len()).map_err(|_| failed())?;
            // SAFETY: hash 句柄有效，输入切片在调用期间存活。
            if unsafe { BCryptHashData(hash, data.as_ptr(), len, 0) } < 0 {
                return Err(failed());
            }
            let mut digest = [0u8; 32];
            // SAFETY: 输出缓冲区为 32 字节，与 SHA-256 摘要长度一致。
            if unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), 32, 0) } < 0 {
                return Err(failed());
            }
            let mut hex = String::with_capacity(64);
            for byte in digest {
                use std::fmt::Write as _;
                let _ = write!(hex, "{byte:02x}");
            }
            Ok(hex)
        })();
        // SAFETY: hash 由上面的 BCryptCreateHash 创建，只销毁一次。
        unsafe {
            BCryptDestroyHash(hash);
        }
        result
    })();
    // SAFETY: algorithm 由上面的 BCryptOpenAlgorithmProvider 打开，只关闭一次。
    unsafe {
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn personal(uid: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "account": {
                "uid": uid,
                "type": "personal",
                "nickname": "测试昵称",
                "enterpriseName": "测试企业",
            },
            "auth": {
                "accessToken": "fixture-token",
                "domain": "www.workbuddy.cn"
            }
        }))
        .unwrap()
    }

    #[test]
    fn personal_account_uses_uid_as_key() {
        let id = identify(&personal("user-123"), Edition::China).unwrap();
        assert_eq!(id.key, "user-123");
        assert_eq!(id.uid, "user-123");
        assert!(valid_key(&id.key));
    }

    #[test]
    fn enterprise_and_personal_with_same_uid_have_distinct_keys() {
        let personal = identify(&personal("same-uid"), Edition::China).unwrap();
        let enterprise_raw = serde_json::to_vec(&json!({
            "account": {
                "uid": "same-uid",
                "type": "enterprise",
                "enterpriseId": "ent-1",
            },
            "auth": { "accessToken": "fixture-token", "domain": "www.workbuddy.cn" }
        }))
        .unwrap();
        let enterprise = identify(&enterprise_raw, Edition::China).unwrap();
        assert_ne!(personal.key, enterprise.key);
        assert!(enterprise.key.starts_with("identity-"));
        assert_eq!(enterprise.key.len(), "identity-".len() + 64);
        assert_ne!(enterprise.uid, enterprise.key);

        let other_enterprise = serde_json::to_vec(&json!({
            "account": {
                "uid": "same-uid",
                "type": "enterprise",
                "enterpriseId": "ent-2",
            },
            "auth": { "accessToken": "fixture-token", "domain": "www.workbuddy.cn" }
        }))
        .unwrap();
        let other = identify(&other_enterprise, Edition::China).unwrap();
        assert_ne!(enterprise.key, other.key);

        // 同输入稳定
        let again = identify(&enterprise_raw, Edition::China).unwrap();
        assert_eq!(enterprise.key, again.key);
    }

    #[test]
    fn incomplete_or_invalid_credentials_are_rejected() {
        // 缺 token
        let missing_token = serde_json::to_vec(&json!({
            "account": { "uid": "user-1" },
            "auth": { "domain": "www.workbuddy.cn" }
        }))
        .unwrap();
        assert!(identify(&missing_token, Edition::China).is_err());

        // 空 token
        let empty_token = serde_json::to_vec(&json!({
            "account": { "uid": "user-1" },
            "auth": { "accessToken": "  " }
        }))
        .unwrap();
        assert!(identify(&empty_token, Edition::China).is_err());

        // 加密信封形式视为有效
        let encrypted = serde_json::to_vec(&json!({
            "account": { "uid": "user-1" },
            "auth": { "accessToken": { "$wbEncrypted": 1, "envelope": "ZW52" } }
        }))
        .unwrap();
        assert!(identify(&encrypted, Edition::China).is_ok());

        // uid 含路径字符
        let bad_uid = personal("../user");
        assert!(identify(&bad_uid, Edition::China).is_err());

        // 非字符串账号类型
        let bad_type = serde_json::to_vec(&json!({
            "account": { "uid": "user-1", "type": 7 },
            "auth": { "accessToken": "fixture-token" }
        }))
        .unwrap();
        assert!(identify(&bad_type, Edition::China).is_err());

        // 非法 JSON 与 UTF-8 BOM 容忍
        assert!(identify(b"{not json", Edition::China).is_err());
        let mut with_bom = BOM.to_vec();
        with_bom.extend_from_slice(&personal("user-2"));
        assert_eq!(identify(&with_bom, Edition::China).unwrap().key, "user-2");
    }

    #[test]
    fn domain_falls_back_to_edition_default() {
        let value: Value = json!({ "auth": {} });
        assert_eq!(domain_of(&value, Edition::China), "www.workbuddy.cn");
        assert_eq!(
            domain_of(&value, Edition::International),
            "www.workbuddy.ai"
        );
        let value: Value = json!({ "auth": { "domain": "WWW.WorkBuddy.AI" } });
        assert_eq!(
            domain_of(&value, Edition::International),
            "www.workbuddy.ai"
        );
    }

    #[test]
    fn key_and_uid_validation_rejects_unsafe_names() {
        assert!(valid_uid("abc-123_XYZ"));
        assert!(!valid_uid(""));
        assert!(!valid_uid("a/b"));
        assert!(!valid_uid("a\\b"));
        assert!(!valid_uid(&"a".repeat(101)));
        let digest_key = format!("identity-{}", "0".repeat(64));
        assert!(valid_key(&digest_key));
        assert!(!valid_key("identity-xyz"));
        assert!(!valid_key("not a key"));
    }
}
