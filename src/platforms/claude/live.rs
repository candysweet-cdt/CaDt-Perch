//! Claude Code 本机登录文件的读写：写回前备份、原子替换、读回校验，失败还原。
//! 只改 `.credentials.json` 的 `claudeAiOauth` 与 `settings.json` 的 `env` 关键键，其余内容保持原样。

use super::{PlatformError, paths, store::Secret};
use crate::core::secret;
use serde_json::{Value, json};
use std::{fs, path::Path};

const ENV_KEYS: [&str; 4] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_MODEL",
];

fn read_json(path: &Path) -> Result<Option<(Value, Vec<u8>)>, PlatformError> {
    let raw = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PlatformError::System),
    };
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|_| PlatformError::Message("本机 Claude 配置文件无法解析，未修改。".into()))?;
    if !value.is_object() {
        return Err(PlatformError::Message(
            "本机 Claude 配置文件格式异常，未修改。".into(),
        ));
    }
    Ok(Some((value, raw)))
}

fn write_verified(
    path: &Path,
    bytes: &[u8],
    previous: &Option<Vec<u8>>,
) -> Result<(), PlatformError> {
    let failed = || {
        PlatformError::Message(
            "写入 Claude 登录文件失败或校验不一致，已尝试还原；请检查文件是否被占用。".into(),
        )
    };
    if secret::write_with_backup(path, bytes, 2).is_err() {
        let _ = restore_previous(path, previous);
        return Err(failed());
    }
    let ok = fs::read(path).map(|data| data == bytes).unwrap_or(false);
    if !ok {
        let _ = restore_previous(path, previous);
        return Err(failed());
    }
    Ok(())
}

fn restore_previous(path: &Path, previous: &Option<Vec<u8>>) -> Result<(), PlatformError> {
    match previous {
        Some(bytes) => secret::write_atomic(path, bytes)
            .map_err(|_| PlatformError::Message("还原 Claude 登录文件失败。".into())),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(PlatformError::Message("还原 Claude 登录文件失败。".into())),
        },
    }
}

pub(crate) struct Prepared {
    pub credentials: Option<(std::path::PathBuf, Vec<u8>, Option<Vec<u8>>)>,
    pub settings: (std::path::PathBuf, Vec<u8>, Option<Vec<u8>>),
}

/// 校验并准备要写入的字节（不落盘），让调用方在写任何文件前发现格式错误。
pub(crate) fn prepare(home: &Path, secret: &Secret) -> Result<Prepared, PlatformError> {
    let settings_path = paths::settings_path(home);
    let (mut settings, settings_previous) = match read_json(&settings_path)? {
        Some((value, raw)) => (value, Some(raw)),
        None => (json!({}), None),
    };
    let doc = settings
        .as_object_mut()
        .ok_or_else(|| PlatformError::Message("Claude settings.json 格式异常，未切换。".into()))?;
    if !doc.contains_key("env") {
        doc.insert("env".into(), json!({}));
    }
    let env = doc
        .get_mut("env")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            PlatformError::Message("Claude settings.json 的 env 不是对象，未切换。".into())
        })?;
    let mut prepared_credentials = None;
    match secret {
        Secret::OAuth(credentials) => {
            for key in ENV_KEYS {
                env.remove(key);
            }
            let credentials_path = paths::credentials_path(home);
            let (mut doc, previous) = match read_json(&credentials_path)? {
                Some((value, raw)) => (value, Some(raw)),
                None => (json!({}), None),
            };
            doc["claudeAiOauth"] = credentials.clone();
            let bytes = serde_json::to_vec_pretty(&doc)
                .map_err(|_| PlatformError::Message("Claude 凭据无法序列化。".into()))?;
            prepared_credentials = Some((credentials_path, bytes, previous));
        }
        Secret::Api {
            base_url,
            api_key,
            model,
        } => {
            env.remove("ANTHROPIC_AUTH_TOKEN");
            env.insert("ANTHROPIC_API_KEY".into(), json!(api_key));
            env.insert("ANTHROPIC_BASE_URL".into(), json!(base_url));
            if model.is_empty() {
                env.remove("ANTHROPIC_MODEL");
            } else {
                env.insert("ANTHROPIC_MODEL".into(), json!(model));
            }
        }
    }
    let settings_bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|_| PlatformError::Message("Claude 设置无法序列化。".into()))?;
    Ok(Prepared {
        credentials: prepared_credentials,
        settings: (settings_path, settings_bytes, settings_previous),
    })
}

