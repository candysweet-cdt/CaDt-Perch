//! WorkBuddy 本地会话归属档案（实验功能，默认关闭）。
//!
//! 客户端只显示当前登录 uid 名下的 `sessions` 行；日常切号本就保留其他 uid 的历史。
//! 本模块额外维护一份归属台账（`session_id → owner_uid`），切号前把新会话记账，切号后只把
//! 与档案不一致的本地会话 `user_id` 改回 owner。**不搬正文、不改云端映射、不新增行、
//! 不删除行**；schema 不识别、空间或云端归属对不上、备份失败时一律跳过，不阻断普通切号。

mod backups;
mod live;
mod status;

use super::{
    identity::valid_uid,
    paths::Locations,
    sqlite::{Conn, OPEN_CREATE, OPEN_READ_ONLY, OPEN_READ_WRITE, Param, SqlError, Value},
};
use crate::core::model::Edition;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use live::{LiveRow, edge_owners, ensure_known_schema, read_rows, space_owners};

pub(super) use backups::backup;
#[cfg(test)]
pub(super) use backups::backups_dir;
#[cfg(test)]
pub(super) use status::status_path;
pub(crate) use status::status_summary;
pub(super) use status::write_status;

pub(super) const ARCHIVE_FILE: &str = "sessions-archive.db";
pub(super) const BUSY_TIMEOUT_MS: i32 = 5000;
const ARCHIVE_VERSION: i64 = 1;

pub(super) const ERR_DB_MISSING: &str = "未找到客户端会话数据库，已跳过会话保留。";
pub(super) const ERR_SCHEMA: &str = "未识别的客户端会话数据库版本，已跳过会话保留。";
pub(super) const ERR_READ: &str = "读取客户端会话数据失败，已跳过会话保留。";
const ERR_ARCHIVE_READ: &str = "读取会话档案失败，已跳过会话保留。";
const ERR_ARCHIVE_BROKEN: &str = "会话档案内容与版本无效，已跳过会话保留。";
const ERR_ARCHIVE_WRITE: &str = "写入会话档案失败，已跳过会话保留。";
const ERR_SESSION_WRITE: &str = "写入会话归属失败，已跳过会话保留。";
pub(super) const ERR_EDGE: &str = "无法核验云端同步映射，已跳过会话保留。";
pub(super) const ERR_BACKUP: &str = "会话数据库备份失败，已跳过本次会话保留。";
const ERR_TARGET: &str = "目标账号标识无效，已跳过会话保留。";

/// 客户端 5.13.x（WorkBuddy-app 5.13.2 实测）的 `sessions` 表完整列序；任何变化都拒绝写入。
pub(super) const SESSION_COLUMNS: [&str; 45] = [
    "id",
    "cwd",
    "user_id",
    "title",
    "custom_title",
    "status",
    "created_at",
    "updated_at",
    "last_activity_at",
    "deleted_at",
    "is_playground",
    "source_mode",
    "is_background_automation",
    "mode",
    "model",
    "expert_id",
    "expert_locale",
    "expert_runtime_identity",
    "expert_marketplace",
    "permission_mode",
    "use_sandbox_cli",
    "project_id",
    "plugin_context_json",
    "addon_selection",
    "session_settings",
    "last_user_prompt_expert_selection",
    "context_window",
    "buddy_snapshot_id",
    "buddy_binding_json",
    "thought_level",
    "transport",
    "conversation_origin",
    "visibility",
    "group_id",
    "group_title",
    "agent_dirty",
    "agent_dirty_at",
    "agent_last_synced",
    "verified_at",
    "unread",
    "space_id",
    "released_from_automation_id",
    "goal_json",
    "pin_order",
    "artifact_storage",
];

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) struct CaptureReport {
    pub managed: usize,
    pub added: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) struct ActivateReport {
    pub visible: usize,
    pub parked: usize,
    pub updated: usize,
    pub skipped: usize,
}

pub(super) fn archive_path(locations: &Locations) -> PathBuf {
    locations.state.join(ARCHIVE_FILE)
}

