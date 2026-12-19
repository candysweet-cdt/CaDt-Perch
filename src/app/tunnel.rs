//! 公网隧道的界面侧流程：选择 cloudflared.exe、确认风险后开启、停止。
//! 隧道本身由反代控制器持有；这里只整理快照与“开启前再确认一次”的状态。

use super::{App, file_dialog};
use crate::proxy::tunnel::Phase;
use std::path::Path;

#[derive(Clone)]
pub(crate) struct View {
    /// 已选择的 cloudflared.exe 的文件名；没选过为 None。
    pub exe: Option<String>,
    pub phase: Option<Phase>,
    pub notice: Option<(bool, String)>,
    /// 等待确认的风险说明；没有待确认时为 None。
    pub ask: Option<String>,
}

/// 开启前的二次确认；默认焦点在「取消」。
pub(crate) struct Ask {
    pub body: String,
    pub fresh: bool,
}

#[derive(Default)]
pub(crate) struct Ui {
    ask: Option<Ask>,
    notice: Option<(bool, String)>,
}

fn file_name(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

impl App {
    pub(crate) fn tunnel_view(&self) -> View {
        View {
            exe: self
                .proxy
                .settings
                .cloudflared_path
                .as_deref()
                .and_then(file_name),
            phase: self.proxy.tunnel_phase(),
            notice: self.tunnel.notice.clone(),
            ask: self.tunnel.ask.as_ref().map(|ask| ask.body.clone()),
        }
    }

    /// 选择 cloudflared.exe：只保存位置，不启动任何东西，也不重启监听。
    pub(crate) fn tunnel_pick(&mut self) {
        let Some(home) = Self::home_path() else {
            return;
        };
        match file_dialog::open_program("选择 cloudflared.exe") {
            Ok(Some(path)) => {
                let saved = self
                    .proxy
                    .set_cloudflared(&home, Some(path.to_string_lossy().into_owned()));
                let text = match (&saved, file_name(&path.to_string_lossy())) {
                    (Ok(()), Some(name)) => {
                        format!("已选择 {name}。开启前栖木会核对它的数字签名。")
                    }
                    (Ok(()), None) => {
                        "已选择 cloudflared.exe。开启前栖木会核对它的数字签名。".to_owned()
                    }
                    (Err(_), _) => "位置没有保存成功，请检查磁盘权限。".to_owned(),
                };
                self.tunnel.notice = Some((saved.is_ok(), text));
            }
            Ok(None) => {}
            Err(error) => self.tunnel.notice = Some((false, error.to_string())),
        }
    }

    /// 「开启隧道」按钮：先给出写明风险的确认，等用户再点一次。
    pub(crate) fn tunnel_ask(&mut self) {
        let Some(exe) = self
            .proxy
            .settings
            .cloudflared_path
            .as_deref()
            .filter(|path| !path.is_empty())
        else {
            self.tunnel.notice = Some((
                false,
                "请先选择 cloudflared.exe：栖木不下载程序，只运行你自己选定的文件。".to_owned(),
            ));
            return;
        };
        if matches!(
            self.proxy.tunnel_phase(),
            Some(Phase::Starting) | Some(Phase::Online { .. })
        ) {
            return;
        }
        let extra = if self.proxy.running {
            String::new()
        } else {
            "\n\n反代当前没有运行，将一并启动本机反代。".to_owned()
        };
        self.tunnel.ask = Some(Ask {
            body: format!(
                "将通过 Cloudflare 的快速隧道把本机反代（http://127.0.0.1:{}）暴露到公网，使用 {}。\n\n任何拿到公网地址与本地 Key 的人都能经你的账号池使用 Codex。地址在每次开启时随机分配；请只在需要时开启，用完即停。反代仍只监听 127.0.0.1，请求全部经 Cloudflare 的服务器转发。{}",
                self.proxy.settings.port,
                file_name(exe).as_deref().unwrap_or("cloudflared.exe"),
                extra
            ),
            fresh: true,
        });
    }

    /// 确认面板第一次出现时为 true：界面据此把焦点放到「取消」上。
    pub(crate) fn take_tunnel_focus(&mut self) -> bool {
        let Some(ask) = self.tunnel.ask.as_mut() else {
            return false;
        };
        std::mem::take(&mut ask.fresh)
    }

    /// 确认面板上点了「确认开启」或「取消」。
    pub(crate) fn tunnel_confirm(&mut self, proceed: bool) {
        if self.tunnel.ask.take().is_none() || !proceed {
            return;
        }
        let Some(home) = Self::home_path() else {
            return;
        };
        let start_proxy = !self.proxy.running;
        if start_proxy {
            self.proxy.start(&home);
            if !self.proxy.running {
                self.tunnel.notice = Some((
                    false,
                    format!(
                        "本机反代没有启动成功：{}",
                        self.proxy.last_error.clone().unwrap_or_default()
                    ),
                ));
                return;
            }
        }
        match self.proxy.tunnel_start() {
            Ok(()) => {
                self.tunnel.notice = Some((
                    true,
                    if start_proxy {
                        "已启动本机反代，正在连接 Cloudflare…".to_owned()
                    } else {
                        "正在连接 Cloudflare…".to_owned()
                    },
                ));
            }
            Err(error) => self.tunnel.notice = Some((false, error.to_string())),
        }
    }

    pub(crate) fn tunnel_stop(&mut self) {
        self.proxy.tunnel_stop();
        self.tunnel.notice = Some((true, "公网隧道已停止，地址已失效。".to_owned()));
    }
}
