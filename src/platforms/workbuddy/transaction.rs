//! Auth/marker form one recoverable write. Never close the vendor client or touch its device ID.
use super::{
    identity::identify,
    paths::{Locations, auth_file_name, marker_for},
};
use crate::core::{model::Edition, platform::PlatformError, secret};
use serde::Serialize;
use std::{
    fs,
    io::{self, Read},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};

pub(super) const AUTH_MAX: u64 = 4 * 1024 * 1024;
const MARKER_MAX: u64 = 64 * 1024;
const NONCE_MAX: u64 = 4096;
pub(super) const RECOVERY_FILE: &str = "login-recovery-v2.dpapi";
const LOCK_FILE: &str = "perch-login-v2.lock";

pub(super) fn message(text: &str) -> PlatformError {
    PlatformError::Message(text.into())
}
fn changed() -> PlatformError {
    message("客户端登录文件或迁移位置在操作期间改变，未覆盖新状态。请关闭客户端后刷新。")
}
fn pending() -> PlatformError {
    message(
        "登录文件操作未能确认收尾，栖木保留了加密恢复记录。请关闭客户端并联系支持；不要再次切换或删除记录。",
    )
}

/// Never follow a link, junction, mapped drive or alternate data stream into a directory.
pub(super) fn checked_entry(path: &Path) -> Result<bool, PlatformError> {
    checked_path(path, false, false)
}

pub(super) fn checked_directory(path: &Path) -> bool {
    matches!(checked_path(path, true, false), Ok(true))
}

/// 栖木自有状态目录（`.cadt-perch`）检查：仍要求本地固定盘、无非法组件且目标文件本身
/// 不是符号链接/重解析点，但允许用户主目录等中间父目录存在常见目录联接（如把 `C:\Users`
/// 迁移到 D 盘）或 OneDrive 文件夹重定向，避免在合法迁移的电脑上误拦导入与切号。
pub(super) fn checked_managed_entry(path: &Path) -> Result<bool, PlatformError> {
    checked_path(path, false, true)
}

fn checked_path(
    path: &Path,
    directory: bool,
    allow_reparse_ancestors: bool,
) -> Result<bool, PlatformError> {
    let bad = || message("无法核实操作目标是本机普通文件，已停止。");
    let mut iter = path.components();
    let Some(Component::Prefix(prefix)) = iter.next() else {
        return Err(bad());
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(bad());
    };
    if iter.next() != Some(Component::RootDir) {
        return Err(bad());
    }
    let root = [u16::from(drive), 58, 92, 0];
    // SAFETY: fixed, NUL-terminated drive root. 3 is DRIVE_FIXED.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return Err(bad());
    }
    let mut cursor = PathBuf::from(prefix.as_os_str());
    cursor.push(r"\");
    let mut parts = iter.peekable();
    let mut missing = false;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(bad());
        };
        let name_text = name.to_string_lossy();
        let stem = name_text
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let reserved = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|index| {
                matches!(
                    index,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        if reserved
            || name.encode_wide().any(|v| [0, 58].contains(&v))
            || name_text.ends_with([' ', '.'])
        {
            return Err(bad());
        }
        cursor.push(name);
        if missing {
            continue;
        }
        let is_leaf = parts.peek().is_none();
        match fs::symlink_metadata(&cursor) {
            Ok(meta)
                if (allow_reparse_ancestors && !is_leaf
                    || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
                    && if !is_leaf || directory {
                        meta.is_dir()
                    } else {
                        meta.is_file()
                    } => {}
            Ok(_) => return Err(bad()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => missing = true,
            Err(_) => return Err(bad()),
        }
    }
    Ok(!missing)
}

pub(super) fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, PlatformError> {
    if !checked_entry(path)? {
        return Ok(None);
    }
    let mut out = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut out))
        .map_err(|_| PlatformError::System)?;
    if out.len() as u64 > limit {
        return Err(message("本机登录状态文件过大；未写入。"));
    }
    Ok(Some(out))
}

pub(super) fn remove_owned(path: &Path) -> Result<(), PlatformError> {
    if checked_entry(path)? {
        fs::remove_file(path).map_err(|_| PlatformError::System)?;
    }
    Ok(())
}

/// Per-edition lock shared by all Perch processes. File existence is not the semaphore.
pub(super) fn acquire(loc: &Locations) -> Result<fs::File, PlatformError> {
    let lock = loc.state.join(LOCK_FILE);
    checked_managed_entry(&lock)?;
    let dir = lock.parent().ok_or(PlatformError::System)?;
    fs::create_dir_all(dir).map_err(|_| PlatformError::System)?;
    checked_managed_entry(&lock)?;
    let handle = fs::OpenOptions::new()
        .share_mode(0)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
        .map_err(|_| message("另一栖木实例正在操作，或无法锁定本机目录。请稍后重试。"))?;
    if checked_managed_entry(&loc.state.join(RECOVERY_FILE))? {
        return Err(pending());
    }
    Ok(handle)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Slot {
    Legacy,
    Current,
}

#[derive(PartialEq, Eq, Serialize)]
struct Snapshot {
    auth: Option<Vec<u8>>,
    marker: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
}

#[derive(Serialize)]
struct Recovery<'a> {
    version: u8,
    edition: &'a str,
    slot: Slot,
    before: &'a Snapshot,
    after: &'a Snapshot,
}

