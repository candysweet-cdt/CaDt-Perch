//! Codex 国际版：只在用户选择添加或打开配置时启动独立的官方 CLI。
//! 配置不是账号，栖木不接管登录；只读用量协议与进程启动完全隔离。

pub(crate) mod account_store;
mod auth_json;
pub(crate) mod bind;
pub(crate) mod desktop;
mod desktop_api;
mod desktop_switch;
mod identity;
mod install;
pub(crate) mod limits;
mod probe;
mod profiles;
mod project_switch;
mod terminal;
pub(crate) mod transport;

use crate::core::{
    model::{
        Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind,
        ResetCredit, ResetProbe,
    },
    platform::{Installation, OAuthPrompt, Platform, PlatformError},
    secret,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ID: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);

/// 5 小时限额窗口长度（秒）。
pub(crate) const FIVE_HOUR_WINDOW_SECS: u64 = 18_000;
/// 一周限额窗口长度（秒）。
pub(crate) const WEEK_WINDOW_SECS: u64 = 604_800;
/// 窗口时长与目标窗口的允许误差（秒）：吸收上游取整差异，同时避免把明显不同的窗口
/// （例如只有一周窗口时）误认成 5 小时窗口。平台层与排期层共用这一个口径。
const WINDOW_MATCH_TOLERANCE_SECS: u64 = 600;
/// 预热完成后记录的窗口 `reset_at` 与后续查询结果的允许偏差（秒），只吸收秒级取整误差。
const WARMUP_RESET_TOLERANCE_SECS: u64 = 5;
/// 旧记录（没有 `opened_reset_at`）的兼容判断：预热完成时刻与上游 reset_at 的允许偏差。
/// 上游以请求开始计时（reset_at 早于记录完成时刻），只给结束侧留一点余量。
const WARMUP_ANCHOR_EARLY_SECS: u64 = 300;
const WARMUP_ANCHOR_LATE_SECS: u64 = 60;

/// 窗口时长 `seconds` 是否属于 `target` 这个窗口（0 表示未知，不算）。
pub(crate) fn window_near(seconds: u64, target: u64) -> bool {
    seconds > 0 && seconds.abs_diff(target) <= WINDOW_MATCH_TOLERANCE_SECS
}

/// 一次成功预热的排期锚点。预热请求极短时用量可能仍是 0%、剩余显示 100%，
/// 只有靠这条记录才能认出「窗口已被预热开启、正在计时」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WarmupAnchor {
    warmed_at: SystemTime,
    opened_reset_at: Option<SystemTime>,
}

impl WarmupAnchor {
    fn from_parts(warmed_at: SystemTime, opened_reset_at: Option<SystemTime>) -> Self {
        Self {
            warmed_at,
            opened_reset_at,
        }
    }

    pub(crate) fn from_record(record: &account_store::WarmupRecord) -> Option<Self> {
        if !record.succeeded {
            return None;
        }
        let warmed_at = UNIX_EPOCH.checked_add(Duration::from_millis(record.attempted_ms))?;
        let opened_reset_at = record
            .opened_reset_at
            .and_then(|secs| UNIX_EPOCH.checked_add(Duration::from_secs(secs)));
        Some(Self::from_parts(warmed_at, opened_reset_at))
    }

    #[cfg(test)]
    pub(crate) fn for_test(warmed_at: SystemTime, opened_reset_at: Option<SystemTime>) -> Self {
        Self::from_parts(warmed_at, opened_reset_at)
    }

    /// `resets_at` 是否就是这次成功预热开启的窗口。
    /// 有 `opened_reset_at` 时直接比对服务端给出的 reset_at（允许几秒取整偏差），不依赖本地时钟；
    /// 旧记录没有该字段时退回按尝试时刻 + 5 小时的近似判断。
    pub(crate) fn matches_reset(&self, resets_at: SystemTime) -> bool {
        if let Some(opened) = self.opened_reset_at {
            let diff = resets_at
                .duration_since(opened)
                .or_else(|_| opened.duration_since(resets_at))
                .unwrap_or(Duration::ZERO);
            return diff <= Duration::from_secs(WARMUP_RESET_TOLERANCE_SECS);
        }
        let Ok(ahead) = resets_at.duration_since(self.warmed_at) else {
            return false;
        };
        let ahead = ahead.as_secs();
        ahead + WARMUP_ANCHOR_EARLY_SECS >= FIVE_HOUR_WINDOW_SECS
            && ahead <= FIVE_HOUR_WINDOW_SECS + WARMUP_ANCHOR_LATE_SECS
    }
}

