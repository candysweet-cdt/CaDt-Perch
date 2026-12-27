//! 账号管理：改名、解绑、收录当前登录、冻结 / 解冻、导出 / 导入。
//! 写账号库的操作沿用各平台自己的文件锁；改设置的冻结在主程序运行时直接拒绝——
//! 主程序用内存里的设置，命令行的修改会被它下次保存时覆盖，也不会立即生效。

use std::{io::Read, path::Path};

use crate::app::{
    new_platform,
    state::{LABEL_ERROR, MAX_LABEL_CHARS},
};
use crate::core::{
    model::PlatformId,
    platform::PlatformError,
    secret,
    settings::{self, frozen_account_key},
    single_instance,
};

use super::{
    accounts::{name_of, note_running, platform_by_key, routed},
    args::{self, Flag, Parsed},
    console,
    output::{self, OK, Sink, USAGE},
    query,
};

/// 与主窗口相同的导入文件上限。
const IMPORT_LIMIT: u64 = 4 * 1024 * 1024;
const UNBIND_FACTS: &str = "只移除栖木里的账号快照与备份，客户端不会退出登录。";
const EXPORT_RISK: &str =
    "警告：导出文件是明文 JSON，含登录凭据，拿到文件的人可以直接使用这些账号。";

/// 只带一个平台位置参数的命令取平台。
fn platform_of(parsed: &Parsed, spec: &'static args::Spec, sink: Sink) -> Option<PlatformId> {
    let key = parsed.positional.first()?;
    match platform_by_key(key) {
        Some(platform) => Some(platform),
        None => {
            output::usage_error(sink, spec, &format!("不认识的平台：{key}"));
            None
        }
    }
}

/// 与主窗口同一条别名规则；适配器也会校验，这里先把原因说清楚。
fn validate_label(label: &str) -> Result<&str, &'static str> {
    let label = label.trim();
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
        Err(LABEL_ERROR)
    } else {
        Ok(label)
    }
}

pub(crate) fn rename(sink: Sink, parsed: &Parsed) -> i32 {
    let Some((platform, account)) = query::locate(parsed, &args::ACCOUNT_RENAME, sink) else {
        return USAGE;
    };
    let Some(label) = parsed.positional.get(2).map(String::as_str) else {
        return USAGE;
    };
    let label = match validate_label(label) {
        Ok(label) => label,
        Err(error) => return output::usage_error(sink, &args::ACCOUNT_RENAME, error),
    };
    note_running();
    let id = account.id.clone();
    let result = new_platform(platform).and_then(|mut instance| {
        routed(&settings::load(), platform, &id, || {
            instance.rename(&id, label)
        })
    });
    match result {
        Ok(()) => {
            console::out().write(&format!(
                "已把「{}」改名为「{label}」。\n",
                name_of(&account)
            ));
            OK
        }
        Err(error) => output::fail(sink, &format!("改名未完成：{error}")),
    }
}

pub(crate) fn remove(sink: Sink, parsed: &Parsed) -> i32 {
    let Some((platform, account)) = query::locate(parsed, &args::ACCOUNT_REMOVE, sink) else {
        return USAGE;
    };
    let name = name_of(&account);
    if !parsed.has(Flag::Yes) {
        console::out().write(&format!(
            "{} · 「{name}」\n{UNBIND_FACTS}\n加 --yes 确认解绑。\n",
            platform.key()
        ));
        return OK;
    }
    note_running();
    console::out().write(&format!("{UNBIND_FACTS}\n正在解绑「{name}」…\n"));
    let id = account.id.clone();
    let result = new_platform(platform)
        .and_then(|mut instance| routed(&settings::load(), platform, &id, || instance.remove(&id)));
    match result {
        Ok(()) => {
            console::out().write(&format!("已解绑「{name}」。\n"));
            OK
        }
        Err(error) => output::fail(sink, &format!("解绑未完成：{error}")),
    }
}

/// 把客户端当前登录收录为账号；不对应任何已有账号，因此走默认网络出口。
pub(crate) fn import_current(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(platform) = platform_of(parsed, &args::ACCOUNT_IMPORT_CURRENT, sink) else {
        return USAGE;
    };
    note_running();
    match new_platform(platform).and_then(|mut instance| instance.import_current()) {
        Ok(account) => {
            console::out().write(&format!(
                "{}：已收录当前登录「{}」。\n",
                platform.key(),
                name_of(&account)
            ));
            OK
        }
        Err(error) => output::fail(sink, &format!("没有收录：{error}")),
    }
}

pub(crate) fn freeze(sink: Sink, parsed: &Parsed) -> i32 {
    set_frozen(sink, parsed, true)
}

pub(crate) fn unfreeze(sink: Sink, parsed: &Parsed) -> i32 {
    set_frozen(sink, parsed, false)
}

