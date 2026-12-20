//! 官方 Codex 模型目录同步：启动时读取本地缓存，后台线程每小时从 OpenAI 仓库拉取一次。
//! 拉取、解析或写缓存失败都保留已有目录，不影响反代转发。请求不带任何账号凭据。

use super::{
    catalog,
    upstream::{self, SendError},
};
use crate::core::secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// OpenAI Codex 的公开模型目录（Apache-2.0 许可），只取模型名与 Lite 标志，不落盘完整元数据。
const SOURCE: &str =
    "https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/models.json";
const CACHE_FILE: &str = "upstream-codex-models.json";
const REFRESH_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
struct ModelEntry {
    name: String,
    lite: bool,
    /// 官方目录的 `supported_reasoning_levels[].effort`；空表示未知、不限制。
    levels: Vec<String>,
}

#[derive(Clone, Debug)]
struct CatalogState {
    models: Vec<ModelEntry>,
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    models: Vec<CacheModel>,
}

#[derive(Serialize, Deserialize)]
struct CacheModel {
    slug: String,
    #[serde(default)]
    lite: bool,
    #[serde(default)]
    levels: Vec<String>,
}

fn bundled_models() -> Vec<ModelEntry> {
    catalog::MODELS
        .iter()
        .map(|name| ModelEntry {
            name: (*name).to_owned(),
            lite: catalog::bundled_uses_lite(name),
            levels: catalog::bundled_levels(name),
        })
        .collect()
}

fn bundled_state() -> CatalogState {
    CatalogState {
        models: bundled_models(),
    }
}

fn active() -> &'static RwLock<CatalogState> {
    static CATALOG: OnceLock<RwLock<CatalogState>> = OnceLock::new();
    CATALOG.get_or_init(|| RwLock::new(bundled_state()))
}

/// 当前对外可见的模型名：官方目录（或上次成功缓存）在前，内置离线目录补齐。
pub(crate) fn names() -> Vec<String> {
    let collect = |guard: &CatalogState| {
        guard
            .models
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>()
    };
    match active().read() {
        Ok(guard) => collect(&guard),
        Err(poisoned) => collect(&poisoned.into_inner()),
    }
}

/// 该模型是否走 Codex Responses Lite 协议；带日期快照按家族名判断。
pub(crate) fn is_lite_model(model: &str) -> bool {
    let family = snapshot_family(model);
    let lookup = |guard: &CatalogState| {
        guard
            .models
            .iter()
            .find(|entry| entry.name == family)
            .map(|entry| entry.lite)
    };
    let found = match active().read() {
        Ok(guard) => lookup(&guard),
        Err(poisoned) => lookup(&poisoned.into_inner()),
    };
    found.unwrap_or_else(|| catalog::bundled_uses_lite(family))
}

/// 该模型支持的推理强度列表（含 `ultra`/`persistent` 等原始级别名）；未知模型返回 None。
/// 带日期快照按家族名查找；缓存缺级别时回退内置知识。
pub(crate) fn supported_efforts(model: &str) -> Option<Vec<String>> {
    let family = snapshot_family(model);
    let lookup = |guard: &CatalogState| {
        guard
            .models
            .iter()
            .find(|entry| entry.name == family)
            .map(|entry| {
                if entry.levels.is_empty() {
                    catalog::bundled_levels(family)
                } else {
                    entry.levels.clone()
                }
            })
    };
    let found = match active().read() {
        Ok(guard) => lookup(&guard),
        Err(poisoned) => lookup(&poisoned.into_inner()),
    };
    found.filter(|levels| !levels.is_empty())
}

fn snapshot_family(model: &str) -> &str {
    model
        .get(model.len().saturating_sub(11)..)
        .filter(|suffix| is_dated_suffix(suffix))
        .map_or(model, |suffix| &model[..model.len() - suffix.len()])
}

fn is_dated_suffix(suffix: &str) -> bool {
    let bytes = suffix.as_bytes();
    bytes.len() == 11
        && bytes[0] == b'-'
        && bytes[5] == b'-'
        && bytes[8] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 0 | 5 | 8) || byte.is_ascii_digit())
}

fn publish(models: Vec<ModelEntry>) {
    let state = CatalogState { models };
    match active().write() {
        Ok(mut guard) => *guard = state,
        Err(poisoned) => *poisoned.into_inner() = state,
    }
}

fn cache_path(home: &Path) -> PathBuf {
    home.join(".cadt-perch").join("proxy").join(CACHE_FILE)
}

