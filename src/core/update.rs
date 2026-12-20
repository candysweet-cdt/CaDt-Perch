//! 检查新版本：只查询 Gitee Releases 的最新版本号，不下载、不替换程序。
//! 匿名 Gitee API 常被按 IP 限流（403），因此走网页入口 `releases/latest` 的 302 重定向，
//! 从 `Location` 头的 `/releases/tag/<tag>` 读出最新发行标签；不跟随重定向、不访问该地址。
//! 只在用户点击「检查更新」时由后台线程调用；失败返回可读错误，由界面降级为提示。

use super::http;
use std::time::Duration;

/// 当前程序版本（编译期来自 Cargo.toml）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 发布页固定地址：检查结果只给出入口，不在程序内下载或替换 exe。
pub const RELEASES_URL: &str = "https://gitee.com/candysweet-cdt/CaDt-Perch/releases";
/// Gitee 的「最新发行版」网页入口：有发行版时 302 到 `/releases/tag/<tag>`，没有时 404。
const LATEST_URL: &str = "https://gitee.com/candysweet-cdt/CaDt-Perch/releases/latest";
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
    /// 被 Gitee 限流（403/429）。
    RateLimited,
    /// 仓库还没有发行版。
    NoRelease,
    /// 返回了意外的状态码。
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
    let headers = [("Accept", "text/html")];
    let response = http::request_without_redirect("GET", LATEST_URL, &headers, None, TIMEOUT)
        .map_err(|_| CheckError::Network)?;
    resolve(response.status, response.location.as_deref())
}

/// 把 `/releases/latest` 的响应解释为检查结果；拆成纯函数便于测试。
fn resolve(status: u16, location: Option<&str>) -> Result<Outcome, CheckError> {
    classify_status(status)?;
    let latest = location
        .and_then(parse_latest_location)
        .ok_or(CheckError::Invalid)?;
    compare(CURRENT_VERSION, &latest)
}

/// 把重定向状态与限流、无发行版等失败原因分开。
fn classify_status(status: u16) -> Result<(), CheckError> {
    match status {
        301 | 302 | 303 | 307 | 308 => Ok(()),
        403 | 429 => Err(CheckError::RateLimited),
        404 => Err(CheckError::NoRelease),
        _ => Err(CheckError::Failed),
    }
}

/// 从 `Location`（如 `https://gitee.com/.../releases/tag/v0.2.0`）里取出标签并规范化。
/// 只认 `/releases/tag/<tag>` 路径段，不把地址用于任何网络访问或打开操作。
pub fn parse_latest_location(location: &str) -> Option<String> {
    let (_, rest) = location.split_once("/releases/tag/")?;
    let segment = rest.split(['/', '?', '#']).next()?;
    let decoded = http::percent_decode(segment);
    let normalized = strip_prefix_version(&decoded)?;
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
    fn extracts_tag_from_redirect_location_only_when_valid() {
        assert_eq!(
            parse_latest_location(
                "https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/v0.2.0"
            )
            .as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            parse_latest_location("/candysweet-cdt/CaDt-Perch/releases/tag/0.3.1").as_deref(),
            Some("0.3.1")
        );
        assert_eq!(
            parse_latest_location("https://gitee.com/a/b/releases/tag/V1.2.3?x=1#y").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            parse_latest_location("https://gitee.com/a/b/releases/tag/v0.2.0%2Drc1").as_deref(),
            Some("0.2.0-rc1"),
            "百分号编码的标签解码后保留后缀，由版本比较忽略后缀"
        );
        for bad in [
            "https://gitee.com/candysweet-cdt/CaDt-Perch/releases",
            "https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/",
            "https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/nightly",
            "https://gitee.com/a/b/releases/tag/",
            "",
        ] {
            assert_eq!(parse_latest_location(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn classifies_status_and_resolves_redirect() {
        assert_eq!(classify_status(301), Ok(()));
        assert_eq!(classify_status(302), Ok(()));
        assert_eq!(classify_status(403), Err(CheckError::RateLimited));
        assert_eq!(classify_status(429), Err(CheckError::RateLimited));
        assert_eq!(classify_status(404), Err(CheckError::NoRelease));
        assert_eq!(classify_status(500), Err(CheckError::Failed));
        assert_eq!(classify_status(200), Err(CheckError::Failed));

        // 当前版本取自 Cargo.toml，断言里不能写死，否则每次升版本都会失败。
        let location =
            format!("https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/v{CURRENT_VERSION}");
        assert_eq!(
            resolve(302, Some(&location)),
            Ok(Outcome::UpToDate {
                current: CURRENT_VERSION.to_owned(),
                latest: CURRENT_VERSION.to_owned(),
            })
        );
        let location = "https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/v0.2.0";
        assert_eq!(resolve(302, None), Err(CheckError::Invalid));
        assert_eq!(resolve(302, Some(RELEASES_URL)), Err(CheckError::Invalid));
        assert_eq!(resolve(404, None), Err(CheckError::NoRelease));
        assert_eq!(resolve(403, Some(location)), Err(CheckError::RateLimited));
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
    fn release_url_is_https_and_fixed() {
        assert!(RELEASES_URL.starts_with("https://gitee.com/candysweet-cdt/CaDt-Perch/"));
        assert!(!RELEASES_URL.contains('@') && !RELEASES_URL.contains(' '));
    }
}