/// 最近一次成功预热的锚点（只读本机桌面账号库）。
pub(crate) fn last_warmup_anchor(account_id: &str) -> Option<WarmupAnchor> {
    let user = terminal::user().ok()?;
    let record = account_store::AccountStore::new(&user).warmup_record(account_id)?;
    WarmupAnchor::from_record(&record)
}

/// 全部账号最近一次成功预热的锚点；只在后台线程调用，供界面帧排期缓存使用。
pub(crate) fn warmup_anchors() -> BTreeMap<String, WarmupAnchor> {
    match terminal::user() {
        Ok(user) => account_store::AccountStore::new(&user)
            .successful_warmups()
            .into_iter()
            .filter_map(|(id, record)| {
                WarmupAnchor::from_record(&record).map(|anchor| (id, anchor))
            })
            .collect(),
        Err(_) => BTreeMap::new(),
    }
}

/// 反代向上游声明使用的 Codex 客户端标识版本（与已核验独立 CLI 版本一致）。
pub(crate) const CLIENT_VERSION: &str = install::VERSION;

pub(crate) const INSTALL_URL: &str = "https://learn.chatgpt.com/docs/codex/cli";
pub(crate) const USAGE_URL: &str =
    "https://help.openai.com/en/articles/11369540-using-codex-with-your-chatgpt-plan";
pub(crate) const USAGE_STEPS: &str = concat!(
    "在已有 Codex CLI 会话输入 /status，或在 ChatGPT 的“设置 → 用量”查看限额。",
    "请核对账号和工作区。各时间窗口分别计量，不是可相加的积分。",
);
pub(crate) const LOGIN_STEPS: &str =
    "请添加独立 Codex CLI 配置，在官方界面登录后输入 /status 核对。不切换桌面端或默认终端。";

type Runner = Box<dyn FnMut(terminal::Request) -> Result<(), PlatformError> + Send>;

/// 界面刷新时记录 Codex 桌面/CLI 进程是否在运行；不依赖独立 CLI 是否已核验。
pub(crate) fn running() -> bool {
    desktop_switch::running()
}

pub(crate) struct Codex {
    user: Option<PathBuf>,
    cli: install::Cli,
    run: Runner,
    probe: probe::Reader,
    pending_oauth: Option<desktop_api::PendingOAuth>,
}

impl Codex {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        match edition {
            Edition::International => Ok(Self {
                user: terminal::user().ok(),
                cli: install::Cli::default(),
                run: Box::new(terminal::start),
                probe: probe::read,
                pending_oauth: None,
            }),
            Edition::China => Err(PlatformError::Unavailable),
        }
    }

    fn user(&self) -> Result<&Path, PlatformError> {
        self.user.as_deref().ok_or(PlatformError::System)
    }

    fn store(&self) -> Result<account_store::AccountStore, PlatformError> {
        Ok(account_store::AccountStore::new(self.user()?))
    }

    fn desktop_id(&self, account_id: &str) -> bool {
        account_id.starts_with("cxa-")
    }

    fn launch(&mut self, selected: Option<&str>) -> Result<(), PlatformError> {
        let user = self.user()?;
        let cli = self.cli.verified(user)?;
        let mut store = profiles::Store::edit(user)?;
        let id = if let Some(id) = selected {
            store.find(id)?;
            id.to_owned()
        } else {
            format!("cdx-{}", secret::random_hex(12)?)
        };
        let new = selected.is_none();
        let session = profiles::Session::open(user, &id, new)?;
        let request = terminal::Request::new(&cli.path, user, &session.home, &session.work)?;
        // 启动前先保存配置引用，避免用户在已启动的 CLI 中登录后找不到入口。
        if new {
            store.add(&id)?;
        }
        if let Err(error) = (self.run)(request) {
            if new {
                store.remove(&id)?;
            }
            return Err(error);
        }
        store.mark_started(&id);
        Ok(())
    }

    /// 仅供单次、已获授权的专用连接。消费连接，不保留身份或跨查询复用旧读数。
    #[cfg(test)]
    pub(crate) fn read_limits(
        &self,
        channel: impl transport::Channel,
    ) -> Result<limits::Snapshot, transport::ReadError> {
        transport::query(channel)
    }
}

