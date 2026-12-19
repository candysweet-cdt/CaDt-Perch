//! 本机 HTTP/1.1 反代服务：只绑定 127.0.0.1，最小路由与鉴权，逐请求从 Codex 账号库读取候选并转发到
//! Codex responses 上游。流式响应逐块读取、即时写回；不做请求体之外的缓存。

use super::{
    ProxyStats, catalog, convert,
    convert::{Downstream, SseParser, Translator},
    discovery,
    pool::{self, PoolState},
    upstream::{self, StreamingResponse},
};
use crate::platforms::codex::account_store::{AccountStore, ProxyAccount};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const UPSTREAM_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_IN_FLIGHT: usize = 4;
const MAX_ATTEMPTS: usize = 4;
/// 额度刷新线程重读全部候选账号的间隔。
const QUOTA_EVERY: Duration = Duration::from_secs(600);
/// 读取限流响应提示时最多读出的响应体字节数。
const RATE_LIMIT_BODY_BYTES: usize = 4096;

#[derive(Clone)]
pub(super) struct Config {
    pub(super) port: u16,
    pub(super) api_key: String,
    pub(super) strategy: String,
    pub(super) home: PathBuf,
    /// 不参与反代的账号（栖木内部标识）。
    pub(super) excluded: Vec<String>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) stats: Arc<ProxyStats>,
    pub(super) pool: Arc<Mutex<PoolState>>,
    /// 请求线程通知额度刷新线程尽快重读某个账号。
    pub(super) refresh_tx: mpsc::Sender<String>,
    /// 是否在后台同步官方 Codex 模型目录；测试中关闭，避免访问外网。
    pub(super) sync_models: bool,
}

/// 启动监听与额度刷新线程；监听停止时刷新线程随之退出。
pub(super) fn spawn(
    config: Config,
    refresh_rx: mpsc::Receiver<String>,
) -> Result<JoinHandle<()>, String> {
    let listener = TcpListener::bind(("127.0.0.1", config.port)).map_err(|_| {
        format!(
            "无法监听 127.0.0.1:{}，端口可能被其他程序占用或权限不足。",
            config.port
        )
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "无法配置本地监听端口。".to_string())?;
    let quota = config.clone();
    if thread::Builder::new()
        .name("perch-proxy-quota".into())
        .spawn(move || quota_loop(quota, refresh_rx))
        .is_err()
    {
        // 刷新线程起不来不影响转发，只是暂时没有余量数据可用于排序。
    }
    if config.sync_models {
        discovery::start_refresh(config.home.clone(), Arc::clone(&config.stop));
    }
    Ok(thread::spawn(move || {
        loop {
            if config.stop.load(Ordering::Acquire) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    if config.stats.active.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
                        let _ = write_response(
                            &mut stream,
                            429,
                            "application/json; charset=utf-8",
                            br#"{"error":{"message":"too many in-flight requests","type":"rate_limit_error"}}"#,
                        );
                        continue;
                    }
                    config.stats.active.fetch_add(1, Ordering::AcqRel);
                    let cfg = config.clone();
                    let _ = thread::Builder::new()
                        .name("perch-proxy-conn".into())
                        .spawn(move || {
                            let _ = handle_connection(stream, &cfg);
                            cfg.stats.active.fetch_sub(1, Ordering::AcqRel);
                        });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(40));
                }
                Err(_) => thread::sleep(Duration::from_millis(120)),
            }
        }
    }))
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn find_head_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

type HeadParts = (String, String, HashMap<String, String>, Option<usize>);

fn parse_head(head: &str) -> Result<HeadParts, ()> {
    let mut lines = head.split("\r\n");
    let first = lines.next().ok_or(())?;
    let mut parts = first.split_whitespace();
    let method = parts.next().ok_or(())?;
    let target = parts.next().ok_or(())?;
    if method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_uppercase())
        || !target.starts_with('/')
    {
        return Err(());
    }
    let path = target.split('?').next().unwrap_or("/").to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or(())?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty()
            || name
                .bytes()
                .any(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        {
            return Err(());
        }
        headers.insert(name, value.trim().to_owned());
    }
    let length = match headers.get("content-length") {
        Some(value) => Some(value.parse::<usize>().map_err(|_| ())?),
        None => None,
    };
    Ok((method.to_owned(), path, headers, length))
}

