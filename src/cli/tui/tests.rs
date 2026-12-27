//! 终端界面的单测：光标移动、列表替换、绘制、状态到齐后的提示与差量重绘计划。
//! 只用合成账号，不碰控制台，也不读真实的账号库。

use super::view::{draw, frame, render};
use super::*;
use crate::core::{
    model::{
        Account, AccountSource, CheckinState, Credits, CreditsState, Edition, PlatformKind, Usage,
    },
    platform::PlatformError,
};
use std::time::UNIX_EPOCH;

fn row(id: &str, current: bool, frozen: bool) -> Row {
    Row {
        account: Account {
            id: id.to_owned(),
            label: id.to_owned(),
            detail: String::new(),
            current,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        },
        index: 1,
        frozen,
        name: id.to_owned(),
        detail: String::new(),
    }
}

fn item(platform: PlatformId, row: Row) -> Item {
    Item {
        platform,
        row,
        status: None,
    }
}

fn zcode() -> PlatformId {
    PlatformId::new(PlatformKind::ZCode, Edition::China)
}

#[test]
fn cursor_wraps_and_drops_confirmation() {
    let mut model = Model::default();
    model.move_cursor(1);
    assert_eq!(model.cursor, 0, "没有账号时光标不动");
    model.replace(vec![
        item(zcode(), row("a", false, false)),
        item(zcode(), row("b", false, false)),
        item(zcode(), row("c", false, false)),
    ]);
    model.move_cursor(-1);
    assert_eq!(model.cursor, 2, "开头往上绕到末尾");
    model.confirm = true;
    model.move_cursor(1);
    assert_eq!(model.cursor, 0, "末尾往下绕到开头");
    assert!(!model.confirm, "移动光标取消确认");
}

#[test]
fn replace_keeps_cursor_on_the_same_account() {
    let mut model = Model {
        cursor: 2,
        ..Default::default()
    };
    model.replace(vec![
        item(zcode(), row("a", false, false)),
        item(zcode(), row("b", false, false)),
        item(zcode(), row("c", false, false)),
    ]);
    assert_eq!(model.cursor, 2);
    // 新列表少了前面的账号：光标跟到同一个账号所在的新位置。
    model.replace(vec![
        item(zcode(), row("c", true, false)),
        item(zcode(), row("d", false, false)),
    ]);
    assert_eq!(model.cursor, 0);
    model.replace(Vec::new());
    assert_eq!(model.cursor, 0);
}

#[test]
fn set_status_only_touches_existing_rows() {
    let mut model = Model::default();
    model.replace(vec![item(zcode(), row("a", false, false))]);
    model.set_status(3, queried(CreditsState::Unknown));
    assert!(model.items[0].status.is_none());
    model.set_status(0, queried(CreditsState::Unknown));
    assert!(model.items[0].status.is_some());
}

#[test]
fn settle_removes_the_loading_note_only_once_everything_arrived() {
    let mut model = Model {
        message: String::from(LOADING),
        ..Default::default()
    };
    model.replace(vec![
        item(zcode(), row("a", false, false)),
        item(zcode(), row("b", false, false)),
    ]);
    // 还有一个账号没查完：提示留着。
    model.set_status(0, queried(CreditsState::Unknown));
    assert!(!model.settle());
    assert_eq!(model.message, LOADING);
    model.set_status(1, queried(CreditsState::Unknown));
    assert!(model.settle());
    assert_eq!(model.message, "", "全部到齐后不再挂着“正在查询”");
    assert!(!model.settle(), "已经撤掉后不再触发重画");
    // 刷新后的提示收成一句“已重新读取。”
    model.message = format!("已重新读取，{LOADING}");
    assert!(model.settle());
    assert_eq!(model.message, "已重新读取。");
    // 用户操作产生的消息不受状态到齐的影响。
    model.message = String::from("「a」已经是当前账号。");
    assert!(!model.settle());
    assert_eq!(model.message, "「a」已经是当前账号。");
    // 没有账号时视为已到齐，启动时的提示随即撤掉。
    model.message = String::from(LOADING);
    model.replace(Vec::new());
    assert!(model.settle());
    assert_eq!(model.message, "");
}