fn set_frozen(sink: Sink, parsed: &Parsed, frozen: bool) -> i32 {
    let spec = if frozen {
        &args::ACCOUNT_FREEZE
    } else {
        &args::ACCOUNT_UNFREEZE
    };
    let Some((platform, account)) = query::locate(parsed, spec, sink) else {
        return USAGE;
    };
    if single_instance::another_instance_running() {
        return output::fail(
            sink,
            "栖木主程序正在运行：它使用内存里的设置，命令行的修改会被它下次保存时覆盖，也不会立即生效。请先退出主程序再执行。",
        );
    }
    let name = name_of(&account);
    let state = if frozen { "冻结" } else { "未冻结" };
    if settings::is_frozen(&settings::load(), platform, &account.id) == frozen {
        console::out().write(&format!("「{name}」已经处于{state}状态。\n"));
        return OK;
    }
    let key = frozen_account_key(platform, &account.id);
    match settings::update(|settings| {
        if frozen {
            settings.frozen_accounts.insert(key.clone())
        } else {
            settings.frozen_accounts.remove(&key)
        }
    }) {
        Ok(_) => {
            let text = if frozen {
                format!("已冻结「{name}」：跳过自动刷新、自动领取与反代，仍可手动操作。")
            } else {
                format!("已取消冻结「{name}」。")
            };
            console::out().write(&text);
            console::out().write("\n");
            OK
        }
        Err(error) => output::fail(sink, &error.to_string()),
    }
}

pub(crate) fn export(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(platform) = platform_of(parsed, &args::ACCOUNT_EXPORT, sink) else {
        return USAGE;
    };
    let Some(target) = parsed.value(Flag::Out) else {
        return output::usage_error(
            sink,
            &args::ACCOUNT_EXPORT,
            "account export 需要用 --out 指定输出文件。",
        );
    };
    let path = Path::new(target);
    if !parsed.has(Flag::Yes) {
        console::out().write(&format!(
            "将把 {} 的账号库导出到：{target}\n{EXPORT_RISK}\n加 --yes 确认导出。\n",
            platform.key()
        ));
        return OK;
    }
    // 主窗口的保存对话框会询问是否覆盖；命令行里直接拒绝，避免悄悄盖掉已有文件。
    if path.try_exists().unwrap_or(false) {
        return output::fail(
            sink,
            &format!("目标文件已存在，没有覆盖：{target}。请换一个文件名。"),
        );
    }
    note_running();
    output::note(EXPORT_RISK);
    let written = new_platform(platform)
        .and_then(|instance| instance.export_accounts())
        .and_then(|text| {
            secret::write_atomic(path, text.as_bytes()).map_err(|_| {
                PlatformError::Message("无法写入导出文件，请检查路径和磁盘空间。".into())
            })
        });
    match written {
        Ok(()) => {
            console::out().write(&format!(
                "已导出到：{target}\n文件含明文凭据，请妥善保管，用完后及时删除。\n"
            ));
            OK
        }
        Err(error) => output::fail(sink, &format!("导出未完成：{error}")),
    }
}

pub(crate) fn import(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(platform) = platform_of(parsed, &args::ACCOUNT_IMPORT, sink) else {
        return USAGE;
    };
    let Some(source) = parsed.value(Flag::File) else {
        return output::usage_error(
            sink,
            &args::ACCOUNT_IMPORT,
            "account import 需要用 --file 指定导入文件。",
        );
    };
    note_running();
    let imported = read_import_file(Path::new(source)).and_then(|payload| {
        new_platform(platform).and_then(|mut instance| instance.import_accounts(&payload))
    });
    match imported {
        Ok(count) => {
            console::out().write(&format!(
                "{}：已导入，新增或更新 {count} 个账号。\n",
                platform.key()
            ));
            OK
        }
        Err(error) => output::fail(sink, &format!("导入未完成：{error}")),
    }
}

/// 读取导入文件：上限与主窗口相同，并且必须是 UTF-8 文本。
fn read_import_file(path: &Path) -> Result<String, PlatformError> {
    let unreadable = || PlatformError::Message("无法读取导入文件，请检查路径与权限。".into());
    let file = std::fs::File::open(path).map_err(|_| unreadable())?;
    let mut bytes = Vec::new();
    file.take(IMPORT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > IMPORT_LIMIT {
        return Err(PlatformError::Message("导入文件超过 4 MB 上限。".into()));
    }
    String::from_utf8(bytes).map_err(|_| PlatformError::Message("导入文件不是 UTF-8 文本。".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("cadt-perch-account-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn label_follows_the_main_window_rule() {
        assert_eq!(validate_label("  公司账号 "), Ok("公司账号"));
        assert_eq!(validate_label("   "), Err(LABEL_ERROR));
        assert_eq!(validate_label(""), Err(LABEL_ERROR));
        assert_eq!(
            validate_label(&"长".repeat(MAX_LABEL_CHARS + 1)),
            Err(LABEL_ERROR)
        );
        assert!(validate_label(&"长".repeat(MAX_LABEL_CHARS)).is_ok());
    }

    #[test]
    fn import_file_is_read_as_utf8_with_a_size_limit() {
        let scratch = Scratch::new("import");
        let path = scratch.0.join("accounts.json");
        assert!(read_import_file(&path).is_err(), "文件不存在");
        std::fs::write(&path, "[]".as_bytes()).unwrap();
        assert_eq!(read_import_file(&path).unwrap(), "[]");
        std::fs::write(&path, [0xFF, 0xFE, b'[']).unwrap();
        assert!(
            read_import_file(&path)
                .unwrap_err()
                .to_string()
                .contains("UTF-8")
        );
        let big = vec![b' '; IMPORT_LIMIT as usize + 1];
        std::fs::write(&path, big).unwrap();
        assert!(
            read_import_file(&path)
                .unwrap_err()
                .to_string()
                .contains("4 MB")
        );
    }
}
