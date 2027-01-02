//! 应用层：纯状态机（`state.rs`）与后台任务控制器（本文件）。
//! UI 线程只读状态、发语义动作；阻塞的平台/网络/文件操作都在后台线程执行。

#![allow(dead_code)]

pub(crate) mod account_order;
mod autostart;
mod background;
pub(crate) mod backup;
pub(crate) mod bindings;
pub(crate) mod browser;
mod claims;
mod codex_desktop;
mod codex_reset;
mod codex_warmup;
mod file_dialog;
pub(crate) mod fonts;
pub(crate) mod history;
mod memtrace;
pub(crate) mod minimax;
#[cfg(test)]
mod minimax_picker_tests;
pub(crate) mod official;
pub(crate) mod overview;
mod proxy_pool;
pub(crate) mod reports;
pub(crate) mod scheduler;
pub(crate) mod settings_more;
pub(crate) mod tunnel;
pub(crate) mod update;
pub(crate) use account_order::Place;
pub(crate) use memtrace::MemTrace;
pub mod state;
pub mod types;

pub use state::Workbench;
use types::{CaptchaParam, Command, JobResult, PlatformEvent};

use crate::{
    core::{
        jobs::{JobQueue, JobSender},
        model::{CreditsState, Edition, PlatformId, PlatformKind},
        platform::{Platform, PlatformError},
        secret, settings,
    },
    platforms::{
        antigravity::Antigravity, claude::Claude, codex::Codex, doubao::DoubaoWork,
        minimax::MiniMax, qingyan::Qingyan, qoder::Qoder, trae::Trae, workbuddy::WorkBuddy,
        zcode::ZCode,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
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
    id: PlatformId,
    shared: SharedPlatform,
    gate: Arc<RwLock<()>>,
}

/// WorkBuddy 保持原有顺序，并按已验证能力注册其他区服。
pub const PLATFORMS: [PlatformId; 13] = [
    PlatformId::new(PlatformKind::WorkBuddy, Edition::China),
    PlatformId::new(PlatformKind::WorkBuddy, Edition::International),
    PlatformId::new(PlatformKind::ZCode, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::China),
    PlatformId::new(PlatformKind::Qoder, Edition::International),
    PlatformId::new(PlatformKind::MiniMax, Edition::China),
    PlatformId::new(PlatformKind::MiniMax, Edition::International),
    PlatformId::new(PlatformKind::Codex, Edition::International),
    PlatformId::new(PlatformKind::Antigravity, Edition::International),
    PlatformId::new(PlatformKind::Claude, Edition::International),
    PlatformId::new(PlatformKind::ZhipuQingyan, Edition::China),
    PlatformId::new(PlatformKind::Trae, Edition::China),
    PlatformId::new(PlatformKind::DoubaoWork, Edition::China),
];

enum AppEvent {
    Reset(Box<codex_reset::Event>),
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
    UsageExported(bool),
    CodexAutoWarmup {
        since: std::time::Instant,
        account_id: String,
        result: Result<String, PlatformError>,
        /// 预热结束时该账号最近一次成功预热的锚点（在后台线程读取，界面帧不再读盘）。
        anchor: Option<crate::platforms::codex::WarmupAnchor>,
    },
    /// Codex 自动预热排期锚点缓存读取完成。
    CodexWarmupAnchors(BTreeMap<String, crate::platforms::codex::WarmupAnchor>),
    /// 单个账号的预热锚点后台重读完成（手动预热后刷新缓存）。
    CodexWarmupAnchor {
        account_id: String,
        anchor: Option<crate::platforms::codex::WarmupAnchor>,
    },
    PreserveStatus(String),
    /// 「额度历史」读取完成；结果只含时间与数值。
    History {
        platform: PlatformId,
        account_id: String,
        chart: crate::core::history::Chart,
    },
    /// 反代账号池状态读取完成；只有脱敏后的行。
    ProxyPool(Vec<types::PoolRow>),
    /// 开机自启的实际状态读取完成。
    AutostartStatus(Result<crate::core::autostart::Status, String>),
    /// 开机自启开关的写入结果。
    AutostartSet(bool, Result<(), String>),
    /// 整库备份的导出结果；Err 为整份文件没做成的原因。
    BackupExported(Result<backup::Report, String>),
    /// 备份文件已解密（或失败）；解密后的文档含明文凭据，只在后台线程与控制器之间传递。
    BackupInspected(Result<backup::Inspected, String>),
    /// 整库恢复完成，附逐平台结果。
    BackupRestored(backup::Report),
    /// 各份 Codex 配置的绑定状态读取完成。
    BindingsRead(Vec<bindings::Row>),
    /// 一次绑定 / 解除绑定的写入完成；随后会再读一次状态。
    BindingDone {
        label: String,
        bind: bool,
        result: Result<(), String>,
    },
    /// 手动检查更新的结果（版本号或可读失败原因）。
    UpdateChecked(Result<crate::core::update::Outcome, String>),
    /// 定时自动领取：兜底读取桌面账号列表完成。
    ScheduleAccountsLoaded {
        request: u64,
        result: Result<Vec<String>, String>,
    },
    /// 定时自动领取：单个账号每日签到结果。
    ScheduleDailyStep {
        request: u64,
        account_id: String,
        outcome: scheduler::runner::AccountOutcome,
    },
    /// 定时自动领取：ZCode 活动套餐查询可领项结果。
    ScheduleZCodeOffers {
        request: u64,
        account_id: String,
        outcome: scheduler::runner::ZCodeOffersOutcome,
    },
    /// 定时自动领取：ZCode 活动套餐准备结果。
    ScheduleZCodePrepared {
        request: u64,
        account_id: String,
        plan_id: String,
        outcome: Box<scheduler::runner::ZCodePrepareOutcome>,
    },
    /// 定时自动领取：ZCode 活动套餐提交结果。
    ScheduleZCodeSubmitted {
        request: u64,
        account_id: String,
        plan_id: String,
        outcome: scheduler::runner::ZCodeSubmitOutcome,
    },
    /// 定时自动领取：ZCode 独立验证码辅助窗口结果。
    ScheduleCaptcha(u64, crate::captcha::Outcome),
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
    settings: settings::Settings,
    settings_error: Option<String>,
    codex_auto_warmup_next: BTreeMap<String, std::time::Instant>,
    codex_auto_warmup_inflight: Option<codex_warmup::Inflight>,
    codex_auto_warmup_status: Option<String>,
    /// 已确认需要重新登录的账号：暂停自动预热，直到额度可读或手动预热成功。
    codex_auto_warmup_needs_login: BTreeSet<String>,
    /// 各账号的快速重试、断网恢复与常规退避状态。
    codex_auto_warmup_failures: BTreeMap<String, codex_warmup::RetryState>,
    /// 预热成功后待补发的额度刷新（发起时平台正忙则下一帧重试）。
    codex_auto_warmup_refresh_pending: Option<String>,
    /// 各账号最近一次成功预热的锚点缓存；由后台线程读取、预热完成后更新。
    codex_warmup_anchors: BTreeMap<String, crate::platforms::codex::WarmupAnchor>,
    codex_warmup_last_tick: Option<std::time::SystemTime>,
    /// 预热兜底加载账号列表失败后的下次重试时刻。
    codex_warmup_accounts_retry_at: Option<std::time::Instant>,
    reset: codex_reset::Monitor,
    preserve_status: Option<String>,
    history: Option<history::Session>,
    background: background::State,
    /// 反代账号池的缓存状态；读取在后台线程完成。
    proxy_pool: Vec<types::PoolRow>,
    proxy_pool_at: Option<std::time::Instant>,
    proxy_pool_updated: Option<std::time::SystemTime>,
    proxy_pool_loading: bool,
    /// 开机自启的快捷方式正在后台读取或写入。
    autostart_loading: bool,
    /// 「备份与迁移」弹窗的会话；关闭弹窗即清空，解密出的文档随之释放。
    backup: Option<backup::Session>,
    /// Codex 配置与反代的绑定状态；反代页打开时才有。
    bindings: bindings::Store,
    /// 公网隧道的确认与提示；隧道本身由反代控制器持有。
    tunnel: tunnel::Ui,
    /// 手动检查更新的进行状态与最近一次结果。
    update: update::State,
    /// 定时自动领取调度器（任务列表、随机错峰、失败重试与执行记录）。
    scheduler: scheduler::Scheduler,
}

impl App {
    pub fn new() -> Result<Self, PlatformError> {
        let settings = settings::load();
        crate::core::model::set_masking(settings.mask_contacts);
        let mut workbench = Workbench::new(PLATFORMS);
        workbench.sync_account_proxy(&settings.account_proxy);
        workbench.sync_frozen_accounts(&settings.frozen_accounts);
        let mut platforms = BTreeMap::new();
        for id in PLATFORMS {
            let platform = new_platform(id)?;
            if let Ok(claim) = platform.claim_settings() {
                workbench.seed_claim_settings(id, claim);
            }
            platforms.insert(
                id,
                PlatformSlot {
                    id,
                    shared: Arc::new(Mutex::new(platform)),
                    gate: Arc::new(RwLock::new(())),
                },
            );
        }
        let home = Self::home_path().unwrap_or_default();
        let proxy = crate::proxy::ProxyController::new(&home);
        proxy.set_frozen(settings.frozen_accounts.clone());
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
            proxy,
            claim_flow: claims::ClaimFlow::default(),
            auto_next_probe: BTreeMap::new(),
            auto_last_attempt: BTreeMap::new(),
            settings,
            settings_error: None,
            codex_auto_warmup_next: BTreeMap::new(),
            codex_auto_warmup_inflight: None,
            codex_auto_warmup_status: None,
            codex_auto_warmup_needs_login: BTreeSet::new(),
            codex_auto_warmup_failures: BTreeMap::new(),
            codex_auto_warmup_refresh_pending: None,
            codex_warmup_anchors: BTreeMap::new(),
            reset: Default::default(),
            codex_warmup_last_tick: None,
            codex_warmup_accounts_retry_at: None,
            preserve_status: None,
            history: None,
            background: background::State::default(),
            proxy_pool: Vec::new(),
            proxy_pool_at: None,
            proxy_pool_updated: None,
            proxy_pool_loading: false,
            autostart_loading: false,
            backup: None,
            bindings: bindings::Store::default(),
            tunnel: tunnel::Ui::default(),
            update: update::State::default(),
            scheduler: scheduler::Scheduler::new(secret::state_dir().ok()),
        })
    }

    /// 界面「账号联系方式脱敏」设置是否开启。
    pub(crate) fn mask_contacts(&self) -> bool {
        self.settings.mask_contacts
    }

    /// 界面外观主题（跟随系统 / 浅色 / 深色）。
    pub(crate) fn theme_preference(&self) -> settings::ThemeChoice {
        self.settings.theme
    }

    /// 切换外观主题：立即生效并写入设置文件；高对比度时仍以系统高对比配色为准。
    pub(crate) fn set_theme(&mut self, theme: settings::ThemeChoice) {
        if self.settings.theme == theme {
            return;
        }
        self.settings.theme = theme;
        self.save_settings();
    }

    /// 最近一次保存设置失败的原因；成功保存后清空。
    pub(crate) fn settings_error(&self) -> Option<&str> {
        self.settings_error.as_deref()
    }

    fn save_settings(&mut self) {
        self.settings_error = settings::save(&self.settings)
            .err()
            .map(|_| "设置未能保存到本机，重启栖木后会恢复默认值。".to_string());
    }

    /// 切换联系方式脱敏：立即生效、写入设置文件，并让已缓存的账号列表按新设置重读副标题。
    pub(crate) fn set_mask_contacts(&mut self, on: bool) {
        if self.settings.mask_contacts == on {
            return;
        }
        self.settings.mask_contacts = on;
        crate::core::model::set_masking(on);
        self.save_settings();
        let commands = self.workbench.refresh_details_after_privacy_change();
        self.dispatch(commands);
    }

    /// Codex 切桌面账号时是否保留本地会话（默认开启）。
    pub(crate) fn codex_preserve_sessions(&self) -> bool {
        self.settings.codex_preserve_sessions
    }

    /// Codex 自动预热是否开启（默认关闭）。
    pub(crate) fn codex_auto_warmup(&self) -> bool {
        self.settings.codex_auto_warmup
    }

    /// 最近一次自动预热的运行结果提示（只含时间、别名与简短结果）。
    pub(crate) fn codex_auto_warmup_status(&self) -> Option<&str> {
        self.codex_auto_warmup_status.as_deref()
    }

    pub(crate) fn set_codex_preserve_sessions(&mut self, on: bool) {
        if self.settings.codex_preserve_sessions == on {
            return;
        }
        self.settings.codex_preserve_sessions = on;
        self.save_settings();
    }

    pub(crate) fn set_codex_auto_warmup(&mut self, on: bool) {
        if self.settings.codex_auto_warmup == on {
            return;
        }
        self.settings.codex_auto_warmup = on;
        self.save_settings();
        if !on {
            // 关闭时清空轮次计时，下次开启会立即检查一轮。
            self.codex_auto_warmup_next.clear();
            self.codex_auto_warmup_status = None;
            self.codex_auto_warmup_refresh_pending = None;
            self.codex_auto_warmup_failures.clear();
        } else {
            // 重新开启时给此前被判需重新登录的账号一次重新尝试的机会。
            self.codex_auto_warmup_needs_login.clear();
        }
    }

    /// 自动预热是否只限定在每天指定时段内进行。
    pub(crate) fn codex_auto_warmup_schedule(&self) -> bool {
        self.settings.codex_auto_warmup_schedule
    }

    /// 限定自动预热的起止时间（"HH:MM"）。
    pub(crate) fn codex_auto_warmup_window(&self) -> (&str, &str) {
        (
            self.settings.codex_auto_warmup_start.as_str(),
            self.settings.codex_auto_warmup_end.as_str(),
        )
    }

    pub(crate) fn set_codex_auto_warmup_schedule(&mut self, on: bool) {
        if self.settings.codex_auto_warmup_schedule == on {
            return;
        }
        self.settings.codex_auto_warmup_schedule = on;
        self.save_settings();
    }

    /// 设置限定自动预热的开始或结束时间；格式不对时保留原值并给出提示。
    pub(crate) fn set_codex_auto_warmup_time(&mut self, start: bool, text: &str) {
        let Some((hour, minute)) = settings::parse_clock(text) else {
            self.settings_error = Some("自动预热时段应写成 HH:MM，例如 06:00。".to_owned());
            return;
        };
        let next = format!("{hour:02}:{minute:02}");
        let slot = if start {
            &mut self.settings.codex_auto_warmup_start
        } else {
            &mut self.settings.codex_auto_warmup_end
        };
        if *slot == next {
            return;
        }
        *slot = next;
        self.save_settings();
    }

    /// 自动预热账号列表（已保存的 Codex 桌面账号）：(id, 展示名, 是否参与)。
    /// 从未配置过时全部视为参与；展示名遵循当前的脱敏开关。
    pub(crate) fn codex_warmup_accounts(&self) -> Vec<(String, String, bool)> {
        let selected = self.settings.codex_auto_warmup_accounts.as_deref();
        let masked = crate::core::model::masking();
        self.workbench
            .state(codex_warmup::CODEX)
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|account| account.id.starts_with("cxa-"))
                    .map(|account| {
                        let label = crate::core::model::account_title(
                            &account.label,
                            &account.detail,
                            masked,
                        );
                        let checked = selected.is_none_or(|ids| ids.contains(&account.id));
                        (account.id.clone(), label, checked)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 切换某个账号是否参与自动预热；首次操作时以「全部参与」为起点，只保存显式列表。
    pub(crate) fn toggle_codex_auto_warmup_account(&mut self, account_id: &str) {
        let Some(state) = self.workbench.state(codex_warmup::CODEX) else {
            return;
        };
        let all: Vec<String> = state
            .accounts
            .iter()
            .filter(|account| account.id.starts_with("cxa-"))
            .map(|account| account.id.clone())
            .collect();
        if !all.iter().any(|id| id == account_id) {
            return;
        }
        let mut selected = self
            .settings
            .codex_auto_warmup_accounts
            .clone()
            .unwrap_or_else(|| all.clone());
        // 丢掉已不存在的账号 id，再切换目标账号是否参与。
        selected.retain(|id| all.contains(id));
        if let Some(pos) = selected.iter().position(|id| id == account_id) {
            selected.remove(pos);
        } else {
            selected.push(account_id.to_owned());
        }
        selected.sort();
        self.settings.codex_auto_warmup_accounts = Some(selected);
        self.save_settings();
    }

    /// WorkBuddy 切号保留本地会话（实验，默认关闭）。
    pub(crate) fn workbuddy_preserve_sessions(&self) -> bool {
        self.settings.workbuddy_preserve_sessions
    }

    pub(crate) fn set_workbuddy_preserve_sessions(&mut self, on: bool) {
        if self.settings.workbuddy_preserve_sessions == on {
            return;
        }
        self.settings.workbuddy_preserve_sessions = on;
        self.save_settings();
    }

    /// 最近一次 WorkBuddy 会话保留结果（设置页打开时后台重读）。
    pub(crate) fn preserve_status(&self) -> Option<&str> {
        self.preserve_status.as_deref()
    }

    pub(crate) fn request_preserve_status(&mut self) {
        if self
            .queue
            .spawn(|sink| {
                let text =
                    crate::platforms::workbuddy::preserve_status_summary().unwrap_or_default();
                sink.send(AppEvent::PreserveStatus(text));
            })
            .is_err()
        {
            self.preserve_status = None;
        }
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

    pub(crate) fn proxy_set_strategy(&mut self, strategy: &str) {
        // 界面只从已知选项里发键；不认识的键直接忽略，不让监听带着无效策略重启。
        if !crate::proxy::STRATEGIES
            .iter()
            .any(|(key, _)| *key == strategy)
        {
            return;
        }
        let Some(home) = Self::home_path() else {
            return;
        };
        match self
            .proxy
            .update_settings(&home, |settings| settings.strategy = strategy.to_owned())
        {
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
            strategies: crate::proxy::STRATEGIES,
            strategy: crate::proxy::STRATEGIES
                .iter()
                .position(|(key, _)| *key == self.proxy.settings.strategy)
                .unwrap_or(0),
            pool: self.proxy_pool.clone(),
            pool_updated: self.proxy_pool_updated,
            last_error: self.proxy.last_error.clone().or(stats.last_error.clone()),
            stats,
        }
    }

    pub(crate) fn request_analysis(&mut self) {
        if self.analysis_loading {
            return;
        }
        self.background.next_analysis =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        let home = std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from);
        let Some(home) = home else {
            self.analysis_error = Some("找不到当前用户目录，无法扫描会话日志。".into());
            return;
        };
        self.analysis_loading = true;
        let prices = self.settings.model_prices.clone();
        self.analysis_error = None;
        let spawned = self.queue.spawn(move |sink| {
            let result = std::panic::catch_unwind(|| {
                crate::analysis::collect(&home, std::time::SystemTime::now(), &prices)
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

    /// 临时内存诊断（见 `memtrace.rs`）：各状态表的规模计数，与进程提交量对照用。
    pub(crate) fn trace_counts(&self) -> String {
        let (mut accounts, mut statuses, mut requests) = (0usize, 0usize, 0usize);
        for id in PLATFORMS {
            if let Some(state) = self.workbench.state(id) {
                accounts += state.accounts.len();
                statuses += state.statuses.len();
                requests += state.status_requests.len();
            }
        }
        let sessions = self
            .analysis
            .as_ref()
            .map_or(0, |snapshot| snapshot.sessions.len());
        format!(
            "{accounts},{statuses},{requests},{sessions},{}",
            self.proxy_pool.len()
        )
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
        if self.settings.background_refresh_minutes == 0 {
            let commands = PLATFORMS
                .into_iter()
                .flat_map(|id| self.workbench.preload_overview(id))
                .collect();
            self.dispatch(commands);
        }
        // 启动时核对一次开机自启的实际状态：快捷方式可能被手动删除，或 exe 被移动过。
        self.request_autostart_status();
        // 自动预热的排期锚点在后台线程读取一次，界面帧不再同步读账号库。
        if self
            .queue
            .spawn(|sink| {
                sink.send(AppEvent::CodexWarmupAnchors(
                    crate::platforms::codex::warmup_anchors(),
                ));
            })
            .is_err()
        {
            self.codex_warmup_anchors.clear();
        }
    }

    /// 界面销毁前调用：之后后台结果只入队，不再请求重绘；同时关闭本地反代监听与验证码窗口。
    pub fn detach(&mut self) {
        self.claim_flow.cancel_all();
        self.cancel_schedules();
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
                AppEvent::Reset(event) => self.reset_event(*event),
                AppEvent::CodexDesktop(event) => self.codex_desktop_event(event),
                AppEvent::Captcha(request, outcome) => {
                    self.handle_captcha_outcome(request, outcome);
                }
                AppEvent::Platform(event) => {
                    let platform = event.platform;
                    if platform == codex_warmup::CODEX
                        && let JobResult::ResetCreditUsed {
                            account_id,
                            result: Ok(_) | Err(PlatformError::ResetUncertain(_)),
                            ..
                        } = &event.result
                    {
                        self.reset.manual(account_id);
                    }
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
                            // 成功的额度读数顺手记入历史；状态机本身仍不做 I/O。
                            if let JobResult::Status {
                                request,
                                account_id,
                                credits: Ok(state),
                                ..
                            } = &result
                                && self.workbench.state(platform).is_some_and(|s| {
                                    s.status_requests.get(account_id) == Some(request)
                                })
                            {
                                self.record_history(platform, account_id, state);
                                self.observe_quota(platform, account_id, state);
                                if platform == codex_warmup::CODEX
                                    && let CreditsState::Usage(usage) = state
                                {
                                    self.resume_reset(account_id);
                                    if self.codex_auto_warmup_needs_login.remove(account_id) {
                                        self.codex_auto_warmup_next.remove(account_id);
                                        self.codex_auto_warmup_failures.remove(account_id);
                                    } else if self
                                        .codex_auto_warmup_failures
                                        .get_mut(account_id)
                                        .is_some_and(|retry| retry.recovered(usage.observed_at))
                                        && !self
                                            .codex_auto_warmup_inflight
                                            .as_ref()
                                            .is_some_and(|job| job.for_account(account_id))
                                    {
                                        self.codex_auto_warmup_next.remove(account_id);
                                    }
                                }
                            }
                            // 手动预热成功后同样解除暂停，并在后台线程重读该账号的排期锚点：
                            // 记录由预热命令的线程写入，界面帧不做账号文件 I/O。
                            if let JobResult::WarmedUp {
                                request,
                                account_id,
                                result: Ok(_),
                            } = &result
                                && self
                                    .workbench
                                    .state(platform)
                                    .is_some_and(|s| s.op_requests.get(account_id) == Some(request))
                                && platform == codex_warmup::CODEX
                            {
                                self.codex_auto_warmup_needs_login.remove(account_id);
                                self.codex_auto_warmup_failures.remove(account_id);
                                let anchor_account = account_id.clone();
                                let _ = self.queue.spawn(move |sink| {
                                    let anchor = crate::platforms::codex::last_warmup_anchor(
                                        &anchor_account,
                                    );
                                    sink.send(AppEvent::CodexWarmupAnchor {
                                        account_id: anchor_account,
                                        anchor,
                                    });
                                });
                            }
                            let followups = self.workbench.apply(platform, result);
                            self.workbench.arrange(platform);
                            self.dispatch(followups);
                        }
                    }
                }
                AppEvent::History {
                    platform,
                    account_id,
                    chart,
                } => self.history_loaded(platform, &account_id, Ok(chart)),
                AppEvent::ProxyPool(rows) => self.proxy_pool_loaded(rows),
                AppEvent::AutostartStatus(result) => self.autostart_status_loaded(result),
                AppEvent::AutostartSet(on, result) => self.autostart_set_done(on, result),
                AppEvent::BackupExported(result) => self.backup_exported(result),
                AppEvent::BackupInspected(result) => self.backup_inspected(result),
                AppEvent::BackupRestored(report) => self.backup_restored(report),
                AppEvent::BindingsRead(rows) => self.bindings_read(rows),
                AppEvent::BindingDone {
                    label,
                    bind,
                    result,
                } => {
                    self.binding_done(&label, bind, result);
                }
                AppEvent::OrderLoaded(id, result) => self.workbench.load_order(id, result),
                AppEvent::OrderSaved(id, result) => self.workbench.finish_order(id, result),
                AppEvent::UsageExported(ok) => self.export_finished(ok),
                AppEvent::Analysis(result) => {
                    self.analysis_loading = false;
                    match result {
                        Ok(snapshot) => {
                            self.analysis = Some(*snapshot);
                            self.check_budget();
                            self.analysis_error = None;
                        }
                        Err(error) => self.analysis_error = Some(error),
                    }
                }
                AppEvent::CodexAutoWarmup {
                    since,
                    account_id,
                    result,
                    anchor,
                } => self.codex_auto_warmup_finished(since, account_id, result, anchor),
                AppEvent::CodexWarmupAnchors(anchors) => self.codex_warmup_anchors = anchors,
                AppEvent::CodexWarmupAnchor { account_id, anchor } => match anchor {
                    Some(anchor) => {
                        self.codex_warmup_anchors.insert(account_id, anchor);
                    }
                    None => {
                        self.codex_warmup_anchors.remove(&account_id);
                    }
                },
                AppEvent::PreserveStatus(text) => {
                    self.preserve_status = (!text.is_empty()).then_some(text);
                }
                AppEvent::UpdateChecked(result) => self.update_checked(result),
                AppEvent::ScheduleAccountsLoaded { request, result } => {
                    self.scheduler_accounts_loaded(request, result)
                }
                AppEvent::ScheduleDailyStep {
                    request,
                    account_id,
                    outcome,
                } => self.scheduler_daily_step(request, account_id, outcome),
                AppEvent::ScheduleZCodeOffers {
                    request,
                    account_id,
                    outcome,
                } => self.scheduler_zcode_event(scheduler::zcode::ZCodeEvent::Offers {
                    request,
                    account_id,
                    outcome,
                }),
                AppEvent::ScheduleZCodePrepared {
                    request,
                    account_id,
                    plan_id,
                    outcome,
                } => self.scheduler_zcode_event(scheduler::zcode::ZCodeEvent::Prepared {
                    request,
                    account_id,
                    plan_id,
                    outcome,
                }),
                AppEvent::ScheduleZCodeSubmitted {
                    request,
                    account_id,
                    plan_id,
                    outcome,
                } => self.scheduler_zcode_event(scheduler::zcode::ZCodeEvent::Submitted {
                    request,
                    account_id,
                    plan_id,
                    outcome,
                }),
                AppEvent::ScheduleCaptcha(request, outcome) => {
                    self.scheduler_captcha(request, outcome)
                }
            }
        }
        self.tick_tasks();
        had_events
    }

    /// 窗口空闲时也由主线程定时器调用。队列结果仍由下一帧处理。
    pub(crate) fn tick_tasks(&mut self) {
        self.tick_auto_claim();
        self.tick_codex_auto_warmup();
        self.tick_reset();
        self.tick_schedules();
        self.tick_background();
        self.tick_update();
    }

    pub fn select_platform(&mut self, platform: PlatformId) {
        let commands = self.workbench.select_platform(platform);
        self.dispatch(commands);
    }

    pub(crate) fn resume_client_login(&mut self) {
        let commands = self.workbench.resume_client_login();
        self.dispatch(commands);
    }

    pub fn refresh(&mut self) {
        let commands = self.workbench.refresh();
        self.dispatch(commands);
    }

    /// 只刷新一个账号的额度和签到状态，不重读列表，也不影响其他账号。
    pub(crate) fn refresh_account(&mut self, account_id: &str) {
        let platform = self.workbench.active();
        let commands = self.workbench.auto_refresh_status(platform, account_id);
        self.dispatch(commands);
    }

    /// 设置单个账号的网络出口（直连 / 跟随系统代理），立即保存并按新出口刷新该账号。
    /// 与平台缺省（境外三平台缺省跟随系统代理）相同的选择不写入设置文件。
    pub(crate) fn set_account_proxy_route(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        route: settings::ProxyRoute,
    ) {
        if platform != self.workbench.active() {
            return;
        }
        let key = settings::account_proxy_key(platform, account_id);
        if route == settings::default_proxy_route(platform) {
            self.settings.account_proxy.remove(&key);
        } else {
            self.settings.account_proxy.insert(key, route);
        }
        self.save_settings();
        self.workbench
            .set_account_proxy_route(platform, account_id, route);
        // 在途查询用的是旧出口，必须用新出口重新发起而不是被去重跳过。
        let commands = self.workbench.replace_status(platform, account_id);
        self.dispatch(commands);
    }

    /// 冻结/解冻一个账号：立即保存设置并同步到工作台与反代；冻结时不发任何请求，
    /// 解冻后补一次该账号的只读状态刷新。排序与自定义顺序保持不变。
    pub(crate) fn set_account_frozen(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        frozen: bool,
    ) {
        if platform != self.workbench.active() {
            return;
        }
        let key = settings::frozen_account_key(platform, account_id);
        let changed = if frozen {
            self.settings.frozen_accounts.insert(key)
        } else {
            self.settings.frozen_accounts.remove(&key)
        };
        if !changed {
            return;
        }
        self.save_settings();
        self.workbench
            .set_frozen_account(platform, account_id, frozen);
        let keys = self.workbench.frozen_keys().clone();
        self.proxy.set_frozen(keys);
        self.request_proxy_pool();
        if frozen {
            self.workbench.set_notice(
                platform,
                types::NoticeKind::Info,
                "已冻结：跳过自动刷新、自动领取与反代，仍可手动刷新或单次领取。",
            );
        } else {
            self.workbench
                .set_notice(platform, types::NoticeKind::Info, "已取消冻结。");
            let commands = self.workbench.auto_refresh_status(platform, account_id);
            self.dispatch(commands);
        }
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
        if !commands.is_empty() {
            self.reset.generation += 1;
        }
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
                        crate::platforms::codex::running(),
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
pub(crate) fn new_platform(id: PlatformId) -> Result<Box<dyn Platform + Send>, PlatformError> {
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
        PlatformKind::ZhipuQingyan if id.edition == Edition::China => {
            Box::new(Qingyan::new(id.edition)?)
        }
        PlatformKind::Trae if id.edition == Edition::China => Box::new(Trae::new(id.edition)?),
        PlatformKind::DoubaoWork if id.edition == Edition::China => {
            Box::new(DoubaoWork::new(id.edition)?)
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

/// 独占一个平台实例执行整库备份的导出与恢复：与写操作、列表刷新互斥。只在后台线程调用。
fn exclusive<T>(slot: &PlatformSlot, job: impl FnOnce(&mut dyn Platform) -> T) -> T {
    let _gate = slot
        .gate
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut guard = slot
        .shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    job(&mut **guard)
}

/// 与 [`exclusive`] 相同，但按指定账号的网络出口设置（直连 / 系统代理）执行。
fn exclusive_account<T>(
    slot: &PlatformSlot,
    account_id: &str,
    job: impl FnOnce(&mut dyn Platform) -> T,
) -> T {
    let route = settings::account_proxy_route(slot.id, account_id);
    exclusive(slot, |platform| {
        crate::core::http::with_proxy_route(route, || job(platform))
    })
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

/// 在后台线程里执行一条命令；按账号设置选择直连或系统代理，所有阻塞操作都在这里发生。
/// 调用方负责取得平台访问权（见 `run_shared` 与 `run_status`）。
fn run_command(platform: &mut dyn Platform, command: &Command) -> JobResult {
    let route = match command.account_id() {
        Some(account_id) => settings::account_proxy_route(platform.id(), account_id),
        // 添加账号（OAuth）还没有账号可查：沿用该平台已配置的系统代理，
        // 否则直连被拒的网络里浏览器能完成登录，换取令牌这一步却会被上游拒绝。
        None if matches!(
            command,
            Command::StartOAuth { .. } | Command::CompleteOAuth { .. }
        ) =>
        {
            settings::platform_oauth_route(platform.id())
        }
        None => settings::ProxyRoute::default(),
    };
    crate::core::http::with_proxy_route(route, || execute_command(platform, command))
}

fn execute_command(platform: &mut dyn Platform, command: &Command) -> JobResult {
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
