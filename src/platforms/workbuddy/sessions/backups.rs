//! 切号前的会话库与档案库快照备份（保留最近三份）。

use super::{
    ARCHIVE_FILE, BUSY_TIMEOUT_MS, ERR_BACKUP, ERR_DB_MISSING, archive_path, live_db_path,
};
use crate::{
    core::{model::Edition, secret},
    platforms::workbuddy::{
        paths::Locations,
        sqlite::{Conn, OPEN_READ_ONLY},
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const BACKUP_DIR: &str = "session-backups";
const BACKUP_PREFIX: &str = "session-backup-";
const KEEP_BACKUPS: usize = 3;

pub(crate) fn backups_dir(locations: &Locations) -> PathBuf {
    locations.state.join(BACKUP_DIR)
}

fn next_stamp() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    loop {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let previous = LAST.load(Ordering::Relaxed);
        let next = now.max(previous.saturating_add(1));
        if LAST
            .compare_exchange_weak(previous, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return next;
        }
    }
}

/// 写回登录凭据前留一份客户端会话库与档案库的一致性快照；保留最近三份。
pub(crate) fn backup(locations: &Locations, edition: Edition) -> Result<(), &'static str> {
    let db_path = live_db_path(locations, edition);
    if !db_path.is_file() {
        return Err(ERR_DB_MISSING);
    }
    let base = backups_dir(locations);
    fs::create_dir_all(&base).map_err(|_| "无法创建会话备份目录。")?;
    let suffix = secret::random_hex(3).unwrap_or_else(|_| "000000".into());
    let dir = base.join(format!("{BACKUP_PREFIX}{:013}-{suffix}", next_stamp()));
    fs::create_dir_all(&dir).map_err(|_| "无法创建会话备份目录。")?;
    let copied = (|| -> Result<(), &'static str> {
        let live = Conn::open(&db_path, OPEN_READ_ONLY)
            .map_err(|_| "无法读取客户端会话数据库，未备份。")?;
        let _ = live.busy_timeout(BUSY_TIMEOUT_MS);
        live.vacuum_into(&dir.join("workbuddy.db"))
            .map_err(|_| ERR_BACKUP)?;
        let archive = archive_path(locations);
        if archive.is_file() {
            let source = Conn::open(&archive, OPEN_READ_ONLY).map_err(|_| ERR_BACKUP)?;
            let _ = source.busy_timeout(BUSY_TIMEOUT_MS);
            source
                .vacuum_into(&dir.join(ARCHIVE_FILE))
                .map_err(|_| ERR_BACKUP)?;
        }
        Ok(())
    })();
    if copied.is_err() {
        let _ = fs::remove_dir_all(&dir);
        return copied;
    }
    let _ = prune_backups(&base);
    Ok(())
}

fn prune_backups(base: &Path) -> Result<(), &'static str> {
    let entries = fs::read_dir(base).map_err(|_| ERR_BACKUP)?;
    let mut backups: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(BACKUP_PREFIX) {
            continue;
        }
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        if is_dir {
            backups.push((name, entry.path()));
        }
    }
    backups.sort_by(|left, right| left.0.cmp(&right.0));
    while backups.len() > KEEP_BACKUPS {
        let (_, path) = backups.remove(0);
        let _ = fs::remove_dir_all(path);
    }
    Ok(())
}
