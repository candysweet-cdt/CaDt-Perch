//! 反代「账号池」：后台读取候选账号的额度与冷却状态，缓存给界面；服务运行中定期刷新。
//! 读取账号库（含 DPAPI 解密）只在后台线程做，界面帧只消费缓存。

use super::{App, AppEvent, types};
use std::time::{Duration, Instant, SystemTime};

/// 服务运行中的刷新间隔。
const RUNNING_EVERY: Duration = Duration::from_secs(10);
/// 服务未运行时只是展示账号名单，更新很慢。
const IDLE_EVERY: Duration = Duration::from_secs(300);

impl App {
    /// 后台读取一次账号池状态；已有读取在途时不重复发起。
    pub(crate) fn request_proxy_pool(&mut self) {
        if self.proxy_pool_loading {
            return;
        }
        let Some(home) = Self::home_path() else {
            return;
        };
        self.proxy_pool_loading = true;
        let pool = self.proxy.pool_handle();
        let excluded = self.proxy.settings.excluded.clone();
        let frozen = self.proxy.frozen_snapshot();
        let spawned = self.queue.spawn(move |sink| {
            // 回传的只有脱敏后的行：别名、计划与额度读数。
            let rows: Vec<types::PoolRow> =
                crate::proxy::pool_rows(&home, &pool, &excluded, &frozen)
                    .into_iter()
                    .map(|row| types::PoolRow {
                        id: row.id,
                        label: row.label,
                        plan_type: row.plan_type,
                        included: row.included,
                        frozen: row.frozen,
                        long: row.long,
                        short: row.short,
                        cooldown_secs: row.cooldown_left.map(|left| left.as_secs()),
                    })
                    .collect();
            sink.send(AppEvent::ProxyPool(rows));
        });
        if spawned.is_err() {
            self.proxy_pool_loading = false;
        }
    }

    /// 让某个账号参与 / 退出反代；服务运行中会按新设置重启监听。
    pub(crate) fn proxy_toggle_account(&mut self, account_id: &str) {
        let Some(home) = Self::home_path() else {
            return;
        };
        match self.proxy.toggle_excluded(&home, account_id) {
            Ok(()) => self.proxy.last_error = None,
            Err(error) => self.proxy.last_error = Some(error.to_string()),
        }
        self.request_proxy_pool();
    }

    /// 每帧调用：服务运行时定期刷新账号池状态，未运行时只偶尔更新名单。
    pub(super) fn tick_proxy_pool(&mut self) {
        let every = if self.proxy.running {
            RUNNING_EVERY
        } else {
            IDLE_EVERY
        };
        let due = self.proxy_pool_at.is_none_or(|at| at.elapsed() >= every);
        if due {
            self.request_proxy_pool();
        }
    }

    pub(super) fn proxy_pool_loaded(&mut self, rows: Vec<types::PoolRow>) {
        self.proxy_pool_loading = false;
        self.proxy_pool_at = Some(Instant::now());
        self.proxy_pool_updated = Some(SystemTime::now());
        self.proxy_pool = rows;
    }
}
