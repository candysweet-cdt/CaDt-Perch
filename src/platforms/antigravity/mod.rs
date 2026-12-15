//! 国际版 Google Antigravity。只有用户主动点击“刷新当前 CLI”才允许调用
//! query_current，不能由列表加载、批量刷新、定时器或账号切换触发。
mod cli;
mod install;
pub(crate) mod quota;
#[cfg(test)]
mod tests;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};
pub(crate) use quota::UsageSnapshot;
use std::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsageError {
    NotInstalled,
    Unverified,
    UnsupportedVersion,
    UnsupportedContext,
    NeedsLogin,
    Busy,
    Cancelled,
    Timeout,
    OutputLimit,
    UnknownFormat,
    Unavailable,
    System,
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotInstalled => "未找到官方默认目录中的 agy.exe。请核对 Windows 版安装。",
            Self::Unverified => "无法核实当前 CLI 的发布版本。请在官方终端使用 /usage。",
            Self::UnsupportedVersion => "此版本不支持查询。请用官方终端的 /usage 查看。",
            Self::UnsupportedContext => {
                "当前认证方式或配置不支持默认 CLI 配额查询。请在对应配置中查看。"
            }
            Self::NeedsLogin => "当前 CLI 尚未登录或登录已失效。请在官方终端登录后重试。",
            Self::Busy => "正在查询当前 CLI，请等待本次查询结束。",
            Self::Cancelled => "已取消查询，结果未更新。",
            Self::Timeout => "CLI 查询超时，请稍后手动重试。",
            Self::OutputLimit => "CLI 输出过大，已停止读取。请在官方终端查看。",
            Self::UnknownFormat => "无法确认这份结果的配额单位或结构。请在终端使用 /usage。",
            Self::Unavailable => "当前 CLI 未返回配额，请稍后重试或在官方终端查看。",
            Self::System => "无法完成本机 CLI 检查，请核对安装和权限。",
        })
    }
}

impl std::error::Error for UsageError {}

struct Budget<'a> {
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Budget<'_> {
    fn check(&self) -> Result<(), UsageError> {
        if self.cancel.load(Ordering::Acquire) {
            Err(UsageError::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(UsageError::Timeout)
        } else {
            Ok(())
        }
    }
}

pub(crate) struct Antigravity {
    busy: AtomicBool,
}

impl Antigravity {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::International {
            return Err(PlatformError::Message(
                "仅支持 Antigravity 国际版 CLI。".into(),
            ));
        }
        Ok(Self {
            busy: AtomicBool::new(false),
        })
    }

    /// 在工作线程上显式查询。每次请求使用独立取消标记；切换目标时置为 true。
    /// 不在此缓存结果；应用层只可向原请求代次显示，不能绑定某个昵称账号。
    pub(crate) fn query_current(&self, cancel: &AtomicBool) -> Result<UsageSnapshot, UsageError> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(UsageError::Busy);
        }
        let budget = Budget {
            cancel,
            deadline: Instant::now() + Duration::from_secs(20),
        };
        let result = (|| {
            budget.check()?;
            install::check_context()?;
            let mut image = install::Image::locate()?;
            let version = image.verify(&budget)?;
            cli::query(version, &budget, |step| cli::run(&image, step, &budget))
        })();
        self.busy.store(false, Ordering::Release);
        result
    }
}

fn read_only() -> PlatformError {
    PlatformError::Message("仅查询当前 CLI 的窗口配额。请在官方终端管理登录。".into())
}

impl Platform for Antigravity {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::Antigravity, Edition::International)
    }
    fn detect(&self) -> Result<Installation, PlatformError> {
        // 列表探测只核对路径；不对大文件反复计算摘要，不执行程序或猜版本。
        install::Image::locate().map_err(|err| match err {
            UsageError::NotInstalled => PlatformError::NotInstalled,
            _ => PlatformError::Message(err.to_string()),
        })?;
        Ok(Installation {
            version: String::new(),
            running: false,
        })
    }
    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        Ok(Vec::new())
    }
    fn refresh_credits(&mut self, _: &str) -> Result<CreditsState, PlatformError> {
        Ok(CreditsState::Unavailable(
            "当前 CLI 按模型组与时间窗口限额，不是可加总的积分。".into(),
        ))
    }
    fn refresh_checkin(&mut self, _: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }
    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(read_only())
    }
    fn switch(&mut self, _: &str) -> Result<(), PlatformError> {
        Err(read_only())
    }
    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(read_only())
    }
    fn claim_daily(&mut self, _: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(read_only())
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<(), PlatformError> {
        Err(read_only())
    }
    fn remove(&mut self, _: &str) -> Result<(), PlatformError> {
        Err(read_only())
    }
}
