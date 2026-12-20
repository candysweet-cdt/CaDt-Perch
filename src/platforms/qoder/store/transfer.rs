//! Qoder 账号库的整库导出与导入。
//! 导出文本含登录令牌明文，只在用户确认后写出；导入先逐行校验，全部通过后才持锁写入，
//! 任何一行无效都不会留下半成品。Electron safeStorage 的密钥只用来加解密客户端自己的
//! 登录文件，从不导出：切换时本来就会用本机密钥重新封装。

use super::*;
use serde_json::json;

const DOC_VERSION: u64 = 1;
const PLATFORM: &str = "qoder";
const LABEL_REASON: &str = "的别名应为 1–80 个可见字符";

/// 已通过校验、等待写入的一行。不含 Debug：`identity` 带登录令牌。
struct Planned {
    identity: Identity,
    label: Option<String>,
}

fn edition_tag(edition: Edition) -> &'static str {
    match edition {
        Edition::China => "cn",
        Edition::International => "intl",
    }
}

fn message(text: &str) -> PlatformError {
    PlatformError::Message(text.into())
}

fn row_error(number: usize, reason: &str) -> PlatformError {
    message(&format!("第 {number} 项{reason}，未导入任何账号。"))
}

fn unreadable() -> PlatformError {
    message("有账号的登录快照无法读取，未导出。请先在客户端重新登录该账号，或解绑后再试。")
}

/// 导入文件 → 账号行：接受整库文档、行数组或单个账号对象。
/// 声明了版本、平台或区服但与本库不符的文件直接拒绝，不去猜它的含义。
fn payload_rows(payload: &str, edition: Edition) -> Result<Vec<Value>, PlatformError> {
    let value: Value = serde_json::from_str(payload.trim_start_matches('\u{feff}'))
        .map_err(|_| message("导入文件不是有效的 JSON。"))?;
    if let Some(map) = value.as_object() {
        let version = map.get("version").filter(|value| !value.is_null());
        if version.is_some_and(|value| value.as_u64() != Some(DOC_VERSION)) {
            return Err(message("导入文件的版本无法识别，请更新栖木后再试。"));
        }
        if map
            .get("platform")
            .and_then(Value::as_str)
            .is_some_and(|platform| platform != PLATFORM)
        {
            return Err(message("导入文件不是 Qoder 的账号文件。"));
        }
        if map
            .get("edition")
            .and_then(Value::as_str)
            .is_some_and(|tag| tag != edition_tag(edition))
        {
            return Err(message(
                "导入文件来自另一区服的 Qoder，请切换到对应区服后再导入。",
            ));
        }
    }
    Ok(match &value {
        Value::Array(list) => list.clone(),
        Value::Object(map) if map.contains_key("accounts") => map
            .get("accounts")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| message("导入文件的 accounts 格式不正确。"))?,
        Value::Object(_) => vec![value.clone()],
        _ => return Err(message("导入文件不是 Qoder 的账号文件。")),
    })
}

fn plan_row(item: &Value, number: usize) -> Result<Planned, PlatformError> {
    let auth = item
        .get("auth")
        .filter(|value| value.is_object())
        .ok_or_else(|| row_error(number, "不是有效的 Qoder 登录"))?;
    // 与本机捕获走同一套身份规则：必须有 user 对象、合法 uid 与非空 token。
    let identity = identify(auth).map_err(|error| {
        row_error(
            number,
            match error {
                PlatformError::NotLoggedIn => "缺少登录令牌",
                _ => "不是有效的 Qoder 登录",
            },
        )
    })?;
    match item.get("uid").filter(|value| !value.is_null()) {
        None => {}
        Some(Value::String(uid)) if uid == &identity.uid => {}
        Some(_) => return Err(row_error(number, "的账号标识与登录凭据不一致")),
    }
    let label = match item.get("label").filter(|value| !value.is_null()) {
        None => None,
        Some(Value::String(text)) => match text.trim() {
            "" => None,
            text if text.chars().count() <= MAX_LABEL_CHARS
                && !text.chars().any(char::is_control) =>
            {
                Some(text.to_owned())
            }
            _ => return Err(row_error(number, LABEL_REASON)),
        },
        Some(_) => return Err(row_error(number, LABEL_REASON)),
    };
    Ok(Planned { identity, label })
}

