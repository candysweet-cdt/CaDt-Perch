//! 领取：批量领取、单账号领取与预演共用一套筛选和结果拼装。
//! 批量与主窗口口径一致——冻结账号不参与但计入跳过；平台要求限流时停掉该平台剩余的账号。

use crate::app::new_platform;
use crate::core::{
    model::{CheckinState, ClaimOutcome, PlatformId},
    platform::PlatformError,
    settings,
};

use super::{
    accounts::{name_of, note_running, routed, targets},
    args::{self, Flag, Parsed},
    console,
    output::{self, FAILED, OK, Sink, USAGE},
    query::{self, Row},
};

/// 一个账号和它的今日签到状态。
pub(crate) struct Candidate {
    pub platform: PlatformId,
    pub row: Row,
    pub state: Result<CheckinState, PlatformError>,
}

impl Candidate {
    fn claimable(&self) -> bool {
        matches!(self.state, Ok(CheckinState::Available))
    }

    fn line(&self, text: impl std::fmt::Display) -> String {
        format!("{} · {}：{text}", self.platform.key(), self.row.name)
    }
}

/// 一轮签到状态普查的结果；不输出任何内容，预演、批量与终端界面共用。
pub(crate) struct Survey {
    pub candidates: Vec<Candidate>,
    /// 读不出账号库的平台，每条已经是一行说明。
    pub errors: Vec<String>,
    pub failed: bool,
}

/// 一轮签到状态普查的结果。不输出任何内容，预演、批量与终端界面共用；
/// `progress` 在开始查询前收到账号数，终端界面不需要这行提示时传空操作。
pub(crate) fn survey(targets: &[PlatformId], progress: impl FnOnce(usize)) -> Survey {
    let config = settings::load();
    let groups = query::rows(targets, &config);
    let errors: Vec<String> = groups
        .iter()
        .filter_map(|group| {
            group
                .error
                .as_ref()
                .map(|error| format!("{}：读取失败：{error}", group.platform.key()))
        })
        .collect();
    let jobs = query::jobs(&groups);
    progress(jobs.len());
    let mut survey = Survey {
        candidates: Vec::new(),
        failed: !errors.is_empty(),
        errors,
    };
    survey.candidates = query::checkin_all(&config, jobs)
        .into_iter()
        .map(|(platform, row, state)| Candidate {
            platform,
            row,
            state,
        })
        .collect();
    survey.failed |= survey
        .candidates
        .iter()
        .any(|candidate| candidate.state.is_err());
    survey
}

/// 批量领取的结果：每行一条，外加整体是否失败。
pub(crate) struct Batch {
    pub lines: Vec<String>,
    pub failed: bool,
}

/// 按顺序领取；`claim` 可注入，便于单测冻结与限流的分支。
fn run_batch(
    candidates: &[Candidate],
    mut claim: impl FnMut(PlatformId, &str) -> Result<ClaimOutcome, PlatformError>,
) -> Batch {
    let mut halted: Option<PlatformId> = None;
    let mut batch = Batch {
        lines: Vec::new(),
        failed: false,
    };
    for candidate in candidates {
        let outcome = if candidate.row.frozen {
            Outcome {
                text: "已跳过（已冻结）".to_owned(),
                failed: false,
            }
        } else if halted == Some(candidate.platform) {
            Outcome {
                text: "未执行（本平台请求受限，已停止）".to_owned(),
                failed: true,
            }
        } else {
            match claim(candidate.platform, &candidate.row.account.id) {
                // 平台明确要求限流：本平台剩下的账号都不再提交。
                Err(PlatformError::RateLimited) => {
                    halted = Some(candidate.platform);
                    Outcome {
                        text: format!(
                            "领取未完成：{}；本平台剩余账号已停止",
                            PlatformError::RateLimited
                        ),
                        failed: true,
                    }
                }
                other => {
                    let (text, failed) = outcome_text(&other);
                    Outcome { text, failed }
                }
            }
        };
        batch.failed |= outcome.failed;
        batch.lines.push(candidate.line(outcome.text));
    }
    batch
}

/// 真正提交领取：每个账号按它配置的网络出口执行。
fn submit(candidates: &[Candidate]) -> Batch {
    let config = settings::load();
    run_batch(candidates, |platform, id| {
        new_platform(platform)
            .and_then(|mut instance| routed(&config, platform, id, || instance.claim_daily(id)))
    })
}