/// 按 prepared 写盘；凭据写入成功但设置失败时还原凭据。
pub(crate) fn commit(prepared: Prepared) -> Result<(), PlatformError> {
    let mut wrote_credentials: Option<(std::path::PathBuf, Option<Vec<u8>>)> = None;
    if let Some((path, bytes, previous)) = prepared.credentials {
        write_verified(&path, &bytes, &previous)?;
        wrote_credentials = Some((path, previous));
    }
    let (settings_path, settings_bytes, settings_previous) = prepared.settings;
    if let Err(error) = write_verified(&settings_path, &settings_bytes, &settings_previous) {
        if let Some((path, previous)) = wrote_credentials {
            let _ = restore_previous(&path, &previous);
        }
        return Err(error);
    }
    Ok(())
}

pub(crate) fn activate(home: &Path, secret: &Secret) -> Result<(), PlatformError> {
    commit(prepare(home, secret)?)
}

/// 仅当本机 `.credentials.json` 仍等于刷新前的 accessToken 与 refreshToken 时写回新凭据，
/// 避免覆盖用户随后在客户端完成的新登录。
pub(crate) fn replace_if_matches(
    home: &Path,
    previous: &Value,
    updated: &Value,
) -> Result<(), PlatformError> {
    let path = paths::credentials_path(home);
    let Some((mut doc, previous_bytes)) = read_json(&path)? else {
        return Ok(());
    };
    let live = doc.get("claudeAiOauth");
    let same = |key: &str| {
        live.and_then(|v| v.get(key)).and_then(Value::as_str)
            == previous.get(key).and_then(Value::as_str)
    };
    if !(same("accessToken") && same("refreshToken")) {
        return Ok(());
    }
    doc["claudeAiOauth"] = updated.clone();
    let bytes = serde_json::to_vec_pretty(&doc)
        .map_err(|_| PlatformError::Message("Claude 凭据无法序列化。".into()))?;
    let previous = Some(previous_bytes);
    write_verified(&path, &bytes, &previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cadt-claude-live-{tag}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join(".claude")).unwrap();
        dir
    }

    #[test]
    fn switching_oauth_preserves_other_settings_and_credentials_keys() {
        let home = temp_home("oauth");
        let creds = paths::credentials_path(&home);
        fs::write(
            &creds,
            br#"{"mcpOAuth":{"keep":true},"claudeAiOauth":{"accessToken":"old"}}"#,
        )
        .unwrap();
        let settings = paths::settings_path(&home);
        fs::write(
            &settings,
            br#"{"permissions":{"allow":["Read"]},"env":{"OTHER":"x","ANTHROPIC_API_KEY":"old"}}"#,
        )
        .unwrap();
        let secret = Secret::OAuth(json!({"accessToken": "new", "refreshToken": "r"}));
        activate(&home, &secret).unwrap();
        let doc: Value = serde_json::from_slice(&fs::read(&creds).unwrap()).unwrap();
        assert_eq!(doc["mcpOAuth"]["keep"], true);
        assert_eq!(doc["claudeAiOauth"]["accessToken"], "new");
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(saved["permissions"]["allow"][0], "Read");
        assert_eq!(saved["env"]["OTHER"], "x");
        assert!(saved["env"].get("ANTHROPIC_API_KEY").is_none());
        assert!(creds.with_file_name(".credentials.json.1.bak").exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn api_account_writes_env_without_touching_credentials_file() {
        let home = temp_home("api");
        let creds = paths::credentials_path(&home);
        fs::write(&creds, br#"{"claudeAiOauth":{"accessToken":"keep"}}"#).unwrap();
        let secret = Secret::Api {
            base_url: "https://relay.example".into(),
            api_key: "sk-fixture".into(),
            model: "claude-fixture".into(),
        };
        activate(&home, &secret).unwrap();
        let saved: Value =
            serde_json::from_slice(&fs::read(paths::settings_path(&home)).unwrap()).unwrap();
        assert_eq!(saved["env"]["ANTHROPIC_API_KEY"], "sk-fixture");
        assert_eq!(saved["env"]["ANTHROPIC_BASE_URL"], "https://relay.example");
        assert_eq!(saved["env"]["ANTHROPIC_MODEL"], "claude-fixture");
        let doc: Value = serde_json::from_slice(&fs::read(&creds).unwrap()).unwrap();
        assert_eq!(doc["claudeAiOauth"]["accessToken"], "keep");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn malformed_settings_fails_before_writing_credentials() {
        let home = temp_home("bad");
        let creds = paths::credentials_path(&home);
        fs::write(&creds, br#"{"claudeAiOauth":{"accessToken":"old"}}"#).unwrap();
        fs::write(paths::settings_path(&home), br#"{"env":"not-object"}"#).unwrap();
        let secret = Secret::OAuth(json!({"accessToken": "new"}));
        assert!(activate(&home, &secret).is_err());
        let doc: Value = serde_json::from_slice(&fs::read(&creds).unwrap()).unwrap();
        assert_eq!(doc["claudeAiOauth"]["accessToken"], "old");
        let _ = fs::remove_dir_all(&home);
    }
}
