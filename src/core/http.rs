//! 最小 HTTPS 客户端（WinHTTP）：只用于平台只读查询与活动领取。
//! 仅接受 https URL；不跟随任意重定向、不输出请求头或响应正文。阻塞调用，只可在后台线程使用。

use super::wide_str;
use std::{mem::size_of, ptr, time::Duration};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_HEADERS_BYTES: usize = 16 * 1024;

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
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<Response, HttpError> {
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase() || b == b'-') {
        return Err(HttpError::BadRequest);
    }
    let target = parse_url(url)?;
    let headers = headers_text(headers)?;
    let method = wide_str(method).ok_or(HttpError::BadRequest)?;
    let host = wide_str(&target.host).ok_or(HttpError::BadUrl)?;
    let path = wide_str(&target.path).ok_or(HttpError::BadUrl)?;
    let agent = wide_str("CaDt-Perch/0.1").ok_or(HttpError::BadRequest)?;
    let millis = i32::try_from(timeout.as_millis()).unwrap_or(30_000);

    // SAFETY: 所有字符串都以 NUL 结尾并在调用期间存活；句柄由 Handle 关闭。
    let session = unsafe {
        let session = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if session.is_null() {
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
    Ok(Response { status, body })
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
