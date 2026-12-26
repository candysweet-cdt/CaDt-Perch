//! 命令行子命令：list / status / claim / switch / tui。直接调用平台适配器并输出纯文本。
//! 与主程序之间只有各平台自己的文件锁；主程序在运行时会先给出提示。

use super::console;
use crate::{
    app::{PLATFORMS, new_platform},
    core::{
        model::{
            Account, AccountSource, CheckinState, ClaimOutcome, CreditsState, PlatformId,
            detail_text,
        },
        settings, single_instance,
    },
};

const USAGE: &str = "用法：
  cadt-perch list   [--platform <平台>]        列出已保存的账号
  cadt-perch status [--platform <平台>]        查询各账号的额度与签到状态
  cadt-perch claim  [--platform <平台>] --all  领取今日积分 / 签到
  cadt-perch switch <平台> <别名或序号>          切换并启动客户端
  cadt-perch tui                               简易终端界面（方向键选择，Enter 切换）
平台取值：workbuddy-cn workbuddy-intl zcode-cn qoder-cn qoder-intl minimax-cn minimax-intl antigravity-intl codex-intl claude-intl";

/// 解析后的参数。
struct Options {
    platform: Option<PlatformId>,
    all: bool,
    positional: Vec<String>,
}

fn platform_by_key(text: &str) -> Option<PlatformId> {
    PLATFORMS.iter().copied().find(|id| id.key() == text)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        platform: None,
        all: false,
        positional: Vec::new(),
    };
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--platform" | "-p" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--platform 后面要跟平台名".to_owned())?;
                options.platform =
                    Some(platform_by_key(value).ok_or_else(|| format!("不认识的平台：{value}"))?);
            }
            "--all" | "-a" => options.all = true,
            other => options.positional.push(other.to_owned()),
        }
        index += 1;
    }
    Ok(options)
}

fn targets(options: &Options) -> Vec<PlatformId> {
    options
        .platform
        .map(|id| vec![id])
        .unwrap_or_else(|| PLATFORMS.to_vec())
}

/// 只处理客户端登录账号；CLI 独立配置的登录留在官方终端里，栖木不读取。
fn desktop(accounts: Vec<Account>) -> Vec<Account> {
    accounts
        .into_iter()
        .filter(|account| account.source == AccountSource::Desktop)
        .collect()
}

fn note_running(running: bool) {
    if running {
        console::out().write("提示：栖木主程序正在运行。命令行与主程序之间只有各平台自己的文件锁，写操作完成后请在主窗口刷新。\n");
    }
}

fn list(options: &Options) -> i32 {
    let settings = settings::load();
    let mask = settings.mask_contacts;
    let frozen = settings.frozen_accounts;
    let out = console::out();
    let mut any = false;
    for id in targets(options) {
        match new_platform(id).and_then(|platform| platform.accounts()) {
            Ok(accounts) if !accounts.is_empty() => {
                any = true;
                for (index, account) in desktop(accounts).into_iter().enumerate() {
                    let current = if account.current { " [当前]" } else { "" };
                    let frozen = if frozen.contains(&settings::frozen_account_key(id, &account.id))
                    {
                        " [已冻结]"
                    } else {
                        ""
                    };
                    let detail = detail_text(&account.detail, mask);
                    let detail = if detail.is_empty() {
                        String::new()
                    } else {
                        format!("  {detail}")
                    };
                    out.write(&format!(
                        "{:<14} {:>2}. {}{current}{frozen}{detail}\n",
                        id.key(),
                        index + 1,
                        account.label
                    ));
                }
            }
            Ok(_) => out.write(&format!("{:<14} 没有已保存的桌面账号\n", id.key())),
            Err(error) => out.write(&format!("{:<14} 读取失败：{error}\n", id.key())),
        }
    }
    i32::from(!any)
}

