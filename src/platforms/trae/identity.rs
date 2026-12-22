//! TRAE 登录文件的只读解析。
//! 桌面端 `storage.json` 的核心凭据是自定义 `byteCrypto` 加密信封，首版不解析；
//! 只读取可读的设备号与（若存在）明文身份字段，以及旧版 CLI 的 `auth.json`。
//! 任何解析结果都不会包含原始响应或把凭据写进错误文案。

use super::paths::Locations;
use crate::core::{
    crypto,
    model::{mask_account_id, mask_email, mask_phone},
};
use serde_json::Value;
use std::{fs, path::Path};

const STORAGE_CREDENTIAL_KEY: &str = "iCubeAuthInfo://icube.cloudide";
const DEVICE_KEY_PREFIX: &str = "iCubeAuthInfo://icube-dc:";
const STORAGE_MAX: u64 = 4 * 1024 * 1024;
const CLI_MAX: u64 = 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 8192;
const MAX_OPAQUE_BYTES: usize = 4096;
const MAX_CONTACT_BYTES: usize = 256;
const MAX_LABEL_CHARS: usize = 80;

const TOKEN_FIELDS: [&str; 6] = [
    "access_token",
    "accessToken",
    "token",
    "jwt",
    "id_token",
    "idToken",
];
const REFRESH_FIELDS: [&str; 2] = ["refresh_token", "refreshToken"];
const UID_FIELDS: [&str; 5] = ["user_id", "userId", "uid", "sub", "id"];
const NAME_FIELDS: [&str; 6] = [
    "nickname",
    "name",
    "username",
    "displayName",
    "userName",
    "user_name",
];
const EMAIL_FIELDS: [&str; 2] = ["email", "mail"];
const PHONE_FIELDS: [&str; 4] = ["phone", "phone_number", "phoneNumber", "mobile"];
const DEVICE_FIELDS: [&str; 3] = ["device_id", "deviceId", "deviceID"];

/// 凭据来源，仅用于记录快照性质；不改变账号展示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Storage,
    Cli,
}

impl Origin {
    pub(super) const fn tag(self) -> &'static str {
        match self {
            Self::Storage => "storage",
            Self::Cli => "cli",
        }
    }
}

/// 从本机读到的账号身份与令牌。不实现 `Debug`，避免被意外打印。
#[derive(Clone)]
pub(super) struct LiveAccount {
    pub uid: String,
    pub token: String,
    pub refresh_token: Option<String>,
    pub device_id: Option<String>,
    pub nickname: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub origin: Origin,
    pub raw_storage: Option<Vec<u8>>,
}

#[derive(Default)]
pub(super) struct StorageRead {
    pub device_id: Option<String>,
    pub account: Option<LiveAccount>,
}

pub(super) enum LiveLookup {
    Found(LiveAccount),
    /// 登录文件存在但读不出身份（桌面端常见：凭据是加密信封）。
    Unreadable,
    Missing,
}

pub(super) fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN_BYTES
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

fn normalize_token(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    if let Some((scheme, rest)) = text.split_once(' ')
        && (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("cloud-ide-jwt"))
    {
        text = rest.trim();
    }
    valid_token(text).then(|| text.to_owned())
}

fn clean_opaque(raw: &str, max: usize) -> Option<String> {
    let text = raw.trim();
    (!text.is_empty() && text.len() <= max && text.bytes().all(|byte| byte.is_ascii_graphic()))
        .then(|| text.to_owned())
}

pub(super) fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 128
        && !uid.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

