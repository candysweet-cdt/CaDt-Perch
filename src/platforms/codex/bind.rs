//! 把一份 Codex CLI 的 config.toml 指向本机反代：按行编辑，不引入 TOML 解析器。
//! 只动顶层 `model_provider` 与栖木自己写入的带标记段落，其余内容原样保留；
//! 被替换掉的原值记在段落里，所以不需要另存状态文件。写入前留一份 `config.toml.1.bak`，
//! 再用临时文件原子替换。

use crate::core::{platform::PlatformError, secret};
use std::path::{Path, PathBuf};

/// 自定义提供方的 ID；既是 `model_provider` 的取值，也是表名。
pub(crate) const PROVIDER: &str = "cadt_perch";
const TABLE: &str = "[model_providers.cadt_perch]";
const BEGIN: &str = "# cadt-perch:begin";
const END: &str = "# cadt-perch:end";
const PREVIOUS: &str = "# cadt-perch:previous =";
const PROVIDER_KEY: &str = "model_provider";
const LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// 配置里没有栖木写的段。
    Free,
    /// 段在，且顶层 `model_provider` 指向它。
    Bound,
    /// 段还在，但顶层 `model_provider` 已被改成别的值（用户手动改过）。
    Dormant,
}

/// 段落里记录的端点，用来判断是否与当前反代设置一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub port: Option<u16>,
    pub key_matches: bool,
}

impl Endpoint {
    /// 与当前反代的端口和 Key 都一致才算新鲜。
    pub(crate) fn current(self, port: u16) -> bool {
        self.port == Some(port) && self.key_matches
    }
}

fn invalid(message: &str) -> PlatformError {
    PlatformError::Message(message.into())
}

fn header(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with('[') && line.ends_with(']')
}

/// `key = ...` 的键名；注释行与没有 `=` 的行返回 None。
fn key_of(line: &str) -> Option<&str> {
    let text = line.trim_start();
    if text.starts_with('#') {
        return None;
    }
    text.split_once('=').map(|(key, _)| key.trim())
}

/// `key = "value"`（或单引号字面量）的值；其它写法返回 None。
fn value_of(line: &str) -> Option<String> {
    let rest = line.split_once('=')?.1.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let body = &rest[quote.len_utf8()..];
    let end = body.find(quote)?;
    Some(body[..end].to_owned())
}

/// 栖木只敢原样记下、还原“简单”的提供方 ID；带引号或换行的值一律拒绝处理。
fn simple(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 顶层（第一个表头之前）的 `model_provider` 行；`[profiles.x]` 里的同名键不算。
fn top_level_provider(lines: &[String]) -> Option<usize> {
    lines
        .iter()
        .take_while(|line| !header(line))
        .position(|line| key_of(line) == Some(PROVIDER_KEY))
}

/// 第一个表头所在行；没有表头时返回行数（即文件末尾）。
fn first_header(lines: &[String]) -> usize {
    lines
        .iter()
        .position(|line| header(line))
        .unwrap_or(lines.len())
}

/// 新的顶层键插在这里：根表最后一个实值行之后。紧贴表头上方的空行和注释
/// （通常是在说明下面那张表）留在键的下面，读起来不打架。
fn root_insert(lines: &[String]) -> usize {
    let mut at = first_header(lines);
    while at > 0 {
        let above = lines[at - 1].trim_start();
        if !above.is_empty() && !above.starts_with('#') {
            break;
        }
        at -= 1;
    }
    at
}

fn previous_value(rest: &str) -> Option<String> {
    let rest = rest.trim();
    if rest == "none" {
        return None;
    }
    value_of(&format!("x = {rest}"))
}

/// 移除栖木段落：返回“是否曾有段落”及其记录的原值。段落不完整时拒绝继续。
fn remove_block(lines: &mut Vec<String>) -> Result<Option<Option<String>>, PlatformError> {
    let Some(begin) = lines
        .iter()
        .position(|line| line.trim_start().starts_with(BEGIN))
    else {
        return Ok(None);
    };
    let end = lines
        .iter()
        .skip(begin + 1)
        .position(|line| line.trim_start() == END)
        .map(|offset| offset + begin + 1)
        .ok_or_else(|| invalid("config.toml 里栖木写入的段落不完整，请手动检查后再试。"))?;
    let previous = lines[begin..=end]
        .iter()
        .rev()
        .find_map(|line| line.trim_start().strip_prefix(PREVIOUS))
        .and_then(previous_value);
    lines.drain(begin..=end);
    // 绑定时在段落前留了一个空行，这里只收回那一个。
    if begin > 0
        && lines
            .get(begin - 1)
            .is_some_and(|line| line.trim().is_empty())
    {
        lines.remove(begin - 1);
    }
    Ok(Some(previous))
}

fn block(port: u16, key: &str, previous: Option<&str>) -> String {
    let mut out = String::from(BEGIN);
    out.push_str(" —— 由 CaDt 栖木写入；解除绑定会整段移除\n");
    out.push_str(TABLE);
    out.push('\n');
    out.push_str("name = \"CaDt 栖木反代\"\n");
    out.push_str(&format!("base_url = \"http://127.0.0.1:{port}/v1\"\n"));
    out.push_str("wire_api = \"responses\"\n");
    out.push_str(&format!(
        "http_headers = {{ Authorization = \"Bearer {key}\" }}\n"
    ));
    out.push_str(PREVIOUS);
    match previous {
        Some(value) => out.push_str(&format!(" \"{value}\"\n")),
        None => out.push_str(" none\n"),
    }
    out.push_str(END);
    out
}

fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn join(lines: &[String], eol: &str) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join(eol);
    out.push_str(eol);
    out
}

