//! Codex 桌面账号切换：确认客户端未运行（或关闭后再切），备份当前登录，写回目标 auth.json，
//! 读回校验并启动官方桌面版。失败由 `AccountStore::write_live` 尝试还原原文件。

use super::{
    PlatformError, account_store::AccountStore, auth_json, desktop, desktop_api, project_switch,
};
use crate::core::{clock, process};
use std::time::{Duration, Instant, SystemTime};

/// 是否检测到 Codex 桌面/CLI 进程；枚举失败时按运行中处理以避免写入正在运行的客户端。
pub(crate) fn running() -> bool {
    codex_processes().unwrap_or(true)
}

fn codex_processes() -> Result<bool, PlatformError> {
    for image in ["Codex.exe", "codex.exe"] {
        let list = process::find_by_image(image)
            .map_err(|_| PlatformError::Message("无法读取本机进程列表，未切换账号。".into()))?;
        if !list.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 关闭正在运行的 Codex（先温和请求关闭，超时后结束已核验路径的进程）。
fn close_running() -> Result<(), PlatformError> {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let mut paths = Vec::new();
        for image in ["Codex.exe", "codex.exe"] {
            if let Ok(list) = process::find_by_image(image) {
                for process in list {
                    if let Some(path) = process.executable
                        && !paths.iter().any(|existing: &std::path::PathBuf| {
                            existing
                                .to_string_lossy()
                                .eq_ignore_ascii_case(&path.to_string_lossy())
                        })
                    {
                        paths.push(path);
                    }
                }
            }
        }
        if paths.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let mut still_running = false;
            for path in &paths {
                let _ = process::post_close(path);
                if !process::terminate_verified(path).unwrap_or(false) {
                    still_running = true;
                }
            }
            if still_running {
                return Err(PlatformError::Message(
                    "Codex 未能退出，未切换。请手动完全退出客户端后重试。".into(),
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

fn expired_soon(identity: &auth_json::Identity) -> bool {
    identity
        .exp
        .is_some_and(|exp| exp <= clock::unix_secs(SystemTime::now()).saturating_add(60))
}

pub(crate) fn switch(
    store: &AccountStore,
    id: &str,
    close_first: bool,
    preserve_sessions: bool,
) -> Result<(), PlatformError> {
    let (_, identity, mut auth) = store.read_account(id)?;
    if expired_soon(&identity) {
        desktop_api::refresh(store, id, &mut auth)?;
    }
    if codex_processes()? {
        if !close_first {
            return Err(PlatformError::Message(
                "Codex 正在运行。请先退出客户端后重试，或使用「关闭并切换」。".into(),
            ));
        }
        close_running()?;
    }
    // 先保存当前登录的最新快照（含客户端可能刷新过的令牌），再覆盖本机文件。
    let _ = store.sync_live();
    let source_auth = store.live_auth().ok().flatten().map(|(auth, _)| auth);
    store.write_live(&auth)?;
    if preserve_sessions {
        // 会话保留是增强项：状态文件缺失、格式变化或写入失败都只降级为普通切号，不阻断登录切换。
        let _ = project_switch::preserve_before_switch(
            &store.codex_home(),
            &store.state_root(),
            source_auth.as_ref(),
            &auth,
        );
    }
    store.mark_started(id);
    if desktop::detect().found() {
        desktop::open().map_err(|_| {
            PlatformError::Message("已写入登录，但未能打开 Codex 桌面版，请从开始菜单打开。".into())
        })?;
    }
    Ok(())
}
