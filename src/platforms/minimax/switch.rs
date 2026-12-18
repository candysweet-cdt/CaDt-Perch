//! 桌面登录快照切换：每区服文件锁、加密恢复记录、写回读回校验、失败还原。
//! 不刷新令牌、不碰 CLI 独立配置；客户端运行中拒绝写入（除非用户确认“关闭并切换”）。

use super::{
    PlatformError,
    auth::{self, Live},
    desktop_store::{DesktopStore, Snapshot},
    paths::{local_entry, local_file, read_small},
};
use crate::core::{crypto, process, secret};
use serde::{Deserialize, Serialize};
use std::{fs, os::windows::fs::OpenOptionsExt, path::Path, time::Duration};

const LOCK_FILE: &str = "switch.lock";
const RECOVERY_FILE: &str = "switch-recovery-v1.dpapi";
const RECOVERY_LIMIT: u64 = 256 * 1024;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(8);

fn pending() -> PlatformError {
    PlatformError::Message(
        "上一次登录切换没有确认收尾，栖木保留了加密恢复记录。请不要再次切换或删除记录，并联系支持。".into(),
    )
}

fn changed() -> PlatformError {
    PlatformError::Message("桌面登录文件在操作期间改变，未写入。请退出客户端后刷新重试。".into())
}

fn running() -> PlatformError {
    PlatformError::Message(
        "MiniMax Code 正在运行。请退出客户端后重试，或使用「关闭并切换」。".into(),
    )
}

