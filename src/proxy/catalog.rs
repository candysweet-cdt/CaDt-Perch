//! 反代离线模型目录、别名归一、推理强度与服务速度映射。与 codex-tools 的对外行为对齐。

use super::discovery;

/// 请求未指定模型时的默认值（用最便宜的 Luna 档，避免无意中按旗舰模型计费）。
pub(crate) const DEFAULT_MODEL: &str = "gpt-5.6-luna";
/// 内置离线模型目录（对齐 OpenAI Codex 0.177.4）：官方目录首次拉取前或拉取/缓存失败时使用。
/// 不含 `gpt-image-*`：栖木反代尚未实现图片接口，列出来也无法调用。
pub(crate) const MODELS: &[&str] = &[
    "gpt-6.3-astra",
    "gpt-6.2-sol",
    "gpt-6.2-astra",
    "gpt-6-astra",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
    "gpt-5.5",
    "gpt-5.4",
];

/// 使用 Codex Responses Lite 协议的模型（对齐官方模型目录的 `use_responses_lite`）。
const LITE_MODELS: &[&str] = &[
    "gpt-6.3-astra",
    "gpt-6.2-sol",
    "gpt-6.2-astra",
    "gpt-6-astra",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
];

/// 内置知识判断模型是否走 Responses Lite；带日期快照由调用方先归到家族名。
pub(crate) fn bundled_uses_lite(model: &str) -> bool {
    LITE_MODELS.iter().any(|prefix| {
        model == *prefix
            || model
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('-'))
    })
}

/// 官方模型目录里各 Codex 模型支持的推理强度（`ultra` 已在映射时折成 `max`）。
/// 除 `gpt-5.5` 只到 `xhigh` 外，内置新模型均支持 `low..=max`；
/// `gpt-6.3-astra` 另有 `persistent`。官方目录刷新后会以 `supported_reasoning_levels` 覆盖。
const FULL_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const CLASSIC_LEVELS: &[&str] = &["low", "medium", "high", "xhigh"];

/// 内置的每模型支持推理强度；未知模型返回空（不限制）。
pub(crate) fn bundled_levels(model: &str) -> Vec<String> {
    if model == "gpt-5.5"
        || model.starts_with("gpt-5.5-")
        || model == "gpt-5.4"
        || model.starts_with("gpt-5.4-")
    {
        return CLASSIC_LEVELS.iter().map(|v| (*v).to_owned()).collect();
    }
    let mut levels: Vec<String> = FULL_LEVELS.iter().map(|v| (*v).to_owned()).collect();
    if model == "gpt-6.3-astra" || model.starts_with("gpt-6.3-astra-") {
        levels.push("persistent".into());
    }
    levels
}

/// 模型不支持的推理强度就近降级（`none`/`minimal`→`low`，`max`→`xhigh` 等），
/// 而不是原样发给上游换回 HTTP 400；未知模型或读不到强度表时不改。
pub(crate) fn clamp_effort(model: &str, effort: &str) -> String {
    let levels = discovery::supported_efforts(model);
    let Some(levels) = levels.filter(|levels| !levels.is_empty()) else {
        return effort.to_owned();
    };
    let has = |value: &str| levels.iter().any(|level| level == value);
    // Codex 客户端的 Persistent 模式发送 wire 值 `disabled`；只有目录列出 persistent 的模型支持。
    if effort == "disabled" {
        return if has("persistent") {
            "disabled".to_owned()
        } else {
            clamp_fallback(&levels, "max")
        };
    }
    if has(effort) {
        return effort.to_owned();
    }
    let fallback = match effort {
        "none" | "minimal" => "low",
        "max" => "xhigh",
        "xhigh" => "high",
        other => other,
    };
    clamp_fallback(&levels, fallback)
}

fn clamp_fallback(levels: &[String], preferred: &str) -> String {
    let has = |value: &str| levels.iter().any(|level| level == value);
    if has(preferred) {
        return preferred.to_owned();
    }
    // 按由低到高的强度顺序取最近的可用档；`max` 不支持时降到 `xhigh`，`low` 不支持时升到 `medium`。
    let order = ["low", "medium", "high", "xhigh", "max"];
    let target = order.iter().position(|level| *level == preferred);
    if let Some(target) = target {
        for distance in 1..order.len() {
            if let Some(high) = target.checked_add(distance)
                && let Some(level) = order.get(high)
                && has(level)
            {
                return (*level).to_owned();
            }
            if let Some(low) = target.checked_sub(distance)
                && let Some(level) = order.get(low)
                && has(level)
            {
                return (*level).to_owned();
            }
        }
    }
    preferred.to_owned()
}

