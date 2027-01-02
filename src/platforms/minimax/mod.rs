//! MiniMax Code 国内版与国际版：桌面账号快照切换 + 官方 CLI 独立配置叠加管理。
//! 桌面账号库只保存本机 DPAPI 加密的登录快照；CLI 配置只保存启动引用，不读凭据、不查积分。
//! 额度与签到遵守一次性 refreshToken 轮换：运行中的客户端只读不刷新，探测失败即降级。

mod auth;
mod desktop;
mod desktop_store;
mod integrity;
mod location;
pub(crate) use desktop::Desktop;
pub(crate) use location::{choose, desktop_status, reset};
mod oauth;
mod paths;
mod profile;
mod quota;
mod registry;
mod switch;
#[cfg(test)]
mod tests;

use crate::core::{
    model::{
        Account, AccountSource, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId,
        PlatformKind,
    },
    platform::{Installation, Platform, PlatformError},
    process, secret,
};
use desktop_store::DesktopStore;
use paths::{Action, Locations};
use profile::{Profiles, Saved};
use std::{
    io,
    os::windows::process::CommandExt,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

const STATUS: &str = "请在所选配置中用 /status 核对本人登录，再用 /usage 查看用量。";
const CHECKIN: &str = "请在所选区服的官方终端核对活动。栖木未发起领取。";

type Runner = Box<dyn FnMut(&mut Command) -> io::Result<()> + Send>;

/// 桌面版扫描结果：核验结果与“是否有 MiniMax Code.exe 进程在运行”的只读快照。
pub(crate) struct DesktopScan {
    pub result: Result<Option<Desktop>, PlatformError>,
    pub running: bool,
}

pub(crate) fn desktop_scan() -> DesktopScan {
    DesktopScan {
        result: desktop_status(),
        running: desktop_image_running(),
    }
}

fn desktop_image_running() -> bool {
    process::find_by_image(desktop::EXE)
        .map(|list| !list.is_empty())
        .unwrap_or(true)
}

/// 设备码登录流程向界面展示的非敏感信息；device_code / verifier / 令牌留在后台线程内。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DevicePrompt {
    pub user_code: String,
    pub url: String,
    pub expires_in: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeviceFlowError {
    Cancelled,
    Expired,
    Denied,
    Failed(String),
}

impl std::fmt::Display for DeviceFlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "已取消添加账号。",
            Self::Expired => "登录码已过期，请重新发起添加账号。",
            Self::Denied => "授权被拒绝或登录码已失效，请重新发起添加账号。",
            Self::Failed(message) => message,
        })
    }
}

