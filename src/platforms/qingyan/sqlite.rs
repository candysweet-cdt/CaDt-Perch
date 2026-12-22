//! 最小 SQLite 只读层：运行时从 System32 加载 Windows 自带的 `winsqlite3.dll`，
//! 仅用于只读查询智谱清言客户端 `Cookies` 数据库；不创建、不写入、不加载 WAL 之外的扩展。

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
const SQLITE_BUSY: c_int = 5;
const SQLITE_LOCKED: c_int = 6;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const OPEN_READ_ONLY: c_int = 0x0000_0001;
#[cfg(test)]
const OPEN_READ_WRITE: c_int = 0x0000_0002;
#[cfg(test)]
const OPEN_CREATE: c_int = 0x0000_0004;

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
type ColumnCount = unsafe extern "C" fn(*mut c_void) -> c_int;
type ColumnType = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ColumnText = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type ColumnBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

struct Api {
    open_v2: OpenV2,
    close_v2: CloseV2,
    busy_timeout: BusyTimeout,
    prepare_v2: PrepareV2,
    step: Step,
    finalize: Finalize,
    column_count: ColumnCount,
    column_type: ColumnType,
    column_text: ColumnText,
    column_bytes: ColumnBytes,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

fn load() -> Option<Api> {
    let name: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
    // SAFETY: 名称是调用期间有效的 NUL 结尾宽字符串；只从 System32 解析，避免被同名 DLL 劫持；
    // 模块句柄由进程持有到退出。
    let module =
        unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    // SAFETY: 符号名均为静态 NUL 结尾 ASCII 字符串，函数原型按 SQLite 公开 C API 声明。
    unsafe {
        Some(Api {
            open_v2: sym(module, b"sqlite3_open_v2\0")?,
            close_v2: sym(module, b"sqlite3_close_v2\0")?,
            busy_timeout: sym(module, b"sqlite3_busy_timeout\0")?,
            prepare_v2: sym(module, b"sqlite3_prepare_v2\0")?,
            step: sym(module, b"sqlite3_step\0")?,
            finalize: sym(module, b"sqlite3_finalize\0")?,
            column_count: sym(module, b"sqlite3_column_count\0")?,
            column_type: sym(module, b"sqlite3_column_type\0")?,
            column_text: sym(module, b"sqlite3_column_text\0")?,
            column_bytes: sym(module, b"sqlite3_column_bytes\0")?,
        })
    }
}

/// # Safety
/// `name` 必须是 NUL 结尾的 ASCII 字节串，`module` 必须是有效模块句柄，
/// `T` 必须是对应导出函数的正确原型。
unsafe fn sym<T: Copy>(module: *mut c_void, name: &'static [u8]) -> Option<T> {
    // SAFETY: 由调用方保证模块句柄与名称有效。
    let proc = unsafe { GetProcAddress(module, name.as_ptr()) }?;
    // SAFETY: FARPROC 与函数指针同宽；调用方保证 T 与符号原型一致。
    Some(unsafe { std::mem::transmute_copy::<_, T>(&proc) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SqlError {
    /// 系统没有可用的 SQLite 运行库。
    Unavailable,
    /// 数据库被其他进程占用。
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

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CookieRow {
    pub host: String,
    pub name: String,
    pub value: String,
    pub encrypted_len: usize,
}

pub(super) struct Conn {
    api: &'static Api,
    db: *mut c_void,
}

impl Conn {
    pub(super) fn open_read_only(path: &Path) -> Result<Self, SqlError> {
        Self::open_with_flags(path, OPEN_READ_ONLY)
    }

    fn open_with_flags(path: &Path, flags: c_int) -> Result<Self, SqlError> {
        let api = api().ok_or(SqlError::Unavailable)?;
        let text = path.to_str().ok_or(SqlError::Failed)?;
        let c_path = CString::new(text).map_err(|_| SqlError::Failed)?;
        let mut db = ptr::null_mut();
        // SAFETY: 路径以 NUL 结尾、输出指针有效；失败时按 SQLite 约定在非空句柄上关闭。
        let code = unsafe { (api.open_v2)(c_path.as_ptr(), &mut db, flags, ptr::null()) };
        if code != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                // SAFETY: db 由 open_v2 返回且非空，只关闭一次。
                unsafe {
                    (api.close_v2)(db);
                }
            }
            return Err(classify(code));
        }
        Ok(Self { api, db })
    }

    /// 测试用：创建合成 Cookie 数据库并执行无参数 SQL（夹具内容由测试代码控制）。
    #[cfg(test)]
    pub(super) fn open_for_test(path: &Path) -> Result<Self, SqlError> {
        Self::open_with_flags(path, OPEN_READ_WRITE | OPEN_CREATE)
    }

    #[cfg(test)]
    pub(super) fn exec_simple(&self, sql: &str) -> Result<(), SqlError> {
        let sql = CString::new(sql).map_err(|_| SqlError::Failed)?;
        let mut raw = ptr::null_mut();
        // SAFETY: SQL 以 NUL 结尾、db 有效；失败时释放可能已分配的语句句柄。
        let code =
            unsafe { (self.api.prepare_v2)(self.db, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
        if code != SQLITE_OK || raw.is_null() {
            if !raw.is_null() {
                // SAFETY: prepare_v2 返回的语句句柄只释放一次。
                unsafe {
                    (self.api.finalize)(raw);
                }
            }
            return Err(classify(code));
        }
        let statement = Statement { api: self.api, raw };
        while statement.step()? {}
        Ok(())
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

    /// 只查询登录需要的四列；查询失败或表结构不符时返回错误，由调用方降级。
    pub(super) fn query_cookie_rows(&self) -> Result<Vec<CookieRow>, SqlError> {
        let sql = CString::new(
            "SELECT host_key, name, value, encrypted_value FROM cookies \
             WHERE name IN ('chatglm_token', 'chatglm_refresh_token')",
        )
        .map_err(|_| SqlError::Failed)?;
        let mut raw = ptr::null_mut();
        // SAFETY: SQL 以 NUL 结尾、db 有效；失败时释放可能已分配的语句句柄。
        let code =
            unsafe { (self.api.prepare_v2)(self.db, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
        if code != SQLITE_OK || raw.is_null() {
            if !raw.is_null() {
                // SAFETY: prepare_v2 返回的语句句柄只释放一次。
                unsafe {
                    (self.api.finalize)(raw);
                }
            }
            return Err(classify(code));
        }
        let statement = Statement { api: self.api, raw };
        let columns = statement.column_count();
        if columns < 4 {
            return Err(SqlError::Failed);
        }
        let mut rows = Vec::new();
        while statement.step()? {
            let host = statement.text(0).unwrap_or_default();
            let name = statement.text(1).unwrap_or_default();
            let value = statement.text(2).unwrap_or_default();
            // 只关心加密列是否有内容；不解密、不复制密文。
            let encrypted_len = statement.bytes(3).max(0) as usize;
            rows.push(CookieRow {
                host,
                name,
                value,
                encrypted_len,
            });
        }
        Ok(rows)
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // SAFETY: db 由 open_read_only 成功返回并仅由本结构持有。
        unsafe {
            (self.api.close_v2)(self.db);
        }
    }
}

struct Statement {
    api: &'static Api,
    raw: *mut c_void,
}

impl Statement {
    fn column_count(&self) -> c_int {
        // SAFETY: 语句句柄有效且尚未 finalize。
        unsafe { (self.api.column_count)(self.raw) }
    }

    /// 前进一行：`true` 表示有结果行。
    fn step(&self) -> Result<bool, SqlError> {
        // SAFETY: 语句句柄有效且尚未结束。
        let code = unsafe { (self.api.step)(self.raw) };
        match code {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            other => Err(classify(other)),
        }
    }

    fn bytes(&self, index: c_int) -> c_int {
        // SAFETY: index 由调用方保证小于列数；语句句柄有效。
        unsafe { (self.api.column_bytes)(self.raw, index) }
    }

    fn text(&self, index: c_int) -> Option<String> {
        // SAFETY: index 由调用方保证小于列数；仅在 step 返回 ROW 后调用。
        let kind = unsafe { (self.api.column_type)(self.raw, index) };
        // 3 = SQLITE_TEXT；其余（NULL/INTEGER/REAL/BLOB）不作为 Cookie 文本读取。
        if kind != 3 {
            return None;
        }
        let len = self.bytes(index);
        // SAFETY: 文本列在语句前进前有效；这里立即复制。
        let ptr = unsafe { (self.api.column_text)(self.raw, index) };
        if len <= 0 || ptr.is_null() {
            return Some(String::new());
        }
        // SAFETY: SQLite 保证文本缓冲区至少 len 字节。
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: 语句句柄由 prepare_v2 成功返回并只释放一次。
        unsafe {
            (self.api.finalize)(self.raw);
        }
    }
}
