//! 切换账号：默认要求客户端已经退出；`--close` 先关闭正在运行的客户端再切换，
//! 对应主窗口的「关闭并切换」。命令行与终端界面共用同一个执行入口。

use crate::app::new_platform;
use crate::core::{model::PlatformId, platform::PlatformError, settings};

use super::{
    accounts::{find, load, name_of, next_account, note_running, platform_by_key, routed},
    args::{self, Flag, Parsed},
    console,
    output::{self, OK, Sink},
};

/// 执行切换；失败时返回给用户看的说明。
/// `retry` 是“客户端还在运行、又没有要求关闭”时追加的下一步，命令行与终端界面各自措辞。
pub(crate) fn perform(
    platform: PlatformId,
    account_id: &str,
    close: bool,
    retry: &str,
) -> Result<(), String> {
    let mut instance = new_platform(platform).map_err(|error| error.to_string())?;
    let result = routed(&settings::load(), platform, account_id, || {
        if close {
            instance.close_and_switch(account_id)
        } else {
            instance.switch(account_id)
        }
    });
    result.map_err(|error| {
        // 客户端还在运行是切换被拒最常见的原因；给出下一步，而不是让用户去猜。
        let running = instance
            .detect()
            .map(|found| found.running)
            .unwrap_or(false);
        failure_text(error, close, running, retry)
    })
}

fn failure_text(error: PlatformError, close: bool, running: bool, retry: &str) -> String {
    // 适配器用 Unavailable 表示“这个平台不支持该操作”，而不是临时的接口故障。
    let text = match error {
        PlatformError::Unavailable if close => {
            "这个平台不支持关闭并切换：请先手动退出客户端，再去掉 --close 重试。".to_owned()
        }
        PlatformError::Unavailable => {
            "这个平台暂不支持在栖木里切换账号，请在官方客户端里切换。".to_owned()
        }
        error => format!("切换未完成：{error}"),
    };
    if running && !close {
        format!("{text}\n{retry}")
    } else {
        text
    }
}

const RETRY_HINT: &str = "客户端正在运行：加 --close 可关闭并切换，或先手动退出后重试。";

pub(crate) fn run(sink: Sink, parsed: &Parsed) -> i32 {
    let Some(key) = parsed.positional.first() else {
        return output::usage_error(sink, &args::SWITCH, "switch 需要指定平台");
    };
    let Some(platform) = platform_by_key(key) else {
        return output::usage_error(sink, &args::SWITCH, &format!("不认识的平台：{key}"));
    };
    let next = parsed.has(Flag::Next);
    if next && parsed.positional.len() > 1 {
        return output::usage_error(
            sink,
            &args::SWITCH,
            "--next 会自动选取下一个账号，不需要再指定账号。",
        );
    }
    note_running();
    let accounts = match load(platform) {
        Ok(accounts) => accounts,
        Err(error) => return output::fail(sink, &error),
    };
    let account = if next {
        match next_account(&accounts).and_then(|index| accounts.get(index)) {
            Some(account) => account.clone(),
            None => {
                return output::fail(
                    sink,
                    &format!("{} 只有一个账号，没有可轮换的目标。", platform.key()),
                );
            }
        }
    } else {
        let Some(query) = parsed.positional.get(1) else {
            return output::usage_error(
                sink,
                &args::SWITCH,
                "switch 需要指定账号：switch <平台> <别名或序号>，或用 --next",
            );
        };
        match find(&accounts, query) {
            Ok(account) => account.clone(),
            Err(message) => return output::usage_error(sink, &args::SWITCH, &message),
        }
    };
    let close = parsed.has(Flag::Close);
    output::note(&format!(
        "正在为「{}」切换并启动，请先确认客户端里已保存工作。{}",
        name_of(&account),
        if close {
            "会先关闭正在运行的客户端。"
        } else {
            ""
        }
    ));
    match perform(platform, &account.id, close, RETRY_HINT) {
        Ok(()) => {
            console::out().write("已请求启动客户端，请在客户端核对登录。\n");
            OK
        }
        Err(message) => output::fail(sink, &message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_text_explains_unsupported_and_running_client() {
        assert_eq!(
            failure_text(PlatformError::Unavailable, true, true, "重试提示"),
            "这个平台不支持关闭并切换：请先手动退出客户端，再去掉 --close 重试。"
        );
        assert_eq!(
            failure_text(PlatformError::Unavailable, false, false, "重试提示"),
            "这个平台暂不支持在栖木里切换账号，请在官方客户端里切换。"
        );
        // 只有“没要求关闭、而客户端确实在运行”时才追加下一步。
        let refused = PlatformError::Message("ZCode 正在运行。".to_owned());
        assert_eq!(
            failure_text(refused.clone(), false, true, "加 --close"),
            "切换未完成：ZCode 正在运行。\n加 --close"
        );
        assert_eq!(
            failure_text(refused.clone(), false, false, "加 --close"),
            "切换未完成：ZCode 正在运行。"
        );
        assert_eq!(
            failure_text(refused, true, true, "加 --close"),
            "切换未完成：ZCode 正在运行。"
        );
    }
}