/// 在后台线程完成一次设备码登录并把新账号写入账号库；不改动当前桌面登录。
pub(crate) fn run_device_login(
    edition: Edition,
    on_prompt: impl FnOnce(DevicePrompt),
    cancelled: &dyn Fn() -> bool,
) -> Result<Account, DeviceFlowError> {
    let locations = Locations::local().map_err(|e| DeviceFlowError::Failed(e.to_string()))?;
    if locations.home.as_os_str().is_empty() {
        return Err(DeviceFlowError::Failed(
            "找不到当前用户的主目录，无法添加账号。".into(),
        ));
    }
    if (locations.overridden)() {
        return Err(DeviceFlowError::Failed(
            "启动环境已指定其他 MiniMax 配置或目录，未开始添加账号。".into(),
        ));
    }
    let start = oauth::device_start(edition).map_err(|e| DeviceFlowError::Failed(e.to_string()))?;
    on_prompt(DevicePrompt {
        user_code: start.user_code.clone(),
        url: start.verification_url.clone(),
        expires_in: start.expires_in,
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(start.expires_in);
    let grant = quota::poll_device_until_done(
        edition,
        &start.device_code,
        &start.verifier,
        std::time::Duration::from_secs(start.interval),
        deadline,
        cancelled,
    )
    .map_err(|error| match error {
        quota::DeviceLoginError::Cancelled => DeviceFlowError::Cancelled,
        quota::DeviceLoginError::Expired => DeviceFlowError::Expired,
        quota::DeviceLoginError::Denied => DeviceFlowError::Denied,
        quota::DeviceLoginError::Failed => {
            DeviceFlowError::Failed("授权服务暂时不可用，请稍后重试。".into())
        }
    })?;
    oauth::complete_device_login(&locations.home, edition, &grant)
        .map_err(|e| DeviceFlowError::Failed(e.to_string()))
}

pub struct MiniMax {
    id: PlatformId,
    paths: Locations,
    run: Runner,
    #[cfg(test)]
    hooks: TestHooks,
}

#[cfg(test)]
pub(super) struct TestHooks {
    pub running: std::cell::Cell<bool>,
    pub launches: std::cell::Cell<usize>,
    pub fail_launch: std::cell::Cell<bool>,
    pub close_ok: std::cell::Cell<bool>,
    pub desktop: std::cell::RefCell<Option<Desktop>>,
}

#[cfg(test)]
impl Default for TestHooks {
    fn default() -> Self {
        Self {
            running: std::cell::Cell::new(false),
            launches: std::cell::Cell::new(0),
            fail_launch: std::cell::Cell::new(false),
            close_ok: std::cell::Cell::new(true),
            desktop: std::cell::RefCell::new(None),
        }
    }
}

impl MiniMax {
    pub fn new(edition: Edition) -> Result<Self, PlatformError> {
        Ok(Self {
            id: PlatformId::new(PlatformKind::MiniMax, edition),
            paths: Locations::local()?,
            run: Box::new(|command| {
                // GUI 宿主没有交互终端；为官方 TUI 新建控制台，不收集输出。
                command.creation_flags(CREATE_NEW_CONSOLE).spawn().map(drop)
            }),
            #[cfg(test)]
            hooks: TestHooks::default(),
        })
    }

    fn store(&self) -> DesktopStore {
        DesktopStore::new(&self.paths.home, self.id.edition)
    }

    fn profiles(&self) -> Profiles {
        Profiles::new(&self.paths.home, self.id)
    }

    fn check_reference(&self, id: &str) -> Result<(), PlatformError> {
        self.profiles().load()?.get(id).map(|_| ())
    }

    fn desktop_allowed(&self) -> Result<(), PlatformError> {
        if self.paths.home.as_os_str().is_empty() {
            return Err(PlatformError::System);
        }
        if (self.paths.overridden)() {
            return Err(PlatformError::Message(
                "启动环境已指定其他 MiniMax 配置、目录或运行选项。请在官方客户端核对，未执行桌面账号操作。".into(),
            ));
        }
        Ok(())
    }

    fn verified_desktop(&self) -> Result<Desktop, PlatformError> {
        #[cfg(test)]
        if let Some(desktop) = self.hooks.desktop.borrow().clone() {
            return Ok(desktop);
        }
        match desktop_status()? {
            Some(desktop) => Ok(desktop),
            None => Err(PlatformError::NotInstalled),
        }
    }

    fn desktop_running(&self) -> bool {
        #[cfg(test)]
        {
            self.hooks.running.get()
        }
        #[cfg(not(test))]
        {
            desktop_image_running()
        }
    }

    /// 当前登录在账号库里还没有副标题（旧清单可能只存了邮箱，而账号用手机号注册），
    /// 或副标题还是旧版写入的脱敏值时，用只读资料接口补一次原文；失败保持原样，不影响列表刷新。
    fn backfill_live_detail(&self, store: &DesktopStore) {
        let Ok(Some(live)) = auth::read_live(&self.paths.home, self.id.edition) else {
            return;
        };
        if live.expires_at_ms <= auth::now_ms() {
            return;
        }
        let needs_detail = store.manifest().is_ok_and(|entries| {
            entries.iter().any(|entry| {
                entry.login_epoch == live.login_epoch
                    && DesktopStore::detail_needs_refresh(&entry.detail)
            })
        });
        if !needs_detail {
            return;
        }
        let profile = auth::fetch_profile(self.id.edition, &live.access);
        let _ = store.backfill_detail(&live.login_epoch, profile.as_ref());
    }

    fn launch_desktop(&self, desktop: &Desktop) -> Result<(), PlatformError> {
        #[cfg(test)]
        {
            self.hooks.launches.set(self.hooks.launches.get() + 1);
            if self.hooks.fail_launch.get() {
                return Err(PlatformError::Message(
                    "未能打开桌面版，请检查安装位置。".into(),
                ));
            }
            let _ = desktop;
            Ok(())
        }
        #[cfg(not(test))]
        {
            desktop.open()
        }
    }

    fn is_desktop_account(&self, account_id: &str) -> Result<bool, PlatformError> {
        self.store().contains(account_id)
    }

    fn desktop_switch(&self, account_id: &str, close_first: bool) -> Result<(), PlatformError> {
        self.desktop_allowed()?;
        let desktop = self.verified_desktop()?;
        let store = self.store();
        let target = store.read_snapshot(account_id)?;
        let _lock = switch::acquire(&store)?;
        if close_first {
            #[cfg(test)]
            {
                if self.desktop_running() {
                    if self.hooks.close_ok.get() {
                        self.hooks.running.set(false);
                    } else {
                        return Err(PlatformError::Message(
                            "MiniMax Code 未能退出，未切换。请手动完全退出客户端后重试。".into(),
                        ));
                    }
                }
                let _ = &desktop;
            }
            #[cfg(not(test))]
            {
                switch::close_processes(desktop.executable())?;
            }
        }
        switch::run(
            &store,
            &target,
            || {
                if self.desktop_running() {
                    Err(PlatformError::Message(
                        "MiniMax Code 正在运行。请退出客户端后重试，或使用「关闭并切换」。".into(),
                    ))
                } else {
                    Ok(())
                }
            },
            |live| {
                let profile = if live.expires_at_ms > auth::now_ms() {
                    auth::fetch_profile(self.id.edition, &live.access)
                } else {
                    None
                };
                self.desktop_allowed()?;
                store.save_live(live, profile.as_ref()).map(|_| ())
            },
            || self.launch_desktop(&desktop),
        )?;
        // 展示字段的写入失败不能诱导用户再次启动客户端。
        let _ = store.mark_started(account_id);
        Ok(())
    }

    fn launch(&mut self, command: &mut Command) -> Result<(), PlatformError> {
        (self.run)(command).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => PlatformError::NotInstalled,
            io::ErrorKind::Interrupted => PlatformError::Message("已取消启动，未切换配置。".into()),
            _ => PlatformError::Message("未能打开终端，请检查官方 CLI 安装与本机运行权限。".into()),
        })
    }
}