struct Files<'a> {
    loc: &'a Locations,
    edition: Edition,
    slot: Slot,
    auth: PathBuf,
    marker: PathBuf,
    nonce: PathBuf,
    established: bool,
}

impl<'a> Files<'a> {
    fn locate(loc: &'a Locations, edition: Edition) -> Result<Self, PlatformError> {
        let file = auth_file_name(edition);
        let data = loc.data_dir(edition);
        let current = data.join("auth").join(file);
        let legacy = loc
            .local
            .join(r"CodeBuddyExtension\Data\Public\auth")
            .join(file);
        let current_auth = checked_entry(&current)?;
        let current_marker = checked_entry(&marker_for(&current))?;
        let migrated = checked_entry(&current.with_file_name(format!("{file}.migrated")))?;
        let legacy_auth = checked_entry(&legacy)?;
        let legacy_marker = checked_entry(&marker_for(&legacy))?;
        if (current_auth || current_marker) && (legacy_auth || legacy_marker) && !migrated {
            return Err(message(
                "新旧目录同时包含登录状态，无法确认实际生效位置，未写入。",
            ));
        }
        let (slot, auth) = if current_auth || current_marker || migrated {
            (Slot::Current, current)
        } else {
            (Slot::Legacy, legacy)
        };
        let marker = marker_for(&auth);
        Ok(Self {
            loc,
            edition,
            slot,
            auth,
            marker,
            nonce: data.join("login-device-nonce"),
            established: current_auth || current_marker || migrated || legacy_auth || legacy_marker,
        })
    }

