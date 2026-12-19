use super::{
    ARCHIVE_FILE, ActivateReport, CaptureReport, ERR_DB_MISSING, ERR_SCHEMA, ERR_TARGET,
    SESSION_COLUMNS, activate, archive_path, backups_dir, capture, live_db_path,
};
use crate::core::model::Edition;
use crate::platforms::workbuddy::{
    paths::Locations,
    sqlite::{Conn, OPEN_CREATE, OPEN_READ_ONLY, OPEN_READ_WRITE, Param, Value},
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-session-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> (TempDir, Locations) {
    let dir = TempDir::new(name);
    let locations = Locations {
        home: dir.0.join("home"),
        local: dir.0.join("local"),
        program_dirs: Vec::new(),
        state: dir.0.join("state"),
    };
    fs::create_dir_all(locations.data_dir(Edition::China)).unwrap();
    (dir, locations)
}

fn live_path(locations: &Locations) -> PathBuf {
    live_db_path(locations, Edition::China)
}

fn create_live(locations: &Locations) -> Conn {
    let conn = Conn::open(&live_path(locations), OPEN_READ_WRITE | OPEN_CREATE).unwrap();
    conn.busy_timeout(2000).unwrap();
    let columns = SESSION_COLUMNS
        .iter()
        .map(|name| match *name {
            "id" => "\"id\" TEXT PRIMARY KEY NOT NULL".to_string(),
            "user_id" | "transport" => format!("\"{name}\" TEXT NOT NULL"),
            "deleted_at" => "\"deleted_at\" INTEGER".to_string(),
            _ => format!("\"{name}\" TEXT"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    conn.exec(&format!("CREATE TABLE sessions ({columns})"))
        .unwrap();
    conn.exec("CREATE TABLE spaces (id TEXT PRIMARY KEY NOT NULL, user_id TEXT NOT NULL)")
        .unwrap();
    conn
}

fn add_space(conn: &Conn, id: &str, owner: &str) {
    conn.execute(
        "INSERT INTO spaces (id, user_id) VALUES (?1, ?2)",
        &[Param::Text(id), Param::Text(owner)],
    )
    .unwrap();
}

fn add_session(
    conn: &Conn,
    id: &str,
    user_id: &str,
    space_id: Option<&str>,
    transport: &str,
    deleted_at: Option<i64>,
) {
    conn.execute(
        "INSERT INTO sessions (id, user_id, transport, deleted_at, space_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        &[
            Param::Text(id),
            Param::Text(user_id),
            Param::Text(transport),
            deleted_at.map_or(Param::Null, Param::Int),
            space_id.map_or(Param::Null, Param::Text),
        ],
    )
    .unwrap();
}

fn add_edge(locations: &Locations, rows: &[(&str, &str)]) {
    let path = locations
        .data_dir(Edition::China)
        .join("edge-sync-mapping-v4.db");
    let conn = Conn::open(&path, OPEN_READ_WRITE | OPEN_CREATE).unwrap();
    conn.exec(
        "CREATE TABLE edge_sync_mapping (\
         session_id TEXT, conversation_id TEXT, msg_channel TEXT, created_at INTEGER)",
    )
    .unwrap();
    for (session_id, uid) in rows {
        let channel = format!("convmsg:{uid}");
        conn.execute(
            "INSERT INTO edge_sync_mapping (session_id, msg_channel) VALUES (?1, ?2)",
            &[Param::Text(session_id), Param::Text(&channel)],
        )
        .unwrap();
    }
}

fn uid_of(conn: &Conn, session_id: &str) -> Option<String> {
    conn.query(
        "SELECT user_id FROM sessions WHERE id = ?1",
        &[Param::Text(session_id)],
    )
    .unwrap()
    .first()
    .and_then(|row| row.first())
    .and_then(Value::text)
    .map(str::to_owned)
}

fn archived_owner(locations: &Locations, session_id: &str) -> Option<String> {
    let conn = Conn::open(&archive_path(locations), OPEN_READ_ONLY).ok()?;
    conn.query(
        "SELECT owner_uid FROM session_archive WHERE session_id = ?1",
        &[Param::Text(session_id)],
    )
    .ok()?
    .first()
    .and_then(|row| row.first())
    .and_then(Value::text)
    .map(str::to_owned)
}

#[test]
fn capture_records_owner_and_activation_repairs_drift_only() {
    let (_dir, locations) = fixture("basic");
    let db = create_live(&locations);
    add_space(&db, "sp-a", "uid-a");
    add_space(&db, "sp-b", "uid-b");
    add_session(&db, "a1", "uid-a", Some("sp-a"), "local", None);
    add_session(&db, "a2", "uid-a", Some("sp-a"), "local", Some(123));
    add_session(&db, "a3", "uid-a", Some("sp-a"), "cloud", None);
    add_session(&db, "b1", "uid-b", Some("sp-b"), "local", None);
    add_session(&db, "x1", "uid-a", Some("sp-b"), "local", None);
    drop(db);

    let first = capture(&locations, Edition::China).unwrap();
    assert_eq!(
        first,
        CaptureReport {
            managed: 2,
            added: 2
        }
    );
    assert_eq!(archived_owner(&locations, "a1").as_deref(), Some("uid-a"));
    assert_eq!(archived_owner(&locations, "b1").as_deref(), Some("uid-b"));
    assert_eq!(archived_owner(&locations, "a2"), None);
    assert_eq!(archived_owner(&locations, "a3"), None);
    assert_eq!(archived_owner(&locations, "x1"), None);

    // 正常状态激活不写库：只统计目标可见/其他账号保留的条数。
    let noop = activate(&locations, Edition::China, "uid-b").unwrap();
    assert_eq!(
        noop,
        ActivateReport {
            visible: 1,
            parked: 1,
            updated: 0,
            skipped: 0
        }
    );
    let db = Conn::open(&live_path(&locations), OPEN_READ_ONLY).unwrap();
    assert_eq!(uid_of(&db, "a1").as_deref(), Some("uid-a"));
    assert_eq!(uid_of(&db, "b1").as_deref(), Some("uid-b"));
    drop(db);

    // 别的工具把 a1 改挂到 uid-b；档案保留原 owner，切号后归位。
    let db = Conn::open(&live_path(&locations), OPEN_READ_WRITE).unwrap();
    db.execute(
        "UPDATE sessions SET user_id = ?1 WHERE id = ?2",
        &[Param::Text("uid-b"), Param::Text("a1")],
    )
    .unwrap();
    drop(db);

    let again = capture(&locations, Edition::China).unwrap();
    assert_eq!(
        again,
        CaptureReport {
            managed: 2,
            added: 0
        }
    );
    assert_eq!(archived_owner(&locations, "a1").as_deref(), Some("uid-a"));
    let repaired = activate(&locations, Edition::China, "uid-a").unwrap();
    assert_eq!(
        repaired,
        ActivateReport {
            visible: 1,
            parked: 1,
            updated: 1,
            skipped: 0
        }
    );
    let db = Conn::open(&live_path(&locations), OPEN_READ_ONLY).unwrap();
    assert_eq!(uid_of(&db, "a1").as_deref(), Some("uid-a"));
    assert_eq!(uid_of(&db, "b1").as_deref(), Some("uid-b"));
    drop(db);

    // 新会话首次见到时按当前 user_id 记账。
    let db = Conn::open(&live_path(&locations), OPEN_READ_WRITE).unwrap();
    add_session(&db, "a4", "uid-a", Some("sp-a"), "local", None);
    drop(db);
    let third = capture(&locations, Edition::China).unwrap();
    assert_eq!(
        third,
        CaptureReport {
            managed: 3,
            added: 1
        }
    );
    assert_eq!(archived_owner(&locations, "a4").as_deref(), Some("uid-a"));
}

#[test]
fn conflicting_space_or_cloud_mapping_is_not_rewritten() {
    let (_dir, locations) = fixture("conflict");
    let db = create_live(&locations);
    add_space(&db, "sp-a", "uid-a");
    add_space(&db, "sp-b", "uid-b");
    add_session(&db, "a1", "uid-a", Some("sp-a"), "local", None);
    add_session(&db, "b1", "uid-b", Some("sp-b"), "local", None);
    drop(db);
    capture(&locations, Edition::China).unwrap();

    // a1 被改挂到错误的 space；b1 本地被改挂到 uid-a，但云端映射仍指向 uid-a（与档案 owner=uid-b 冲突）。
    let db = Conn::open(&live_path(&locations), OPEN_READ_WRITE).unwrap();
    db.execute(
        "UPDATE sessions SET user_id = ?1, space_id = ?2 WHERE id = ?3",
        &[Param::Text("uid-b"), Param::Text("sp-b"), Param::Text("a1")],
    )
    .unwrap();
    db.execute(
        "UPDATE sessions SET user_id = ?1 WHERE id = ?2",
        &[Param::Text("uid-a"), Param::Text("b1")],
    )
    .unwrap();
    drop(db);
    add_edge(&locations, &[("b1", "uid-a")]);

    let report = activate(&locations, Edition::China, "uid-b").unwrap();
    assert_eq!(
        report,
        ActivateReport {
            visible: 0,
            parked: 0,
            updated: 0,
            skipped: 2
        }
    );
    let db = Conn::open(&live_path(&locations), OPEN_READ_ONLY).unwrap();
    assert_eq!(uid_of(&db, "a1").as_deref(), Some("uid-b"));
    assert_eq!(uid_of(&db, "b1").as_deref(), Some("uid-a"));
}

#[test]
fn unknown_schema_and_missing_database_fail_closed() {
    let (_dir, locations) = fixture("schema");
    assert_eq!(capture(&locations, Edition::China), Err(ERR_DB_MISSING));

    let db = create_live(&locations);
    drop(db);
    let db = Conn::open(&live_path(&locations), OPEN_READ_WRITE).unwrap();
    db.exec("ALTER TABLE sessions ADD COLUMN extra TEXT")
        .unwrap();
    drop(db);

    assert_eq!(capture(&locations, Edition::China), Err(ERR_SCHEMA));
    assert!(!archive_path(&locations).exists());
    assert_eq!(
        activate(&locations, Edition::China, "uid-a"),
        Err(ERR_SCHEMA)
    );
    assert_eq!(
        activate(&locations, Edition::China, "bad uid!"),
        Err(ERR_TARGET)
    );
    assert!(!archive_path(&locations).exists());
}

#[test]
fn backup_uses_consistent_snapshot_and_keeps_three() {
    let (_dir, locations) = fixture("backup");
    let db = create_live(&locations);
    db.exec("PRAGMA journal_mode = WAL").unwrap();
    add_space(&db, "sp-a", "uid-a");
    add_session(&db, "a1", "uid-a", Some("sp-a"), "local", None);
    drop(db);
    capture(&locations, Edition::China).unwrap();

    for _ in 0..4 {
        super::backup(&locations, Edition::China).unwrap();
    }
    let backups: Vec<PathBuf> = fs::read_dir(backups_dir(&locations))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(backups.len(), 3);
    for dir in &backups {
        let copy = Conn::open(&dir.join("workbuddy.db"), OPEN_READ_ONLY).unwrap();
        let rows = copy.query("SELECT id FROM sessions", &[]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0].text(), Some("a1"));
        assert!(dir.join(ARCHIVE_FILE).is_file());
    }
}