impl Platform for MiniMax {
    fn id(&self) -> PlatformId {
        self.id
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        let cli = self.paths.detect()?;
        // 多个终端可并存，不能把机器上任意 node.exe 视为本配置正在运行。
        Ok(Installation {
            version: cli.version,
            running: false,
        })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let store = self.store();
        let mut list = if (self.paths.overridden)() {
            // 环境指向了其他数据目录时不猜当前登录，只列出库里的桌面账号快照。
            store
                .manifest()?
                .into_iter()
                .map(|entry| Account {
                    id: entry.id,
                    label: entry.alias,
                    detail: DesktopStore::display_detail(&entry.detail),
                    current: false,
                    last_started_at: entry.last_ms.and_then(|ms| {
                        UNIX_EPOCH.checked_add(std::time::Duration::from_millis(ms))
                    }),
                    source: AccountSource::Desktop,
                    auth_platform: None,
                })
                .collect::<Vec<_>>()
        } else {
            self.backfill_live_detail(&store);
            store.view_accounts()?
        };
        list.extend(self.profiles().load()?.entries.into_iter().map(Saved::view));
        Ok(list)
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        self.desktop_allowed()?;
        let store = self.store();
        let live = auth::read_live(&self.paths.home, self.id.edition)?
            .ok_or(PlatformError::NotLoggedIn)?;
        let profile = if live.expires_at_ms > auth::now_ms() {
            auth::fetch_profile(self.id.edition, &live.access)
        } else {
            None
        };
        let entry = store.save_live(&live, profile.as_ref())?;
        Ok(Account {
            current: true,
            id: entry.id,
            label: entry.alias,
            detail: DesktopStore::display_detail(&entry.detail),
            last_started_at: entry
                .last_ms
                .and_then(|ms| UNIX_EPOCH.checked_add(std::time::Duration::from_millis(ms))),
            source: AccountSource::Desktop,
            auth_platform: None,
        })
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        let cli = self.paths.detect()?;
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        let suffix = secret::random_hex(12)?;
        let id = format!("{}{suffix}", profile::prefix(self.id.edition));
        let mut command = self
            .paths
            .command(&cli, self.id.edition, &id, Action::Create)?;
        let alias = format!("{}配置 {}", self.id.edition_label(), &suffix[..6]);
        state.entries.push(Saved {
            id,
            label: alias,
            last_ms: None,
        });

        // 启动前保存，避免进程已打开但丢失唯一配置引用。
        profiles.save(&state)?;
        if let Err(error) = self.launch(&mut command) {
            state.entries.pop();
            profiles.save(&state)?;
            return Err(error);
        }
        // 浏览器授权可能被取消，启动不等于登录。
        Ok(())
    }

