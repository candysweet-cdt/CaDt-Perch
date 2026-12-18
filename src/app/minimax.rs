//! MiniMax 的本机安装选择与桌面端入口。UI 只传意图；选文件不会执行它。
use super::{App, AppEvent, types::PlatformState};
use crate::{
    core::{model::PlatformId, platform::PlatformError},
    platforms::minimax,
};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Pick,
    PickDesktop,
    PickCli,
    Reset,
    Open,
}

#[derive(Clone, Debug)]
pub(crate) struct OAuthView {
    pub session: u64,
    pub user_code: Option<String>,
    pub url: Option<String>,
    pub expires_at: Option<std::time::Instant>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Status {
    pub(crate) busy: bool,
    pub(crate) issue: Option<String>,
    pub(crate) running: bool,
    pub(crate) oauth: Option<OAuthView>,
    desktop: Option<minimax::Desktop>,
}

impl Status {
    pub(crate) fn version(&self) -> Option<&str> {
        self.desktop.as_ref().map(|d| d.version.as_str())
    }

    pub(crate) fn oauth(&self) -> Option<&OAuthView> {
        self.oauth.as_ref()
    }
}

pub(super) enum Event {
    Scanned(PlatformId, u64, minimax::DesktopScan),
    Finished(PlatformId, Operation, Result<&'static str, PlatformError>),
    OAuthPrompt(PlatformId, u64, minimax::DevicePrompt),
    OAuthFinished(
        PlatformId,
        u64,
        Result<crate::core::model::Account, minimax::DeviceFlowError>,
    ),
}

impl App {
    pub(crate) fn minimax_action(&mut self, id: PlatformId, action: Operation) {
        if !self.workbench.begin_minimax(id, action) {
            return;
        }
        let desk = self
            .workbench
            .state(id)
            .and_then(|s| s.minimax.desktop.clone());
        // 系统模态选择器须在拥有窗口的线程运行；不拿文件内容，也不在帧里做校验和写入。
        let selected = if let Some(kind) = action.picker() {
            match pick_file(kind) {
                Ok(Some(path)) => Some(path),
                other => {
                    let result = other.map(|_| "已取消，安装位置未更改。");
                    self.workbench.finish_minimax(id, action, result, false);
                    return;
                }
            }
        } else {
            None
        };
        if self
            .queue
            .spawn(move |sink| {
                let result = match action {
                    Operation::Pick | Operation::PickDesktop | Operation::PickCli => selected
                        .as_deref()
                        .ok_or(PlatformError::Unavailable)
                        .and_then(minimax::choose),
                    Operation::Reset => minimax::reset(),
                    Operation::Open => desk
                        .ok_or(PlatformError::NotInstalled)
                        .and_then(|d| d.open())
                        .map(|_| "已请求打开桌面版。账号和区服以客户端为准。"),
                };
                sink.send(AppEvent::MiniMax(Event::Finished(id, action, result)));
            })
            .is_err()
        {
            self.workbench
                .finish_minimax(id, action, Err(PlatformError::System), false);
        }
    }

