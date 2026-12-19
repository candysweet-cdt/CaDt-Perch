use super::*;
use serde_json::json;

fn auth(user: &str, account: &str) -> Value {
    let jwt = auth_json::fixture_jwt(&json!({
        "https://api.openai.com/auth": {
            "chatgpt_user_id": user,
            "chatgpt_account_id": account,
        }
    }));
    auth_json::normalize(&json!({"tokens": {
        "access_token": jwt, "id_token": jwt, "refresh_token": "refresh", "account_id": account
    }}))
    .unwrap()
}

fn owners() -> (String, String, Value, Value) {
    let source = auth("user-a", "acct-a");
    let target = auth("user-b", "acct-b");
    let source_owner = auth_json::renderer_owner(&source).unwrap();
    let target_owner = auth_json::renderer_owner(&target).unwrap();
    assert_eq!(source_owner.len(), 64);
    assert_ne!(source_owner, target_owner);
    (source_owner, target_owner, source, target)
}

fn sample_document(source: &str, target: &str) -> Value {
    json!({
        "electron-main-window-bounds": {"width": 1200, "height": 800},
        "electron-persisted-atom-state": {
            "composer-prompt-drafts-v2": {"t1": "draft"},
            "thread-sort-key": "created",
            "last_completed_onboarding": 1700000000,
        },
        "local-projects": {
            "p1": {"id": "p1", "name": "Alpha", "rootPaths": ["D:/alpha"], "createdAt": 1, "updatedAt": 2}
        },
        "thread-project-assignments": {
            "t1": {"projectId": "p1", "projectKind": "local"}
        },
        "projectless-thread-ids": ["t2", "t3"],
        "queued-follow-ups": ["q1"],
        "electron-account-renderer-state-v1": {
            "owner": source,
            "inactive": {
                target: {
                    "atoms": {"old-draft": "keep-or-backup"},
                    "globals": {"local-projects": {"pb": {"id": "pb", "name": "Beta"}}}
                }
            }
        }
    })
}

#[test]
fn plan_overwrites_target_slot_and_keeps_active_globals() {
    let (source, target, _, _) = owners();
    let document = sample_document(&source, &target);
    let plan = plan_session_overwrite(&document, &source, &target).unwrap();
    assert!(!plan.no_op);
    assert_eq!(
        (plan.projects, plan.thread_links, plan.unassigned_threads),
        (1, 1, 2)
    );
    assert!(plan.previous_target.is_some());
    assert_eq!(
        plan.previous_target.unwrap()["globals"]["local-projects"],
        json!({"pb": {"id": "pb", "name": "Beta"}})
    );

    let out = plan.document;
    // 非账号作用域字段原样保留；作用域内沿用源账号的活动 globals。
    assert_eq!(out["electron-main-window-bounds"]["width"], 1200);
    assert_eq!(out["local-projects"], document["local-projects"]);
    assert_eq!(
        out["thread-project-assignments"],
        document["thread-project-assignments"]
    );
    assert_eq!(out["projectless-thread-ids"], json!(["t2", "t3"]));
    assert_eq!(out["queued-follow-ups"], json!(["q1"]));
    // 共享原子状态保留当前值，账号私有草稿随源账号保存。
    assert_eq!(
        out["electron-persisted-atom-state"]["thread-sort-key"],
        "created"
    );
    assert_eq!(
        out["electron-persisted-atom-state"]["last_completed_onboarding"],
        1700000000
    );
    assert_eq!(
        out["electron-persisted-atom-state"]["composer-prompt-drafts-v2"],
        json!({"t1": "draft"})
    );
    // owner 仍是源账号；目标账号槽位写成与源账号一致的一份状态，供桌面端启动时切换。
    assert_eq!(out["electron-account-renderer-state-v1"]["owner"], source);
    let inactive = &out["electron-account-renderer-state-v1"]["inactive"];
    assert_eq!(inactive[&source], inactive[&target]);
    assert_eq!(
        inactive[&target]["globals"]["local-projects"],
        document["local-projects"]
    );
    assert_eq!(
        inactive[&source]["atoms"],
        json!({"composer-prompt-drafts-v2": {"t1": "draft"}})
    );
    assert!(inactive[&source]["atoms"].get("thread-sort-key").is_none());
}

#[test]
fn plan_same_owner_is_noop() {
    let (source, target, _, _) = owners();
    let document = sample_document(&source, &target);
    let plan = plan_session_overwrite(&document, &source, &source).unwrap();
    assert!(plan.no_op);
    assert_eq!(plan.document, document);
}