    fn begin_profile_login(&mut self, account_id: &str) -> Result<(), PlatformError> {
        // 仅通过独立的“启动官方登录”确认入口调用。重用该配置，不改别名、上次打开时间或当前状态。
        self.check_reference(account_id)?;
        let cli = self.paths.detect()?;
        let mut command = self
            .paths
            .command(&cli, self.id.edition, account_id, Action::Login)?;
        self.launch(&mut command)
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.is_desktop_account(account_id)? {
            return self.desktop_switch(account_id, false);
        }
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        let saved = state.get(account_id)?;
        let cli = self.paths.detect()?;
        let mut command = self
            .paths
            .command(&cli, self.id.edition, &saved.id, Action::Open)?;
        self.launch(&mut command)?;
        saved.last_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| elapsed.as_millis().try_into().ok());
        // 子进程已打开，不因展示时间更新失败而诱导重复启动。
        let _ = profiles.save(&state);
        Ok(())
    }

    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if !self.is_desktop_account(account_id)? {
            return Err(PlatformError::Unavailable);
        }
        self.desktop_switch(account_id, true)
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        if self.is_desktop_account(account_id)? {
            self.desktop_allowed()?;
            return quota::refresh_credits(&self.store(), account_id, self.desktop_running());
        }
        self.check_reference(account_id)?;
        Ok(CreditsState::Unavailable(STATUS.into()))
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        if self.is_desktop_account(account_id)? {
            self.desktop_allowed()?;
            return quota::refresh_checkin(&self.store(), account_id, self.desktop_running());
        }
        self.check_reference(account_id)?;
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        if self.is_desktop_account(account_id)? {
            self.desktop_allowed()?;
            return quota::claim_daily(&self.store(), account_id, self.desktop_running());
        }
        self.check_reference(account_id)?;
        Err(PlatformError::Message(CHECKIN.into()))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        if self.is_desktop_account(account_id)? {
            return self.store().rename(account_id, label);
        }
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        state.get(account_id)?.label = label.trim().to_owned();
        profiles.save(&state)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        if self.is_desktop_account(account_id)? {
            return self.store().remove(account_id);
        }
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        state.get(account_id)?;
        state.entries.retain(|entry| entry.id != account_id);
        profiles.save(&state)
    }

    /// 只有桌面账号可整库导出与导入；CLI 独立配置只是外部目录的引用，不在此列。
    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.desktop_allowed()?;
        self.store().export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.desktop_allowed()?;
        self.store().import_accounts(payload)
    }
}
