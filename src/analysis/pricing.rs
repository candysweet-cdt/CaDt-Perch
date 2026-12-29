//! 内置 Token 用量估算单价（仅估算，不是账单）。
//! 参考公开 API 标准短上下文价目与 codex-tools 的估算口径（2026-12-18），模型名未知时返回 None。

#[derive(Clone, Copy, Debug)]
pub(crate) struct Rate {
    pub input: f64,
    pub cached: f64,
    pub output: f64,
}

const TERRA_LUNA_EFFECTIVE_AT: u64 = 1_785_369_600; // 2026-07-30 UTC
const SOL_EFFECTIVE_AT: u64 = 1_787_270_400; // 2026-08-21 UTC

fn starts(normalized: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|prefix| normalized == *prefix || normalized.starts_with(&format!("{prefix}-")))
}

pub(crate) fn rate_for(model: &str, timestamp: u64) -> Option<Rate> {
    let normalized = model.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let rate = |input, cached, output| {
        Some(Rate {
            input,
            cached,
            output,
        })
    };
    if starts(
        &normalized,
        &["gpt-6.1-terra", "gpt6.1-terra", "gpt-6-1-terra"],
    ) {
        return rate(1.0, 0.05, 5.0);
    }
    if starts(
        &normalized,
        &[
            "gpt-6.1-sol",
            "gpt6.1-sol",
            "gpt-6-1-sol",
            "gpt-6.1",
            "gpt6.1",
            "gpt-6-1",
        ],
    ) {
        return rate(2.0, 0.1, 10.0);
    }
    if matches!(
        normalized.as_str(),
        "gpt-6" | "gpt6" | "gpt-6-astra" | "gpt6-astra"
    ) || starts(&normalized, &["gpt-6-astra", "gpt6-astra"])
    {
        return rate(10.0, 1.0, 50.0);
    }
    if starts(
        &normalized,
        &[
            "gpt-5.6-sol",
            "gpt5.6-sol",
            "gpt-5-6-sol",
            "gpt-5.6",
            "gpt5.6",
            "gpt-5-6",
        ],
    ) && !normalized.contains("terra")
        && !normalized.contains("luna")
    {
        return if timestamp >= SOL_EFFECTIVE_AT {
            rate(5.0, 0.5, 30.0)
        } else {
            rate(10.0, 1.0, 60.0)
        };
    }
    if starts(
        &normalized,
        &["gpt-5.6-terra", "gpt5.6-terra", "gpt-5-6-terra"],
    ) {
        return if timestamp >= TERRA_LUNA_EFFECTIVE_AT {
            rate(2.0, 0.2, 12.0)
        } else {
            rate(2.5, 0.25, 15.0)
        };
    }
    if starts(
        &normalized,
        &["gpt-5.6-luna", "gpt5.6-luna", "gpt-5-6-luna"],
    ) {
        return if timestamp >= TERRA_LUNA_EFFECTIVE_AT {
            rate(0.2, 0.02, 1.2)
        } else {
            rate(1.0, 0.1, 6.0)
        };
    }
    if normalized.starts_with("gpt-5.5-pro") {
        return rate(15.0, 15.0, 90.0);
    }
    if normalized.starts_with("gpt-5.5") {
        return rate(2.5, 0.25, 15.0);
    }
    if normalized.starts_with("gpt-5.4-pro") {
        return rate(15.0, 15.0, 90.0);
    }
    if normalized.starts_with("gpt-5.4-mini") {
        return rate(0.375, 0.0375, 2.25);
    }
    if normalized.starts_with("gpt-5.4-nano") {
        return rate(0.1, 0.01, 0.625);
    }
    if normalized.starts_with("gpt-5.4") {
        return rate(1.25, 0.13, 7.5);
    }
    if normalized.contains("codex-mini") || normalized.starts_with("gpt-5-mini") {
        return rate(0.25, 0.025, 2.0);
    }
    if normalized.starts_with("gpt-5-nano") {
        return rate(0.05, 0.005, 0.4);
    }
    if normalized.starts_with("o4-mini") {
        return rate(1.1, 0.275, 4.4);
    }
    if normalized.starts_with("o3") {
        return rate(2.0, 0.5, 8.0);
    }
    // Claude 公开 API 价格的保守估算；模型名带版本后缀时按前缀匹配。
    if normalized.starts_with("claude-opus") {
        return rate(15.0, 1.5, 75.0);
    }
    if normalized.starts_with("claude-sonnet") {
        return rate(3.0, 0.3, 15.0);
    }
    if normalized.starts_with("claude-haiku") {
        return rate(0.8, 0.1, 4.0);
    }
    None
}

/// 单价按每百万 Token 的微美元保存，避免无效浮点值写入设置。
pub(crate) type Prices = std::collections::BTreeMap<String, [u64; 3]>;

impl Rate {
    pub fn from_price(price: &[u64; 3]) -> Self {
        let [input, cached, output] = price.map(|n| n as f64 / 1_000_000.0);
        Self {
            input,
            cached,
            output,
        }
    }
    pub fn estimate(self, uncached: u64, cached: u64, output: u64) -> f64 {
        let micro = uncached as f64 * self.input
            + cached as f64 * self.cached
            + output as f64 * self.output;
        micro.round() / 1_000_000.0
    }
}

#[cfg(test)]
fn estimate(model: &str, timestamp: u64, uncached: u64, cached: u64, output: u64) -> Option<f64> {
    Some(rate_for(model, timestamp)?.estimate(uncached, cached, output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_models_estimate_and_unknown_is_none() {
        let cost = estimate("claude-sonnet-4-5", 0, 1_000_000, 0, 1_000_000).unwrap();
        assert!((cost - 18.0).abs() < 1e-6);
        let sol = estimate("gpt-6.1-sol", 0, 1_000_000, 1_000_000, 1_000_000).unwrap();
        assert!((sol - 12.1).abs() < 1e-6);
        assert!(estimate("unknown-model", 0, 1, 1, 1).is_none());
    }
}
