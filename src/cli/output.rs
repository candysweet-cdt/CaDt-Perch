//! 输出形态、退出码与账号列表 / 状态的文字渲染。子命令只产出数据，文字集中在这里拼装；
//! 这里的函数都不碰控制台，可以单测。用量与历史报表的文字在 `report.rs`。

use std::time::SystemTime;

use crate::core::{
    model::{CheckinState, ClaimOffer, CreditsState, Usage},
    platform::PlatformError,
};

use super::{
    args::Spec,
    console,
    help::{self, pad_to},
    json,
    query::{Detected, PlatformRows, PlatformStatus},
};

pub(crate) const OK: i32 = 0;
pub(crate) const FAILED: i32 = 1;
pub(crate) const USAGE: i32 = 2;
pub(crate) const EMPTY: i32 = 3;

/// 这个子命令按哪种形态输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sink {
    Text,
    Json,
}

/// 输出一份结果；文字与 JSON 各算各的，没选中的形态不会被执行。
pub(crate) fn emit(
    sink: Sink,
    text: impl FnOnce() -> String,
    document: impl FnOnce() -> serde_json::Value,
) {
    match sink {
        Sink::Text => console::out().write(&text()),
        Sink::Json => {
            let mut line = document().to_string();
            line.push('\n');
            console::out().write(&line);
        }
    }
}

/// 命令没有执行成功。
pub(crate) fn fail(sink: Sink, message: &str) -> i32 {
    match sink {
        Sink::Text => console::err().write(&format!("{message}\n")),
        Sink::Json => {
            console::out().write(&format!("{}\n", json::failure(message)));
        }
    }
    FAILED
}

/// 用法错误：附带该子命令的用法；JSON 模式下标准输出仍只有一份 JSON。
pub(crate) fn usage_error(sink: Sink, spec: &Spec, message: &str) -> i32 {
    console::err().write(&format!("{message}\n{}", help::usage(spec)));
    if sink == Sink::Json {
        console::out().write(&format!("{}\n", json::usage_failure(message)));
    }
    USAGE
}

/// 不认识的子命令或参数：附带总览用法。
pub(crate) fn overview_error(sink: Sink, message: &str, overview: &str) -> i32 {
    console::err().write(&format!("{message}\n{overview}"));
    if sink == Sink::Json {
        console::out().write(&format!("{}\n", json::usage_failure(message)));
    }
    USAGE
}

/// 提示与诊断，走标准错误；重定向标准输出时拿到的只有结果。
pub(crate) fn note(message: &str) {
    console::err().write(&format!("{message}\n"));
}

/// 额度读数的展示文字；与主窗口口径一致：不可用、需重新登录都不是 0。
pub(crate) fn credits_text(credits: &Result<CreditsState, PlatformError>) -> String {
    match credits {
        Ok(CreditsState::Ready(credits)) if credits.unlimited => "积分不限量".to_owned(),
        Ok(CreditsState::Ready(credits)) if credits.total.is_finite() && credits.total >= 0.0 => {
            format!("积分 {:.2}", credits.total)
        }
        Ok(CreditsState::Usage(usage)) => usage_lines_text(usage),
        Ok(CreditsState::NeedsLogin) => "需重新登录".to_owned(),
        Ok(CreditsState::Pending(_)) => "待生效".to_owned(),
        Ok(CreditsState::Unknown) => "未查询".to_owned(),
        // 适配器把“平台不支持”和“接口暂时失败”都写在原因里，原样交给用户看。
        Ok(CreditsState::Unavailable(reason)) if reason.trim().is_empty() => "暂不可用".to_owned(),
        Ok(CreditsState::Unavailable(reason)) => format!("暂不可用（{}）", reason.trim()),
        Ok(CreditsState::Ready(_)) => "暂不可用".to_owned(),
        Err(error) => format!("额度查询失败：{error}"),
    }
}

/// 窗口型额度的逐行文字：补上单位、标注已用尽；没有任何一行时按“暂不可用”处理。
/// 终端界面把每一行单独成行，命令行输出把它们连成一句。
pub(crate) fn usage_line_texts(usage: &Usage) -> Vec<String> {
    let mut lines: Vec<String> = usage.lines.iter().map(|line| with_unit(line)).collect();
    // 没有任何一行时与主窗口一致显示“暂不可用”，不显示成空字符串。
    if lines.is_empty() {
        lines.push("暂不可用".to_owned());
    }
    if usage.exhausted {
        lines.push("有窗口已用尽".to_owned());
    }
    lines
}

fn usage_lines_text(usage: &Usage) -> String {
    usage_line_texts(usage).join("；")
}