#[test]
fn plan_reads_archived_source_when_owner_cleared() {
    let (source, target, _, _) = owners();
    let document = json!({
        "electron-account-renderer-state-v1": {
            "owner": null,
            "inactive": {
                source.as_str(): {
                    "atoms": {"restored": true},
                    "globals": {"local-projects": {"pa": {"id": "pa", "name": "Alpha"}}}
                },
                target.as_str(): {"atoms": {}, "globals": {}}
            }
        }
    });
    let plan = plan_session_overwrite(&document, &source, &target).unwrap();
    assert!(!plan.no_op);
    assert_eq!(plan.projects, 1);
    assert_eq!(
        plan.document["local-projects"],
        json!({"pa": {"id": "pa", "name": "Alpha"}})
    );
    assert_eq!(
        plan.document["electron-persisted-atom-state"],
        json!({"restored": true})
    );
    assert_eq!(
        plan.document["electron-account-renderer-state-v1"]["owner"],
        source
    );
    assert_eq!(
        plan.document["electron-account-renderer-state-v1"]["inactive"][&target]["globals"]["local-projects"],
        json!({"pa": {"id": "pa", "name": "Alpha"}})
    );
}

#[test]
fn plan_rejects_malformed_states_and_owners() {
    let (source, target, _, _) = owners();
    assert!(plan_session_overwrite(&json!([]), &source, &target).is_err());
    assert!(plan_session_overwrite(&json!({}), "bad", &target).is_err());
    assert!(plan_session_overwrite(&json!({}), &source, &target.to_uppercase()).is_err());
    assert!(
        plan_session_overwrite(
            &json!({"electron-account-renderer-state-v1": {"inactive": []}}),
            &source,
            &target
        )
        .is_err()
    );
    // 其它版本的账号状态键不被理解：返回错误，由调用方降级为普通切号。
    let future = json!({"electron-account-renderer-state-v2": {"owner": source}});
    assert!(plan_session_overwrite(&future, &source, &target).is_err());
}

fn scratch(name: &str) -> std::path::PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir =
        std::env::temp_dir().join(format!("cadt-perch-{name}-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn preserve_writes_state_with_backup_and_degrades_without_touching_files() {
    let (source, target, source_auth, target_auth) = owners();
    let root = scratch("codex-session");
    let codex_home = root.join("codex");
    let backup_dir = root.join("state");
    fs::create_dir_all(&codex_home).unwrap();
    let state_path = codex_home.join(GLOBAL_STATE_FILE);
    let document = sample_document(&source, &target);
    fs::write(&state_path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();

    let plan = preserve_before_switch(&codex_home, &backup_dir, Some(&source_auth), &target_auth)
        .expect("应保留会话");
    assert!(!plan.no_op);
    let written: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(
        written["electron-account-renderer-state-v1"]["owner"],
        source
    );
    assert_eq!(
        written["electron-account-renderer-state-v1"]["inactive"][&target]["globals"]["local-projects"],
        document["local-projects"]
    );
    let backup: Value =
        serde_json::from_slice(&fs::read(backup_dir.join(BACKUP_FILE)).unwrap()).unwrap();
    assert_eq!(backup["target_owner"], target);
    assert_eq!(
        backup["previous_target"]["globals"]["local-projects"],
        json!({"pb": {"id": "pb", "name": "Beta"}})
    );
    // 同一账号再切一次是 no-op，不改写也不再产生备份轮换。
    let before = fs::read(&state_path).unwrap();
    let plan =
        preserve_before_switch(&codex_home, &backup_dir, Some(&target_auth), &target_auth).unwrap();
    assert!(plan.no_op);
    assert_eq!(fs::read(&state_path).unwrap(), before);

    // 无法识别源账号、状态文件损坏或缺失时返回错误且不改动文件。
    let before = fs::read(&state_path).unwrap();
    assert!(preserve_before_switch(&codex_home, &backup_dir, None, &target_auth).is_err());
    assert_eq!(fs::read(&state_path).unwrap(), before);
    fs::write(&state_path, b"{not json").unwrap();
    assert!(
        preserve_before_switch(&codex_home, &backup_dir, Some(&source_auth), &target_auth).is_err()
    );
    assert_eq!(fs::read(&state_path).unwrap(), b"{not json");
    fs::remove_file(&state_path).unwrap();
    assert!(
        preserve_before_switch(&codex_home, &backup_dir, Some(&source_auth), &target_auth).is_err()
    );
    assert!(!state_path.exists());
    let _ = fs::remove_dir_all(&root);
}
