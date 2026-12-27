//! 简易终端界面：按平台分组列出账号，方向键选择、Enter 两次确认切换、c 领取所在平台、
//! r 刷新、Esc 或 q 退出；额度与签到在后台边查边画。
//! 用 Win32 控制台 API 定位光标和读键，不依赖终端的转义序列支持。
//! 重绘按行差量覆盖：只重写内容变化的行，不整屏擦除——“擦”和“写”是控制台两次
//! 独立的绘制，整屏擦会在中间露出一帧空白，按方向键时肉眼可见地闪。
//! 状态与绘制分开：排版在 `view` 里，是不碰控制台的纯函数，按窗口行数裁剪、列表随光标滚动；
//! 按键读取在独立线程上，主循环才能定时重绘并接收后台查到的状态。

use std::{
    collections::BTreeSet,
    io,
    sync::{Arc, mpsc},
    time::{Duration, SystemTime},
};

mod view;

use crate::app::{PLATFORMS, new_platform};
use crate::core::{model::PlatformId, settings::Settings, single_instance};

use super::{
    claim,
    console::{self, Key},
    output::{FAILED, OK, Sink},
    parallel::parallel,
    query::{self, Row, Status},
    switch,
};
use view::{draw, frame};

/// 没有按键时主循环的等待时长；到点就看一眼后台有没有查完的账号。
const TICK: Duration = Duration::from_millis(200);
/// 切换被拒且客户端在运行时的下一步；界面没有 `--close`，重新读取后会按“关闭并切换”处理。
const RETRY_HINT: &str = "重新读取后客户端仍在运行，会按“关闭并切换”执行；也可以先手动退出客户端。";
/// 状态还没到齐时的提示；全部到齐后由 [`Model::settle`] 撤掉，不留一行过时的“正在查询”。
const LOADING: &str = "正在查询额度与签到…";
const REFRESHED: &str = "已重新读取";

/// 一行：一个账号和它的查询结果（还没查完时为 None）。
#[derive(Clone)]
struct Item {
    platform: PlatformId,
    row: Row,
    status: Option<Status>,
}

/// 已经画到屏幕上的一帧：每行的内容与画它时的缓冲区宽度。
/// 宽度变了行会折到别的行上，差量覆盖的前提被打破。
struct Painted {
    width: u16,
    lines: Vec<String>,
}

/// 一帧与屏幕现状的差量：要覆盖的行（行号 + 新内容）和要清空的行（新帧更短时的尾部）。
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    writes: Vec<(usize, String)>,
    erases: Vec<usize>,
}

impl Plan {
    /// 整屏重画的计划：每一行都覆盖。
    fn all(lines: &[String]) -> Self {
        Self {
            writes: lines.iter().cloned().enumerate().collect(),
            erases: Vec::new(),
        }
    }
}

/// 与上一帧按行比对：内容没变的行一个字都不碰，行号从缓冲区第 0 行数起。
fn plan(old: &[String], new: &[String]) -> Plan {
    let mut diff = Plan::default();
    for (row, line) in new.iter().enumerate() {
        if old.get(row) != Some(line) {
            diff.writes.push((row, line.clone()));
        }
    }
    // 新帧比旧帧短：多出来的旧行还在屏幕上，要填空格清掉。
    diff.erases.extend(new.len()..old.len());
    diff
}

/// 把计划写上屏。返回 false 说明有行放不下（折行、滚动），屏幕已经错位，要整屏重画。
fn paint(plan: &Plan) -> bool {
    let out = console::out();
    for row in &plan.erases {
        let Ok(row) = u16::try_from(*row) else {
            return false;
        };
        console::fill_row(out, row);
    }
    for (row, line) in &plan.writes {
        let Ok(row) = u16::try_from(*row) else {
            return false;
        };
        if !console::write_row(out, row, line) {
            return false;
        }
    }
    true
}

/// 界面状态。
#[derive(Default)]
struct Model {
    items: Vec<Item>,
    cursor: usize,
    confirm: bool,
    message: String,
    /// 各平台账号库的读取失败说明。
    errors: Vec<String>,
    running_main: bool,
    /// 列表窗口从 `Frame::body` 的第几行开始画；窗口比列表矮时随光标滚动。
    scroll: usize,
    /// 屏幕上这一帧的样子，差量重绘拿它和下一帧比对；首帧前为 None。
    painted: Option<Painted>,
}

impl Model {
    fn selected(&self) -> Option<&Item> {
        self.items.get(self.cursor)
    }

