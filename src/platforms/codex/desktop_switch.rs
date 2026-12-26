//! Codex 桌面账号切换：确认客户端未运行（或关闭后再切），备份当前登录，写回目标 auth.json，
//! 读回校验并启动官方桌面版。失败由 `AccountStore::write_live` 尝试还原原文件。

use super::{
    PlatformError, account_store::AccountStore, auth_json, desktop, desktop_api, project_switch,
};
use crate::core::{clock, process};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// 官方桌面版（MSIX 包 `OpenAI.Codex_*`）的实际主进程名是 Electron 的 `ChatGPT.exe`，
/// 只按 `codex.exe` 匹配关不掉带窗口的主进程，它还会把子进程重新拉起。
const DESKTOP_MAIN: &str = "ChatGPT.exe";
/// 系统沙箱服务常驻 session 0，不随桌面版退出，也不影响凭据写入，不能算作待关闭进程。
const SANDBOX_SERVICE: &str = "codex-windows-sandbox-service.exe";

fn normalized(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', r"\")
        .to_ascii_lowercase()
}

/// 路径是否位于 Codex 桌面版目录：MSIX 包 `…\WindowsApps\OpenAI.Codex_<版本>_…` 或
/// 桌面版运行时目录 `…\AppData\Local\OpenAI\Codex\…`。不含 `OpenAI.CodexPrimaryRuntime`。
fn in_desktop_location(path: &Path) -> bool {
    let path = normalized(path);
    path.contains(r"\windowsapps\openai.codex_") || path.contains(r"\appdata\local\openai\codex\")
}

/// 归属 Codex 的进程：独立 CLI（任意位置的 `codex.exe`；包内 `app\resources\codex.exe` 也在此列）、
/// 桌面版主进程与桌面版目录下的辅助进程。桌面版按完整路径核验，
/// 避免把真正的 ChatGPT 客户端等同名进程误判为 Codex。
fn is_codex_process(image_name: &str, executable: Option<&Path>) -> bool {
    if image_name.eq_ignore_ascii_case("codex.exe") {
        return true;
    }
    if image_name.eq_ignore_ascii_case(SANDBOX_SERVICE) {
        return false;
    }
    executable.is_some_and(in_desktop_location)
}

/// 是否检测到 Codex 桌面/CLI 进程；枚举失败时按运行中处理以避免写入正在运行的客户端。
pub(crate) fn running() -> bool {
    codex_processes().map_or(true, |list| !list.is_empty())
}

fn codex_processes() -> Result<Vec<process::ProcessInfo>, PlatformError> {
    let list = process::list_processes()
        .map_err(|_| PlatformError::Message("无法读取本机进程列表，未切换账号。".into()))?;
    Ok(list
        .into_iter()
        .filter(|process| is_codex_process(&process.image_name, process.executable.as_deref()))
        .collect())
}

/// 去重后的可执行路径，主进程路径排最前：先结束主进程，避免它把 `codex.exe` 等子进程重新拉起。
fn ordered_paths(list: &[process::ProcessInfo]) -> Vec<PathBuf> {
    let mut seen: Vec<(bool, String, PathBuf)> = Vec::new();
    for process in list {
        let Some(path) = process.executable.as_deref() else {
            continue;
        };
        let key = normalized(path);
        let main = process.image_name.eq_ignore_ascii_case(DESKTOP_MAIN);
        if let Some(entry) = seen.iter_mut().find(|(_, existing, _)| *existing == key) {
            entry.0 |= main;
        } else {
            seen.push((main, key, path.to_path_buf()));
        }
    }
    seen.sort_by_key(|(main, _, _)| !*main);
    seen.into_iter().map(|(_, _, path)| path).collect()
}

/// 关闭正在运行的 Codex（先温和请求关闭窗口，超时后按主进程优先结束已核验路径的进程）。
fn close_running() -> Result<(), PlatformError> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let running = codex_processes()?;
        if running.is_empty() {
            return Ok(());
        }
        let paths = ordered_paths(&running);
        if Instant::now() >= deadline {
            for path in &paths {
                let _ = process::post_close(path);
                let _ = process::terminate_verified(path);
            }
            break;
        }
        for path in &paths {
            let _ = process::post_close(path);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // 进程结束是异步的，给收尾留一点余量再复查。
    let settle = Instant::now() + Duration::from_secs(2);
    loop {
        if codex_processes()?.is_empty() {
            return Ok(());
        }
        if Instant::now() >= settle {
            return Err(PlatformError::Message(
                "Codex 未能退出，未切换。请手动完全退出客户端后重试。".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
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
    if !codex_processes()?.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str =
        r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1218.5643.0_x64__2p2nqsd0c76g0";
    const RUNTIME: &str = r"C:\Users\me\AppData\Local\OpenAI\Codex\runtimes";

    fn owned(image: &str, path: Option<&str>) -> bool {
        is_codex_process(image, path.map(Path::new))
    }

    #[test]
    fn matches_desktop_main_process_by_package_path() {
        let main = format!(r"{PACKAGE}\app\ChatGPT.exe");
        assert!(owned("ChatGPT.exe", Some(&main)));
        assert!(owned("chatgpt.exe", Some(&main)));
    }

    #[test]
    fn ignores_other_chatgpt_installs_and_unknown_paths() {
        assert!(!owned(
            "ChatGPT.exe",
            Some(r"C:\Users\me\AppData\Local\Programs\ChatGPT\ChatGPT.exe")
        ));
        assert!(!owned("ChatGPT.exe", None));
    }

    #[test]
    fn matches_package_and_runtime_helpers() {
        for path in [
            format!(r"{PACKAGE}\app\resources\codex.exe"),
            format!(r"{PACKAGE}\app\resources\codex-command-runner.exe"),
            format!(r"{PACKAGE}\app\Skydive.exe"),
            format!(r"{PACKAGE}\app\elevation_service.exe"),
            format!(r"{RUNTIME}\cua_node\1d3d\bin\node.exe"),
            format!(r"{RUNTIME}\cua_node\1d3d\bin\codex-computer-use-swift.exe"),
            r"C:\Users\me\AppData\Local\OpenAI\Codex\bin\24dc\codex-code-mode-host.exe".into(),
        ] {
            assert!(owned("whatever.exe", Some(&path)), "{path}");
        }
    }

    #[test]
    fn matches_standalone_cli_anywhere_but_not_sandbox_service() {
        assert!(owned("codex.exe", Some(r"D:\tools\codex\codex.exe")));
        assert!(owned("Codex.exe", None));
        assert!(!owned(
            SANDBOX_SERVICE,
            Some(&format!(r"{PACKAGE}\app\resources\{SANDBOX_SERVICE}"))
        ));
    }

    #[test]
    fn ignores_unrelated_processes_and_other_openai_packages() {
        assert!(!owned(
            "notepad.exe",
            Some(r"C:\Windows\System32\notepad.exe")
        ));
        assert!(!owned(
            "ChatGPT.exe",
            Some(
                r"C:\Program Files\WindowsApps\OpenAI.CodexPrimaryRuntime.v26-1123-915-0_26.1123.915.0_x64__3k8sg7r9htsxt\app\ChatGPT.exe"
            )
        ));
    }

    #[test]
    fn ordered_paths_dedupes_and_puts_main_first() {
        let list = vec![
            process::ProcessInfo {
                pid: 1,
                image_name: "codex.exe".into(),
                executable: Some(PathBuf::from(format!(r"{PACKAGE}\app\resources\codex.exe"))),
            },
            process::ProcessInfo {
                pid: 2,
                image_name: "ChatGPT.exe".into(),
                executable: Some(PathBuf::from(format!(r"{PACKAGE}\app\ChatGPT.exe"))),
            },
            process::ProcessInfo {
                pid: 3,
                image_name: "chatgpt.exe".into(),
                executable: Some(PathBuf::from(format!(r"{PACKAGE}\app\chatgpt.exe"))),
            },
            process::ProcessInfo {
                pid: 4,
                image_name: "ChatGPT.exe".into(),
                executable: None,
            },
        ];
        let paths = ordered_paths(&list);
        assert_eq!(
            paths,
            vec![
                PathBuf::from(format!(r"{PACKAGE}\app\ChatGPT.exe")),
                PathBuf::from(format!(r"{PACKAGE}\app\resources\codex.exe")),
            ]
        );
    }
}