pub(super) fn valid_device_id(device_id: &str) -> bool {
    !device_id.is_empty()
        && device_id.len() <= 128
        && device_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn clean_device(raw: &str) -> Option<String> {
    let text = raw.trim();
    valid_device_id(text).then(|| text.to_owned())
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 收集根对象与常见嵌套对象（不递归任意深度，避免把无关业务字段当身份）。
fn objects<'a>(root: &'a Value, claims: Option<&'a Value>) -> Vec<&'a Value> {
    let mut list: Vec<&'a Value> = Vec::new();
    let mut push = |value: &'a Value| {
        if value.is_object() && !list.iter().any(|seen| std::ptr::eq(*seen, value)) {
            list.push(value);
        }
    };
    push(root);
    for key in [
        "user",
        "account",
        "profile",
        "info",
        "data",
        "auth",
        "credentials",
        "session",
    ] {
        if let Some(inner) = root.get(key) {
            push(inner);
            if inner.is_object() {
                for nested in ["user", "account", "profile", "info"] {
                    if let Some(deep) = inner.get(nested) {
                        push(deep);
                    }
                }
            }
        }
    }
    if let Some(claims) = claims {
        push(claims);
    }
    list
}

fn first_field(sources: &[&Value], names: &[&str]) -> Option<String> {
    for source in sources {
        let Some(map) = source.as_object() else {
            continue;
        };
        for name in names {
            if let Some(value) = map.get(*name).and_then(scalar) {
                return Some(value);
            }
        }
    }
    None
}

fn pick_uid(sources: &[&Value]) -> Option<String> {
    let uid = first_field(sources, &UID_FIELDS)?;
    valid_uid(&uid).then_some(uid)
}

fn pick_nickname(sources: &[&Value]) -> Option<String> {
    let text = first_field(sources, &NAME_FIELDS)?;
    let text = text.trim();
    (!text.is_empty()
        && text.chars().count() <= MAX_LABEL_CHARS
        && !text.chars().any(char::is_control))
    .then(|| text.to_owned())
}

fn pick_contact(sources: &[&Value], names: &[&str]) -> Option<String> {
    let text = first_field(sources, names)?;
    let text = text.trim();
    (!text.is_empty() && text.len() <= MAX_CONTACT_BYTES && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

fn jwt_payload(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some() || header.is_empty() || payload.is_empty() || signature.is_empty() {
        return None;
    }
    let bytes = crypto::base64url_decode(payload)?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value.is_object().then_some(value)
}

fn extract_device_id(storage: &Value) -> Option<String> {
    let object = storage.as_object()?;
    let mut ids: Vec<String> = Vec::new();
    for key in object.keys() {
        let Some(suffix) = key.strip_prefix(DEVICE_KEY_PREFIX) else {
            continue;
        };
        let Some(id) = clean_device(suffix) else {
            continue;
        };
        if !ids.iter().any(|seen| seen == &id) {
            ids.push(id);
        }
    }
    // 多条设备密钥时无法判断哪条对应当前登录，宁可不带设备头。
    if ids.len() == 1 { ids.pop() } else { None }
}

/// 解析桌面端 `storage.json`。核心凭据加密时只返回可读的设备号。
pub(super) fn parse_storage(raw: &[u8]) -> StorageRead {
    let Ok(value) = serde_json::from_slice::<Value>(raw) else {
        return StorageRead::default();
    };
    if !value.is_object() {
        return StorageRead::default();
    }
    let device_id = extract_device_id(&value);
    let account = value
        .get(STORAGE_CREDENTIAL_KEY)
        .and_then(|entry| account_from_storage_entry(entry, device_id.clone()));
    StorageRead { device_id, account }
}

fn account_from_storage_entry(entry: &Value, device_id: Option<String>) -> Option<LiveAccount> {
    let (token, claims) = match entry {
        // 加密信封是 base64 字符串，不会有合法 JWT 的三段结构；只有明文 JWT 才可读。
        Value::String(text) => {
            let token = normalize_token(text)?;
            let claims = jwt_payload(&token)?;
            (token, claims)
        }
        Value::Object(_) => {
            let sources = objects(entry, None);
            let token = first_field(&sources, &TOKEN_FIELDS)?;
            let token = normalize_token(&token)?;
            let claims = jwt_payload(&token)?;
            (token, claims)
        }
        _ => return None,
    };
    let sources = objects(entry, Some(&claims));
    let uid = pick_uid(&sources)?;
    Some(LiveAccount {
        uid,
        token,
        refresh_token: first_field(&sources, &REFRESH_FIELDS)
            .and_then(|raw| clean_opaque(&raw, MAX_OPAQUE_BYTES)),
        device_id,
        nickname: pick_nickname(&sources),
        phone: pick_contact(&sources, &PHONE_FIELDS),
        email: pick_contact(&sources, &EMAIL_FIELDS),
        origin: Origin::Storage,
        raw_storage: None,
    })
}

/// 解析旧版 CLI 的 `auth.json`；支持常见字段名与 JWT 声明回退。
/// 只使用 CLI 文件自身声明的设备号；不借用桌面端设备号（两者绑定关系未验证）。
pub(super) fn parse_cli_auth(raw: &[u8]) -> Option<LiveAccount> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    if !value.is_object() {
        return None;
    }
    let token_sources = objects(&value, None);
    let token = normalize_token(&first_field(&token_sources, &TOKEN_FIELDS)?)?;
    let claims = jwt_payload(&token);
    let sources = objects(&value, claims.as_ref());
    let uid = pick_uid(&sources)?;
    let device_id = first_field(&sources, &DEVICE_FIELDS).and_then(|raw| clean_device(&raw));
    Some(LiveAccount {
        uid,
        token,
        refresh_token: first_field(&sources, &REFRESH_FIELDS)
            .and_then(|raw| clean_opaque(&raw, MAX_OPAQUE_BYTES)),
        device_id,
        nickname: pick_nickname(&sources),
        phone: pick_contact(&sources, &PHONE_FIELDS),
        email: pick_contact(&sources, &EMAIL_FIELDS),
        origin: Origin::Cli,
        raw_storage: None,
    })
}

fn read_regular(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    fs::read(path).ok()
}

/// 只读查找当前可解析的登录身份：桌面端可读身份优先，其次旧版 CLI；都不行则明确不可读。
pub(super) fn live_lookup(locations: &Locations) -> LiveLookup {
    let mut saw_login_file = false;
    for path in locations.storage_candidates() {
        saw_login_file |= path.is_file();
        let Some(bytes) = read_regular(&path, STORAGE_MAX) else {
            continue;
        };
        let StorageRead { device_id, account } = parse_storage(&bytes);
        if let Some(mut account) = account {
            if account.device_id.is_none() {
                account.device_id = device_id;
            }
            account.raw_storage = Some(bytes);
            return LiveLookup::Found(account);
        }
    }
    for path in locations.cli_auth_candidates() {
        saw_login_file |= path.is_file();
        let Some(bytes) = read_regular(&path, CLI_MAX) else {
            continue;
        };
        if let Some(account) = parse_cli_auth(&bytes) {
            return LiveLookup::Found(account);
        }
    }
    if saw_login_file {
        LiveLookup::Unreadable
    } else {
        LiveLookup::Missing
    }
}

/// 展示用别名：过滤控制字符与超长文本；像联系方式时同样脱敏。
pub(super) fn safe_label(nickname: Option<&str>) -> String {
    let Some(text) = nickname.map(str::trim).filter(|text| !text.is_empty()) else {
        return String::new();
    };
    if text.chars().count() > MAX_LABEL_CHARS || text.chars().any(char::is_control) {
        return String::new();
    }
    if text.contains('@') {
        return mask_email(text);
    }
    let phone_like = text.chars().any(|ch| ch.is_ascii_digit())
        && text
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | '-' | '(' | ')' | ' '));
    if phone_like {
        return mask_phone(text);
    }
    text.to_owned()
}

/// 展示用副标题：优先脱敏邮箱/手机号，否则用脱敏账号 ID（不含令牌）。
pub(super) fn masked_detail(email: Option<&str>, phone: Option<&str>, uid: &str) -> String {
    if let Some(email) = email.map(str::trim).filter(|text| !text.is_empty()) {
        return mask_email(email);
    }
    if let Some(phone) = phone.map(str::trim).filter(|text| !text.is_empty()) {
        return mask_phone(phone);
    }
    format!("ID {}", mask_account_id(uid))
}
