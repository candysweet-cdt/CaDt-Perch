//! 智谱清言（chatglm.cn）：只读核对每日登录积分与官方入口。
//! 登录态取自客户端 Cookie 库（只读明文 Cookie，不解密系统加密 Cookie）；账号快照保存在
//! 栖木自己的 DPAPI 加密账号库中。首版不切换客户端登录，不代领每日积分（签名未确认）。

mod api;
mod cookies;
mod identity;
mod paths;
mod sqlite;
mod store;

use self::{
    paths::Locations,
    store::{AccountStore, Credentials},
};
use crate::core::{
    model::{Account, CheckinState, ClaimOutcome, CreditsState, Edition, PlatformId, PlatformKind},
    platform::{Installation, Platform, PlatformError},
};
use std::time::{Duration, Instant, SystemTime};

pub(crate) const GUIDE_URL: &str = "https://chatglm.cn/";
pub(crate) const GUIDE: &str = "智谱清言每日登录赠分由服务端发放；登录后在「我的积分 / 积分明细」查看今日「登录赠送」记录，具体数额与有效期以页面为准。栖木首版只读核对，不改写清言登录文件。";
const SWITCH_UNAVAILABLE: &str =
    "首版仅保存与查询智谱清言账号；切换登录请在智谱清言客户端或网页内完成。";
const CLAIM_UNAVAILABLE: &str = "智谱清言每日积分由服务端发放；栖木尚未确认幂等领取接口与请求签名，本次没有代为领取。请在清言客户端或官网「我的积分」核对。";
const ADD_GUIDE: &str = "请在智谱清言客户端或网页登录目标账号，再回到栖木点击「导入当前账号」。";

/// 供公共层接线：三行官方入口与核对说明。
pub(crate) const fn guide(edition: Edition) -> [(&'static str, &'static str); 3] {
    let _ = edition;
    [
        (
            "查看今日赠分",
            "打开智谱清言客户端或网页 chatglm.cn，登录后在「我的积分 / 积分明细」查看当日「登录赠送」记录。",
        ),
        (
            "发放规则",
            "每日登录赠分由服务端发放，是否到账、数额与有效期以积分流水和官方页面为准；栖木只读核对。",
        ),
        (
            "切换账号",
            "栖木首版不改写清言登录文件；切换账号请在清言客户端或网页内重新登录，再回栖木导入当前账号。",
        ),
    ]
}

pub(crate) struct Qingyan {
    id: PlatformId,
    locations: Locations,
    store: AccountStore,
    ledger_cache: Option<LedgerCache>,
}

struct LedgerCache {
    account_id: String,
    fetched_at: Instant,
    result: Result<api::Ledger, api::FetchError>,
}

impl Qingyan {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        if edition != Edition::China {
            return Err(PlatformError::Unavailable);
        }
        let locations = Locations::for_edition()?;
        Ok(Self::from_locations(locations))
    }

    fn from_locations(locations: Locations) -> Self {
        let store = AccountStore::new(locations.state_dir().to_path_buf());
        Self {
            id: PlatformId::new(PlatformKind::ZhipuQingyan, Edition::China),
            locations,
            store,
            ledger_cache: None,
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(locations: Locations) -> Self {
        Self::from_locations(locations)
    }

    #[cfg(test)]
    fn store(&self) -> &AccountStore {
        &self.store
    }

    fn live_session(&self) -> Result<(identity::Identity, cookies::LiveCookies), PlatformError> {
        let live = cookies::read_live(&self.locations).map_err(|error| match error {
            cookies::CookieReadError::Unavailable => PlatformError::Message(
                "无法读取智谱清言的本机 Cookie 数据库，请稍后重试或在清言客户端重新登录。".into(),
            ),
            cookies::CookieReadError::Missing
            | cookies::CookieReadError::Locked
            | cookies::CookieReadError::EncryptedOnly => PlatformError::NotLoggedIn,
        })?;
        let identity = identity::identify(&live.token, identity::current_unix_secs())
            .map_err(|_| PlatformError::NotLoggedIn)?;
        Ok((identity, live))
    }

    fn live_uid(&self) -> Option<String> {
        self.live_session().ok().map(|(identity, _)| identity.uid)
    }

    fn cached_ledger(
        &mut self,
        account_id: &str,
    ) -> Result<Result<api::Ledger, api::FetchError>, PlatformError> {
        let credentials = self.store.snapshot(account_id)?;
        if credentials
            .exp
            .is_some_and(|exp| exp <= identity::current_unix_secs())
        {
            return Ok(Err(api::FetchError::NeedsLogin));
        }
        if let Some(cache) = &self.ledger_cache
            && cache.account_id == account_id
            && cache.fetched_at.elapsed() < Duration::from_secs(8)
        {
            return Ok(cache.result.clone());
        }
        let result = api::fetch_ledger(&credentials.token, credentials.refresh_token.as_deref());
        self.ledger_cache = Some(LedgerCache {
            account_id: account_id.to_owned(),
            fetched_at: Instant::now(),
            result: result.clone(),
        });
        Ok(result)
    }
}

impl Platform for Qingyan {
    fn id(&self) -> PlatformId {
        self.id
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        self.locations.detect()
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        let live_uid = self.live_uid();
        Ok(self.store.accounts(live_uid.as_deref()))
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let (identity, live) = self.live_session()?;
        let credentials = Credentials {
            uid: identity.uid.clone(),
            nickname: identity.nickname,
            detail: identity.detail,
            token: live.token,
            refresh_token: live.refresh_token,
            exp: identity.exp,
        };
        let Some(key) = self.store.save_credentials(&credentials, true)? else {
            return Err(PlatformError::NotLoggedIn);
        };
        // 与 `accounts()` 同一口径：按实际 live 身份判定 current，不用刚保存的快照自证当前。
        let live_uid = self.live_uid();
        self.store.account_view(&key, live_uid.as_deref())
    }

    fn switch(&mut self, _account_id: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Message(SWITCH_UNAVAILABLE.into()))
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        let ledger = match self.cached_ledger(account_id)? {
            Ok(ledger) => ledger,
            Err(api::FetchError::NeedsLogin) => return Ok(CreditsState::NeedsLogin),
            Err(api::FetchError::RateLimited) => {
                return Ok(CreditsState::Unavailable("请求受限，请稍后再试。".into()));
            }
            Err(api::FetchError::Unavailable) => {
                return Ok(CreditsState::Unavailable(
                    "智谱清言积分暂时无法读取，请稍后再试。".into(),
                ));
            }
        };
        Ok(api::credits_state(&ledger, SystemTime::now()))
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        match self.cached_ledger(account_id)? {
            Ok(ledger) => Ok(api::checkin_state(&ledger, api::beijing_day_now())),
            Err(_) => Ok(CheckinState::Unavailable),
        }
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        // 账号存在性先校验；凭据缺失时按账号不存在/缺失提示，不发起任何写请求。
        let _ = self.store.snapshot(account_id)?;
        Err(PlatformError::Message(CLAIM_UNAVAILABLE.into()))
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store.rename(account_id, label)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Message(ADD_GUIDE.into()))
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store.unbind(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store.export_text()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store.import_text(payload)
    }
}

#[cfg(test)]
mod tests;