/// 别名 → 官方模型名；也用于 dated 快照（命中前缀且余下部分以 `-` 开头时只替换前缀）。
/// 具体模型必须排在通用前缀（`gpt-6`、`gpt-5.6`）之前，否则 `gpt-6-sol` 会被 `gpt-6` 截走。
const MODEL_MAPPINGS: &[(&str, &str)] = &[
    ("gpt6.3-astra", "gpt-6.3-astra"),
    ("gpt-6-3-astra", "gpt-6.3-astra"),
    ("gpt6.2-sol", "gpt-6.2-sol"),
    ("gpt-6-2-sol", "gpt-6.2-sol"),
    ("gpt6.2-astra", "gpt-6.2-astra"),
    ("gpt-6-2-astra", "gpt-6.2-astra"),
    ("gpt-6.1-terra", "gpt-6.1-terra"),
    ("gpt6.1-terra", "gpt-6.1-terra"),
    ("gpt-6-1-terra", "gpt-6.1-terra"),
    ("gpt-6.1-sol", "gpt-6.1-sol"),
    ("gpt6.1-sol", "gpt-6.1-sol"),
    ("gpt-6-1-sol", "gpt-6.1-sol"),
    ("gpt-6.1", "gpt-6.1-sol"),
    ("gpt6.1", "gpt-6.1-sol"),
    ("gpt-6-1", "gpt-6.1-sol"),
    ("gpt-6-astra", "gpt-6-astra"),
    ("gpt6-astra", "gpt-6-astra"),
    ("gpt-6-sol", "gpt-6-sol"),
    ("gpt6-sol", "gpt-6-sol"),
    ("gpt-6-luna", "gpt-6-luna"),
    ("gpt6-luna", "gpt-6-luna"),
    ("gpt6", "gpt-6-astra"),
    ("gpt-6", "gpt-6-astra"),
    ("gpt-5.6-sol", "gpt-5.6-sol"),
    ("gpt5.6-sol", "gpt-5.6-sol"),
    ("gpt-5-6-sol", "gpt-5.6-sol"),
    ("gpt-5.6-terra", "gpt-5.6-terra"),
    ("gpt5.6-terra", "gpt-5.6-terra"),
    ("gpt-5-6-terra", "gpt-5.6-terra"),
    ("gpt-5.6-luna", "gpt-5.6-luna"),
    ("gpt5.6-luna", "gpt-5.6-luna"),
    ("gpt-5-6-luna", "gpt-5.6-luna"),
    ("gpt-5.6", "gpt-5.6-sol"),
    ("gpt5.6", "gpt-5.6-sol"),
    ("gpt-5-6", "gpt-5.6-sol"),
    ("gpt5.5", "gpt-5.5"),
    ("gpt-5-5", "gpt-5.5"),
    ("gpt5.4", "gpt-5.4"),
    ("gpt-5-4", "gpt-5.4"),
];

pub(crate) fn normalize_model(requested: Option<&str>) -> String {
    let raw = requested
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if raw.is_empty() {
        return DEFAULT_MODEL.into();
    }
    remap_model_name(&raw).unwrap_or(raw)
}

fn remap_model_name(model: &str) -> Option<String> {
    for (from, to) in MODEL_MAPPINGS {
        if model == *from {
            return Some((*to).to_owned());
        }
        if let Some(rest) = model.strip_prefix(from)
            && rest.starts_with('-')
        {
            return Some(format!("{to}{rest}"));
        }
    }
    None
}

pub(crate) fn reasoning_effort(body: &serde_json::Value) -> Result<String, String> {
    let candidate = body
        .get("reasoning_effort")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            body.pointer("/reasoning/effort")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            body.pointer("/output_config/effort")
                .and_then(serde_json::Value::as_str)
        });
    let Some(value) = candidate else {
        return Ok("xhigh".into());
    };
    let lower = value.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ultra" => "max",
        // Codex 客户端的 Persistent 模式在 wire 上使用 `disabled`。
        "persistent" | "disabled" => "disabled",
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => lower.as_str(),
        _ => {
            return Err(
                "不支持的推理强度，可用值：none/minimal/low/medium/high/xhigh/max。".into(),
            );
        }
    };
    Ok(mapped.to_owned())
}