pub(super) fn live_db_path(locations: &Locations, edition: Edition) -> PathBuf {
    locations.data_dir(edition).join("workbuddy.db")
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn open_archive(locations: &Locations, create: bool) -> Result<Conn, &'static str> {
    let path = archive_path(locations);
    if !create && !path.is_file() {
        return Err("尚未建立会话档案，已跳过会话保留。");
    }
    if create && let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法创建会话档案目录。")?;
    }
    let flags = if create {
        OPEN_READ_WRITE | OPEN_CREATE
    } else {
        OPEN_READ_ONLY
    };
    let conn = Conn::open(&path, flags).map_err(archive_error)?;
    let _ = conn.busy_timeout(BUSY_TIMEOUT_MS);
    let version = conn
        .query("PRAGMA user_version", &[])
        .map_err(|_| ERR_ARCHIVE_BROKEN)?
        .first()
        .and_then(|row| row.first())
        .and_then(Value::int)
        .unwrap_or(0);
    if version > ARCHIVE_VERSION {
        return Err(ERR_ARCHIVE_BROKEN);
    }
    if create {
        conn.exec(
            "CREATE TABLE IF NOT EXISTS session_archive (\
             session_id TEXT PRIMARY KEY NOT NULL, owner_uid TEXT NOT NULL, \
             first_seen INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
        )
        .map_err(|_| ERR_ARCHIVE_WRITE)?;
        conn.exec(
            "CREATE INDEX IF NOT EXISTS idx_session_archive_owner ON session_archive(owner_uid)",
        )
        .map_err(|_| ERR_ARCHIVE_WRITE)?;
        if version == 0 {
            conn.exec("PRAGMA user_version = 1")
                .map_err(|_| ERR_ARCHIVE_WRITE)?;
        }
    } else if version != ARCHIVE_VERSION {
        return Err(ERR_ARCHIVE_BROKEN);
    }
    Ok(conn)
}

fn archive_error(error: SqlError) -> &'static str {
    match error {
        SqlError::Unavailable => "系统 SQLite 不可用，已跳过会话保留。",
        SqlError::Busy => "会话档案正被占用，已跳过会话保留。",
        _ => ERR_ARCHIVE_BROKEN,
    }
}

fn live_error(error: SqlError) -> &'static str {
    match error {
        SqlError::Unavailable => "系统 SQLite 不可用，已跳过会话保留。",
        SqlError::Busy => "客户端会话数据库正被占用，已跳过会话保留。",
        SqlError::InvalidPath => "客户端会话数据库路径无效，已跳过会话保留。",
        SqlError::Failed => ERR_READ,
    }
}

fn read_owners(conn: &Conn) -> Result<BTreeMap<String, String>, &'static str> {
    let rows = conn
        .query("SELECT session_id, owner_uid FROM session_archive", &[])
        .map_err(|_| ERR_ARCHIVE_READ)?;
    let mut owners = BTreeMap::new();
    for row in rows {
        let (Some(session_id), Some(owner)) = (
            row.first().and_then(Value::text),
            row.get(1).and_then(Value::text),
        ) else {
            return Err(ERR_ARCHIVE_BROKEN);
        };
        if session_id.is_empty() || !valid_uid(owner) {
            return Err(ERR_ARCHIVE_BROKEN);
        }
        owners.insert(session_id.to_owned(), owner.to_owned());
    }
    Ok(owners)
}

fn read_archive_owners(locations: &Locations) -> Result<BTreeMap<String, String>, &'static str> {
    let archive = open_archive(locations, false)?;
    read_owners(&archive)
}

fn acceptable(
    row: &LiveRow,
    owner: &str,
    spaces: &BTreeMap<String, String>,
    edge: &BTreeMap<String, String>,
) -> bool {
    if let Some(space_id) = &row.space_id
        && spaces.get(space_id).map(String::as_str) != Some(owner)
    {
        return false;
    }
    if let Some(mapped) = edge.get(&row.id)
        && mapped != owner
    {
        return false;
    }
    true
}