fn read_request(stream: &mut TcpStream) -> Result<Request, u16> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut buffer).map_err(|_| 400u16)?;
        if read == 0 {
            return Err(400);
        }
        head.extend_from_slice(&buffer[..read]);
        if let Some(position) = find_head_end(&head) {
            break position;
        }
        if head.len() > MAX_HEAD_BYTES {
            return Err(431);
        }
    };
    let text = std::str::from_utf8(&head[..head_end]).map_err(|_| 400u16)?;
    let (method, path, headers, length) = parse_head(text).map_err(|_| 400u16)?;
    if headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        return Err(501);
    }
    let length = length.unwrap_or(0);
    if length > MAX_BODY_BYTES {
        return Err(413);
    }
    let mut body: Vec<u8> = head[head_end + 4..].to_vec();
    if body.len() > length {
        body.truncate(length);
    }
    while body.len() < length {
        let remaining = length - body.len();
        let chunk = remaining.min(buffer.len());
        let read = stream.read(&mut buffer[..chunk]).map_err(|_| 400u16)?;
        if read == 0 {
            return Err(400);
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status_reason(status),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn respond_error(
    stream: &mut TcpStream,
    cfg: &Config,
    kind: Downstream,
    status: u16,
    message: &str,
) -> std::io::Result<()> {
    cfg.stats.errors.fetch_add(1, Ordering::AcqRel);
    cfg.stats.set_error(message);
    let body = convert::error_body(kind, message);
    write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        body.as_bytes(),
    )
}

fn constant_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

fn authorized(request: &Request, cfg: &Config) -> bool {
    let bearer = request
        .headers
        .get("authorization")
        .map(|value| value.trim())
        .filter(|value| value.len() > 7 && value[..7].eq_ignore_ascii_case("bearer "))
        .map(|value| value[7..].trim());
    let key = bearer.or_else(|| request.headers.get("x-api-key").map(|value| value.trim()));
    key.is_some_and(|key| constant_eq(key, &cfg.api_key))
}

fn models_json() -> String {
    let data: Vec<Value> = discovery::names()
        .into_iter()
        .map(|id| json!({"id": id, "object": "model", "created": 0, "owned_by": "openai"}))
        .collect();
    json!({"object": "list", "data": data}).to_string()
}

fn handle_connection(mut stream: TcpStream, cfg: &Config) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_nodelay(true);
    let request = match read_request(&mut stream) {
        Ok(request) => request,
        Err(status) => {
            let _ = write_response(
                &mut stream,
                status,
                "application/json; charset=utf-8",
                convert::error_body(Downstream::Chat, "无法解析请求。").as_bytes(),
            );
            return Ok(());
        }
    };
    if request.method == "GET" && request.path == "/health" {
        return write_response(
            &mut stream,
            200,
            "application/json; charset=utf-8",
            br#"{"ok":true}"#,
        );
    }
    if !authorized(&request, cfg) {
        return respond_error(
            &mut stream,
            cfg,
            Downstream::Chat,
            401,
            "API Key 无效或缺失。",
        );
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/models") => write_response(
            &mut stream,
            200,
            "application/json; charset=utf-8",
            models_json().as_bytes(),
        ),
        ("POST", "/v1/chat/completions") => {
            handle_proxy(&mut stream, cfg, Downstream::Chat, &request)
        }
        ("POST", "/v1/messages") => {
            if request.headers.get("anthropic-version").map(String::as_str) != Some("2023-06-01") {
                return respond_error(
                    &mut stream,
                    cfg,
                    Downstream::Anthropic,
                    400,
                    "需要 anthropic-version: 2023-06-01。",
                );
            }
            handle_proxy(&mut stream, cfg, Downstream::Anthropic, &request)
        }
        ("POST", "/v1/responses") => {
            handle_proxy(&mut stream, cfg, Downstream::Responses, &request)
        }
        (_, "/v1/chat/completions" | "/v1/messages" | "/v1/responses" | "/v1/models") => {
            respond_error(
                &mut stream,
                cfg,
                Downstream::Chat,
                405,
                "不支持该 HTTP 方法。",
            )
        }
        _ => respond_error(&mut stream, cfg, Downstream::Chat, 404, "未找到该路径。"),
    }
}

