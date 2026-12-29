//! 命令行共用的账号定位与小工具：平台查找、桌面账号过滤、按别名或序号定位、
//! 冻结判断、逐账号网络出口，以及“主程序正在运行”的提示。

use crate::app::{PLATFORMS, new_platform};
use crate::core::{
    http,
    model::{Account, AccountSource, PlatformId, detail_text},
    settings::{self, Settings},
    single_instance,
};

use super::{
    args::{Flag, Parsed},
    output::note,
};

pub(crate) fn platform_by_key(text: &str) -> Option<PlatformId> {
    PLATFORMS.iter().copied().find(|id| id.key() == text)
}

/// 要处理的平台：指定了一个就只有它，否则是全部。
pub(crate) fn targets(parsed: &Parsed) -> Result<Vec<PlatformId>, String> {
    match parsed.value(Flag::Platform) {
        Some(key) => platform_by_key(key)
            .map(|id| vec![id])
            .ok_or_else(|| format!("不认识的平台：{key}")),
        None => Ok(PLATFORMS.to_vec()),
    }
}

/// 只处理客户端登录账号；CLI 独立配置的登录留在官方终端里，栖木不读取。
pub(crate) fn desktop(accounts: Vec<Account>) -> Vec<Account> {
    accounts
        .into_iter()
        .filter(|account| account.source == AccountSource::Desktop)
        .collect()
}

/// 按序号（list 的输出顺序）、别名全称或唯一前缀找账号。
pub(crate) fn find<'a>(accounts: &'a [Account], query: &str) -> Result<&'a Account, String> {
    if let Ok(number) = query.parse::<usize>()
        && number >= 1
    {
        return accounts
            .get(number - 1)
            .ok_or_else(|| format!("序号超出范围：{number}"));
    }
    let lower = query.trim().to_lowercase();
    let matches: Vec<&Account> = accounts
        .iter()
        .filter(|account| account.label.trim().to_lowercase() == lower)
        .collect();
    if let [only] = matches.as_slice() {
        return Ok(only);
    }
    let prefixes: Vec<&Account> = accounts
        .iter()
        .filter(|account| account.label.trim().to_lowercase().starts_with(&lower))
        .collect();
    match prefixes.as_slice() {
        [only] => Ok(only),
        [] => Err(format!("找不到别名是「{query}」或以它开头的账号")),
        _ => Err(format!(
            "有多个账号的别名是「{query}」或以它开头，请改用序号"
        )),
    }
}

/// 读取一个平台的桌面账号；失败时给出给用户看的短句。
pub(crate) fn load(platform: PlatformId) -> Result<Vec<Account>, String> {
    new_platform(platform)
        .and_then(|instance| instance.accounts())
        .map(desktop)
        .map_err(|error| error.to_string())
}

/// 按别名或序号定位一个桌面账号。
pub(crate) fn resolve(platform: PlatformId, query: &str) -> Result<Account, String> {
    find(&load(platform)?, query).cloned()
}

/// 消息里指代一个账号：优先别名，没有别名时用按设置脱敏的联系方式。
pub(crate) fn name_of(account: &Account) -> String {
    let label = account.label.trim();
    if label.is_empty() {
        detail_text(&account.detail, settings::load().mask_contacts)
    } else {
        label.to_owned()
    }
}

/// `--next` 的目标：当前账号之后的下一个，到末尾回到第一个；只有一个账号时没有目标。
/// 没有账号标记为当前时从第一个往后数。
pub(crate) fn next_account(accounts: &[Account]) -> Option<usize> {
    if accounts.len() < 2 {
        return None;
    }
    let current = accounts
        .iter()
        .position(|account| account.current)
        .unwrap_or(0);
    Some((current + 1) % accounts.len())
}

/// 主程序在运行时提示一次：它内存里的状态不会自动跟着命令行的写入变化。
pub(crate) fn note_running() {
    if single_instance::another_instance_running() {
        note(
            "提示：栖木主程序正在运行。命令行与主程序之间只有各平台自己的文件锁，写操作完成后请在主窗口刷新。",
        );
    }
}

/// 按账号配置的网络出口执行一次平台调用，与主窗口执行每条命令时的包装相同；
/// 漏掉它，单独设了“跟随系统代理”的账号在命令行里会连不上或走错出口。
pub(crate) fn routed<T>(
    settings: &Settings,
    platform: PlatformId,
    account_id: &str,
    run: impl FnOnce() -> T,
) -> T {
    let route = settings
        .account_proxy
        .get(&settings::account_proxy_key(platform, account_id))
        .copied()
        .unwrap_or_else(|| settings::default_proxy_route(platform));
    http::with_proxy_route(route, run)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(label: &str, current: bool) -> Account {
        Account {
            id: label.to_lowercase(),
            label: label.into(),
            detail: String::new(),
            current,
            last_started_at: None,
            source: AccountSource::Desktop,
            auth_platform: None,
        }
    }

    #[test]
    fn find_accepts_index_exact_name_and_unique_prefix() {
        let accounts = vec![
            account("工作", false),
            account("备用", false),
            account("测试", false),
        ];
        assert_eq!(find(&accounts, "2").unwrap().label, "备用");
        assert_eq!(find(&accounts, "测试").unwrap().label, "测试");
        assert_eq!(find(&accounts, "备").unwrap().label, "备用");
        // 大小写不敏感；前缀不唯一、序号越界与找不到都给出原因。
        let mixed = vec![
            account("Alpha", false),
            account("ALPs", false),
            account("alpine", false),
        ];
        assert_eq!(find(&mixed, "alpha").unwrap().label, "Alpha");
        assert!(find(&mixed, "al").unwrap_err().contains("改用序号"));
        assert!(find(&accounts, "9").unwrap_err().contains("超出范围"));
        assert!(find(&accounts, "没有").unwrap_err().contains("找不到"));
        // 别名重复时全称也不唯一，同样要改用序号。
        let twins = vec![account("甲", false), account("甲", false)];
        assert!(find(&twins, "甲").unwrap_err().contains("改用序号"));
    }

    #[test]
    fn next_account_wraps_and_needs_two_accounts() {
        let accounts = vec![
            account("甲", false),
            account("乙", true),
            account("丙", false),
        ];
        assert_eq!(next_account(&accounts), Some(2));
        assert_eq!(
            next_account(&accounts[..2]),
            Some(0),
            "末尾的当前账号轮换回第一个"
        );
        assert_eq!(
            next_account(&accounts[1..]),
            Some(1),
            "当前账号在开头时轮到下一个"
        );
        let rotated = vec![
            account("甲", false),
            account("乙", false),
            account("丙", true),
        ];
        assert_eq!(
            next_account(&rotated),
            Some(0),
            "末尾的当前账号轮换回第一个"
        );
        // 没有当前标记时从第一个往后数；只有一个账号时没有目标。
        assert_eq!(next_account(&accounts[..1]), None);
        assert_eq!(next_account(&[]), None);
        assert_eq!(
            next_account(&[account("甲", false), account("乙", false)]),
            Some(1)
        );
    }

    #[test]
    fn platform_keys_cover_every_registered_platform() {
        for id in PLATFORMS {
            assert_eq!(platform_by_key(id.key()), Some(id));
        }
        assert_eq!(platform_by_key("nope"), None);
    }
}