/// 终端界面用：对一个平台执行批量领取（口径同 `claim <平台> --all`），返回结果文字。
/// 界面自己画进度，所以不往控制台写任何提示。
pub(crate) fn claim_platform(platform: PlatformId) -> String {
    let survey = survey(&[platform], |_| {});
    let mut lines = survey.errors;
    let claimable: Vec<Candidate> = survey
        .candidates
        .into_iter()
        .filter(Candidate::claimable)
        .collect();
    if claimable.is_empty() {
        lines.push(format!("{}：当前没有可领取的账号。", platform.key()));
    } else {
        lines.extend(submit(&claimable).lines);
    }
    lines.join("\n")
}

struct Outcome {
    text: String,
    failed: bool,
}

fn outcome_text(result: &Result<ClaimOutcome, PlatformError>) -> (String, bool) {
    match result {
        Ok(ClaimOutcome::Claimed) => ("已领取".to_owned(), false),
        Ok(ClaimOutcome::AlreadyClaimed) => ("今日已领取".to_owned(), false),
        Ok(ClaimOutcome::NotAvailable) => ("当前没有可领取的积分".to_owned(), false),
        Err(error) => (format!("领取未完成：{error}"), true),
    }
}

/// 预演：列出可领取的账号；冻结账号单独标出，提示批量时会跳过。
fn preview_text(candidates: &[Candidate]) -> String {
    let mut text = String::new();
    for candidate in candidates.iter().filter(|candidate| candidate.claimable()) {
        let frozen = if candidate.row.frozen {
            "（已冻结，批量领取会跳过）"
        } else {
            ""
        };
        text.push_str(&candidate.line(format!("可领取{frozen}")));
        text.push('\n');
    }
    if text.is_empty() {
        text.push_str("当前没有可领取的账号。\n");
    } else {
        text.push_str("加 --all 执行领取。ZCode 的活动套餐带验证码，请在主窗口领取。\n");
    }
    text
}

pub(crate) fn run(sink: Sink, parsed: &Parsed) -> i32 {
    note_running();
    match parsed.positional.len() {
        1 => output::usage_error(
            sink,
            &args::CLAIM,
            "claim 指定账号时要同时写平台与账号：claim <平台> <别名或序号>",
        ),
        2 => {
            if parsed.has(Flag::All) || parsed.has(Flag::Platform) {
                output::usage_error(
                    sink,
                    &args::CLAIM,
                    "claim <平台> <别名或序号> 只领取这一个账号，不要再加 --all 或 --platform。",
                )
            } else {
                single(sink, parsed)
            }
        }
        _ => batch(sink, parsed),
    }
}

/// 显式指定账号视为手动单次领取：冻结账号照常执行，与主窗口的行菜单一致。
fn single(sink: Sink, parsed: &Parsed) -> i32 {
    let Some((platform, account)) = query::locate(parsed, &args::CLAIM, sink) else {
        return USAGE;
    };
    let config = settings::load();
    let name = name_of(&account);
    if settings::is_frozen(&config, platform, &account.id) {
        output::note(&format!("「{name}」已冻结；手动单次领取照常执行。"));
    }
    let id = account.id.clone();
    let result = new_platform(platform)
        .and_then(|mut instance| routed(&config, platform, &id, || instance.claim_daily(&id)));
    let (text, failed) = outcome_text(&result);
    console::out().write(&format!("{} · {name}：{text}\n", platform.key()));
    if failed { FAILED } else { OK }
}

