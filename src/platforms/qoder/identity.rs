//! Qoder 活动请求的客户端与设备身份（`Cosy-*` 请求头），与官方客户端的活动请求保持一致。
//! 国际版服务端只对带设备风控身份的请求下发每日积分活动；国内版实测无需，仍发最小请求头。
//! 身份值只在内存里短时缓存，不落盘、不进日志与错误提示。

use super::{
    paths::Install,
    umid::{self, Failure},
};
use crate::core::{crypto, model::Edition};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// 官方客户端约每小时刷新一次风控身份；失败也短暂记住，批量领取时不必每个账号都等满一次。
const FRESH: Duration = Duration::from_secs(50 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(2 * 60);
/// 与官方客户端一致的上限：主机名 96 字符、单值 4096 字节、账号标识 512 字节。
const HOSTNAME_MAX: usize = 96;
const HOSTNAME_HASH: usize = 8;
const VALUE_MAX: usize = 4096;
const ACCOUNT_MAX: usize = 512;
const VERSION_MAX: usize = 32;
const MANIFEST_MAX: u64 = 16 * 1024;

// 已有 windows-sys 特性未含 System::SystemInformation。只声明这一项现有系统 API，不引入依赖。
#[link(name = "kernel32")]
unsafe extern "system" {
    /// `ComputerNameDnsHostname = 1`：官方客户端读取的主机名。
    fn GetComputerNameExW(nametype: i32, lpbuffer: *mut u16, nsize: *mut u32) -> i32;
}

/// 组件按账号生成的风控身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Risk {
    token: String,
    code: String,
    kind: String,
}

impl Risk {
    /// 供只读探针核对结构；身份值本身不输出。
    pub(super) fn lengths(&self) -> (usize, usize, usize) {
        (self.token.len(), self.code.len(), self.kind.len())
    }
}

/// 一次活动请求可用的全部身份；任何一项缺失都只是少发对应的请求头。
#[derive(Debug)]
pub(super) struct Identity {
    client_version: Option<String>,
    hostname: Option<String>,
    machine_id: Option<String>,
    risk: Result<Risk, Failure>,
}

/// 测试与探针用：只带版本号和风控身份结果的样本。
#[cfg(test)]
pub(super) fn sample_identity(version: &str, risk: Result<Risk, Failure>) -> Identity {
    Identity {
        client_version: Some(version.to_owned()),
        hostname: Some("HOST".into()),
        machine_id: None,
        risk,
    }
}

type Cache = HashMap<(Edition, String), (Instant, Result<Risk, Failure>)>;

impl Identity {
    /// 追加在基础请求头之后，同名头以这里的值为准。
    pub(super) fn headers(&self) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        let mut push = |name: &str, value: Option<&str>| {
            if let Some(value) = value.and_then(value_text) {
                headers.push((name.to_owned(), value.to_owned()));
            }
        };
        push("Cosy-Version", self.client_version.as_deref());
        push("Cosy-MachineOS", Some(&machine_os()));
        push("Cosy-MachineHostname", self.hostname.as_deref());
        push("Cosy-MachineId", self.machine_id.as_deref());
        if let Ok(risk) = &self.risk {
            push("Cosy-MachineToken", Some(&risk.token));
            push("Cosy-MachineCode", Some(&risk.code));
            push("Cosy-MachineType", Some(&risk.kind));
        }
        headers
    }

    /// 国际版缺少风控身份时的原因；身份可用时为 None。
    pub(super) fn unavailable(&self) -> Option<String> {
        self.risk
            .as_ref()
            .err()
            .map(|failure| needs_identity(failure.reason()))
    }

    pub(super) fn risk(&self) -> Result<&Risk, Failure> {
        self.risk.as_ref().map_err(|failure| *failure)
    }
}

/// 国际版每日积分活动的门槛说明；不写「超时」「网络」，定时任务才不会把它当成结果不明的写入。
fn needs_identity(reason: &str) -> String {
    format!(
        "国际版每日积分活动需要 Qoder 客户端的设备身份，{reason}请确认本机已安装国际版 Qoder 客户端并能正常打开后重试。"
    )
}

/// 收集活动请求所需的身份；失败只影响对应的请求头，不阻断查询与领取。
/// `install` 为 None（找不到已核验的安装）时只剩主机名，风控身份记为未找到组件。
pub(super) fn resolve(
    install: Option<&Install>,
    app_dir: &Path,
    edition: Edition,
    account: &str,
) -> Identity {
    let Some(install) = install else {
        return Identity {
            client_version: None,
            hostname: hostname(),
            machine_id: machine_id(app_dir),
            risk: Err(Failure::Missing),
        };
    };
    let resources = umid::resources(&install.root);
    Identity {
        client_version: resources.as_deref().and_then(client_version),
        hostname: hostname(),
        machine_id: machine_id(app_dir),
        risk: risk(&install.root, edition, account),
    }
}

fn risk(root: &Path, edition: Edition, account: &str) -> Result<Risk, Failure> {
    let key = (edition, account.to_owned());
    // 锁覆盖整个生成过程：同一时间只运行一个组件实例，同账号的并发查询只生成一次。
    let mut cache = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, cached)) = cache.get(&key) {
        let ttl = if cached.is_ok() { FRESH } else { RETRY_AFTER };
        if at.elapsed() < ttl {
            return cached.clone();
        }
    }
    let fresh = generate(root, edition, account);
    cache.insert(key, (Instant::now(), fresh.clone()));
    fresh
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn generate(root: &Path, edition: Edition, account: &str) -> Result<Risk, Failure> {
    let account = account.trim();
    if account.is_empty() || account.len() > ACCOUNT_MAX {
        return Err(Failure::Failed);
    }
    let resources = umid::resources(root).ok_or(Failure::Missing)?;
    let exe = umid::component(&resources).ok_or(Failure::Missing)?;
    Risk::parse(&umid::run(&exe, environment(edition), account)?)
}

