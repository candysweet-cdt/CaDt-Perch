//! 账号池选择：平均 / 逐个（session affinity）/ 优先级 / 按余量；被上游限流的账号先冷却。
//! 纯内存状态，不保存凭据；冷却与额度快照只在反代运行期间有效。

use crate::core::model::UsageWindow;
use crate::platforms::codex::account_store::ProxyAccount;
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const MAX_AFFINITY: usize = 512;
const SESSION_VALUE_LIMIT: usize = 160;
/// 上游限流后的起步冷却时长；连续命中时逐次翻倍。
pub(crate) const COOLDOWN_BASE: Duration = Duration::from_secs(15 * 60);
/// 冷却时长的上限。
pub(crate) const COOLDOWN_MAX: Duration = Duration::from_secs(2 * 60 * 60);
/// 传输错误或 5xx 只短暂避让，不算限流。
const SIDESTEP: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(crate) struct PoolState {
    pub round_robin: usize,
    pub sequential_current: Option<String>,
    affinity: HashMap<String, (String, u64)>,
    tick: u64,
    /// 冷却截止时刻，按账号 id。
    cooldowns: HashMap<String, Instant>,
    /// 连续被限流的次数，用来拉长冷却。
    strikes: HashMap<String, u32>,
    /// 各账号最近一次读到的额度窗口。
    quotas: HashMap<String, Vec<UsageWindow>>,
}

fn header_session(headers: &HashMap<String, String>, name: &str) -> Option<String> {
    headers
        .get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(SESSION_VALUE_LIMIT).collect())
}

/// 按 codex-tools 顺序读取会话标识：请求头优先，其次请求体；无标识时返回 None。
pub(crate) fn session_key(headers: &HashMap<String, String>, body: &Value) -> Option<String> {
    const HEADERS: [&str; 8] = [
        "x-codex-tools-session",
        "x-codex-session-id",
        "session_id",
        "session-id",
        "x-client-request-id",
        "openai-conversation-id",
        "x-claude-code-session-id",
        "x-claude-session-id",
    ];
    for name in HEADERS {
        if let Some(value) = header_session(headers, name) {
            return Some(format!("header:{name}:{value}"));
        }
    }
    const BODY_KEYS: [&str; 8] = [
        "session_id",
        "sessionId",
        "conversation_id",
        "conversationId",
        "thread_id",
        "threadId",
        "previous_response_id",
        "previousResponseId",
    ];
    for key in BODY_KEYS {
        if let Some(value) = body
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let value: String = value.chars().take(SESSION_VALUE_LIMIT).collect();
            return Some(format!("payload:{key}:{value}"));
        }
    }
    None
}

/// 连续第 `strikes` 次被限流时的冷却时长：15 分钟起步，逐次翻倍，封顶两小时。
pub(crate) fn cooldown_for(strikes: u32) -> Duration {
    COOLDOWN_BASE
        .saturating_mul(1_u32 << strikes.saturating_sub(1).min(3))
        .min(COOLDOWN_MAX)
}

/// 从额度窗口里挑出最长与次长的窗口（通常是一周与 5 小时），作为“按余量”的排序依据。
fn remaining_key(windows: &[UsageWindow]) -> Option<(f64, f64)> {
    let mut timed: Vec<(u64, f64)> = windows
        .iter()
        .filter(|window| !window.unlimited)
        .filter_map(|window| {
            window
                .seconds
                .filter(|seconds| *seconds > 0)
                .zip(window.remaining_percent)
        })
        .collect();
    timed.sort_by_key(|(seconds, _)| std::cmp::Reverse(*seconds));
    match timed.as_slice() {
        [(_, long), (_, short), ..] => Some((*long, *short)),
        [(_, only)] => Some((*only, *only)),
        _ => None,
    }
}

fn rank(account_id: &str, state: &PoolState) -> Option<(f64, f64)> {
    state
        .quotas
        .get(account_id)
        .and_then(|windows| remaining_key(windows))
}

