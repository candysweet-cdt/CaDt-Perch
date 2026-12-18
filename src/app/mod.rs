//! 应用层：纯状态机（`state.rs`）与后台任务控制器（本文件）。
//! UI 线程只读状态、发语义动作；阻塞的平台/网络/文件操作都在后台线程执行。

#![allow(dead_code)]

mod account_order;
pub(crate) mod browser;
mod claims;
mod codex_desktop;
mod file_dialog;
pub(crate) mod fonts;
pub(crate) mod minimax;
#[cfg(test)]
mod minimax_picker_tests;
pub(crate) mod official;
pub(crate) use account_order::Place;
pub mod state;
pub mod types;

pub use state::Workbench;
use types::{CaptchaParam, Command, JobResult, PlatformEvent};

use crate::{
    core::{
        jobs::{JobQueue, JobSender},
        model::{Edition, PlatformId, PlatformKind},
        platform::{Platform, PlatformError},
        secret,
    },
    platforms::{
        antigravity::Antigravity, claude::Claude, codex::Codex, minimax::MiniMax, qoder::Qoder,
        workbuddy::WorkBuddy, zcode::ZCode,
    },
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// 后台线程共享的平台实例；写操作与列表刷新经由它独占执行。
pub type SharedPlatform = Arc<Mutex<Box<dyn Platform + Send>>>;

/// 同一平台的后台执行槽位：共享实例负责写操作与列表刷新；
/// 读写闸门让各账号的状态查询并行，同时与写操作互斥。
#[derive(Clone)]
struct PlatformSlot {
    shared: SharedPlatform,
    gate: Arc<RwLock<()>>,
}

/// WorkBuddy 保持原有顺序，并按已验证能力注册其他区服。
pub const PLATFORMS: [PlatformId; 10] = [
    PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
    PlatformId::new(PlatformKind::WorkBuddy, Edition::International),
    PlatformId::new(PlatformKind::ZCode, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::International),
    PlatformId::new(PlatformKind::MiniMax, Edition::China),
    PlatformId::new(PlatformKind::MiniMax, Edition::International),
    PlatformId::new(PlatformKind::Antigravity, Edition::International),
    PlatformId::new(PlatformKind::Codex, Edition::International),
    PlatformId::new(PlatformKind::Claude, Edition::International),
];

enum AppEvent {
    CodexDesktop(codex_desktop::Event),
    MiniMax(minimax::Event),
    Browser(browser::Event),
    OfficialGuide(PlatformId, bool),
    Captcha(u64, crate::captcha::Outcome),
    Platform(Box<PlatformEvent>),
    OrderLoaded(
        PlatformId,
        Result<account_order::Order, account_order::OrderError>,
    ),
    OrderSaved(
        PlatformId,
        Result<account_order::Order, account_order::OrderError>,
    ),
    Analysis(Result<Box<crate::analysis::Snapshot>, String>),
}

/// 应用控制器：持有状态机、平台实例与后台任务队列；只在主线程调用。
pub struct App {
    workbench: Workbench,
    platforms: BTreeMap<PlatformId, PlatformSlot>,
    queue: JobQueue<AppEvent>,
    orders: account_order::Store,
    guide_opener: fn(official::Link) -> bool,
    browser_store: browser::Store,
    edge: browser::Engine,
    minimax_oauth: BTreeMap<PlatformId, (u64, Arc<AtomicBool>)>,
    next_oauth_session: u64,
    analysis: Option<crate::analysis::Snapshot>,
    analysis_loading: bool,
    analysis_error: Option<String>,
    proxy: crate::proxy::ProxyController,
    claim_flow: claims::ClaimFlow,
    auto_next_probe: BTreeMap<PlatformId, std::time::Instant>,
    auto_last_attempt: BTreeMap<PlatformId, std::time::Instant>,
}

impl App {
    pub fn new() -> Result<Self, PlatformError> {
        let mut workbench = Workbench::new(PLATFORMS);
        let mut platforms = BTreeMap::new();
        for id in PLATFORMS {
            let platform = new_platform(id)?;
            if let Ok(settings) = platform.claim_settings() {
                workbench.seed_claim_settings(id, settings);
            }
            platforms.insert(
                id,
                PlatformSlot {
                    shared: Arc::new(Mutex::new(platform)),
                    gate: Arc::new(RwLock::new(())),
                },
            );
        }
        let home = Self::home_path().unwrap_or_default();
        Ok(Self {
            workbench,
            platforms,
            queue: JobQueue::new(),
            orders: account_order::Store::new(secret::state_dir().ok()),
            guide_opener: official::Link::open,
            browser_store: browser::Store::new(secret::state_dir().ok()),
            edge: browser::Engine::production(),
            minimax_oauth: BTreeMap::new(),
            next_oauth_session: 1,
            analysis: None,
            analysis_loading: false,
            analysis_error: None,
            proxy: crate::proxy::ProxyController::new(&home),
            claim_flow: claims::ClaimFlow::default(),
            auto_next_probe: BTreeMap::new(),
            auto_last_attempt: BTreeMap::new(),
        })
    }

    fn home_path() -> Option<std::path::PathBuf> {
        std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
    }

    pub(crate) fn proxy_start(&mut self) {
        let Some(home) = Self::home_path() else {
            self.proxy.last_error = Some("找不到当前用户目录。".into());
            return;
        };
        self.proxy.start(&home);
    }

    pub(crate) fn proxy_stop(&mut self) {
        self.proxy.stop();
        self.proxy.last_error = None;
    }

    pub(crate) fn proxy_next_strategy(&mut self) {
        let Some(home) = Self::home_path() else {
            return;
        };
        let current = self.proxy.settings.strategy.clone();
        let index = crate::proxy::STRATEGIES
            .iter()
            .position(|(key, _)| *key == current)
            .unwrap_or(0);
        let next = crate::proxy::STRATEGIES[(index + 1) % crate::proxy::STRATEGIES.len()].0;
        match self.proxy.update_settings(&home, |settings| {
            settings.strategy = next.to_owned();
        }) {
            Ok(()) => self.proxy.last_error = None,
            Err(error) => self.proxy.last_error = Some(error.to_string()),
        }
    }

    pub(crate) fn proxy_new_key(&mut self) {
        let Some(home) = Self::home_path() else {
            return;
        };
        match self.proxy.regenerate_key(&home) {
            Ok(()) => self.proxy.last_error = None,
            Err(error) => self.proxy.last_error = Some(error.to_string()),
        }
    }

    pub(crate) fn proxy_set_port(&mut self, port: u16) {
        if port < 1024 {
            self.proxy.last_error = Some("端口应在 1024–65535 之间。".into());
            return;
        }
        let Some(home) = Self::home_path() else {
            return;
        };
        match self
            .proxy
            .update_settings(&home, |settings| settings.port = port)
        {
            Ok(()) => {
                if self.proxy.running
                    && !self
                        .proxy
                        .last_error
                        .as_deref()
                        .is_some_and(|e| e.contains("无法监听"))
                {
                    self.proxy.last_error = None;
                }
            }
            Err(error) => self.proxy.last_error = Some(error.to_string()),
        }
    }

    pub(crate) fn proxy_view(&self) -> types::ProxyView {
        let stats = self.proxy.stats();
        types::ProxyView {
            running: self.proxy.running,
            port: self.proxy.bound_port.unwrap_or(self.proxy.settings.port),
            api_key: self.proxy.settings.api_key.clone(),
            strategy: self.proxy.settings.strategy.clone(),
            strategy_label: crate::proxy::strategy_label(&self.proxy.settings.strategy),
            last_error: self.proxy.last_error.clone().or(stats.last_error.clone()),
            stats,
        }
    }

    pub(crate) fn request_analysis(&mut self) {
        if self.analysis_loading {
            return;
        }
        let home = std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from);
        let Some(home) = home else {
            self.analysis_error = Some("找不到当前用户目录，无法扫描会话日志。".into());
            return;
        };
        self.analysis_loading = true;
        self.analysis_error = None;
        let spawned = self.queue.spawn(move |sink| {
            let result = std::panic::catch_unwind(|| {
                crate::analysis::collect(&home, std::time::SystemTime::now())
            })
            .map(Box::new)
            .map_err(|_| "分析任务异常结束。".to_string());
            sink.send(AppEvent::Analysis(result));
        });
        if spawned.is_err() {
            self.analysis_loading = false;
            self.analysis_error = Some("后台任务没有启动，请稍后重试。".into());
        }
    }

    pub(crate) fn analysis_snapshot(&self) -> Option<&crate::analysis::Snapshot> {
        self.analysis.as_ref()
    }

    pub(crate) fn analysis_loading(&self) -> bool {
        self.analysis_loading
    }

    pub(crate) fn analysis_error(&self) -> Option<&str> {
        self.analysis_error.as_deref()
    }

    pub fn workbench(&self) -> &Workbench {
        &self.workbench
    }

    /// 绑定界面唤醒回调并开始首次刷新（界面初始化后由主线程调用）。
    pub fn attach(&mut self, waker: impl Fn() + Send + Sync + 'static) {
        self.queue.attach(waker);
        let browser = self.browser_store.clone();
        if self
            .queue
            .spawn(move |sink| {
                for id in PLATFORMS
                    .into_iter()
                    .filter(|id| browser::Site::active(*id).is_some())
                {
                    sink.send(AppEvent::Browser(browser::Event::Load(
                        id,
                        browser.load(id),
                    )));
                }
            })
            .is_err()
        {
            for id in PLATFORMS {
                self.workbench
                    .browser
                    .apply(browser::Event::Load(id, Err(browser::Error::Read)));
            }
        }
        let disk = self.orders.clone();
        if self
            .queue
            .spawn(move |sink| {
                for id in PLATFORMS
                    .into_iter()
                    .filter(|id| account_order::local_support(*id))
                {
                    sink.send(AppEvent::OrderLoaded(id, disk.load(id)));
                }
            })
            .is_err()
        {
            for id in PLATFORMS {
                self.workbench
                    .load_order(id, Err(account_order::OrderError::Read));
            }
        }
        let commands = self.workbench.refresh();
        self.dispatch(commands);
    }

    /// 界面销毁前调用：之后后台结果只入队，不再请求重绘；同时关闭本地反代监听与验证码窗口。
    pub fn detach(&mut self) {
        self.claim_flow.cancel_all();
        self.queue.detach();
        self.proxy.stop();
    }

    /// 主线程每帧调用：取走全部后台结果并派发后续命令。
    /// 返回是否有结果被处理。
    pub fn drain(&mut self) -> bool {
        let events = self.queue.drain();
        let had_events = !events.is_empty();
        for event in events {
            match event {
                AppEvent::Browser(event) => {
                    if let Some((id, key)) = self.workbench.browser.apply(event)
                        && self.workbench.active() == id
                    {
                        self.open_browser_alias(id, &key);
                    }
                }
                AppEvent::OfficialGuide(id, opened) => self.workbench.finish_guide(id, opened),
                AppEvent::MiniMax(event) => self.minimax_event(event),
                AppEvent::CodexDesktop(event) => self.codex_desktop_event(event),
                AppEvent::Captcha(request, outcome) => {
                    self.handle_captcha_outcome(request, outcome);
                }
                AppEvent::Platform(event) => {
                    let platform = event.platform;
                    match event.result {
                        JobResult::ClaimPrepared {
                            request,
                            account_id,
                            plan_id,
                            result,
                        } => self
                            .handle_claim_prepared(platform, request, account_id, plan_id, result),
                        JobResult::ClaimSubmitted {
                            request,
                            account_id,
                            plan_id,
                            result,
                        } => self
                            .handle_claim_submitted(platform, request, account_id, plan_id, result),
                        JobResult::ClaimSettingsSaved {
                            request,
                            settings,
                            result,
                        } => self
                            .workbench
                            .apply_claim_settings_saved(platform, request, settings, result),
                        result => {
                            let followups = self.workbench.apply(platform, result);
                            self.workbench.arrange(platform);
                            self.dispatch(followups);
                        }
                    }
                }
                AppEvent::OrderLoaded(id, result) => self.workbench.load_order(id, result),
                AppEvent::OrderSaved(id, result) => self.workbench.finish_order(id, result),
                AppEvent::Analysis(result) => {
                    self.analysis_loading = false;
                    match result {
                        Ok(snapshot) => {
                            self.analysis = Some(*snapshot);
                            self.analysis_error = None;
                        }
                        Err(error) => self.analysis_error = Some(error),
                    }
                }
            }
        }
        self.tick_auto_claim();
        had_events
    }

    pub fn select_platform(&mut self, platform: PlatformId) {
        let commands = self.workbench.select_platform(platform);
        self.dispatch(commands);
    }

    pub fn refresh(&mut self) {
        let commands = self.workbench.refresh();
        self.dispatch(commands);
    }

    pub fn select_account(&mut self, account_id: Option<&str>) -> bool {
        let platform = self.workbench.active();
        if browser::Site::active(platform).is_some() {
            return account_id.is_some_and(|id| self.workbench.browser.select(platform, id));
        }
        self.workbench.select_account(account_id)
    }

    pub(crate) fn take_browser_draft(&mut self) -> Option<browser::Draft> {
        self.workbench.browser.take_draft(self.workbench.active())
    }

    pub(crate) fn prepare_browser_alias(&mut self, platform: PlatformId, edit: bool, open: bool) {
        if platform != self.workbench.active() {
            return;
        }
        let Some(ticket) = self.workbench.browser.prepare(platform, edit, open) else {
            return;
        };
        let discover = self.edge.discover;
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::Browser(browser::Event::Discover {
                    platform,
                    ticket,
                    result: discover(),
                }))
            })
            .is_err()
        {
            self.workbench.browser.apply(browser::Event::Discover {
                platform,
                ticket,
                result: Err(browser::Error::Browser),
            });
        }
    }

    pub(crate) fn complete_browser_alias(
        &mut self,
        draft: browser::Draft,
        selection: Option<(String, usize)>,
    ) {
        if draft.platform != self.workbench.active() {
            return;
        }
        let platform = draft.platform;
        if let Some((op, ticket, open)) = self.workbench.browser.save_draft(draft, selection) {
            self.persist_browser_alias(platform, op, ticket, open);
        }
    }

    pub(crate) fn remove_browser_alias(&mut self, platform: PlatformId, id: &str) {
        if platform != self.workbench.active() {
            return;
        }
        if let Some((op, ticket)) = self.workbench.browser.remove(platform, id) {
            self.persist_browser_alias(platform, op, ticket, false);
        }
    }

    fn persist_browser_alias(
        &mut self,
        platform: PlatformId,
        op: browser::Mutation,
        ticket: u64,
        open: bool,
    ) {
        let disk = self.browser_store.clone();
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::Browser(browser::Event::Save {
                    platform,
                    ticket,
                    result: disk.commit(platform, op),
                    open,
                }))
            })
            .is_err()
        {
            self.workbench.browser.apply(browser::Event::Save {
                platform,
                ticket,
                result: Err(browser::Error::Save),
                open: false,
            });
        }
    }

    pub(crate) fn open_browser_alias(&mut self, platform: PlatformId, id: &str) {
        if platform != self.workbench.active() {
            return;
        }
        let Some((site, profile, ticket)) = self.workbench.browser.launch(platform, id) else {
            return;
        };
        let launch = self.edge.launch;
        let key = id.to_string();
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::Browser(browser::Event::Open {
                    platform,
                    ticket,
                    id: key,
                    result: launch(site, &profile),
                }))
            })
            .is_err()
        {
            self.workbench.browser.apply(browser::Event::Open {
                platform,
                ticket,
                id: id.to_string(),
                result: Err(browser::Error::Open),
            });
        }
    }

    pub fn switch_account(&mut self, account_id: &str) {
        let commands = self.workbench.switch_account(account_id);
        self.dispatch(commands);
    }

    pub(crate) fn close_and_switch_account(&mut self, account_id: &str) {
        let commands = self.workbench.close_and_switch_account(account_id);
        self.dispatch(commands);
    }

    /// 用官方 OAuth 设备码添加桌面账号；后台线程负责申请、轮询与入库，不占用平台命令锁。
    pub(crate) fn start_minimax_oauth(&mut self, id: PlatformId) {
        if self.minimax_oauth.contains_key(&id) {
            return;
        }
        let session = self.next_oauth_session;
        self.next_oauth_session += 1;
        if !self.workbench.begin_oauth(id, session) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.minimax_oauth
            .insert(id, (session, Arc::clone(&cancel)));
        let edition = id.edition;
        let spawned = self.queue.spawn(move |sink| {
            let flag = Arc::clone(&cancel);
            let result = {
                let sink = &sink;
                crate::platforms::minimax::run_device_login(
                    edition,
                    |prompt| {
                        sink.send(AppEvent::MiniMax(minimax::Event::OAuthPrompt(
                            id, session, prompt,
                        )));
                    },
                    &|| flag.load(Ordering::Acquire),
                )
            };
            sink.send(AppEvent::MiniMax(minimax::Event::OAuthFinished(
                id, session, result,
            )));
        });
        if spawned.is_err() {
            self.minimax_oauth.remove(&id);
            let commands = self.workbench.oauth_finished(
                id,
                session,
                Err("后台任务没有启动，请稍后重试。".into()),
            );
            self.dispatch(commands);
        }
    }

    pub(crate) fn cancel_minimax_oauth(&mut self, id: PlatformId) {
        if let Some((_, flag)) = self.minimax_oauth.remove(&id) {
            flag.store(true, Ordering::Release);
        }
        self.workbench.cancel_oauth(id);
    }

    pub(crate) fn begin_profile_login(&mut self, account_id: &str) {
        let commands = self.workbench.begin_profile_login(account_id);
        self.dispatch(commands);
    }

    pub(crate) fn open_official_guide(&mut self, id: PlatformId) {
        self.open_official_link(id, official::guide(id).and_then(|g| g.link));
    }

    pub(crate) fn open_minimax_page(&mut self, id: PlatformId, page: official::MiniMaxPage) {
        self.open_official_link(id, page.link(id));
    }

    /// 打开官方设备码授权页；地址已在适配器校验为主机为官方账户站的 https 链接。
    pub(crate) fn open_minimax_oauth_page(&mut self, id: PlatformId) {
        let Some(url) = self
            .workbench
            .state(id)
            .and_then(|state| state.minimax.oauth())
            .and_then(|view| view.url.clone())
        else {
            return;
        };
        if !official::trusted_minimax_auth_url(&url) || !self.workbench.begin_guide(id) {
            return;
        }
        if self
            .queue
            .spawn(move |sink| {
                let opened = official::open_https(&url);
                sink.send(AppEvent::OfficialGuide(id, opened));
            })
            .is_err()
        {
            self.workbench.finish_guide(id, false);
        }
    }

    fn open_official_link(&mut self, id: PlatformId, link: Option<official::Link>) {
        let Some(link) = link else {
            return;
        };
        if !self.workbench.begin_guide(id) {
            return;
        }
        let open = self.guide_opener;
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::OfficialGuide(id, open(link)));
            })
            .is_err()
        {
            self.workbench.finish_guide(id, false);
        }
    }

    pub(crate) fn claim_all(&mut self, id: PlatformId) {
        if id.kind == PlatformKind::ZCode {
            if id == self.workbench.active() {
                self.start_zcode_claim_all(id);
            }
            return;
        }
        let commands = self.workbench.begin_claim_all(id);
        self.dispatch(commands);
    }

    pub(crate) fn codex_usage(&mut self, account_id: &str) {
        let commands = self.workbench.codex_usage(account_id);
        self.dispatch(commands);
    }

    pub fn claim_daily(&mut self, account_id: &str) {
        if self.workbench.active().kind == PlatformKind::ZCode {
            self.start_zcode_claim_daily(account_id);
            return;
        }
        let commands = self.workbench.claim_daily(account_id);
        self.dispatch(commands);
    }

    pub fn remove_account(&mut self, account_id: &str) {
        let commands = self.workbench.remove_account(account_id);
        self.dispatch(commands);
    }

    pub fn rename_account(&mut self, account_id: &str, label: &str) {
        let commands = self.workbench.rename_account(account_id, label);
        self.dispatch(commands);
    }

    pub fn import_current(&mut self) {
        let commands = self.workbench.import_current();
        self.dispatch(commands);
    }

    pub fn add_account(&mut self) {
        let commands = self.workbench.add_account();
        self.dispatch(commands);
    }

    pub(crate) fn close_and_add_account(&mut self) {
        let commands = self.workbench.close_and_add_account();
        self.dispatch(commands);
    }

    pub(crate) fn start_oauth_login(&mut self, platform: PlatformId) {
        if platform != self.workbench.active() {
            return;
        }
        let commands = self.workbench.begin_platform_oauth(platform);
        self.dispatch(commands);
    }

    pub(crate) fn submit_oauth(&mut self, platform: PlatformId, code: String) {
        if platform != self.workbench.active() {
            return;
        }
        let commands = self.workbench.submit_oauth(platform, code);
        self.dispatch(commands);
    }

    pub(crate) fn cancel_oauth(&mut self, platform: PlatformId) {
        self.workbench.cancel_platform_oauth(platform);
    }

    pub(crate) fn open_oauth_url(&mut self, platform: PlatformId) {
        let Some(url) = self
            .workbench
            .state(platform)
            .and_then(|state| state.oauth.as_ref())
            .and_then(|view| view.url.clone())
        else {
            return;
        };
        if !official::trusted_https(&url) {
            return;
        }
        let _ = self.queue.spawn(move |_sink| {
            let _ = official::open_https(&url);
        });
    }

    pub(crate) fn add_api_account(
        &mut self,
        platform: PlatformId,
        label: String,
        base_url: String,
        api_key: String,
        model: String,
    ) {
        if platform != self.workbench.active() {
            return;
        }
        let commands = self
            .workbench
            .begin_add_api(platform, label, base_url, api_key, model);
        self.dispatch(commands);
    }

    pub(crate) fn export_accounts(&mut self, platform: PlatformId) {
        if platform != self.workbench.active() {
            return;
        }
        match file_dialog::save_json(&format!("{}-accounts.json", platform.key())) {
            Ok(Some(path)) => {
                let commands = self.workbench.begin_export_accounts(platform, path);
                self.dispatch(commands);
            }
            Ok(None) => {}
            Err(error) => {
                self.workbench
                    .notify(platform, types::NoticeKind::Danger, error.to_string())
            }
        }
    }

    pub(crate) fn import_accounts_file(&mut self, platform: PlatformId) {
        if platform != self.workbench.active() {
            return;
        }
        match file_dialog::open_json() {
            Ok(Some(path)) => {
                let commands = self.workbench.begin_import_accounts(platform, path);
                self.dispatch(commands);
            }
            Ok(None) => {}
            Err(error) => {
                self.workbench
                    .notify(platform, types::NoticeKind::Danger, error.to_string())
            }
        }
    }

    pub(crate) fn warmup_account(&mut self, account_id: &str) {
        let commands = self.workbench.begin_warmup(account_id);
        self.dispatch(commands);
    }

    pub(crate) fn list_reset_credits(&mut self, account_id: &str) {
        let commands = self.workbench.begin_list_reset_credits(account_id);
        self.dispatch(commands);
    }

    pub(crate) fn use_reset_credit(&mut self, account_id: &str, credit_id: &str) {
        let commands = self
            .workbench
            .begin_consume_reset_credit(account_id, credit_id);
        self.dispatch(commands);
    }

    pub(crate) fn close_reset_cards(&mut self, platform: PlatformId) {
        self.workbench.close_reset_cards(platform);
    }

    pub(crate) fn reorder(&mut self, platform: PlatformId, step: Place) {
        let Some(visible) = self.workbench.begin_order(platform, &step) else {
            return;
        };
        let disk = self.orders.clone();
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::OrderSaved(
                    platform,
                    disk.save(platform, &visible, &step),
                ));
            })
            .is_err()
        {
            self.workbench
                .finish_order(platform, Err(account_order::OrderError::Write));
        }
    }

    fn dispatch(&mut self, commands: Vec<Command>) {
        for command in commands {
            let platform_id = command.platform();
            let Some(slot) = self.platforms.get(&platform_id).cloned() else {
                self.workbench.abort_command(&command);
                continue;
            };
            let job = command.clone();
            let spawned = self.queue.spawn(move |sender: JobSender<AppEvent>| {
                if platform_id.kind == PlatformKind::MiniMax
                    && let Command::Refresh { request, .. } = &job
                {
                    sender.send(AppEvent::MiniMax(minimax::Event::Scanned(
                        platform_id,
                        *request,
                        crate::platforms::minimax::desktop_scan(),
                    )));
                }
                if platform_id.kind == PlatformKind::Codex
                    && let Command::Refresh { request, .. } = &job
                {
                    sender.send(AppEvent::CodexDesktop(codex_desktop::Event::Scanned(
                        platform_id,
                        *request,
                        crate::platforms::codex::desktop::detect(),
                    )));
                }
                let result = match &job {
                    Command::Status {
                        request,
                        account_id,
                        ..
                    } => run_status(&slot.gate, platform_id, *request, account_id),
                    _ => run_shared(&slot, &job),
                };
                sender.send(AppEvent::Platform(Box::new(PlatformEvent {
                    platform: platform_id,
                    result,
                })));
            });
            if spawned.is_err() {
                self.workbench.abort_command(&command);
            }
        }
    }
}

