//! TRAE 中国版（Trae CN）：只读探测、账号登录态快照与每日签到状态/领取。
//! 桌面端 `storage.json` 的核心凭据是自定义 `byteCrypto` 加密信封，首版不解析；
//! 仅读取可读的设备号与旧版 CLI 的 access token。签到按设备计数：
//! 同一设备每天只允许一个账号领取，不伪造设备号、不做同机多账号轮流领、不写客户端登录文件。

mod api;
mod identity;
mod paths;
mod store;
#[cfg(test)]
mod tests;

use self::{paths::Locations, store::AccountStore};
use crate::core::{
    model::{
        Account, CheckinState, ClaimOutcome, Credits, CreditsState, Edition, PlatformId,
        PlatformKind,
    },
    platform::{Installation, Platform, PlatformError},
};
use std::time::SystemTime;

pub(crate) const GUIDE_URL: &str = "https://www.trae.cn/";
pub(crate) const GUIDE: &str = "TRAE 中国版：每日签到在客户端点头像 → 签到，奖励与资格以客户端页面为准；用量见客户端头像 → 账号与订阅，或官网头像 → 用量管理。同一设备每天只允许一个账号签到；换号请在客户端内退出后登录目标账号。";
pub(crate) const DEVICE_LIMIT_NOTE: &str =
    "同一设备每天只允许一个账号签到；其他账号会提示本设备今日已签到。";

/// 官方手动入口说明；不表示已领取，也不写死每日奖励数额。
/// 国际版当前未注册（`Trae::new` 返回 `Unavailable`），保留固定文案仅为接口完整，
/// 避免未来接入时误用中国版说明。
pub(crate) const fn guide(edition: Edition) -> [(&'static str, &'static str); 3] {
    match edition {
        Edition::China => [
            (
                "每日签到",
                "在 TRAE 中国版客户端点头像 → 签到；奖励与资格以客户端页面为准。",
            ),
            (
                "核对用量",
                "客户端头像 → 账号与订阅，或官网头像 → 用量管理查看积分与明细。",
            ),
            (
                "设备与切换",
                "同一设备每天只允许一个账号签到；换号请在客户端内退出后登录目标账号，栖木不代写登录文件。",
            ),
        ],
        Edition::International => [
            (
                "区服说明",
                "当前只接入 TRAE 中国版；国际版账号、签到与凭据不与中国版互认。",
            ),
            ("官方客户端", "请在 TRAE 国际版客户端内查看与领取活动。"),
            ("用量管理", "用量与订阅以官方页面显示为准。"),
        ],
    }
}

pub(crate) struct Trae {
    id: PlatformId,
    locations: Locations,
    store: AccountStore,
    #[cfg(test)]
    fixture: Option<ApiFixture>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct ApiFixture {
    status: api::StatusReply,
    claim: api::ClaimReply,
    credits: api::CreditsReply,
}

impl Trae {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::China {
            return Err(PlatformError::Unavailable);
        }
        Ok(Self::from_locations(Locations::for_china()?))
    }

    fn from_locations(locations: Locations) -> Self {
        let store = AccountStore::new(locations.clone());
        #[cfg(test)]
        {
            Self {
                id: PlatformId::new(PlatformKind::Trae, Edition::China),
                locations,
                store,
                fixture: None,
            }
        }
        #[cfg(not(test))]
        {
            Self {
                id: PlatformId::new(PlatformKind::Trae, Edition::China),
                locations,
                store,
            }
        }
    }

    #[cfg(test)]
    fn with_api_fixture(
        mut self,
        status: api::StatusReply,
        claim: api::ClaimReply,
        credits: api::CreditsReply,
    ) -> Self {
        self.fixture = Some(ApiFixture {
            status,
            claim,
            credits,
        });
        self
    }

    fn status_reply(&self, token: &str, device_id: Option<&str>) -> api::StatusReply {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            let _ = (token, device_id);
            return fixture.status;
        }
        api::fetch_status(token, device_id)
    }

    fn claim_reply(&self, token: &str, device_id: Option<&str>) -> api::ClaimReply {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            let _ = (token, device_id);
            return fixture.claim;
        }
        api::submit_claim(token, device_id)
    }

    fn credits_reply(&self, token: &str, device_id: Option<&str>) -> api::CreditsReply {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            let _ = (token, device_id);
            return fixture.credits;
        }
        api::fetch_credits(token, device_id)
    }
}