/// 逐行校验并按账号键去重；这里不写任何文件。同一账号重复出现时保留最后一行，
/// 与逐行导入时后者覆盖前者一致。
fn plan(payload: &str, edition: Edition) -> Result<Vec<Planned>, PlatformError> {
    let mut plan = Vec::new();
    for (index, item) in payload_rows(payload, edition)?.into_iter().enumerate() {
        let incoming = plan_row(&item, index + 1)?;
        match plan
            .iter()
            .position(|kept: &Planned| kept.identity.key == incoming.identity.key)
        {
            Some(at) => plan[at] = incoming,
            None => plan.push(incoming),
        }
    }
    if plan.is_empty() {
        return Err(message("导入文件里没有账号。"));
    }
    Ok(plan)
}

impl AccountStore {
    /// 导出全部已绑定账号（已解绑的墓碑不在其中）。
    /// 读不出或与索引不符的快照会让整次导出失败：静默跳过会让用户以为备份完整，其实少了一个账号。
    pub fn export_accounts(&self) -> Result<String, PlatformError> {
        let mut rows = Vec::new();
        for meta in self.list_metas()? {
            let value = self.saved_value(&meta.key).map_err(|_| unreadable())?;
            rows.push(json!({
                "label": meta.label,
                "uid": meta.uid,
                "auth": value,
            }));
        }
        let doc = json!({
            "version": DOC_VERSION,
            "platform": PLATFORM,
            "edition": edition_tag(self.edition),
            "exported_at": now_secs(),
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc).map_err(|_| message("导出内容无法序列化。"))
    }

    /// 导入账号文件，返回新增或更新的账号数。全部行校验通过后才开始写入；
    /// 导入是用户的显式操作，之前解绑的账号会重新绑定。
    pub fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let plan = plan(payload, self.edition)?;
        let _guard = self.acquire_lock()?;
        for row in &plan {
            self.save_snapshot_with_label_locked(&row.identity, true, row.label.as_deref())?;
        }
        Ok(plan.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "cadt-perch-qoder-transfer-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn store(dir: &TempDir, edition: Edition) -> AccountStore {
        AccountStore::new(Locations::test_locations(
            dir.0.join("roaming"),
            dir.0.join("state"),
            edition,
        ))
    }

    fn login(uid: &str, token: &str, name: &str) -> Value {
        json!({
            "token": token,
            "refreshToken": format!("fixture-refresh-{token}"),
            "expiresAt": "2099-01-01T00:00:00Z",
            "user": {"id": uid, "name": name, "email": format!("{uid}@example.com"), "phone": ""}
        })
    }

    /// 相当于在客户端登录后由栖木捕获。返回账号键。
    fn capture(store: &AccountStore, value: &Value) -> String {
        let _guard = store.acquire_lock().unwrap();
        store
            .save_snapshot_locked(&identify(value).unwrap(), false)
            .unwrap()
            .unwrap()
    }

    fn labels(store: &AccountStore) -> Vec<(String, String)> {
        let mut metas: Vec<(String, String)> = store
            .list_metas()
            .unwrap()
            .into_iter()
            .map(|meta| (meta.key, meta.label))
            .collect();
        metas.sort();
        metas
    }

    #[test]
    fn exports_and_imports_bundles_strictly_without_partial_writes() {
        let source_dir = TempDir::new("src");
        let source = store(&source_dir, Edition::China);
        let a = capture(&source, &login("user-a", "fixture-token-a", "合成甲"));
        let b = capture(&source, &login("user-b", "fixture-token-b", "合成乙"));
        assert_ne!(a, b);
        source.rename(&a, "甲").unwrap();

        let exported = source.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"qoder\""));
        assert!(exported.contains("\"edition\": \"cn\""));
        assert!(exported.contains("fixture-token-a") && exported.contains("fixture-token-b"));
        // safeStorage 密钥不随账号导出：切换时本来就会用本机密钥重新封装。
        assert!(!exported.contains("encrypted_key"));
        let doc: Value = serde_json::from_str(&exported).unwrap();
        let rows = doc["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let row = |uid: &str| {
            rows.iter()
                .find(|row| row["uid"] == json!(uid))
                .unwrap()
                .clone()
        };
        assert_eq!(row("user-a")["label"], json!("甲"));
        assert_eq!(row("user-b")["label"], json!("合成乙"));