fn batch(sink: Sink, parsed: &Parsed) -> i32 {
    let targets = match targets(parsed) {
        Ok(targets) => targets,
        Err(message) => return output::usage_error(sink, &args::CLAIM, &message),
    };
    let survey = survey(&targets, |count| {
        if count > 0 {
            output::note(&format!("正在查询 {count} 个账号的今日签到状态…"));
        }
    });
    for line in &survey.errors {
        console::out().write(line);
        console::out().write("\n");
    }
    let candidates = survey.candidates;
    if !parsed.has(Flag::All) {
        console::out().write(&preview_text(&candidates));
        return if survey.failed { FAILED } else { OK };
    }
    let claimable: Vec<Candidate> = candidates
        .into_iter()
        .filter(Candidate::claimable)
        .collect();
    if claimable.is_empty() {
        console::out().write("当前没有可领取的账号。\n");
        return if survey.failed { FAILED } else { OK };
    }
    let batch = submit(&claimable);
    for line in &batch.lines {
        console::out().write(line);
        console::out().write("\n");
    }
    if survey.failed || batch.failed {
        FAILED
    } else {
        OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Account, AccountSource, Edition, PlatformKind};

    fn candidate(platform: PlatformId, id: &str, frozen: bool) -> Candidate {
        Candidate {
            platform,
            row: Row {
                account: Account {
                    id: id.to_owned(),
                    label: id.to_owned(),
                    detail: String::new(),
                    current: false,
                    last_started_at: None,
                    source: AccountSource::Desktop,
                    auth_platform: None,
                },
                index: 1,
                frozen,
                name: id.to_owned(),
                detail: String::new(),
            },
            state: Ok(CheckinState::Available),
        }
    }

    #[test]
    fn batch_skips_frozen_and_stops_platform_after_rate_limit() {
        let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let codex = PlatformId::new(PlatformKind::Codex, Edition::International);
        let candidates = vec![
            candidate(zcode, "a", false),
            candidate(zcode, "b", true),
            candidate(zcode, "c", false),
            candidate(codex, "d", false),
        ];
        let mut calls = Vec::new();
        let batch = run_batch(&candidates, |platform, id| {
            calls.push((platform.key(), id.to_owned()));
            match id {
                "a" => Ok(ClaimOutcome::Claimed),
                "c" => Err(PlatformError::RateLimited),
                _ => Ok(ClaimOutcome::AlreadyClaimed),
            }
        });
        // 冻结账号不提交；限流之后同一平台没有别的账号了，另一个平台照常进行。
        assert_eq!(
            calls,
            [
                ("zcode-cn", "a".to_owned()),
                ("zcode-cn", "c".to_owned()),
                ("codex-intl", "d".to_owned()),
            ]
        );
        assert_eq!(
            batch.lines,
            [
                "zcode-cn · a：已领取",
                "zcode-cn · b：已跳过（已冻结）",
                "zcode-cn · c：领取未完成：请求受限，请稍后再试。；本平台剩余账号已停止",
                "codex-intl · d：今日已领取",
            ]
        );
        assert!(batch.failed);
    }

    #[test]
    fn batch_marks_remaining_accounts_of_rate_limited_platform() {
        let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let candidates = vec![candidate(zcode, "a", false), candidate(zcode, "b", false)];
        let mut calls = 0;
        let batch = run_batch(&candidates, |_, _| {
            calls += 1;
            Err(PlatformError::RateLimited)
        });
        assert_eq!(calls, 1, "限流后不再提交本平台的账号");
        assert_eq!(
            batch.lines[1],
            "zcode-cn · b：未执行（本平台请求受限，已停止）"
        );
        assert!(batch.failed);
    }

    #[test]
    fn preview_lists_claimable_and_flags_frozen() {
        let zcode = PlatformId::new(PlatformKind::ZCode, Edition::China);
        let claimed = || {
            let mut claimed = candidate(zcode, "x", false);
            claimed.state = Ok(CheckinState::Claimed);
            claimed
        };
        let candidates = vec![
            candidate(zcode, "a", false),
            candidate(zcode, "b", true),
            claimed(),
        ];
        let text = preview_text(&candidates);
        assert_eq!(
            text,
            "zcode-cn · a：可领取\n\
             zcode-cn · b：可领取（已冻结，批量领取会跳过）\n\
             加 --all 执行领取。ZCode 的活动套餐带验证码，请在主窗口领取。\n"
        );
        assert_eq!(preview_text(&[claimed()]), "当前没有可领取的账号。\n");
    }

    #[test]
    fn outcome_text_maps_every_result() {
        assert_eq!(outcome_text(&Ok(ClaimOutcome::Claimed)).0, "已领取");
        assert_eq!(
            outcome_text(&Ok(ClaimOutcome::AlreadyClaimed)).0,
            "今日已领取"
        );
        assert_eq!(
            outcome_text(&Ok(ClaimOutcome::NotAvailable)).0,
            "当前没有可领取的积分"
        );
        let (text, failed) = outcome_text(&Err(PlatformError::NotLoggedIn));
        assert!(text.starts_with("领取未完成："), "{text}");
        assert!(failed);
    }
}
