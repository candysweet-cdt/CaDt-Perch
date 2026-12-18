//! 反代模型目录、别名归一、推理强度与服务速度映射。与 codex-tools 的对外行为对齐（未逐一实测）。

pub(crate) const DEFAULT_MODEL: &str = "gpt-5.6-sol";
pub(crate) const MODELS: &[&str] = &[
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
    "gpt-6-astra",
    "gpt-6.1-sol",
    "gpt-6-sol",
    "gpt-6-luna",
];

pub(crate) fn normalize_model(requested: Option<&str>) -> String {
    let raw = requested
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if raw.is_empty() {
        return DEFAULT_MODEL.into();
    }
    if matches!(raw.as_str(), "gpt5.6" | "gpt-5.6" | "gpt-5-6") {
        return "gpt-5.6-sol".into();
    }
    if matches!(
        raw.as_str(),
        "gpt6.1-sol" | "gpt-6.1-sol" | "gpt-6-1-sol" | "gpt-6.1" | "gpt6.1" | "gpt-6-1"
    ) || raw.starts_with("gpt-6.1-sol-")
        || raw.starts_with("gpt6.1-sol-")
    {
        return "gpt-6.1-sol".into();
    }
    if matches!(raw.as_str(), "gpt6-astra" | "gpt-6-astra") || raw.starts_with("gpt-6-astra-") {
        return "gpt-6-astra".into();
    }
    if matches!(raw.as_str(), "gpt6-sol" | "gpt-6-sol") || raw.starts_with("gpt-6-sol-") {
        return "gpt-6-sol".into();
    }
    if matches!(raw.as_str(), "gpt6-luna" | "gpt-6-luna") || raw.starts_with("gpt-6-luna-") {
        return "gpt-6-luna".into();
    }
    if matches!(
        raw.as_str(),
        "gpt5.6-terra" | "gpt-5.6-terra" | "gpt-5-6-terra"
    ) || raw.starts_with("gpt-5.6-terra-")
    {
        return "gpt-5.6-terra".into();
    }
    if matches!(
        raw.as_str(),
        "gpt5.6-luna" | "gpt-5.6-luna" | "gpt-5-6-luna"
    ) || raw.starts_with("gpt-5.6-luna-")
    {
        return "gpt-5.6-luna".into();
    }
    raw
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
        assert_eq!(normalize_model(None), "gpt-5.6-sol");
        assert_eq!(normalize_model(Some("gpt-6.1")), "gpt-6.1-sol");
        assert_eq!(normalize_model(Some("gpt5.6")), "gpt-5.6-sol");
        assert_eq!(normalize_model(Some("custom-model")), "custom-model");
        assert_eq!(
            reasoning_effort(&serde_json::json!({"reasoning":{"effort":"ultra"}})).unwrap(),
            "max"
        );
        assert!(reasoning_effort(&serde_json::json!({"reasoning_effort":"turbo"})).is_err());
        assert_eq!(
            service_tier(&serde_json::json!({"service_tier":"fast"})).unwrap(),
            "priority"
        );
        assert_eq!(service_tier(&serde_json::json!({})).unwrap(), "default");
        assert!(service_tier(&serde_json::json!({"service_tier":"warp"})).is_err());
    }
}
