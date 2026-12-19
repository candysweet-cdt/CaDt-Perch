//! 检查新版本：只查询 Gitee Releases 的最新版本号，不下载、不替换程序。
//! 只在用户点击「检查更新」时由后台线程调用；失败返回可读错误，由界面降级为提示。

use super::http;
use serde_json::Value;
use std::time::Duration;

/// 当前程序版本（编译期来自 Cargo.toml）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 发布页固定地址：检查结果只给出入口，不在程序内下载或替换 exe。
pub const RELEASES_URL: &str = "https://gitee.com/candysweet-cdt/CaDt-Perch/releases";
/// Gitee 公共仓库的最新发行版接口；匿名只读，不携带本机任何数据。
const LATEST_URL: &str = "https://gitee.com/api/v5/repos/candysweet-cdt/CaDt-Perch/releases/latest";
const TIMEOUT: Duration = Duration::from_secs(10);

/// 一次检查的结果：当前版本与最新发行版的版本号都已规范化（无前导 v）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate { current: String, latest: String },
    Available { current: String, latest: String },
}

/// 检查失败的原因；给用户看的短句由 [`CheckError::message`] 给出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckError {
    /// 连接、超时或读取响应失败。
    Network,
    /// 被 Gitee 限流（匿名接口常见）。
    RateLimited,
    /// 仓库还没有发行版。
    NoRelease,
    /// 接口返回其他非 200。
    Failed,
    /// 响应里没有可识别的版本号。
    Invalid,
}

impl CheckError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Network => "无法连接 Gitee，请检查网络后重试。",
            Self::RateLimited => "Gitee 限制了本次检查请求，请稍后再试。",
            Self::NoRelease => "Gitee 上还没有可供检查的发行版。",
            Self::Failed => "Gitee 暂时没有返回可用的发行版信息，请稍后再试。",
            Self::Invalid => "没有读到有效的版本号，请稍后再试。",
        }
    }
}

/// 查询最新发行版并与当前版本比较。阻塞调用，只可在后台线程使用。
pub fn check() -> Result<Outcome, CheckError> {
    let headers = [("Accept", "application/json"), ("User-Agent", "CaDt-Perch")];
    let response = http::request("GET", LATEST_URL, &headers, None, TIMEOUT)
        .map_err(|_| CheckError::Network)?;
    classify_status(response.status)?;
    let latest = parse_latest_tag(&response.body).ok_or(CheckError::Invalid)?;
    compare(CURRENT_VERSION, &latest)
}

/// 只把 200 当作成功；403/429 多为匿名限流，404 表示还没有发行版，其余归为失败。
fn classify_status(status: u16) -> Result<(), CheckError> {
    match status {
        200 => Ok(()),
        403 | 429 => Err(CheckError::RateLimited),
        404 => Err(CheckError::NoRelease),
        _ => Err(CheckError::Failed),
    }
}

/// 从 Gitee `releases/latest` 的 JSON 中取 `tag_name`，去掉前导 v 并校验是版本号。
pub fn parse_latest_tag(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let tag = value.get("tag_name")?.as_str()?;
    let normalized = strip_prefix_version(tag)?;
    parse_version(normalized)?;
    Some(normalized.to_owned())
}

/// 解析 `v?N(.N){0,3}`：最多四段数字，缺段补 0；`-`/`+` 之后的后缀忽略。
/// 任一段为空或不是纯数字时返回 None（不做“看起来差不多”的放行）。
pub fn parse_version(text: &str) -> Option<[u64; 4]> {
    let core = text.trim().split(['-', '+']).next()?.trim();
    let core = strip_prefix_version(core)?;
    let mut parts = [0u64; 4];
    let mut count = 0usize;
    for segment in core.split('.') {
        if count == parts.len()
            || segment.is_empty()
            || !segment.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        parts[count] = segment.parse().ok()?;
        count += 1;
    }
    (count > 0).then_some(parts)
}

/// 去掉一个前导 `v`/`V` 并裁剪两端空白；去掉后为空时返回 None。
fn strip_prefix_version(text: &str) -> Option<&str> {
    let text = text.trim();
    let text = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text);
    (!text.is_empty()).then_some(text)
}

/// `latest` 是否比 `current` 新；任一版本号无法解析时为 None。
pub fn is_newer(latest: &str, current: &str) -> Option<bool> {
    let latest = parse_version(latest)?;
    let current = parse_version(current)?;
    Some(latest > current)
}

