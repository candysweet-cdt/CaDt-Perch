//! 最小 HTTPS 客户端（WinHTTP）：只用于平台只读查询、活动领取与检查更新。
//! 仅接受 https URL；不跟随任意重定向（仅读取 3xx 的 `Location` 头）、不输出请求头或响应正文。
//! 阻塞调用，只可在后台线程使用。

use super::wide_str;
use crate::core::settings::ProxyRoute;
use std::{cell::Cell, mem::size_of, ptr, time::Duration};
use windows_sys::Win32::{
    Foundation::GlobalFree,
    Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
        WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A,
        WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS,
        WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_PROXY,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_PROXY_INFO,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpGetIEProxyConfigForCurrentUser,
        WinHttpGetProxyForUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
        WinHttpSetTimeouts,
    },
};

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_HEADERS_BYTES: usize = 16 * 1024;

thread_local! {
    /// 当前后台线程执行的账号网络出口；未设置时默认直连。
    static PROXY_ROUTE: Cell<ProxyRoute> = const { Cell::new(ProxyRoute::Direct) };
}

struct RouteGuard(ProxyRoute);
impl Drop for RouteGuard {
    fn drop(&mut self) {
        let previous = self.0;
        PROXY_ROUTE.with(|route| route.set(previous));
    }
}

/// 在指定网络出口下执行一段账号操作（含该操作内的所有 HTTP 请求）；
/// 嵌套调用会正确恢复外层设置，线程结束或 panic 时自动回到默认直连。
pub fn with_proxy_route<T>(route: ProxyRoute, run: impl FnOnce() -> T) -> T {
    let previous = PROXY_ROUTE.with(|current| current.replace(route));
    let _guard = RouteGuard(previous);
    run()
}

/// 当前线程（账号操作）的网络出口；未设置时默认直连。
pub fn current_proxy_route() -> ProxyRoute {
    PROXY_ROUTE.with(Cell::get)
}

/// 只保留 RFC 3986 未保留字符，其余按 UTF-8 百分号编码。
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `application/x-www-form-urlencoded` 拼接（OAuth 表单用）。
pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// 百分号解码（不把 `+` 当空格；解码失败的部分原样保留）。
pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 从 URL 查询串里取一个参数（不解析片段；百分号解码失败时原样返回）。
pub fn query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next().unwrap_or_default();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(&value.replace('+', " ")));
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// URL 不是受支持的 https 绝对地址。
    BadUrl,
    /// 请求头或请求方法含非法字符。
    BadRequest,
    /// 建立连接、发送或读取失败（含超时）。
    Transport,
    /// 响应超过大小上限。
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// 3xx 响应的 `Location` 头（不跟随重定向；其他响应为 None）。
    pub location: Option<String>,
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄只由本结构拥有，且只关闭一次。
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    path: String,
}

/// 只解析 `https://host[:port]/path`；拒绝用户信息、片段与非 ASCII 主机名。
fn parse_url(url: &str) -> Result<Target, HttpError> {
    let rest = url.strip_prefix("https://").ok_or(HttpError::BadUrl)?;
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..split];
    let path = &rest[split..];
    if authority.is_empty()
        || authority.contains(['@', '\\', ' ', '\t', '\r', '\n'])
        || authority.chars().any(char::is_control)
        || !authority.is_ascii()
    {
        return Err(HttpError::BadUrl);
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => {
            let port: u16 = port.parse().map_err(|_| HttpError::BadUrl)?;
            (host, port)
        }
        None => (authority, 443),
    };
    if host.is_empty() || port == 0 || host.starts_with('.') || host.ends_with('.') {
        return Err(HttpError::BadUrl);
    }
    let path = if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    };
    if path.contains('#') || !path.is_ascii() || path.chars().any(|c| c.is_control() || c == ' ') {
        return Err(HttpError::BadUrl);
    }
    Ok(Target {
        host: host.to_string(),
        port,
        path,
    })
}