pub(crate) fn service_tier(body: &serde_json::Value) -> Result<String, String> {
    let Some(value) = body.get("service_tier").and_then(serde_json::Value::as_str) else {
        return Ok("default".into());
    };
    let mapped = match value.trim().to_ascii_lowercase().as_str() {
        "default" | "standard" => "default",
        "fast" | "priority" => "priority",
        "flex" => "flex",
        "auto" => "auto",
        _ => {
            return Err(
                "不支持的 service_tier，可用值：auto/default/standard/fast/priority/flex。".into(),
            );
        }
    };
    Ok(mapped.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_aliases_and_validates_options() {
        assert_eq!(normalize_model(None), "gpt-5.6-luna");
        assert_eq!(normalize_model(Some("gpt-6.1")), "gpt-6.1-sol");
        assert_eq!(normalize_model(Some("gpt5.6")), "gpt-5.6-sol");
        assert_eq!(normalize_model(Some("custom-model")), "custom-model");
        assert_eq!(normalize_model(Some("gpt6.3-astra")), "gpt-6.3-astra");
        assert_eq!(normalize_model(Some("gpt-6-3-astra")), "gpt-6.3-astra");
        assert_eq!(normalize_model(Some("gpt6.2-sol")), "gpt-6.2-sol");
        assert_eq!(normalize_model(Some("gpt-6-2-astra")), "gpt-6.2-astra");
        assert_eq!(normalize_model(Some("gpt6")), "gpt-6-astra");
        assert_eq!(normalize_model(Some("gpt-6-sol")), "gpt-6-sol");
        assert_eq!(normalize_model(Some("gpt-5.6-terra")), "gpt-5.6-terra");
        assert_eq!(
            normalize_model(Some("gpt-6-3-astra-2026-12-13")),
            "gpt-6.3-astra-2026-12-13"
        );
        // 已是官方名的 dated 快照保持原样，不能因通用前缀被改写成别的模型。
        assert_eq!(
            normalize_model(Some("gpt-6.3-astra-2026-12-13")),
            "gpt-6.3-astra-2026-12-13"
        );
        assert_eq!(
            normalize_model(Some("gpt-6-sol-2026-08-01")),
            "gpt-6-sol-2026-08-01"
        );
        for model in [
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
        ] {
            assert!(MODELS.contains(&model), "{model} 应在内置目录中");
        }
        assert!(
            !MODELS.iter().any(|model| model.starts_with("gpt-image")),
            "未实现图片接口前不列出图片模型"
        );
        assert!(bundled_uses_lite("gpt-6.3-astra"));
        assert!(bundled_uses_lite("gpt-6.3-astra-2026-12-13"));
        assert!(bundled_uses_lite("gpt-5.6-sol"));
        assert!(!bundled_uses_lite("gpt-5.5"));
        assert!(!bundled_uses_lite("custom-model"));
        assert_eq!(
            reasoning_effort(&serde_json::json!({"reasoning":{"effort":"ultra"}})).unwrap(),
            "max"
        );
        assert_eq!(
            reasoning_effort(&serde_json::json!({"reasoning":{"effort":"persistent"}})).unwrap(),
            "disabled"
        );
        assert!(bundled_levels("gpt-6.3-astra").contains(&"persistent".to_owned()));
        assert!(!bundled_levels("gpt-5.5").contains(&"max".to_owned()));
        assert_eq!(clamp_effort("gpt-6.3-astra", "disabled"), "disabled");
        assert_eq!(clamp_effort("gpt-5.5", "disabled"), "xhigh");
        assert_eq!(clamp_effort("gpt-5.5", "max"), "xhigh");
        assert_eq!(clamp_effort("gpt-6.3-astra", "minimal"), "low");
        assert!(reasoning_effort(&serde_json::json!({"reasoning_effort":"turbo"})).is_err());
        assert_eq!(
            service_tier(&serde_json::json!({"service_tier":"fast"})).unwrap(),
            "priority"
        );
        assert_eq!(service_tier(&serde_json::json!({})).unwrap(), "default");
        assert!(service_tier(&serde_json::json!({"service_tier":"warp"})).is_err());
    }
}
