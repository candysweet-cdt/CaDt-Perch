//! 反代上游的最小 WinHTTP 流式客户端：只发往 https://chatgpt.com/backend-api/codex/responses，
//! 返回响应状态并支持逐块读取 SSE。阻塞调用，只在后台线程使用。

use crate::core::wide_str;
use std::{ffi::c_void, mem::size_of, ptr};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendError {
    BadUrl,
    BadRequest,
    Transport,
}

struct Handles {
    session: *mut c_void,
    connect: *mut c_void,
    request: *mut c_void,
}

impl Drop for Handles {
    fn drop(&mut self) {
        // SAFETY: 三个句柄都由本结构拥有，只关闭一次，按创建逆序关闭。
        unsafe {
            if !self.request.is_null() {
                WinHttpCloseHandle(self.request);
            }
            if !self.connect.is_null() {
                WinHttpCloseHandle(self.connect);
            }
            if !self.session.is_null() {
                WinHttpCloseHandle(self.session);
            }
        }
    }
}

pub(crate) struct StreamingResponse {
    handles: Handles,
    pub status: u16,
}

// SAFETY: WinHTTP 句柄可跨线程移动；同一时刻只由一个线程同步读取。
unsafe impl Send for StreamingResponse {}

fn parse_url(url: &str) -> Result<(String, u16, String), SendError> {
    let rest = url.strip_prefix("https://").ok_or(SendError::BadUrl)?;
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..split];
    let path = &rest[split..];
    if authority.is_empty()
        || authority.contains(['@', '\\', ' ', '\t', '\r', '\n'])
        || !authority.is_ascii()
    {
        return Err(SendError::BadUrl);
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host.to_owned(),
            port.parse::<u16>().map_err(|_| SendError::BadUrl)?,
        ),
        None => (authority.to_owned(), 443),
    };
    let path = if path.is_empty() {
        "/".to_owned()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    if host.is_empty() || port == 0 || path.contains('#') || !path.is_ascii() {
        return Err(SendError::BadUrl);
    }
    Ok((host, port, path))
}

fn header_block(headers: &[(String, String)]) -> Result<Vec<u16>, SendError> {
    let mut text = String::new();
    for (name, value) in headers {
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_graphic() && b != b':')
            || !value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(SendError::BadRequest);
        }
        text.push_str(name);
        text.push_str(": ");
        text.push_str(value);
        text.push_str("\r\n");
    }
    wide_str(&text).ok_or(SendError::BadRequest)
}

pub(crate) fn start(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    connect_timeout_ms: i32,
    receive_timeout_ms: i32,
) -> Result<StreamingResponse, SendError> {
    let (host, port, path) = parse_url(url)?;
    let method_wide = wide_str(method).ok_or(SendError::BadRequest)?;
    let host_wide = wide_str(&host).ok_or(SendError::BadUrl)?;
    let path_wide = wide_str(&path).ok_or(SendError::BadUrl)?;
    let headers_wide = header_block(headers)?;
    let agent = wide_str("CaDt-Perch-Proxy/0.1").ok_or(SendError::BadRequest)?;
    let body_len = u32::try_from(body.len()).map_err(|_| SendError::BadRequest)?;
    // SAFETY: 所有宽字符串以 NUL 结尾且在调用期间存活；句柄创建后立即交给 Handles，
    // 之后任何提前返回都会由 Drop 关闭已创建的句柄。
    let session = unsafe {
        let mut session = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if session.is_null() {
            session = WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            );
        }
        session
    };
    if session.is_null() {
        return Err(SendError::Transport);
    }
    let mut handles = Handles {
        session,
        connect: ptr::null_mut(),
        request: ptr::null_mut(),
    };
    unsafe {
        if WinHttpSetTimeouts(
            handles.session,
            10_000,
            connect_timeout_ms,
            30_000,
            receive_timeout_ms,
        ) == 0
        {
            return Err(SendError::Transport);
        }
        let connect = WinHttpConnect(handles.session, host_wide.as_ptr(), port, 0);
        if connect.is_null() {
            return Err(SendError::Transport);
        }
        handles.connect = connect;
        let request = WinHttpOpenRequest(
            connect,
            method_wide.as_ptr(),
            path_wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            return Err(SendError::Transport);
        }
        handles.request = request;
        if WinHttpSendRequest(
            handles.request,
            headers_wide.as_ptr(),
            u32::MAX,
            if body.is_empty() {
                ptr::null()
            } else {
                body.as_ptr().cast()
            },
            body_len,
            body_len,
            0,
        ) == 0
        {
            return Err(SendError::Transport);
        }
        if WinHttpReceiveResponse(handles.request, ptr::null_mut()) == 0 {
            return Err(SendError::Transport);
        }
    }
    let mut status: u32 = 0;
    let mut length = size_of::<u32>() as u32;
    // SAFETY: 输出缓冲区为 u32，长度与类型匹配。
    if unsafe {
        WinHttpQueryHeaders(
            handles.request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut length,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(SendError::Transport);
    }
    let status = u16::try_from(status).map_err(|_| SendError::Transport)?;
    Ok(StreamingResponse { handles, status })
}

impl StreamingResponse {
    /// 读取下一块响应字节；返回 0 表示上游结束。
    pub(crate) fn read(&mut self, buffer: &mut [u8]) -> Result<usize, SendError> {
        let len = u32::try_from(buffer.len()).map_err(|_| SendError::Transport)?;
        let mut read: u32 = 0;
        // SAFETY: buffer 可写且长度由 len 声明；句柄由 self 持有。
        if unsafe {
            WinHttpReadData(
                self.handles.request,
                buffer.as_mut_ptr().cast(),
                len,
                &mut read,
            )
        } == 0
        {
            return Err(SendError::Transport);
        }
        Ok(read as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_https_and_builds_headers() {
        let (host, port, path) =
            parse_url("https://chatgpt.com/backend-api/codex/responses").unwrap();
        assert_eq!(host, "chatgpt.com");
        assert_eq!(port, 443);
        assert_eq!(path, "/backend-api/codex/responses");
        assert_eq!(parse_url("http://example.com"), Err(SendError::BadUrl));
        assert_eq!(
            parse_url("https://user@example.com/"),
            Err(SendError::BadUrl)
        );
        assert!(header_block(&[("Authorization".into(), "Bearer abc".into())]).is_ok());
        assert_eq!(
            header_block(&[("Bad Name".into(), "x".into())]),
            Err(SendError::BadRequest)
        );
    }
}
