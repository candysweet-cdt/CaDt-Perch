//! App Server 的一次性 stdio 协议，不负责寻找或启动 CLI。
//! 只允许下方四种方法。响应必须属于本次连接及当前请求，不执行服务端发来的请求。

use super::{identity, limits};
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use std::time::{Duration, Instant};

const LINE_BYTES: usize = 64 * 1024;
const TOTAL_BYTES: usize = 256 * 1024;
const MAX_LINES: usize = 32;
const TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReadError {
    Transport,
    Timeout,
    TooMuchOutput,
    Incompatible,
    Server,
    IdentityChanged,
    NeedsLogin,
    NotApplicable,
    Changed,
    Unknown,
}

/// 每次使用一个全新、专属的连接。读写必须在 deadline 前完成或主动中断；
/// read_line 只读一行（含行尾），不得先无限缓冲再复制。释放时关闭自有句柄。
pub(crate) trait Channel {
    fn send(&mut self, line: &[u8], deadline: Instant) -> Result<(), ReadError>;
    fn read_line(&mut self, out: &mut [u8], deadline: Instant) -> Result<usize, ReadError>;
}

enum Request {
    Initialize,
    Initialized,
    ReadAccount,
    ReadLimits,
    RereadLimits,
}

impl Request {
    fn wire(&self) -> &'static [u8] {
        match self {
            Self::Initialize => concat!(
                r#"{"id":0,"method":"initialize","params":{"clientInfo":{"name":"cadt_perch","title":"CaDt-Perch","version":""#,
                env!("CARGO_PKG_VERSION"),
                "\"}}}\n"
            ).as_bytes(),
            Self::Initialized => b"{\"method\":\"initialized\"}\n",
            Self::ReadAccount => b"{\"id\":1,\"method\":\"account/read\",\"params\":{\"refreshToken\":false}}\n",
            Self::ReadLimits => b"{\"id\":2,\"method\":\"account/rateLimits/read\"}\n",
            Self::RereadLimits => b"{\"id\":3,\"method\":\"account/rateLimits/read\"}\n",
        }
    }
}

#[derive(Deserialize)]
struct Header {
    #[serde(default, deserialize_with = "some")]
    id: Option<u32>,
    #[serde(default, deserialize_with = "some")]
    method: Option<String>,
    #[serde(default, deserialize_with = "present")]
    result: bool,
    #[serde(default, deserialize_with = "present")]
    error: bool,
}

// 显式 null 不是“无 id 的通知”；同时携带 result 与 error 也不是成功。
fn some<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    IgnoredAny::deserialize(d).map(|_| true)
}

#[derive(Deserialize)]
struct Reply<T> {
    result: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handshake {
    user_agent: String,
    platform_family: String,
    platform_os: String,
}

fn decode<'a, T: Deserialize<'a>>(raw: &'a [u8]) -> Result<T, ReadError> {
    serde_json::from_slice(raw).map_err(|_| ReadError::Incompatible)
}

fn check_time(deadline: Instant) -> Result<(), ReadError> {
    if Instant::now() >= deadline {
        return Err(ReadError::Timeout);
    }
    Ok(())
}

fn send(channel: &mut impl Channel, request: Request, deadline: Instant) -> Result<(), ReadError> {
    check_time(deadline)?;
    channel.send(request.wire(), deadline)?;
    check_time(deadline)
}

pub(super) fn query(mut channel: impl Channel) -> Result<limits::Snapshot, ReadError> {
    let deadline = Instant::now() + TIMEOUT;
    let mut buffer = vec![0; LINE_BYTES];
    let mut left = TOTAL_BYTES;
    let mut expected = 0;
    send(&mut channel, Request::Initialize, deadline)?;
    for _ in 0..MAX_LINES {
        check_time(deadline)?;
        let size = channel.read_line(&mut buffer, deadline)?;
        check_time(deadline)?;
        if size == 0 {
            return Err(ReadError::Transport);
        }
        if size > left || size > LINE_BYTES {
            return Err(ReadError::TooMuchOutput);
        }
        left -= size;
        let raw = buffer[..size]
            .strip_suffix(b"\n")
            .ok_or(ReadError::Incompatible)?;
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if raw.iter().any(|c| matches!(c, b'\n' | b'\r')) {
            return Err(ReadError::Incompatible);
        }
        let header: Header = decode(raw)?;
        if let Some(method) = header.method {
            if header.id.is_some() || header.result || header.error {
                return Err(ReadError::Incompatible);
            }
            match method.as_str() {
                // 不把新账号的读数归给旧账号；必须由用户发起一次新的独立查询。
                "account/updated" | "account/login/completed" => {
                    return Err(ReadError::IdentityChanged);
                }
                // 通知只有局部桶，无从判断是否早于请求快照。限一次完整重读；
                // 即使旧响应随后到达，它也不能覆盖新请求。
                "account/rateLimits/updated" if expected == 2 => {
                    send(&mut channel, Request::RereadLimits, deadline)?;
                    expected = 3;
                }
                "account/rateLimits/updated" if expected == 3 => return Err(ReadError::Changed),
                _ => {}
            }
            continue;
        }
        let id = header.id.ok_or(ReadError::Incompatible)?;
        if id < expected {
            continue;
        }
        if id != expected || header.result == header.error {
            return Err(ReadError::Incompatible);
        }
        if header.error {
            return Err(ReadError::Server);
        }
        match id {
            0 => {
                let hello = decode::<Reply<Handshake>>(raw)?.result;
                // UA 不能代替签名/版本核验。仅接受稳定握手的 Windows 原生响应。
                if hello.user_agent.trim().is_empty()
                    || hello.platform_family != "windows"
                    || hello.platform_os != "windows"
                {
                    return Err(ReadError::Incompatible);
                }
                send(&mut channel, Request::Initialized, deadline)?;
                send(&mut channel, Request::ReadAccount, deadline)?;
                expected = 1;
            }
            1 => {
                decode::<Reply<identity::Status>>(raw)?
                    .result
                    .require_chatgpt()?;
                send(&mut channel, Request::ReadLimits, deadline)?;
                expected = 2;
            }
            2 | 3 => {
                let snapshot = decode::<Reply<limits::Response>>(raw)?
                    .result
                    .snapshot(|| Ok(decode::<Reply<limits::Legacy>>(raw)?.result))?;
                check_time(deadline)?;
                return Ok(snapshot);
            }
            _ => return Err(ReadError::Incompatible),
        }
    }
    Err(ReadError::TooMuchOutput)
}
