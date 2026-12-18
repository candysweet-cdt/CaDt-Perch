//! MiniMax Code 桌面登录文件（`~/.minimax/auth/prod/<cn|en>/mcode-public`）的读取、校验与生成。
//! 登录文件里的令牌只在本模块与调用方之间流转，不进入日志、错误文本或界面状态。

use super::{Edition, PlatformError, paths::local_file};
use crate::core::{crypto, secret};
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) const CLIENT_ID: &str = "mcode-public";
pub(super) const SCOPE: &str = "agent.default";
pub(super) const AUDIENCE: &str = "agent-backend";
/// 账户网关请求签名的客户端公开常量；只用于官方接口的请求头，不作为安全凭据。
pub(super) const SIGN_SALT: &str = "I*7Cf%WZ#S&%1RlZJ&C2";
pub(super) const USER_AGENT: &str = "MiniMaxCode";
/// 签到与积分按北京时间划分自然日，不跟随本机时区。
pub(super) const AUTH_MAX: u64 = 64 * 1024;
pub(super) const STATE_MAX: u64 = 16 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(12);

pub(super) fn region(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "cn",
        Edition::International => "en",
    }
}

pub(super) fn account_origin(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "https://account.minimax.cn",
        Edition::International => "https://account.minimax.io",
    }
}

pub(super) fn agent_origin(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "https://agent.minimax.cn",
        Edition::International => "https://agent.minimax.io",
    }
}

/// 套餐窗口额度所在的官网控制台接口（只读，认 OAuth 访问令牌）。
pub(super) fn quota_origin(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "https://www.minimaxi.com",
        Edition::International => "https://www.minimax.io",
    }
}

pub(super) fn incomplete() -> PlatformError {
    PlatformError::Message(
        "桌面版登录文件不完整或格式未确认，未读取或写入。请先在官方客户端重新登录。".into(),
    )
}

pub(super) fn live_dir(home: &Path, edition: Edition) -> PathBuf {
    home.join(".minimax")
        .join("auth")
        .join("prod")
        .join(region(edition))
        .join(CLIENT_ID)
}

/// 登录记录的键：`<service>\0base64url(sha256("<authHome>\0mcode-public"))`。
pub(super) fn record_key(home: &Path, edition: Edition) -> Result<String, PlatformError> {
    let auth_home = home.join(".minimax").join("auth");
    let input = format!("{}\0{CLIENT_ID}", auth_home.to_string_lossy());
    let digest = crypto::sha256(input.as_bytes()).map_err(|_| PlatformError::System)?;
    let account = crypto::base64url_encode(&digest);
    Ok(format!(
        "com.minimax.mcode.oauth.prod.{}\0{account}",
        region(edition)
    ))
}

/// 当前桌面登录文件的解析结果；不含 Debug，避免误打印令牌。
pub(super) struct Live {
    pub dir: PathBuf,
    pub auth: Value,
    pub state: Value,
    pub auth_bytes: Vec<u8>,
    pub state_bytes: Vec<u8>,
    pub key: String,
    pub login_epoch: String,
    pub access: String,
    pub refresh: String,
    pub expires_at_ms: u64,
    pub generation: u64,
}

pub(super) struct Grant {
    pub access: String,
    pub refresh: String,
    pub expires_in: u64,
}

impl Grant {
    pub fn expires_at_ms(&self) -> u64 {
        now_ms().saturating_add(self.expires_in.saturating_mul(1000))
    }
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn read_optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, PlatformError> {
    if !local_file(path)? {
        return Ok(None);
    }
    super::paths::read_small(path, limit)
        .map(Some)
        .map_err(|_| incomplete())
}

fn string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn number_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn pick_record<'a>(records: &'a Map<String, Value>, expected: &str) -> Option<(String, &'a Value)> {
    if let Some(record) = records.get(expected).filter(|value| value.is_object()) {
        return Some((expected.to_owned(), record));
    }
    let prefix = expected.split('\0').next().unwrap_or_default();
    records
        .iter()
        .filter(|(key, value)| {
            key.starts_with(prefix)
                && key.as_bytes().get(prefix.len()) == Some(&0)
                && value.is_object()
                && string_field(value, "accessToken").is_some()
        })
        .max_by_key(|(_, value)| number_field(value, "generation").unwrap_or(0))
        .map(|(key, value)| (key.clone(), value))
}