fn merge_bundled(mut models: Vec<ModelEntry>) -> Vec<ModelEntry> {
    for bundled in bundled_models() {
        match models.iter_mut().find(|entry| entry.name == bundled.name) {
            Some(existing) if existing.levels.is_empty() => existing.levels = bundled.levels,
            Some(_) => {}
            None => models.push(bundled),
        }
    }
    models
}

fn levels_from_entry(entry: &Value) -> Vec<String> {
    let mut levels: Vec<String> = Vec::new();
    for item in entry
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let raw = item
            .get("effort")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(level) = raw
            && !levels
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(level))
        {
            levels.push(level.to_ascii_lowercase());
        }
    }
    levels
}

/// 从官方模型目录 JSON 提取 `visibility=list` 且 `supported_in_api=true` 的文本模型及其
/// Responses Lite 标志，排除尚未支持的图片模型，再追加内置离线目录补齐。
fn parse_upstream(bytes: &[u8]) -> Result<Vec<ModelEntry>, ()> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ())?;
    let entries = value.get("models").and_then(Value::as_array).ok_or(())?;
    let mut models: Vec<ModelEntry> = Vec::new();
    for entry in entries {
        if entry.get("visibility").and_then(Value::as_str) != Some("list")
            || entry.get("supported_in_api").and_then(Value::as_bool) != Some(true)
        {
            continue;
        }
        let Some(slug) = entry.get("slug").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if slug.is_empty()
            || slug.to_ascii_lowercase().starts_with("gpt-image")
            || models.iter().any(|item| item.name == slug)
        {
            continue;
        }
        let lite = entry
            .get("use_responses_lite")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| catalog::bundled_uses_lite(slug));
        models.push(ModelEntry {
            name: slug.to_owned(),
            lite,
            levels: levels_from_entry(entry),
        });
    }
    if models.is_empty() {
        return Err(());
    }
    Ok(merge_bundled(models))
}

fn parse_cache(bytes: &[u8]) -> Result<Vec<ModelEntry>, ()> {
    if let Ok(file) = serde_json::from_slice::<CacheFile>(bytes) {
        if file.models.is_empty() {
            return Err(());
        }
        let mut models: Vec<ModelEntry> = Vec::new();
        for item in file.models {
            if item.slug.is_empty() || item.slug.trim() != item.slug {
                return Err(());
            }
            if models.iter().any(|entry| entry.name == item.slug) {
                continue;
            }
            let family_levels = catalog::bundled_levels(&item.slug);
            models.push(ModelEntry {
                name: item.slug,
                lite: item.lite,
                levels: if item.levels.is_empty() {
                    family_levels
                } else {
                    item.levels
                },
            });
        }
        return Ok(merge_bundled(models));
    }
    // 兼容早期缓存格式：纯模型名数组，按内置目录推断 Lite 标志。
    let legacy: Vec<String> = serde_json::from_slice(bytes).map_err(|_| ())?;
    if legacy.is_empty()
        || legacy
            .iter()
            .any(|name| name.is_empty() || name.trim() != name.as_str())
    {
        return Err(());
    }
    let mut models: Vec<ModelEntry> = Vec::new();
    for name in legacy {
        if models.iter().any(|entry| entry.name == name) {
            continue;
        }
        let lite = catalog::bundled_uses_lite(&name);
        let levels = catalog::bundled_levels(&name);
        models.push(ModelEntry { name, lite, levels });
    }
    Ok(merge_bundled(models))
}

/// 读取上次成功同步的缓存；缺失或损坏时保留内置离线目录。
pub(crate) fn load_cache(home: &Path) {
    if let Ok(bytes) = std::fs::read(cache_path(home))
        && let Ok(models) = parse_cache(&bytes)
    {
        publish(models);
    }
}

