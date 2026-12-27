//! 终端界面的排版：把界面状态排成表头、列表和页脚，并按窗口行数裁剪。
//! 纯函数，不碰控制台；真实控制台总是按窗口行数画，列表随光标滚动。

use std::{collections::BTreeSet, time::SystemTime};

use crate::core::model::{CreditsState, PlatformId};

use super::{
    super::output::{self, checkin_text, credits_text, offers_text},
    Model, Status,
};

/// 一个账号的状态行。窗口型额度的每一行单独成行、今日签到跟在最后一行：
/// 终端宽度有限，几个窗口挤在一行里会被折出孤零零的一两个字。
fn status_lines(status: &Status, now: SystemTime) -> Vec<String> {
    let tail = format!(
        "；今日签到：{}{}",
        checkin_text(&status.checkin),
        offers_text(&status.offers, now)
    );
    match &status.credits {
        Ok(CreditsState::Usage(usage)) => {
            let mut lines = output::usage_line_texts(usage);
            if let Some(last) = lines.last_mut() {
                last.push_str(&tail);
            }
            lines
        }
        credits => vec![format!("{}{tail}", credits_text(credits))],
    }
}

const TITLE: &str = "CaDt · 栖木";

/// 光标所在账号在列表里的行号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorRows {
    /// 名字行。
    name: usize,
    /// 要一起留在窗口里的第一行：一组里的第一个账号连平台名一起，否则就是名字行。
    top: usize,
    /// 它最后一个状态行的下一行。
    end: usize,
}

/// 一屏的内容（每行不含行尾）：表头、随光标滚动的列表、页脚。
pub(super) struct Frame {
    header: Vec<String>,
    body: Vec<String>,
    cursor: Option<CursorRows>,
    footer: Vec<String>,
}

pub(super) fn frame(model: &Model, running: &BTreeSet<PlatformId>, now: SystemTime) -> Frame {
    let mut header = vec![TITLE.to_owned()];
    if model.running_main {
        header.push("提示：栖木主程序正在运行，切换后请在主窗口刷新。".to_owned());
    }
    header.push(
        "↑/↓ 选择 · Enter 切换并启动（再按一次确认） · c 领取所在平台 · r 刷新 · Esc/q 退出"
            .to_owned(),
    );
    header.push(String::new());

    let mut body = Vec::new();
    let mut cursor = None;
    let mut group: Option<PlatformId> = None;
    for (index, item) in model.items.iter().enumerate() {
        let top = body.len();
        if group != Some(item.platform) {
            let note = if running.contains(&item.platform) {
                "（客户端运行中，切换时会先关闭）"
            } else {
                ""
            };
            body.push(format!("{}{note}", item.platform.key()));
            group = Some(item.platform);
        }
        let marker = if index == model.cursor { "›" } else { " " };
        let current = if item.row.account.current {
            "  [当前]"
        } else {
            ""
        };
        let frozen = if item.row.frozen { "  [已冻结]" } else { "" };
        let lines = match &item.status {
            Some(status) => status_lines(status, now),
            None => vec!["查询中…".to_owned()],
        };
        let name = body.len();
        body.push(format!("  {marker} {}{current}{frozen}", item.row.name));
        body.extend(lines.iter().map(|line| format!("    {line}")));
        if index == model.cursor {
            cursor = Some(CursorRows {
                name,
                top,
                end: body.len(),
            });
        }
    }
    if model.items.is_empty() {
        body.push("  还没有保存任何桌面账号。".to_owned());
    }

    let mut footer = vec![String::new()];
    footer.extend(model.errors.iter().map(|error| format!("  {error}")));
    footer.push(String::new());
    if model.confirm
        && let Some(item) = model.selected()
    {
        let effect = if running.contains(&item.platform) {
            "（会先关闭正在运行的客户端，请先在客户端保存工作）"
        } else {
            "（请先在客户端保存工作）"
        };
        footer.push(format!(
            "再按一次 Enter 确认切换到「{}」{effect}；按 Esc 取消。",
            item.row.name
        ));
    }
    footer.extend(model.message.lines().map(str::to_owned));
    Frame {
        header,
        body,
        cursor,
        footer,
    }
}

/// 把一屏排进窗口可见的 `height` 行：表头和页脚固定，列表随光标滚动，光标所在的账号整行可见。
/// `height` 为 None（输出不是控制台）时画全部。`scroll` 记住列表的起始行，只在光标要出界时才移动。
pub(super) fn draw(frame: &Frame, height: Option<usize>, scroll: &mut usize) -> String {
    let mut header = frame.header.clone();
    let mut footer = frame.footer.clone();
    let body = &frame.body[..];
    let total = body.len();
    let (start, end) = match height {
        None => (0, total),
        Some(height) => {
            let fixed = header.len() + footer.len();
            let visible = if height > fixed {
                height - fixed
            } else {
                // 窗口比表头加页脚还矮：只留标题和页脚里的实际内容（确认提示、消息），
                // 至少给列表留一行。
                header.truncate(1);
                footer.retain(|row| !row.is_empty());
                let room = height.saturating_sub(2);
                footer = footer.split_off(footer.len().saturating_sub(room));
                1
            };
            if let Some(cursor) = frame.cursor
                && total > visible
            {
                // 账号连平台名一起画得下就整块留着；比窗口还高时退而保证名字行可见。
                let (first, bottom) = if cursor.end - cursor.top <= visible {
                    (cursor.top, cursor.end)
                } else {
                    (cursor.name, cursor.end.min(cursor.name + visible))
                };
                if first < *scroll {
                    *scroll = first;
                }
                if bottom > *scroll + visible {
                    *scroll = bottom - visible;
                }
            }
            *scroll = (*scroll).min(total.saturating_sub(visible));
            let end = (*scroll + visible).min(total);
            if *scroll > 0 || end < total {
                header[0] = format!("{TITLE} · 列表第 {}–{end} 行，共 {total} 行", *scroll + 1);
            }
            (*scroll, end)
        }
    };
    // 行与行之间用 `\r\n`（原始模式下控制台不会自动回车）；最后一行后面不留换行，
    // 否则光标落到窗口下面一行，控制台会把整个视口往上顶一行。
    let mut text = String::new();
    for row in header.iter().chain(&body[start..end]).chain(&footer) {
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        text.push_str(row);
    }
    text
}

/// 不限行数地画出一屏；只在单测里用，真实控制台总是按窗口行数画。
#[cfg(test)]
pub(super) fn render(model: &Model, running: &BTreeSet<PlatformId>, now: SystemTime) -> String {
    draw(&frame(model, running, now), None, &mut 0)
}
