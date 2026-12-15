//! 应用层数据类型：语义命令、后台回传结果与 UI 可读的状态。
//! 不含 Win32 句柄、密码或凭据原文。

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, PlatformId},
    platform::{Installation, PlatformError},
};
use std::collections::BTreeMap;

/// 交给后台线程执行的语义命令；`request` 全局递增，用来丢弃过期结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Refresh {
        platform: PlatformId,
        request: u64,
    },
    Status {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Switch {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Claim {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Remove {
        platform: PlatformId,
        request: u64,
        account_id: String,
    },
    Rename {
        platform: PlatformId,
        request: u64,
        account_id: String,
        label: String,
    },
    ImportCurrent {
        platform: PlatformId,
        request: u64,
    },
    AddAccount {
        platform: PlatformId,
        request: u64,
    },
}

impl Command {
    pub fn platform(&self) -> PlatformId {
        match self {
            Self::Refresh { platform, .. }
            | Self::Status { platform, .. }
            | Self::Switch { platform, .. }
            | Self::Claim { platform, .. }
            | Self::Remove { platform, .. }
            | Self::Rename { platform, .. }
            | Self::ImportCurrent { platform, .. }
            | Self::AddAccount { platform, .. } => *platform,
        }
    }

    pub fn request(&self) -> u64 {
        match self {
            Self::Refresh { request, .. }
            | Self::Status { request, .. }
            | Self::Switch { request, .. }
            | Self::Claim { request, .. }
            | Self::Remove { request, .. }
            | Self::Rename { request, .. }
            | Self::ImportCurrent { request, .. }
            | Self::AddAccount { request, .. } => *request,
        }
    }

    pub fn account_id(&self) -> Option<&str> {
        match self {
            Self::Status { account_id, .. }
            | Self::Switch { account_id, .. }
            | Self::Claim { account_id, .. }
            | Self::Remove { account_id, .. }
            | Self::Rename { account_id, .. } => Some(account_id),
            Self::Refresh { .. } | Self::ImportCurrent { .. } | Self::AddAccount { .. } => None,
        }
    }
}

/// 后台任务回传的结果；与 [`Command`] 一一对应。
#[derive(Clone, Debug)]
pub enum JobResult {
    Refreshed {
        request: u64,
        installation: Result<Installation, PlatformError>,
        accounts: Result<Vec<Account>, PlatformError>,
    },
    Status {
        request: u64,
        account_id: String,
        credits: Result<CreditsState, PlatformError>,
        checkin: Result<CheckinState, PlatformError>,
    },
    Switched {
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    },
    Claimed {
        request: u64,
        account_id: String,
        result: Result<ClaimOutcome, PlatformError>,
    },
    Removed {
        request: u64,
        account_id: String,
        result: Result<(), PlatformError>,
    },
    Renamed {
        request: u64,
        account_id: String,
        label: String,
        result: Result<(), PlatformError>,
    },
    Imported {
        request: u64,
        result: Result<Account, PlatformError>,
    },
    Added {
        request: u64,
        result: Result<(), PlatformError>,
    },
}

/// 跨线程传递的值：平台标识 + 结果（不携带窗口句柄）。
#[derive(Clone, Debug)]
pub struct PlatformEvent {
    pub platform: PlatformId,
    pub result: JobResult,
}

/// 客户端安装状态。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum InstallView {
    #[default]
    Loading,
    Present(Installation),
    Missing,
    Failed(String),
}

/// 单个账号的积分/签到查询状态。查询中与失败都不是 0 分或“已领取”。
#[derive(Clone, Debug, Default)]
pub struct StatusView {
    pub credits: CreditsState,
    pub checkin: CheckinState,
    pub loading: bool,
}

/// 账号级独占操作（同一账号同一时间只允许一个）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusyKind {
    Switching,
    Claiming,
    Removing,
    Renaming,
}

/// 平台级独占操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalBusy {
    Importing,
    Adding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Success,
    Info,
    Warning,
    Danger,
}

/// 给用户看的一条操作反馈：对象 + 结果，或出错原因 + 下一步。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

/// 单个平台对 UI 暴露的全部状态。
#[derive(Clone, Debug, Default)]
pub struct PlatformState {
    pub install: InstallView,
    pub accounts: Vec<Account>,
    pub accounts_loading: bool,
    pub accounts_error: Option<String>,
    pub selected: Option<String>,
    pub statuses: BTreeMap<String, StatusView>,
    pub busy: BTreeMap<String, BusyKind>,
    pub global_busy: Option<GlobalBusy>,
    pub notice: Option<Notice>,
    pub(super) list_request: u64,
    pub(super) status_requests: BTreeMap<String, u64>,
    pub(super) op_requests: BTreeMap<String, u64>,
    pub(super) global_request: u64,
}