fn queried(credits: CreditsState) -> Status {
    Status {
        row: row("a", false, false),
        credits: Ok(credits),
        checkin: Ok(CheckinState::Claimed),
        offers: Err(PlatformError::Unavailable),
    }
}

fn lines(values: &[&str]) -> Vec<String> {
    values.iter().copied().map(str::to_owned).collect()
}

#[test]
fn plan_rewrites_only_changed_rows_and_clears_the_tail() {
    let old = lines(&[
        "zcode-cn",
        "  › 甲",
        "    积分 1.00",
        "  乙",
        "    积分 2.00",
    ]);
    // 光标移到乙：只有名字行变化，其余行一个字都不碰。
    let diff = plan(
        &old,
        &lines(&[
            "zcode-cn",
            "  甲",
            "    积分 1.00",
            "  › 乙",
            "    积分 2.00",
        ]),
    );
    assert_eq!(
        diff,
        Plan {
            writes: vec![(1, "  甲".to_owned()), (3, "  › 乙".to_owned())],
            erases: Vec::new(),
        },
        "光标移动只重写两行名字行"
    );
    // 帧变短（账号被删）：尾部旧行进清空名单，留下的行照常比对。
    let diff = plan(&old, &lines(&["zcode-cn", "  › 甲", "    积分 1.00"]));
    assert!(diff.writes.is_empty());
    assert_eq!(diff.erases, vec![3, 4]);
    // 帧变长：新行照常写，没有要清的。
    let diff = plan(&lines(&["zcode-cn", "  › 甲", "    积分 1.00"]), &old);
    assert_eq!(diff.writes.len(), 2, "乙的名字行和状态行是新行");
    assert!(diff.erases.is_empty());
    // 内容完全相同的帧：什么都不做，一次写屏都省掉。
    assert_eq!(plan(&old, &old), Plan::default());
}

#[test]
fn render_shows_marks_status_and_close_warning() {
    let mut current = item(zcode(), row("甲", true, true));
    current.status = Some(queried(CreditsState::Ready(Credits {
        total: 12.0,
        unlimited: false,
        updated_at: UNIX_EPOCH,
    })));
    let mut model = Model {
        confirm: true,
        cursor: 1,
        ..Default::default()
    };
    model.replace(vec![current, item(zcode(), row("乙", false, false))]);
    model.confirm = true;
    let running = BTreeSet::from([zcode()]);
    let text = render(&model, &running, UNIX_EPOCH);
    assert!(
        text.contains("zcode-cn（客户端运行中，切换时会先关闭）"),
        "{text}"
    );
    assert!(text.contains("甲  [当前]  [已冻结]"), "{text}");
    assert!(text.contains("积分 12.00；今日签到：已领取"), "{text}");
    assert!(text.contains("查询中…"), "{text}");
    assert!(
        text.contains(
            "再按一次 Enter 确认切换到「乙」（会先关闭正在运行的客户端，请先在客户端保存工作）"
        ),
        "{text}"
    );
    // 客户端没在运行时不提关闭。
    let quiet = render(&model, &BTreeSet::new(), UNIX_EPOCH);
    assert!(quiet.contains("（请先在客户端保存工作）"), "{quiet}");
    assert!(!quiet.contains("客户端运行中"), "{quiet}");
}

#[test]
fn render_puts_each_quota_window_on_its_own_row() {
    // 真实控制台默认 120 列：几个窗口挤在一行会超出宽度，被折出孤零零的一两个字。
    let mut usage = item(zcode(), row("甲", false, false));
    usage.status = Some(Status {
        row: row("甲", false, false),
        credits: Ok(CreditsState::Usage(Usage {
            lines: vec![
                "5 小时窗口：剩余 80% · 12/27 03:00 重置".to_owned(),
                "一周窗口：剩余 55%".to_owned(),
            ],
            windows: Vec::new(),
            observed_at: UNIX_EPOCH,
            valid_until: UNIX_EPOCH,
            exhausted: false,
        })),
        checkin: Ok(CheckinState::Unavailable),
        offers: Err(PlatformError::Unavailable),
    });
    let mut model = Model::default();
    model.replace(vec![usage]);
    let text = render(&model, &BTreeSet::new(), UNIX_EPOCH);
    assert!(
        text.contains(
            "甲\r\n\
             \x20   5 小时窗口：剩余 80% · 12/27 03:00 重置\r\n\
             \x20   一周窗口：剩余 55%；今日签到：暂不可用\r\n"
        ),
        "{text}"
    );
}

