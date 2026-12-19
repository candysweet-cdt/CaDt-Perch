//! 「额度历史」：把查询到的额度读数落成样本，并在界面请求时后台整理成曲线。
//! 样本只含账号内部标识、时间与数值；写盘在 core::history 的线程里做，界面帧不碰磁盘。

use super::{App, AppEvent};
use crate::core::{
    clock,
    history::{self, Chart},
    model::{CreditsState, PlatformId},
    secret,
};

/// 一次打开的历史弹窗：记着它在等哪个账号的数据，迟到的结果据此丢弃。
#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub(crate) platform: PlatformId,
    pub(crate) account_id: String,
    pub(crate) loading: bool,
    pub(crate) chart: Option<Chart>,
    pub(crate) error: Option<String>,
}

impl App {
    /// 额度查询成功后调用：把读数交给写入线程，不阻塞界面，也不额外发起请求。
    pub(super) fn record_history(
        &self,
        platform: PlatformId,
        account_id: &str,
        credits: &CreditsState,
    ) {
        let samples = history::samples(credits, account_id, std::time::SystemTime::now());
        if let Ok(root) = secret::state_dir() {
            history::record(&root, platform, samples);
        }
    }

    /// 打开「额度历史」：清掉上一次的结果，后台读取并整理这个账号最近 7 天的样本。
    pub(crate) fn request_history(&mut self, platform: PlatformId, account_id: &str) {
        self.history = Some(Session {
            platform,
            account_id: account_id.to_owned(),
            loading: true,
            chart: None,
            error: None,
        });
        let Some(root) = secret::state_dir().ok() else {
            self.history_loaded(
                platform,
                account_id,
                Err("找不到状态目录，无法读取额度历史。".to_owned()),
            );
            return;
        };
        let path = history::path_for(&root, platform);
        let id = account_id.to_owned();
        let spawned = self.queue.spawn(move |sink| {
            // 读取与整理都在后台线程；结果只含时间与数值。
            let chart = std::panic::catch_unwind(|| {
                history::chart(
                    &history::load(&path),
                    &id,
                    clock::unix_secs(std::time::SystemTime::now()),
                    history::CHART_WINDOW_SECS,
                )
            })
            .unwrap_or_default();
            sink.send(AppEvent::History {
                platform,
                account_id: id,
                chart,
            });
        });
        if spawned.is_err() {
            self.history_loaded(
                platform,
                account_id,
                Err("后台任务没有启动，请稍后重试。".to_owned()),
            );
        }
    }

    /// 当前打开的历史弹窗（若有）；界面据此渲染。
    pub(crate) fn history_view(&self) -> Option<(PlatformId, &Session)> {
        self.history
            .as_ref()
            .map(|session| (session.platform, session))
    }

    pub(crate) fn close_history(&mut self) {
        self.history = None;
    }

    pub(super) fn history_loaded(
        &mut self,
        platform: PlatformId,
        account_id: &str,
        result: Result<Chart, String>,
    ) {
        let Some(session) = self
            .history
            .as_mut()
            .filter(|session| session.platform == platform && session.account_id == account_id)
        else {
            return;
        };
        session.loading = false;
        match result {
            Ok(chart) => session.chart = Some(chart),
            Err(error) => session.error = Some(error),
        }
    }
}