/// 更新账号池状态并返回闭包的结果；中毒的锁按原值继续使用，不让一次限流处理卡住请求线程。
fn pool_update<T>(cfg: &Config, update: impl FnOnce(&mut PoolState) -> T) -> T {
    let mut state = match cfg.pool.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    update(&mut state)
}

/// 把秒 / 毫秒时间戳或“多少秒后”换算成时刻；已经过去的时间不采纳。
fn parse_reset(raw: &str) -> Option<Instant> {
    let number: f64 = raw.trim().parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    // 毫秒时间戳、秒时间戳与“多少秒后”相差好几个数量级，按数量级区分。
    if number < 1e9 {
        let seconds = number.clamp(1.0, 3_600.0);
        return Some(Instant::now() + Duration::from_secs_f64(seconds));
    }
    let seconds = if number > 1e12 {
        number / 1000.0
    } else {
        number
    };
    let target = UNIX_EPOCH + Duration::from_secs_f64(seconds);
    target
        .duration_since(SystemTime::now())
        .ok()
        .map(|left| Instant::now() + left)
}

/// 上游限流时尽量读出“什么时候恢复”：先看已知的响应头，再看响应体里的常见字段。
/// 这些字段没有公开文档，读不到就返回 None，由账号池按连续命中次数决定冷却时长。
fn rate_limit_reset(mut response: StreamingResponse) -> Option<Instant> {
    const HEADERS: [&str; 6] = [
        "x-codex-primary-reset-at-epoch-ms",
        "x-codex-primary-reset-at",
        "x-codex-secondary-reset-at-epoch-ms",
        "x-codex-secondary-reset-at",
        "x-ratelimit-reset",
        "retry-after",
    ];
    for name in HEADERS {
        if let Some(raw) = response.header(name)
            && let Some(at) = parse_reset(&raw)
        {
            return Some(at);
        }
    }
    let body = response.drain(RATE_LIMIT_BODY_BYTES);
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return None;
    };
    for key in ["resets_at", "reset_at", "reset_time", "retry_after"] {
        let number = match value.get(key) {
            Some(Value::Number(number)) => number.as_f64(),
            Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(at) = number.and_then(|number| parse_reset(&number.to_string())) {
            return Some(at);
        }
    }
    None
}

