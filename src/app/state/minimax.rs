//! 安装位置为本机共享；账号、配置、提示和请求号仍按区服隔离。
use super::{Command, Notice, NoticeKind, PlatformId, PlatformKind, PlatformState, Workbench};
use crate::{
    app::{
        minimax::{OAuthView, Operation},
        types::BusyKind,
    },
    core::platform::PlatformError,
};
use std::time::{Duration, Instant};

impl Workbench {
    pub(crate) fn minimax_ready(&self) -> bool {
        self.active.kind == PlatformKind::MiniMax
            && self
                .platforms
                .iter()
                .filter(|(id, _)| id.kind == PlatformKind::MiniMax)
                .all(|(_, s)| {
                    !s.accounts_loading
                        && !s.minimax.busy
                        && s.minimax.oauth.is_none()
                        && s.busy.is_empty()
                        && s.global_busy.is_none()
                })
    }

    pub(in crate::app) fn begin_minimax(&mut self, id: PlatformId, action: Operation) -> bool {
        if id != self.active || !self.minimax_ready() {
            return false;
        }
        if action == Operation::Open
            && self
                .active_state()
                .and_then(|s| s.minimax.version())
                .is_none()
        {
            return false;
        }
        for (key, state) in &mut self.platforms {
            if key.kind == PlatformKind::MiniMax {
                state.minimax.busy = true;
                if *key == id {
                    state.notice = None;
                }
            }
        }
        true
    }

    pub(in crate::app) fn scanning_minimax(
        &mut self,
        id: PlatformId,
        request: u64,
    ) -> Option<&mut PlatformState> {
        self.platforms.get_mut(&id).filter(|s| {
            id.kind == PlatformKind::MiniMax && s.accounts_loading && s.list_request == request
        })
    }