/// 切号前把客户端现有会话记入档案：已知会话保留首次 owner，新会话记当前 `user_id`。
pub(super) fn capture(
    locations: &Locations,
    edition: Edition,
) -> Result<CaptureReport, &'static str> {
    let db_path = live_db_path(locations, edition);
    if !db_path.is_file() {
        return Err(ERR_DB_MISSING);
    }
    let live = Conn::open(&db_path, OPEN_READ_ONLY).map_err(live_error)?;
    let _ = live.busy_timeout(BUSY_TIMEOUT_MS);
    ensure_known_schema(&live)?;
    let rows = read_rows(&live)?;
    let spaces = space_owners(&live)?;
    let edge = edge_owners(locations, edition)?;
    drop(live);

    let archive = open_archive(locations, true)?;
    let known = read_owners(&archive)?;
    let stamp = unix_secs() as i64;
    let mut report = CaptureReport::default();
    let mut applied: Vec<(String, String)> = Vec::new();
    for row in &rows {
        if !row.manageable() {
            continue;
        }
        let owner = known
            .get(&row.id)
            .cloned()
            .unwrap_or_else(|| row.user_id.clone());
        if !valid_uid(&owner) || !acceptable(row, &owner, &spaces, &edge) {
            continue;
        }
        if !known.contains_key(&row.id) {
            report.added += 1;
        }
        applied.push((row.id.clone(), owner));
    }
    report.managed = applied.len();
    if applied.is_empty() {
        return Ok(report);
    }
    archive
        .exec("BEGIN IMMEDIATE")
        .map_err(|_| ERR_ARCHIVE_WRITE)?;
    let written = (|| -> Result<(), SqlError> {
        for (session_id, owner) in &applied {
            // owner 只在首次写入；后续 capture 只刷新 updated_at。
            archive.execute(
                "INSERT INTO session_archive (session_id, owner_uid, first_seen, updated_at) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(session_id) DO UPDATE SET updated_at = excluded.updated_at",
                &[
                    Param::Text(session_id),
                    Param::Text(owner),
                    Param::Int(stamp),
                    Param::Int(stamp),
                ],
            )?;
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = archive.exec("ROLLBACK");
        return Err(ERR_ARCHIVE_WRITE);
    }
    if archive.exec("COMMIT").is_err() {
        let _ = archive.exec("ROLLBACK");
        return Err(ERR_ARCHIVE_WRITE);
    }
    Ok(report)
}

/// 切号后把档案里仍存在的本地会话归位到各自 owner：目标账号可见，其余账号保留但隐藏。
pub(super) fn activate(
    locations: &Locations,
    edition: Edition,
    target_uid: &str,
) -> Result<ActivateReport, &'static str> {
    if !valid_uid(target_uid) {
        return Err(ERR_TARGET);
    }
    let db_path = live_db_path(locations, edition);
    if !db_path.is_file() {
        return Err(ERR_DB_MISSING);
    }
    let live = Conn::open(&db_path, OPEN_READ_WRITE).map_err(live_error)?;
    let _ = live.busy_timeout(BUSY_TIMEOUT_MS);
    ensure_known_schema(&live)?;
    let rows = read_rows(&live)?;
    let spaces = space_owners(&live)?;
    let edge = edge_owners(locations, edition)?;
    let owners = read_archive_owners(locations)?;

    let mut report = ActivateReport::default();
    let mut updates: Vec<(String, String)> = Vec::new();
    for row in &rows {
        if !row.manageable() {
            continue;
        }
        let Some(owner) = owners.get(&row.id) else {
            continue;
        };
        if !acceptable(row, owner, &spaces, &edge) {
            report.skipped += 1;
            continue;
        }
        if owner == target_uid {
            report.visible += 1;
        } else {
            report.parked += 1;
        }
        if row.user_id != *owner {
            updates.push((row.id.clone(), owner.clone()));
        }
    }
    if updates.is_empty() {
        return Ok(report);
    }
    updates.sort();
    live.exec("BEGIN IMMEDIATE")
        .map_err(|_| ERR_SESSION_WRITE)?;
    let changed = (|| -> Result<usize, SqlError> {
        let mut changed = 0usize;
        for (session_id, owner) in &updates {
            changed += live.execute(
                "UPDATE sessions SET user_id = ?1 \
                 WHERE id = ?2 AND user_id <> ?1 AND transport = 'local' \
                 AND deleted_at IS NULL AND user_id <> ''",
                &[Param::Text(owner), Param::Text(session_id)],
            )?;
        }
        Ok(changed)
    })();
    let changed = match changed {
        Ok(changed) => {
            if live.exec("COMMIT").is_err() {
                let _ = live.exec("ROLLBACK");
                return Err(ERR_SESSION_WRITE);
            }
            changed
        }
        Err(_) => {
            let _ = live.exec("ROLLBACK");
            return Err(ERR_SESSION_WRITE);
        }
    };
    report.updated = changed;
    let _ = live.query("PRAGMA wal_checkpoint(TRUNCATE)", &[]);
    Ok(report)
}

#[cfg(test)]
#[path = "sessions/tests.rs"]
mod tests;
