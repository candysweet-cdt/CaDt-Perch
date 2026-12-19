//! Codex 切号时的本地会话保留：把当前账号的活动全局状态（本地项目、线程归属等）
//! 复制为目标账号的桌面状态，避免切号后桌面端切到一份空白会话列表。
//! 字段命名来自 Codex 桌面端持久化的 `electron-account-renderer-state-v1` 协议；
//! 状态文件缺失、格式不认识或备份失败时一律返回错误，由调用方降级为普通切号。

use super::auth_json;
use crate::core::secret;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const GLOBAL_STATE_FILE: &str = ".codex-global-state.json";
const STATE_KEY: &str = "electron-account-renderer-state-v1";
const ATOMS_KEY: &str = "electron-persisted-atom-state";
/// 覆盖前留档目标账号原有状态的文件名（放在栖木自己的状态目录）。
pub(crate) const BACKUP_FILE: &str = "desktop-state.previous.json";

/// 桌面端按账号切换的顶层 globals 键：切号时随会话一起交给目标账号。
const SCOPED_GLOBALS: &[&str] = &[
    "open-in-target-preferences",
    "worktree-repository-preferences",
    "desktop-app-beta-preferences-by-account-id",
    "active-workspace-roots",
    "electron-saved-workspace-roots",
    "electron-workspace-root-labels",
    "local-projects",
    "app-server-project-id-by-legacy-project-id-by-host",
    "app-server-projects-migration-by-host",
    "app-server-pending-project-deletions-by-host",
    "selected-project",
    "project-writable-roots",
    "project-appearances",
    "project-files",
    "pinned-thread-ids",
    "app-server-migrated-pinned-thread-ids-by-host",
    "pinned-project-ids",
    "sidebar-project-thread-orders",
    "sidebar-thread-metadata",
    "thread-project-assignments",
    "thread-project-membership-host-ids",
    "thread-writable-roots",
    "thread-workspace-root-hints",
    "thread-projectless-output-directories",
    "projectless-thread-ids",
    "selected-remote-host-id",
    "remote-projects",
    "active-remote-project-id",
    "project-order",
    "connection-group-order",
    "remote-cwds-by-host-and-workspace",
    "host-id-remote-control-allowed",
    "added-remote-control-env-ids",
    "remote-project-connection-backfill-completed",
    "remote-connection-auto-connect-by-host-id",
    "queued-follow-ups",
];

/// 账号间共享的原子状态：保留当前文档里的值，不随源账号归档。
const SHARED_ATOMS: &[&str] = &[
    "last_completed_onboarding",
    "electron:onboarding-projectless-completed",
    "electron:bedrock-govcloud-guidance-acknowledged",
    "ctrl-tab-shortcut-notice-shown",
    "number-shortcut-notice-shown",
    "thread-sort-key",
];