/// 反代运行期间定时读取各候选账号的额度，供“按余量”排序与界面展示。
/// 复用账号页同一个只读查询；刚被限流的账号会被请求线程点名，立即重读一次。
fn quota_loop(cfg: Config, refresh_rx: mpsc::Receiver<String>) {
    let mut next = Instant::now();
    loop {
        if cfg.stop.load(Ordering::Acquire) {
            return;
        }
        let forced = match refresh_rx.recv_timeout(Duration::from_secs(1)) {
            Ok(id) => Some(id),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let now = Instant::now();
        let due = now >= next;
        if forced.is_none() && !due {
            continue;
        }
        if due {
            next = now + QUOTA_EVERY;
        }
        let store = AccountStore::new(&cfg.home);
        let ids: Vec<String> = match forced {
            Some(id) => vec![id],
            None => store
                .proxy_candidates()
                .unwrap_or_default()
                .into_iter()
                .map(|candidate| candidate.id)
                .collect(),
        };
        for id in ids {
            if cfg.stop.load(Ordering::Acquire) {
                return;
            }
            if let Ok(windows) = store.proxy_quota(&id)
                && !windows.is_empty()
            {
                pool_update(&cfg, |state| pool::note_quota(state, &id, &windows));
            }
        }
    }
}

fn handle_proxy(
    stream: &mut TcpStream,
    cfg: &Config,
    kind: Downstream,
    request: &Request,
) -> std::io::Result<()> {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => return respond_error(stream, cfg, kind, 400, "请求体不是有效的 JSON。"),
    };
    let stream_wanted = convert::wants_stream(&body);
    let payload = match kind {
        Downstream::Chat => convert::chat_to_responses(&body),
        Downstream::Anthropic => convert::anthropic_to_responses(&body),
        Downstream::Responses => convert::responses_body(&body),
    };
    let payload = match payload {
        Ok(payload) => payload,
        Err(error) => return respond_error(stream, cfg, kind, error.status, &error.message),
    };
    let model = payload["model"]
        .as_str()
        .unwrap_or(catalog::DEFAULT_MODEL)
        .to_owned();
    let uses_lite = discovery::is_lite_model(&model);
    let store = AccountStore::new(&cfg.home);
    let candidates: Vec<ProxyAccount> = store
        .proxy_candidates()
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| !cfg.excluded.contains(&candidate.id))
        .collect();
    if candidates.is_empty() {
        return respond_error(
            stream,
            cfg,
            kind,
            503,
            "没有可用的 Codex 桌面账号，请先在栖木中添加或导入账号。",
        );
    }
    let session = pool::session_key(&request.headers, &body);
    let order = pool_update(cfg, |state| {
        pool::ordered(
            &candidates,
            &cfg.strategy,
            session.as_deref(),
            state,
            Instant::now(),
        )
    });
    let payload_text = payload.to_string();
    let session_id = uuid_like();
    let attempts = order.len().min(MAX_ATTEMPTS);
    let mut last_status = 502u16;
    for index in &order[..attempts] {
        if cfg.stop.load(Ordering::Acquire) {
            break;
        }
        let candidate = &candidates[*index];
        let mut auth = candidate.auth.clone();
        let mut refreshed = false;
        loop {
            let headers = upstream_headers(&auth, candidate, &session_id, uses_lite);
            let started = Instant::now();
            let response = upstream::start(
                "POST",
                UPSTREAM_URL,
                &headers,
                payload_text.as_bytes(),
                10_000,
                120_000,
            );
            let upstream = match response {
                Ok(response) => response,
                Err(upstream::SendError::Transport) => {
                    last_status = 502;
                    pool_update(cfg, |state| pool::sidestep(state, &candidate.id));
                    break;
                }
                Err(_) => {
                    return respond_error(stream, cfg, kind, 500, "无法构造上游请求。");
                }
            };
            let status = upstream.status;
            if status == 401 || status == 403 {
                last_status = status;
                if !refreshed {
                    refreshed = true;
                    if let Ok(updated) = store.proxy_refresh(&candidate.id, &auth) {
                        auth = updated;
                        continue;
                    }
                }
                break;
            }
            if (200..300).contains(&status) {
                pool_update(cfg, |state| {
                    pool::recover(state, &candidate.id);
                    pool::bind(&cfg.strategy, session.as_deref(), &candidate.id, state);
                });
                cfg.stats.requests.fetch_add(1, Ordering::AcqRel);
                return deliver(
                    stream,
                    cfg,
                    kind,
                    &model,
                    stream_wanted,
                    upstream,
                    &candidate.id,
                    started,
                );
            }
            last_status = status;
            if status == 429 {
                // 冷却到上游给出的重置时间；没有提示就按连续命中次数拉长。
                let until = rate_limit_reset(upstream);
                pool_update(cfg, |state| pool::penalize(state, &candidate.id, until));
                let _ = cfg.refresh_tx.send(candidate.id.clone());
                break;
            }
            if status >= 500 || status == 408 {
                pool_update(cfg, |state| pool::sidestep(state, &candidate.id));
                break; // 交给下一个账号
            }
            return respond_error(
                stream,
                cfg,
                kind,
                status,
                &format!("上游拒绝了请求（HTTP {status}）。"),
            );
        }
    }
    let out_status = if last_status == 429 { 429 } else { 502 };
    let message = if last_status == 429 {
        "所有可用账号都受到上游限流，请稍后再试。".to_string()
    } else {
        format!("所有可用账号都未能完成请求（最后状态 HTTP {last_status}）。")
    };
    respond_error(stream, cfg, kind, out_status, &message)
}