impl Platform for Trae {
    fn id(&self) -> PlatformId {
        self.id
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        paths::detect(&self.locations)
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        // 纯读：不隐式保存当前登录、不写账号库；导入由 import_current 显式触发。
        self.store.entries()
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        match self.store.sync_current(true)? {
            Some(key) => self.store.account_view(&key),
            None if self.store.login_files_present() => Err(PlatformError::Message(
                "未能从 TRAE 的登录文件读取身份：桌面端登录凭据是加密信封，首版不解析；请在 TRAE 中国版客户端核对登录状态。"
                    .into(),
            )),
            None => Err(PlatformError::NotLoggedIn),
        }
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        // 首版只读：不写 storage.json，也不关闭/重启客户端。
        Err(PlatformError::Unavailable)
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        let (token, device_id) = match self.store.saved_login(account_id) {
            Ok(login) => login,
            Err(PlatformError::AccountNotFound) => return Err(PlatformError::AccountNotFound),
            Err(_) => {
                return Ok(CreditsState::Unavailable(
                    "TRAE 账号登录快照无法读取，请重新导入。".into(),
                ));
            }
        };
        match self.credits_reply(&token, device_id.as_deref()) {
            api::CreditsReply::Ready(total) => Ok(CreditsState::Ready(Credits {
                total,
                unlimited: false,
                updated_at: SystemTime::now(),
            })),
            api::CreditsReply::NeedsLogin => Ok(CreditsState::NeedsLogin),
            api::CreditsReply::RateLimited => Ok(CreditsState::Unavailable(
                "请求过于频繁，请稍后再试。".into(),
            )),
            api::CreditsReply::Unavailable => Ok(CreditsState::Unavailable(
                "TRAE 额度暂不可用，稍后再试。".into(),
            )),
        }
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        let (token, device_id) = self.store.saved_login(account_id)?;
        match self.status_reply(&token, device_id.as_deref()) {
            api::StatusReply::Claimed => Ok(CheckinState::Claimed),
            api::StatusReply::Available => Ok(CheckinState::Available),
            api::StatusReply::Disabled
            | api::StatusReply::NeedsLogin
            | api::StatusReply::RateLimited
            | api::StatusReply::Unavailable => Ok(CheckinState::Unavailable),
        }
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        let (token, device_id) = match self.store.saved_login(account_id) {
            Ok(login) => login,
            Err(PlatformError::AccountNotFound) => return Err(PlatformError::AccountNotFound),
            Err(_) => return Err(PlatformError::Unavailable),
        };
        match self.status_reply(&token, device_id.as_deref()) {
            api::StatusReply::Claimed => Ok(ClaimOutcome::AlreadyClaimed),
            api::StatusReply::Disabled => Ok(ClaimOutcome::NotAvailable),
            api::StatusReply::NeedsLogin => Err(PlatformError::NotLoggedIn),
            api::StatusReply::RateLimited => Err(PlatformError::RateLimited),
            api::StatusReply::Unavailable => Err(PlatformError::Unavailable),
            api::StatusReply::Available => match self.claim_reply(&token, device_id.as_deref()) {
                api::ClaimReply::Claimed => Ok(ClaimOutcome::Claimed),
                api::ClaimReply::AlreadyClaimed => Ok(ClaimOutcome::AlreadyClaimed),
                api::ClaimReply::NotAvailable => Ok(ClaimOutcome::NotAvailable),
                api::ClaimReply::DeviceLimit => Err(PlatformError::Message(format!(
                    "{DEVICE_LIMIT_NOTE}本账号今日未能领取，请在 TRAE 中国版客户端核对。"
                ))),
                api::ClaimReply::NeedsLogin => Err(PlatformError::NotLoggedIn),
                api::ClaimReply::RateLimited => Err(PlatformError::RateLimited),
                api::ClaimReply::Unavailable => Err(PlatformError::Unavailable),
            },
        }
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store.rename(account_id, label)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Unavailable)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store.unbind(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store.import_accounts(payload)
    }
}