/// 30 个账号：1 行平台名加每个账号 2 行，列表共 61 行。
fn long_model() -> Model {
    let items = (0..30)
        .map(|number| {
            let mut item = item(zcode(), row(&format!("a{number:02}"), false, false));
            item.status = Some(queried(CreditsState::Unknown));
            item
        })
        .collect();
    let mut model = Model::default();
    model.replace(items);
    model
}

#[test]
fn draw_scrolls_the_list_so_the_cursor_stays_inside_a_short_window() {
    // 默认控制台窗口只有 30 行，账号多时整屏画不下：表头和页脚固定，列表随光标滚动。
    let running = BTreeSet::new();
    let mut model = long_model();
    model.message = String::from("页脚消息");
    // 表头 3 行、页脚 3 行；窗口 12 行时列表只画得下 6 行。
    let mut scroll = 0;
    let text = draw(&frame(&model, &running, UNIX_EPOCH), Some(12), &mut scroll);
    assert_eq!(text.split("\r\n").count(), 12, "{text}");
    assert!(
        text.starts_with("CaDt · 栖木 · 列表第 1–6 行，共 61 行\r\n"),
        "{text}"
    );
    assert!(
        text.contains("\r\n  › a00\r\n    未查询；今日签到：已领取\r\n"),
        "{text}"
    );
    assert!(text.ends_with("页脚消息"), "{text}");
    // 光标移到最后的账号：列表跟着滚到底，它的名字行和状态行都在窗口里，页脚仍然固定。
    model.move_cursor(29);
    let text = draw(&frame(&model, &running, UNIX_EPOCH), Some(12), &mut scroll);
    assert_eq!(text.split("\r\n").count(), 12, "{text}");
    assert!(text.contains("列表第 56–61 行，共 61 行"), "{text}");
    assert!(
        text.contains("\r\n  › a29\r\n    未查询；今日签到：已领取\r\n\r\n\r\n页脚消息"),
        "{text}"
    );
    // 没有出界时列表不动；出了界才跟着走。
    model.move_cursor(-1);
    let text = draw(&frame(&model, &running, UNIX_EPOCH), Some(12), &mut scroll);
    assert!(text.contains("列表第 56–61 行，共 61 行"), "{text}");
    model.move_cursor(-28);
    let text = draw(&frame(&model, &running, UNIX_EPOCH), Some(12), &mut scroll);
    // 回到一组里的第一个账号时，平台名跟着留在窗口里。
    assert!(text.contains("列表第 1–6 行，共 61 行\r\n"), "{text}");
    assert!(text.contains("\r\nzcode-cn\r\n  › a00\r\n"), "{text}");
}

#[test]
fn draw_gives_up_help_and_blank_rows_before_the_list_in_a_tiny_window() {
    let running = BTreeSet::new();
    let model = long_model();
    let mut scroll = 0;
    // 窗口只有 4 行：留标题和光标账号的名字行；按键说明与空行让位。
    let text = draw(&frame(&model, &running, UNIX_EPOCH), Some(4), &mut scroll);
    assert_eq!(
        text, "CaDt · 栖木 · 列表第 2–2 行，共 61 行\r\n  › a00",
        "{text}"
    );
}

#[test]
fn draw_without_a_window_limit_shows_every_row() {
    let running = BTreeSet::new();
    let model = long_model();
    let mut scroll = 0;
    let text = draw(&frame(&model, &running, UNIX_EPOCH), None, &mut scroll);
    // 表头 3 行 + 列表 61 行 + 页脚 2 个空行。
    assert_eq!(text.split("\r\n").count(), 66, "{text}");
    assert!(text.starts_with("CaDt · 栖木\r\n"), "{text}");
    assert_eq!(render(&model, &running, UNIX_EPOCH), text);
}