/// 启动后台刷新线程：立即尝试一次，之后每小时一次；`stop` 置位后一秒内退出。
pub(crate) fn start_refresh(home: PathBuf, stop: Arc<AtomicBool>) {
    load_cache(&home);
    let spawned = thread::Builder::new()
        .name("perch-proxy-models".into())
        .spawn(move || {
            let mut next = Instant::now();
            while !stop.load(Ordering::Acquire) {
                let now = Instant::now();
                if now >= next {
                    next = now + REFRESH_EVERY;
                    if let Ok(models) = fetch_and_cache(&home) {
                        publish(models);
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    if spawned.is_err() {
        // 刷新线程起不来只影响目录自动更新，仍可用缓存或内置目录继续转发。
    }
}

fn fetch_and_cache(home: &Path) -> Result<Vec<ModelEntry>, ()> {
    let body = fetch_catalog().map_err(|_| ())?;
    let models = parse_upstream(&body)?;
    // 只缓存提取后的模型名与 Lite 标志，避免把整份元数据写进用户目录。
    let file = CacheFile {
        models: models
            .iter()
            .map(|entry| CacheModel {
                slug: entry.name.clone(),
                lite: entry.lite,
                levels: entry.levels.clone(),
            })
            .collect(),
    };
    let cache = serde_json::to_vec(&file).map_err(|_| ())?;
    let _ = secret::write_atomic(&cache_path(home), &cache);
    Ok(models)
}

fn fetch_catalog() -> Result<Vec<u8>, SendError> {
    let mut response = upstream::start(
        "GET",
        SOURCE,
        &[("Accept".to_owned(), "application/json".to_owned())],
        &[],
        10_000,
        30_000,
    )?;
    if response.status != 200 {
        return Err(SendError::Transport);
    }
    Ok(response.drain(MAX_CATALOG_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names_of(models: &[ModelEntry]) -> Vec<&str> {
        models.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn upstream_additions_keep_order_and_exclude_hidden_or_image_models() {
        let upstream = json!({"models": [
            {"slug": "future-model", "visibility": "list", "supported_in_api": true, "use_responses_lite": true},
            {"slug": "classic-model", "visibility": "list", "supported_in_api": true, "use_responses_lite": false},
            {"slug": "private-model", "visibility": "hide", "supported_in_api": true},
            {"slug": "no-api", "visibility": "list", "supported_in_api": false},
            {"slug": "gpt-image-2.5", "visibility": "list", "supported_in_api": true},
            {"slug": "future-model", "visibility": "list", "supported_in_api": true},
            {"slug": "gpt-6.3-astra", "visibility": "list", "supported_in_api": true}
        ]});
        let models = parse_upstream(&serde_json::to_vec(&upstream).unwrap()).unwrap();
        let names = names_of(&models);
        assert_eq!(names[0], "future-model");
        assert_eq!(names[1], "classic-model");
        assert_eq!(names[2], "gpt-6.3-astra");
        assert_eq!(
            names.iter().filter(|name| **name == "future-model").count(),
            1
        );
        assert!(!names.contains(&"private-model"));
        assert!(!names.contains(&"no-api"));
        assert!(!names.iter().any(|name| name.starts_with("gpt-image")));
        // 内置目录补齐没有出现在上游目录里的模型。
        assert!(names.contains(&"gpt-5.5"));
        assert!(models[0].lite);
        assert!(!models[1].lite);
        // 上游条目没带 use_responses_lite 时按内置知识推断。
        let fallback = json!({"models": [
            {"slug": "gpt-6.3-astra", "visibility": "list", "supported_in_api": true},
            {"slug": "gpt-5.5", "visibility": "list", "supported_in_api": true}
        ]});
        let models = parse_upstream(&serde_json::to_vec(&fallback).unwrap()).unwrap();
        assert!(models[0].lite);
        assert!(!models[1].lite);
    }

    #[test]
    fn rejects_unusable_upstream_or_cache_payloads() {
        assert!(parse_upstream(b"{}").is_err());
        assert!(parse_upstream(b"not json").is_err());
        assert!(
            parse_upstream(
                br#"{"models":[{"slug":"hidden","visibility":"hide","supported_in_api":true}]}"#
            )
            .is_err()
        );
        assert!(parse_cache(b"[]").is_err());
        assert!(parse_cache(b"not json").is_err());
        assert!(parse_cache(br#"[" "]"#).is_err());
        let models = parse_cache(br#"["gpt-6.3-astra"]"#).unwrap();
        assert_eq!(models[0].name, "gpt-6.3-astra");
        assert!(models[0].lite);
        assert!(models.iter().any(|entry| entry.name == "gpt-5.6-sol"));
        let current = parse_cache(
            br#"{"models":[{"slug":"gpt-6.3-astra","lite":false},{"slug":"future","lite":true}]}"#,
        )
        .unwrap();
        assert_eq!(current[0].name, "gpt-6.3-astra");
        assert!(!current[0].lite);
        assert!(current[1].lite);
        assert!(current.iter().any(|entry| entry.name == "gpt-5.5"));
    }
}
