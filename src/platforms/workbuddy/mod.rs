//! WorkBuddy（国内版 + WorkBuddy AI 国际版）适配器。
//! 平台差异（凭据位置、域名、安装目录、运行时载荷）都在本目录内消化，UI 只看到 `Platform` trait。

pub mod credits;
pub mod identity;
pub mod paths;
mod sessions;
mod sqlite;
pub mod store;
mod transaction;

use self::{
    credits::{CheckinResult, CreditResult, MODE_NAMES, MODE_PHONES},
    identity::{domain_of, enterprise_id, identify, plain_personal},
    paths::{ClientPresence, Install, Locations, Payload},
    store::{AccountStore, phone_detail},
};
use crate::core::{
    model::{
        Account, CheckinState, ClaimOutcome, Credits, CreditsState, Edition, PlatformId,
        PlatformKind,
    },
    platform::{Installation, Platform, PlatformError},
    process,
};
use serde_json::{Map, Value, json};
use std::time::SystemTime;

const MAX_NAME_CHARS: usize = 80;

pub struct WorkBuddy {
    edition: Edition,
    locations: Locations,
    store: AccountStore,
    #[cfg(test)]
    fixture_client: Option<tests::FixtureClient>,
    #[cfg(test)]
    fixture_preserve_sessions: Option<bool>,
}

/// 设置页读取：两区服里最近一次会话保留结果。
pub(crate) fn preserve_status_summary() -> Option<String> {
    sessions::status_summary()
}

impl WorkBuddy {
    pub fn new(edition: Edition) -> Result<Self, PlatformError> {
        let locations = Locations::for_edition(edition)?;
        Ok(Self::from_locations(locations, edition))
    }

    /// 用指定路径构造（测试与只读探针可把状态目录指到临时位置）。
    pub fn from_locations(locations: Locations, edition: Edition) -> Self {
        let store = AccountStore::new(locations.clone(), edition);
        Self {
            edition,
            locations,
            store,
            #[cfg(test)]
            fixture_client: None,
            #[cfg(test)]
            fixture_preserve_sessions: None,
        }
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    pub fn store(&self) -> &AccountStore {
        &self.store
    }

    fn locate(&self) -> Result<Install, PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture_client {
            return Ok(fixture.install.clone());
        }
        self.locations
            .locate(self.edition)?
            .ok_or(PlatformError::NotInstalled)
    }

    fn locate_and_remember(&self) -> Result<Install, PlatformError> {
        let install = self.locate()?;
        // 记住位置是为了下次客户端未运行时也能找到；失败不影响本次操作。
        let _ = self.locations.remember_install(&install);
        Ok(install)
    }

    /// 找到可用的 Electron 载荷（可能没有安装，返回 None 而不是报错）。
    fn payload(&self) -> Result<Option<Payload>, PlatformError> {
        let Some(install) = self.locations.locate(self.edition)? else {
            return Ok(None);
        };
        Ok(paths::electron_payload(&install, self.edition))
    }

    /// 积分与签到字段：与旧版一致，普通个人账号或带企业 ID 的账号才参与。
    fn query_field(&self, account_id: &str) -> Result<Value, PlatformError> {
        let value = self.store.credential(account_id)?;
        network_field(&value, self.edition)
            .ok_or_else(|| PlatformError::Message("该账号类型暂不支持积分与签到查询。".into()))
    }

    fn preserve_sessions_enabled(&self) -> bool {
        #[cfg(test)]
        if let Some(on) = self.fixture_preserve_sessions {
            return on;
        }
        crate::core::settings::load().workbuddy_preserve_sessions
    }

