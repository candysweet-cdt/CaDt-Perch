//! 客户端会话库只读探测：已知 schema 校验、本地会话行、空间归属与云端映射核验。

use super::{BUSY_TIMEOUT_MS, ERR_EDGE, ERR_READ, ERR_SCHEMA, SESSION_COLUMNS};
use crate::{
    core::model::Edition,
    platforms::workbuddy::{
        identity::valid_uid,
        paths::Locations,
        sqlite::{Conn, OPEN_READ_ONLY, Value},
    },
};
use std::{collections::BTreeMap, fs, path::PathBuf};

pub(super) struct LiveRow {
    pub(super) id: String,
    pub(super) user_id: String,
    transport: String,
    alive: bool,
    pub(super) space_id: Option<String>,
}

impl LiveRow {
    pub(super) fn manageable(&self) -> bool {
        self.alive && self.transport == "local" && !self.id.is_empty() && !self.user_id.is_empty()
    }
}

/// `sessions` 表必须与已知版本列名、顺序完全一致，避免在未知结构上写入。
pub(super) fn ensure_known_schema(live: &Conn) -> Result<(), &'static str> {
    let rows = live
        .query("PRAGMA table_info(sessions)", &[])
        .map_err(|_| ERR_READ)?;
    if rows.is_empty() || rows.len() != SESSION_COLUMNS.len() {
        return Err(ERR_SCHEMA);
    }
    for (row, expected) in rows.iter().zip(SESSION_COLUMNS) {
        if row.get(1).and_then(Value::text) != Some(expected) {
            return Err(ERR_SCHEMA);
        }
    }
    Ok(())
}

pub(super) fn read_rows(live: &Conn) -> Result<Vec<LiveRow>, &'static str> {
    let rows = live
        .query(
            "SELECT id, user_id, transport, deleted_at, space_id FROM sessions",
            &[],
        )
        .map_err(|_| ERR_READ)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if row.len() < 5 {
            continue;
        }
        let Some(id) = row[0]
            .text()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
        else {
            continue;
        };
        out.push(LiveRow {
            id,
            user_id: row[1].text().unwrap_or_default().to_owned(),
            transport: row[2].text().unwrap_or_default().to_owned(),
            alive: matches!(row[3], Value::Null),
            space_id: row[4]
                .text()
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
        });
    }
    Ok(out)
}

pub(super) fn space_owners(live: &Conn) -> Result<BTreeMap<String, String>, &'static str> {
    let table = live
        .query(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'spaces'",
            &[],
        )
        .map_err(|_| ERR_READ)?;
    if table.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = live
        .query("SELECT id, user_id FROM spaces", &[])
        .map_err(|_| ERR_READ)?;
    let mut owners = BTreeMap::new();
    for row in rows {
        let (Some(id), Some(uid)) = (
            row.first().and_then(Value::text),
            row.get(1).and_then(Value::text),
        ) else {
            continue;
        };
        if !id.is_empty() && valid_uid(uid) {
            owners.insert(id.to_owned(), uid.to_owned());
        }
    }
    Ok(owners)
}

fn edge_version(name: &str) -> Option<u32> {
    let rest = name
        .strip_prefix("edge-sync-mapping")?
        .strip_suffix(".db")?
        .trim_start_matches('-');
    let digits = rest.strip_prefix('v').unwrap_or(rest);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// 读取最新版本 `edge-sync-mapping-vN.db` 里的云端归属（`convmsg:<uid>`）。
/// 只用于核验，不写入；读不了就拒绝本次会话保留。
pub(super) fn edge_owners(
    locations: &Locations,
    edition: Edition,
) -> Result<BTreeMap<String, String>, &'static str> {
    let dir = locations.data_dir(edition);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(BTreeMap::new());
    };
    let mut newest: Option<(u32, PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(version) = edge_version(&name) else {
            continue;
        };
        let is_file = entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false);
        if is_file
            && newest
                .as_ref()
                .is_none_or(|(current, _)| version > *current)
        {
            newest = Some((version, entry.path()));
        }
    }
    let Some((_, path)) = newest else {
        return Ok(BTreeMap::new());
    };
    let conn = Conn::open(&path, OPEN_READ_ONLY).map_err(|_| ERR_EDGE)?;
    let _ = conn.busy_timeout(BUSY_TIMEOUT_MS);
    let table = conn
        .query(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'edge_sync_mapping'",
            &[],
        )
        .map_err(|_| ERR_EDGE)?;
    if table.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = conn
        .query("SELECT session_id, msg_channel FROM edge_sync_mapping", &[])
        .map_err(|_| ERR_EDGE)?;
    let mut owners = BTreeMap::new();
    for row in rows {
        let (Some(session_id), Some(channel)) = (
            row.first().and_then(Value::text),
            row.get(1).and_then(Value::text),
        ) else {
            continue;
        };
        if let Some(uid) = channel.strip_prefix("convmsg:")
            && !session_id.is_empty()
            && valid_uid(uid)
        {
            owners.insert(session_id.to_owned(), uid.to_owned());
        }
    }
    Ok(owners)
}
