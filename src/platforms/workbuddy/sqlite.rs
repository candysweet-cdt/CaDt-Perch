//! 最小 SQLite 访问层：运行时加载 Windows 自带的 `winsqlite3.dll`，只暴露会话归属档案
//! 需要的打开、参数化查询/写入与一致性备份。加载失败时返回 `Unavailable`，不阻断启动。

use std::{
    ffi::{CString, c_char, c_int, c_void},
    path::Path,
    ptr,
    sync::OnceLock,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_BUSY: c_int = 5;
const SQLITE_LOCKED: c_int = 6;
pub(super) const OPEN_READ_ONLY: c_int = 0x0000_0001;
pub(super) const OPEN_READ_WRITE: c_int = 0x0000_0002;
pub(super) const OPEN_CREATE: c_int = 0x0000_0004;

type OpenV2 = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type CloseV2 = unsafe extern "C" fn(*mut c_void) -> c_int;
type BusyTimeout = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type PrepareV2 = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut *mut c_void,
    *mut *const c_char,
) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void) -> c_int;
type Finalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type BindText = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *const c_char,
    c_int,
    Option<unsafe extern "C" fn(*mut c_void)>,
) -> c_int;
type BindInt64 = unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int;
type BindNull = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ColumnCount = unsafe extern "C" fn(*mut c_void) -> c_int;
type ColumnType = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ColumnText = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type ColumnBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ColumnInt64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
type Changes = unsafe extern "C" fn(*mut c_void) -> c_int;

struct Api {
    open_v2: OpenV2,
    close_v2: CloseV2,
    busy_timeout: BusyTimeout,
    prepare_v2: PrepareV2,
    step: Step,
    finalize: Finalize,
    bind_text: BindText,
    bind_int64: BindInt64,
    bind_null: BindNull,
    column_count: ColumnCount,
    column_type: ColumnType,
    column_text: ColumnText,
    column_bytes: ColumnBytes,
    column_int64: ColumnInt64,
    changes: Changes,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

fn load() -> Option<Api> {
    let name: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
    // SAFETY: 名称是调用期间有效的 NUL 结尾宽字符串；只从 System32 解析，避免被可写目录里的同名 DLL 劫持；
    // 成功后句柄由进程持有到退出。
    let module =
        unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    // SAFETY: 以下符号名均为静态 NUL 结尾 ASCII 字符串；函数原型按 SQLite 公开 C API 声明。
    unsafe {
        Some(Api {
            open_v2: sym(module, b"sqlite3_open_v2\0")?,
            close_v2: sym(module, b"sqlite3_close_v2\0")?,
            busy_timeout: sym(module, b"sqlite3_busy_timeout\0")?,
            prepare_v2: sym(module, b"sqlite3_prepare_v2\0")?,
            step: sym(module, b"sqlite3_step\0")?,
            finalize: sym(module, b"sqlite3_finalize\0")?,
            bind_text: sym(module, b"sqlite3_bind_text\0")?,
            bind_int64: sym(module, b"sqlite3_bind_int64\0")?,
            bind_null: sym(module, b"sqlite3_bind_null\0")?,
            column_count: sym(module, b"sqlite3_column_count\0")?,
            column_type: sym(module, b"sqlite3_column_type\0")?,
            column_text: sym(module, b"sqlite3_column_text\0")?,
            column_bytes: sym(module, b"sqlite3_column_bytes\0")?,
            column_int64: sym(module, b"sqlite3_column_int64\0")?,
            changes: sym(module, b"sqlite3_changes\0")?,
        })
    }
}

/// # Safety
/// `name` 必须是 NUL 结尾的 ASCII 字节串，`module` 必须是有效的模块句柄，`T` 必须是该导出函数的正确原型。
unsafe fn sym<T: Copy>(module: *mut c_void, name: &'static [u8]) -> Option<T> {
    // SAFETY: 由调用方保证 `module` 与 `name` 有效。
    let proc = unsafe { GetProcAddress(module, name.as_ptr()) }?;
    // SAFETY: FARPROC 与函数指针同宽；调用方保证 `T` 与符号原型一致。
    Some(unsafe { std::mem::transmute_copy::<_, T>(&proc) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SqlError {
    Unavailable,
    InvalidPath,
    Busy,
    Failed,
}

fn classify(code: c_int) -> SqlError {
    if code == SQLITE_BUSY || code == SQLITE_LOCKED {
        SqlError::Busy
    } else {
        SqlError::Failed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Param<'a> {
    Null,
    Int(i64),
    Text(&'a str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    Null,
    Int(i64),
    Text(String),
}

impl Value {
    pub(super) fn int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value.as_str()),
            _ => None,
        }
    }
}

pub(super) struct Conn {
    api: &'static Api,
    db: *mut c_void,
}

impl Conn {
    pub(super) fn open(path: &Path, flags: c_int) -> Result<Self, SqlError> {
        let api = api().ok_or(SqlError::Unavailable)?;
        let text = path.to_str().ok_or(SqlError::InvalidPath)?;
        let c_path = CString::new(text).map_err(|_| SqlError::InvalidPath)?;
        let mut db = ptr::null_mut();
        // SAFETY: 路径 NUL 结尾，输出句柄指针有效；即使失败也按 SQLite 约定在非空时关闭。
        let code = unsafe { (api.open_v2)(c_path.as_ptr(), &mut db, flags, ptr::null()) };
        if code != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                // SAFETY: db 由上面的 open 返回，非空且仅关闭一次。
                unsafe {
                    (api.close_v2)(db);
                }
            }
            return Err(if code == SQLITE_OK {
                SqlError::Failed
            } else {
                classify(code)
            });
        }
        Ok(Self { api, db })
    }

    pub(super) fn busy_timeout(&self, ms: i32) -> Result<(), SqlError> {
        // SAFETY: db 句柄有效。
        let code = unsafe { (self.api.busy_timeout)(self.db, ms) };
        if code == SQLITE_OK {
            Ok(())
        } else {
            Err(classify(code))
        }
    }

    fn statement(&self, sql: &str) -> Result<Statement<'_>, SqlError> {
        let c_sql = CString::new(sql).map_err(|_| SqlError::Failed)?;
        let mut raw = ptr::null_mut();
        // SAFETY: SQL NUL 结尾、db 有效；`raw` 在失败时不交给 Drop。
        let code = unsafe {
            (self.api.prepare_v2)(self.db, c_sql.as_ptr(), -1, &mut raw, ptr::null_mut())
        };
        if code != SQLITE_OK || raw.is_null() {
            if !raw.is_null() {
                // SAFETY: prepare 成功时返回的语句句柄仅释放一次。
                unsafe {
                    (self.api.finalize)(raw);
                }
            }
            return Err(classify(code));
        }
        Ok(Statement { conn: self, raw })
    }