    fn edit_login(
        &self,
        install: &Install,
        operation: transaction::Operation<'_>,
    ) -> Result<(), PlatformError> {
        // 实验功能默认关闭；任何一步失败都只记账并降级为普通切号。
        let preserve = self.preserve_sessions_enabled()
            && matches!(operation, transaction::Operation::Switch { .. });
        let target_uid = match &operation {
            transaction::Operation::Switch { auth, .. } => identify(auth, self.edition)
                .ok()
                .map(|identity| identity.uid),
            transaction::Operation::Add => None,
        };
        let ready = std::cell::Cell::new(false);
        let locations = &self.locations;
        let edition = self.edition;
        let before_write = || {
            if !preserve {
                return;
            }
            if target_uid.is_none() {
                sessions::write_status(
                    locations,
                    edition,
                    false,
                    "无法识别目标账号，已跳过会话保留。",
                );
                return;
            }
            match sessions::capture(locations, edition) {
                Ok(_) => match sessions::backup(locations, edition) {
                    Ok(()) => ready.set(true),
                    Err(message) => sessions::write_status(locations, edition, false, message),
                },
                Err(message) => sessions::write_status(locations, edition, false, message),
            }
        };
        let launch = || {
            if preserve && ready.get() {
                let target = target_uid.as_deref().unwrap_or_default();
                match sessions::activate(locations, edition, target) {
                    Ok(report) => {
                        let skipped = if report.skipped > 0 {
                            format!("，跳过 {} 条归属不一致的会话", report.skipped)
                        } else {
                            String::new()
                        };
                        let detail = format!(
                            "目标账号可见 {} 条，其他账号保留 {} 条，归位 {} 条{}。",
                            report.visible, report.parked, report.updated, skipped
                        );
                        sessions::write_status(locations, edition, true, &detail);
                    }
                    Err(message) => sessions::write_status(locations, edition, false, message),
                }
            }
            self.start_client(install)
        };
        transaction::run(
            &self.locations,
            self.edition,
            operation,
            || match self.client_presence(install)? {
                ClientPresence::Stopped => Ok(()),
                _ => Err(transaction::message(
                    "无法确认该区服客户端已退出。请先保存工作，在客户端手动退出后再试；栖木不会关闭或强制结束进程。",
                )),
            },
            |raw| self.store.save_snapshot(raw, false).map(|_| ()),
            before_write,
            launch,
        )
    }

    fn client_presence(&self, install: &Install) -> Result<ClientPresence, PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture_client {
            return (fixture.presence)();
        }
        paths::client_presence(install, self.edition)
    }

    /// 关闭正在运行的本区服客户端：先温和请求关闭，超时后只结束已核验安装路径的进程。
    /// 仅在用户确认「关闭并切换」后调用；无法核实的进程绝不接管。
    fn close_client(&self, install: &Install) -> Result<(), PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture_client {
            return (fixture.close)();
        }
        const CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);
        let deadline = std::time::Instant::now() + CLOSE_TIMEOUT;
        loop {
            match self.client_presence(install)? {
                ClientPresence::Stopped => return Ok(()),
                ClientPresence::Unverified => {
                    return Err(transaction::message(
                        "无法核实运行中的客户端位置，未关闭。请手动退出后重试。",
                    ));
                }
                ClientPresence::Running => {}
            }
            let paths = paths::client_executables(install, self.edition)?;
            if paths.is_empty() {
                return Err(transaction::message(
                    "无法核实运行中的客户端进程，未关闭。请手动退出后重试。",
                ));
            }
            if std::time::Instant::now() >= deadline {
                for path in &paths {
                    let _ = process::post_close(path);
                    let _ = process::terminate_verified(path);
                }
                let wait_until = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    match self.client_presence(install)? {
                        ClientPresence::Stopped => return Ok(()),
                        _ if std::time::Instant::now() >= wait_until => {
                            return Err(transaction::message(
                                "WorkBuddy 未能退出，未切换。请手动完全退出客户端后重试。",
                            ));
                        }
                        _ => std::thread::sleep(std::time::Duration::from_millis(120)),
                    }
                }
            }
            for path in &paths {
                let _ = process::post_close(path);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    fn start_client(&self, install: &Install) -> Result<(), PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture_client {
            return (fixture.launch)();
        }
        if !transaction::checked_entry(&install.executable)? {
            return Err(PlatformError::NotInstalled);
        }
        process::launch(&install.executable, None, Some(&install.root))?;
        Ok(())
    }

    fn switch_prepared(
        &mut self,
        install: &Install,
        account_id: &str,
        raw: &[u8],
        nonce: Option<&[u8]>,
    ) -> Result<(), PlatformError> {
        self.edit_login(
            install,
            transaction::Operation::Switch {
                key: account_id,
                auth: raw,
                nonce,
            },
        )?;
        // 展示字段的写入失败不能诱导用户再次启动客户端。
        let _ = self.store.mark_started(account_id);
        Ok(())
    }

    fn add_login(&mut self, close_first: bool) -> Result<(), PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let install = self.locate_and_remember()?;
        if close_first && self.client_presence(&install)? != ClientPresence::Stopped {
            self.close_client(&install)?;
        }
        self.edit_login(&install, transaction::Operation::Add)
    }
}