/// 传给组件的环境编号：官方客户端对国际区服（`global`）传 3，其余传 0。
fn environment(edition: Edition) -> u8 {
    match edition {
        Edition::China => 0,
        Edition::International => 3,
    }
}

impl Risk {
    /// 组件 stdout 首行是 JSON；三个值都必须是非空的可打印 ASCII，且不超过 4096 字节。
    pub(super) fn parse(output: &str) -> Result<Self, Failure> {
        let first = output.split('\n').next().unwrap_or_default();
        let value: Value = serde_json::from_str(first).map_err(|_| Failure::Failed)?;
        let pick = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .and_then(value_text)
                .map(str::to_string)
                .ok_or(Failure::Failed)
        };
        Ok(Self {
            token: pick("machineToken")?,
            code: pick("machineCode")?,
            kind: pick("machineType")?,
        })
    }
}

/// 组件输出与请求头值只接受可打印 ASCII（首尾不留空白），且不超过 4096 字节。
fn value_text(value: &str) -> Option<&str> {
    let value = value.trim();
    (printable(value) && value.len() <= VALUE_MAX).then_some(value)
}

fn printable(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
}

/// `arch_platform`，如 `x86_64_win32`。
fn machine_os() -> String {
    let arch = match std::env::consts::ARCH {
        "arm64" => "aarch64",
        "x64" => "x86_64",
        other => other,
    };
    format!("{arch}_win32")
}

/// 官方客户端保存在数据目录的机器标识（UUID）；格式不符时不发。
fn machine_id(app_dir: &Path) -> Option<String> {
    let path = app_dir.join("auth.machine-id");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > ACCOUNT_MAX as u64 {
        return None;
    }
    let text = String::from_utf8(fs::read(path).ok()?).ok()?;
    let text = text.trim();
    is_uuid(text).then(|| text.to_string())
}

fn is_uuid(text: &str) -> bool {
    let hex = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    let mut parts = text.split('-');
    let (Some(a), Some(b), Some(c), Some(d), Some(e), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    a.len() == 8
        && hex(a)
        && b.len() == 4
        && hex(b)
        && c.len() == 4
        && c.starts_with(['1', '2', '3', '4', '5', '6', '7', '8'])
        && hex(c)
        && d.len() == 4
        && d.starts_with(|ch: char| matches!(ch.to_ascii_lowercase(), '8' | '9' | 'a' | 'b'))
        && hex(d)
        && e.len() == 12
        && hex(e)
}

/// 客户端版本写在组件旁的 `build-manifest.json`；读不到时沿用基础请求头里的版本。
fn client_version(resources: &Path) -> Option<String> {
    let path = resources.join("build-manifest.json");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MANIFEST_MAX {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let version = value_text(manifest.get("productVersion")?.as_str()?)?;
    (version.len() <= VERSION_MAX).then(|| version.to_string())
}

/// 与官方客户端一致的主机名清洗：可打印 ASCII 直接截断；否则把不可打印字符折成 `-` 并附短哈希。
fn clean_hostname(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if printable(text) {
        return Some(clip(text));
    }
    // 连续的不可打印字符合并为一个 `-`，首尾的 `-` 去掉。
    let replaced: String = text
        .chars()
        .map(|ch| {
            if ('\x21'..='\x7E').contains(&ch) {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let mut folded = String::with_capacity(replaced.len());
    for ch in replaced.chars() {
        if ch == '-' && folded.ends_with('-') {
            continue;
        }
        folded.push(ch);
    }
    let folded = folded.trim_matches('-');
    let hash = short_hash(text);
    Some(clip(&if folded.is_empty() {
        format!("unknown-{hash}")
    } else {
        format!("{folded}-{hash}")
    }))
}

/// 超过 96 字符时截到 87 字符以内并附 8 位短哈希；截断点不留在连字符或空白上。
fn clip(text: &str) -> String {
    if text.len() <= HOSTNAME_MAX {
        return text.to_owned();
    }
    let hash = short_hash(text);
    let head = text[..HOSTNAME_MAX - HOSTNAME_HASH - 1].trim_end_matches(['-', ' ']);
    if head.is_empty() {
        format!("unknown-{hash}")
    } else {
        format!("{head}-{hash}")
    }
}

fn short_hash(text: &str) -> String {
    crypto::sha256(text.as_bytes())
        .map(|digest| crypto::hex_lower(&digest)[..HOSTNAME_HASH].to_string())
        .unwrap_or_default()
}

fn hostname() -> Option<String> {
    let raw = dns_hostname().or_else(|| {
        std::env::var_os("COMPUTERNAME").map(|value| value.to_string_lossy().into_owned())
    })?;
    clean_hostname(&raw)
}

fn dns_hostname() -> Option<String> {
    let mut buffer = vec![0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: 缓冲区可写且长度与 size 一致，仅在本调用期间使用。
    let ok = unsafe { GetComputerNameExW(1, buffer.as_mut_ptr(), &mut size) };
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..size as usize]))
}

#[cfg(test)]
mod tests;