#[derive(Clone, Debug, Default, PartialEq)]
struct SessionSnapshot {
    atoms: Map<String, Value>,
    globals: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SessionPlan {
    pub document: Value,
    pub no_op: bool,
    pub projects: usize,
    pub thread_links: usize,
    pub unassigned_threads: usize,
    /// 覆盖前目标账号原有的状态条目（完整原样保留给调用方留档）。
    pub previous_target: Option<Value>,
}

fn object(value: Option<&Value>) -> Map<String, Value> {
    value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn valid_owner(owner: &str) -> bool {
    owner.len() == 64
        && owner
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn counts(globals: &Map<String, Value>) -> (usize, usize, usize) {
    let len_of = |key: &str| -> usize {
        globals
            .get(key)
            .and_then(Value::as_object)
            .map_or(0, Map::len)
    };
    (
        len_of("local-projects"),
        len_of("thread-project-assignments"),
        globals
            .get("projectless-thread-ids")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
    )
}

/// 纯计算：把 `source_owner` 的活动会话状态复制为 `target_owner` 的状态并写回文档。
/// `source_owner` 保持为文档 owner；桌面端启动检测到新登录账号时会按该文档切到目标槽位。
pub(crate) fn plan_session_overwrite(
    document: &Value,
    source_owner: &str,
    target_owner: &str,
) -> Result<SessionPlan, &'static str> {
    if !valid_owner(source_owner) || !valid_owner(target_owner) {
        return Err("owner 标识无效");
    }
    let root = document.as_object().ok_or("全局状态不是对象")?;
    // 不认识的新版账号状态键：宁可降级为普通切号，也不在旧结构上叠写。
    if root
        .keys()
        .any(|key| key.starts_with("electron-account-renderer-state-") && key != STATE_KEY)
    {
        return Err("不支持的账号状态版本");
    }
    let state = match root.get(STATE_KEY) {
        None => Map::new(),
        Some(value) => value.as_object().cloned().ok_or("账号状态不是对象")?,
    };
    let inactive = match state.get("inactive") {
        None => Map::new(),
        Some(value) => value.as_object().cloned().ok_or("非活动账号状态不是对象")?,
    };
    let mut scoped: BTreeSet<String> = SCOPED_GLOBALS.iter().map(|key| (*key).to_owned()).collect();
    for entry in inactive.values() {
        if let Some(globals) = entry.get("globals").and_then(Value::as_object) {
            scoped.extend(globals.keys().cloned());
        }
    }
    // 桌面端退出或刚启动时可能清空活性状态并把 owner 记为空，此时源账号状态在其非活动槽里。
    let archived_source = if state.get("owner").is_none_or(Value::is_null) {
        inactive.get(source_owner).and_then(Value::as_object)
    } else {
        None
    };
    let mut source = if let Some(entry) = archived_source {
        SessionSnapshot {
            atoms: object(entry.get("atoms")),
            globals: object(entry.get("globals")),
        }
    } else {
        SessionSnapshot {
            atoms: object(root.get(ATOMS_KEY)),
            globals: scoped
                .iter()
                .filter_map(|key| root.get(key).map(|value| (key.clone(), value.clone())))
                .collect(),
        }
    };
    for key in SHARED_ATOMS {
        source.atoms.remove(*key);
    }
    let (projects, thread_links, unassigned_threads) = counts(&source.globals);
    let previous_target = inactive.get(target_owner).cloned();
    let base = SessionPlan {
        document: document.clone(),
        no_op: true,
        projects,
        thread_links,
        unassigned_threads,
        previous_target,
    };
    if source_owner == target_owner {
        return Ok(base);
    }

    let mut result = root.clone();
    for key in &scoped {
        result.remove(key);
    }
    result.extend(source.globals.clone());
    let mut atoms = source.atoms.clone();
    if let Some(current) = root.get(ATOMS_KEY).and_then(Value::as_object) {
        for key in SHARED_ATOMS {
            if let Some(value) = current.get(*key) {
                atoms.insert((*key).to_owned(), value.clone());
            }
        }
    }
    result.insert(ATOMS_KEY.to_owned(), Value::Object(atoms));
    let saved = json!({
        "atoms": Value::Object(source.atoms),
        "globals": Value::Object(source.globals),
    });
    let mut inactive = inactive;
    inactive.insert(source_owner.to_owned(), saved.clone());
    inactive.insert(target_owner.to_owned(), saved);
    let mut state = state;
    state.insert("owner".into(), Value::String(source_owner.to_owned()));
    state.insert("inactive".into(), Value::Object(inactive));
    result.insert(STATE_KEY.to_owned(), Value::Object(state));
    Ok(SessionPlan {
        document: Value::Object(result),
        no_op: false,
        projects,
        thread_links,
        unassigned_threads,
        previous_target: base.previous_target,
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 在已确认 Codex 退出的前提下保留本地会话：读 `~/.codex/.codex-global-state.json`、
/// 制定计划、把目标账号原有状态留档到 `backup_dir`，再原子写回状态文件。
/// 任何一步失败都返回错误且不改动原文件（读回校验失败时尝试还原）。
pub(crate) fn preserve_before_switch(
    codex_home: &Path,
    backup_dir: &Path,
    source_auth: Option<&Value>,
    target_auth: &Value,
) -> Result<SessionPlan, &'static str> {
    let state_path = codex_home.join(GLOBAL_STATE_FILE);
    let original = fs::read(&state_path).map_err(|_| "未找到桌面端状态文件")?;
    let document: Value = serde_json::from_slice(&original).map_err(|_| "状态文件无法解析")?;
    let source = source_auth
        .and_then(auth_json::renderer_owner)
        .ok_or("无法识别当前账号")?;
    let target = auth_json::renderer_owner(target_auth).ok_or("无法识别目标账号")?;
    let plan = plan_session_overwrite(&document, &source, &target)?;
    if plan.no_op {
        return Ok(plan);
    }
    let backup = json!({
        "version": 1,
        "source_owner": source,
        "target_owner": target,
        "saved_ms": now_ms(),
        "previous_target": plan.previous_target,
    });
    let backup_bytes = serde_json::to_vec_pretty(&backup).map_err(|_| "备份无法序列化")?;
    secret::write_with_backup(&backup_dir.join(BACKUP_FILE), &backup_bytes, 2)
        .map_err(|_| "目标账号状态留档失败")?;
    let output = serde_json::to_vec_pretty(&plan.document).map_err(|_| "状态无法序列化")?;
    secret::write_with_backup(&state_path, &output, 2).map_err(|_| "状态写回失败")?;
    if fs::read(&state_path).ok().as_deref() != Some(output.as_slice()) {
        let _ = secret::write_atomic(&state_path, &original);
        return Err("状态写回校验失败");
    }
    Ok(plan)
}

#[cfg(test)]
#[path = "project_switch_tests.rs"]
mod tests;
