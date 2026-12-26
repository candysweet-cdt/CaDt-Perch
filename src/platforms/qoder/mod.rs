//! Qoder 国内版与国际版：桌面客户端登录快照切换。
//! 登录文件是 Electron safeStorage（`v10` + AES-256-GCM）；切换只读当前明文 → 合并目标账号字段 →
//! 用当前密钥重新封装 → 备份、原子写、读回校验（失败还原）→ 启动客户端。
//! 积分与每日积分活动在后台查询和领取；国际版请求需带客户端的设备身份（见 `identity`）。
//! 查询或领取失败只影响对应结果，不影响账号切换。

mod api;
pub(crate) mod campaign;
mod detect;
mod guide;
mod identity;
mod paths;
mod secure;
mod store;
mod umid;
mod version;
pub(crate) use guide::account_handoff;

use self::{
    paths::Locations,
    store::{AccountStore, Identity},
};
use crate::core::{
    model::{
        Account, CheckinState, ClaimOutcome, Credits, CreditsState, Edition, PlatformId,
        PlatformKind,
    },
    platform::{Installation, Platform, PlatformError},
    process, secret,
};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// 供界面在用户主动点击“查看中国站活动规则”后使用，不附带账号、参数或回调。
pub(crate) const GUIDE_URL: &str = "https://docs.qoder.cn/events/100credits";
pub(crate) const GUIDE: &str = "在 Qoder CN 客户端点左下角头像 → 权益中心，手动核对活动。余额见中国站官网头像 → Settings → Usage。资格与领取状态以当前账号页面为准。";

pub(crate) struct Qoder {
    id: PlatformId,
    locations: Locations,
    store: AccountStore,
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

impl Qoder {
    pub(crate) fn new(edition: Edition) -> Result<Self, PlatformError> {
        let locations = Locations::for_edition(edition)?;
        Ok(Self::from_locations(locations))
    }

    pub(crate) fn from_locations(locations: Locations) -> Self {
        let store = AccountStore::new(locations.clone());
        Self {
            id: PlatformId::new(PlatformKind::Qoder, locations.edition()),
            locations,
            store,
            #[cfg(test)]
            fixture: None,
        }
    }

    fn edition_label(&self) -> &'static str {
        paths::edition_label(self.id.edition)
    }