/// 每区服独占锁；同一时间只有一个栖木操作在改该区服的桌面登录。
pub(super) fn acquire(store: &DesktopStore) -> Result<fs::File, PlatformError> {
    let root = store.root();
    if !root.exists() {
        fs::create_dir_all(root).map_err(|_| PlatformError::System)?;
    }
    if !local_entry(root, true)? {
        return Err(PlatformError::Message(
            "桌面账号库目录不是本机普通目录，已停止。".into(),
        ));
    }
    let lock = root.join(LOCK_FILE);
    let _ = local_file(&lock)?;
    let handle = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(&lock)
        .map_err(|_| {
            PlatformError::Message("另一栖木操作正在进行，或无法锁定本机目录。请稍后重试。".into())
        })?;
    if local_file(&root.join(RECOVERY_FILE))? {
        return Err(pending());
    }
    Ok(handle)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Files {
    auth: Option<String>,
    state: Option<String>,
}

impl Files {
    fn from_live(live: Option<&Live>) -> Self {
        Self {
            auth: live.map(|l| crypto::base64_encode(&l.auth_bytes)),
            state: live.map(|l| crypto::base64_encode(&l.state_bytes)),
        }
    }

    fn from_target(target: &Snapshot) -> Self {
        Self {
            auth: Some(crypto::base64_encode(&target.auth_bytes)),
            state: Some(crypto::base64_encode(&target.state_bytes)),
        }
    }

    #[allow(clippy::type_complexity)]
    fn bytes(&self) -> Result<(Option<Vec<u8>>, Option<Vec<u8>>), PlatformError> {
        let decode = |value: &Option<String>| -> Result<Option<Vec<u8>>, PlatformError> {
            match value {
                Some(text) => crypto::base64_decode(text)
                    .map(Some)
                    .ok_or(PlatformError::System),
                None => Ok(None),
            }
        };
        Ok((decode(&self.auth)?, decode(&self.state)?))
    }
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    version: u8,
    region: String,
    before: Files,
    after: Files,
}

fn write_state(dir: &Path, files: &Files) -> Result<(), PlatformError> {
    let (auth_bytes, state_bytes) = files.bytes()?;
    match (auth_bytes, state_bytes) {
        (Some(auth), Some(state)) => auth::write_files(dir, &auth, &state),
        (None, None) => {
            remove_owned(&dir.join("auth.json"))?;
            remove_owned(&dir.join("auth-state.json"))
        }
        _ => Err(PlatformError::Message(
            "登录文件不完整，未写入。请先在官方客户端重新登录。".into(),
        )),
    }
}

fn remove_owned(path: &Path) -> Result<(), PlatformError> {
    if local_file(path)? {
        fs::remove_file(path).map_err(|_| PlatformError::System)?;
    }
    Ok(())
}

fn write_recovery(
    path: &Path,
    region: &str,
    before: &Files,
    after: &Files,
) -> Result<(), PlatformError> {
    let doc = Recovery {
        version: 1,
        region: region.to_owned(),
        before: before.clone(),
        after: after.clone(),
    };
    let plain = serde_json::to_vec(&doc).map_err(|_| PlatformError::System)?;
    let cipher = secret::protect(&plain)?;
    if cipher.len() as u64 > RECOVERY_LIMIT {
        return Err(PlatformError::System);
    }
    Ok(secret::write_atomic(path, &cipher)?)
}

/// 校验恢复记录仍是本次写入的内容，防止覆盖其他操作。
fn recovery_matches(
    path: &Path,
    region: &str,
    before: &Files,
    after: &Files,
) -> Result<bool, PlatformError> {
    if !local_file(path)? {
        return Ok(false);
    }
    let cipher = read_small(path, RECOVERY_LIMIT)?;
    let plain = secret::unprotect(&cipher).map_err(|_| pending())?;
    let doc: Recovery = serde_json::from_slice(&plain).map_err(|_| pending())?;
    Ok(doc.version == 1 && doc.region == region && &doc.before == before && &doc.after == after)
}

fn verify_live(store: &DesktopStore, target: &Snapshot) -> Result<(), PlatformError> {
    let live = auth::read_live(&store.home, store.edition)?.ok_or(PlatformError::System)?;
    if live.login_epoch != target.login_epoch {
        return Err(PlatformError::System);
    }
    Ok(())
}

/// 写回目标快照并拉起客户端。调用方持有文件锁。
/// `stopped` 在写前、写后、启动前反复确认客户端未运行；`save_current` 在覆盖前收录当前登录。
pub(super) fn run(
    store: &DesktopStore,
    target: &Snapshot,
    mut stopped: impl FnMut() -> Result<(), PlatformError>,
    save_current: impl FnOnce(&Live) -> Result<(), PlatformError>,
    launch: impl FnOnce() -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    stopped()?;
    let before_live = auth::read_live(&store.home, store.edition)?;
    if before_live
        .as_ref()
        .is_some_and(|live| live.login_epoch == target.login_epoch)
    {
        // 同一个登录链：保留客户端/快照里较新的令牌，不拿旧快照覆盖当前登录。
        stopped()?;
        return launch();
    }
    if let Some(live) = &before_live {
        save_current(live)?;
    }
    let before = Files::from_live(before_live.as_ref());
    let after = Files::from_target(target);
    let recovery = store.root().join(RECOVERY_FILE);
    if local_file(&recovery)? {
        return Err(pending());
    }
    let dir = auth::live_dir(&store.home, store.edition);
    write_recovery(&recovery, auth::region(store.edition), &before, &after)?;

    let result = (|| {
        stopped()?;
        if auth::read_live(&store.home, store.edition)?.map(|l| Files::from_live(Some(&l)))
            != Some(before.clone())
        {
            return Err(changed());
        }
        write_state(&dir, &after)?;
        verify_live(store, target)?;
        stopped()?;
        launch()
    })();
    match result {
        Ok(()) => {
            if let Err(error) = fs::remove_file(&recovery)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(pending());
            }
            Ok(())
        }
        Err(original) => {
            let rollback = (|| {
                if !recovery_matches(&recovery, auth::region(store.edition), &before, &after)? {
                    return Err(pending());
                }
                write_state(&dir, &before)?;
                remove_owned(&recovery)
            })();
            if rollback.is_err() {
                return Err(pending());
            }
            Err(original)
        }
    }
}

/// 温和关闭已核验的 MiniMax Code（投递 WM_CLOSE 并等待）；超时后仅在用户已确认「关闭并切换」
/// 的前提下结束同一可执行路径的残留进程；仍有残留则报错，不继续写文件。
pub(super) fn close_processes(executable: &Path) -> Result<(), PlatformError> {
    if process::find_by_executable(executable)?.is_empty() {
        return Ok(());
    }
    let _ = process::post_close(executable)?;
    if process::wait_exit(executable, CLOSE_TIMEOUT)? {
        return Ok(());
    }
    let closed = process::terminate_verified(executable)?;
    if closed {
        Ok(())
    } else {
        Err(PlatformError::Message(
            "MiniMax Code 未能退出，未切换。请手动完全退出客户端后重试。".into(),
        ))
    }
}
