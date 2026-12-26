//! ZCode 桌面客户端：登录快照切换。
//! 同一客户端版本可分别使用 BigModel / Z.ai / Z.ai 中国站登录入口；账号快照保存完整
//! `credentials.json`，切换时恢复每账号 `deviceMid` / ARMS 身份并对齐登录入口设置。

mod api;
mod cipher;
mod detect;
mod ledger;
mod paths;
mod settings;
mod store;
mod version;

use self::{
    ledger::{ClaimLedger, LedgerEntry},
    paths::Locations,
    settings::ClaimSettings,
    store::AccountStore,
};
use crate::core::{
    crypto,
    model::{
        Account, AutoClaimSettings, CheckinState, ClaimDecision, ClaimOffer, ClaimOutcome,
        ClaimPreparation, ClaimSource, CreditsState, Edition, PlatformId, PlatformKind,
    },
    platform::{Installation, Platform, PlatformError},
    process, secret,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const EXE_NAME: &str = "ZCode.exe";

pub(crate) const INSTALL_URL: &str = "https://zcode.z.ai/cn/docs/install";
pub(crate) const LOGIN_URL: &str = "https://zcode.z.ai/cn/docs/configuration";
pub(crate) const USAGE_URL: &str = "https://zcode.z.ai/cn/docs/usage-stats";
pub(crate) const HELP_URL: &str = "https://zcode.z.ai/cn/docs/qa";

/// 换号由本人在 ZCode 内完成。不根据系统或界面语言判断登录入口。
pub(crate) const fn guide(edition: Edition) -> [(&'static str, &'static str); 3] {
    let _ = edition;
    [
        (
            "换号前先保存任务",
            "侧栏底部头像 → 退出登录，确认后会重启。",
        ),
        (
            "在登录页授权",
            "确认要使用的登录入口（BigModel / Z.ai / Z.ai 中国站），再点“浏览器授权登录”。",
        ),
        ("核对账号和用量", "点头像核对 ID；用量见设置 → 使用统计。"),
    ]
}

pub(crate) const USAGE_STEPS: &str = concat!(
    "在 ZCode 的“设置 → 使用统计”选择个人套餐或组织名称，查看剩余比例和重置时间。",
    "“应用用量”只统计本机消耗。同一账号换套餐用“设置 → 模型设置 → 连接方式”，无需退出。",
);
const REWARD_STEPS: &str = concat!(
    "请在栖木的 ZCode 页面领取可领套餐；验证码会打开独立小窗完成。",
    "如果小窗不可用，可打开 ZCode 官方客户端在活动页手动领取。",
);
const OFFER_CACHE_TTL: Duration = Duration::from_secs(5);

fn unix_secs(at: Option<SystemTime>) -> Option<u64> {
    at?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn jwt_subject(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = crypto::base64url_decode(payload)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get("sub")
        .or_else(|| value.get("user_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|subject| !subject.is_empty())
        .map(str::to_string)
}

pub(crate) struct ZCode {
    edition: Edition,
    locations: Locations,
    store: AccountStore,
    offer_cache: Option<(String, Instant, Result<Vec<ClaimOffer>, PlatformError>)>,
    /// 最近一次余额查询里该账号是否已有生效中的活动礼包（服务端口径，含别处领取）。
    balance_claimed: Option<(String, bool)>,
    #[cfg(test)]
    fixture: Option<Fixture>,
}

#[cfg(test)]
struct Fixture {
    running: bool,
    install: Option<paths::Install>,
    launch_ok: bool,
    launches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl ZCode {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        let locations = Locations::for_edition(edition)?;
        Ok(Self::from_locations(locations))
    }

    pub(crate) fn from_locations(locations: Locations) -> Self {
        let store = AccountStore::new(locations.clone());
        Self {
            edition: locations.edition(),
            locations,
            store,
            offer_cache: None,
            balance_claimed: None,
            #[cfg(test)]
            fixture: None,
        }
    }

    fn running(&self) -> Result<bool, PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            return Ok(fixture.running);
        }
        paths::client_running()
    }

    fn locate(&self) -> Result<Option<paths::Install>, PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            return Ok(fixture.install.clone());
        }
        self.locations.locate()
    }

    fn launch_client(&self, install: &paths::Install) -> Result<(), PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            if fixture.launch_ok {
                fixture
                    .launches
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
            return Err(PlatformError::System);
        }
        if !install.executable.is_file() {
            return Err(PlatformError::NotInstalled);
        }
        process::launch(&install.executable, None, Some(&install.root))?;
        Ok(())
    }

    fn app_version(&self) -> String {
        let install = self.locate().ok().flatten();
        let root = install.as_ref().map(|install| install.root.as_path());
        let exe_version = install
            .as_ref()
            .map(|install| install.version.as_str())
            .unwrap_or("");
        version::client_app_version(root, &self.locations.runtime_provider_dir(), exe_version)
    }

    fn ledger(&self) -> ClaimLedger {
        ClaimLedger::new(&self.locations.state)
    }

    fn claim_settings_store(&self) -> ClaimSettings {
        ClaimSettings::new(&self.locations.state)
    }

    fn account_token(
        &self,
        account_id: &str,
    ) -> Result<(serde_json::Value, String), PlatformError> {
        let snapshot = self.store.saved_snapshot(account_id)?;
        let token = self
            .store
            .cipher()
            .jwt_token(&snapshot.credentials)
            .ok_or(PlatformError::NotLoggedIn)?;
        Ok((snapshot.credentials, token))
    }

    fn account_request_context(
        &self,
        account_id: &str,
    ) -> Result<(String, String, String, String), PlatformError> {
        let (credentials, token) = self.account_token(account_id)?;
        let mid = self
            .store
            .device_mid_for(account_id)
            .ok()
            .or_else(|| self.store.known_device_mid(account_id))
            .ok_or(PlatformError::Message("无法读取该账号的设备标识。".into()))?;
        let cipher = self.store.cipher();
        let user_id = cipher::identify(&credentials, &cipher)
            .map(|identity| identity.uid)
            .or_else(|| jwt_subject(&token))
            .unwrap_or_default();
        Ok((token, mid, user_id, self.app_version()))
    }

    fn map_fetch_error(error: api::FetchError) -> PlatformError {
        match error {
            api::FetchError::NeedsLogin => PlatformError::NotLoggedIn,
            api::FetchError::RateLimited => PlatformError::RateLimited,
            api::FetchError::Unavailable => PlatformError::Unavailable,
        }
    }

    fn cached_offers(
        &mut self,
        account_id: &str,
        refresh: bool,
    ) -> Result<Vec<ClaimOffer>, PlatformError> {
        if !refresh
            && let Some((key, at, result)) = &self.offer_cache
            && key == account_id
            && at.elapsed() < OFFER_CACHE_TTL
        {
            return result.clone();
        }
        let result = (|| {
            let (token, mid, _, version) = self.account_request_context(account_id)?;
            let mut offers =
                api::fetch_offers(&version, &token, Some(&mid)).map_err(Self::map_fetch_error)?;
            let now = SystemTime::now();
            let ledger = self.ledger();
            offers.retain(|offer| {
                offer.ends_at.is_none_or(|ends| now < ends)
                    && !ledger.already_claimed(account_id, &offer.plan_id)
            });
            Ok(offers)
        })();
        self.offer_cache = Some((account_id.to_string(), Instant::now(), result.clone()));
        result
    }

    fn refuse_running(&self) -> Result<(), PlatformError> {
        if self.running()? {
            return Err(PlatformError::Message(
                "ZCode 正在运行。请先在客户端保存任务并完全退出，再切换账号。".into(),
            ));
        }
        Ok(())
    }

    fn locate_required(&self) -> Result<paths::Install, PlatformError> {
        let install = self.locate()?.ok_or(PlatformError::NotInstalled)?;
        let _ = self.locations.remember_install(&install);
        Ok(install)
    }

    fn same_exe(left: &std::path::Path, right: &std::path::Path) -> bool {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }

    /// 只收集可执行路径与已核验安装一致的本区服进程；出现未知/其他位置进程时拒绝关闭。
    fn running_executables(&self, install: &paths::Install) -> Result<Vec<PathBuf>, PlatformError> {
        let mut paths: Vec<PathBuf> = Vec::new();
        for info in process::find_by_image(EXE_NAME)? {
            let exe = info.executable.as_deref().ok_or_else(|| {
                PlatformError::Message(
                    "无法核实运行中的 ZCode 客户端位置，未关闭。请手动退出后重试。".into(),
                )
            })?;
            if !Self::same_exe(exe, &install.executable) {
                return Err(PlatformError::Message(
                    "检测到其他位置或无法核实的 ZCode 客户端进程，未关闭。请手动退出后重试。"
                        .into(),
                ));
            }
            if !paths.iter().any(|seen| Self::same_exe(seen, exe)) {
                paths.push(exe.to_path_buf());
            }
        }
        Ok(paths)
    }

    /// 关闭正在运行的 ZCode：先温和请求关闭，超时后只结束已核验路径的进程。
    fn close_running(&mut self, install: &paths::Install) -> Result<(), PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &mut self.fixture {
            fixture.running = false;
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let paths = self.running_executables(install)?;
            if paths.is_empty() {
                if !self.running()? {
                    return Ok(());
                }
                return Err(PlatformError::Message(
                    "ZCode 未能退出，未切换。请手动完全退出客户端后重试。".into(),
                ));
            }
            if Instant::now() >= deadline {
                for path in &paths {
                    let _ = process::post_close(path);
                    let _ = process::terminate_verified(path);
                }
                let wait_until = Instant::now() + Duration::from_secs(2);
                loop {
                    if self.running_executables(install)?.is_empty() && !self.running()? {
                        return Ok(());
                    }
                    if Instant::now() >= wait_until {
                        return Err(PlatformError::Message(
                            "ZCode 未能退出，未切换。请手动完全退出客户端后重试。".into(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
            for path in &paths {
                let _ = process::post_close(path);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn switch_locked(&mut self, account_id: &str, close_first: bool) -> Result<(), PlatformError> {
        if !close_first {
            self.refuse_running()?;
        }
        let install = self.locate_required()?;
        // 先确认目标快照可用，再关闭正在运行的客户端，避免目标无效却中断用户工作。
        let snapshot = self.store.saved_snapshot(account_id)?;
        if !store::is_logged_in(&snapshot.credentials) {
            return Err(PlatformError::NotLoggedIn);
        }
        if close_first && self.running()? {
            self.close_running(&install)?;
        }
        // 先把 live 最新凭据回写进源账号（凭据刷新后会轮换，旧快照可能失效）。
        let _ = self.store.sync_current_locked(false)?;
        self.store.write_for_switch(account_id)?;
        if self.launch_client(&install).is_err() {
            return Err(PlatformError::Message(
                "已写回 ZCode 登录文件，但未能启动客户端，请手动打开 ZCode。".into(),
            ));
        }
        let _ = self.store.mark_started(account_id);
        Ok(())
    }

    fn add_account_locked(&mut self, close_first: bool) -> Result<(), PlatformError> {
        if !close_first {
            self.refuse_running()?;
        }
        let install = self.locate_required()?;
        if close_first && self.running()? {
            self.close_running(&install)?;
        }
        // 先保存当前登录；凭据文件格式损坏时停止，不覆盖未知状态。
        let _ = self.store.sync_current_locked(false)?;
        let previous = self.store.clear_login_for_add()?;
        if self.launch_client(&install).is_err() {
            if let Some(bytes) = previous {
                let _ = secret::write_atomic(&self.locations.credentials(), &bytes);
            }
            return Err(PlatformError::Message(
                "未能启动 ZCode 进入登录，已恢复原登录文件。请在客户端手动完成登录。".into(),
            ));
        }
        Ok(())
    }
}

impl Platform for ZCode {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::ZCode, self.edition)
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        let running = self.running()?;
        let install = self.locate()?.ok_or(PlatformError::NotInstalled)?;
        Ok(Installation {
            version: install.version,
            running,
        })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        // 刷新列表时默认自动导入当前登录（含重新绑定之前解绑但仍在登录的账号）；
        // 遇到短时锁竞争重试几次，其余读取失败静默降级，不影响已保存账号。
        for attempt in 0..3 {
            match self.store.sync_current(true) {
                Ok(_) => break,
                Err(PlatformError::Message(ref text)) if attempt < 2 && text.contains("锁定") => {
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                Err(_) => break,
            }
        }
        self.store.accounts()
    }

    fn import_current(&mut self) -> Result<Account, PlatformError> {
        let key = self
            .store
            .sync_current(true)?
            .ok_or(PlatformError::NotLoggedIn)?;
        self.store.account_view(&key)
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let _guard = self.store.acquire_lock()?;
        self.switch_locked(account_id, false)
    }

    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let _guard = self.store.acquire_lock()?;
        self.switch_locked(account_id, true)
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        let Ok((token, mid, _, version)) = self.account_request_context(account_id) else {
            return Ok(CreditsState::NeedsLogin);
        };
        match api::fetch_balance(&version, &token, Some(&mid)) {
            Ok(outcome) => {
                self.balance_claimed = Some((account_id.to_string(), outcome.claimed_offer));
                Ok(outcome.state)
            }
            Err(api::FetchError::NeedsLogin) => Ok(CreditsState::NeedsLogin),
            Err(api::FetchError::RateLimited) => {
                Ok(CreditsState::Unavailable("请求受限，请稍后再试。".into()))
            }
            Err(api::FetchError::Unavailable) => {
                Ok(CreditsState::Unavailable("积分暂不可用，稍后再试。".into()))
            }
        }
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        let now = SystemTime::now();
        let server_claimed = self
            .balance_claimed
            .as_ref()
            .is_some_and(|(id, claimed)| id == account_id && *claimed);
        let ledger_claimed = |this: &Self| this.ledger().claimed_today(account_id, now);
        match self.cached_offers(account_id, false) {
            Ok(offers) => {
                if offers.iter().any(|offer| offer.claimable_at(now)) {
                    Ok(CheckinState::Available)
                } else if server_claimed || ledger_claimed(self) {
                    Ok(CheckinState::Claimed)
                } else {
                    Ok(CheckinState::Unavailable)
                }
            }
            Err(PlatformError::NotLoggedIn) => {
                if server_claimed {
                    Ok(CheckinState::Claimed)
                } else {
                    Ok(CheckinState::Unavailable)
                }
            }
            Err(_) => {
                if server_claimed || ledger_claimed(self) {
                    Ok(CheckinState::Claimed)
                } else {
                    Ok(CheckinState::Unavailable)
                }
            }
        }
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        let _ = self.store.saved_snapshot(account_id)?;
        Err(PlatformError::Message(REWARD_STEPS.into()))
    }

    fn claim_offers(&mut self, account_id: &str) -> Result<Vec<ClaimOffer>, PlatformError> {
        self.cached_offers(account_id, false)
    }

    fn prepare_claim(
        &mut self,
        account_id: &str,
        plan_id: &str,
    ) -> Result<ClaimPreparation, PlatformError> {
        let now = SystemTime::now();
        if self.ledger().already_claimed(account_id, plan_id) {
            return Err(PlatformError::Message(
                "该礼包已领取过，无需重复领取。".into(),
            ));
        }
        let (token, mid, _, version) = self.account_request_context(account_id)?;
        let mut offers =
            api::fetch_offers(&version, &token, Some(&mid)).map_err(Self::map_fetch_error)?;
        offers.retain(|offer| offer.ends_at.is_none_or(|ends| now < ends));
        let Some(offer) = offers
            .into_iter()
            .find(|offer| offer.plan_id == plan_id)
            .filter(|offer| offer.claimable_at(now))
        else {
            return Err(PlatformError::Message(
                "当前不可领取该礼包：活动可能未开始、已结束或不在当前账号范围。".into(),
            ));
        };
        if let Ok(active) = api::fetch_current_plan_ids(&version, &token, Some(&mid))
            && active.iter().any(|id| id == plan_id)
        {
            return Err(PlatformError::Message(
                "该礼包已在当前账号生效，无需重复领取。".into(),
            ));
        }
        let captcha = api::fetch_captcha_config(&version, &token, Some(&mid)).map_err(|_| {
            PlatformError::Message("ZCode 验证码配置暂不可用，请在官方客户端领取。".into())
        })?;
        self.offer_cache = None;
        Ok(ClaimPreparation { offer, captcha })
    }

    fn submit_claim(
        &mut self,
        account_id: &str,
        plan_id: &str,
        captcha_param: Option<&str>,
        captcha_region: Option<&str>,
    ) -> Result<ClaimDecision, PlatformError> {
        let (token, mid, user_id, version) = self.account_request_context(account_id)?;
        let offer = api::fetch_offers(&version, &token, Some(&mid))
            .ok()
            .and_then(|offers| offers.into_iter().find(|offer| offer.plan_id == plan_id))
            .unwrap_or_else(|| ClaimOffer {
                plan_id: plan_id.to_string(),
                name: plan_id.to_string(),
                description: String::new(),
                priority: 0,
                grants: Vec::new(),
                starts_at: None,
                ends_at: None,
                effective_at: None,
                source: ClaimSource::Billing,
                campaign_id: None,
            });
        // 领取前补报激活事件；失败只降级，不阻断领取。
        let _ = api::report_activation(&version, &token, Some(&mid), &user_id);
        let decision = api::submit_claim(
            &version,
            &token,
            Some(&mid),
            &offer,
            captcha_param,
            captcha_region,
        )
        .map_err(Self::map_fetch_error)?;
        self.offer_cache = None;
        let ledger = self.ledger();
        match &decision {
            ClaimDecision::Claimed(receipt) => {
                ledger.record(LedgerEntry {
                    account_id: account_id.to_string(),
                    plan_id: plan_id.to_string(),
                    campaign_id: offer.campaign_id.clone(),
                    claimed_at: unix_secs(Some(SystemTime::now())).unwrap_or(0),
                    ends_at: unix_secs(receipt.ends_at),
                    already: false,
                })?;
                if offer.source == ClaimSource::Marketing
                    && let Some(campaign_id) = offer.campaign_id.as_deref()
                {
                    let _ = api::confirm_marketing(&version, &token, Some(&mid), campaign_id);
                }
            }
            ClaimDecision::AlreadyClaimed => {
                ledger.record(LedgerEntry {
                    account_id: account_id.to_string(),
                    plan_id: plan_id.to_string(),
                    campaign_id: offer.campaign_id.clone(),
                    claimed_at: unix_secs(Some(SystemTime::now())).unwrap_or(0),
                    ends_at: None,
                    already: true,
                })?;
                if offer.source == ClaimSource::Marketing
                    && let Some(campaign_id) = offer.campaign_id.as_deref()
                {
                    let _ = api::confirm_marketing(&version, &token, Some(&mid), campaign_id);
                }
            }
            ClaimDecision::NotAvailable(_) | ClaimDecision::CaptchaRejected => {}
        }
        Ok(decision)
    }

    fn claim_settings(&self) -> Result<AutoClaimSettings, PlatformError> {
        Ok(self.claim_settings_store().load())
    }

    fn set_claim_settings(&mut self, settings: AutoClaimSettings) -> Result<(), PlatformError> {
        self.claim_settings_store().save(settings)
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store.rename(account_id, label)
    }

    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        let _guard = self.store.acquire_lock()?;
        self.add_account_locked(false)
    }

    fn close_and_add_account(&mut self) -> Result<(), PlatformError> {
        let _guard = self.store.acquire_lock()?;
        self.add_account_locked(true)
    }

    fn remove(&mut self, account_id: &str) -> Result<(), PlatformError> {
        self.store.unbind(account_id)?;
        let _ = self.ledger().clear_account(account_id);
        Ok(())
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store.import_accounts(payload)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_probe {
    //! 真实环境只读探针：默认忽略，手动运行
    //! `cargo test --locked --offline platforms::zcode::live_probe -- --ignored --nocapture`。
    //! 只读客户端凭据并写入临时状态目录；不切换账号、不启动或关闭客户端、不打印凭据正文。

    use super::*;

    #[test]
    #[ignore = "需要本机真实 ZCode 安装与登录；只读探测，不切换账号"]
    fn live_probe_read_only() {
        let scratch = std::env::temp_dir().join(format!(
            "cadt-perch-zcode-live-{}",
            secret::random_hex(6).unwrap_or_default()
        ));
        let mut locations = match Locations::for_edition(Edition::China) {
            Ok(locations) => locations,
            Err(error) => {
                println!("locations: {error}");
                return;
            }
        };
        locations.state = scratch.join("zcode-cn");
        let mut client = ZCode::from_locations(locations);
        match client.detect() {
            Ok(install) => println!(
                "detect: version_present={} running={}",
                !install.version.is_empty(),
                install.running
            ),
            Err(error) => println!("detect: {error}"),
        }
        match client.accounts() {
            Ok(accounts) => {
                for account in &accounts {
                    println!(
                        "account: key_kind={} label_present={} identity_decrypted={} detail_masked={} current={}",
                        if account.id.starts_with("z-") {
                            "identity"
                        } else {
                            "content"
                        },
                        !account.label.is_empty() && account.label != "ZCode 账号",
                        account.label != "ZCode 账号",
                        crate::core::model::detail_text(&account.detail, true).contains('*')
                            || account.detail.is_empty(),
                        account.current
                    );
                }
                println!("account_count={}", accounts.len());
                for account in &accounts {
                    match client.refresh_credits(&account.id) {
                        Ok(CreditsState::Ready(credits)) => {
                            println!("credits: ok total={}", credits.total)
                        }
                        Ok(CreditsState::NeedsLogin) => println!("credits: needs_login"),
                        Ok(CreditsState::Unavailable(reason)) => {
                            println!("credits: unavailable ({reason})")
                        }
                        Ok(CreditsState::Pending(_)) => println!("credits: pending"),
                        Ok(CreditsState::Usage(_)) | Ok(CreditsState::Unknown) => {
                            println!("credits: unknown")
                        }
                        Err(error) => println!("credits: error ({error})"),
                    }
                    match client.refresh_checkin(&account.id) {
                        Ok(CheckinState::Available) => println!("checkin: available"),
                        Ok(CheckinState::Claimed) => println!("checkin: claimed"),
                        Ok(CheckinState::Unavailable) => println!("checkin: unavailable"),
                        Ok(CheckinState::Unknown) => println!("checkin: unknown"),
                        Err(error) => println!("checkin: error ({error})"),
                    }
                }
            }
            Err(error) => println!("accounts: {error}"),
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