/// 绑定后的文本：顶层 `model_provider` 改为栖木提供方（原值记入段落），段落追加在文件末尾。
/// 已绑定时重复调用会更新端口与 Key，并沿用第一次记下的原值。
pub(crate) fn bind(text: &str, port: u16, key: &str) -> Result<String, PlatformError> {
    if key.is_empty() || key.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return Err(invalid(
            "反代的本地 Key 含有无法写入配置的字符，请重新生成 Key。",
        ));
    }
    let eol = eol_of(text);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let recorded = remove_block(&mut lines)?;
    if lines.iter().any(|line| line.trim_start() == TABLE) {
        return Err(invalid(
            "config.toml 里已有一段不是栖木写入的 [model_providers.cadt_perch]，请先手动处理。",
        ));
    }
    let current = top_level_provider(&lines).map(|index| value_of(&lines[index]));
    let previous = match current {
        // 现在用的是别的提供方：它就是原值。
        Some(Some(value)) if value != PROVIDER => Some(value),
        // 重复绑定（或用户原本就指向同名提供方）：沿用段落里记下的原值。
        _ => recorded.flatten(),
    };
    if previous.as_deref().is_some_and(|value| !simple(value)) {
        return Err(invalid(
            "config.toml 里的 model_provider 取值不是栖木能原样还原的简单名称，请手动绑定。",
        ));
    }
    let line = format!("{PROVIDER_KEY} = \"{PROVIDER}\"");
    match top_level_provider(&lines) {
        Some(index) => lines[index] = line,
        None => {
            let at = root_insert(&lines);
            lines.insert(at, line);
        }
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.extend(
        block(port, key, previous.as_deref())
            .lines()
            .map(str::to_owned),
    );
    Ok(join(&lines, eol))
}

/// 解除绑定：移除栖木段落；顶层 `model_provider` 仍指向栖木时还原原值（原本没有则删掉这一行）。
/// 用户之后手动改过 `model_provider` 的，保留用户的取值。未绑定时原样返回。
pub(crate) fn unbind(text: &str) -> Result<String, PlatformError> {
    let eol = eol_of(text);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let Some(previous) = remove_block(&mut lines)? else {
        return Ok(text.to_owned());
    };
    let restored = previous.map(|value| format!("{PROVIDER_KEY} = \"{value}\""));
    let pointing_here = top_level_provider(&lines)
        .is_some_and(|index| value_of(&lines[index]).as_deref() == Some(PROVIDER));
    match (top_level_provider(&lines), restored) {
        (Some(index), Some(line)) if pointing_here => lines[index] = line,
        (Some(index), None) if pointing_here => {
            lines.remove(index);
        }
        // 顶层的键被手动删了但原值有记录：补回去，不让用户丢了原来的提供方。
        (None, Some(line)) => lines.insert(root_insert(&lines), line),
        _ => {}
    }
    Ok(join(&lines, eol))
}