fn field_map(account_id: &str, field: Value) -> Value {
    let mut map = Map::new();
    map.insert(account_id.to_string(), field);
    Value::Object(map)
}

fn network_field(value: &Value, edition: Edition) -> Option<Value> {
    if !plain_personal(value) && enterprise_id(value).is_empty() {
        return None;
    }
    Some(json!({
        "userId": value["account"]["uid"],
        "enterpriseId": enterprise_id(value),
        "domain": domain_of(value, edition),
        "accessToken": value["auth"]["accessToken"],
    }))
}

fn to_credits_state(result: CreditResult) -> CreditsState {
    let updated_at = SystemTime::now();
    match result {
        CreditResult::Amount(total) => CreditsState::Ready(Credits {
            total,
            unlimited: false,
            updated_at,
        }),
        CreditResult::Unlimited => CreditsState::Ready(Credits {
            total: 0.0,
            unlimited: true,
            updated_at,
        }),
        CreditResult::NeedsLogin => CreditsState::NeedsLogin,
        CreditResult::RateLimited | CreditResult::Unavailable => {
            CreditsState::Unavailable("积分暂不可用，稍后再试。".into())
        }
    }
}

fn to_checkin_state(result: CheckinResult) -> CheckinState {
    match result {
        CheckinResult::Available => CheckinState::Available,
        CheckinResult::Claimed => CheckinState::Claimed,
        _ => CheckinState::Unavailable,
    }
}

impl Platform for WorkBuddy {
    fn id(&self) -> PlatformId {
        PlatformId::new(PlatformKind::WorkBuddy, self.edition)
    }

    fn detect(&self) -> Result<Installation, PlatformError> {
        let install = self.locate()?;
        let version = paths::electron_payload(&install, self.edition)
            .map(|payload| payload.version)
            .unwrap_or_default();
        let running = match self.client_presence(&install)? {
            ClientPresence::Running => true,
            ClientPresence::Stopped => false,
            ClientPresence::Unverified => {
                return Err(transaction::message(
                    "无法核实该区服运行中的客户端位置，请从开始菜单核对。",
                ));
            }
        };
        Ok(Installation { version, running })
    }