    fn move_cursor(&mut self, step: isize) {
        let total = self.items.len();
        if total == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + step).rem_euclid(total as isize) as usize;
        self.confirm = false;
    }

    fn set_status(&mut self, index: usize, status: Status) {
        if let Some(item) = self.items.get_mut(index) {
            item.status = Some(status);
        }
    }

    /// 状态全部到齐后撤掉“正在查询”的提示；用户操作产生的消息不受影响。
    /// 返回界面是否因此需要重画。
    fn settle(&mut self) -> bool {
        if !self.items.iter().all(|item| item.status.is_some()) || !self.message.ends_with(LOADING)
        {
            return false;
        }
        self.message = if self.message.starts_with(REFRESHED) {
            format!("{REFRESHED}。")
        } else {
            String::new()
        };
        true
    }

    /// 换一份账号列表：光标尽量停在同一个账号上。
    fn replace(&mut self, items: Vec<Item>) {
        let focused = self
            .selected()
            .map(|item| (item.platform, item.row.account.id.clone()));
        if let Some((platform, id)) = &focused
            && let Some(index) = items
                .iter()
                .position(|item| item.platform == *platform && item.row.account.id == *id)
        {
            self.cursor = index;
        }
        self.items = items;
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        self.confirm = false;
        // 新列表的行数可能变了：从头画起，绘制时会再把光标行拉回窗口里。
        self.scroll = 0;
    }
}

/// 读取全部平台的桌面账号，并探测各平台客户端是否在运行。
fn scan(config: &Settings) -> (Vec<(PlatformId, Row)>, BTreeSet<PlatformId>, Vec<String>) {
    let groups = query::rows(&PLATFORMS, config);
    let errors: Vec<String> = groups
        .iter()
        .filter_map(|group| {
            group
                .error
                .as_ref()
                .map(|error| format!("{}：读取失败：{error}", group.platform.key()))
        })
        .collect();
    let items = query::jobs(&groups);
    let running = parallel(PLATFORMS.to_vec(), |platform| {
        (platform, {
            new_platform(platform)
                .and_then(|instance| instance.detect())
                .map(|found| found.running)
                .unwrap_or(false)
        })
    })
    .into_iter()
    .filter(|(_, running)| *running)
    .map(|(platform, _)| platform)
    .collect();
    (items, running, errors)
}

/// 后台查询全部账号的额度与签到，每查完一个就把 `(批次, 行号, 结果)` 送进通道。
fn spawn_status(
    config: Arc<Settings>,
    items: Vec<(PlatformId, Row)>,
    batch: u64,
) -> mpsc::Receiver<(u64, usize, Status)> {
    let (sender, receiver) = mpsc::channel();
    let jobs: Vec<(usize, PlatformId, Row)> = items
        .into_iter()
        .enumerate()
        .map(|(index, (platform, row))| (index, platform, row))
        .collect();
    let deliver = move |(index, status): &(usize, Status)| {
        // 主循环已经退出时发送会失败，忽略即可。
        let _ = sender.send((batch, *index, status.clone()));
    };
    // 线程起不来时通道随之关闭，界面停在“查询中…”，不影响切换与退出。
    let _ = std::thread::Builder::new()
        .name("perch-cli-tui-status".into())
        .spawn(move || {
            query::probe_streaming(config, jobs, &deliver);
        });
    receiver
}

/// 重新读取账号列表并开始一轮后台查询；每换一次列表就换一个批次号，
/// 旧批次迟到的状态不会再落到新列表上。
fn load(
    model: &mut Model,
    config: &Arc<Settings>,
    batch: u64,
    running: &mut BTreeSet<PlatformId>,
) -> mpsc::Receiver<(u64, usize, Status)> {
    let (items, found, errors) = scan(config);
    *running = found;
    model.errors = errors;
    model.replace(
        items
            .iter()
            .cloned()
            .map(|(platform, row)| Item {
                platform,
                row,
                status: None,
            })
            .collect(),
    );
    spawn_status(Arc::clone(config), items, batch)
}

/// 重画一帧。上一帧还在屏上且缓冲区宽度没变时按行差量覆盖：内容没变的行不碰，
/// 变了的行整行重写、帧变短时清掉尾部——不再“整屏擦除再整屏写”，那中间的一帧
/// 空白就是按方向键时的闪烁。首帧、宽度变化或差量写失败（行太长折行、缓冲区滚动，
/// 屏幕已错位）时清屏整画；逐行写不进去就退回整段文本让控制台自己折行，内容至少完整。
fn redraw(model: &mut Model, running: &BTreeSet<PlatformId>) {
    let frame = frame(model, running, SystemTime::now());
    let text = draw(
        &frame,
        console::window_rows(console::out()),
        &mut model.scroll,
    );
    let out = console::out();
    let Some(width) = console::buffer_width(out) else {
        // 输出被重定向：没有缓冲区坐标可定位，把整屏当文本写出去。
        out.write(&text);
        return;
    };
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let repainted = match model.painted.take() {
        Some(painted) if painted.width == width => paint(&plan(&painted.lines, &lines)),
        _ => false,
    };
    model.painted = if repainted {
        Some(Painted { width, lines })
    } else {
        console::clear(out);
        if paint(&Plan::all(&lines)) {
            Some(Painted { width, lines })
        } else {
            out.write(&text);
            None
        }
    };
    // 界面永远从第 0 行画起：用户用滚动条拖动过窗口后把它拉回左上角。
    console::snap_to_top(out);
}