fn parse_live(
    home: &Path,
    edition: Edition,
    auth_bytes: Vec<u8>,
    state_bytes: Vec<u8>,
) -> Result<Option<Live>, PlatformError> {
    let auth: Value = serde_json::from_slice(&auth_bytes).map_err(|_| incomplete())?;
    let state: Value = serde_json::from_slice(&state_bytes).map_err(|_| incomplete())?;
    let records = auth
        .get("records")
        .and_then(Value::as_object)
        .ok_or_else(incomplete)?;
    let expected = record_key(home, edition)?;
    let Some((key, record)) = pick_record(records, &expected) else {
        // 没有任何带访问令牌的记录表示尚未登录，不是损坏。
        return Ok(None);
    };
    let access = string_field(record, "accessToken").ok_or_else(incomplete)?;
    let refresh = string_field(record, "refreshToken").unwrap_or_default();
    let login_epoch = string_field(record, "loginEpoch").ok_or_else(incomplete)?;
    let generation = number_field(record, "generation").ok_or_else(incomplete)?;
    let expires_at_ms = number_field(record, "expiresAtMs").ok_or_else(incomplete)?;
    let (access, refresh, login_epoch) = (
        access.to_owned(),
        refresh.to_owned(),
        login_epoch.to_owned(),
    );
    if let Some(status) = state.get("status").and_then(Value::as_str)
        && status != "authenticated"
    {
        return Err(incomplete());
    }
    if number_field(&state, "generation") != Some(generation)
        || number_field(&state, "expiresAtMs") != Some(expires_at_ms)
    {
        return Err(incomplete());
    }
    Ok(Some(Live {
        dir: live_dir(home, edition),
        auth,
        state,
        auth_bytes,
        state_bytes,
        key,
        login_epoch,
        access,
        refresh,
        expires_at_ms,
        generation,
    }))
}

/// 只读读取当前桌面登录；未登录返回 None，文件不完整则报错（不猜）。
pub(super) fn read_live(home: &Path, edition: Edition) -> Result<Option<Live>, PlatformError> {
    let dir = live_dir(home, edition);
    let Some(auth_bytes) = read_optional(&dir.join("auth.json"), AUTH_MAX)? else {
        return Ok(None);
    };
    let state_bytes =
        read_optional(&dir.join("auth-state.json"), STATE_MAX)?.ok_or_else(incomplete)?;
    parse_live(home, edition, auth_bytes, state_bytes)
}

/// 与 `read_live` 同口径，但用于快照里的两个文件（快照按原样保存字节）。
pub(super) fn parse_snapshot_files(
    home: &Path,
    edition: Edition,
    auth_bytes: Vec<u8>,
    state_bytes: Vec<u8>,
) -> Result<Option<Live>, PlatformError> {
    parse_live(home, edition, auth_bytes, state_bytes)
}

pub(super) fn write_live(live: &Live) -> Result<(), PlatformError> {
    write_files(&live.dir, &live.auth_bytes, &live.state_bytes)
}

pub(super) fn write_files(
    dir: &Path,
    auth_bytes: &[u8],
    state_bytes: &[u8],
) -> Result<(), PlatformError> {
    if !super::paths::local_entry(dir, true)? {
        fs::create_dir_all(dir).map_err(|_| PlatformError::System)?;
    }
    if !super::paths::local_entry(dir, true)? {
        return Err(PlatformError::Message(
            "登录目录不是本机普通目录，已停止写入。".into(),
        ));
    }
    for (name, bytes, limit) in [
        ("auth.json", auth_bytes, AUTH_MAX),
        ("auth-state.json", state_bytes, STATE_MAX),
    ] {
        if bytes.len() as u64 > limit {
            return Err(PlatformError::Message("登录状态文件过大，未写入。".into()));
        }
        let path = dir.join(name);
        let _ = local_file(&path)?;
        secret::write_with_backup(&path, bytes, 1)?;
    }
    Ok(())
}

