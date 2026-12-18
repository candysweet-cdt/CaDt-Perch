//! 本机 API 反代：把 OpenAI Chat / Responses / Anthropic Messages 兼容请求转换为
//! Codex responses 请求，并用账号库中的 Codex 桌面账号轮换上游。默认只监听 127.0.0.1。

mod catalog;
mod convert;
mod pool;
mod server;
mod settings;
mod upstream;

use crate::core::platform::PlatformError;
pub(crate) use settings::{STRATEGIES, Settings, strategy_label};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
};

#[derive(Default)]
pub(crate) struct ProxyStats {
    pub requests: AtomicU64,
    pub errors: AtomicU64,
    pub active: AtomicUsize,
    last_error: Mutex<Option<String>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StatsSnapshot {
    pub requests: u64,
    pub errors: u64,
    pub active: usize,
    pub last_error: Option<String>,
}

impl ProxyStats {
    pub(crate) fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            requests: self.requests.load(Ordering::Acquire),
            errors: self.errors.load(Ordering::Acquire),
            active: self.active.load(Ordering::Acquire),
            last_error: self.last_error.lock().ok().and_then(|guard| guard.clone()),
        }
    }
    pub(crate) fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.last_error.lock() {
            let mut text: String = message.into().chars().take(200).collect();
            if let Some(last) = guard.as_ref()
                && last == &text
            {
                return;
            }
            text.shrink_to_fit();
            *guard = Some(text);
        }
    }
}

pub(crate) struct ProxyController {
    pub settings: Settings,
    stop: Arc<AtomicBool>,
    stats: Arc<ProxyStats>,
    pool: Arc<Mutex<pool::PoolState>>,
    handle: Option<JoinHandle<()>>,
    pub running: bool,
    pub bound_port: Option<u16>,
    pub last_error: Option<String>,
}

impl ProxyController {
    pub(crate) fn new(home: &Path) -> Self {
        let (settings, last_error) = match settings::load_or_create(home) {
            Ok(settings) => (settings, None),
            Err(error) => (Settings::default(), Some(error.to_string())),
        };
        Self {
            settings,
            stop: Arc::new(AtomicBool::new(false)),
            stats: Arc::new(ProxyStats::default()),
            pool: Arc::new(Mutex::new(pool::PoolState::default())),
            handle: None,
            running: false,
            bound_port: None,
            last_error,
        }
    }

    pub(crate) fn start(&mut self, home: &Path) {
        if self.running {
            return;
        }
        self.stop = Arc::new(AtomicBool::new(false));
        self.stats = Arc::new(ProxyStats::default());
        self.pool = Arc::new(Mutex::new(pool::PoolState::default()));
        let config = server::Config {
            port: self.settings.port,
            api_key: self.settings.api_key.clone(),
            strategy: self.settings.strategy.clone(),
            home: home.to_path_buf(),
            stop: Arc::clone(&self.stop),
            stats: Arc::clone(&self.stats),
            pool: Arc::clone(&self.pool),
        };
        match server::spawn(config) {
            Ok(handle) => {
                self.handle = Some(handle);
                self.bound_port = Some(self.settings.port);
                self.running = true;
                self.last_error = None;
            }
            Err(message) => {
                self.running = false;
                self.last_error = Some(message);
            }
        }
    }

    pub(crate) fn stop(&mut self) {
        if !self.running && self.handle.is_none() {
            return;
        }
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.running = false;
        self.bound_port = None;
    }

    pub(crate) fn stats(&self) -> StatsSnapshot {
        self.stats.snapshot()
    }

    /// 正在运行时先停止服务、保存设置，再按新设置重新启动。
    pub(crate) fn update_settings(
        &mut self,
        home: &Path,
        update: impl FnOnce(&mut Settings),
    ) -> Result<(), PlatformError> {
        let was_running = self.running;
        self.stop();
        update(&mut self.settings);
        let saved = settings::save(home, &self.settings);
        if was_running {
            self.start(home);
        }
        saved
    }

    pub(crate) fn regenerate_key(&mut self, home: &Path) -> Result<(), PlatformError> {
        self.update_settings(home, |settings| {
            let _ = settings::regenerate_key(settings);
        })
    }
}