    pub(in crate::app) fn finish_minimax(
        &mut self,
        id: PlatformId,
        action: Operation,
        result: Result<&'static str, PlatformError>,
        refresh: bool,
    ) -> Vec<Command> {
        if id.kind != PlatformKind::MiniMax
            || !self.platforms.get(&id).is_some_and(|s| s.minimax.busy)
        {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for (key, state) in &mut self.platforms {
            if key.kind != PlatformKind::MiniMax {
                continue;
            }
            state.minimax.busy = false;
            if refresh
                && (action != Operation::Open || *key == id)
                && (state.list_request != 0 || *key == id)
            {
                targets.push(*key);
                state.notice = None;
            }
            if *key == id {
                state.notice = Some(match &result {
                    Ok(message) => Notice {
                        kind: NoticeKind::Info,
                        text: (*message).into(),
                    },
                    Err(e) => Notice {
                        kind: NoticeKind::Warning,
                        text: e.to_string(),
                    },
                });
            }
        }
        targets
            .into_iter()
            .flat_map(|target| self.refresh_platform(target))
            .collect()
    }

    /// 开始一次设备码添加账号；模态框与忙碌判断都以此为唯一来源。
    pub(in crate::app) fn begin_oauth(&mut self, id: PlatformId, session: u64) -> bool {
        if id != self.active {
            return false;
        }
        let Some(state) = self.platforms.get_mut(&id) else {
            return false;
        };
        if state.minimax.oauth.is_some()
            || state.minimax.busy
            || state.global_busy.is_some()
            || !state.busy.is_empty()
            || state.accounts_loading
            || state.minimax.version().is_none()
        {
            return false;
        }
        state.minimax.oauth = Some(OAuthView {
            session,
            user_code: None,
            url: None,
            expires_at: None,
        });
        state.notice = None;
        true
    }

    pub(in crate::app) fn oauth_prompt(
        &mut self,
        id: PlatformId,
        session: u64,
        prompt: crate::platforms::minimax::DevicePrompt,
    ) {
        let Some(state) = self.platforms.get_mut(&id) else {
            return;
        };
        let Some(view) = state.minimax.oauth.as_mut() else {
            return;
        };
        if view.session != session {
            return;
        }
        view.user_code = Some(prompt.user_code);
        view.url = Some(prompt.url);
        view.expires_at = Some(Instant::now() + Duration::from_secs(prompt.expires_in));
    }

    pub(in crate::app) fn oauth_finished(
        &mut self,
        id: PlatformId,
        session: u64,
        result: Result<crate::core::model::Account, String>,
    ) -> Vec<Command> {
        let Some(state) = self.platforms.get_mut(&id) else {
            return Vec::new();
        };
        if state
            .minimax
            .oauth
            .as_ref()
            .is_none_or(|view| view.session != session)
        {
            return Vec::new();
        }
        state.minimax.oauth = None;
        match result {
            Ok(account) => {
                let label = account.label.trim();
                let name = if label.is_empty() { "未命名" } else { label };
                state.notice = Some(Notice {
                    kind: NoticeKind::Success,
                    text: format!(
                        "已添加账号「{name}」。桌面登录未切换，选择「切换并启动」后生效。"
                    ),
                });
                self.refresh_platform(id)
            }
            Err(message) => {
                let text = if message.is_empty() {
                    "添加账号未完成。".to_string()
                } else {
                    format!("添加账号未完成：{message}")
                };
                state.notice = Some(Notice {
                    kind: if message.contains("已取消") {
                        NoticeKind::Info
                    } else {
                        NoticeKind::Danger
                    },
                    text,
                });
                Vec::new()
            }
        }
    }

    pub(in crate::app) fn cancel_oauth(&mut self, id: PlatformId) {
        let Some(state) = self.platforms.get_mut(&id) else {
            return;
        };
        if state.minimax.oauth.take().is_some() {
            state.notice = Some(Notice {
                kind: NoticeKind::Info,
                text: "已取消添加账号。".into(),
            });
        }
    }

    /// 桌面账号在运行时，经用户确认后先关闭客户端再切换并重新拉起。
    pub(crate) fn close_and_switch_account(&mut self, account_id: &str) -> Vec<Command> {
        let commands =
            self.begin_account_op(account_id, BusyKind::Switching, |platform, request, id| {
                Command::SwitchClose {
                    platform,
                    request,
                    account_id: id.to_string(),
                }
            });
        if !commands.is_empty() {
            self.select_account(Some(account_id));
        }
        commands
    }
}

#[cfg(test)]
impl Workbench {
    /// 测试夹具：只修改界面所见的运行状态，不接触真实进程。
    pub(crate) fn test_set_minimax_running(&mut self, id: PlatformId, running: bool) {
        if let Some(state) = self.platforms.get_mut(&id) {
            state.minimax.running = running;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::Edition;
    #[test]
    fn stale_results_and_cross_region_edits_are_guarded() {
        let cn = PlatformId::new(PlatformKind::MiniMax, Edition::China);
        let en = PlatformId::new(PlatformKind::MiniMax, Edition::International);
        let mut wb = Workbench::new([cn, en]);
        assert!(!wb.begin_minimax(en, Operation::Pick));
        assert!(!wb.begin_minimax(cn, Operation::Open));
        assert!(wb.begin_minimax(cn, Operation::Pick));
        assert!(!wb.begin_minimax(cn, Operation::Reset));
        wb.select_platform(en);
        let requests = wb.finish_minimax(cn, Operation::Pick, Ok("已保存"), true);
        assert_eq!(requests.len(), 2);
        assert_eq!(wb.active(), en);
        assert!(wb.state(en).unwrap().notice.is_none());
        assert_eq!(
            wb.state(cn).unwrap().notice.as_ref().unwrap().text,
            "已保存"
        );
        let current = wb.state(cn).unwrap().list_request;
        assert!(wb.scanning_minimax(cn, current - 1).is_none());
        assert!(wb.scanning_minimax(cn, current).is_some());
        assert!(!wb.minimax_ready());
    }
}
