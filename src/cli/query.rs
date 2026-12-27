//! 只读查询：list、status、detect。
//! status 与主窗口同序（活动套餐 → 额度 → 签到），并给每个账号各建一个平台实例并行执行，
//! 单个平台的多个账号可以同时请求网络；结果仍按平台与列表顺序输出。

use crate::app::new_platform;
use crate::core::{
    model::{Account, CheckinState, ClaimOffer, CreditsState, PlatformId, detail_text},
    platform::{Installation, PlatformError},
    settings::{self, Settings},
};

use super::{
    accounts::{desktop, resolve, routed, targets},
    args::{self, Parsed},
    json,
    output::{self, EMPTY, FAILED, OK, Sink},
    parallel::{parallel, parallel_streaming},
};

/// 一个账号在命令行里的展示信息；`account` 保留内部 id 供后续操作使用，不进入任何输出。
#[derive(Clone)]
pub(crate) struct Row {
    pub account: Account,
    /// list 输出里的序号，从 1 开始。
    pub index: usize,
    pub frozen: bool,
    /// 消息里指代这个账号的名字：别名，没有别名时是脱敏后的联系方式。
    pub name: String,
    /// 按设置脱敏后的联系方式，可能为空。
    pub detail: String,
}

pub(crate) struct PlatformRows {
    pub platform: PlatformId,
    pub rows: Vec<Row>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Status {
    pub row: Row,
    pub credits: Result<CreditsState, PlatformError>,
    pub checkin: Result<CheckinState, PlatformError>,
    /// 该账号当前可领的活动套餐；平台不支持时是 `Err(Unavailable)`，不算查询失败。
    pub offers: Result<Vec<ClaimOffer>, PlatformError>,
}

pub(crate) struct PlatformStatus {
    pub platform: PlatformId,
    pub statuses: Vec<Status>,
    pub error: Option<String>,
}

pub(crate) struct Detected {
    pub platform: PlatformId,
    pub result: Result<Installation, PlatformError>,
}

fn row(platform: PlatformId, index: usize, account: Account, config: &Settings) -> Row {
    let frozen = config
        .frozen_accounts
        .contains(&settings::frozen_account_key(platform, &account.id));
    let detail = detail_text(&account.detail, config.mask_contacts);
    let name = if account.label.trim().is_empty() {
        detail.clone()
    } else {
        account.label.trim().to_owned()
    };
    Row {
        account,
        index,
        frozen,
        name,
        detail,
    }
}

/// 读取各平台的桌面账号；单个平台读不出来不影响其他平台。
pub(crate) fn rows(targets: &[PlatformId], config: &Settings) -> Vec<PlatformRows> {
    parallel(targets.to_vec(), |platform| {
        match new_platform(platform).and_then(|instance| instance.accounts()) {
            Ok(accounts) => PlatformRows {
                rows: desktop(accounts)
                    .into_iter()
                    .enumerate()
                    .map(|(index, account)| row(platform, index + 1, account, config))
                    .collect(),
                platform,
                error: None,
            },
            Err(error) => PlatformRows {
                platform,
                rows: Vec::new(),
                error: Some(error.to_string()),
            },
        }
    })
}

/// 把各平台的账号摊平成查询任务；顺序与 `groups` 一致，结果按同样顺序回填。
pub(crate) fn jobs(groups: &[PlatformRows]) -> Vec<(PlatformId, Row)> {
    groups
        .iter()
        .filter(|group| group.error.is_none())
        .flat_map(|group| group.rows.iter().cloned().map(|row| (group.platform, row)))
        .collect()
}

/// 查询一个账号：与主窗口同序（活动套餐 → 额度 → 签到），并按该账号配置的网络出口执行。
/// 每次各建一个平台实例，同一平台的多个账号可以同时请求网络。
pub(crate) fn probe_one(settings: &Settings, platform: PlatformId, row: Row) -> Status {
    let id = row.account.id.clone();
    let fetched = new_platform(platform).and_then(|mut instance| {
        routed(settings, platform, &id, || {
            // ZCode 先取活动套餐再查签到，适配器内可复用同一次请求。
            let offers = instance.claim_offers(&id);
            let credits = instance.refresh_credits(&id);
            let checkin = instance.refresh_checkin(&id);
            Ok::<_, PlatformError>((offers, credits, checkin))
        })
    });
    let (offers, credits, checkin) = match fetched {
        Ok(probed) => probed,
        Err(error) => (Err(error.clone()), Err(error.clone()), Err(error)),
    };
    Status {
        row,
        credits,
        checkin,
        offers,
    }
}

/// 查询一批账号的额度、签到与活动套餐，结果与输入同序。
pub(crate) fn probe_all(settings: &Settings, items: Vec<(PlatformId, Row)>) -> Vec<Status> {
    parallel(items, |(platform, row)| probe_one(settings, platform, row))
}

/// 供终端界面边查边画：`items` 带着它在界面里的行号，每查完一个就立刻把行号和结果交给 `deliver`。
pub(crate) fn probe_streaming(
    settings: std::sync::Arc<Settings>,
    items: Vec<(usize, PlatformId, Row)>,
    deliver: &(dyn Fn(&(usize, Status)) + Sync),
) -> Vec<(usize, Status)> {
    parallel_streaming(
        items,
        |(index, platform, row)| (index, probe_one(&settings, platform, row)),
        deliver,
    )
}

/// 只查一批账号的今日签到状态，供领取前筛选；结果与输入同序。
pub(crate) fn checkin_all(
    settings: &Settings,
    items: Vec<(PlatformId, Row)>,
) -> Vec<(PlatformId, Row, Result<CheckinState, PlatformError>)> {
    parallel(items, |(platform, row)| {
        let id = row.account.id.clone();
        let state = new_platform(platform).and_then(|mut instance| {
            routed(settings, platform, &id, || instance.refresh_checkin(&id))
        });
        (platform, row, state)
    })
}

/// 按 `groups` 里各平台的账号数，把同序的查询结果分回各平台。
fn regroup(
    groups: Vec<PlatformRows>,
    probed: &mut std::vec::IntoIter<Status>,
) -> Vec<PlatformStatus> {
    groups
        .into_iter()
        .map(|group| PlatformStatus {
            statuses: probed.by_ref().take(group.rows.len()).collect(),
            platform: group.platform,
            error: group.error,
        })
        .collect()
}

fn resolve_targets(
    parsed: &Parsed,
    spec: &'static args::Spec,
    sink: Sink,
) -> Option<Vec<PlatformId>> {
    match targets(parsed) {
        Ok(targets) => Some(targets),
        Err(message) => {
            output::usage_error(sink, spec, &message);
            None
        }
    }
}

pub(crate) fn list(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(targets) = resolve_targets(parsed, &args::LIST, sink) else {
        return output::USAGE;
    };
    let config = settings::load();
    let platforms = rows(&targets, &config);
    let total: usize = platforms.iter().map(|group| group.rows.len()).sum();
    let failed = platforms.iter().any(|group| group.error.is_some());
    output::emit(
        sink,
        || output::list_text(&platforms),
        || json::list(&platforms),
    );
    if failed {
        FAILED
    } else if total == 0 {
        EMPTY
    } else {
        OK
    }
}

pub(crate) fn status(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(targets) = resolve_targets(parsed, &args::STATUS, sink) else {
        return output::USAGE;
    };
    let config = settings::load();
    let groups = rows(&targets, &config);
    let total: usize = groups.iter().map(|group| group.rows.len()).sum();
    let jobs = jobs(&groups);
    if !jobs.is_empty() {
        output::note(&format!(
            "正在查询 {} 个账号的额度、签到与活动套餐…",
            jobs.len()
        ));
    }
    let mut probed = probe_all(&config, jobs).into_iter();
    let platforms = regroup(groups, &mut probed);
    // 额度“不可用”“需重新登录”是查到的状态，不是查询失败；只有平台调用返回错误才算。
    let failed = platforms.iter().any(|group| {
        group.error.is_some()
            || group
                .statuses
                .iter()
                .any(|status| status.credits.is_err() || status.checkin.is_err())
    });
    let now = std::time::SystemTime::now();
    output::emit(
        sink,
        || output::status_text(&platforms, now),
        || json::status(&platforms, now),
    );
    if failed {
        FAILED
    } else if total == 0 {
        EMPTY
    } else {
        OK
    }
}

pub(crate) fn detect(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(targets) = resolve_targets(parsed, &args::DETECT, sink) else {
        return output::USAGE;
    };
    let results = parallel(targets, |platform| Detected {
        platform,
        result: new_platform(platform).and_then(|instance| instance.detect()),
    });
    // 没装客户端是正常的探测结果，不是命令失败。
    let failed = results.iter().any(
        |item| matches!(&item.result, Err(error) if !matches!(error, PlatformError::NotInstalled)),
    );
    output::emit(
        sink,
        || output::detect_text(&results),
        || json::detect(&results),
    );
    if failed { FAILED } else { OK }
}

/// 命令里按别名或序号定位账号时的统一出口：取前两个位置参数，找不到按用法错误处理。
pub(crate) fn locate(
    parsed: &Parsed,
    spec: &'static args::Spec,
    sink: Sink,
) -> Option<(PlatformId, Account)> {
    let (Some(key), Some(query)) = (parsed.positional.first(), parsed.positional.get(1)) else {
        return None;
    };
    let Some(platform) = super::accounts::platform_by_key(key) else {
        output::usage_error(sink, spec, &format!("不认识的平台：{key}"));
        return None;
    };
    match resolve(platform, query) {
        Ok(account) => Some((platform, account)),
        Err(message) => {
            output::usage_error(sink, spec, &message);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Row {
        Row {
            account: Account {
                id: id.to_owned(),
                label: id.to_owned(),
                detail: String::new(),
                current: false,
                last_started_at: None,
                source: crate::core::model::AccountSource::Desktop,
                auth_platform: None,
            },
            index: 1,
            frozen: false,
            name: id.to_owned(),
            detail: String::new(),
        }
    }

    #[test]
    fn regroup_hands_results_back_in_platform_order() {
        let first = PlatformId::new(
            crate::core::model::PlatformKind::ZCode,
            crate::core::model::Edition::China,
        );
        let second = PlatformId::new(
            crate::core::model::PlatformKind::Codex,
            crate::core::model::Edition::International,
        );
        let groups = vec![
            PlatformRows {
                platform: first,
                rows: vec![row("a"), row("b")],
                error: None,
            },
            PlatformRows {
                platform: second,
                rows: Vec::new(),
                error: Some("读不到".to_owned()),
            },
            PlatformRows {
                platform: second,
                rows: vec![row("c")],
                error: None,
            },
        ];
        let flat = jobs(&groups);
        assert_eq!(flat.len(), 3, "读不出来的平台不产生查询任务");
        let probed: Vec<Status> = flat
            .into_iter()
            .map(|(_platform, row)| Status {
                row,
                credits: Err(PlatformError::Unavailable),
                checkin: Err(PlatformError::Unavailable),
                offers: Err(PlatformError::Unavailable),
            })
            .collect();
        let grouped = regroup(groups, &mut probed.into_iter());
        assert_eq!(grouped.len(), 3);
        assert_eq!(
            grouped[0]
                .statuses
                .iter()
                .map(|s| s.row.account.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(grouped[1].statuses.is_empty());
        assert_eq!(grouped[1].error.as_deref(), Some("读不到"));
        assert_eq!(grouped[2].statuses[0].row.account.id, "c");
    }
}
