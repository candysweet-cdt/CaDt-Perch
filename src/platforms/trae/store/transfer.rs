//! TRAE 账号库的导出与导入。
//! 导出文本含登录令牌明文，只在用户确认后由应用层写出；导入逐项校验通过后才持锁写入。

use super::*;
use serde_json::Value;

const EXPORT_VERSION: u64 = 1;
const PLATFORM_KEY: &str = "trae-cn";

fn message(text: &str) -> PlatformError {
    PlatformError::Message(text.into())
}

fn row_error(number: usize, reason: &str) -> PlatformError {
    message(&format!("第 {number} 项{reason}，未导入任何账号。"))
}

pub(super) fn export(store: &AccountStore) -> Result<String, PlatformError> {
    let mut rows = Vec::new();
    for meta in store.list_metas()? {
        let creds = store.decode_credentials(&meta.key).map_err(|_| {
            message("有 TRAE 账号的登录快照无法读取，未导出。请重新导入该账号或解绑后再试。")
        })?;
        let credentials =
            serde_json::to_value(&creds).map_err(|_| message("导出内容无法序列化。"))?;
        rows.push(serde_json::json!({
            "label": meta.label,
            "uid": meta.uid,
            "credentials": credentials,
        }));
    }
    let doc = serde_json::json!({
        "version": EXPORT_VERSION,
        "platform": PLATFORM_KEY,
        "exported_at": now_secs(),
        "accounts": rows,
    });
    serde_json::to_string_pretty(&doc).map_err(|_| message("导出内容无法序列化。"))
}

pub(super) fn import(store: &AccountStore, payload: &str) -> Result<usize, PlatformError> {
    let planned = plan_import(payload)?;
    let _guard = store.acquire_lock()?;
    for (creds, label) in &planned {
        store.save_credentials_locked(creds, label.as_deref(), true)?;
    }
    Ok(planned.len())
}

fn plan_import(payload: &str) -> Result<Vec<(Credentials, Option<String>)>, PlatformError> {
    let value: Value = serde_json::from_str(payload.trim_start_matches('\u{feff}'))
        .map_err(|_| message("导入文件不是有效的 JSON。"))?;
    let rows: Vec<Value> = match &value {
        Value::Array(list) => list.clone(),
        Value::Object(map) => {
            if map
                .get("platform")
                .and_then(Value::as_str)
                .is_some_and(|platform| platform != PLATFORM_KEY)
            {
                return Err(message("导入文件不是 TRAE 中国版的账号文件。"));
            }
            if map
                .get("version")
                .and_then(Value::as_u64)
                .is_some_and(|version| version != EXPORT_VERSION)
            {
                return Err(message("导入文件的版本无法识别，请更新栖木后再试。"));
            }
            if let Some(accounts) = map.get("accounts") {
                accounts
                    .as_array()
                    .cloned()
                    .ok_or_else(|| message("导入文件的 accounts 格式不正确。"))?
            } else if map.contains_key("credentials") {
                vec![value.clone()]
            } else {
                return Err(message("导入文件不是 TRAE 中国版的账号文件。"));
            }
        }
        _ => return Err(message("导入文件不是 TRAE 中国版的账号文件。")),
    };
    if rows.is_empty() {
        return Err(message("导入文件里没有账号。"));
    }
    let mut planned: Vec<(Credentials, Option<String>)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let number = index + 1;
        let credentials = row
            .get("credentials")
            .cloned()
            .ok_or_else(|| row_error(number, "不是有效的 TRAE 登录"))?;
        let creds: Credentials = serde_json::from_value(credentials)
            .map_err(|_| row_error(number, "不是有效的 TRAE 登录"))?;
        if creds.v != CREDENTIAL_VERSION
            || !identity::valid_uid(&creds.uid)
            || !identity::valid_token(&creds.token)
            || key_for(&creds.uid).is_err()
        {
            return Err(row_error(number, "不是有效的 TRAE 登录"));
        }
        if let Some(uid) = row.get("uid").and_then(Value::as_str)
            && uid != creds.uid
        {
            return Err(row_error(number, "的账号标识与登录凭据不一致"));
        }
        let label = match row.get("label") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                let text = text.trim();
                if text.is_empty() {
                    None
                } else if text.chars().count() <= MAX_LABEL_CHARS
                    && !text.chars().any(char::is_control)
                {
                    Some(text.to_owned())
                } else {
                    return Err(row_error(number, "的别名应为 1–80 个可见字符"));
                }
            }
            Some(_) => return Err(row_error(number, "的别名应为 1–80 个可见字符")),
        };
        let key = key_for(&creds.uid)?;
        match planned
            .iter()
            .position(|(kept, _)| key_for(&kept.uid).ok().as_deref() == Some(key.as_str()))
        {
            Some(at) => planned[at] = (creds, label),
            None => planned.push((creds, label)),
        }
    }
    Ok(planned)
}
