//! 豆包工作 / 豆包电脑版：本机检测、官方入口说明与预留账号库。
//! 每日签到依赖官方客户端页面签名与风控，首版不读取加密登录态、不代领、不改写 User Data。

mod detect;
mod local_state;
mod official;
mod paths;
mod store;
mod version;

use self::{paths::Locations, store::AccountStore};
use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};

/// 官方入口；只作为固定说明链接，不附带账号、参数或回调。
pub(crate) const GUIDE_URL: &str = "https://www.doubao.com/work";

/// 供主会话接入官方说明；返回固定三行文案，不表示签到成功。
pub(crate) fn guide(edition: Edition) -> [(&'static str, &'static str); 3] {
    official::guide(edition)
}

pub(crate) struct DoubaoWork {
    id: PlatformId,
    locations: Locations,
    store: AccountStore,
}

impl DoubaoWork {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::China {
            return Err(PlatformError::Unavailable);
        }
        let locations = Locations::for_china()?;
        Ok(Self::from_locations(locations))
    }

    fn from_locations(locations: Locations) -> Self {
        let id = PlatformId::new(PlatformKind::DoubaoWork, Edition::China);
        let store = AccountStore::new(locations.clone());
        Self {
            id,
            locations,
            store,
        }
    }

    fn switch_unavailable() -> PlatformError {
        PlatformError::Message(
            "首版只检测豆包客户端并提供官方入口；请在豆包客户端内切换账号，栖木不改写 User Data。"
                .into(),
        )
    }
}

impl Platform for DoubaoWork {
    fn id(&self) -> PlatformId {
        self.id
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        detect::detect(&self.locations)
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        self.store.accounts()
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let probe = local_state::probe(&self.locations);
        if probe.has_client_data() {
            Err(PlatformError::Message(
                "检测到豆包客户端数据，但首版不读取加密登录文件；请在豆包客户端内确认登录。".into(),
            ))
        } else {
            Err(PlatformError::Message(
                "请在豆包客户端内确认登录；首版不读取加密登录文件。".into(),
            ))
        }
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(Self::switch_unavailable())
    }

    fn close_and_switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(Self::switch_unavailable())
    }

    fn refresh_credits(&mut self, _account_id: &str) -> Result<CreditsState, PlatformError> {
        Ok(CreditsState::Unavailable(
            "首版不读取豆包客户端的加密登录态，暂无法查询额度；请在官方客户端内查看。".into(),
        ))
    }

    fn refresh_checkin(&mut self, _account_id: &str) -> Result<CheckinState, PlatformError> {
        Ok(CheckinState::Unknown)
    }

    fn claim_daily(&mut self, _account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        Err(PlatformError::Message(
            "需在豆包工作/豆包电脑版官方页面完成签到，栖木不代点。".into(),
        ))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store.rename(account_id, label)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Message(
            "请在豆包客户端内手动登录账号；首版不读取或改写客户端登录文件。".into(),
        ))
    }

    fn close_and_add_account(&mut self) -> Result<(), PlatformError> {
        self.begin_add_account()
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store.remove(account_id)
    }
}

#[cfg(test)]
mod tests;
