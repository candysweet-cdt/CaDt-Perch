//! 国内版只管理用户创建的官方 CLI 配置引用，不保存、复制或切换登录凭据。
//! 新增和启动只在本人确认安装来源后触发。探测、刷新不启动任何进程。
mod paths;
mod profile;
#[cfg(test)]
mod tests;

use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
    secret,
};
use paths::{Action, Locations};
use profile::{Profiles, Saved};
use std::{
    io,
    os::windows::process::CommandExt,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

const ID: PlatformId = PlatformId::new(PlatformKind::MiniMax, Edition::China);
const STATUS: &str = "请在国内版配置中用 /status 核对本人登录，再用 /usage 查看用量。";
const CHECKIN: &str = "如国内版终端支持 /checkin，请本人确认活动后手动签到。栖木未发起领取。";

type Runner = Box<dyn FnMut(&mut Command) -> io::Result<()> + Send>;

pub struct MiniMax {
    paths: Locations,
    run: Runner,
}

impl MiniMax {
    pub fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::China {
            return Err(PlatformError::Message(
                "当前仅支持 MiniMax Code 国内版终端。".into(),
            ));
        }
        Ok(Self {
            paths: Locations::local()?,
            run: Box::new(|command| {
                // GUI 宿主没有交互终端；为官方 TUI 新建控制台，不收集输出。
                command.creation_flags(CREATE_NEW_CONSOLE).spawn().map(drop)
            }),
        })
    }

    fn profiles(&self) -> Profiles {
        Profiles::new(&self.paths.home)
    }

    fn check_reference(&self, id: &str) -> Result<(), PlatformError> {
        self.profiles().load()?.get(id).map(|_| ())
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
        ID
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
        Ok(self
            .profiles()
            .load()?
            .entries
            .into_iter()
            .map(Saved::view)
            .collect())
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        Err(PlatformError::Message(
            "不读取默认终端登录。请添加独立配置，在浏览器中完成本人授权。".into(),
        ))
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        let cli = self.paths.detect()?;
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        let id = format!("perchcn{}", secret::random_hex(12)?);
        let mut command = self.paths.command(&cli, &id, Action::Login)?;
        let alias = format!("国内版配置 {}", &id[7..13]);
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

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        let saved = state.get(account_id)?;
        let cli = self.paths.detect()?;
        let mut command = self.paths.command(&cli, &saved.id, Action::Open)?;
        self.launch(&mut command)?;
        saved.last_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| elapsed.as_millis().try_into().ok());
        // 子进程已打开，不因展示时间更新失败而诱导重复启动。
        let _ = profiles.save(&state);
        Ok(())
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        self.check_reference(account_id)?;
        Ok(CreditsState::Unavailable(STATUS.into()))
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        self.check_reference(account_id)?;
        Ok(CheckinState::Unavailable)
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        self.check_reference(account_id)?;
        Err(PlatformError::Message(CHECKIN.into()))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        state.get(account_id)?.label = label.trim().to_owned();
        profiles.save(&state)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let profiles = self.profiles();
        let mut state = profiles.load()?;
        state.get(account_id)?;
        state.entries.retain(|entry| entry.id != account_id);
        profiles.save(&state)
    }
}
