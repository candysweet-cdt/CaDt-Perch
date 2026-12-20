//! WorkBuddy 账号库的整库导出与导入。
//! 导出文本含登录凭据明文，只在用户确认后写出；导入先逐行校验，全部通过后才持锁写入，
//! 任何一行无效都不会留下半成品。客户端 5.13+ 把令牌存成 `$wbEncrypted` 信封，
//! Rust 侧无法解密，这类字段按原样导出与导入，不当作无效。

use super::*;
use crate::core::crypto;
use crate::platforms::workbuddy::paths::state_tag;
use serde_json::json;

const DOC_VERSION: u64 = 1;
const PLATFORM: &str = "workbuddy";
const LABEL_REASON: &str = "的别名应为 1–80 个可见字符";

/// 已通过校验、等待写入的一行。不含 Debug：`raw` 是凭据原文。
struct Planned {
    key: String,
    raw: Vec<u8>,
    label: Option<String>,
    nonce: Option<Vec<u8>>,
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
            return Err(message("导入文件不是 WorkBuddy 的账号文件。"));
        }
        if map
            .get("edition")
            .and_then(Value::as_str)
            .is_some_and(|tag| tag != state_tag(edition))
        {
            return Err(message(
                "导入文件来自另一区服的 WorkBuddy，请切换到对应区服后再导入。",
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
        _ => return Err(message("导入文件不是 WorkBuddy 的账号文件。")),
    })
}