fn headers_text(headers: &[(&str, &str)]) -> Result<Vec<u16>, HttpError> {
    let mut text = String::new();
    for (name, value) in headers {
        let valid_name =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic() && b != b':');
        let valid_value = value.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
        if !valid_name || !valid_value {
            return Err(HttpError::BadRequest);
        }
        text.push_str(name);
        text.push_str(": ");
        text.push_str(value);
        text.push_str("\r\n");
        if text.len() > MAX_HEADERS_BYTES {
            return Err(HttpError::BadRequest);
        }
    }
    wide_str(&text).ok_or(HttpError::BadRequest)
}

/// 发送一次 HTTPS 请求；`timeout` 同时用于连接、发送与接收。
/// 沿用 WinHTTP 的默认重定向策略（与其他平台适配器的既有行为一致）。
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<Response, HttpError> {
    send(method, url, headers, body, timeout, false)
}

/// 发送一次 HTTPS 请求但不跟随重定向：3xx 直接返回状态码与 `Location` 头，供检查更新读取版本标签。
pub fn request_without_redirect(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<Response, HttpError> {
    send(method, url, headers, body, timeout, true)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedProxy {
    proxy: String,
    bypass: String,
}

/// 读取 WinHTTP 分配的宽字符串并释放原缓冲区。
unsafe fn take_wide(ptr: *mut u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: WinHTTP 返回的字符串以 NUL 结尾，指针由 GlobalFree 释放一次。
    let text = unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(ptr, len))
    }
    .ok()
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty());
    // SAFETY: 指针来自 WinHTTP 分配，仅释放一次。
    unsafe {
        GlobalFree(ptr.cast());
    }
    text
}

/// 解析当前用户的 Windows 系统代理（静态代理、PAC 脚本或自动探测）；未配置时返回 None。
fn resolve_system_proxy(session: *mut core::ffi::c_void, url: &str) -> Option<ResolvedProxy> {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: config 是调用期间存活的输出结构。
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } == 0 {
        return None;
    }
    // SAFETY: 返回的字符串由 WinHTTP 分配，最终统一释放。
    unsafe {
        let auto_config = config.lpszAutoConfigUrl;
        let static_proxy = config.lpszProxy;
        let bypass = config.lpszProxyBypass;
        let mut resolved: Option<ResolvedProxy> = None;
        let wants_script = !auto_config.is_null() && *auto_config != 0;
        let wants_auto = config.fAutoDetect != 0;
        if (wants_script || wants_auto)
            && let Some(url_w) = wide_str(url)
        {
            let mut options = WINHTTP_AUTOPROXY_OPTIONS {
                dwFlags: if wants_script {
                    WINHTTP_AUTOPROXY_CONFIG_URL
                } else {
                    WINHTTP_AUTOPROXY_AUTO_DETECT
                },
                dwAutoDetectFlags: if wants_auto {
                    WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A
                } else {
                    0
                },
                lpszAutoConfigUrl: if wants_script {
                    auto_config
                } else {
                    ptr::null()
                },
                ..Default::default()
            };
            let mut info = WINHTTP_PROXY_INFO::default();
            if WinHttpGetProxyForUrl(session, url_w.as_ptr(), &mut options, &mut info) != 0
                && info.dwAccessType == WINHTTP_ACCESS_TYPE_NAMED_PROXY
            {
                let proxy = take_wide(info.lpszProxy);
                let bypass = take_wide(info.lpszProxyBypass);
                if let Some(proxy) = proxy {
                    resolved = Some(ResolvedProxy {
                        proxy,
                        bypass: bypass.unwrap_or_default(),
                    });
                }
            } else {
                // SAFETY: GetProxyForUrl 失败时两个指针可能仍为空。
                if !info.lpszProxy.is_null() {
                    GlobalFree(info.lpszProxy.cast());
                }
                if !info.lpszProxyBypass.is_null() {
                    GlobalFree(info.lpszProxyBypass.cast());
                }
            }
        }
        // 静态代理串无论是否采用都要释放；未启用脚本/自动探测或脚本解析失败时作为回退。
        let static_proxy_value = take_wide(static_proxy);
        let bypass_value = take_wide(bypass);
        if resolved.is_none()
            && let Some(proxy) = static_proxy_value
        {
            resolved = Some(ResolvedProxy {
                proxy,
                bypass: bypass_value.unwrap_or_default(),
            });
        }
        // take_wide 已释放 static/bypass；auto_config 未处理时在此释放。
        if !auto_config.is_null() {
            GlobalFree(auto_config.cast());
        }
        resolved
    }
}

