//! Codex `auth.json` 的归一化与身份解析。只处理字段结构，不发网络、不写文件。
//! 兼容 tokens 嵌套结构与扁平 access_token 结构；身份来自 JWT payload，不依赖显示名。

use super::PlatformError;
use crate::core::crypto::{base64url_decode, hex_lower};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Identity {
    pub email: String,
    pub account_id: String,
    pub plan_type: String,
    pub user_id: String,
    /// access_token 的 `exp`（Unix 秒）；拿不到时为 None。
    pub exp: Option<u64>,
}

fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// 从扁平或 tokens 结构里取出标准 tokens 对象。
fn tokens(raw: &Value) -> Option<Value> {
    let source = raw.get("tokens").filter(|t| t.is_object()).unwrap_or(raw);
    let access = field(
        source,
        &["access_token", "accessToken", "token", "accessTokenJwt"],
    )?;
    let id = field(source, &["id_token", "idToken"]).unwrap_or_default();
    let refresh = field(source, &["refresh_token", "refreshToken"]).unwrap_or_default();
    let account = field(source, &["account_id", "accountId"]).unwrap_or_default();
    let mut out = json!({
        "access_token": access,
        "id_token": id,
        "refresh_token": refresh,
        "account_id": account,
    });
    if let Some(session) = source.get("session_token").filter(|v| v.is_string()) {
        out["session_token"] = session.clone();
    }
    Some(out)
}

/// 归一化为标准 auth.json：`{auth_mode:"chatgpt", tokens:{...}}`。
pub(crate) fn normalize(raw: &Value) -> Result<Value, PlatformError> {
    if !raw.is_object() {
        return Err(PlatformError::Message(
            "不是有效的 Codex 登录 JSON。".into(),
        ));
    }
    let tokens = tokens(raw)
        .ok_or_else(|| PlatformError::Message("登录文件缺少访问令牌，未导入。".into()))?;
    let mut auth = json!({
        "OPENAI_API_KEY": Value::Null,
        "auth_mode": "chatgpt",
        "tokens": tokens,
    });
    if let Some(refreshed) = raw.get("last_refresh").filter(|v| v.is_string()) {
        auth["last_refresh"] = refreshed.clone();
    }
    Ok(auth)
}

fn claims(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64url_decode(payload)?;
    serde_json::from_slice(&bytes).ok()
}

fn auth_claim(claims: &Value) -> Option<&Value> {
    claims
        .get("https://api.openai.com/auth")
        .filter(|v| v.is_object())
}

/// 从 auth.json 解析身份、套餐与令牌到期时间。
pub(crate) fn identity(auth: &Value) -> Identity {
    let tokens = auth.get("tokens").unwrap_or(auth);
    let access = field(tokens, &["access_token"]).unwrap_or_default();
    let id = field(tokens, &["id_token"]).unwrap_or_default();
    let id_claims = if id.is_empty() { None } else { claims(id) };
    let access_claims = if access.is_empty() {
        None
    } else {
        claims(access)
    };
    let primary = id_claims.as_ref().or(access_claims.as_ref());
    let claim_auth = id_claims
        .as_ref()
        .and_then(auth_claim)
        .or_else(|| access_claims.as_ref().and_then(auth_claim));
    let pick = |name: &str| -> String {
        [primary, claim_auth]
            .into_iter()
            .flatten()
            .find_map(|v| v.get(name).and_then(Value::as_str))
            .map(str::trim)
            .unwrap_or_default()
            .to_owned()
    };
    let email = pick("email");
    let account_id = {
        let stored = field(tokens, &["account_id"]).unwrap_or_default();
        if stored.is_empty() {
            pick("chatgpt_account_id")
        } else {
            stored.to_owned()
        }
    };
    let plan_type = pick("chatgpt_plan_type");
    let user_id = {
        let user = pick("chatgpt_user_id");
        if user.is_empty() {
            pick("user_id")
        } else {
            user
        }
    };
    let exp = access_claims
        .as_ref()
        .and_then(|c| c.get("exp"))
        .and_then(Value::as_u64);
    Identity {
        email,
        account_id,
        plan_type,
        user_id,
        exp,
    }
}

