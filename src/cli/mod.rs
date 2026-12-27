//! 命令行入口：list / status / claim / switch / detect / usage / history / account / tui 与 `--tray`。
//! 子命令直接调用各平台适配器（沿用它们自己的文件锁），不启动界面，也不经过单实例判断。

mod account;
mod accounts;
mod args;
mod claim;
mod console;
mod help;
mod json;
mod output;
mod parallel;
mod query;
mod report;
mod switch;
mod tui;

use crate::app::PLATFORMS;
use crate::core::{autostart::TRAY_ARG, model, settings};
use args::Parsed;
use output::{OK, Sink};

/// 解析命令行后的去向。
pub(crate) enum Outcome {
    /// 启动界面；`hidden` 表示以 `--tray` 启动，窗口先不显示。
    Gui { hidden: bool },
    /// 子命令已执行完毕，以给定退出码结束进程。
    Exit(i32),
}

pub(crate) fn run(args: impl IntoIterator<Item = String>) -> Outcome {
    let mut args: Vec<String> = args.into_iter().collect();
    let hidden = args.iter().any(|arg| arg == TRAY_ARG);
    // `--json` 是全局选项，写在子命令前后都算。
    let json = args.iter().any(|arg| arg == "--json");
    args.retain(|arg| arg != TRAY_ARG && arg != "--json");
    let Some(command) = args.first().cloned() else {
        return Outcome::Gui { hidden };
    };
    // 有子命令就要往终端输出：先接入父控制台，再取标准句柄。
    console::attach();
    // 与主窗口同一口径：先按设置初始化脱敏开关，再读取任何账号。
    model::set_masking(settings::load().mask_contacts);
    let sink = if json { Sink::Json } else { Sink::Text };
    Outcome::Exit(dispatch(sink, &command, &args))
}

/// 总览用法；平台取值由 `PLATFORMS` 生成，不会随新增平台过期。
fn overview() -> String {
    help::overview(&PLATFORMS.iter().map(|id| id.key()).collect::<Vec<_>>())
}

fn show_help(sink: Sink, name: &str) -> i32 {
    let name = if name == "ls" { "list" } else { name };
    match args::spec(name) {
        Some(spec) => {
            console::out().write(&help::usage(spec));
            OK
        }
        None => output::overview_error(sink, &format!("没有这个子命令：{name}"), &overview()),
    }
}

fn dispatch(sink: Sink, command: &str, args: &[String]) -> i32 {
    let tail = &args[1..];
    match command {
        "--help" | "-h" | "help" if tail.is_empty() => {
            console::out().write(&overview());
            OK
        }
        "--version" | "-V" if tail.is_empty() => {
            console::out().write(&format!("CaDt-Perch {}\n", env!("CARGO_PKG_VERSION")));
            OK
        }
        "help" => match tail.first().map(String::as_str) {
            Some(name) if tail.len() == 1 => show_help(sink, name),
            _ => output::overview_error(
                sink,
                "用法：help <子命令>，一次只查看一个子命令。",
                &overview(),
            ),
        },
        "--version" | "-V" | "--help" | "-h" => {
            output::overview_error(sink, &format!("{command} 不接受多余的参数。"), &overview())
        }
        other if other.starts_with('-') => {
            output::overview_error(sink, &format!("不认识的参数：{other}"), &overview())
        }
        "account" => account(sink, args),
        "list" | "ls" => with(sink, &args::LIST, tail, query::list),
        "status" => with(sink, &args::STATUS, tail, query::status),
        "claim" => with(sink, &args::CLAIM, tail, claim::run),
        "switch" => with(sink, &args::SWITCH, tail, switch::run),
        "detect" => with(sink, &args::DETECT, tail, query::detect),
        "usage" => with(sink, &args::USAGE, tail, report::usage),
        "history" => with(sink, &args::HISTORY, tail, report::history),
        "tui" => with(sink, &args::TUI, tail, tui::run),
        other => output::overview_error(sink, &format!("不认识的子命令：{other}"), &overview()),
    }
}

/// 解析成功才执行子命令；不支持 `--json`、解析失败、请求用法都在这里收尾。
fn with(
    sink: Sink,
    spec: &'static args::Spec,
    tail: &[String],
    run: impl FnOnce(Sink, &Parsed) -> i32,
) -> i32 {
    if sink == Sink::Json && !spec.json {
        return output::usage_error(sink, spec, &format!("{} 不支持 --json。", spec.name));
    }
    let parsed = match args::parse(spec, tail) {
        Ok(parsed) => parsed,
        Err(message) => return output::usage_error(sink, spec, &message),
    };
    if parsed.help {
        console::out().write(&help::usage(spec));
        return OK;
    }
    run(sink, &parsed)
}

/// `account <动作>`：动作决定规格，规格再决定参数与执行哪个函数。
fn account(sink: Sink, args: &[String]) -> i32 {
    let usage = help::group_usage("account");
    let Some(action) = args.get(1) else {
        return output::overview_error(sink, "account 需要指定动作。", &usage);
    };
    let Some(spec) = args::spec(&format!("account {action}")) else {
        return output::overview_error(sink, &format!("account 没有这个动作：{action}"), &usage);
    };
    with(sink, spec, &args[2..], |sink, parsed| match spec.name {
        "account rename" => account::rename(sink, parsed),
        "account remove" => account::remove(sink, parsed),
        "account import-current" => account::import_current(sink, parsed),
        "account freeze" => account::freeze(sink, parsed),
        "account unfreeze" => account::unfreeze(sink, parsed),
        "account export" => account::export(sink, parsed),
        _ => account::import(sink, parsed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_lists_every_registered_platform_once() {
        let text = overview();
        // 平台取值按注册顺序逐个列出，不多不少。
        let listed = text
            .lines()
            .find(|line| line.starts_with("平台取值："))
            .map(|line| line.trim_start_matches("平台取值："))
            .unwrap_or_default();
        assert_eq!(
            listed.split(' ').collect::<Vec<_>>(),
            PLATFORMS.iter().map(|id| id.key()).collect::<Vec<_>>(),
            "{text}"
        );
        // 每个子命令都出现在总览里。
        for spec in args::SPECS {
            assert!(text.contains(spec.name), "{}", spec.name);
        }
        // 放得下的签名与说明同一行；过长的签名把说明换到下一行。
        assert!(
            text.contains(&format!(
                "\n  {} 列出已保存的账号",
                help::pad_to("list [--platform <平台>]", 46)
            )),
            "{text}"
        );
        assert!(
            text.contains("\n  switch [--close] [--next] <平台> [<别名或序号>]\n"),
            "{text}"
        );
    }
}
