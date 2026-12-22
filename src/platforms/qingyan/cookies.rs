//! 智谱清言（chatglm.cn 网页端 / 桌面客户端）的 Cookie 与登录文件只读访问。
//! 只查询 `cookies` 表中与 chatglm.cn 相关的两个登录 Cookie；不解密系统加密 Cookie，
//! 不修改原始数据库文件。客户端运行时数据库可能被独占，读取失败由调用方优雅降级。

use super::paths::Locations;
use std::path::Path;

const TOKEN_NAME: &str = "chatglm_token";
const REFRESH_NAME: &str = "chatglm_refresh_token";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CookieRow {
    pub host: String,
    pub name: String,
    pub value: String,
    /// `encrypted_value` 的字节长度；>0 表示该行只有加密值、没有明文。
    pub encrypted_len: usize,
}

impl std::fmt::Debug for CookieRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieRow")
            .field("host", &self.host)
            .field("name", &self.name)
            .field("value_chars", &self.value.chars().count())
            .field("encrypted_len", &self.encrypted_len)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LiveCookies {
    pub token: String,
    pub refresh_token: Option<String>,
}

impl std::fmt::Debug for LiveCookies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveCookies")
            .field("token_chars", &self.token.chars().count())
            .field(
                "refresh_token_chars",
                &self
                    .refresh_token
                    .as_deref()
                    .map(|value| value.chars().count()),
            )
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CookieReadError {
    /// 找不到 Cookie 数据库或其中没有登录 Cookie。
    Missing,
    /// 数据库被客户端占用或暂不可读。
    Locked,
    /// 只有加密 Cookie，首版不去解密。
    EncryptedOnly,
    /// SQLite 运行库或数据库文件不可用。
    Unavailable,
}

/// 是否属于 chatglm.cn（含 `.chatglm.cn` 与子域）。
pub(super) fn host_matches(host: &str) -> bool {
    let normalized = host.trim().trim_start_matches('.').to_ascii_lowercase();
    normalized == "chatglm.cn" || normalized.ends_with(".chatglm.cn")
}

fn token_value(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() || value.bytes().any(|b| !b.is_ascii_graphic()) || value.contains(';') {
        return None;
    }
    Some(value.to_owned())
}

fn host_rank(host: &str) -> (u8, usize) {
    let normalized = host.trim().trim_start_matches('.').to_ascii_lowercase();
    let rank = if normalized == "chatglm.cn" { 0 } else { 1 };
    (rank, normalized.len())
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Selection {
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub encrypted_only: bool,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field(
                "token_chars",
                &self.token.as_deref().map(|v| v.chars().count()),
            )
            .field(
                "refresh_token_chars",
                &self.refresh_token.as_deref().map(|v| v.chars().count()),
            )
            .field("encrypted_only", &self.encrypted_only)
            .finish()
    }
}

/// 从若干行中挑选 chatglm.cn 的登录 Cookie：优先明文值，其次主机更贴近 `chatglm.cn` 的行。
pub(super) fn select(rows: &[CookieRow]) -> Selection {
    let mut token: Option<(String, (u8, usize))> = None;
    let mut refresh: Option<(String, (u8, usize))> = None;
    let mut encrypted_token = false;
    for row in rows {
        if !host_matches(&row.host) {
            continue;
        }
        let name = row.name.trim();
        if name != TOKEN_NAME && name != REFRESH_NAME {
            continue;
        }
        let rank = host_rank(&row.host);
        let Some(value) = token_value(&row.value) else {
            if row.encrypted_len > 0 && name == TOKEN_NAME {
                encrypted_token = true;
            }
            continue;
        };
        let target = if name == TOKEN_NAME {
            &mut token
        } else {
            &mut refresh
        };
        if target.as_ref().is_none_or(|(_, old_rank)| rank < *old_rank) {
            *target = Some((value, rank));
        }
    }
    let token = token.map(|(value, _)| value);
    Selection {
        encrypted_only: token.is_none() && encrypted_token,
        token,
        refresh_token: refresh.map(|(value, _)| value),
    }
}

/// 只读打开 Cookie 数据库并筛选登录 Cookie。
pub(super) fn read_live(locations: &Locations) -> Result<LiveCookies, CookieReadError> {
    let path = locations.cookie_db().ok_or(CookieReadError::Missing)?;
    let rows = query_rows(&path)?;
    let selection = select(&rows);
    match selection.token {
        Some(token) => Ok(LiveCookies {
            token,
            refresh_token: selection.refresh_token,
        }),
        None if selection.encrypted_only => Err(CookieReadError::EncryptedOnly),
        None => Err(CookieReadError::Missing),
    }
}

fn query_rows(path: &Path) -> Result<Vec<CookieRow>, CookieReadError> {
    let conn = super::sqlite::Conn::open_read_only(path).map_err(map_sql_error)?;
    conn.busy_timeout(800).map_err(map_sql_error)?;
    let rows = conn
        .query_cookie_rows()
        .map_err(map_sql_error)?
        .into_iter()
        .map(|row| CookieRow {
            host: row.host,
            name: row.name,
            value: row.value,
            encrypted_len: row.encrypted_len,
        })
        .collect();
    Ok(rows)
}

fn map_sql_error(error: super::sqlite::SqlError) -> CookieReadError {
    match error {
        super::sqlite::SqlError::Unavailable => CookieReadError::Unavailable,
        super::sqlite::SqlError::Busy => CookieReadError::Locked,
        super::sqlite::SqlError::Failed => CookieReadError::Missing,
    }
}