/// 构造一个平台适配器。实例不保存查询相关状态：启动时用于共享实例，
/// 每次状态查询也各自构造独立实例（见 `run_status`）。
fn new_platform(id: PlatformId) -> Result<Box<dyn Platform + Send>, PlatformError> {
    let platform: Box<dyn Platform + Send> = match id.kind {
        PlatformKind::WorkBuddy => Box::new(WorkBuddy::new(id.edition)?),
        PlatformKind::ZCode if id.edition == Edition::China => Box::new(ZCode::new(id.edition)?),
        PlatformKind::Qoder => Box::new(Qoder::new(id.edition)?),
        PlatformKind::MiniMax => Box::new(MiniMax::new(id.edition)?),
        PlatformKind::Codex if id.edition == Edition::International => {
            Box::new(Codex::new(id.edition)?)
        }
        PlatformKind::Antigravity if id.edition == Edition::International => {
            Box::new(Antigravity::new(id.edition)?)
        }
        PlatformKind::Claude if id.edition == Edition::International => {
            Box::new(Claude::new(id.edition)?)
        }
        _ => return Err(PlatformError::Unavailable),
    };
    Ok(platform)
}

/// 写操作与列表刷新独占共享平台实例：先取读写闸门的写锁，再锁共享实例。
fn run_shared(slot: &PlatformSlot, command: &Command) -> JobResult {
    let _gate = slot
        .gate
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut guard = slot
        .shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_command(&mut **guard, command)
}