    fn accounts(&self) -> Result<Vec<Account>, PlatformError> {
        // 刷新列表时默认自动导入客户端当前登录（只读客户端凭据、写入栖木自己的状态目录）：
        // 遇到短时锁竞争重试几次；其余读取失败静默降级，不影响已保存账号列表。
        for attempt in 0..3 {
            match self.store.sync_current(true) {
                Ok(_) => break,
                Err(PlatformError::Message(ref text)) if attempt < 2 && text.contains("锁定") => {
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                Err(_) => break,
            }
        }
        let mut entries = self.store.entries()?;
        // 加密的手机号/昵称字段需要客户端运行时解密；无安装或失败时保持空值，不阻断列表。
        let mut phones = Map::new();
        let mut names = Map::new();
        for entry in &entries {
            if let Some(field) = &entry.phone_field {
                phones.insert(entry.account.id.clone(), field.clone());
            }
            if let Some(field) = &entry.name_field {
                names.insert(entry.account.id.clone(), field.clone());
            }
        }
        if (!phones.is_empty() || !names.is_empty())
            && let Some(payload) = self.payload()?
        {
            if !phones.is_empty() {
                let decoded =
                    credits::decrypt_fields(&payload, &Value::Object(phones), MODE_PHONES);
                for entry in &mut entries {
                    if entry.account.detail.is_empty()
                        && let Some(phone) = decoded
                            .get(&entry.account.id)
                            .and_then(|raw| phone_detail(raw))
                    {
                        entry.account.detail = phone;
                    }
                }
            }
            if !names.is_empty() {
                let decoded = credits::decrypt_fields(&payload, &Value::Object(names), MODE_NAMES);
                for entry in &mut entries {
                    if entry.account.label.is_empty()
                        && let Some(name) = decoded
                            .get(&entry.account.id)
                            .map(|raw| raw.trim())
                            .filter(|name| {
                                !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS
                            })
                    {
                        entry.account.label = name.to_string();
                    }
                }
            }
        }
        Ok(entries.into_iter().map(|entry| entry.account).collect())
    }

    /// 显式导入当前登录（允许重新绑定已解绑账号）；普通刷新由 `accounts()` 自动捕获（不复活解绑）。
    fn import_current(&mut self) -> Result<Account, PlatformError> {
        if self.store.marker_path().exists() {
            return Err(PlatformError::NotLoggedIn);
        }
        let key = self
            .store
            .sync_current(true)?
            .ok_or(PlatformError::NotLoggedIn)?;
        // 返回已补全昵称/手机号的视图，与随后 accounts() 的列表保持一致。
        self.accounts()?
            .into_iter()
            .find(|account| account.id == key)
            .ok_or(PlatformError::AccountNotFound)
    }

    fn switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let install = self.locate_and_remember()?;
        let raw = self.store.saved_raw(account_id)?;
        let nonce = self.store.saved_nonce(account_id)?;
        self.switch_prepared(&install, account_id, &raw, nonce.as_deref())
    }

    fn close_and_switch(&mut self, account_id: &str) -> Result<(), PlatformError> {
        let _guard = transaction::acquire(&self.locations)?;
        let install = self.locate_and_remember()?;
        // 先确认目标账号可用，再关闭正在运行的客户端，避免目标无效却中断用户工作。
        let raw = self.store.saved_raw(account_id)?;
        let nonce = self.store.saved_nonce(account_id)?;
        self.close_client(&install)?;
        self.switch_prepared(&install, account_id, &raw, nonce.as_deref())
    }

    fn refresh_credits(&mut self, account_id: &str) -> Result<CreditsState, PlatformError> {
        let field = self.query_field(account_id)?;
        let Some(payload) = self.payload()? else {
            return Ok(CreditsState::Unavailable(
                "未找到客户端运行时，积分暂不可用。".into(),
            ));
        };
        let result = credits::fetch_credits(&payload, &field_map(account_id, field));
        if result.get(account_id) == Some(&CreditResult::RateLimited) {
            return Err(PlatformError::RateLimited);
        }
        Ok(result
            .get(account_id)
            .copied()
            .map(to_credits_state)
            .unwrap_or_else(|| CreditsState::Unavailable("积分暂不可用，稍后再试。".into())))
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        let field = self.query_field(account_id)?;
        let Some(payload) = self.payload()? else {
            return Ok(CheckinState::Unavailable);
        };
        let result = credits::fetch_checkin(&payload, &field_map(account_id, field));
        match result.get(account_id) {
            Some(CheckinResult::RateLimited) => return Err(PlatformError::RateLimited),
            Some(CheckinResult::NeedsLogin) => return Err(PlatformError::NotLoggedIn),
            _ => {}
        }
        Ok(result
            .get(account_id)
            .copied()
            .map(to_checkin_state)
            .unwrap_or(CheckinState::Unavailable))
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        let field = self.query_field(account_id)?;
        let payload = self.payload()?.ok_or(PlatformError::Unavailable)?;
        let result = credits::claim_daily(&payload, &field_map(account_id, field));
        match result.get(account_id) {
            Some(credits::ClaimStatus::RateLimited) => Err(PlatformError::RateLimited),
            Some(credits::ClaimStatus::Claimed) => Ok(ClaimOutcome::Claimed),
            Some(credits::ClaimStatus::AlreadyClaimed) => Ok(ClaimOutcome::AlreadyClaimed),
            Some(credits::ClaimStatus::NeedsLogin) => Err(PlatformError::NotLoggedIn),
            _ => Err(PlatformError::Unavailable),
        }
    }