/// 读出绑定状态与段落里记录的端点。`key` 是当前反代的 Key，只用于比较。
pub(crate) fn inspect(text: &str, key: &str) -> (Status, Endpoint) {
    let lines: Vec<&str> = text.lines().collect();
    let Some(begin) = lines
        .iter()
        .position(|line| line.trim_start().starts_with(BEGIN))
    else {
        return (
            Status::Free,
            Endpoint {
                port: None,
                key_matches: false,
            },
        );
    };
    let Some(end) = lines
        .iter()
        .skip(begin + 1)
        .position(|line| line.trim_start() == END)
        .map(|offset| offset + begin + 1)
    else {
        return (
            Status::Dormant,
            Endpoint {
                port: None,
                key_matches: false,
            },
        );
    };
    let port = lines[begin..=end].iter().find_map(|line| {
        let rest = line.split_once('=')?.1;
        let (_, tail) = rest.split_once("://127.0.0.1:")?;
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    });
    let key_matches = !key.is_empty()
        && lines[begin..=end]
            .iter()
            .any(|line| line.contains(&format!("Bearer {key}\"")));
    let status = if top_level_provider_text(&lines)
        .is_some_and(|line| value_of(line).as_deref() == Some(PROVIDER))
    {
        Status::Bound
    } else {
        Status::Dormant
    };
    (status, Endpoint { port, key_matches })
}

fn top_level_provider_text<'a>(lines: &[&'a str]) -> Option<&'a str> {
    lines
        .iter()
        .take_while(|line| !header(line))
        .find(|line| key_of(line) == Some(PROVIDER_KEY))
        .copied()
}

pub(crate) fn global_config(user: &Path) -> PathBuf {
    user.join(".codex").join("config.toml")
}

/// 某个独立 CLI 配置的 config.toml；配置 ID 不合法时拒绝（不会拼出目录之外的路径）。
pub(crate) fn profile_config(user: &Path, id: &str) -> Result<PathBuf, PlatformError> {
    super::profiles::cli_home(user, id).map(|home| home.join("config.toml"))
}

/// 读出配置文本；文件不存在视为空配置（Codex 还没生成过），过大或不是 UTF-8 时拒绝。
pub(crate) fn read(path: &Path) -> Result<String, PlatformError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(_) => {
            return Err(invalid(
                "无法读取 Codex 的 config.toml，请检查文件是否被占用。",
            ));
        }
    };
    if bytes.len() > LIMIT {
        return Err(invalid("Codex 的 config.toml 大得异常，栖木没有处理它。"));
    }
    String::from_utf8(bytes)
        .map_err(|_| invalid("Codex 的 config.toml 不是 UTF-8 文本，栖木没有处理它。"))
}

fn write(path: &Path, text: &str) -> Result<(), PlatformError> {
    secret::write_with_backup(path, text.as_bytes(), 1)
        .map_err(|_| invalid("无法写入 Codex 的 config.toml；原文件未改动。"))
}

/// 把一份配置绑定到反代；写入前留 `config.toml.1.bak`。
pub(crate) fn apply(path: &Path, port: u16, key: &str) -> Result<(), PlatformError> {
    let text = read(path)?;
    write(path, &bind(&text, port, key)?)
}