/// 把刷新得到的新令牌写入记录并同步 `auth-state.json` 的代次与到期时间；其余字段原样保留。
pub(super) fn apply_grant(
    auth: &mut Value,
    state: &mut Value,
    key: &str,
    grant: &Grant,
) -> Result<(u64, u64), PlatformError> {
    let expires_at_ms = grant.expires_at_ms();
    let record = auth
        .get_mut("records")
        .and_then(Value::as_object_mut)
        .and_then(|records| records.get_mut(key))
        .and_then(Value::as_object_mut)
        .ok_or_else(incomplete)?;
    let generation = number_field(&Value::Object(record.clone()), "generation").unwrap_or(0) + 1;
    record.insert("accessToken".into(), Value::String(grant.access.clone()));
    if !grant.refresh.is_empty() {
        record.insert("refreshToken".into(), Value::String(grant.refresh.clone()));
    }
    record.insert("expiresAtMs".into(), json!(expires_at_ms));
    record.insert("generation".into(), json!(generation));
    let state = state.as_object_mut().ok_or_else(incomplete)?;
    state.insert("generation".into(), json!(generation));
    state.insert("expiresAtMs".into(), json!(expires_at_ms));
    Ok((generation, expires_at_ms))
}

/// 刷新后同步更新内存中的 Live（含重新序列化的字节）。
pub(super) fn refresh_live(live: &mut Live, grant: &Grant) -> Result<(), PlatformError> {
    let key = live.key.clone();
    let (generation, expires_at_ms) = apply_grant(&mut live.auth, &mut live.state, &key, grant)?;
    live.access = grant.access.clone();
    if !grant.refresh.is_empty() {
        live.refresh = grant.refresh.clone();
    }
    live.generation = generation;
    live.expires_at_ms = expires_at_ms;
    live.auth_bytes = serde_json::to_vec_pretty(&live.auth).map_err(|_| PlatformError::System)?;
    live.state_bytes = serde_json::to_vec_pretty(&live.state).map_err(|_| PlatformError::System)?;
    Ok(())
}

/// 由一次全新的 OAuth 登录构造 auth.json 与 auth-state.json（设备码添加账号用）。
pub(super) fn build_device_files(
    home: &Path,
    edition: Edition,
    grant: &Grant,
    login_epoch: &str,
) -> Result<(Vec<u8>, Vec<u8>), PlatformError> {
    let expires_at_ms = grant.expires_at_ms();
    let key = record_key(home, edition)?;
    let mut records = Map::new();
    records.insert(
        key,
        json!({
            "schemaVersion": 1,
            "accessToken": grant.access,
            "refreshToken": grant.refresh,
            "tokenType": "Bearer",
            "clientId": CLIENT_ID,
            "scopes": [SCOPE],
            "audience": AUDIENCE,
            "expiresAtMs": expires_at_ms,
            "generation": 1,
            "loginEpoch": login_epoch,
        }),
    );
    let auth = json!({ "schemaVersion": 1, "records": Value::Object(records) });
    let state = json!({
        "schemaVersion": 2,
        "status": "authenticated",
        "storeKind": "file",
        "clientId": CLIENT_ID,
        "scopes": [SCOPE],
        "audience": AUDIENCE,
        "buildEnv": "prod",
        "region": region(edition),
        "generation": 1,
        "expiresAtMs": expires_at_ms,
    });
    Ok((
        serde_json::to_vec_pretty(&auth).map_err(|_| PlatformError::System)?,
        serde_json::to_vec_pretty(&state).map_err(|_| PlatformError::System)?,
    ))
}

/// PKCE S256 挑战：base64url(sha256(verifier))。
pub(super) fn sha256_challenge(verifier: &str) -> Result<String, PlatformError> {
    let digest = crypto::sha256(verifier.as_bytes()).map_err(|_| PlatformError::System)?;
    Ok(crypto::base64url_encode(&digest))
}

