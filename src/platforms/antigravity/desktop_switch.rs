//! Antigravity 桌面账号切换：关闭（或要求已退出）桌面客户端，备份当前凭据，写回目标登录并重启。
//! 写回失败会还原原凭据；客户端运行中默认拒绝切换。

use super::{
    PlatformError,
    desktop_credentials::{self, WindowsVault},
    desktop_oauth,
    desktop_store::{self, AccountStore},
};
use crate::core::process;
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// 已安装的 Antigravity 桌面程序候选（官方默认安装位置）。
pub(crate) fn install_exe() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(value) = std::env::var_os(var) {
            let base = PathBuf::from(value);
            candidates.push(
                base.join("Programs")
                    .join("Antigravity")
                    .join("Antigravity.exe"),
            );
            candidates.push(base.join("Antigravity").join("Antigravity.exe"));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

pub(crate) fn desktop_installed() -> bool {
    install_exe().is_some()
}

pub(crate) fn desktop_running() -> bool {
    is_running().unwrap_or(true)
}

fn is_running() -> Result<bool, PlatformError> {
    let list = process::find_by_image("Antigravity.exe")
        .map_err(|_| PlatformError::Message("无法读取本机进程列表，未切换账号。".into()))?;
    Ok(!list.is_empty())
}

fn close_running() -> Result<(), PlatformError> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let list = process::find_by_image("Antigravity.exe")
            .map_err(|_| PlatformError::Message("无法读取本机进程列表，未切换账号。".into()))?;
        if list.is_empty() {
            return Ok(());
        }
        let paths: Vec<PathBuf> = list
            .into_iter()
            .filter_map(|process| process.executable)
            .collect();
        if Instant::now() >= deadline {
            for path in &paths {
                let _ = process::post_close(path);
                let _ = process::terminate_verified(path);
            }
            if is_running()? {
                return Err(PlatformError::Message(
                    "Antigravity 未能退出，未切换。请手动完全退出客户端后重试。".into(),
                ));
            }
            return Ok(());
        }
        for path in &paths {
            let _ = process::post_close(path);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub(crate) fn switch(
    store: &AccountStore,
    id: &str,
    close_first: bool,
) -> Result<(), PlatformError> {
    let (_, mut credentials) = store.read_account(id)?;
    let expiring = desktop_store::token_expiry(&credentials)
        .is_some_and(|at| at <= SystemTime::now() + Duration::from_secs(60));
    if expiring {
        credentials = desktop_oauth::renew(store, id, &credentials)?;
    }
    if is_running()? {
        if !close_first {
            return Err(PlatformError::Message(
                "Antigravity 正在运行。请先退出客户端后重试，或使用「关闭并切换」。".into(),
            ));
        }
        close_running()?;
    }
    // 先保存当前登录的最新快照，再覆盖本机凭据。
    let _ = store.sync_live();
    desktop_credentials::write_live(store.home(), &WindowsVault, &credentials)?;
    store.mark_started(id);
    if let Some(exe) = install_exe() {
        process::launch(&exe, None, None).map_err(|_| {
            PlatformError::Message("已写入登录，但未能打开 Antigravity，请手动启动客户端。".into())
        })?;
    }
    Ok(())
}