    /// 执行参数化语句并返回受影响行数。只用于单条语句。
    pub(super) fn execute(&self, sql: &str, params: &[Param<'_>]) -> Result<usize, SqlError> {
        let mut statement = self.statement(sql)?;
        statement.bind(params)?;
        while statement.step()? {}
        // SAFETY: db 句柄有效；changes 返回最近一条语句的改动数。
        let changed = unsafe { (self.api.changes)(self.db) };
        Ok(changed.max(0) as usize)
    }

    pub(super) fn exec(&self, sql: &str) -> Result<(), SqlError> {
        self.execute(sql, &[]).map(|_| ())
    }

    /// 查询并收集全部结果行（本模块只读小表，行数与列数都有限）。
    pub(super) fn query(
        &self,
        sql: &str,
        params: &[Param<'_>],
    ) -> Result<Vec<Vec<Value>>, SqlError> {
        let mut statement = self.statement(sql)?;
        statement.bind(params)?;
        let mut rows = Vec::new();
        while statement.step()? {
            rows.push(statement.row());
        }
        Ok(rows)
    }

    /// 用 SQLite 的一致性快照把当前库写到一个尚不存在的目标文件。
    pub(super) fn vacuum_into(&self, destination: &Path) -> Result<(), SqlError> {
        let path = destination.to_str().ok_or(SqlError::InvalidPath)?;
        let mut statement = self.statement("VACUUM INTO ?1")?;
        statement.bind(&[Param::Text(path)])?;
        while statement.step()? {}
        Ok(())
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // SAFETY: db 由 open 成功返回，且所有语句已在自己的 Drop 中释放。
        unsafe {
            (self.api.close_v2)(self.db);
        }
    }
}

struct Statement<'a> {
    conn: &'a Conn,
    raw: *mut c_void,
}

impl Statement<'_> {
    fn bind(&mut self, params: &[Param<'_>]) -> Result<(), SqlError> {
        for (index, param) in params.iter().enumerate() {
            let position = c_int::try_from(index + 1).map_err(|_| SqlError::Failed)?;
            // SAFETY: 参数序号从 1 开始；文本在 SQLITE_TRANSIENT 下由 SQLite 立即复制，
            // 因此调用结束后 Rust 字符串即可释放。
            let code = unsafe {
                match param {
                    Param::Null => (self.conn.api.bind_null)(self.raw, position),
                    Param::Int(value) => (self.conn.api.bind_int64)(self.raw, position, *value),
                    Param::Text(text) => {
                        let len = c_int::try_from(text.len()).map_err(|_| SqlError::Failed)?;
                        (self.conn.api.bind_text)(
                            self.raw,
                            position,
                            text.as_ptr().cast(),
                            len,
                            transient_destructor(),
                        )
                    }
                }
            };
            if code != SQLITE_OK {
                return Err(classify(code));
            }
        }
        Ok(())
    }

    /// 前进一行：`true` 表示有结果行，`false` 表示执行完毕。
    fn step(&mut self) -> Result<bool, SqlError> {
        // SAFETY: 语句句柄有效且尚未结束。
        let code = unsafe { (self.conn.api.step)(self.raw) };
        match code {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            other => Err(classify(other)),
        }
    }

    fn row(&self) -> Vec<Value> {
        // SAFETY: 仅在 step 返回 ROW 后调用；列号均小于 column_count 返回值。
        let count = unsafe { (self.conn.api.column_count)(self.raw) }.max(0);
        let mut values = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: index 在有效范围内。
            let kind = unsafe { (self.conn.api.column_type)(self.raw, index) };
            let value = match kind {
                // SQLITE_INTEGER
                1 => Value::Int(unsafe { (self.conn.api.column_int64)(self.raw, index) }),
                // SQLITE_TEXT
                3 => {
                    let len = unsafe { (self.conn.api.column_bytes)(self.raw, index) };
                    let ptr = unsafe { (self.conn.api.column_text)(self.raw, index) };
                    if len <= 0 || ptr.is_null() {
                        Value::Text(String::new())
                    } else {
                        // SAFETY: SQLite 保证文本缓冲区至少 len 字节且在语句前进前有效；
                        // 这里立即复制为拥有所有权的字符串。
                        let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
                        Value::Text(String::from_utf8_lossy(bytes).into_owned())
                    }
                }
                // NULL / REAL / BLOB：当前查询只读取文本、整数与空值，其余按空值处理。
                _ => Value::Null,
            };
            values.push(value);
        }
        values
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: 语句句柄由 statement() 成功创建，只释放一次。
        unsafe {
            (self.conn.api.finalize)(self.raw);
        }
    }
}

