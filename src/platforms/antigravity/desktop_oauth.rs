//! Antigravity 的 Google OAuth（手动粘贴回调地址或授权码）、令牌刷新与 client secret 定位。
//! client_secret 只在已安装的 Antigravity 原生二进制中扫描，不随程序分发，也不写入日志或错误。

use super::{
    PlatformError,
    desktop_credentials::{self, WindowsVault},
    desktop_store::{self, AccountStore},
};
use crate::core::{
    clock,
    crypto::{self, base64url_encode},
    http::{self, form_encode},
    model::Account,
    platform::OAuthPrompt,
    secret,
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    net::TcpListener,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(crate) const CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const SCOPES: &str =
    "openid cloud-platform userinfo.email userinfo.profile cclog experimentsandconfigs aicode";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const TIMEOUT: Duration = Duration::from_secs(20);
const SCAN_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct PendingOAuth {
    verifier: String,
    state: String,
    redirect: String,
    secrets: Vec<String>,
}

fn random_hex(bytes: usize) -> Result<String, PlatformError> {
    secret::random_hex(bytes).map_err(PlatformError::from)
}

/// 扫描已安装 Antigravity 的原生 language_server 以定位 `GOCSPX-` 客户端密钥。
fn find_client_secrets() -> Vec<String> {
    let mut bases: Vec<PathBuf> = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(value) = std::env::var_os(var) {
            let base = PathBuf::from(value);
            bases.push(base.join("Programs").join("Antigravity"));
            bases.push(base.join("Antigravity"));
        }
    }
    let mut dirs = Vec::new();
    for base in bases {
        for sub in ["resources/bin", "Resources/bin", "resources", "Resources"] {
            let dir = base.join(sub);
            if dir.is_dir() && !dirs.iter().any(|d: &PathBuf| d == &dir) {
                dirs.push(dir);
            }
        }
    }
    let mut found: Vec<String> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("language_server") || name.ends_with(".pdb") {
                continue;
            }
            if let Some(candidates) = scan_file(&entry.path()) {
                for candidate in candidates {
                    if !found.contains(&candidate) {
                        found.push(candidate);
                    }
                    if found.len() >= 6 {
                        return found;
                    }
                }
            }
        }
    }
    found
}

fn scan_file(path: &Path) -> Option<Vec<String>> {
    let mut file = File::open(path).ok()?;
    let mut carry: Vec<u8> = Vec::new();
    let mut block = vec![0u8; 4 * 1024 * 1024];
    let mut total: u64 = 0;
    let mut out: Vec<String> = Vec::new();
    const PREFIX: &[u8] = b"GOCSPX-";
    loop {
        let read = file.read(&mut block).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        let mut data = carry.clone();
        data.extend_from_slice(&block[..read]);
        let mut index = 0;
        while index + PREFIX.len() <= data.len() {
            if &data[index..index + 7] == PREFIX {
                let end = (index + 7 + 28).min(data.len());
                let tail = &data[index + 7..end];
                let valid_len = tail
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .count();
                if valid_len == 28 {
                    let candidate =
                        String::from_utf8_lossy(&data[index..index + 7 + 28]).into_owned();
                    if !out.contains(&candidate) {
                        out.push(candidate);
                    }
                }
                index += 7;
            } else {
                index += 1;
            }
        }
        // 保留尾部，避免密钥跨块被截断。
        let keep = data.len().saturating_sub(64);
        carry = data[keep..].to_vec();
        if total >= SCAN_LIMIT {
            break;
        }
    }
    Some(out)
}

fn extract_code_state(input: &str) -> (Option<String>, Option<String>) {
    let trimmed = input.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return (
            http::query_param(trimmed, "code"),
            http::query_param(trimmed, "state"),
        );
    }
    if let Some((code, state)) = trimmed.split_once('#') {
        let code = code.trim();
        return (
            (!code.is_empty()).then(|| code.to_owned()),
            (!state.trim().is_empty()).then(|| state.trim().to_owned()),
        );
    }
    ((!trimmed.is_empty()).then(|| trimmed.to_owned()), None)
}