/// 解除绑定；本来就没绑定时不写文件。
pub(crate) fn release(path: &Path) -> Result<(), PlatformError> {
    let text = read(path)?;
    let next = unbind(&text)?;
    if next == text {
        return Ok(());
    }
    write(path, &next)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-fixture-local-key";
    const ID: &str = "cdx-0123456789abcdef01234567";

    fn user() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("cadt-bind-{}", std::process::id()))
    }

    fn has_block(text: &str, port: u16, key: &str, previous: Option<&str>) -> bool {
        let recorded = match previous {
            Some(value) => format!("{PREVIOUS} \"{value}\""),
            None => format!("{PREVIOUS} none"),
        };
        text.contains(&format!("base_url = \"http://127.0.0.1:{port}/v1\""))
            && text.contains(&format!("Bearer {key}\""))
            && text.contains(&recorded)
            && text.contains(END)
    }

    #[test]
    fn binding_keeps_everything_else_and_restores_exactly() {
        let original = "# 说明\r\nmodel = \"gpt-5\"\r\nmodel_provider = \"openai\"\r\n\r\n[model_providers.openai]\r\nname = \"OpenAI\"\r\nbase_url = \"https://api.openai.com/v1\"\r\n";
        let bound = bind(original, 8317, KEY).unwrap();
        // CRLF 保持；原内容原封不动地留在前面，只有一行被替换。
        assert!(bound.starts_with("# 说明\r\nmodel = \"gpt-5\"\r\nmodel_provider = \"cadt_perch\"\r\n\r\n[model_providers.openai]\r\nname = \"OpenAI\"\r\nbase_url = \"https://api.openai.com/v1\"\r\n"));
        assert!(has_block(&bound, 8317, KEY, Some("openai")));
        assert_eq!(bound.matches(BEGIN).count(), 1);
        let (status, endpoint) = inspect(&bound, KEY);
        assert_eq!(status, Status::Bound);
        assert!(endpoint.current(8317));
        assert!(!endpoint.current(8318), "端口不同即过期");
        assert!(!inspect(&bound, "sk-other").1.key_matches, "Key 不同即过期");
        assert_eq!(unbind(&bound).unwrap(), original, "解除后逐字节还原");
    }

    #[test]
    fn config_without_provider_gets_one_before_the_first_table() {
        let original = "model = \"gpt-5\"\n\n# 下面是 MCP\n[mcp_servers.docs]\ncommand = \"npx\"\n";
        let bound = bind(original, 8317, KEY).unwrap();
        // 新键插在根表最后一个实值行之后；表头上方的注释与空行留在它下面。
        assert!(
            bound.starts_with(
                "model = \"gpt-5\"\nmodel_provider = \"cadt_perch\"\n\n# 下面是 MCP\n[mcp_servers.docs]\ncommand = \"npx\"\n"
            ),
            "{bound}"
        );
        assert!(has_block(&bound, 8317, KEY, None));
        assert_eq!(unbind(&bound).unwrap(), original);
        // 顶层没有任何键：插在表头之前仍然属于根表。
        let tables_only = "[features]\nweb = true\n";
        let bound = bind(tables_only, 1, KEY).unwrap();
        assert!(bound.starts_with("model_provider = \"cadt_perch\"\n[features]\n"));
        assert_eq!(unbind(&bound).unwrap(), tables_only);
    }

    #[test]
    fn empty_config_and_provider_inside_profile_table() {
        let bound = bind("", 8317, KEY).unwrap();
        assert!(bound.starts_with("model_provider = \"cadt_perch\"\n"));
        assert_eq!(unbind(&bound).unwrap(), "");
        // `[profiles.x]` 里的 model_provider 不是顶层键：不替换，只记为没有原值。
        let original = "model = \"gpt-5\"\n\n[profiles.work]\nmodel_provider = \"openai\"\n";
        let bound = bind(original, 8317, KEY).unwrap();
        assert!(bound.starts_with("model = \"gpt-5\"\nmodel_provider = \"cadt_perch\"\n\n[profiles.work]\nmodel_provider = \"openai\"\n"));
        assert!(has_block(&bound, 8317, KEY, None));
        assert_eq!(unbind(&bound).unwrap(), original);
        assert_eq!(inspect(original, KEY).0, Status::Free);
    }

    #[test]
    fn rebinding_updates_endpoint_and_keeps_the_first_previous() {
        let original = "model_provider = \"openai\"\n";
        let bound = bind(original, 8317, KEY).unwrap();
        let rebound = bind(&bound, 9000, "sk-rotated").unwrap();
        assert!(has_block(&rebound, 9000, "sk-rotated", Some("openai")));
        assert!(!rebound.contains("8317"));
        assert_eq!(rebound.matches(BEGIN).count(), 1);
        assert_eq!(
            inspect(&rebound, "sk-rotated"),
            (
                Status::Bound,
                Endpoint {
                    port: Some(9000),
                    key_matches: true
                }
            )
        );
        assert_eq!(unbind(&rebound).unwrap(), original);
    }

    #[test]
    fn manual_edits_after_binding_are_respected_on_release() {
        let original = "model_provider = \"openai\"\n";
        let bound = bind(original, 8317, KEY).unwrap();
        // 用户把提供方改成别的：段落还在但已不是当前提供方；解除时保留用户的值。
        let switched = bound.replace(
            "model_provider = \"cadt_perch\"",
            "model_provider = \"ollama\"",
        );
        assert_eq!(inspect(&switched, KEY).0, Status::Dormant);
        let released = unbind(&switched).unwrap();
        assert!(released.starts_with("model_provider = \"ollama\"\n"));
        assert!(!released.contains(BEGIN));
        // 用户删掉了顶层的键：原值补回去，避免丢了原来的提供方。
        let removed = bound.replace("model_provider = \"cadt_perch\"\n", "");
        assert_eq!(unbind(&removed).unwrap(), original);
        // 段落残缺时不猜，直接报错，原文件不动。
        let broken = bound.replace(END, "");
        assert!(unbind(&broken).is_err());
        assert!(bind(&broken, 1, KEY).is_err());
    }

    #[test]
    fn refuses_foreign_table_odd_values_and_bad_keys() {
        let foreign = "[model_providers.cadt_perch]\nname = \"x\"\n";
        let error = bind(foreign, 8317, KEY).unwrap_err().to_string();
        assert!(error.contains("不是栖木写入"));
        assert!(
            bind("model_provider = \"a\\\"b\"\n", 8317, KEY).is_err(),
            "带引号的取值不处理"
        );
        assert!(bind("", 8317, "sk-\"x").is_err());
        assert!(bind("", 8317, "").is_err());
        // 单引号字面量是合法 TOML，照样能记下并还原。
        let literal = "model_provider = 'openai'\n";
        let bound = bind(literal, 8317, KEY).unwrap();
        assert!(has_block(&bound, 8317, KEY, Some("openai")));
        assert_eq!(unbind(&bound).unwrap(), "model_provider = \"openai\"\n");
    }

    #[test]
    fn files_round_trip_with_a_backup_and_validated_paths() {
        let user = user();
        let home = super::super::profiles::cli_home(&user, ID).unwrap();
        let path = home.join("config.toml");
        let original = "model_provider = \"openai\"\n";
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(&path, original).unwrap();
        apply(&path, 8317, KEY).unwrap();
        let bound = std::fs::read_to_string(&path).unwrap();
        assert_eq!(inspect(&bound, KEY).0, Status::Bound);
        assert_eq!(
            std::fs::read_to_string(home.join("config.toml.1.bak")).unwrap(),
            original,
            "覆盖前留底"
        );
        release(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        release(&path).unwrap();
        // 不存在的文件：读作空配置，绑定会创建它。
        let fresh = user.join(".codex").join("config.toml");
        assert_eq!(global_config(&user), fresh);
        assert_eq!(read(&fresh).unwrap(), "");
        apply(&fresh, 8317, KEY).unwrap();
        assert_eq!(inspect(&read(&fresh).unwrap(), KEY).0, Status::Bound);
        // 不是 UTF-8 的文件不碰。
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(apply(&path, 8317, KEY).is_err());
        assert!(super::super::profiles::cli_home(&user, "../escape").is_err());
        let _ = std::fs::remove_dir_all(&user);
    }
}