    fn rename(&mut self, account_id: &str, label: &str) -> Result<(), PlatformError> {
        self.store.rename(account_id, label)
    }

    /// Only prepare the login state after the user has saved work and exited.
    fn begin_add_account(&mut self) -> Result<(), PlatformError> {
        self.add_login(false)
    }

    fn close_and_add_account(&mut self) -> Result<(), PlatformError> {
        self.add_login(true)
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

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_probe {
    //! 真实环境只读探针：默认忽略，手动运行
    //! `cargo test --locked live_probe_read_only -- --ignored --nocapture`。
    //! 只读客户端凭据并把快照写进临时状态目录；不切换账号、不领取、不打印凭据原文。

    use super::*;
    use crate::core::model::CreditsState;
    use crate::core::platform::Platform;

    #[test]
    #[ignore = "需要本机真实 WorkBuddy 安装与登录；只读探测，结果只打印脱敏摘要"]
    fn live_probe_read_only() {
        let scratch = std::env::temp_dir().join(format!(
            "cadt-perch-live-{}",
            crate::core::secret::random_hex(6).unwrap_or_default()
        ));
        for edition in [Edition::China, Edition::International] {
            let tag = paths::state_tag(edition);
            println!("=== {tag} ===");
            let mut locations = match Locations::for_edition(edition) {
                Ok(locations) => locations,
                Err(error) => {
                    println!("locations: {error}");
                    continue;
                }
            };
            locations.state = scratch.join(tag);
            let mut workbuddy = WorkBuddy::from_locations(locations, edition);
            match workbuddy.detect() {
                Ok(install) => {
                    println!(
                        "detect: version={} running={}",
                        install.version, install.running
                    );
                }
                Err(error) => println!("detect: {error}"),
            }
            match workbuddy.import_current() {
                Ok(account) => println!(
                    "import: key_kind={} label_chars={} detail_masked={}",
                    if account.id.starts_with("identity-") {
                        "hashed"
                    } else {
                        "uid"
                    },
                    account.label.chars().count(),
                    crate::core::model::detail_text(&account.detail, true).contains('*')
                        || account.detail.is_empty()
                ),
                Err(error) => println!("import: {error}"),
            }
            let accounts = match workbuddy.accounts() {
                Ok(accounts) => accounts,
                Err(error) => {
                    println!("accounts: {error}");
                    continue;
                }
            };
            for account in &accounts {
                println!(
                    "account: key_kind={} label_present={} detail_present={} detail_masked={} current={} started={}",
                    if account.id.starts_with("identity-") {
                        "hashed"
                    } else {
                        "uid"
                    },
                    !account.label.is_empty(),
                    !account.detail.is_empty(),
                    crate::core::model::detail_text(&account.detail, true).contains('*')
                        || account.detail.is_empty(),
                    account.current,
                    account.last_started_at.is_some()
                );
                match workbuddy.refresh_credits(&account.id) {
                    Ok(CreditsState::Ready(credits)) => println!(
                        "credits: ok total={} unlimited={}",
                        credits.total, credits.unlimited
                    ),
                    Ok(CreditsState::NeedsLogin) => println!("credits: needs_login"),
                    Ok(CreditsState::Unavailable(reason)) => {
                        println!("credits: unavailable({reason})")
                    }
                    Ok(CreditsState::Pending(_)) => println!("credits: pending"),
                    Ok(CreditsState::Usage(_)) | Ok(CreditsState::Unknown) => {
                        println!("credits: unknown")
                    }
                    Err(error) => println!("credits: error({error})"),
                }
                match workbuddy.refresh_checkin(&account.id) {
                    Ok(CheckinState::Available) => println!("checkin: available"),
                    Ok(CheckinState::Claimed) => println!("checkin: claimed"),
                    Ok(CheckinState::Unavailable) => println!("checkin: unavailable"),
                    Ok(CheckinState::Unknown) => println!("checkin: unknown"),
                    Err(error) => println!("checkin: error({error})"),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
