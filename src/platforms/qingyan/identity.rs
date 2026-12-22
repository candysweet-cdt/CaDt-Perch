//! 智谱清言 JWT 登录信息的离线解析：只读 payload 里的账号标识、昵称、访客与过期时间，
//! 不验证签名、不输出令牌原文。JWT 字段口径来自社区资料，未对真实账号二次核验。

use crate::core::{crypto, platform::PlatformError};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LABEL_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum IdentityError {
    /// 不是可解析的 JWT 或 payload 不是对象。
    Malformed,
    /// payload 里没有可用的账号标识。
    MissingUid,
    /// 访客登录不作为可保存账号。
    Guest,
    /// 令牌已过期。
    Expired,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Claims {
    pub uid: Option<String>,
    pub nickname: String,
    pub detail: String,
    pub guest: bool,
    pub exp: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    /// 账号库中的稳定键（由 uid 派生，不使用会变的令牌）。
    pub key: String,
    pub uid: String,
    pub nickname: String,
    pub detail: String,
    pub exp: Option<u64>,
}

/// 手写脱敏 `Debug`：断言失败时不打印账号标识、昵称或联系方式。
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn masked(value: &str) -> String {
            if value.is_empty() {
                String::new()
            } else {
                format!("<{} chars>", value.chars().count())
            }
        }
        f.debug_struct("Identity")
            .field("key", &masked(&self.key))
            .field("uid", &masked(&self.uid))
            .field("nickname", &masked(&self.nickname))
            .field("detail", &masked(&self.detail))
            .field("exp", &self.exp)
            .finish()
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()
                && trimmed.chars().count() <= 256
                && !trimmed.chars().any(char::is_control))
            .then(|| trimmed.to_owned())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn object_field<'a>(object: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| object.get(*key))
}

fn lookup(claims: &Value, keys: &[&str]) -> Option<String> {
    if let Some(found) = object_field(claims, keys)
        && let Some(text) = scalar_text(found)
    {
        return Some(text);
    }
    claims
        .get("user")
        .and_then(|user| user.is_object().then_some(user))
        .and_then(|user| object_field(user, keys))
        .and_then(scalar_text)
}

fn parse_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_i64().is_some_and(|n| n != 0),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        _ => false,
    }
}

fn parse_exp(value: &Value) -> Option<u64> {
    let raw = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    // 兼容毫秒时间戳；正常 JWT `exp` 为秒。
    Some(if raw > 1_000_000_000_000 {
        raw / 1000
    } else {
        raw
    })
}

/// 解码 JWT payload 为声明集合（不检查是否过期或访客）。
pub(super) fn decode_claims(token: &str) -> Result<Claims, IdentityError> {
    let token = token.trim();
    if token.is_empty() || token.bytes().any(|b| !b.is_ascii_graphic()) {
        return Err(IdentityError::Malformed);
    }
    let payload = token
        .split('.')
        .nth(1)
        .filter(|part| !part.is_empty())
        .ok_or(IdentityError::Malformed)?;
    let bytes = crypto::base64url_decode(payload)
        .or_else(|| crypto::base64_decode(payload))
        .ok_or(IdentityError::Malformed)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| IdentityError::Malformed)?;
    if !value.is_object() {
        return Err(IdentityError::Malformed);
    }
    let guest = object_field(&value, &["is_guest", "isGuest", "guest"]).is_some_and(parse_bool);
    let uid = lookup(&value, &["uid", "sub", "user_id", "userId", "id"])
        .map(|uid| uid.trim().to_owned())
        .filter(|uid| !uid.is_empty() && uid.len() <= 128 && !uid.chars().any(char::is_control));
    let nickname = lookup(
        &value,
        &[
            "nickname",
            "name",
            "user_name",
            "username",
            "preferred_username",
            "display_name",
        ],
    )
    .map(|name| name.chars().take(MAX_LABEL_CHARS).collect())
    .unwrap_or_default();
    let detail = lookup(&value, &["email", "phone", "phone_number", "mobile"])
        .map(|detail| detail.chars().take(128).collect())
        .unwrap_or_default();
    let exp = object_field(&value, &["exp", "expires_at", "expire"]).and_then(parse_exp);
    Ok(Claims {
        uid,
        nickname,
        detail,
        guest,
        exp,
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 稳定账号键：常规 uid 原样使用，其余字符用 SHA-256 派生，避免路径与注入问题。
pub(super) fn key_for(uid: &str) -> Result<String, PlatformError> {
    let ordinary = !uid.is_empty()
        && uid.len() <= 128
        && uid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if ordinary {
        return Ok(uid.to_owned());
    }
    let digest = crypto::sha256(uid.as_bytes())
        .map_err(|_| PlatformError::Message("无法生成智谱清言账号标识。".into()))?;
    Ok(format!("identity-{}", crypto::hex_lower(&digest)))
}

/// 判断令牌是否可用于当前账号（访客、缺 uid、已过期都不算已登录）。
pub(super) fn identify(token: &str, now: u64) -> Result<Identity, IdentityError> {
    let claims = decode_claims(token)?;
    if claims.guest {
        return Err(IdentityError::Guest);
    }
    let uid = claims.uid.ok_or(IdentityError::MissingUid)?;
    if claims.exp.is_some_and(|exp| exp <= now) {
        return Err(IdentityError::Expired);
    }
    let key = key_for(&uid).map_err(|_| IdentityError::Malformed)?;
    Ok(Identity {
        key,
        uid,
        nickname: claims.nickname,
        detail: claims.detail,
        exp: claims.exp,
    })
}

pub(super) fn current_unix_secs() -> u64 {
    now_secs()
}