/// Enter：第一次进入确认，第二次执行切换；客户端在运行时走主窗口的「关闭并切换」。
fn activate(model: &mut Model, running: &BTreeSet<PlatformId>) -> Option<Item> {
    let item = model.selected().cloned()?;
    if item.row.account.current {
        model.confirm = false;
        model.message = format!("「{}」已经是当前账号。", item.row.name);
        return None;
    }
    if !model.confirm {
        model.confirm = true;
        return None;
    }
    model.confirm = false;
    model.message = format!("正在为「{}」切换并启动…", item.row.name);
    redraw(model, running);
    let close = running.contains(&item.platform);
    model.message = match switch::perform(item.platform, &item.row.account.id, close, RETRY_HINT) {
        Ok(()) => format!("已为「{}」请求启动，请在客户端核对登录。", item.row.name),
        Err(error) => error,
    };
    // “当前”标记可能已变化：返回这个账号，调用方据此重新读取列表并保住光标。
    Some(item)
}

fn interact(keys: &mpsc::Receiver<io::Result<Key>>) -> i32 {
    let config = Arc::new(crate::core::settings::load());
    let mut model = Model {
        message: String::from(LOADING),
        running_main: single_instance::another_instance_running(),
        ..Default::default()
    };
    let mut running = BTreeSet::new();
    let mut batch = 0u64;
    let mut statuses = load(&mut model, &config, batch, &mut running);
    let mut dirty = true;
    loop {
        if dirty {
            redraw(&mut model, &running);
            dirty = false;
        }
        match keys.recv_timeout(TICK) {
            Ok(Ok(Key::Up)) => {
                model.move_cursor(-1);
                dirty = true;
            }
            Ok(Ok(Key::Down)) => {
                model.move_cursor(1);
                dirty = true;
            }
            Ok(Ok(Key::Enter)) => {
                if activate(&mut model, &running).is_some() {
                    batch += 1;
                    statuses = load(&mut model, &config, batch, &mut running);
                }
                dirty = true;
            }
            Ok(Ok(Key::Claim)) => {
                if let Some(platform) = model.selected().map(|item| item.platform) {
                    model.confirm = false;
                    model.message = format!("正在领取 {} 的可领账号…", platform.key());
                    redraw(&mut model, &running);
                    model.message = claim::claim_platform(platform);
                    // 领取后签到状态变了，重新读取。
                    batch += 1;
                    statuses = load(&mut model, &config, batch, &mut running);
                }
                dirty = true;
            }
            Ok(Ok(Key::Refresh)) => {
                batch += 1;
                statuses = load(&mut model, &config, batch, &mut running);
                model.message = format!("已重新读取，{LOADING}");
                dirty = true;
            }
            Ok(Ok(Key::Escape)) => {
                if model.confirm {
                    model.confirm = false;
                    dirty = true;
                } else {
                    break;
                }
            }
            Ok(Ok(Key::Quit)) => break,
            Ok(Ok(Key::Other)) => {}
            Ok(Err(_)) => {
                console::clear(console::out());
                console::out().write("无法读取按键，已退出。\n");
                return FAILED;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // 读键线程结束了（比如输入被关闭）：没有按键可读，只能退出。
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        for (born, index, status) in statuses.try_iter() {
            if born == batch {
                model.set_status(index, status);
                dirty = true;
            }
        }
        dirty |= model.settle();
    }
    console::clear(console::out());
    OK
}

pub(crate) fn run(_sink: Sink, _parsed: &super::args::Parsed) -> i32 {
    let Ok(input) = console::In::raw() else {
        console::out().write("无法读取按键：请在终端里运行 tui。\n");
        return FAILED;
    };
    let (keys, restore) = input.read_async();
    let code = interact(&keys);
    // 读键线程通常还阻塞在读键上，等不到它自己收尾，退出前在这里恢复控制台模式。
    restore.restore();
    code
}

#[cfg(test)]
mod tests;
