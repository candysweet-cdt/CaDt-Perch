//! 账号池选择：平均 / 逐个（session affinity）/ 优先级；纯内存状态，不保存凭据。

use crate::platforms::codex::account_store::ProxyAccount;
use serde_json::Value;
use std::collections::HashMap;

const MAX_AFFINITY: usize = 512;
const SESSION_VALUE_LIMIT: usize = 160;

#[derive(Clone, Default)]
pub(crate) struct PoolState {
    pub round_robin: usize,
    pub sequential_current: Option<String>,
    affinity: HashMap<String, (String, u64)>,
    tick: u64,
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

/// 返回候选下标顺序；不修改 affinity 绑定，绑定在成功响应后由 [`bind`] 完成。
pub(crate) fn ordered(
    candidates: &[ProxyAccount],
    strategy: &str,
    session: Option<&str>,
    state: &mut PoolState,
) -> Vec<usize> {
    let len = candidates.len();
    if len == 0 {
        return Vec::new();
    }
    let position = |id: &str| candidates.iter().position(|candidate| candidate.id == id);
    match strategy {
        "balanced" => {
            let start = state.round_robin % len;
            state.round_robin = state.round_robin.wrapping_add(1);
            (0..len).map(|offset| (start + offset) % len).collect()
        }
        "sequential" => {
            let preferred = session
                .and_then(|key| state.affinity.get(key))
                .map(|(id, _)| id.clone())
                .or_else(|| state.sequential_current.clone());
            let mut order = Vec::with_capacity(len);
            if let Some(index) = preferred.as_deref().and_then(position) {
                order.push(index);
            }
            for index in 0..len {
                if !order.contains(&index) {
                    order.push(index);
                }
            }
            order
        }
        _ => (0..len).collect(),
    }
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

    #[test]
    fn strategies_order_and_bind_sessions() {
        let candidates = vec![candidate("a"), candidate("b"), candidate("c")];
        let mut state = PoolState::default();
        assert_eq!(
            ordered(&candidates, "priority", None, &mut state),
            vec![0, 1, 2]
        );
        assert_eq!(
            ordered(&candidates, "balanced", None, &mut state),
            vec![0, 1, 2]
        );
        assert_eq!(
            ordered(&candidates, "balanced", None, &mut state),
            vec![1, 2, 0]
        );
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state),
            vec![0, 1, 2]
        );
        bind("sequential", Some("s1"), "b", &mut state);
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state),
            vec![1, 0, 2]
        );
        assert_eq!(
            ordered(&candidates, "sequential", Some("s2"), &mut state),
            vec![1, 0, 2]
        );
        bind("sequential", Some("s1"), "c", &mut state);
        assert_eq!(
            ordered(&candidates, "sequential", Some("s1"), &mut state),
            vec![2, 0, 1]
        );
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