    fn running(&self) -> Result<bool, PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            return Ok(fixture.running);
        }
        paths::client_running(self.id.edition)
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

    fn refuse_running(&self) -> Result<(), PlatformError> {
        if self.running()? {
            return Err(PlatformError::Message(format!(
                "{} 正在运行。请先在客户端保存工作并完全退出，再切换账号。",
                self.edition_label()
            )));
        }
        Ok(())
    }

    fn same_exe(left: &std::path::Path, right: &std::path::Path) -> bool {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }

    /// 只收集可执行路径与已核验安装一致的本区服进程；出现未知/其他位置进程时拒绝关闭。
    fn running_executables(&self, install: &paths::Install) -> Result<Vec<PathBuf>, PlatformError> {
        let label = self.edition_label();
        let mut paths: Vec<PathBuf> = Vec::new();
        for info in process::find_by_image(paths::exe_name(self.id.edition))? {
            let exe = info.executable.as_deref().ok_or_else(|| {
                PlatformError::Message(format!(
                    "无法核实运行中的 {label} 客户端位置，未关闭。请手动退出后重试。"
                ))
            })?;
            if !Self::same_exe(exe, &install.executable) {
                return Err(PlatformError::Message(format!(
                    "检测到其他位置或无法核实的 {label} 客户端进程，未关闭。请手动退出后重试。"
                )));
            }
            if !paths.iter().any(|seen| Self::same_exe(seen, exe)) {
                paths.push(exe.to_path_buf());
            }
        }
        Ok(paths)
    }

    /// 关闭正在运行的本区服客户端：先温和请求关闭，超时后只结束已核验路径的进程。
    fn close_running(&mut self, install: &paths::Install) -> Result<(), PlatformError> {
        #[cfg(test)]
        if let Some(fixture) = &mut self.fixture {
            fixture.running = false;
            return Ok(());
        }
        let label = self.edition_label();
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let paths = self.running_executables(install)?;
            if paths.is_empty() {
                if !self.running()? {
                    return Ok(());
                }
                return Err(PlatformError::Message(format!(
                    "{label} 未能退出，未切换。请手动完全退出客户端后重试。"
                )));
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
                        return Err(PlatformError::Message(format!(
                            "{label} 未能退出，未切换。请手动完全退出客户端后重试。"
                        )));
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

    fn locate_required(&self) -> Result<paths::Install, PlatformError> {
        let install = self.locate()?.ok_or(PlatformError::NotInstalled)?;
        // 记住位置供下次客户端未运行时也能找到；失败不影响本次操作。
        let _ = self.locations.remember_install(&install);
        Ok(install)
    }

    fn switch_locked(&mut self, account_id: &str, close_first: bool) -> Result<(), PlatformError> {
        let label = self.edition_label();
        let install = self.locate_required()?;
        let target = self.store.saved_value(account_id)?;
        if let Some(expires) = store::expires_at_ms(&target)
            && expires <= now_ms()
        {
            return Err(PlatformError::Message(format!(
                "这个账号的登录快照已过期，写入后 {label} 会要求重新登录。请在 {label} 重新登录该账号，刷新列表自动导入后再切换。"
            )));
        }
        if self.running()? {
            if !close_first {
                self.refuse_running()?;
            }
            self.close_running(&install)?;
        }

        // 当前登录先入库（已解绑的不自动复活）；登录文件存在但解不开时停止，不覆盖未知状态。
        let current = self.store.read_live_value()?;
        if let Some(value) = &current {
            let identity: Identity = store::identify(value)?;
            let _ = self.store.save_snapshot_locked(&identity, false);
        }
        let expected_token = token_of(&target)
            .ok_or(PlatformError::NotLoggedIn)?
            .to_string();
        let already = current
            .as_ref()
            .and_then(token_of)
            .is_some_and(|token| token == expected_token);

        if !already {
            let base = current.unwrap_or_else(|| target.clone());
            let merged = merge_auth(&base, &target);
            let key = secure::read_key(&self.locations.app_dir())?;
            let plain = serde_json::to_vec(&merged)
                .map_err(|_| PlatformError::Message("无法封装 Qoder 登录状态。".into()))?;
            let encrypted = secure::encrypt_auth(&plain, &key)?;
            let auth_path = self.store.auth_path();
            let previous = previous_auth(&auth_path);
            if let Some(bytes) = &previous {
                secret::write_with_backup(&self.locations.client_backup(), bytes, 3)?;
            }
            secret::write_atomic(&auth_path, &encrypted)?;
            let actual = fs::read(&auth_path)
                .ok()
                .and_then(|bytes| secure::decrypt_auth(&bytes, &key).ok())
                .and_then(|plain| serde_json::from_slice::<Value>(&plain).ok())
                .and_then(|value| token_of(&value).map(str::to_string));
            if actual.as_deref() != Some(expected_token.as_str()) {
                restore_previous(&auth_path, previous.as_deref())?;
                return Err(PlatformError::Message(
                    "写入 Qoder 登录文件后校验失败，已还原原登录状态。请在客户端确认登录后再试。"
                        .into(),
                ));
            }
        }

        if self.launch_client(&install).is_err() {
            return Err(PlatformError::Message(format!(
                "已写回 {label} 的登录文件，但未能启动客户端，请手动打开 {label}。"
            )));
        }
        let _ = self.store.mark_started(account_id);
        Ok(())
    }

    fn saved_token(&self, account_id: &str) -> Result<String, PlatformError> {
        let value = self.store.saved_value(account_id)?;
        value["token"]
            .as_str()
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string)
            .ok_or(PlatformError::NotLoggedIn)
    }

    /// 活动请求用的令牌与设备身份。国际版必须带设备风控身份，服务端才会下发每日积分活动；
    /// 国内版实测无需，继续只发基础请求头。找不到安装时身份记为「未找到组件」，不阻断请求。
    fn campaign_access(
        &self,
        account_id: &str,
    ) -> Result<(String, Option<identity::Identity>), PlatformError> {
        let value = self.store.saved_value(account_id)?;
        let token = token_of(&value)
            .map(str::to_string)
            .ok_or(PlatformError::NotLoggedIn)?;
        if self.id.edition != Edition::International {
            return Ok((token, None));
        }
        let Some(uid) = store::uid_of(&value) else {
            return Ok((token, None));
        };
        let install = self.locate().ok().flatten();
        let identity = identity::resolve(
            install.as_ref(),
            &self.locations.app_dir(),
            self.id.edition,
            &uid,
        );
        Ok((token, Some(identity)))
    }

    fn add_account_locked(&mut self, close_first: bool) -> Result<(), PlatformError> {
        if !close_first {
            self.refuse_running()?;
        }
        let install = self.locate_required()?;
        if close_first && self.running()? {
            self.close_running(&install)?;
        }
        // 先保存当前登录；登录文件存在但解不开时停止。
        if self.store.read_live_value()?.is_some() {
            let _ = self.store.sync_current_locked(false)?;
        }
        let auth_path = self.store.auth_path();
        let previous = previous_auth(&auth_path);
        if auth_path.is_file() {
            if let Some(bytes) = &previous {
                secret::write_with_backup(&self.locations.client_backup(), bytes, 3)?;
            }
            fs::remove_file(&auth_path).map_err(|_| {
                PlatformError::Message("无法清除 Qoder 当前登录状态，未启动客户端。".into())
            })?;
        }
        if self.launch_client(&install).is_err() {
            if let Some(bytes) = previous {
                let _ = secret::write_atomic(&auth_path, &bytes);
            }
            return Err(PlatformError::Message(format!(
                "未能启动 {} 进入登录，已恢复原登录文件。请在客户端手动完成登录。",
                self.edition_label()
            )));
        }
        Ok(())
    }
}