/// 状态查询各自构造独立平台实例并行执行：只取读写闸门的读锁，与写操作互斥。
/// 查询不共享 `&mut Platform`，因此同一平台的多个账号可以同时请求网络。
fn run_status(
    gate: &RwLock<()>,
    platform_id: PlatformId,
    request: u64,
    account_id: &str,
) -> JobResult {
    let _gate = gate.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let command = Command::Status {
        platform: platform_id,
        request,
        account_id: account_id.to_owned(),
    };
    match new_platform(platform_id) {
        Ok(mut platform) => run_command(&mut *platform, &command),
        // 查询实例构造失败时按该账号查询失败回传，状态机照常结束加载。
        Err(error) => JobResult::Status {
            request,
            account_id: account_id.to_owned(),
            credits: Err(error.clone()),
            checkin: Err(error.clone()),
            offers: Err(error),
        },
    }
}

/// 在后台线程里执行一条命令；所有阻塞操作都在这里发生。
/// 调用方负责取得平台访问权（见 `run_shared` 与 `run_status`）。
fn run_command(platform: &mut dyn Platform, command: &Command) -> JobResult {
    match command {
        Command::Refresh { request, .. } => {
            // 两个只读探测互不依赖：客户端缺失时 register 仍可返回已保存账号。
            let installation = platform.detect();
            let accounts = platform.accounts();
            JobResult::Refreshed {
                request: *request,
                installation,
                accounts,
            }
        }
        Command::Status {
            request,
            account_id,
            ..
        } => {
            // ZCode 先取活动套餐，再查签到；同一适配器实例内缓存可避免重复网络请求。
            let offers = platform.claim_offers(account_id);
            let credits = platform.refresh_credits(account_id);
            let checkin = platform.refresh_checkin(account_id);
            JobResult::Status {
                request: *request,
                account_id: account_id.clone(),
                credits,
                checkin,
                offers,
            }
        }
        Command::PrepareClaim {
            request,
            account_id,
            plan_id,
            ..
        } => JobResult::ClaimPrepared {
            request: *request,
            account_id: account_id.clone(),
            plan_id: plan_id.clone(),
            result: platform.prepare_claim(account_id, plan_id),
        },
        Command::SubmitClaim {
            request,
            account_id,
            plan_id,
            captcha_param,
            captcha_region,
            ..
        } => JobResult::ClaimSubmitted {
            request: *request,
            account_id: account_id.clone(),
            plan_id: plan_id.clone(),
            result: platform.submit_claim(
                account_id,
                plan_id,
                captcha_param.as_ref().map(CaptchaParam::as_str),
                captcha_region.as_deref(),
            ),
        },
        Command::SaveClaimSettings {
            request, settings, ..
        } => {
            let result = platform.set_claim_settings(settings.clone());
            JobResult::ClaimSettingsSaved {
                request: *request,
                settings: settings.clone(),
                result,
            }
        }
        Command::Switch {
            request,
            account_id,
            ..
        } => JobResult::Switched {
            request: *request,
            account_id: account_id.clone(),
            result: platform.switch(account_id),
        },
        Command::SwitchClose {
            request,
            account_id,
            ..
        } => JobResult::Switched {
            request: *request,
            account_id: account_id.clone(),
            result: platform.close_and_switch(account_id),
        },
        Command::ProfileLogin {
            request,
            account_id,
            ..
        } => JobResult::ProfileLogin {
            request: *request,
            account_id: account_id.clone(),
            result: platform.begin_profile_login(account_id),
        },
        Command::BatchClaim {
            platform: id,
            request,
            account_id,
        } => state::claim_all::execute(platform, *id, *request, account_id),
        Command::Claim {
            request,
            account_id,
            ..
        } => JobResult::Claimed {
            request: *request,
            account_id: account_id.clone(),
            result: platform.claim_daily(account_id),
        },
        Command::Remove {
            request,
            account_id,
            ..
        } => JobResult::Removed {
            request: *request,
            account_id: account_id.clone(),
            result: platform.remove(account_id),
        },
        Command::Rename {
            request,
            account_id,
            label,
            ..
        } => JobResult::Renamed {
            request: *request,
            account_id: account_id.clone(),
            label: label.clone(),
            result: platform.rename(account_id, label),
        },
        Command::ImportCurrent { request, .. } => JobResult::Imported {
            request: *request,
            result: platform.import_current(),
        },
        Command::AddAccount { request, .. } => JobResult::Added {
            request: *request,
            result: platform.begin_add_account(),
        },
        Command::AddAccountClose { request, .. } => JobResult::Added {
            request: *request,
            result: platform.close_and_add_account(),
        },
        Command::StartOAuth { request, .. } => JobResult::OAuthStarted {
            request: *request,
            result: platform.start_oauth_login(),
        },
        Command::CompleteOAuth { request, code, .. } => JobResult::OAuthCompleted {
            request: *request,
            result: platform.complete_oauth_login(code),
        },
        Command::ExportAccounts { request, path, .. } => JobResult::Exported {
            request: *request,
            result: platform.export_accounts().and_then(|text| {
                crate::core::secret::write_atomic(path, text.as_bytes()).map_err(|_| {
                    PlatformError::Message("无法写入导出文件，请检查路径和磁盘空间。".into())
                })
            }),
        },
        Command::ImportAccounts { request, path, .. } => JobResult::ImportedAccounts {
            request: *request,
            result: (|| {
                use std::io::Read as _;
                let file = std::fs::File::open(path).map_err(|_| {
                    PlatformError::Message("无法读取导入文件，请检查路径与权限。".into())
                })?;
                let mut bytes = Vec::new();
                file.take(4 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| {
                        PlatformError::Message("无法读取导入文件，请检查路径与权限。".into())
                    })?;
                if bytes.len() > 4 * 1024 * 1024 {
                    return Err(PlatformError::Message("导入文件超过 4 MB 上限。".into()));
                }
                let text = String::from_utf8(bytes)
                    .map_err(|_| PlatformError::Message("导入文件不是 UTF-8 文本。".into()))?;
                platform.import_accounts(&text)
            })(),
        },
        Command::AddApiAccount {
            request,
            label,
            base_url,
            api_key,
            model,
            ..
        } => JobResult::ApiAccountAdded {
            request: *request,
            result: platform.add_api_account(label, base_url, api_key, model),
        },
        Command::Warmup {
            request,
            account_id,
            ..
        } => JobResult::WarmedUp {
            request: *request,
            account_id: account_id.clone(),
            result: platform.warmup(account_id),
        },
        Command::ListResetCredits {
            request,
            account_id,
            ..
        } => JobResult::ResetCredits {
            request: *request,
            account_id: account_id.clone(),
            result: platform.list_reset_credits(account_id),
        },
        Command::ConsumeResetCredit {
            request,
            account_id,
            credit_id,
            ..
        } => JobResult::ResetCreditUsed {
            request: *request,
            account_id: account_id.clone(),
            result: platform.consume_reset_credit(account_id, credit_id),
        },
    }
}