/// 把 WinHTTP 代理串规整成单个 `host:port`，优先取 `https=` 项。
fn pick_proxy_address(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(trimmed.to_string());
    }
    let mut http = None;
    let mut first = None;
    for part in trimmed.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((scheme, address)) = part.split_once('=') {
            let address = address.trim();
            if address.is_empty() {
                continue;
            }
            if first.is_none() {
                first = Some(address.to_string());
            }
            match scheme.trim().to_ascii_lowercase().as_str() {
                "https" => return Some(address.to_string()),
                "http" => http = Some(address.to_string()),
                _ => {}
            }
        }
    }
    http.or(first)
}

/// 解析指定 URL 应使用的 Windows 系统代理（`host:port`），供不走 WinHTTP 的子进程助手使用。
pub fn system_proxy_url(url: &str) -> Option<String> {
    let agent = wide_str("CaDt-Perch")?;
    // SAFETY: agent 以 NUL 结尾且存活。
    let session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    };
    if session.is_null() {
        return None;
    }
    let resolved = resolve_system_proxy(session, url);
    // SAFETY: session 来自 WinHttpOpen，只关闭一次。
    unsafe {
        WinHttpCloseHandle(session);
    }
    resolved.and_then(|proxy| pick_proxy_address(&proxy.proxy))
}

/// 读取当前用户的 Windows 系统代理（静态代理、PAC 脚本或自动探测），并应用到本次会话。
/// 所有请求统一走系统代理，不按平台或账号区分；未配置代理时保持 WinHTTP 默认的自动探测。
fn apply_system_proxy(session: *mut core::ffi::c_void, url: &str) {
    let Some(proxy) = resolve_system_proxy(session, url) else {
        return;
    };
    let (Some(wide_proxy), Some(wide_bypass)) = (wide_str(&proxy.proxy), wide_str(&proxy.bypass))
    else {
        return;
    };
    let info = WINHTTP_PROXY_INFO {
        dwAccessType: WINHTTP_ACCESS_TYPE_NAMED_PROXY,
        lpszProxy: wide_proxy.as_ptr().cast_mut(),
        lpszProxyBypass: wide_bypass.as_ptr().cast_mut(),
    };
    // SAFETY: 结构体与字符串在调用期间存活；WinHttpSetOption 会复制内容。
    unsafe {
        WinHttpSetOption(
            session,
            WINHTTP_OPTION_PROXY,
            (&info as *const WINHTTP_PROXY_INFO).cast(),
            size_of::<WINHTTP_PROXY_INFO>() as u32,
        );
    }
}