fn compare(current: &str, latest: &str) -> Result<Outcome, CheckError> {
    let newer = is_newer(latest, current).ok_or(CheckError::Invalid)?;
    let current = strip_prefix_version(current)
        .ok_or(CheckError::Invalid)?
        .to_owned();
    let latest = strip_prefix_version(latest)
        .ok_or(CheckError::Invalid)?
        .to_owned();
    Ok(if newer {
        Outcome::Available { current, latest }
    } else {
        Outcome::UpToDate { current, latest }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions_strictly_with_optional_v_and_suffix() {
        assert_eq!(parse_version("0.1.0"), Some([0, 1, 0, 0]));
        assert_eq!(parse_version("v0.2.0"), Some([0, 2, 0, 0]));
        assert_eq!(parse_version(" V1.2 "), Some([1, 2, 0, 0]));
        assert_eq!(parse_version("1"), Some([1, 0, 0, 0]));
        assert_eq!(parse_version("1.2.3.4"), Some([1, 2, 3, 4]));
        assert_eq!(parse_version("0.2.0-rc1"), Some([0, 2, 0, 0]));
        assert_eq!(parse_version("0.2.0+build7"), Some([0, 2, 0, 0]));
        assert_eq!(parse_version("01.2"), Some([1, 2, 0, 0]));
        for bad in ["", "v", "x", "1..2", "1.2.3.4.5", "1.2.3beta", "-1", "1.-2"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn compares_newer_versions_and_equal_or_older_are_not_newer() {
        assert_eq!(is_newer("0.2.0", "0.1.0"), Some(true));
        assert_eq!(is_newer("v0.1.1", "0.1.0"), Some(true));
        assert_eq!(is_newer("0.1.0", "0.1.0"), Some(false));
        assert_eq!(is_newer("v0.1.0", "0.1.0"), Some(false));
        assert_eq!(is_newer("0.0.9", "0.1.0"), Some(false));
        assert_eq!(is_newer("1.0", "1.0.0"), Some(false));
        assert_eq!(is_newer("1.0.0.0", "1"), Some(false));
        assert_eq!(is_newer("bad", "0.1.0"), None);
        assert_eq!(is_newer("0.2.0", "bad"), None);
    }

    #[test]
    fn extracts_tag_name_from_release_json_only_when_valid() {
        let body = br#"{"tag_name":"v0.2.0","name":"0.2.0","html_url":"https://example.com"}"#;
        assert_eq!(parse_latest_tag(body).as_deref(), Some("0.2.0"));
        assert_eq!(
            parse_latest_tag(br#"{"tag_name":"0.3.1"}"#).as_deref(),
            Some("0.3.1")
        );
        assert_eq!(parse_latest_tag(br#"{"name":"no tag"}"#), None);
        assert_eq!(parse_latest_tag(br#"{"tag_name":"nightly"}"#), None);
        assert_eq!(parse_latest_tag(br#"{"tag_name":123}"#), None);
        assert_eq!(parse_latest_tag(b"not json"), None);
        assert_eq!(parse_latest_tag(b"[]"), None);
    }

    #[test]
    fn compare_reports_available_and_up_to_date() {
        assert_eq!(
            compare("0.1.0", "0.2.0"),
            Ok(Outcome::Available {
                current: "0.1.0".to_owned(),
                latest: "0.2.0".to_owned(),
            })
        );
        assert_eq!(
            compare("0.1.0", "v0.1.0"),
            Ok(Outcome::UpToDate {
                current: "0.1.0".to_owned(),
                latest: "0.1.0".to_owned(),
            })
        );
        assert_eq!(compare("bad", "0.2.0"), Err(CheckError::Invalid));
    }

    #[test]
    fn classifies_http_status_without_leaking_details() {
        assert_eq!(classify_status(200), Ok(()));
        assert_eq!(classify_status(403), Err(CheckError::RateLimited));
        assert_eq!(classify_status(429), Err(CheckError::RateLimited));
        assert_eq!(classify_status(404), Err(CheckError::NoRelease));
        assert_eq!(classify_status(500), Err(CheckError::Failed));
        assert_eq!(classify_status(301), Err(CheckError::Failed));
    }

    #[test]
    fn release_url_is_https_and_fixed() {
        assert!(RELEASES_URL.starts_with("https://gitee.com/candysweet-cdt/CaDt-Perch/"));
        assert!(!RELEASES_URL.contains('@') && !RELEASES_URL.contains(' '));
    }
}
