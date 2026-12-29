//! 国际版 Google Antigravity：桌面账号的 DPAPI 快照切换、Google 授权/导入导出与额度查询；
//! 现有「刷新当前 CLI 配额」只读入口保留为独立动作，不经列表加载或切换触发。
mod cli;
mod desktop_credentials;
mod desktop_oauth;
mod desktop_quota;
mod desktop_store;
mod desktop_switch;
mod install;
pub(crate) mod quota;
#[cfg(test)]
mod tests;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, OAuthPrompt, Platform, PlatformError},
};
pub(crate) use quota::UsageSnapshot;

const ID: PlatformId = PlatformId::new(PlatformKind::Antigravity, Edition::International);
use desktop_store::AccountStore;
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// 宿主只在用户主动查看说明时打开固定文档。以下命令是给用户看的文字，
/// 绝不能作为待执行动作：退出会清除共享登录，不是切到另一份隔离配置。
pub(crate) const SWITCH_LABEL: &str = "手动切换说明";
pub(crate) const SWITCH_GUIDE_URL: &str = "https://antigravity.google/docs/install/?tab=cli";
pub(crate) const SWITCH_GUIDE: [(&str, &str); 3] = [
    ("共享登录", "CLI、桌面 App 和 IDE 扩展共用本机登录。"),
    ("退出会清除登录和缓存", "确认后，在 CLI 输入 /logout。"),
    (
        "手动切换账号",
        "重开 agy，选目标账号登录后用 /usage 查配额。",
    ),
];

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
            Self::NeedsLogin => "当前 CLI 未登录。请在终端运行 agy login，完成浏览器授权后重试。",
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
    home: Option<PathBuf>,
    pending_oauth: Option<desktop_oauth::PendingOAuth>,
}

impl Antigravity {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::International {
            return Err(PlatformError::Message("仅支持 Antigravity 国际版。".into()));
        }
        Ok(Self {
            busy: AtomicBool::new(false),
            home: std::env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            pending_oauth: None,
        })
    }

    fn user(&self) -> Result<&Path, PlatformError> {
        self.home.as_deref().ok_or(PlatformError::System)
    }

    fn store(&self) -> Result<AccountStore, PlatformError> {
        Ok(AccountStore::new(self.user()?))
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

fn no_login() -> PlatformError {
    PlatformError::Message("请先在 Antigravity 桌面 App 登录，或导入账号凭据 JSON。".into())
}

impl Platform for Antigravity {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::Antigravity, Edition::International)
    }
    fn detect(&self) -> Result<Installation, PlatformError> {
        let _ = self.user()?;
        Ok(Installation {
            version: if desktop_switch::desktop_installed() {
                "Antigravity".into()
            } else {
                String::new()
            },
            running: desktop_switch::desktop_running(),
        })
    }
    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let store = self.store()?;
        let _ = store.sync_live();
        store.view_accounts()
    }
    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        desktop_quota::refresh_credits(&self.store()?, account_id)
    }
    fn refresh_checkin(&mut self, _: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }
    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let store = self.store()?;
        let live = store.live_credentials()?.ok_or_else(no_login)?;
        if desktop_store::access_token(&live).is_empty() {
            return Err(no_login());
        }
        let credentials = desktop_oauth::ensure_email(live)?;
        let email = desktop_store::email_of(&credentials);
        store.upsert_credentials(&credentials, Some(&email), None)
    }
    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        desktop_switch::switch(&self.store()?, account_id, false)
    }
    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        desktop_switch::switch(&self.store()?, account_id, true)
    }
    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Message(
            "请使用「添加账号」进行 Google 授权，或导入凭据 JSON。".into(),
        ))
    }
    fn claim_daily(&mut self, _: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message(
            "Antigravity 没有每日签到领取。".into(),
        ))
    }
    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store()?.rename(account_id, label)
    }
    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store()?.remove(account_id)
    }
    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store()?.export_accounts()
    }
    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store()?.import_accounts(payload)
    }
    fn start_oauth_login(&mut self) -> Result<OAuthPrompt, PlatformError> {
        let _ = self.user()?;
        let (prompt, pending) = desktop_oauth::start()?;
        self.pending_oauth = Some(pending);
        Ok(prompt)
    }
    fn complete_oauth_login(&mut self, code: &str) -> Result<Account, PlatformError> {
        let pending = self.pending_oauth.clone().ok_or_else(|| {
            PlatformError::Message("没有正在进行的登录，请重新开始添加账号。".into())
        })?;
        let account = desktop_oauth::complete(&self.store()?, pending, code)?;
        // 只有兑换成功才结束这次登录：失败时保留 state 与 verifier，同一弹窗可以继续重试。
        self.pending_oauth = None;
        Ok(account)
    }
    fn warmup(&mut self, _: &str) -> Result<String, PlatformError> {
        Err(PlatformError::Message(
            "Antigravity 暂不提供预热；可在客户端发起一次对话激活窗口。".into(),
        ))
    }
}