fn status(options: &Options, running: bool) -> i32 {
    let out = console::out();
    note_running(running);
    let frozen = settings::load().frozen_accounts;
    let mut failed = false;
    for id in targets(options) {
        let mut platform = match new_platform(id) {
            Ok(platform) => platform,
            Err(error) => {
                out.write(&format!("{}：{error}\n", id.key()));
                failed = true;
                continue;
            }
        };
        let accounts = match platform.accounts() {
            Ok(accounts) => accounts,
            Err(error) => {
                out.write(&format!("{}：{error}\n", id.key()));
                failed = true;
                continue;
            }
        };
        for account in desktop(accounts) {
            let credits = match platform.refresh_credits(&account.id) {
                Ok(CreditsState::Usage(usage)) => usage.lines.join("；"),
                Ok(CreditsState::Ready(credits)) if credits.unlimited => "积分不限量".to_owned(),
                Ok(CreditsState::Ready(credits)) => format!("积分 {:.2}", credits.total),
                Ok(CreditsState::NeedsLogin) => "需重新登录".to_owned(),
                Ok(CreditsState::Pending(_)) => "待生效".to_owned(),
                Ok(_) => "暂不可用".to_owned(),
                Err(error) => {
                    failed = true;
                    format!("额度查询失败：{error}")
                }
            };
            let checkin = match platform.refresh_checkin(&account.id) {
                Ok(CheckinState::Available) => "可领取",
                Ok(CheckinState::Claimed) => "已领取",
                Ok(CheckinState::Unavailable) => "暂不可用",
                Ok(CheckinState::Unknown) => "未查询",
                Err(_) => "查询失败",
            };
            let frozen_mark = if frozen.contains(&settings::frozen_account_key(id, &account.id)) {
                " [已冻结]"
            } else {
                ""
            };
            out.write(&format!(
                "{} · {}：{credits}；今日签到：{checkin}{frozen_mark}\n",
                id.key(),
                account.label
            ));
        }
    }
    i32::from(failed)
}

fn claimable(options: &Options) -> Vec<(PlatformId, Account)> {
    let mut found = Vec::new();
    for id in targets(options) {
        let Ok(mut platform) = new_platform(id) else {
            continue;
        };
        let Ok(accounts) = platform.accounts() else {
            continue;
        };
        for account in desktop(accounts) {
            if matches!(
                platform.refresh_checkin(&account.id),
                Ok(CheckinState::Available)
            ) {
                found.push((id, account));
            }
        }
    }
    found
}

fn claim(options: &Options, running: bool) -> i32 {
    let out = console::out();
    note_running(running);
    let candidates = claimable(options);
    if candidates.is_empty() {
        out.write("当前没有可领取的账号。\n");
        return 0;
    }
    if !options.all {
        for (id, account) in &candidates {
            out.write(&format!("{} · {} 可领取\n", id.key(), account.label));
        }
        out.write("加 --all 执行领取。ZCode 的活动套餐带验证码，请在主窗口领取。\n");
        return 0;
    }
    let mut failed = false;
    for (id, account) in candidates {
        let outcome = new_platform(id)
            .map_err(|error| error.to_string())
            .and_then(|mut platform| {
                platform
                    .claim_daily(&account.id)
                    .map_err(|error| error.to_string())
            });
        let text = match outcome {
            Ok(ClaimOutcome::Claimed) => "已领取".to_owned(),
            Ok(ClaimOutcome::AlreadyClaimed) => "今日已领取".to_owned(),
            Ok(ClaimOutcome::NotAvailable) => "当前没有可领取的积分".to_owned(),
            Err(error) => {
                failed = true;
                format!("领取未完成：{error}")
            }
        };
        out.write(&format!("{} · {}：{text}\n", id.key(), account.label));
    }
    i32::from(failed)
}

/// 按序号（list 的输出顺序）、别名全称或唯一前缀找账号。
fn find<'a>(accounts: &'a [Account], query: &str) -> Result<&'a Account, String> {
    if let Ok(number) = query.parse::<usize>()
        && number >= 1
    {
        return accounts
            .get(number - 1)
            .ok_or_else(|| format!("序号超出范围：{number}"));
    }
    let lower = query.to_lowercase();
    let matches: Vec<&Account> = accounts
        .iter()
        .filter(|account| account.label.to_lowercase() == lower)
        .collect();
    if let [only] = matches.as_slice() {
        return Ok(only);
    }
    let prefixes: Vec<&Account> = accounts
        .iter()
        .filter(|account| account.label.to_lowercase().starts_with(&lower))
        .collect();
    match prefixes.as_slice() {
        [only] => Ok(only),
        [] => Err(format!("找不到别名以「{query}」开头的账号")),
        _ => Err(format!(
            "有多个账号的别名以「{query}」开头，请写全称或用序号"
        )),
    }
}