fn send(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
    no_redirect: bool,
) -> Result<Response, HttpError> {
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase() || b == b'-') {
        return Err(HttpError::BadRequest);
    }
    let target = parse_url(url)?;
    let headers = headers_text(headers)?;
    let method = wide_str(method).ok_or(HttpError::BadRequest)?;
    let host = wide_str(&target.host).ok_or(HttpError::BadUrl)?;
    let path = wide_str(&target.path).ok_or(HttpError::BadUrl)?;
    let agent =
        wide_str(concat!("CaDt-Perch/", env!("CARGO_PKG_VERSION"))).ok_or(HttpError::BadRequest)?;
    let millis = i32::try_from(timeout.as_millis()).unwrap_or(30_000);

    let route = current_proxy_route();
    // SAFETY: 所有字符串都以 NUL 结尾并在调用期间存活；句柄由 Handle 关闭。
    let session = unsafe {
        let access = if route == ProxyRoute::Direct {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        let session = WinHttpOpen(agent.as_ptr(), access, ptr::null(), ptr::null(), 0);
        if session.is_null() && route != ProxyRoute::Direct {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        } else {
            session
        }
    };
    let session = Handle(session);
    if session.0.is_null() {
        return Err(HttpError::Transport);
    }
    // SAFETY: session 有效。
    if unsafe { WinHttpSetTimeouts(session.0, millis, millis, millis, millis) } == 0 {
        return Err(HttpError::Transport);
    }
    if route != ProxyRoute::Direct {
        apply_system_proxy(session.0, url);
    }
    // SAFETY: host 以 NUL 结尾且存活；443/port 为合法端口。
    let connect = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), target.port, 0) });
    if connect.0.is_null() {
        return Err(HttpError::Transport);
    }
    // SAFETY: method/path 以 NUL 结尾；不传 referrer/accept-types；仅 HTTPS。
    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            method.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return Err(HttpError::Transport);
    }
    if no_redirect {
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        // SAFETY: request 有效；policy 在调用期间存活。
        if unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&policy as *const u32).cast(),
                size_of::<u32>() as u32,
            )
        } == 0
        {
            return Err(HttpError::Transport);
        }
    }
    // WinHTTP 的头部长度参数以字符计；(u32::MAX, 即 -1) 表示按 NUL 结尾自动计算。
    let header_len = if headers.len() > 1 { u32::MAX } else { 0 };
    let body_len = body.map_or(0, |bytes| bytes.len());
    let body_len = u32::try_from(body_len).map_err(|_| HttpError::BadRequest)?;
    let header_ptr = if headers.len() > 1 {
        headers.as_ptr()
    } else {
        ptr::null()
    };
    let body_ptr = body.map_or(ptr::null(), |bytes| bytes.as_ptr().cast());
    // SAFETY: 请求头与请求体在调用期间存活；长度与缓冲区一致。
    if unsafe {
        WinHttpSendRequest(
            request.0, header_ptr, header_len, body_ptr, body_len, body_len, 0,
        )
    } == 0
    {
        return Err(HttpError::Transport);
    }
    // SAFETY: request 有效；不保留异步上下文。
    if unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) } == 0 {
        return Err(HttpError::Transport);
    }
    let mut status: u32 = 0;
    let mut status_len = size_of::<u32>() as u32;
    // SAFETY: 输出缓冲区为 u32，长度匹配；以数字形式读取状态码。
    if unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut status_len,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(HttpError::Transport);
    }
    let status = u16::try_from(status).map_err(|_| HttpError::Transport)?;
    let location = (300..400)
        .contains(&status)
        .then(|| header_text(request.0, WINHTTP_QUERY_LOCATION))
        .flatten();
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let mut read: u32 = 0;
        // SAFETY: chunk 可写，长度与缓冲区一致。
        if unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )
        } == 0
        {
            return Err(HttpError::Transport);
        }
        if read == 0 {
            break;
        }
        let read = read as usize;
        if body.len() + read > MAX_RESPONSE_BYTES {
            return Err(HttpError::TooLarge);
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Ok(Response {
        status,
        body,
        location,
    })
}

/// 从上游错误响应中提取简短原因（只读 JSON 的 message/detail 一类文本字段，限长压成单行）。
/// 读不到就返回 None，不回显原始 HTML、整段正文或凭据；供用户判断是哪个参数被拒。
pub fn error_detail(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let raw = value
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
        .or_else(|| value.get("detail").and_then(serde_json::Value::as_str))
        .or_else(|| value.get("error").and_then(serde_json::Value::as_str))
        .or_else(|| {
            value
                .pointer("/error/detail")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| value.get("msg").and_then(serde_json::Value::as_str))?;
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return None;
    }
    let mut text: String = cleaned.chars().take(160).collect();
    if cleaned.chars().count() > 160 {
        text.push('…');
    }
    Some(text)
}