        // 目标机：已有另一个账号。
        let target_dir = TempDir::new("dst");
        let target = store(&target_dir, Edition::China);
        capture(&target, &login("other", "fixture-token-live", "当前"));
        let all = |a: &str, b: &str| {
            [
                ("other".to_string(), "当前".to_string()),
                ("user-a".to_string(), a.to_string()),
                ("user-b".to_string(), b.to_string()),
            ]
        };

        // 一行有效、一行缺令牌：整份拒绝，目标库不变。
        let bad = json!({"accounts": [
            {"label": "甲", "auth": login("user-a", "fixture-token-a", "合成甲")},
            {"label": "坏行", "auth": {"user": {"id": "user-z"}}}
        ]})
        .to_string();
        let error = target.import_accounts(&bad).unwrap_err().to_string();
        assert!(
            error.contains("第 2 项") && error.contains("未导入任何账号"),
            "{error}"
        );
        assert_eq!(labels(&target), [("other".to_string(), "当前".to_string())]);
        assert!(
            !target
                .locations()
                .accounts_dir()
                .join("user-a.dpapi")
                .exists()
        );

        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        assert_eq!(labels(&target), all("甲", "合成乙"));
        assert_eq!(
            target.saved_value("user-a").unwrap()["token"],
            json!("fixture-token-a")
        );
        assert_eq!(
            target.saved_value("user-b").unwrap()["refreshToken"],
            json!("fixture-refresh-fixture-token-b")
        );
        assert!(target.saved_value("other").is_ok());

        // 凭据没变的更新：只改别名，不重写凭据文件。
        let snapshot = target.locations().accounts_dir().join("user-a.dpapi");
        let before = fs::read(&snapshot).unwrap();
        let relabelled = json!({"accounts": [
            {"label": "新别名", "auth": login("user-a", "fixture-token-a", "合成甲")}
        ]})
        .to_string();
        assert_eq!(target.import_accounts(&relabelled).unwrap(), 1);
        assert_eq!(labels(&target), all("新别名", "合成乙"));
        assert_eq!(fs::read(&snapshot).unwrap(), before);

        // 同一份文件再导入：更新而不是重复；文件里的别名覆盖本地别名。
        target.rename("user-b", "本地乙").unwrap();
        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        assert_eq!(labels(&target), all("甲", "合成乙"));

        // 文件里的别名为空时不覆盖本地别名。
        target.rename("user-b", "本地乙").unwrap();
        let unlabelled = json!({"accounts": [
            {"label": "", "auth": login("user-b", "fixture-token-b", "合成乙")}
        ]})
        .to_string();
        assert_eq!(target.import_accounts(&unlabelled).unwrap(), 1);
        assert_eq!(labels(&target), all("甲", "本地乙"));

        // 已解绑的账号由显式导入重新绑定。
        target.unbind("user-b").unwrap();
        assert_eq!(target.list_metas().unwrap().len(), 2);
        assert_eq!(target.import_accounts(&exported).unwrap(), 2);
        assert_eq!(labels(&target), all("甲", "合成乙"));

        // 另一区服、其他平台或空的文件一律拒绝。
        let intl_dir = TempDir::new("intl");
        let intl = store(&intl_dir, Edition::International);
        let error = intl.import_accounts(&exported).unwrap_err().to_string();
        assert!(error.contains("区服"), "{error}");
        assert!(intl.list_metas().unwrap().is_empty());
        let foreign = exported.replace("\"qoder\"", "\"workbuddy\"");
        assert!(
            target
                .import_accounts(&foreign)
                .unwrap_err()
                .to_string()
                .contains("Qoder")
        );
        assert!(target.import_accounts("{\"accounts\": []}").is_err());
        assert!(target.import_accounts("not json").is_err());

        // 另一实例正持有 Qoder 的操作锁时直接失败，不等待也不写入。
        let held = target.acquire_lock().unwrap();
        assert!(target.import_accounts(&exported).is_err());
        drop(held);
        assert_eq!(labels(&target), all("甲", "合成乙"));
    }
}