/// 「按余量」排序：free 计划优先，再比一周窗口剩余，再比 5 小时窗口剩余，最后按别名；
/// 没有额度快照的账号排最后。顺序与 codex-tools 的候选比较一致。
fn compare_quota(
    left: &ProxyAccount,
    right: &ProxyAccount,
    state: &PoolState,
) -> std::cmp::Ordering {
    let plan_rank =
        |candidate: &ProxyAccount| usize::from(!candidate.plan_type.eq_ignore_ascii_case("free"));
    plan_rank(left)
        .cmp(&plan_rank(right))
        .then_with(|| match (rank(&left.id, state), rank(&right.id, state)) {
            (Some(a), Some(b)) => b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
        .then_with(|| left.label.cmp(&right.label))
}

/// 返回候选下标顺序；不修改 affinity 绑定，绑定在成功响应后由 [`bind`] 完成。
/// 冷却中的账号这一轮先不用；全都在冷却时退回全体，不让请求无账号可用。
pub(crate) fn ordered(
    candidates: &[ProxyAccount],
    strategy: &str,
    session: Option<&str>,
    state: &mut PoolState,
    now: Instant,
) -> Vec<usize> {
    let len = candidates.len();
    if len == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..len)
        .filter(|index| {
            !state
                .cooldowns
                .get(&candidates[*index].id)
                .is_some_and(|until| *until > now)
        })
        .collect();
    if order.is_empty() {
        order = (0..len).collect();
    }
    let position = |id: &str| order.iter().position(|index| candidates[*index].id == id);
    match strategy {
        // 余量多的排前面：free 计划优先，再比最长窗口（通常是一周），再比次长窗口；
        // 没有额度快照的排最后。
        "quota" => order
            .sort_by(|left, right| compare_quota(&candidates[*left], &candidates[*right], state)),
        "balanced" => {
            let start = state.round_robin % order.len();
            state.round_robin = state.round_robin.wrapping_add(1);
            order.rotate_left(start);
        }
        "sequential" => {
            let preferred = session
                .and_then(|key| state.affinity.get(key))
                .map(|(id, _)| id.clone())
                .or_else(|| state.sequential_current.clone());
            if let Some(at) = preferred.as_deref().and_then(position) {
                let index = order.remove(at);
                order.insert(0, index);
            }
        }
        _ => {}
    }
    order
}

/// 按用户在主界面保存的账号顺序排列候选，让「优先级」与账号列表从上到下的顺序一致；
/// 不在顺序里的账号保持原有相对顺序排在最后。
pub(crate) fn apply_order(candidates: &mut [ProxyAccount], order: &[String]) {
    if order.is_empty() {
        return;
    }
    let rank: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    candidates.sort_by_key(|candidate| {
        rank.get(candidate.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
}

pub(crate) fn bind(strategy: &str, session: Option<&str>, account_id: &str, state: &mut PoolState) {
    if strategy != "sequential" {
        return;
    }
    state.sequential_current = Some(account_id.to_owned());
    if let Some(key) = session {
        state.tick = state.tick.wrapping_add(1);
        state
            .affinity
            .insert(key.to_owned(), (account_id.to_owned(), state.tick));
        if state.affinity.len() > MAX_AFFINITY
            && let Some(oldest) = state
                .affinity
                .iter()
                .min_by_key(|(_, (_, tick))| *tick)
                .map(|(key, _)| key.clone())
        {
            state.affinity.remove(&oldest);
        }
    }
}

/// 上游限流：冷却到 `until`；上游没有给出重置时间时按连续命中次数拉长。
pub(crate) fn penalize(state: &mut PoolState, account_id: &str, until: Option<Instant>) {
    let strikes = state.strikes.entry(account_id.to_owned()).or_insert(0);
    *strikes = strikes.saturating_add(1).min(4);
    let until = until.unwrap_or_else(|| Instant::now() + cooldown_for(*strikes));
    let entry = state
        .cooldowns
        .entry(account_id.to_owned())
        .or_insert(until);
    *entry = (*entry).max(until);
}

/// 传输错误或 5xx：只短暂避让，不计入连续限流。
pub(crate) fn sidestep(state: &mut PoolState, account_id: &str) {
    state
        .cooldowns
        .insert(account_id.to_owned(), Instant::now() + SIDESTEP);
}

/// 请求成功：解除冷却并清零连续计数。
pub(crate) fn recover(state: &mut PoolState, account_id: &str) {
    state.cooldowns.remove(account_id);
    state.strikes.remove(account_id);
}

/// 记下一次读到的额度窗口，供“按余量”排序与界面展示。
pub(crate) fn note_quota(state: &mut PoolState, account_id: &str, windows: &[UsageWindow]) {
    state.quotas.insert(account_id.to_owned(), windows.to_vec());
}

/// 给界面看的一行账号池状态；不含凭据。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub id: String,
    pub label: String,
    pub plan_type: String,
    /// 是否参与反代（未被用户停用且未冻结）。
    pub included: bool,
    /// 账号在主界面已冻结，暂不参与反代。
    pub frozen: bool,
    /// 最长窗口（通常是一周）的剩余百分比。
    pub long: Option<f64>,
    /// 次长窗口（通常是 5 小时）的剩余百分比。
    pub short: Option<f64>,
    /// 距冷却结束还有多久；不在冷却中为 None。
    pub cooldown_left: Option<Duration>,
}

pub(crate) fn rows(
    candidates: &[ProxyAccount],
    state: &PoolState,
    now: Instant,
    excluded: &[String],
    frozen: &std::collections::BTreeSet<String>,
) -> Vec<Row> {
    candidates
        .iter()
        .map(|candidate| {
            let key = rank(&candidate.id, state);
            let is_frozen = frozen.contains(&candidate.id);
            Row {
                id: candidate.id.clone(),
                label: candidate.label.clone(),
                plan_type: candidate.plan_type.clone(),
                included: !excluded.contains(&candidate.id) && !is_frozen,
                frozen: is_frozen,
                long: key.map(|(long, _)| long),
                short: key.map(|(_, short)| short),
                cooldown_left: state
                    .cooldowns
                    .get(&candidate.id)
                    .and_then(|until| until.checked_duration_since(now)),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn candidate(id: &str) -> ProxyAccount {
        ProxyAccount {
            id: id.into(),
            label: id.into(),
            plan_type: "plus".into(),
            account_id: format!("acct-{id}"),
            auth: json!({}),
        }
    }

    fn windows(short: f64, long: f64) -> Vec<UsageWindow> {
        vec![
            UsageWindow {
                label: "5 小时窗口".into(),
                seconds: Some(18_000),
                remaining_percent: Some(short),
                ..Default::default()
            },
            UsageWindow {
                label: "一周窗口".into(),
                seconds: Some(604_800),
                remaining_percent: Some(long),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn strategies_order_and_bind_sessions() {
        let candidates = vec![candidate("a"), candidate("b"), candidate("c")];
        let now = Instant::now();
        let mut state = PoolState::default();
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state, now),
            vec![0, 1, 2]
        );
        assert_eq!(
            ordered(&candidates, "balanced", None, &mut state, now),
            vec![0, 1, 2]
        );
        assert_eq!(
            ordered(&candidates, "balanced", None, &mut state, now),
            vec![1, 2, 0]
        );
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state, now),
            vec![0, 1, 2]
        );
        bind("sequential", Some("s1"), "b", &mut state);
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state, now),
            vec![1, 0, 2]
        );
        assert_eq!(
            ordered(&candidates, "sequential", Some("s2"), &mut state, now),
            vec![1, 0, 2]
        );
        bind("sequential", Some("s1"), "c", &mut state);
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state, now),
            vec![2, 0, 1]
        );
    }

    #[test]
    fn cooldown_skips_limited_account_until_it_recovers() {
        let candidates = vec![candidate("a"), candidate("b"), candidate("c")];
        let now = Instant::now();
        let mut state = PoolState::default();
        // 上游给出了重置时间：冷却到那一刻。
        penalize(&mut state, "b", Some(now + Duration::from_secs(600)));
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state, now),
            vec![0, 2]
        );
        assert_eq!(
            rows(&candidates, &state, now, &[], &Default::default())[1].cooldown_left,
            Some(Duration::from_secs(600))
        );
        // 冷却结束后自动回到池中。
        assert_eq!(
            ordered(
                &candidates,
                "priority",
                None,
                &mut state,
                now + Duration::from_secs(601)
            ),
            vec![0, 1, 2]
        );
        // 全部冷却时退回全体，不让请求无账号可用。
        penalize(&mut state, "a", None);
        penalize(&mut state, "c", None);
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state, now).len(),
            3
        );
        // 成功一次后解除冷却并清零连续计数。
        recover(&mut state, "b");
        assert_eq!(state.strikes.get("b"), None);
        assert!(!state.cooldowns.contains_key("b"));
        // 连续命中时冷却逐次翻倍，封顶两小时。
        assert_eq!(cooldown_for(1), COOLDOWN_BASE);
        assert_eq!(cooldown_for(2), COOLDOWN_BASE * 2);
        assert_eq!(cooldown_for(4), COOLDOWN_MAX);
        assert_eq!(cooldown_for(9), COOLDOWN_MAX);
        // 传输错误只短暂避让。
        let fresh = PoolState::default();
        sidestep(&mut state, "c");
        let left = rows(&candidates, &state, now, &[], &Default::default())[2]
            .cooldown_left
            .unwrap_or_default();
        assert!(left > Duration::from_secs(30) && left <= SIDESTEP + Duration::from_secs(1));
        assert!(
            rows(&candidates, &fresh, now, &[], &Default::default())[0]
                .cooldown_left
                .is_none()
        );
    }

    #[test]
    fn quota_strategy_prefers_accounts_with_more_remaining() {
        let candidates = vec![candidate("a"), candidate("b"), candidate("c")];
        let now = Instant::now();
        let mut state = PoolState::default();
        note_quota(&mut state, "a", &windows(10.0, 50.0));
        note_quota(&mut state, "b", &windows(80.0, 90.0));
        // 周额度多的排前面；没有额度快照的排最后。
        assert_eq!(
            ordered(&candidates, "quota", None, &mut state, now),
            vec![1, 0, 2]
        );
        // 周额度相同时比 5 小时窗口。
        note_quota(&mut state, "a", &windows(95.0, 90.0));
        assert_eq!(
            ordered(&candidates, "quota", None, &mut state, now),
            vec![0, 1, 2]
        );
        // 其它策略不按余量排序。
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state, now),
            vec![0, 1, 2]
        );
        let view = rows(&candidates, &state, now, &[], &Default::default());
        assert_eq!(view[0].short, Some(95.0));
        assert_eq!(view[0].long, Some(90.0));
        assert_eq!(view[2].short, None);
        // free 计划优先（codex-tools 口径）：即使余量更少也排在其他计划前面。
        let mut free = candidate("f");
        free.plan_type = "free".into();
        let with_free = vec![candidate("a"), free];
        let mut state = PoolState::default();
        note_quota(&mut state, "a", &windows(100.0, 100.0));
        note_quota(&mut state, "f", &windows(1.0, 1.0));
        assert_eq!(
            ordered(&with_free, "quota", None, &mut state, now),
            vec![1, 0]
        );
    }

    #[test]
    fn frozen_candidates_are_marked_and_not_included() {
        let candidates = vec![candidate("a"), candidate("b")];
        let now = Instant::now();
        let state = PoolState::default();
        let frozen = std::collections::BTreeSet::from(["b".to_string()]);
        let view = rows(&candidates, &state, now, &[], &frozen);
        assert!(view[0].included && !view[0].frozen);
        assert!(!view[1].included && view[1].frozen);
        // 用户停用与冻结互相独立：冻结解除后仍保留停用状态。
        let excluded = vec!["b".to_string()];
        let view = rows(&candidates, &state, now, &excluded, &Default::default());
        assert!(!view[1].included && !view[1].frozen);
    }

    /// 自定义顺序覆盖账号库顺序，未列出的账号保持原顺序排在最后。
    #[test]
    fn custom_order_drives_priority_selection() {
        let mut candidates = vec![candidate("second"), candidate("third"), candidate("first")];
        apply_order(
            &mut candidates,
            &["first".to_string(), "second".to_string()],
        );
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["first", "second", "third"]);
        let now = Instant::now();
        let mut state = PoolState::default();
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state, now),
            vec![0, 1, 2]
        );
        // 空顺序（没有拖拽记录）不改变账号库原顺序。
        let mut untouched = vec![candidate("a"), candidate("b")];
        apply_order(&mut untouched, &[]);
        assert_eq!(untouched[0].id, "a");
    }

    #[test]
    fn session_key_reads_headers_then_body() {
        let mut headers = HashMap::new();
        assert_eq!(session_key(&headers, &json!({})), None);
        headers.insert("x-codex-session-id".into(), "  abc ".into());
        assert_eq!(
            session_key(&headers, &json!({"session_id": "body"})).as_deref(),
            Some("header:x-codex-session-id:abc")
        );
        let empty = HashMap::new();
        assert_eq!(
            session_key(&empty, &json!({"conversation_id": " c1 "})).as_deref(),
            Some("payload:conversation_id:c1")
        );
    }
}