fn switch(options: &Options, running: bool) -> i32 {
    let out = console::out();
    note_running(running);
    let [key, query] = options.positional.as_slice() else {
        out.write(&format!("switch 需要指定平台与账号。\n{USAGE}\n"));
        return 2;
    };
    let Some(id) = platform_by_key(key) else {
        out.write(&format!("不认识的平台：{key}\n{USAGE}\n"));
        return 2;
    };
    let mut platform = match new_platform(id) {
        Ok(platform) => platform,
        Err(error) => {
            out.write(&format!("{error}\n"));
            return 1;
        }
    };
    let accounts = match platform.accounts() {
        Ok(accounts) => accounts,
        Err(error) => {
            out.write(&format!("{error}\n"));
            return 1;
        }
    };
    let accounts = desktop(accounts);
    let account = match find(&accounts, query) {
        Ok(account) => account,
        Err(error) => {
            out.write(&format!("{error}\n"));
            return 2;
        }
    };
    out.write(&format!(
        "正在为「{}」切换并启动，请先确认客户端里已保存工作。\n",
        account.label
    ));
    match platform.switch(&account.id) {
        Ok(()) => {
            out.write("已请求启动客户端，请在客户端核对登录。\n");
            0
        }
        Err(error) => {
            out.write(&format!("切换未完成：{error}\n"));
            1
        }
    }
}

/// 执行一个子命令并返回退出码：0 成功，1 有操作失败，2 用法错误。
pub(super) fn execute(args: &[String]) -> i32 {
    let command = args.first().map(String::as_str).unwrap_or_default();
    let options = match parse(args) {
        Ok(options) => options,
        Err(error) => {
            console::out().write(&format!("{error}\n{USAGE}\n"));
            return 2;
        }
    };
    let running = single_instance::another_instance_running();
    match command {
        "list" | "ls" => list(&options),
        "status" => status(&options, running),
        "claim" => claim(&options, running),
        "switch" => switch(&options, running),
        "tui" => super::tui::run(),
        other => {
            console::out().write(&format!("不认识的子命令：{other}\n{USAGE}\n"));
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(label: &str) -> Account {
        Account {
            id: label.to_lowercase(),
            label: label.into(),
            detail: String::new(),
            current: false,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    #[test]
    fn find_accepts_index_exact_name_and_unique_prefix() {
        let accounts = vec![account("工作"), account("备用"), account("测试")];
        assert_eq!(find(&accounts, "2").unwrap().label, "备用");
        assert_eq!(find(&accounts, "测试").unwrap().label, "测试");
        assert_eq!(find(&accounts, "备").unwrap().label, "备用");
        // 大小写不敏感；前缀不唯一、序号越界与找不到都给出原因。
        let mixed = vec![account("Alpha"), account("ALPs"), account("alpine")];
        assert_eq!(find(&mixed, "alpha").unwrap().label, "Alpha");
        assert!(find(&mixed, "al").unwrap_err().contains("多个"));
        assert!(find(&accounts, "9").unwrap_err().contains("超出范围"));
        assert!(find(&accounts, "没有").unwrap_err().contains("找不到"));
    }

    #[test]
    fn options_parse_platform_and_flags() {
        let args = ["claim", "--platform", "zcode-cn", "--all"].map(str::to_owned);
        let options = parse(&args).unwrap();
        assert_eq!(options.platform.map(PlatformId::key), Some("zcode-cn"));
        assert!(options.all);
        assert!(options.positional.is_empty());
        let bad = ["list", "--platform"].map(str::to_owned);
        assert!(parse(&bad).is_err());
        let bad = ["list", "--platform", "nope"].map(str::to_owned);
        assert!(parse(&bad).is_err());
        let two = ["switch", "codex-intl", "2"].map(str::to_owned);
        assert_eq!(parse(&two).unwrap().positional.len(), 2);
    }
}