pub(crate) fn start() -> Result<(OAuthPrompt, PendingOAuth), PlatformError> {
    let secrets = find_client_secrets();
    if secrets.is_empty() {
        return Err(PlatformError::Message(
            "未找到 Antigravity 安装的授权配置，未开始 Google 授权；可先「导入当前账号」或导入凭据 JSON。"
                .into(),
        ));
    }
    let verifier = format!("{}{}", random_hex(16)?, random_hex(16)?);
    let state = random_hex(16)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|_| PlatformError::Message("无法准备本地回调端口，请稍后重试。".into()))?;
    let port = listener
        .local_addr()
        .map_err(|_| PlatformError::Message("无法准备本地回调端口，请稍后重试。".into()))?
        .port();
    drop(listener);
    let redirect = format!("http://localhost:{port}/auth/callback");
    let challenge =
        base64url_encode(&crypto::sha256(verifier.as_bytes()).map_err(|_| PlatformError::System)?);
    let url = format!(
        "{AUTH_URL}?client_id={CLIENT_ID}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt={}&state={state}&code_challenge={challenge}&code_challenge_method=S256",
        http::percent_encode(&redirect),
        http::percent_encode(SCOPES),
        http::percent_encode("consent select_account"),
    );
    Ok((
        OAuthPrompt { url },
        PendingOAuth {
            verifier,
            state,
            redirect,
            secrets,
        },
    ))
}

fn post_token(pairs: &[(&str, &str)]) -> Result<http::Response, PlatformError> {
    let body = form_encode(pairs);
    http::request(
        "POST",
        TOKEN_URL,
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ],
        Some(body.as_bytes()),
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("连接 Google 授权服务失败，请检查网络后重试。".into()))
}

fn update_token(credentials: &mut Value, response: &Value) -> Result<(), PlatformError> {
    let Some(access) = response
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    else {
        return Err(PlatformError::Message(
            "Google 令牌响应缺少 access_token。".into(),
        ));
    };
    let previous_refresh = response
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            credentials
                .pointer("/token/refresh_token")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let expires_in = response
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    let expiry = clock::format_rfc3339_utc(SystemTime::now() + Duration::from_secs(expires_in))
        .ok_or(PlatformError::System)?;
    let token_type = response
        .get("token_type")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or("Bearer");
    credentials["token"] = json!({
        "access_token": access,
        "refresh_token": previous_refresh,
        "token_type": token_type,
        "expiry": expiry,
    });
    Ok(())
}

pub(crate) fn ensure_email(mut credentials: Value) -> Result<Value, PlatformError> {
    if !desktop_store::email_of(&credentials).is_empty() {
        return Ok(credentials);
    }
    let access = desktop_store::access_token(&credentials).to_owned();
    if access.is_empty() {
        return Err(PlatformError::Message(
            "Antigravity 凭据缺少 access_token。".into(),
        ));
    }
    let header = format!("Bearer {access}");
    let response = http::request(
        "GET",
        USERINFO_URL,
        &[("Authorization", &header), ("Accept", "application/json")],
        None,
        TIMEOUT,
    )
    .map_err(|_| PlatformError::Message("无法读取 Google 账号信息，请检查网络后重试。".into()))?;
    if !(200..300).contains(&response.status) {
        return Err(PlatformError::Message(
            "无法读取 Google 账号邮箱；请重新授权或导入包含 id_token_email 的凭据。".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| PlatformError::Message("Google 账号信息响应异常。".into()))?;
    let email = value
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if email.is_empty() {
        return Err(PlatformError::Message(
            "Google 账号信息没有邮箱，无法保存账号。".into(),
        ));
    }
    desktop_store::set_email(&mut credentials, &email);
    Ok(credentials)
}

pub(crate) fn complete(
    store: &AccountStore,
    pending: PendingOAuth,
    input: &str,
) -> Result<Account, PlatformError> {
    let (code, state) = extract_code_state(input);
    if let Some(state) = state
        && state != pending.state
    {
        return Err(PlatformError::Message(
            "授权状态不匹配：这个回调地址来自更早一次的授权页。请用当前弹窗里的链接重新登录后再粘贴。"
                .into(),
        ));
    }
    let code = code.ok_or_else(|| PlatformError::Message("没有找到授权码。".into()))?;
    let mut response = None;
    for secret_value in &pending.secrets {
        let pairs = [
            ("client_id", CLIENT_ID),
            ("client_secret", secret_value.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", pending.redirect.as_str()),
            ("code_verifier", pending.verifier.as_str()),
        ];
        let reply = post_token(&pairs)?;
        if (200..300).contains(&reply.status) {
            response = Some(reply);
            break;
        }
        if reply.status == 401 {
            // 当前候选密钥不匹配，尝试已安装目录中的下一个候选。
            continue;
        }
        return Err(PlatformError::Message(
            "Google 授权未通过，请重新开始添加账号。".into(),
        ));
    }
    let Some(reply) = response else {
        return Err(PlatformError::Message(
            "Google 授权未通过，请重新开始添加账号。".into(),
        ));
    };
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| PlatformError::Message("Google 授权响应异常，请重新授权。".into()))?;
    let refresh = value
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            PlatformError::Message("Google 授权未返回刷新令牌；请重新授权并允许离线访问。".into())
        })?;
    let _ = refresh;
    let mut credentials = json!({
        "token": {},
        "auth_method": "consumer",
    });
    update_token(&mut credentials, &value)?;
    let credentials = ensure_email(credentials)?;
    let email = desktop_store::email_of(&credentials);
    store.upsert_credentials(&credentials, Some(&email), None)
}