fn plan_row(item: &Value, edition: Edition, number: usize) -> Result<Planned, PlatformError> {
    let auth = item
        .get("auth")
        .filter(|value| value.is_object())
        .ok_or_else(|| row_error(number, "不是有效的 WorkBuddy 登录"))?;
    let raw =
        serde_json::to_vec(auth).map_err(|_| row_error(number, "不是有效的 WorkBuddy 登录"))?;
    // 与本机捕获走同一套身份规则（uid、企业作用域、`$wbEncrypted` 信封都算完整登录）。
    let identity = identify(&raw, edition).map_err(|error| {
        row_error(
            number,
            match error {
                PlatformError::NotLoggedIn => "缺少访问令牌",
                _ => "不是有效的 WorkBuddy 登录",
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
    // nonce 是设备登录状态，不是秘密；它必须跟着这份凭据走，否则切换后客户端要求重新登录。
    let nonce = match item.get("nonce").filter(|value| !value.is_null()) {
        None => None,
        Some(Value::String(text)) if text.is_empty() => None,
        Some(Value::String(text)) => {
            let bytes = crypto::base64_decode(text)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| row_error(number, "的设备登录状态无法解析"))?;
            if bytes.len() as u64 > NONCE_MAX {
                return Err(row_error(number, "的设备登录状态过大"));
            }
            Some(bytes)
        }
        Some(_) => return Err(row_error(number, "的设备登录状态无法解析")),
    };
    Ok(Planned {
        key: identity.key,
        raw,
        label,
        nonce,
    })
}

/// 逐行校验并按账号键去重；这里不写任何文件。同一账号重复出现时保留最后一行，
/// 与逐行导入时后者覆盖前者一致。
fn plan(payload: &str, edition: Edition) -> Result<Vec<Planned>, PlatformError> {
    let mut plan = Vec::new();
    for (index, item) in payload_rows(payload, edition)?.into_iter().enumerate() {
        let incoming = plan_row(&item, edition, index + 1)?;
        match plan
            .iter()
            .position(|kept: &Planned| kept.key == incoming.key)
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
            let nonce = self.saved_nonce(&meta.key)?;
            rows.push(json!({
                "label": meta.label,
                "uid": meta.uid,
                "nonce": nonce.map(|bytes| crypto::base64_encode(&bytes)),
                "auth": value,
            }));
        }
        let doc = json!({
            "version": DOC_VERSION,
            "platform": PLATFORM,
            "edition": state_tag(self.edition),
            "exported_at": now_secs(),
            "accounts": rows,
        });
        serde_json::to_string_pretty(&doc).map_err(|_| message("导出内容无法序列化。"))
    }

    /// 导入账号文件，返回新增或更新的账号数。全部行校验通过后才开始写入；
    /// 导入是用户的显式操作，之前解绑的账号会重新绑定。
    pub fn import_accounts(&self, payload: &str) -> Result<usize, PlatformError> {
        let plan = plan(payload, self.edition)?;
        let _guard = transaction::acquire(&self.locations)?;
        for row in &plan {
            self.capture_with_nonce(
                &row.raw,
                row.label.as_deref(),
                Nonce::Saved(row.nonce.as_deref()),
            )?;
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
                "cadt-perch-workbuddy-transfer-{name}-{}-{}",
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
        AccountStore::new(
            Locations {
                home: dir.0.join("home"),
                local: dir.0.join("local"),
                program_dirs: Vec::new(),
                state: dir.0.join("state"),
            },
            edition,
        )
    }

    /// 合成登录；令牌与昵称可以是明文或 `$wbEncrypted` 信封对象。
    fn auth(uid: &str, token: Value, enterprise: &str, nickname: Value) -> Value {
        json!({
            "account": {
                "uid": uid,
                "type": "personal",
                "enterpriseName": enterprise,
                "nickname": nickname,
            },
            "auth": { "accessToken": token, "domain": "www.workbuddy.cn" }
        })
    }

    /// 相当于在客户端登录后由栖木捕获；`nonce` 是此时客户端的设备 nonce。返回账号键。
    fn capture(store: &AccountStore, auth: &Value, nonce: &[u8]) -> String {
        let data = store.data_dir();
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("login-device-nonce"), nonce).unwrap();
        let path = store.auth_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, serde_json::to_vec(auth).unwrap()).unwrap();
        store.sync_current(false).unwrap().unwrap().to_string()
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
        let envelope = json!({"$wbEncrypted": 1, "envelope": "Zml4dHVyZQ"});
        let source_dir = TempDir::new("src");
        let source = store(&source_dir, Edition::China);
        let a = capture(
            &source,
            &auth(
                "user-a",
                json!("fixture-token-a"),
                "测试企业",
                json!("合成昵称"),
            ),
            b"nonce-a",
        );
        source.rename(&a, "甲").unwrap();
        capture(
            &source,
            &auth(
                "user-b",
                json!("fixture-token-b"),
                "测试企业",
                json!("合成昵称"),
            ),
            b"nonce-b",
        );
        // 5.13+ 的信封令牌：Rust 侧不当作无效；名称也是信封，所以别名留空。
        let c = capture(
            &source,
            &auth("user-c", envelope.clone(), "", envelope.clone()),
            b"nonce-c",
        );
        assert_eq!((a.as_str(), c.as_str()), ("user-a", "user-c"));

        let exported = source.export_accounts().unwrap();
        assert!(exported.contains("\"platform\": \"workbuddy\""));
        assert!(exported.contains("\"edition\": \"cn\""));
        assert!(exported.contains("fixture-token-a") && exported.contains("fixture-token-b"));
        assert!(exported.contains("$wbEncrypted"));
        let doc: Value = serde_json::from_str(&exported).unwrap();
        let rows = doc["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        let row = |uid: &str| {
            rows.iter()
                .find(|row| row["uid"] == json!(uid))
                .unwrap()
                .clone()
        };
        assert_eq!(row("user-a")["label"], json!("甲"));
        assert_eq!(
            row("user-a")["nonce"],
            json!(crypto::base64_encode(b"nonce-a"))
        );
        assert_eq!(row("user-b")["label"], json!("测试企业"));
        assert_eq!(row("user-c")["label"], json!(""));

        // 目标机：已登录另一个账号，设备 nonce 也不同。
        let target_dir = TempDir::new("dst");
        let target = store(&target_dir, Edition::China);
        let live = auth(
            "other",
            json!("fixture-token-live"),
            "测试企业",
            json!("合成昵称"),
        );
        capture(&target, &live, b"nonce-live");
        let only_live = [("other".to_string(), "测试企业".to_string())];

        // 一行有效、一行缺令牌：整份拒绝，目标库与客户端登录文件都不变。
        let bad = json!({"accounts": [
            {"label": "甲", "nonce": crypto::base64_encode(b"nonce-a"),
             "auth": auth("user-a", json!("fixture-token-a"), "", json!(""))},
            {"label": "坏行", "auth": {"account": {"uid": "user-z"}, "auth": {}}}
        ]})
        .to_string();
        let error = target.import_accounts(&bad).unwrap_err().to_string();
        assert!(
            error.contains("第 2 项") && error.contains("未导入任何账号"),
            "{error}"
        );
        assert_eq!(labels(&target), only_live);
        let accounts = target.locations().accounts_dir();
        assert!(!accounts.join("user-a.dpapi").exists());
        assert!(!accounts.join("user-a.nonce").exists());

        assert_eq!(target.import_accounts(&exported).unwrap(), 3);
        assert_eq!(
            labels(&target),
            [
                ("other".into(), "测试企业".into()),
                ("user-a".into(), "甲".into()),
                ("user-b".into(), "测试企业".into()),
                ("user-c".into(), String::new()),
            ]
        );
        // 令牌原样落库；nonce 是导出文件里该账号自己的，不是目标机当前登录的。
        assert_eq!(
            target.saved_value("user-a").unwrap()["auth"]["accessToken"],
            json!("fixture-token-a")
        );
        assert_eq!(
            target.saved_value("user-c").unwrap()["auth"]["accessToken"],
            envelope
        );
        for (key, nonce) in [
            ("user-a", &b"nonce-a"[..]),
            ("user-b", &b"nonce-b"[..]),
            ("user-c", &b"nonce-c"[..]),
        ] {
            assert_eq!(
                fs::read(accounts.join(format!("{key}.nonce"))).unwrap(),
                nonce
            );
        }
        assert_eq!(
            target.saved_nonce("other").unwrap().as_deref(),
            Some(&b"nonce-live"[..])
        );
        // 客户端当前登录不受导入影响。
        assert_eq!(target.current_key().as_deref(), Some("other"));
        assert_eq!(
            fs::read(target.auth_path()).unwrap(),
            serde_json::to_vec(&live).unwrap()
        );
        assert_eq!(
            fs::read(target.data_dir().join("login-device-nonce")).unwrap(),
            b"nonce-live"
        );

        // 同一份文件再导入：更新而不是重复。文件里的别名覆盖本地别名，空别名不覆盖。
        target.rename("user-a", "目标机别名").unwrap();
        target.rename("user-c", "本地别名").unwrap();
        assert_eq!(target.import_accounts(&exported).unwrap(), 3);
        let after = labels(&target);
        assert_eq!(after.len(), 4);
        assert_eq!(after[1].1, "甲");
        assert_eq!(after[3].1, "本地别名");

        // 文件里没有 nonce 的行只更新凭据，不清掉本机已保存的 nonce。
        let without_nonce = json!({"accounts": [
            {"label": "甲", "nonce": null,
             "auth": auth("user-a", json!("fixture-token-a2"), "", json!(""))}
        ]})
        .to_string();
        assert_eq!(target.import_accounts(&without_nonce).unwrap(), 1);
        assert_eq!(
            target.saved_value("user-a").unwrap()["auth"]["accessToken"],
            json!("fixture-token-a2")
        );
        assert_eq!(fs::read(accounts.join("user-a.nonce")).unwrap(), b"nonce-a");
        assert_eq!(labels(&target).len(), 4);

        // 其他平台、另一区服或空的文件一律拒绝。
        let foreign = exported.replace("\"workbuddy\"", "\"qoder\"");
        assert!(
            target
                .import_accounts(&foreign)
                .unwrap_err()
                .to_string()
                .contains("WorkBuddy")
        );
        let intl_dir = TempDir::new("intl");
        let intl = store(&intl_dir, Edition::International);
        let error = intl.import_accounts(&exported).unwrap_err().to_string();
        assert!(error.contains("区服"), "{error}");
        assert!(intl.list_metas().unwrap().is_empty());
        assert!(target.import_accounts("{\"accounts\": []}").is_err());
        assert!(target.import_accounts("not json").is_err());
        assert_eq!(labels(&target).len(), 4);

        // 记事本保存带 UTF-8 BOM 的导出文件也能正常导入。
        let bom_dir = TempDir::new("bom");
        let bom_store = store(&bom_dir, Edition::China);
        let with_bom = format!("\u{feff}{exported}");
        assert_eq!(bom_store.import_accounts(&with_bom).unwrap(), 3);
        assert_eq!(labels(&bom_store).len(), 3);
    }
}