/// 窗口型额度的行是适配器写好的原文；只有纯数字的行（MiniMax 只有积分明细时）
/// 补上“额度”——主窗口靠列头说明，命令行没有列头。
fn with_unit(line: &str) -> String {
    let trimmed = line.trim();
    let bare = trimmed.strip_suffix('%').unwrap_or(trimmed);
    let numeric = !bare.is_empty()
        && bare
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        && bare.chars().any(|c| c.is_ascii_digit());
    if numeric {
        format!("额度 {trimmed}")
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn checkin_text(checkin: &Result<CheckinState, PlatformError>) -> String {
    match checkin {
        Ok(CheckinState::Available) => "可领取".to_owned(),
        Ok(CheckinState::Claimed) => "已领取".to_owned(),
        Ok(CheckinState::Unavailable) => "暂不可用".to_owned(),
        Ok(CheckinState::Unknown) => "未查询".to_owned(),
        Err(_) => "查询失败".to_owned(),
    }
}

/// 当前可领的活动套餐数量；平台不支持或查询出错时不出这一段。
pub(crate) fn offers_text(
    offers: &Result<Vec<ClaimOffer>, PlatformError>,
    now: SystemTime,
) -> String {
    let Ok(offers) = offers else {
        return String::new();
    };
    let count = offers
        .iter()
        .filter(|offer| offer.claimable_at(now))
        .count();
    if count == 0 {
        String::new()
    } else {
        format!("；可领活动套餐 {count} 个")
    }
}

pub(crate) fn list_text(platforms: &[PlatformRows]) -> String {
    let mut text = String::new();
    for group in platforms {
        let key = pad_to(group.platform.key(), 14);
        match (&group.error, group.rows.is_empty()) {
            (Some(error), _) => text.push_str(&format!("{key} 读取失败：{error}\n")),
            (None, true) => text.push_str(&format!("{key} 没有已保存的桌面账号\n")),
            (None, false) => {
                for row in &group.rows {
                    let current = if row.account.current { " [当前]" } else { "" };
                    let frozen = if row.frozen { " [已冻结]" } else { "" };
                    let detail = if row.account.label.trim().is_empty() || row.detail.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", row.detail)
                    };
                    text.push_str(&format!(
                        "{key} {:>2}. {}{current}{frozen}{detail}\n",
                        row.index, row.name
                    ));
                }
            }
        }
    }
    text
}

pub(crate) fn status_text(platforms: &[PlatformStatus], now: SystemTime) -> String {
    let mut text = String::new();
    for group in platforms {
        let key = group.platform.key();
        match (&group.error, group.statuses.is_empty()) {
            (Some(error), _) => text.push_str(&format!("{key}：读取失败：{error}\n")),
            (None, true) => text.push_str(&format!("{key}：没有已保存的桌面账号\n")),
            (None, false) => {
                for status in &group.statuses {
                    let frozen = if status.row.frozen {
                        " [已冻结]"
                    } else {
                        ""
                    };
                    text.push_str(&format!(
                        "{key} · {}{frozen}：{}；今日签到：{}{}\n",
                        status.row.name,
                        credits_text(&status.credits),
                        checkin_text(&status.checkin),
                        offers_text(&status.offers, now)
                    ));
                }
            }
        }
    }
    text
}

pub(crate) fn detect_text(results: &[Detected]) -> String {
    let mut text = String::new();
    for item in results {
        // 平台名可能正好占满列宽（如 workbuddy-intl），所以分隔空格单独写。
        let key = format!("{} ", pad_to(item.platform.key(), 14));
        let line = match &item.result {
            Ok(found) => {
                let version = found.version.trim();
                let installed = if version.is_empty() {
                    "已安装".to_owned()
                } else {
                    format!("已安装 {version}")
                };
                let running = if found.running {
                    "运行中"
                } else {
                    "未运行"
                };
                format!("{key}{installed}，{running}")
            }
            // 适配器的“未安装”指栖木没找到可用的客户端程序（Codex 校验的是 CLI 可执行文件），
            // 措辞与它的提示保持一致，不说成用户肯定没装。
            Err(PlatformError::NotInstalled) => format!("{key}未找到客户端"),
            Err(error) => format!("{key}探测失败：{error}"),
        };
        text.push_str(&line);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Account, AccountSource, Credits, Edition, PlatformId, PlatformKind};
    use std::time::{Duration, UNIX_EPOCH};

    fn usage(lines: &[&str], exhausted: bool) -> Usage {
        Usage {
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            windows: Vec::new(),
            observed_at: UNIX_EPOCH,
            valid_until: UNIX_EPOCH + Duration::from_secs(60),
            exhausted,
        }
    }

    #[test]
    fn credits_text_distinguishes_every_state() {
        let ready = Credits {
            total: 1175.92,
            unlimited: false,
            updated_at: UNIX_EPOCH,
        };
        assert_eq!(
            credits_text(&Ok(CreditsState::Ready(ready.clone()))),
            "积分 1175.92"
        );
        assert_eq!(
            credits_text(&Ok(CreditsState::Ready(Credits {
                total: 0.0,
                unlimited: true,
                updated_at: UNIX_EPOCH
            }))),
            "积分不限量"
        );
        assert_eq!(credits_text(&Ok(CreditsState::NeedsLogin)), "需重新登录");
        assert_eq!(
            credits_text(&Ok(CreditsState::Pending(UNIX_EPOCH))),
            "待生效"
        );
        assert_eq!(credits_text(&Ok(CreditsState::Unknown)), "未查询");
        // 以前原因被丢掉，只剩一句“暂不可用”。
        assert_eq!(
            credits_text(&Ok(CreditsState::Unavailable(
                " 额度接口暂时不可用，请稍后重试。 ".to_owned()
            ))),
            "暂不可用（额度接口暂时不可用，请稍后重试。）"
        );
        assert_eq!(
            credits_text(&Ok(CreditsState::Unavailable(String::new()))),
            "暂不可用"
        );
        assert_eq!(
            credits_text(&Err(PlatformError::RateLimited)),
            "额度查询失败：请求受限，请稍后再试。"
        );
        let _ = ready;
    }

    #[test]
    fn usage_text_labels_bare_numbers_and_exhausted_windows() {
        // MiniMax 只有积分明细时适配器只给一个数字。
        assert_eq!(
            usage_lines_text(&usage(&["1871.15"], false)),
            "额度 1871.15"
        );
        assert_eq!(usage_lines_text(&usage(&[" 3000 "], false)), "额度 3000");
        // 带说明的窗口原文不动，多行用“；”连接。
        assert_eq!(
            usage_lines_text(&usage(&["5 小时窗口：剩余 80%", "周窗口：剩余 50%"], false)),
            "5 小时窗口：剩余 80%；周窗口：剩余 50%"
        );
        assert_eq!(
            usage_lines_text(&usage(&["5 小时窗口：已用尽"], true)),
            "5 小时窗口：已用尽；有窗口已用尽"
        );
        assert_eq!(usage_lines_text(&usage(&[], false)), "暂不可用");
    }

    #[test]
    fn checkin_text_covers_all_states() {
        assert_eq!(checkin_text(&Ok(CheckinState::Available)), "可领取");
        assert_eq!(checkin_text(&Ok(CheckinState::Claimed)), "已领取");
        assert_eq!(checkin_text(&Ok(CheckinState::Unavailable)), "暂不可用");
        assert_eq!(checkin_text(&Ok(CheckinState::Unknown)), "未查询");
        assert_eq!(checkin_text(&Err(PlatformError::System)), "查询失败");
    }

    #[test]
    fn status_text_keeps_frozen_marks_and_platform_without_accounts() {
        let platform = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let row = super::super::query::Row {
            account: Account {
                id: "a".to_owned(),
                label: "甲".to_owned(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: AccountSource::Desktop,
                auth_platform: None,
            },
            index: 1,
            frozen: true,
            name: "甲".to_owned(),
            detail: String::new(),
        };
        let platforms = vec![
            PlatformStatus {
                platform,
                statuses: vec![super::super::query::Status {
                    credits: Ok(CreditsState::Unavailable("离线".to_owned())),
                    checkin: Ok(CheckinState::Claimed),
                    offers: Err(PlatformError::Unavailable),
                    row,
                }],
                error: None,
            },
            PlatformStatus {
                platform: PlatformId::new(PlatformKind::Codex, Edition::International),
                statuses: Vec::new(),
                error: None,
            },
        ];
        let text = status_text(&platforms, UNIX_EPOCH);
        assert_eq!(
            text,
            "zcode-cn · 甲 [已冻结]：暂不可用（离线）；今日签到：已领取\n\
             codex-intl：没有已保存的桌面账号\n"
        );
    }

    #[test]
    fn detect_text_keeps_a_separator_even_when_the_key_fills_the_column() {
        use crate::core::platform::Installation;
        let wb = PlatformId::new(PlatformKind::WorkBuddy, Edition::International);
        let results = vec![
            Detected {
                platform: wb,
                result: Ok(Installation {
                    version: " 5.13.4 ".to_owned(),
                    running: true,
                }),
            },
            Detected {
                platform: PlatformId::new(PlatformKind::ZCode, Edition::China),
                result: Ok(Installation {
                    version: String::new(),
                    running: false,
                }),
            },
            Detected {
                platform: PlatformId::new(PlatformKind::Codex, Edition::International),
                result: Err(PlatformError::NotInstalled),
            },
            Detected {
                platform: PlatformId::new(PlatformKind::Claude, Edition::International),
                result: Err(PlatformError::System),
            },
        ];
        assert_eq!(
            detect_text(&results),
            "workbuddy-intl 已安装 5.13.4，运行中\n\
             zcode-cn       已安装，未运行\n\
             codex-intl     未找到客户端\n\
             claude-intl    探测失败：本机文件或进程操作没有完成，请检查权限和磁盘空间。\n"
        );
    }
}