/// 读取一个字符串响应头；不存在或读取失败时返回 None。
fn header_text(request: *mut core::ffi::c_void, query: u32) -> Option<String> {
    let mut bytes: u32 = 0;
    // SAFETY: request 有效；第一次调用只查询所需字节数，空缓冲区不会被写入。
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            ptr::null(),
            ptr::null_mut(),
            &mut bytes,
            ptr::null_mut(),
        );
    }
    if bytes == 0 || bytes > 64 * 1024 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut bytes_out = (buffer.len() * 2) as u32;
    // SAFETY: 缓冲区长度与 bytes_out 一致；查询期间 request 与缓冲区都存活。
    if unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            ptr::null(),
            buffer.as_mut_ptr().cast(),
            &mut bytes_out,
            ptr::null_mut(),
        )
    } == 0
    {
        return None;
    }
    let units = (bytes_out as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_plain_https_targets() {
        let target =
            parse_url("https://openapi.qoder.com.cn/sash/api/v1/me/campaigns?clientType=10")
                .unwrap();
        assert_eq!(target.host, "openapi.qoder.com.cn");
        assert_eq!(target.port, 443);
        assert_eq!(target.path, "/sash/api/v1/me/campaigns?clientType=10");
        assert_eq!(parse_url("https://example.com").unwrap().path, "/");
        assert_eq!(parse_url("https://example.com?x=1").unwrap().path, "/?x=1");
        assert_eq!(parse_url("https://example.com:8443/a").unwrap().port, 8443);
        for bad in [
            "http://example.com/",
            "https://user@example.com/",
            "https://example.com/a#frag",
            "https://exa mple.com/",
            "file:///C:/x",
            "https://example.com/a b",
            "",
        ] {
            assert_eq!(parse_url(bad), Err(HttpError::BadUrl), "{bad:?}");
        }
    }

    #[test]
    fn encodes_forms_and_reads_query_parameters() {
        assert_eq!(percent_encode("a b/c"), "a%20b%2Fc");
        assert_eq!(
            form_encode(&[("grant_type", "authorization_code")]),
            "grant_type=authorization_code"
        );
        let url = "https://example.com/cb?code=abc%2Fdef&state=xyz+1";
        assert_eq!(query_param(url, "code").as_deref(), Some("abc/def"));
        assert_eq!(query_param(url, "state").as_deref(), Some("xyz 1"));
        assert_eq!(query_param(url, "missing"), None);
        assert_eq!(query_param("not a url", "code"), None);
        assert_eq!(percent_decode("a%2Fb+c%2"), "a/b+c%2");
    }

    #[test]
    fn proxy_route_is_thread_scoped_and_restores_after_nesting() {
        assert_eq!(current_proxy_route(), ProxyRoute::Direct);
        let inner = with_proxy_route(ProxyRoute::System, || {
            assert_eq!(current_proxy_route(), ProxyRoute::System);
            with_proxy_route(ProxyRoute::Direct, || {
                assert_eq!(current_proxy_route(), ProxyRoute::Direct);
                ProxyRoute::Direct
            })
        });
        assert_eq!(inner, ProxyRoute::Direct);
        assert_eq!(current_proxy_route(), ProxyRoute::Direct);
        // 即使闭包 panic，出口设置也会恢复，避免污染同线程后续任务。
        let panicked = std::panic::catch_unwind(|| {
            with_proxy_route(ProxyRoute::System, || {
                assert_eq!(current_proxy_route(), ProxyRoute::System);
                panic!("fixture");
            })
        });
        assert!(panicked.is_err());
        assert_eq!(current_proxy_route(), ProxyRoute::Direct);
    }

    #[test]
    fn rejects_header_injection() {
        assert!(headers_text(&[("X-Test", "ok")]).is_ok());
        assert_eq!(
            headers_text(&[("X-Test", "bad\r\nInjected: 1")]),
            Err(HttpError::BadRequest)
        );
        assert_eq!(
            headers_text(&[("Bad Name", "ok")]),
            Err(HttpError::BadRequest)
        );
        assert_eq!(
            headers_text(&[("X-Test", "中文")]),
            Err(HttpError::BadRequest)
        );
    }
}