    pub(super) fn minimax_event(&mut self, event: Event) {
        match event {
            Event::Scanned(id, request, scan) => {
                if let Some(s) = self.workbench.scanning_minimax(id, request) {
                    update_desktop(s, scan);
                }
            }
            Event::Finished(id, action, result) => {
                let refresh = action != Operation::Open && result.is_ok()
                    || action == Operation::Open && result.is_err();
                let commands = self.workbench.finish_minimax(id, action, result, refresh);
                self.dispatch(commands);
            }
            Event::OAuthPrompt(id, session, prompt) => {
                self.workbench.oauth_prompt(id, session, prompt);
            }
            Event::OAuthFinished(id, session, result) => {
                if self
                    .minimax_oauth
                    .get(&id)
                    .is_some_and(|(active, _)| *active == session)
                {
                    self.minimax_oauth.remove(&id);
                }
                let result = result.map_err(|error| error.to_string());
                let commands = self.workbench.oauth_finished(id, session, result);
                self.dispatch(commands);
            }
        }
    }
}

fn update_desktop(s: &mut PlatformState, scan: minimax::DesktopScan) {
    s.minimax.running = scan.running;
    match scan.result {
        Ok(desktop) => {
            s.minimax.issue = None;
            s.minimax.desktop = desktop;
        }
        Err(e) => {
            s.minimax.desktop = None;
            s.minimax.issue = Some(e.to_string());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PickKind {
    Either,
    Desktop,
    Cli,
}

impl Operation {
    fn picker(self) -> Option<PickKind> {
        match self {
            Self::Pick => Some(PickKind::Either),
            Self::PickDesktop => Some(PickKind::Desktop),
            Self::PickCli => Some(PickKind::Cli),
            Self::Open | Self::Reset => None,
        }
    }
}

impl PickKind {
    pub(super) fn accepts(self, path: &std::path::Path) -> bool {
        let Some(name) = path.file_name() else {
            return false;
        };
        let desktop = name.eq_ignore_ascii_case("MiniMax Code.exe");
        let cli = name.eq_ignore_ascii_case("mcode.cmd") || name.eq_ignore_ascii_case("mcode.ps1");
        match self {
            Self::Desktop => desktop,
            Self::Cli => cli,
            Self::Either => desktop || cli,
        }
    }
}

fn pick_file(kind: PickKind) -> Result<Option<PathBuf>, PlatformError> {
    native_picker(
        kind,
        Vec::new(),
        #[cfg(test)]
        None,
    )
}

pub(super) fn native_picker(
    kind: PickKind,
    mut path: Vec<u16>,
    #[cfg(test)] answer: Option<bool>,
) -> Result<Option<PathBuf>, PlatformError> {
    let (title, pattern) = match kind {
        PickKind::Either => (
            "选择 MiniMax Code 程序或 mcode 启动文件",
            "MiniMax Code（桌面或 CLI）\0MiniMax Code.exe;mcode.cmd;mcode.ps1\0\0",
        ),
        PickKind::Desktop => (
            "选择 MiniMax Code 桌面程序",
            "MiniMax Code 桌面程序\0MiniMax Code.exe\0\0",
        ),
        PickKind::Cli => (
            "选择 MiniMax Code CLI 启动文件",
            "MiniMax Code CLI\0mcode.cmd;mcode.ps1\0\0",
        ),
    };
    let filter: Vec<_> = pattern.encode_utf16().collect();
    let title = crate::wide(title);
    path.resize(32768, 0);
    let original = std::env::current_dir().map_err(|_| PlatformError::System)?;
    // SAFETY: 调用方在窗口线程，宽字符串及缓冲区覆盖整个同步调用；取消不返回路径。
    let dialog_error = unsafe {
        let mut spec = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetActiveWindow(),
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_HIDEREADONLY
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        #[cfg(test)]
        if let Some(accept) = answer {
            spec.Flags |= OFN_ENABLEHOOK;
            spec.lpfnHook = Some(super::minimax_picker_tests::answer);
            spec.lCustData = accept as isize;
        }
        (GetOpenFileNameW(&mut spec) == 0).then(|| CommDlgExtendedError())
    };
    // 部分系统上的旧式通用对话框即使指定 OFN_NOCHANGEDIR 也会修改进程工作目录。
    if std::env::current_dir().as_deref().ok() != Some(original.as_path()) {
        std::env::set_current_dir(original).map_err(|_| PlatformError::System)?;
    }
    if let Some(code) = dialog_error {
        if code == 0 {
            return Ok(None);
        }
        return Err(PlatformError::Message(
            "无法选择文件，请重新打开文件选择器。".into(),
        ));
    }
    let end = path
        .iter()
        .position(|c| *c == 0)
        .ok_or(PlatformError::System)?;
    let path = PathBuf::from(OsString::from_wide(&path[..end]));
    if !kind.accepts(&path) {
        return Err(PlatformError::Message(
            "所选文件与此入口不匹配，请重新选择；原设置未改。".into(),
        ));
    }
    Ok(Some(path))
}

#[cfg(test)]
pub(crate) fn stage_fixture(wb: &mut super::Workbench, id: PlatformId, request: u64) {
    update_desktop(
        wb.scanning_minimax(id, request).unwrap(),
        minimax::DesktopScan {
            result: Ok(Some(minimax::Desktop::fixture())),
            running: false,
        },
    );
}
