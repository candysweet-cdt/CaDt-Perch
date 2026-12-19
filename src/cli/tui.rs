//! 简易终端界面：按平台分组列出账号，方向键选择、Enter 两次确认切换、Esc 或 q 退出。
//! 用 Win32 控制台 API 清屏和读键，不依赖终端的转义序列支持。

use super::console::{self, Key};
use crate::{
    app::{PLATFORMS, new_platform},
    core::{
        model::{Account, AccountSource, PlatformId, detail_text},
        settings, single_instance,
    },
};

struct Row {
    platform: PlatformId,
    account: Account,
}

fn load() -> Vec<Row> {
    let mut rows = Vec::new();
    for id in PLATFORMS {
        let Ok(platform) = new_platform(id) else {
            continue;
        };
        let Ok(accounts) = platform.accounts() else {
            continue;
        };
        for account in accounts {
            if account.source == AccountSource::Desktop {
                rows.push(Row {
                    platform: id,
                    account,
                });
            }
        }
    }
    rows
}

pub(super) fn run() -> i32 {
    let Ok(input) = console::In::raw() else {
        console::out().write("无法读取按键：请在终端里运行 tui。\n");
        return 1;
    };
    let out = console::out();
    let mask = settings::load().mask_contacts;
    let running = single_instance::another_instance_running();
    let mut rows = load();
    let mut cursor = 0;
    let mut confirm = false;
    let mut message = String::from("方向键选择账号，Enter 切换并启动，Esc 或 q 退出。");
    loop {
        console::clear(out);
        out.write("CaDt · 栖木\r\n");
        if running {
            out.write("提示：栖木主程序正在运行，切换后请在主窗口刷新。\r\n");
        }
        out.write("\r\n");
        let mut group: Option<PlatformId> = None;
        for (index, row) in rows.iter().enumerate() {
            if group != Some(row.platform) {
                out.write(&format!("{}\r\n", row.platform.key()));
                group = Some(row.platform);
            }
            let marker = if index == cursor { "›" } else { " " };
            let current = if row.account.current {
                "  [当前]"
            } else {
                ""
            };
            let detail = detail_text(&row.account.detail, mask);
            let detail = if detail.is_empty() {
                String::new()
            } else {
                format!("  {detail}")
            };
            out.write(&format!(
                "  {marker} {}{current}{detail}\r\n",
                row.account.label
            ));
        }
        if rows.is_empty() {
            out.write("  还没有保存任何桌面账号。\r\n");
        }
        out.write("\r\n");
        if confirm {
            let label = rows[cursor].account.label.clone();
            out.write(&format!(
                "再按一次 Enter 确认切换到「{label}」并启动客户端（请先在客户端保存工作）；按 Esc 取消。\r\n"
            ));
        }
        out.write(&message);
        out.write("\r\n");
        match input.key() {
            Ok(Key::Up) if !rows.is_empty() => {
                cursor = (cursor + rows.len() - 1) % rows.len();
                confirm = false;
            }
            Ok(Key::Down) if !rows.is_empty() => {
                cursor = (cursor + 1) % rows.len();
                confirm = false;
            }
            Ok(Key::Enter) if !rows.is_empty() => {
                let row = &rows[cursor];
                let (platform, account_id, label, current) = (
                    row.platform,
                    row.account.id.clone(),
                    row.account.label.clone(),
                    row.account.current,
                );
                if !confirm {
                    confirm = !current;
                    if current {
                        message = format!("「{label}」已经是当前账号。");
                    }
                } else {
                    message = match new_platform(platform)
                        .map_err(|error| error.to_string())
                        .and_then(|mut instance| {
                            instance
                                .switch(&account_id)
                                .map_err(|error| error.to_string())
                        }) {
                        Ok(()) => format!("已为「{label}」请求启动，请在客户端核对登录。"),
                        Err(error) => format!("切换未完成：{error}"),
                    };
                    confirm = false;
                    // “当前”标记可能已变化，重读一次账号列表。
                    rows = load();
                    cursor = cursor.min(rows.len().saturating_sub(1));
                }
            }
            Ok(Key::Escape) => {
                if confirm {
                    confirm = false;
                } else {
                    break;
                }
            }
            Ok(Key::Quit) => break,
            Ok(_) => {}
            Err(_) => {
                console::clear(out);
                out.write("无法读取按键，已退出。\n");
                return 1;
            }
        }
    }
    console::clear(out);
    0
}
