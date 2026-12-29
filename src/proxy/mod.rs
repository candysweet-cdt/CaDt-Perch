//! 本机 API 反代：把 OpenAI Chat / Responses / Anthropic Messages 兼容请求转换为
//! Codex responses 请求，并用账号库中的 Codex 桌面账号轮换上游。默认只监听 127.0.0.1。

mod catalog;
mod convert;
mod discovery;
mod pool;
mod server;
mod settings;
pub(crate) mod tunnel;
mod upstream;

use crate::{
    app::account_order,
    core::{
        model::{Edition, PlatformId, PlatformKind},
        platform::PlatformError,
    },
    platforms::codex::account_store::{AccountStore, ProxyAccount},
};
/// 预热复用反代的请求归一与模型协议判定（Lite 头必须与 Lite 改写后的请求体成对出现）。
pub(crate) use convert::warmup_payload;
pub(crate) use discovery::is_lite_model;
pub(crate) use settings::{STRATEGIES, Settings};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Instant,
};

const CODEX_ID: PlatformId = PlatformId::new(PlatformKind::Codex, Edition::International);

/// 反代只会用到 Codex 桌面账号；冻结键统一按主设置的 `<平台键>|<账号 id>` 判定。
pub(super) fn is_account_frozen(frozen: &BTreeSet<String>, account_id: &str) -> bool {
    frozen.contains(&crate::core::settings::frozen_account_key(
        CODEX_ID, account_id,
    ))
}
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
    /// 用户主动开启的公网隧道；未开启时为空。
    tunnel: Option<tunnel::Tunnel>,
    /// 已冻结账号键（来自主设置），请求线程与额度线程即时读取，无需重启监听。
    frozen: Arc<Mutex<BTreeSet<String>>>,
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
            tunnel: None,
            frozen: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// 更新冻结账号集合（主设置里的全部冻结键）；反代按 Codex 键过滤，运行中即时生效。
    pub(crate) fn set_frozen(&self, keys: BTreeSet<String>) {
        match self.frozen.lock() {
            Ok(mut guard) => *guard = keys,
            Err(poisoned) => *poisoned.into_inner() = keys,
        }
    }

    /// 当前冻结集合的快照，供账号池状态读取在后台线程使用。
    pub(crate) fn frozen_snapshot(&self) -> BTreeSet<String> {
        match self.frozen.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub(crate) fn start(&mut self, home: &Path) {
        if self.running {
            return;
        }
        self.stop = Arc::new(AtomicBool::new(false));
        self.stats = Arc::new(ProxyStats::default());
        // 账号池状态跨监听重启保留：改端口或策略不会丢掉冷却与会话绑定。
        let (refresh_tx, refresh_rx) = std::sync::mpsc::channel();
        let config = server::Config {
            port: self.settings.port,
            api_key: self.settings.api_key.clone(),
            strategy: self.settings.strategy.clone(),
            home: home.to_path_buf(),
            excluded: self.settings.excluded.clone(),
            frozen: Arc::clone(&self.frozen),
            stop: Arc::clone(&self.stop),
            stats: Arc::clone(&self.stats),
            pool: Arc::clone(&self.pool),
            refresh_tx,
            sync_models: true,
        };
        match server::spawn(config, refresh_rx) {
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
        // 隧道先于监听结束：不让公网地址指向一个已经不在的反代。
        self.tunnel_stop();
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

    /// 公网隧道的当前阶段；没有隧道时为 None。
    pub(crate) fn tunnel_phase(&self) -> Option<tunnel::Phase> {
        self.tunnel.as_ref().map(tunnel::Tunnel::phase)
    }

    /// 启动公网隧道：先结束已有的，再用设置里的 cloudflared.exe 指向本机端口。
    pub(crate) fn tunnel_start(&mut self) -> Result<(), PlatformError> {
        let Some(exe) = self
            .settings
            .cloudflared_path
            .as_deref()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
        else {
            return Err(PlatformError::Message("请先选择 cloudflared.exe。".into()));
        };
        self.tunnel_stop();
        self.tunnel = Some(tunnel::Tunnel::start(Some(exe), self.settings.port));
        Ok(())
    }

    /// 结束公网隧道。反代停止与程序退出时都会先走到这里。
    pub(crate) fn tunnel_stop(&mut self) {
        if let Some(mut tunnel) = self.tunnel.take() {
            tunnel.stop();
        }
    }

    /// 只保存 cloudflared.exe 的位置：不重启监听，也不打断正在运行的隧道。
    pub(crate) fn set_cloudflared(
        &mut self,
        home: &Path,
        path: Option<String>,
    ) -> Result<(), PlatformError> {
        self.settings.cloudflared_path = path;
        settings::save(home, &self.settings)
    }

    pub(crate) fn stats(&self) -> StatsSnapshot {
        self.stats.snapshot()
    }

    /// 账号池状态的共享句柄；配合 [`pool_rows`] 在后台线程读取，界面帧不做账号库 I/O。
    pub(crate) fn pool_handle(&self) -> Arc<Mutex<pool::PoolState>> {
        Arc::clone(&self.pool)
    }

    /// 让某个账号参与 / 退出反代；服务运行中会按新设置重启监听。
    pub(crate) fn toggle_excluded(
        &mut self,
        home: &Path,
        account_id: &str,
    ) -> Result<(), PlatformError> {
        self.update_settings(home, |settings| {
            match settings.excluded.iter().position(|id| id == account_id) {
                Some(at) => {
                    settings.excluded.remove(at);
                }
                None => settings.excluded.push(account_id.to_owned()),
            }
        })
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

/// 反代候选账号：读取 Codex 账号库，并按主界面保存的账号顺序排列。
pub(crate) fn candidates(home: &Path) -> Vec<ProxyAccount> {
    let mut list = AccountStore::new(home)
        .proxy_candidates()
        .unwrap_or_default();
    // 自定义顺序文件位于 `%USERPROFILE%\.cadt-perch\account-order`，与主界面共用。
    let order = account_order::Store::new(Some(home.join(".cadt-perch"))).saved_order(CODEX_ID);
    pool::apply_order(&mut list, &order);
    list
}

/// 读取账号池的当前状态给界面用。会读取账号库（DPAPI 解密），只能在后台线程调用。
pub(crate) fn pool_rows(
    home: &Path,
    pool: &Mutex<pool::PoolState>,
    excluded: &[String],
    frozen: &BTreeSet<String>,
) -> Vec<pool::Row> {
    let state = match pool.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let list = candidates(home);
    let frozen_ids: BTreeSet<String> = list
        .iter()
        .filter(|candidate| is_account_frozen(frozen, &candidate.id))
        .map(|candidate| candidate.id.clone())
        .collect();
    pool::rows(&list, &state, Instant::now(), excluded, &frozen_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_keys_only_match_the_codex_platform() {
        let mut frozen = BTreeSet::new();
        frozen.insert(crate::core::settings::frozen_account_key(CODEX_ID, "cxa-1"));
        frozen.insert(crate::core::settings::frozen_account_key(
            PlatformId::new(PlatformKind::ZCode, Edition::China),
            "cxa-2",
        ));
        assert!(is_account_frozen(&frozen, "cxa-1"));
        assert!(
            !is_account_frozen(&frozen, "cxa-2"),
            "其他平台同名账号不应被反代当成冻结"
        );
    }
}
