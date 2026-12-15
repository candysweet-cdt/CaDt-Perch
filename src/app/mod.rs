//! 应用层：纯状态机（`state.rs`）与后台任务控制器（本文件）。
//! UI 线程只读状态、发语义动作；阻塞的平台/网络/文件操作都在后台线程执行。

#![allow(dead_code)]

pub mod state;
pub mod types;

pub use state::Workbench;
use types::{Command, JobResult, PlatformEvent};

use crate::{
    core::{
        jobs::{JobQueue, JobSender},
        model::{Edition, PlatformId, PlatformKind},
        platform::{Platform, PlatformError},
    },
    platforms::{
        antigravity::Antigravity, codex::Codex, minimax::MiniMax, qoder::Qoder,
        workbuddy::WorkBuddy, zcode::ZCode,
    },
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use windows_sys::Win32::Foundation::HWND;

/// 后台线程共享的平台实例；同一平台的命令由一个互斥锁串行执行。
pub type SharedPlatform = Arc<Mutex<Box<dyn Platform + Send>>>;

/// WorkBuddy 保持原有顺序，并按已验证能力注册其他区服。
pub const PLATFORMS: [PlatformId; 8] = [
    PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
    PlatformId::new(PlatformKind::WorkBuddy, Edition::International),
    PlatformId::new(PlatformKind::ZCode, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::International),
    PlatformId::new(PlatformKind::MiniMax, Edition::China),
    PlatformId::new(PlatformKind::Antigravity, Edition::International),
    PlatformId::new(PlatformKind::Codex, Edition::International),
];

/// 应用控制器：持有状态机、平台实例与后台任务队列；只在主线程调用。
pub struct App {
    workbench: Workbench,
    platforms: BTreeMap<PlatformId, SharedPlatform>,
    queue: JobQueue<PlatformEvent>,
}

impl App {
    pub fn new() -> Result<Self, PlatformError> {
        let mut platforms = BTreeMap::new();
        for id in PLATFORMS {
            let platform: Box<dyn Platform + Send> = match id.kind {
                PlatformKind::WorkBuddy => Box::new(WorkBuddy::new(id.edition)?),
                PlatformKind::ZCode if id.edition == Edition::China => {
                    Box::new(ZCode::new(id.edition))
                }
                PlatformKind::Qoder => Box::new(Qoder::new(id.edition)?),
                PlatformKind::MiniMax if id.edition == Edition::China => {
                    Box::new(MiniMax::new(id.edition)?)
                }
                PlatformKind::Codex if id.edition == Edition::International => {
                    Box::new(Codex::new(id.edition)?)
                }
                PlatformKind::Antigravity if id.edition == Edition::International => {
                    Box::new(Antigravity::new(id.edition)?)
                }
                _ => return Err(PlatformError::Unavailable),
            };
            platforms.insert(id, Arc::new(Mutex::new(platform)));
        }
        Ok(Self {
            workbench: Workbench::new(PLATFORMS),
            platforms,
            queue: JobQueue::new(),
        })
    }

    pub fn workbench(&self) -> &Workbench {
        &self.workbench
    }

    /// 绑定窗口并开始首次刷新（窗口创建后由主线程调用）。
    pub fn attach(&mut self, hwnd: HWND) {
        self.queue.attach(hwnd);
        let commands = self.workbench.refresh();
        self.dispatch(commands);
    }

    /// 窗口销毁前调用：之后后台结果不再投递消息。
    pub fn detach(&mut self) {
        self.queue.detach();
    }

    /// 主线程在 `WM_JOB_READY` 中调用：取走全部后台结果并派发后续命令。
    /// 返回是否有结果被处理（供界面决定是否重绘）。
    pub fn drain(&mut self) -> bool {
        let events = self.queue.drain();
        if events.is_empty() {
            return false;
        }
        for event in events {
            let followups = self.workbench.apply(event.platform, event.result);
            self.dispatch(followups);
        }
        true
    }

    pub fn select_platform(&mut self, platform: PlatformId) {
        let commands = self.workbench.select_platform(platform);
        self.dispatch(commands);
    }

    pub fn refresh(&mut self) {
        let commands = self.workbench.refresh();
        self.dispatch(commands);
    }

    pub fn select_account(&mut self, account_id: Option<&str>) -> bool {
        self.workbench.select_account(account_id)
    }

    pub fn switch_account(&mut self, account_id: &str) {
        let commands = self.workbench.switch_account(account_id);
        self.dispatch(commands);
    }

    pub fn claim_daily(&mut self, account_id: &str) {
        let commands = self.workbench.claim_daily(account_id);
        self.dispatch(commands);
    }

    pub fn remove_account(&mut self, account_id: &str) {
        let commands = self.workbench.remove_account(account_id);
        self.dispatch(commands);
    }

    pub fn rename_account(&mut self, account_id: &str, label: &str) {
        let commands = self.workbench.rename_account(account_id, label);
        self.dispatch(commands);
    }

    pub fn import_current(&mut self) {
        let commands = self.workbench.import_current();
        self.dispatch(commands);
    }

    pub fn add_account(&mut self) {
        let commands = self.workbench.add_account();
        self.dispatch(commands);
    }

    fn dispatch(&mut self, commands: Vec<Command>) {
        for command in commands {
            let platform_id = command.platform();
            let Some(platform) = self.platforms.get(&platform_id).cloned() else {
                self.workbench.abort_command(&command);
                continue;
            };
            let job = command.clone();
            let spawned = self.queue.spawn(move |sender: JobSender<PlatformEvent>| {
                let result = run_command(&platform, &job);
                sender.send(PlatformEvent {
                    platform: platform_id,
                    result,
                });
            });
            if spawned.is_err() {
                self.workbench.abort_command(&command);
            }
        }
    }
}

/// 在后台线程里执行一条命令；所有阻塞操作都在这里发生。
fn run_command(shared: &SharedPlatform, command: &Command) -> JobResult {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let platform = &mut **guard;
    match command {
        Command::Refresh { request, .. } => {
            // 两个只读探测互不依赖：客户端缺失时 register 仍可返回已保存账号。
            let installation = platform.detect();
            let accounts = platform.accounts();
            JobResult::Refreshed {
                request: *request,
                installation,
                accounts,
            }
        }
        Command::Status {
            request,
            account_id,
            ..
        } => JobResult::Status {
            request: *request,
            account_id: account_id.clone(),
            credits: platform.refresh_credits(account_id),
            checkin: platform.refresh_checkin(account_id),
        },
        Command::Switch {
            request,
            account_id,
            ..
        } => JobResult::Switched {
            request: *request,
            account_id: account_id.clone(),
            result: platform.switch(account_id),
        },
        Command::Claim {
            request,
            account_id,
            ..
        } => JobResult::Claimed {
            request: *request,
            account_id: account_id.clone(),
            result: platform.claim_daily(account_id),
        },
        Command::Remove {
            request,
            account_id,
            ..
        } => JobResult::Removed {
            request: *request,
            account_id: account_id.clone(),
            result: platform.remove(account_id),
        },
        Command::Rename {
            request,
            account_id,
            label,
            ..
        } => JobResult::Renamed {
            request: *request,
            account_id: account_id.clone(),
            label: label.clone(),
            result: platform.rename(account_id, label),
        },
        Command::ImportCurrent { request, .. } => JobResult::Imported {
            request: *request,
            result: platform.import_current(),
        },
        Command::AddAccount { request, .. } => JobResult::Added {
            request: *request,
            result: platform.begin_add_account(),
        },
    }
}

#[cfg(test)]
mod ui_probe;