/// 生成新的登录纪元（UUID v4），标识一条独立的 OAuth 登录链。
pub(super) fn new_login_epoch() -> Result<String, PlatformError> {
    let mut bytes = crypto::random_bytes(16).map_err(|_| PlatformError::System)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = crypto::hex_lower(&bytes);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub(super) fn query_value(input: &str) -> String {
    encode_component(input)
}

pub(super) fn form_body(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// 返回 (HTTP 状态码, JSON 正文)；传输失败或非 JSON 时正文为 None。
pub(super) fn http_json(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, Option<Value>), ()> {
    let response =
        crate::core::http::request(method, url, headers, body, timeout).map_err(|_| ())?;
    let json = serde_json::from_slice::<Value>(&response.body)
        .ok()
        .filter(Value::is_object);
    Ok((response.status, json))
}

pub(super) fn http_timeout() -> Duration {
    HTTP_TIMEOUT
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Profile {
    pub user_id: String,
    pub name: String,
    pub email: String,
}

/// 读取当前账号的公开资料（用户 ID、昵称、邮箱）。失败返回 None，由调用方降级。
pub(super) fn fetch_profile(edition: Edition, access_token: &str) -> Option<Profile> {
    let url = format!("{}/matrix/api/v1/user/profile", agent_origin(edition));
    let authorization = format!("Bearer {access_token}");
    let (status, body) = http_json(
        "GET",
        &url,
        &[
            ("Accept", "application/json"),
            ("Authorization", authorization.as_str()),
            ("User-Agent", USER_AGENT),
        ],
        None,
        Duration::from_secs(8),
    )
    .ok()?;
    if status != 200 {
        return None;
    }
    let body = body?;
    let base = body.get("base_resp");
    if let Some(code) = base
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        && code != 0
    {
        return None;
    }
    let user_id = body
        .get("user_id")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let name = body
        .get("user_name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(Profile {
        user_id,
        name,
        email,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_key_matches_known_algorithm_shape() {
        let key = record_key(Path::new(r"C:\Users\fixture"), Edition::China).unwrap();
        let (service, account) = key.split_once('\0').unwrap();
        assert_eq!(service, "com.minimax.mcode.oauth.prod.cn");
        assert!(
            account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let intl = record_key(Path::new(r"C:\Users\fixture"), Edition::International).unwrap();
        assert!(intl.starts_with("com.minimax.mcode.oauth.prod.en\0"));
    }

    #[test]
    fn device_files_round_trip_and_grant_bumps_generation() {
        let home = Path::new(r"C:\Users\fixture");
        let grant = Grant {
            access: "access-fixture".into(),
            refresh: "refresh-fixture".into(),
            expires_in: 3600,
        };
        let (auth, state) = build_device_files(home, Edition::China, &grant, "epoch-1").unwrap();
        let live = parse_snapshot_files(home, Edition::China, auth, state)
            .unwrap()
            .unwrap();
        assert_eq!(live.login_epoch, "epoch-1");
        assert_eq!(live.access, "access-fixture");
        assert_eq!(live.generation, 1);
        let mut auth = live.auth.clone();
        let mut state = live.state.clone();
        let next = Grant {
            access: "access-next".into(),
            refresh: "refresh-next".into(),
            expires_in: 60,
        };
        let (generation, _) = apply_grant(&mut auth, &mut state, &live.key, &next).unwrap();
        assert_eq!(generation, 2);
        let record = &auth["records"][&live.key];
        assert_eq!(record["generation"], 2);
        assert_eq!(record["loginEpoch"], "epoch-1");
        assert_eq!(record["accessToken"], "access-next");
        assert_eq!(state["generation"], 2);
    }

    #[test]
    fn mismatched_state_is_rejected_not_guessed() {
        let home = Path::new(r"C:\Users\fixture");
        let grant = Grant {
            access: "a".into(),
            refresh: "r".into(),
            expires_in: 3600,
        };
        let (auth, state) = build_device_files(home, Edition::China, &grant, "epoch-1").unwrap();
        let mut state_json: Value = serde_json::from_slice(&state).unwrap();
        state_json["generation"] = json!(99);
        let broken = serde_json::to_vec(&state_json).unwrap();
        assert!(parse_snapshot_files(home, Edition::China, auth, broken).is_err());
    }

    #[test]
    fn form_encoding_escapes_reserved_characters() {
        assert_eq!(form_body(&[("a", "b c"), ("x", "1/2")]), "a=b%20c&x=1%2F2");
        assert_eq!(query_value("Asia/Shanghai"), "Asia%2FShanghai");
    }
}