    fn check_slot(&self) -> Result<(), PlatformError> {
        let located = Self::locate(self.loc, self.edition)?;
        if located.slot != self.slot || located.auth != self.auth || located.nonce != self.nonce {
            return Err(changed());
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<Snapshot, PlatformError> {
        Ok(Snapshot {
            auth: read(&self.auth, AUTH_MAX)?,
            marker: read(&self.marker, MARKER_MAX)?,
            nonce: read(&self.nonce, NONCE_MAX)?,
        })
    }

    /// Compare content immediately before replacing it, including on rollback.
    fn replace(
        &self,
        path: &Path,
        limit: u64,
        expected: Option<&[u8]>,
        wanted: Option<&[u8]>,
    ) -> Result<(), PlatformError> {
        self.check_slot()?;
        if read(path, limit)?.as_deref() != expected {
            return Err(changed());
        }
        if wanted == expected {
            return Ok(());
        }
        match wanted {
            Some(bytes) => secret::write_atomic(path, bytes)?,
            None => remove_owned(path)?,
        }
        Ok(())
    }
}

pub(super) enum Operation<'a> {
    Add,
    Switch {
        key: &'a str,
        auth: &'a [u8],
        nonce: Option<&'a [u8]>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Auth,
    Marker,
    Nonce,
}
impl Part {
    fn index(self) -> usize {
        match self {
            Self::Auth => 0,
            Self::Marker => 1,
            Self::Nonce => 2,
        }
    }
}

/// Caller holds the per-edition lock. Check down-state before snapshot, immediately before each
/// write, and again before spawning. The official process can still race between OS calls;
/// never restore over content it or another program has changed.
pub(super) fn run(
    loc: &Locations,
    edition: Edition,
    operation: Operation<'_>,
    mut stopped: impl FnMut() -> Result<(), PlatformError>,
    save_current: impl FnOnce(&[u8]) -> Result<(), PlatformError>,
    before_write: impl FnOnce(),
    launch: impl FnOnce() -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    stopped()?;
    let files = Files::locate(loc, edition)?;
    let before = files.snapshot()?;
    if !files.established {
        return match operation {
            Operation::Add => {
                stopped()?;
                files.check_slot()?;
                if files.snapshot()? != before {
                    return Err(changed());
                }
                launch()
            }
            Operation::Switch { .. } => Err(message(
                "尚未确认此版本使用的登录文件位置，请先在客户端登录一次，退出后再试。",
            )),
        };
    }
    // 登录文件首次写入前执行（客户端已确认退出）：会话档案留存与备份放这里，失败不阻断切号。
    before_write();
    if before.marker.is_none()
        && let Some(raw) = &before.auth
    {
        let identity = identify(raw, edition)
            .map_err(|_| message("当前登录不完整，无法先保存；请在客户端核对登录或退出。"))?;
        if let Operation::Switch { key, nonce, .. } = operation
            && key == identity.key
        {
            // The saved snapshot must not overwrite current, newer credentials.
            stopped()?;
            files.check_slot()?;
            if files.snapshot()? != before {
                return Err(changed());
            }
            if let Some(target) = nonce.filter(|target| before.nonce.as_deref() != Some(*target)) {
                files.replace(
                    &files.nonce,
                    NONCE_MAX,
                    before.nonce.as_deref(),
                    Some(target),
                )?;
            }
            return launch();
        }
        save_current(raw)?;
    }
    let after = match operation {
        Operation::Add => Snapshot {
            auth: None,
            marker: Some(
                before
                    .marker
                    .clone()
                    .unwrap_or_else(|| b"cadt-perch: awaiting manual login".to_vec()),
            ),
            nonce: before.nonce.clone(),
        },
        Operation::Switch { auth, nonce, .. } => {
            if auth.len() as u64 > AUTH_MAX {
                return Err(message("要切换的快照过大，未写入。"));
            }
            if nonce.is_some_and(|value| value.len() as u64 > NONCE_MAX) {
                return Err(message("设备登录状态文件过大；未写入。"));
            }
            Snapshot {
                auth: Some(auth.to_vec()),
                marker: None,
                // 没有保存过 nonce 时保持现有值不变。
                nonce: nonce.map(<[u8]>::to_vec).or_else(|| before.nonce.clone()),
            }
        }
    };
    // Add pins the migration decision by writing its marker before deleting auth.
    // Switch restores the target account's device nonce first, then auth, then clears the
    // logout marker; rollback always uses the reverse order.
    let steps: Vec<Part> = if matches!(operation, Operation::Add) {
        vec![Part::Marker, Part::Auth]
    } else if after.nonce != before.nonce {
        vec![Part::Nonce, Part::Auth, Part::Marker]
    } else {
        vec![Part::Auth, Part::Marker]
    };
    let recovery = loc.state.join(RECOVERY_FILE);
    let mut progress = [false; 3];
    stopped()?;
    files.check_slot()?;
    if files.snapshot()? != before {
        return Err(changed());
    }
    if before == after {
        return launch();
    }
    if checked_managed_entry(&recovery)? {
        return Err(pending());
    }
    let bytes = serde_json::to_vec(&Recovery {
        version: 2,
        edition: super::paths::state_tag(edition),
        slot: files.slot,
        before: &before,
        after: &after,
    })
    .map_err(|_| PlatformError::System)?;
    secret::write_atomic(&recovery, &secret::protect(&bytes)?)?;

    let change = |part: Part, a: &Snapshot, b: &Snapshot| match part {
        Part::Auth => files.replace(&files.auth, AUTH_MAX, a.auth.as_deref(), b.auth.as_deref()),
        Part::Marker => files.replace(
            &files.marker,
            MARKER_MAX,
            a.marker.as_deref(),
            b.marker.as_deref(),
        ),
        Part::Nonce => files.replace(
            &files.nonce,
            NONCE_MAX,
            a.nonce.as_deref(),
            b.nonce.as_deref(),
        ),
    };
    let check_snapshot = |progress: [bool; 3]| -> Result<(), PlatformError> {
        files.check_slot()?;
        let actual = files.snapshot()?;
        let expected = |part: Part| {
            if progress[part.index()] {
                &after
            } else {
                &before
            }
        };
        if actual.auth != expected(Part::Auth).auth
            || actual.marker != expected(Part::Marker).marker
            || actual.nonce != expected(Part::Nonce).nonce
        {
            return Err(changed());
        }
        Ok(())
    };
    let result = (|| {
        for part in &steps {
            stopped()?;
            check_snapshot(progress)?;
            change(*part, &before, &after)?;
            progress[part.index()] = true;
        }
        stopped()?;
        check_snapshot(progress)?;
        launch()
    })();
    match result {
        Ok(()) => remove_owned(&recovery).map_err(|_| pending()),
        Err(original) => {
            if !progress.iter().any(|step| *step) {
                remove_owned(&recovery).map_err(|_| pending())?;
                return Err(original);
            }
            let rollback = (|| {
                for part in steps.iter().rev() {
                    if progress[part.index()] {
                        stopped()?;
                        check_snapshot(progress)?;
                        change(*part, &after, &before)?;
                        progress[part.index()] = false;
                    }
                }
                check_snapshot(progress)?;
                remove_owned(&recovery)
            })();
            if rollback.is_err() {
                return Err(pending());
            }
            Err(original)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_entry_still_rejects_reserved_names_and_wrong_leaf_types() {
        let dir = std::env::temp_dir().join(format!(
            "cadt-perch-wb-checked-{}",
            crate::core::crypto::hex_lower(&crate::core::crypto::random_bytes(4).unwrap())
        ));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.json");
        fs::write(&file, b"{}").unwrap();

        assert!(checked_managed_entry(&file).unwrap());
        // 叶子本身是目录却当文件检查应拒绝。
        assert!(checked_managed_entry(&dir).is_err());
        // 非法保留名与 ADS 冒号始终拒绝。
        assert!(checked_managed_entry(&dir.join("CON.json")).is_err());
        assert!(checked_managed_entry(&dir.join("state.json:ads")).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