/// 用 refresh_token 换新令牌；依次尝试本机扫描到的候选 client secret（401 时换下一个）。
pub(crate) fn renew(
    store: &AccountStore,
    id: &str,
    current: &Value,
) -> Result<Value, PlatformError> {
    let refresh = desktop_store::refresh_token(current);
    if refresh.is_empty() {
        return Err(PlatformError::Message(
            "登录缺少刷新令牌，请重新授权或导入最新登录。".into(),
        ));
    }
    let secrets = find_client_secrets();
    if secrets.is_empty() {
        return Err(PlatformError::Message(
            "未找到 Antigravity 安装的授权配置，无法刷新登录；请重新登录。".into(),
        ));
    }
    let mut updated = None;
    for secret_value in &secrets {
        let pairs = [
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("client_secret", secret_value.as_str()),
            ("refresh_token", refresh),
        ];
        let reply = post_token(&pairs)?;
        if (200..300).contains(&reply.status) {
            let value: Value = serde_json::from_slice(&reply.body)
                .map_err(|_| PlatformError::Message("刷新响应异常，请重新登录。".into()))?;
            let mut next = current.clone();
            update_token(&mut next, &value)?;
            updated = Some(next);
            break;
        }
        if reply.status == 401 {
            continue;
        }
        return Err(PlatformError::Message(
            "登录已过期，请重新授权或导入最新登录。".into(),
        ));
    }
    let Some(updated) = updated else {
        return Err(PlatformError::Message(
            "登录已过期，请重新授权或导入最新登录。".into(),
        ));
    };
    store.update_credentials(id, &updated)?;
    if store.is_current(id) {
        let _ = desktop_credentials::write_live(store.home(), &WindowsVault, &updated);
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_callback_and_raw_codes() {
        let (code, state) =
            extract_code_state("http://localhost:45917/auth/callback?code=abc%2Fdef&state=st1");
        assert_eq!(code.as_deref(), Some("abc/def"));
        assert_eq!(state.as_deref(), Some("st1"));
        let (code, state) = extract_code_state("code1#st2");
        assert_eq!(code.as_deref(), Some("code1"));
        assert_eq!(state.as_deref(), Some("st2"));
    }

    #[test]
    fn scan_file_finds_client_secret_pattern_across_chunk_boundaries() {
        let path = std::env::temp_dir().join(format!(
            "cadt-agy-scan-{}.bin",
            secret::random_hex(6).unwrap()
        ));
        let payload = format!("junk{}tail", "GOCSPX-abcdefghijklmnopqrstuvwxyz01");
        std::fs::write(&path, payload.as_bytes()).unwrap();
        let found = scan_file(&path).unwrap();
        assert_eq!(
            found,
            vec!["GOCSPX-abcdefghijklmnopqrstuvwxyz01".to_string()]
        );
        let _ = std::fs::remove_file(&path);
    }
}