impl Platform for Codex {
    fn id(&self) -> PlatformId {
        ID
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        // 检测和启动各自验证；不让之前的检测结果替代本次启动校验。
        self.cli.verified(self.user()?)?;
        Ok(Installation {
            version: install::VERSION.into(),
            running: desktop_switch::running(),
        })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let user = self.user()?;
        let store = account_store::AccountStore::new(user);
        // 当前登录自动收录；半写或损坏的 auth.json 静默忽略，不影响已保存账号。
        let _ = store.sync_live();
        let mut list = store.view_accounts()?;
        list.extend(profiles::list(user)?);
        Ok(list)
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let store = self.store()?;
        store.import_current().map_err(|error| match error {
            PlatformError::NotLoggedIn => {
                PlatformError::Message("没有找到本机 Codex 登录，请先在官方客户端登录。".into())
            }
            other => other,
        })
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            let preserve = crate::core::settings::load().codex_preserve_sessions;
            return desktop_switch::switch(&self.store()?, account_id, false, preserve);
        }
        self.launch(Some(account_id))
    }

    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            let preserve = crate::core::settings::load().codex_preserve_sessions;
            return desktop_switch::switch(&self.store()?, account_id, true, preserve);
        }
        Err(PlatformError::Unavailable)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        self.launch(None)
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        if self.desktop_id(account_id) {
            return desktop_api::refresh_credits(&self.store()?, account_id);
        }
        let user = self.user()?;
        if !profiles::list(user)?.iter().any(|a| a.id == account_id) {
            return Err(PlatformError::AccountNotFound);
        }
        let session = profiles::Session::open(user, account_id, false)?;
        let image = self.cli.verified(user)?;
        Ok(match (self.probe)(&image.path, user, &session) {
            Ok(snapshot) => {
                CreditsState::Usage(probe::view(snapshot, std::time::SystemTime::now()))
            }
            Err(transport::ReadError::NeedsLogin) => CreditsState::NeedsLogin,
            Err(err) => CreditsState::Unavailable(probe::explain(err).into()),
        })
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message(
            "Codex 限额重置不是签到，栖木不代为使用重置次数。".into(),
        ))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            return self.store()?.rename(account_id, label);
        }
        profiles::Store::edit(self.user()?)?.rename(account_id, label)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.desktop_id(account_id) {
            return self.store()?.remove(account_id);
        }
        profiles::Store::edit(self.user()?)?.remove(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store()?.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store()?.import_accounts(payload)
    }

    fn start_oauth_login(&mut self) -> Result<OAuthPrompt, PlatformError> {
        let _ = self.user()?;
        let (prompt, pending) = desktop_api::oauth_start()?;
        self.pending_oauth = Some(pending);
        Ok(prompt)
    }

    fn complete_oauth_login(&mut self, code: &str) -> Result<Account, PlatformError> {
        let pending = self.pending_oauth.clone().ok_or_else(|| {
            PlatformError::Message("没有正在进行的登录，请重新开始添加账号。".into())
        })?;
        let store = self.store()?;
        let account = desktop_api::oauth_complete(&store, pending, code)?;
        // 只有兑换成功才结束这次登录：失败时保留 state 与 verifier，
        // 同一弹窗里还能用当前授权页重新登录，不会一失败就变成“没有正在进行的登录”。
        self.pending_oauth = None;
        Ok(account)
    }

    fn reset_probe(&mut self, account_id: &str, weekly_only: bool) -> ResetProbe {
        if !self.desktop_id(account_id) {
            return ResetProbe::default();
        }
        self.store()
            .map(|store| desktop_api::reset_probe(&store, account_id, weekly_only))
            .unwrap_or_default()
    }

    fn list_reset_credits(&mut self, account_id: &str) -> Result<Vec<ResetCredit>, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "重置卡只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::list_reset_credits(&self.store()?, account_id)
    }

    fn consume_reset_credit(
        &mut self,
        account_id: &str,
        credit_id: &str,
    ) -> Result<String, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "重置卡只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::consume_reset_credit(&self.store()?, account_id, credit_id)
    }

    fn warmup(&mut self, account_id: &str) -> Result<String, PlatformError> {
        if !self.desktop_id(account_id) {
            return Err(PlatformError::Message(
                "预热只适用于 Codex 桌面账号。".into(),
            ));
        }
        desktop_api::warmup(&self.store()?, account_id)
    }
}

#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod tests;