/// 桌面端按账号身份哈希保存每账号的 renderer 状态（项目/会话归属）：
/// 取 id_token/access_token 里的用户与账号标识（含 tokens.account_id），两组各须唯一，
/// 结果 = sha256(JSON.stringify([user_id, account_id])) 的小写十六进制。
/// 只解析已选定的凭据声明，不做签名校验。
pub(crate) fn renderer_owner(auth: &Value) -> Option<String> {
    let tokens = auth.get("tokens").filter(|v| v.is_object())?;
    let mut users = BTreeSet::new();
    let mut accounts = BTreeSet::new();
    if let Some(stored) = field(tokens, &["account_id", "accountId"]) {
        accounts.insert(stored.to_owned());
    }
    for key in ["id_token", "access_token"] {
        let Some(value) = tokens.get(key).filter(|value| !value.is_null()) else {
            continue;
        };
        let jwt = value.as_str()?;
        let mut parts = jwt.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if [header, payload, signature]
            .iter()
            .any(|part| part.is_empty())
        {
            return None;
        }
        let claims = claims(jwt)?;
        if let Some(claim) = auth_claim(&claims) {
            for name in ["chatgpt_user_id", "user_id"] {
                if let Some(id) = claim
                    .get(name)
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                {
                    users.insert(id.to_owned());
                }
            }
            if let Some(id) = claim
                .get("chatgpt_account_id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
            {
                accounts.insert(id.to_owned());
            }
        }
    }
    if users.len() != 1 || accounts.len() != 1 {
        return None;
    }
    let user = users.into_iter().next()?;
    let account = accounts.into_iter().next()?;
    let tuple = serde_json::to_vec(&[user, account]).ok()?;
    let digest = crate::core::crypto::sha256(&tuple).ok()?;
    Some(hex_lower(&digest))
}

pub(crate) fn refresh_token(auth: &Value) -> &str {
    auth.get("tokens")
        .and_then(|t| t.get("refresh_token"))
        .or_else(|| auth.get("refresh_token"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn access_token(auth: &Value) -> &str {
    auth.get("tokens")
        .and_then(|t| t.get("access_token"))
        .or_else(|| auth.get("access_token"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn account_id(auth: &Value) -> &str {
    auth.get("tokens")
        .and_then(|t| t.get("account_id"))
        .or_else(|| auth.get("account_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// 把刷新响应中的新令牌合并回标准 auth.json；保留原结构。
pub(crate) fn apply_refresh(auth: &mut Value, response: &Value) -> Result<(), PlatformError> {
    let access = response
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PlatformError::Message("刷新登录态失败，请重新登录该账号。".into()))?;
    {
        let tokens = auth
            .get_mut("tokens")
            .filter(|t| t.is_object())
            .ok_or_else(|| PlatformError::Message("登录文件结构不支持刷新。".into()))?;
        tokens["access_token"] = json!(access);
        if let Some(id) = response.get("id_token").and_then(Value::as_str)
            && !id.is_empty()
        {
            tokens["id_token"] = json!(id);
        }
        if let Some(refresh) = response.get("refresh_token").and_then(Value::as_str)
            && !refresh.is_empty()
        {
            tokens["refresh_token"] = json!(refresh);
        }
    }
    let id = identity(auth);
    if !id.account_id.is_empty()
        && let Some(tokens) = auth.get_mut("tokens").filter(|t| t.is_object())
    {
        tokens["account_id"] = json!(id.account_id);
    }
    auth["last_refresh"] = json!(crate::core::clock::unix_secs(std::time::SystemTime::now()));
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture_jwt(claims: &Value) -> String {
    let payload = crate::core::crypto::base64url_encode(claims.to_string().as_bytes());
    format!("e30.{payload}.sig")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_nested_and_flat_forms_and_reads_claims() {
        let claims = json!({
            "email": "fixture@example.com",
            "exp": 4_000_000_000u64,
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct-fixture",
                "chatgpt_plan_type": "plus",
                "chatgpt_user_id": "user-fixture"
            }
        });
        let jwt = fixture_jwt(&claims);
        let raw = json!({"tokens": {"access_token": jwt, "id_token": jwt, "refresh_token": "r", "account_id": "acct-fixture"}});
        let auth = normalize(&raw).unwrap();
        assert_eq!(auth["auth_mode"], "chatgpt");
        let id = identity(&auth);
        assert_eq!(id.email, "fixture@example.com");
        assert_eq!(id.account_id, "acct-fixture");
        assert_eq!(id.plan_type, "plus");
        assert_eq!(id.exp, Some(4_000_000_000));
        let flat = json!({"accessToken": jwt, "refreshToken": "r2"});
        let normalized = normalize(&flat).unwrap();
        assert_eq!(normalized["tokens"]["refresh_token"], "r2");
        assert!(normalize(&json!({"hello": 1})).is_err());
    }

    #[test]
    fn renderer_owner_hashes_identity_tuple_and_rejects_contradictions() {
        let claims = json!({
            "email": "fixture@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct-fixture",
                "chatgpt_user_id": "user-fixture"
            }
        });
        let jwt = fixture_jwt(&claims);
        let auth = normalize(&json!({"tokens": {
            "access_token": jwt, "id_token": jwt, "refresh_token": "r", "account_id": "acct-fixture"
        }}))
        .unwrap();
        let expected = {
            let bytes = serde_json::to_vec(&["user-fixture", "acct-fixture"]).unwrap();
            hex_lower(&crate::core::crypto::sha256(&bytes).unwrap())
        };
        assert_eq!(renderer_owner(&auth).as_deref(), Some(expected.as_str()));
        assert_eq!(expected.len(), 64);

        // 缺少账号声明、令牌结构异常或两组标识冲突时不猜 owner，由调用方降级。
        let no_claim = fixture_jwt(&json!({"email": "fixture@example.com"}));
        let missing = normalize(&json!({"tokens": {"access_token": no_claim}})).unwrap();
        assert!(renderer_owner(&missing).is_none());
        let other = fixture_jwt(&json!({
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct-other", "chatgpt_user_id": "user-fixture"
            }
        }));
        let conflict = normalize(&json!({"tokens": {
            "access_token": jwt, "id_token": other, "refresh_token": "r", "account_id": "acct-fixture"
        }}))
        .unwrap();
        assert!(renderer_owner(&conflict).is_none());
        let malformed =
            normalize(&json!({"tokens": {"access_token": "a.b", "refresh_token": "r"}})).unwrap();
        assert!(renderer_owner(&malformed).is_none());
    }

    #[test]
    fn refresh_merges_tokens_and_preserves_rotation() {
        let mut auth = normalize(&json!({"tokens": {"access_token": "old", "id_token": "", "refresh_token": "r1", "account_id": "a"}})).unwrap();
        apply_refresh(
            &mut auth,
            &json!({"access_token": "new", "refresh_token": "r2"}),
        )
        .unwrap();
        assert_eq!(auth["tokens"]["access_token"], "new");
        assert_eq!(auth["tokens"]["refresh_token"], "r2");
        assert!(apply_refresh(&mut auth, &json!({})).is_err());
    }
}