/// 把目标账号的登录字段合并进当前明文，保留当前明文里快照没有的未知字段。
fn merge_auth(base: &Value, target: &Value) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    if let Some(target) = target.as_object() {
        for key in [
            "token",
            "tokenType",
            "refreshToken",
            "expiresAt",
            "refreshTokenExpiresAt",
            "authenticationContext",
        ] {
            if let Some(value) = target.get(key) {
                out.insert(key.to_string(), value.clone());
            }
        }
    }
    let mut user = out
        .get("user")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(target_user) = target["user"].as_object() {
        for (key, value) in target_user {
            user.insert(key.clone(), value.clone());
        }
    }
    out.insert("user".to_string(), Value::Object(user));
    Value::Object(out)
}

fn token_of(value: &Value) -> Option<&str> {
    value["token"]
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

impl Platform for Qoder {
    fn id(&self) -> PlatformId {
        self.id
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
        // 登录文件读不到/写了一半时静默降级，不影响已保存账号。
        let _ = self.store.sync_current(true);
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
        let token = match self.saved_token(account_id) {
            Ok(token) => token,
            Err(PlatformError::NotLoggedIn) => return Ok(CreditsState::NeedsLogin),
            Err(error) => return Err(error),
        };
        match api::fetch_credits(self.id.edition, &token) {
            Ok(total) => Ok(CreditsState::Ready(Credits {
                total,
                unlimited: false,
                updated_at: SystemTime::now(),
            })),
            Err(api::FetchError::NeedsLogin) => Ok(CreditsState::NeedsLogin),
            Err(api::FetchError::Unavailable | api::FetchError::NeedsIdentity(_)) => {
                Ok(CreditsState::Unavailable("积分暂不可用，稍后再试。".into()))
            }
        }
    }

    fn refresh_checkin(&mut self, account_id: &str) -> Result<CheckinState, PlatformError> {
        let Ok((token, identity)) = self.campaign_access(account_id) else {
            return Ok(CheckinState::Unavailable);
        };
        match api::fetch_checkin(self.id.edition, &token, identity.as_ref()) {
            Ok(state) => Ok(state),
            Err(api::FetchError::NeedsIdentity(reason)) => Err(PlatformError::Message(reason)),
            Err(_) => Ok(CheckinState::Unavailable),
        }
    }

    fn claim_daily(&mut self, account_id: &str) -> Result<ClaimOutcome, PlatformError> {
        let (token, identity) = self.campaign_access(account_id)?;
        api::claim_all(self.id.edition, &token, identity.as_ref())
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
        self.store.unbind(account_id)
    }

    fn export_accounts(&self) -> Result<String, PlatformError> {
        self.store.export_accounts()
    }

    fn import_accounts(&mut self, payload: &str) -> Result<usize, PlatformError> {
        self.store.import_accounts(payload)
    }
}

fn previous_auth(auth_path: &std::path::Path) -> Option<Vec<u8>> {
    fs::read(auth_path).ok().filter(|bytes| !bytes.is_empty())
}

/// 校验失败时写回操作前读到的原密文；原先没有登录文件则删除。
fn restore_previous(
    auth_path: &std::path::Path,
    previous: Option<&[u8]>,
) -> Result<(), PlatformError> {
    match previous {
        Some(bytes) => {
            secret::write_atomic(auth_path, bytes)?;
            Ok(())
        }
        None => {
            let _ = fs::remove_file(auth_path);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_probe {
    //! 真实环境只读探针：默认忽略，手动运行
    //! `cargo test --locked --offline platforms::qoder::live_probe -- --ignored --nocapture`。
    //! 只读客户端登录并写入临时状态目录；不切换账号、不启动或关闭客户端、不打印凭据正文。

    use super::*;

    #[test]
    #[ignore = "需要本机真实 Qoder 安装与登录；只读探测，不切换账号"]
    fn live_probe_read_only() {
        let scratch = std::env::temp_dir().join(format!(
            "cadt-perch-qoder-live-{}",
            secret::random_hex(6).unwrap_or_default()
        ));
        for edition in [Edition::China, Edition::International] {
            println!("=== qoder {edition:?} ===");
            let mut locations = match Locations::for_edition(edition) {
                Ok(locations) => locations,
                Err(error) => {
                    println!("locations: {error}");
                    continue;
                }
            };
            locations.state = scratch.join(PlatformId::new(PlatformKind::Qoder, edition).key());
            let mut client = Qoder::from_locations(locations);
            match client.detect() {
                Ok(install) => {
                    println!(
                        "detect: version_present={} running={}",
                        !install.version.is_empty(),
                        install.running
                    )
                }
                Err(error) => println!("detect: {error}"),
            }
            match client.store.read_live_value() {
                Ok(Some(value)) => match store::identify(&value) {
                    Ok(identity) => println!(
                        "live: key_kind={} expires_present={} expired={}",
                        if identity.key.starts_with("identity-") {
                            "hashed"
                        } else {
                            "uid"
                        },
                        store::expires_at_ms(&value).is_some(),
                        store::expires_at_ms(&value).is_some_and(|expires| expires <= now_ms())
                    ),
                    Err(error) => println!("live: identify failed ({error})"),
                },
                Ok(None) => println!("live: not logged in"),
                Err(error) => println!("live: {error}"),
            }
            match client.accounts() {
                Ok(accounts) => {
                    for account in &accounts {
                        println!(
                            "account: label_present={} detail_masked={} current={}",
                            !account.label.is_empty(),
                            crate::core::model::detail_text(&account.detail, true).contains('*')
                                || account.detail.is_empty(),
                            account.current
                        );
                    }
                    println!("account_count={}", accounts.len());
                    for account in &accounts {
                        match client.refresh_credits(&account.id) {
                            Ok(CreditsState::Ready(credits)) => {
                                println!(
                                    "credits: ok total={} unlimited={}",
                                    credits.total, credits.unlimited
                                )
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
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    #[test]
    #[ignore = "需要本机真实 Qoder 安装与登录；只读生成设备身份并查询活动列表，不领取"]
    fn live_probe_device_identity_read_only() {
        //! 用国内版账号核对设备身份链路（组件定位、验签、运行、请求头被服务端接受）。
        //! 只调用只读的活动列表接口，对比带与不带身份头的结果；不输出令牌与身份值。
        let scratch = std::env::temp_dir().join(format!(
            "cadt-perch-qoder-identity-live-{}",
            secret::random_hex(6).unwrap_or_default()
        ));
        let mut locations = Locations::for_edition(Edition::China).expect("cn locations");
        locations.state = scratch.join(PlatformId::new(PlatformKind::Qoder, Edition::China).key());
        let client = Qoder::from_locations(locations);
        let install = client.locate().ok().flatten();
        println!(
            "install: {}",
            install
                .as_ref()
                .map(|install| format!(
                    "{} ({})",
                    paths::edition_label(Edition::China),
                    install.version
                ))
                .unwrap_or_else(|| "not found".into())
        );
        let value = client
            .store
            .read_live_value()
            .ok()
            .flatten()
            .and_then(|value| store::identify(&value).ok())
            .expect("logged in");
        let identity = identity::resolve(
            install.as_ref(),
            &client.locations.app_dir(),
            Edition::China,
            &value.uid,
        );
        let headers = identity.headers();
        let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        println!("identity headers: {names:?}");
        match identity.risk() {
            Ok(risk) => println!("risk: ok {:?}", risk.lengths()),
            Err(failure) => println!("risk: unavailable ({failure:?})"),
        }
        let with = identity.risk().is_ok().then_some(&identity);
        let token = token_of(&value.value).expect("token");
        for (label, identity) in [("base", None), ("identity", with)] {
            match api::fetch_campaigns(Edition::China, token, identity) {
                Ok(campaigns) => println!(
                    "campaigns[{label}]: has_credit={} claimable={}",
                    campaigns.has_credit_campaign,
                    campaigns.claimable_ids.len()
                ),
                Err(error) => println!("campaigns[{label}]: {error:?}"),
            }
        }
        let _ = fs::remove_dir_all(&scratch);
    }
}