fn transient_destructor() -> Option<unsafe extern "C" fn(*mut c_void)> {
    // SAFETY: SQLITE_TRANSIENT 是 SQLite 约定的哨兵指针值 (-1)，不会被当作函数调用。
    unsafe { std::mem::transmute::<isize, Option<unsafe extern "C" fn(*mut c_void)>>(-1) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-sqlite-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parameter_queries_roundtrip_and_backup_is_consistent() {
        let dir = scratch("roundtrip");
        let db = dir.join("live.db");
        let backup = dir.join("copy.db");
        let conn = Conn::open(&db, OPEN_READ_WRITE | OPEN_CREATE).unwrap();
        conn.busy_timeout(1000).unwrap();
        conn.exec(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, user_id TEXT NOT NULL, deleted_at INTEGER)",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, user_id, deleted_at) VALUES (?1, ?2, ?3)",
            &[Param::Text("s-1"), Param::Text("uid-a"), Param::Null],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, user_id, deleted_at) VALUES (?1, ?2, ?3)",
            &[Param::Text("s'2"), Param::Text("uid-b"), Param::Int(12)],
        )
        .unwrap();
        assert_eq!(
            conn.execute(
                "UPDATE sessions SET user_id = ?1 WHERE id = ?2 AND user_id <> ?1",
                &[Param::Text("uid-c"), Param::Text("s-1")],
            )
            .unwrap(),
            1
        );
        let rows = conn
            .query(
                "SELECT id, user_id, deleted_at FROM sessions ORDER BY id",
                &[],
            )
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].text(), Some("s'2"));
        assert_eq!(rows[0][1].text(), Some("uid-b"));
        assert_eq!(rows[0][2].int(), Some(12));
        assert_eq!(rows[1][0].text(), Some("s-1"));
        assert_eq!(rows[1][1].text(), Some("uid-c"));
        assert_eq!(rows[1][2], Value::Null);

        conn.vacuum_into(&backup).unwrap();
        drop(conn);

        let copy = Conn::open(&backup, OPEN_READ_ONLY).unwrap();
        let rows = copy
            .query("SELECT id, user_id FROM sessions ORDER BY id", &[])
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][1].text(), Some("uid-c"));
        // 打开不存在的只读库不应创建文件。
        assert!(Conn::open(&dir.join("missing.db"), OPEN_READ_ONLY).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