fn uuid_like() -> String {
    let hex = crate::core::secret::random_hex(16).unwrap_or_else(|_| "0".repeat(32));
    if hex.len() == 32 {
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    } else {
        hex
    }
}

fn upstream_headers(
    auth: &Value,
    candidate: &ProxyAccount,
    session_id: &str,
    uses_lite: bool,
) -> Vec<(String, String)> {
    let access = auth
        .pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let account_id = if candidate.account_id.is_empty() {
        auth.pointer("/tokens/account_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    } else {
        candidate.account_id.clone()
    };
    let version = crate::platforms::codex::CLIENT_VERSION;
    let mut headers = vec![
        ("Authorization".to_owned(), format!("Bearer {access}")),
        ("Accept".to_owned(), "text/event-stream".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("User-Agent".to_owned(), format!("codex_cli_rs/{version}")),
        ("Originator".to_owned(), "codex_cli_rs".to_owned()),
        ("Version".to_owned(), version.to_owned()),
        ("session-id".to_owned(), session_id.to_owned()),
    ];
    if uses_lite {
        // Responses Lite 必须与 convert::normalize_lite 改写后的请求体成对出现；
        // 只带其中一半会被上游以 HTTP 400 拒绝。
        headers.push((
            "x-openai-internal-codex-responses-lite".to_owned(),
            "true".to_owned(),
        ));
    }
    if !account_id.is_empty() {
        headers.insert(1, ("ChatGPT-Account-Id".to_owned(), account_id));
    }
    headers
}

#[allow(clippy::too_many_arguments)]
fn deliver(
    stream: &mut TcpStream,
    cfg: &Config,
    kind: Downstream,
    model: &str,
    stream_wanted: bool,
    mut upstream: StreamingResponse,
    account: &str,
    started: Instant,
) -> std::io::Result<()> {
    let mut translator = Translator::new(kind, model, stream_wanted);
    if stream_wanted {
        stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        )?;
        let start = translator.start_stream();
        if !start.is_empty() {
            stream.write_all(start.as_bytes())?;
        }
        let mut parser = SseParser::default();
        let mut buffer = [0u8; 8192];
        loop {
            if cfg.stop.load(Ordering::Acquire) {
                break;
            }
            match upstream.read(&mut buffer) {
                Ok(0) => {
                    if let Some(event) = parser.finish() {
                        let out = if kind == Downstream::Responses {
                            let _ = translator.on_event(&event);
                            String::new()
                        } else {
                            translator.on_event(&event)
                        };
                        if !out.is_empty() {
                            stream.write_all(out.as_bytes())?;
                        }
                    }
                    break;
                }
                Ok(read) => {
                    let chunk = &buffer[..read];
                    if kind == Downstream::Responses {
                        stream.write_all(chunk)?;
                    }
                    for event in parser.push(chunk) {
                        if kind == Downstream::Responses {
                            let _ = translator.on_event(&event);
                        } else {
                            let out = translator.on_event(&event);
                            if !out.is_empty() {
                                stream.write_all(out.as_bytes())?;
                            }
                        }
                    }
                    if kind != Downstream::Responses && translator.completed.is_some() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        if kind == Downstream::Chat && translator.completed.is_none() {
            let _ = stream.write_all(b"data: [DONE]\n\n");
        }
        let _ = stream.flush();
    } else {
        let mut parser = SseParser::default();
        let mut buffer = [0u8; 8192];
        'read: loop {
            if cfg.stop.load(Ordering::Acquire) {
                break 'read;
            }
            match upstream.read(&mut buffer) {
                Ok(0) => {
                    if let Some(event) = parser.finish() {
                        translator.on_event(&event);
                    }
                    break 'read;
                }
                Ok(read) => {
                    for event in parser.push(&buffer[..read]) {
                        translator.on_event(&event);
                        if translator.completed.is_some() {
                            break 'read;
                        }
                    }
                }
                Err(_) => break 'read,
            }
        }
        match translator.finish_non_stream() {
            Ok(body) => {
                write_response(
                    stream,
                    200,
                    "application/json; charset=utf-8",
                    body.as_bytes(),
                )?;
            }
            Err(error) => {
                return respond_error(stream, cfg, kind, error.status, &error.message);
            }
        }
    }
    if let Some(completed) = &translator.completed {
        // 缓存命中数藏在完整的 response 对象里；没有就按 0 记。
        let cached = completed
            .raw
            .as_ref()
            .and_then(|raw| raw.pointer("/usage/input_tokens_details/cached_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        append_usage(
            &cfg.home,
            model,
            completed.input_tokens,
            completed.output_tokens,
            cached,
            account,
            match kind {
                Downstream::Chat => "chat",
                Downstream::Anthropic => "anthropic",
                Downstream::Responses => "responses",
            },
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
    }
    Ok(())
}

/// 追加一条用量记录。`account` 是栖木内部标识，不含凭据；对话内容与请求头从不落盘。
#[allow(clippy::too_many_arguments)]
fn append_usage(
    home: &Path,
    model: &str,
    input: u64,
    output: u64,
    cached: u64,
    account: &str,
    kind: &str,
    ms: u64,
) {
    let path = home.join(".cadt-perch").join("proxy").join("usage.jsonl");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = json!({
        "ts": ts,
        "model": model,
        "input_tokens": input,
        "output_tokens": output,
        // 供「分析」按账号与接口拆分；account 是栖木内部标识，不含凭据。
        "cached_tokens": cached,
        "account": account,
        "kind": kind,
        "ms": ms,
    })
    .to_string();
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_hints_resolve_to_future_instants_only() {
        let now = Instant::now();
        // 秒时间戳与毫秒时间戳都换算成对应的时刻。
        let expected = (UNIX_EPOCH + Duration::from_secs(4_102_444_800))
            .duration_since(SystemTime::now())
            .unwrap()
            .as_secs();
        for raw in ["4102444800", "4102444800000", " 4102444800 "] {
            let left = parse_reset(raw)
                .unwrap()
                .saturating_duration_since(now)
                .as_secs();
            assert!(left.abs_diff(expected) <= 2, "{raw}");
        }
        // “多少秒后”按相对时间处理，并夹在 1 秒到 1 小时之间。
        let left = parse_reset("30")
            .unwrap()
            .saturating_duration_since(now)
            .as_secs();
        assert!((25..=31).contains(&left));
        assert_eq!(
            parse_reset("0")
                .unwrap()
                .saturating_duration_since(now)
                .as_secs(),
            1
        );
        // 已过去的时间戳、负数与垃圾值都不采纳。
        assert!(parse_reset("1700000000").is_none());
        assert!(parse_reset("-5").is_none());
        assert!(parse_reset("abc").is_none());
        assert!(parse_reset("").is_none());
    }

    #[test]
    fn parses_requests_and_validates_keys() {
        let head = "POST /v1/chat/completions?x=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nAuthorization: Bearer sk-test\r\n\r\n{}";
        let end = find_head_end(head.as_bytes()).unwrap();
        let (method, path, headers, length) =
            parse_head(std::str::from_utf8(&head.as_bytes()[..end]).unwrap()).unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/v1/chat/completions");
        assert_eq!(length, Some(2));
        let request = Request {
            method,
            path,
            headers,
            body: b"{}".to_vec(),
        };
        let cfg = Config {
            port: 0,
            api_key: "sk-test".into(),
            strategy: "balanced".into(),
            home: PathBuf::new(),
            excluded: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            stats: Arc::new(ProxyStats::default()),
            pool: Arc::new(Mutex::new(PoolState::default())),
            refresh_tx: mpsc::channel().0,
            sync_models: false,
        };
        assert!(authorized(&request, &cfg));
        let mut bad = request;
        bad.headers
            .insert("authorization".into(), "Bearer sk-other".into());
        assert!(!authorized(&bad, &cfg));
        assert!(constant_eq("abc", "abc"));
        assert!(!constant_eq("abc", "abd"));
        assert!(models_json().contains("gpt-5.6-sol"));
        assert!(models_json().contains("gpt-6.3-astra"));
        assert!(models_json().contains("gpt-6.2-sol"));
    }

    fn roundtrip(port: u16, request: &str) -> String {
        use std::io::Read as _;
        use std::net::TcpStream;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn serves_health_models_auth_and_stops_listener() {
        // 选一个临时空闲端口；服务只绑定 127.0.0.1，不触发任何上游网络请求。
        let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let home = std::env::temp_dir().join(format!(
            "cadt-proxy-server-{}",
            crate::core::secret::random_hex(6).unwrap()
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(ProxyStats::default());
        let (refresh_tx, refresh_rx) = mpsc::channel();
        let config = Config {
            port,
            api_key: "sk-fixture-local-key".into(),
            strategy: "balanced".into(),
            home,
            excluded: Vec::new(),
            stop: Arc::clone(&stop),
            stats: Arc::clone(&stats),
            pool: Arc::new(Mutex::new(PoolState::default())),
            refresh_tx,
            sync_models: false,
        };
        let handle = spawn(config, refresh_rx).unwrap();
        let health = roundtrip(port, "GET /health HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(health.starts_with("HTTP/1.1 200"));
        assert!(health.ends_with("{\"ok\":true}"));
        let unauthorized = roundtrip(port, "GET /v1/models HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(unauthorized.starts_with("HTTP/1.1 401"));
        let models = roundtrip(
            port,
            "GET /v1/models HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer sk-fixture-local-key\r\n\r\n",
        );
        assert!(models.starts_with("HTTP/1.1 200"));
        assert!(models.contains("gpt-5.6-sol"));
        assert!(models.contains("gpt-6.3-astra"));
        assert!(models.contains("gpt-6.2-sol"));
        let version_missing = roundtrip(
            port,
            "POST /v1/messages HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer sk-fixture-local-key\r\nContent-Length: 2\r\n\r\n{}",
        );
        assert!(version_missing.starts_with("HTTP/1.1 400"));
        let bad_json = roundtrip(
            port,
            "POST /v1/chat/completions HTTP/1.1\r\nHost: x\r\nX-API-Key: sk-fixture-local-key\r\nContent-Length: 1\r\n\r\n{",
        );
        assert!(bad_json.starts_with("HTTP/1.1 400"));
        let not_found = roundtrip(
            port,
            "GET /unknown HTTP/1.1\r\nHost: x\r\nX-API-Key: sk-fixture-local-key\r\n\r\n",
        );
        assert!(not_found.starts_with("HTTP/1.1 404"));
        stop.store(true, Ordering::Release);
        handle.join().unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn upstream_headers_include_account_and_version() {
        let candidate = ProxyAccount {
            id: "cxa-000000000000000000000000".into(),
            label: "fixture".into(),
            plan_type: "plus".into(),
            account_id: "acct-1".into(),
            auth: json!({"tokens": {"access_token": "tok"}}),
        };
        let headers = upstream_headers(
            &json!({"tokens": {"access_token": "tok"}}),
            &candidate,
            "sess",
            true,
        );
        let map: HashMap<_, _> = headers.into_iter().collect();
        assert_eq!(
            map.get("Authorization").map(String::as_str),
            Some("Bearer tok")
        );
        assert_eq!(
            map.get("ChatGPT-Account-Id").map(String::as_str),
            Some("acct-1")
        );
        assert!(map.get("User-Agent").unwrap().starts_with("codex_cli_rs/"));
        assert_eq!(map.get("session-id").map(String::as_str), Some("sess"));
        assert_eq!(
            map.get("x-openai-internal-codex-responses-lite")
                .map(String::as_str),
            Some("true"),
            "Lite 模型的改写请求体必须带对应的 Lite 头"
        );
        let classic = upstream_headers(
            &json!({"tokens": {"access_token": "tok"}}),
            &candidate,
            "sess",
            false,
        );
        let classic: HashMap<_, _> = classic.into_iter().collect();
        assert!(
            !classic.contains_key("x-openai-internal-codex-responses-lite"),
            "标准 Responses 模型不能带 Responses-Lite 内部头"
        );
    }
}
