//! A Store registration belongs to the desktop app, not a CLI profile or login state.
use super::{App, AppEvent};
use crate::{
    core::{
        model::{Edition, PlatformId, PlatformKind},
        platform::PlatformError,
    },
    platforms::codex::desktop::{self, Presence},
};
pub(super) const ID: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);

pub(super) enum Event {
    Scanned(PlatformId, u64, Presence, bool),
    Opened(PlatformId, Result<(), PlatformError>),
}
impl App {
    pub(crate) fn open_codex_desktop(&mut self, id: PlatformId) {
        if !self.workbench.begin_open_codex_desktop(id) {
            return;
        }
        if self
            .queue
            .spawn(move |out| out.send(AppEvent::CodexDesktop(Event::Opened(id, desktop::open()))))
            .is_err()
        {
            self.codex_desktop_event(Event::Opened(id, Err(PlatformError::System)));
        }
    }
    pub(super) fn codex_desktop_event(&mut self, event: Event) {
        match event {
            Event::Scanned(id, r, p, running) => self.workbench.apply_codex_scan(id, r, p, running),
            Event::Opened(id, result) => self.workbench.finish_open_codex_desktop(id, result),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Workbench;
    use crate::app::types::JobResult;
    #[test]
    fn only_fresh_registration_enables_open_and_does_not_mark_cli_installed() {
        let mut w = Workbench::new([ID]);
        let first = w.refresh()[0].request();
        let latest = w.refresh()[0].request();
        w.apply_codex_scan(ID, first, Presence::Found([26, 1, 2, 3]), true);
        assert!(!w.state(ID).unwrap().codex_desktop.found());
        assert!(!w.state(ID).unwrap().codex_running);
        w.apply_codex_scan(ID, latest, Presence::Found([26, 1, 2, 4]), false);
        assert!(!w.state(ID).unwrap().codex_running);
        let mut running = Workbench::new([ID]);
        let request = running.refresh()[0].request();
        running.apply_codex_scan(ID, request, Presence::Found([26, 1, 2, 4]), true);
        assert!(running.state(ID).unwrap().codex_running);
        assert!(!w.begin_open_codex_desktop(ID));
        assert!(
            w.apply(
                ID,
                JobResult::Refreshed {
                    request: latest,
                    installation: Err(PlatformError::NotInstalled),
                    accounts: Ok(Vec::new())
                }
            )
            .is_empty()
        );
        assert!(w.begin_open_codex_desktop(ID));
        assert!(!w.begin_open_codex_desktop(ID));
        w.finish_open_codex_desktop(ID, Err(PlatformError::System));
        let s = w.state(ID).unwrap();
        assert!(!s.codex_desktop_opening && s.accounts.is_empty());
        assert!(matches!(s.install, crate::app::types::InstallView::Missing));
        assert!(!s.codex_running);

        // 请求打开成功时视为已运行，避免马上再切换又提示“先退出”。
        let mut opened = Workbench::new([ID]);
        let request = opened.refresh()[0].request();
        opened.apply_codex_scan(ID, request, Presence::Found([26, 1, 2, 4]), false);
        let _ = opened.apply(
            ID,
            JobResult::Refreshed {
                request,
                installation: Err(PlatformError::NotInstalled),
                accounts: Ok(Vec::new()),
            },
        );
        assert!(opened.begin_open_codex_desktop(ID));
        opened.finish_open_codex_desktop(ID, Ok(()));
        assert!(opened.state(ID).unwrap().codex_running);
    }
}
