//! 纯状态机：按稳定账号 ID 管理选择、忙碌、过期响应与提示；不做 I/O、不依赖 Win32。
//! 语义动作返回需要执行的后台命令；[`Workbench::apply`] 消费结果并给出后续命令。

use super::types::{BusyKind, Command, GlobalBusy, Notice, NoticeKind, PlatformState};
use crate::core::model::{Edition, PlatformId, PlatformKind};
use std::collections::BTreeMap;

mod apply;

const MAX_LABEL_CHARS: usize = 80;
const LABEL_ERROR: &str = "别名应为 1–80 个字符。";
const SPAWN_ERROR: &str = "后台任务没有启动，请稍后重试。";

pub struct Workbench {
    platforms: BTreeMap<PlatformId, PlatformState>,
    active: PlatformId,
    next_request: u64,
}

impl Workbench {
    pub fn new(ids: impl IntoIterator<Item = PlatformId>) -> Self {
        let mut platforms = BTreeMap::new();
        let mut first = None;
        for id in ids {
            if first.is_none() {
                first = Some(id);
            }
            platforms.entry(id).or_default();
        }
        Self {
            active: first.unwrap_or(PlatformId::new(PlatformKind::WorkBuddy, Edition::China)),
            platforms,
            next_request: 0,
        }
    }

    pub fn platform_ids(&self) -> impl Iterator<Item = PlatformId> + '_ {
        self.platforms.keys().copied()
    }

    pub fn active(&self) -> PlatformId {
        self.active
    }

    pub fn state(&self, platform: PlatformId) -> Option<&PlatformState> {
        self.platforms.get(&platform)
    }

    pub fn active_state(&self) -> Option<&PlatformState> {
        self.platforms.get(&self.active)
    }

    fn advance(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    /// 切换侧栏平台；首次进入某平台时自动发起一次列表刷新。
    pub fn select_platform(&mut self, platform: PlatformId) -> Vec<Command> {
        if !self.platforms.contains_key(&platform) {
            return Vec::new();
        }
        self.active = platform;
        let needs_refresh = self
            .platforms
            .get(&platform)
            .is_some_and(|state| state.list_request == 0 && !state.accounts_loading);
        if needs_refresh {
            self.refresh_platform(platform)
        } else {
            Vec::new()
        }
    }

    fn refresh_platform(&mut self, platform: PlatformId) -> Vec<Command> {
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.list_request = request;
        state.accounts_loading = true;
        state.accounts_error = None;
        vec![Command::Refresh { platform, request }]
    }

    /// 刷新当前平台的账号列表；结果到达后会自动查询每个账号的积分与签到状态。
    pub fn refresh(&mut self) -> Vec<Command> {
        self.refresh_platform(self.active)
    }

    /// 选择账号（稳定 ID）；传入不存在的 ID 时保持原选择，返回是否发生变化。
    pub fn select_account(&mut self, account_id: Option<&str>) -> bool {
        let Some(state) = self.platforms.get_mut(&self.active) else {
            return false;
        };
        let next = account_id
            .filter(|id| state.accounts.iter().any(|account| account.id == *id))
            .map(str::to_string);
        if account_id.is_some() && next.is_none() {
            return false;
        }
        if state.selected == next {
            return false;
        }
        state.selected = next;
        true
    }

    fn begin_account_op(
        &mut self,
        account_id: &str,
        kind: BusyKind,
        make: impl FnOnce(PlatformId, u64, &str) -> Command,
    ) -> Vec<Command> {
        let platform = self.active;
        {
            let Some(state) = self.platforms.get(&platform) else {
                return Vec::new();
            };
            if state.global_busy.is_some() || state.busy.contains_key(account_id) {
                return Vec::new();
            }
            if !state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
            {
                return Vec::new();
            }
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.busy.insert(account_id.to_string(), kind);
        state.op_requests.insert(account_id.to_string(), request);
        state.notice = None;
        vec![make(platform, request, account_id)]
    }

    pub fn switch_account(&mut self, account_id: &str) -> Vec<Command> {
        let commands =
            self.begin_account_op(account_id, BusyKind::Switching, |platform, request, id| {
                Command::Switch {
                    platform,
                    request,
                    account_id: id.to_string(),
                }
            });
        // 仅响应发起时的选择；异步回执不能再抢走用户后来选中的行。
        if !commands.is_empty() {
            self.select_account(Some(account_id));
        }
        commands
    }

    pub fn claim_daily(&mut self, account_id: &str) -> Vec<Command> {
        self.begin_account_op(account_id, BusyKind::Claiming, |platform, request, id| {
            Command::Claim {
                platform,
                request,
                account_id: id.to_string(),
            }
        })
    }

    pub fn remove_account(&mut self, account_id: &str) -> Vec<Command> {
        self.begin_account_op(account_id, BusyKind::Removing, |platform, request, id| {
            Command::Remove {
                platform,
                request,
                account_id: id.to_string(),
            }
        })
    }

    pub fn rename_account(&mut self, account_id: &str, label: &str) -> Vec<Command> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
            let platform = self.active;
            if let Some(state) = self.platforms.get_mut(&platform) {
                state.notice = Some(Notice {
                    kind: NoticeKind::Warning,
                    text: LABEL_ERROR.into(),
                });
            }
            return Vec::new();
        }
        self.begin_account_op(account_id, BusyKind::Renaming, |platform, request, id| {
            Command::Rename {
                platform,
                request,
                account_id: id.to_string(),
                label: label.to_string(),
            }
        })
    }

    fn begin_global_op(
        &mut self,
        busy: GlobalBusy,
        make: impl FnOnce(PlatformId, u64) -> Command,
    ) -> Vec<Command> {
        let platform = self.active;
        {
            let Some(state) = self.platforms.get(&platform) else {
                return Vec::new();
            };
            if state.global_busy.is_some() || !state.busy.is_empty() {
                return Vec::new();
            }
        }
        let request = self.advance();
        let Some(state) = self.platforms.get_mut(&platform) else {
            return Vec::new();
        };
        state.global_busy = Some(busy);
        state.global_request = request;
        state.notice = None;
        vec![make(platform, request)]
    }

    /// 导入客户端当前登录（显式重新绑定已解绑账号）。
    pub fn import_current(&mut self) -> Vec<Command> {
        self.begin_global_op(GlobalBusy::Importing, |platform, request| {
            Command::ImportCurrent { platform, request }
        })
    }

    /// 添加账号：等待用户在客户端完成登录后再导入。
    pub fn add_account(&mut self) -> Vec<Command> {
        self.begin_global_op(GlobalBusy::Adding, |platform, request| {
            Command::AddAccount { platform, request }
        })
    }

    fn start_status(&mut self, platform: PlatformId, account_id: &str) -> Option<Command> {
        {
            let state = self.platforms.get(&platform)?;
            if state.global_busy.is_some() || state.busy.contains_key(account_id) {
                return None;
            }
            if !state
                .accounts
                .iter()
                .any(|account| account.id == account_id)
            {
                return None;
            }
        }
        let request = self.advance();
        let state = self.platforms.get_mut(&platform)?;
        state
            .status_requests
            .insert(account_id.to_string(), request);
        state
            .statuses
            .entry(account_id.to_string())
            .or_default()
            .loading = true;
        Some(Command::Status {
            platform,
            request,
            account_id: account_id.to_string(),
        })
    }
}

#[cfg(test)]
mod tests;
