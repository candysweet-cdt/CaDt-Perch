//! Codex 配置与反代的绑定：目标 = 全局 config.toml + 每个独立 CLI 配置。
//! 状态从各份配置文件里读出；读和写都只在后台线程，界面只看快照、发出确认。
//! 本地 Key 只在写配置时传入后台线程，不进入快照、日志或提示。

use super::{App, AppEvent};
use crate::core::{model::AccountSource, platform::PlatformError};
use crate::platforms::codex::bind;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// 反代页打开期间的刷新间隔：端口或 Key 改过之后，各行状态最多这么久跟上。
const EVERY: Duration = Duration::from_secs(10);

/// 一份可以被绑定的 Codex 配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// `~/.codex/config.toml`。
    Global,
    /// 某个独立 CLI 配置的 `home/config.toml`，值为配置 ID。
    Profile(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// 配置里没有栖木写的段。
    Free,
    /// `fresh` 为 false 表示反代的端口或 Key 在绑定之后变过，需要重新绑定。
    Bound { fresh: bool },
    /// 段还在，但默认提供方已被改成别的值。
    Dormant,
    /// 读不了这份配置；原因已在文案里，不含路径以外的敏感信息。
    Error(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub target: Target,
    pub label: String,
    pub state: State,
}

/// 等待用户确认的一次写操作；文案写明风险，由界面再问一次。
pub(crate) struct Ask {
    pub bind: bool,
    pub title: String,
    pub body: String,
    /// 刚生成：界面据此把焦点放到「取消」上，只放一次。
    pub fresh: bool,
    /// 确认后要写的那份配置。
    target: Target,
    label: String,
}

#[cfg(test)]
impl Ask {
    /// 界面测试用：指向全局配置的绑定确认。
    pub(crate) fn fixture(bind: bool) -> Self {
        Self {
            bind,
            title: "绑定到本机反代".to_owned(),
            body: "风险说明".to_owned(),
            fresh: false,
            target: Target::Global,
            label: String::new(),
        }
    }
}

pub(crate) struct Snapshot {
    pub rows: Vec<Row>,
    /// 后台正在读取或写入。
    pub busy: bool,
    /// 最近一次写操作的结果：是否成功与一句话。
    pub notice: Option<(bool, String)>,
    pub pending: Option<Ask>,
}

/// 控制器里的绑定状态；反代页没打开过时为空。
#[derive(Default)]
pub(crate) struct Store {
    snapshot: Option<Snapshot>,
    read_at: Option<Instant>,
}

fn snapshot() -> Snapshot {
    Snapshot {
        rows: Vec::new(),
        busy: false,
        notice: None,
        pending: None,
    }
}

fn codex() -> crate::core::model::PlatformId {
    crate::core::model::PlatformId::new(
        crate::core::model::PlatformKind::Codex,
        crate::core::model::Edition::International,
    )
}

fn state_of(path: &Path, port: u16, key: &str) -> State {
    let text = match bind::read(path) {
        Ok(text) => text,
        Err(error) => return State::Error(error.to_string()),
    };
    match bind::inspect(&text, key) {
        (bind::Status::Free, _) => State::Free,
        (bind::Status::Dormant, _) => State::Dormant,
        (bind::Status::Bound, endpoint) => State::Bound {
            fresh: endpoint.current(port),
        },
    }
}

fn read_all(user: &Path, profiles: &[(String, String)], port: u16, key: &str) -> Vec<Row> {
    let mut rows = vec![Row {
        target: Target::Global,
        label: "全局 Codex 配置".to_owned(),
        state: state_of(&bind::global_config(user), port, key),
    }];
    for (id, label) in profiles {
        let state = match bind::profile_config(user, id) {
            Ok(path) => state_of(&path, port, key),
            Err(error) => State::Error(error.to_string()),
        };
        rows.push(Row {
            target: Target::Profile(id.clone()),
            label: format!("独立配置 · {label}"),
            state,
        });
    }
    rows
}

fn target_path(user: &Path, target: &Target) -> Result<PathBuf, PlatformError> {
    match target {
        Target::Global => Ok(bind::global_config(user)),
        Target::Profile(id) => bind::profile_config(user, id),
    }
}

fn ask_for(row: &Row, bind: bool) -> Ask {
    let title = if bind {
        "绑定到本机反代"
    } else {
        "解除绑定"
    };
    let body = if bind {
        format!(
            "「{}」\n\n将把本机反代的访问 Key 以明文写进这份 Codex 配置的 config.toml，并把默认提供方改为栖木反代；原值会记录下来，解除绑定时还原。\n\n绑定后这份配置不再直连 OpenAI：额度读数会变为不可用，请求全部经本机反代按账号池转发。反代没有运行时 Codex 会连接失败。",
            row.label
        )
    } else {
        format!(
            "「{}」\n\n将移除栖木写入的提供方段，并把默认提供方还原为绑定前的取值。之后这份配置恢复原来的连接方式。",
            row.label
        )
    };
    Ask {
        bind,
        title: title.to_owned(),
        body,
        fresh: true,
        target: row.target.clone(),
        label: row.label.clone(),
    }
}

impl App {
    /// 反代页每帧调用：读取各份配置的绑定状态；已有读取在途或刚读过时不重复发起。
    pub(crate) fn request_bindings(&mut self) {
        let Some(user) = Self::home_path() else {
            return;
        };
        if self
            .bindings
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.busy)
            || self.bindings.read_at.is_some_and(|at| at.elapsed() < EVERY)
        {
            return;
        }
        let profiles = self.cli_profiles();
        let port = self.proxy.settings.port;
        let key = self.proxy.settings.api_key.clone();
        self.bindings.read_at = Some(Instant::now());
        self.bindings.snapshot.get_or_insert_with(snapshot).busy = true;
        if self
            .queue
            .spawn(move |sink| {
                sink.send(AppEvent::BindingsRead(read_all(
                    &user, &profiles, port, &key,
                )));
            })
            .is_err()
        {
            self.bindings.snapshot = None;
        }
    }

    /// 当前账号列表里的独立 CLI 配置：ID 与别名。
    fn cli_profiles(&self) -> Vec<(String, String)> {
        self.workbench
            .state(codex())
            .map(|state| {
                state
                    .accounts
                    .iter()
                    .filter(|account| account.source == AccountSource::CliProfile)
                    .map(|account| (account.id.clone(), account.label.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn bindings_view(&self) -> Option<&Snapshot> {
        self.bindings.snapshot.as_ref()
    }

    /// 「绑定 / 解除绑定」按钮：先给出写明风险的确认，等用户再点一次。
    pub(crate) fn bind_ask(&mut self, target: &Target, bind: bool) {
        let Some(snapshot) = &mut self.bindings.snapshot else {
            return;
        };
        if snapshot.busy {
            return;
        }
        let ask = snapshot
            .rows
            .iter()
            .find(|row| &row.target == target)
            .map(|row| ask_for(row, bind));
        snapshot.pending = ask;
    }

    pub(crate) fn bind_cancel(&mut self) {
        if let Some(snapshot) = &mut self.bindings.snapshot {
            snapshot.pending = None;
        }
    }

    /// 确认面板第一次出现时为 true：界面据此把焦点放到「取消」上。
    pub(crate) fn take_bind_focus(&mut self) -> bool {
        let Some(ask) = self
            .bindings
            .snapshot
            .as_mut()
            .and_then(|snapshot| snapshot.pending.as_mut())
        else {
            return false;
        };
        std::mem::take(&mut ask.fresh)
    }

    /// 确认面板上点了「确认」或「取消」；确认后写配置并重读状态。
    pub(crate) fn bind_confirm(&mut self, proceed: bool) {
        let ask = self
            .bindings
            .snapshot
            .as_mut()
            .and_then(|snapshot| snapshot.pending.take());
        let Some(ask) = ask else {
            return;
        };
        if !proceed {
            return;
        }
        let Ask {
            bind,
            target,
            label,
            ..
        } = ask;
        let Some(user) = Self::home_path() else {
            return;
        };
        let profiles = self.cli_profiles();
        let port = self.proxy.settings.port;
        let key = self.proxy.settings.api_key.clone();
        if let Some(snapshot) = &mut self.bindings.snapshot {
            snapshot.busy = true;
        }
        if self
            .queue
            .spawn(move |sink| {
                let result = target_path(&user, &target).and_then(|path| {
                    if bind {
                        bind::apply(&path, port, &key)
                    } else {
                        bind::release(&path)
                    }
                });
                sink.send(AppEvent::BindingDone {
                    label,
                    bind,
                    result: result.map_err(|error| error.to_string()),
                });
                sink.send(AppEvent::BindingsRead(read_all(
                    &user, &profiles, port, &key,
                )));
            })
            .is_err()
        {
            self.bindings.snapshot = None;
        }
    }

    pub(super) fn bindings_read(&mut self, rows: Vec<Row>) {
        self.bindings.read_at = Some(Instant::now());
        if let Some(snapshot) = &mut self.bindings.snapshot {
            snapshot.busy = false;
            snapshot.rows = rows;
        }
    }

    pub(super) fn binding_done(&mut self, label: &str, bind: bool, result: Result<(), String>) {
        let text = match (&result, bind && self.proxy.running) {
            (Ok(()), true) => format!("已把「{label}」指向本机反代。"),
            (Ok(()), false) if bind => format!(
                "已把「{label}」指向本机反代；反代当前没有运行，请先启动服务，否则 Codex 会连接失败。"
            ),
            (Ok(()), _) => format!("已解除「{label}」的绑定，默认提供方已还原。"),
            (Err(error), _) => format!("「{label}」没有完成：{error}"),
        };
        if let Some(snapshot) = &mut self.bindings.snapshot {
            snapshot.notice = Some((result.is_ok(), text));
        }
    }
}
