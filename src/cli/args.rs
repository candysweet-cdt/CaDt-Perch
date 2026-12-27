//! 命令行参数的严格解析。每个子命令声明自己接受的选项与位置参数；
//! 不认识的选项、重复的选项、多余的位置参数都报错而不是悄悄忽略——
//! 拼错的 `--al` 如果被当成普通参数，批量领取就会无声地变成预演。

/// 子命令接受的一个选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flag {
    Platform,
    All,
    Close,
    Next,
    Yes,
    Out,
    File,
    Top,
    Days,
}

impl Flag {
    /// 长选项与短选项。
    fn names(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Platform => ("--platform", Some("-p")),
            Self::All => ("--all", Some("-a")),
            Self::Close => ("--close", None),
            Self::Next => ("--next", None),
            Self::Yes => ("--yes", Some("-y")),
            Self::Out => ("--out", None),
            Self::File => ("--file", None),
            Self::Top => ("--top", None),
            Self::Days => ("--days", None),
        }
    }

    pub(crate) fn long(self) -> &'static str {
        self.names().0
    }

    /// 需要跟一个值时返回值的说明（如“平台”“文件”）。
    fn value_name(self) -> Option<&'static str> {
        match self {
            Self::Platform => Some("平台"),
            Self::Out | Self::File => Some("文件"),
            Self::Top => Some("数量"),
            Self::Days => Some("天数"),
            _ => None,
        }
    }
}

/// 一个子命令（或 `account` 下的动作）的参数规格。
#[derive(Debug)]
pub(crate) struct Spec {
    /// 用法里的完整名字，如 `account rename`。
    pub name: &'static str,
    /// 用法里的一行说明。
    pub summary: &'static str,
    pub flags: &'static [Flag],
    /// 位置参数：(名字, 是否必需)。可选的位置参数排在必需的后面。
    pub positional: &'static [(&'static str, bool)],
    /// 是否支持全局选项 `--json`：只有不改变任何状态的查询类子命令支持。
    pub json: bool,
}

const PLATFORM: (&str, bool) = ("<平台>", true);
const ACCOUNT: (&str, bool) = ("<别名或序号>", true);
const JUST_PLATFORM: &[(&str, bool)] = &[PLATFORM];
const PLATFORM_AND_ACCOUNT: &[(&str, bool)] = &[PLATFORM, ACCOUNT];

/// 只读查询类：不改变任何账号或设置。
pub(crate) static LIST: Spec = Spec {
    name: "list",
    summary: "列出已保存的账号（别名、当前使用标记、已冻结）",
    flags: &[Flag::Platform],
    positional: &[],
    json: true,
};
pub(crate) static STATUS: Spec = Spec {
    name: "status",
    summary: "查询额度、今日签到与可领的活动套餐",
    flags: &[Flag::Platform],
    positional: &[],
    json: true,
};
pub(crate) static CLAIM: Spec = Spec {
    name: "claim",
    summary: "领取今日积分 / 签到；不带 --all 只列出可领取的账号",
    flags: &[Flag::Platform, Flag::All],
    positional: &[("<平台>", false), ("<别名或序号>", false)],
    json: false,
};
pub(crate) static SWITCH: Spec = Spec {
    name: "switch",
    summary: "切换并启动客户端；--close 先关闭正在运行的客户端，--next 轮换到下一个账号",
    flags: &[Flag::Close, Flag::Next],
    positional: &[PLATFORM, ("<别名或序号>", false)],
    json: false,
};
pub(crate) static DETECT: Spec = Spec {
    name: "detect",
    summary: "查看客户端是否安装、版本与是否在运行",
    flags: &[Flag::Platform],
    positional: &[],
    json: true,
};
pub(crate) static USAGE: Spec = Spec {
    name: "usage",
    summary: "Token 用量分析：费用估算、按来源 / 项目 / 会话汇总（只读本机会话日志）",
    flags: &[Flag::Top],
    positional: &[],
    json: true,
};
pub(crate) static HISTORY: Spec = Spec {
    name: "history",
    summary: "最近几天的额度趋势与消耗速度（只读本机历史记录）",
    flags: &[Flag::Days],
    positional: PLATFORM_AND_ACCOUNT,
    json: true,
};
pub(crate) static TUI: Spec = Spec {
    name: "tui",
    summary: "简易终端界面：方向键选择，Enter 切换，c 领取，r 刷新，Esc 或 q 退出",
    flags: &[],
    positional: &[],
    json: false,
};
pub(crate) static ACCOUNT_RENAME: Spec = Spec {
    name: "account rename",
    summary: "修改账号别名（1–80 个字符）",
    flags: &[],
    positional: &[PLATFORM, ACCOUNT, ("<新别名>", true)],
    json: false,
};
pub(crate) static ACCOUNT_REMOVE: Spec = Spec {
    name: "account remove",
    summary: "解绑账号；需 --yes 确认，否则只列出将解绑的账号",
    flags: &[Flag::Yes],
    positional: PLATFORM_AND_ACCOUNT,
    json: false,
};
pub(crate) static ACCOUNT_IMPORT_CURRENT: Spec = Spec {
    name: "account import-current",
    summary: "把客户端当前登录收录为账号",
    flags: &[],
    positional: JUST_PLATFORM,
    json: false,
};
pub(crate) static ACCOUNT_FREEZE: Spec = Spec {
    name: "account freeze",
    summary: "冻结账号：跳过自动刷新、自动领取与反代；主程序运行时不可用",
    flags: &[],
    positional: PLATFORM_AND_ACCOUNT,
    json: false,
};
pub(crate) static ACCOUNT_UNFREEZE: Spec = Spec {
    name: "account unfreeze",
    summary: "取消冻结；主程序运行时不可用",
    flags: &[],
    positional: PLATFORM_AND_ACCOUNT,
    json: false,
};
pub(crate) static ACCOUNT_EXPORT: Spec = Spec {
    name: "account export",
    summary: "导出账号库（含明文凭据）；需 --out 与 --yes",
    flags: &[Flag::Out, Flag::Yes],
    positional: JUST_PLATFORM,
    json: false,
};
pub(crate) static ACCOUNT_IMPORT: Spec = Spec {
    name: "account import",
    summary: "从导出文件导入账号",
    flags: &[Flag::File],
    positional: JUST_PLATFORM,
    json: false,
};

/// 全部子命令，按用法说明里的顺序；`help` 与 `account` 的分发共用这一份。
pub(crate) static SPECS: &[&Spec] = &[
    &LIST,
    &STATUS,
    &CLAIM,
    &SWITCH,
    &DETECT,
    &USAGE,
    &HISTORY,
    &TUI,
    &ACCOUNT_RENAME,
    &ACCOUNT_REMOVE,
    &ACCOUNT_IMPORT_CURRENT,
    &ACCOUNT_FREEZE,
    &ACCOUNT_UNFREEZE,
    &ACCOUNT_EXPORT,
    &ACCOUNT_IMPORT,
];

/// 按名字找子命令规格。
pub(crate) fn spec(name: &str) -> Option<&'static Spec> {
    SPECS.iter().copied().find(|spec| spec.name == name)
}

/// 解析结果：每个选项至多出现一次。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    values: Vec<(Flag, Option<String>)>,
    pub positional: Vec<String>,
    /// 用户请求了这个子命令的用法说明。
    pub help: bool,
}

impl Parsed {
    pub fn has(&self, flag: Flag) -> bool {
        self.values.iter().any(|(seen, _)| *seen == flag)
    }

    pub fn value(&self, flag: Flag) -> Option<&str> {
        self.values
            .iter()
            .find(|(seen, _)| *seen == flag)
            .and_then(|(_, value)| value.as_deref())
    }
}

impl Spec {
    /// 用法里的第一行：名字、选项、位置参数。
    pub fn signature(&self) -> String {
        let mut text = String::from(self.name);
        for flag in self.flags {
            match flag.value_name() {
                Some(value) => text.push_str(&format!(" [{} <{value}>]", flag.long())),
                None => text.push_str(&format!(" [{}]", flag.long())),
            }
        }
        // 位置参数的名字自带尖括号，这里只负责必需与可选的写法。
        for (name, required) in self.positional {
            if *required {
                text.push(' ');
                text.push_str(name);
            } else {
                text.push_str(&format!(" [{name}]"));
            }
        }
        text
    }
}

/// 解析 `args`（不含子命令名本身）。出错时返回给用户看的中文短句。
pub(crate) fn parse(spec: &Spec, args: &[String]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut rest = args;
    let mut positional_only = false;
    while let Some((arg, tail)) = rest.split_first() {
        rest = tail;
        if positional_only || !arg.starts_with('-') || arg == "-" {
            parsed.positional.push(arg.clone());
            continue;
        }
        if arg == "--" {
            positional_only = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            parsed.help = true;
            continue;
        }
        let flag = spec
            .flags
            .iter()
            .copied()
            .find(|flag| flag.long() == arg || flag.names().1 == Some(arg.as_str()))
            .ok_or_else(|| format!("{} 不认识的选项：{arg}", spec.name))?;
        if parsed.has(flag) {
            return Err(format!("{} 重复的选项：{}", spec.name, flag.long()));
        }
        let value = match flag.value_name() {
            Some(name) => {
                let value = rest
                    .first()
                    .ok_or_else(|| format!("{} 后面要跟{name}", flag.long()))?;
                rest = &rest[1..];
                Some(value.clone())
            }
            None => None,
        };
        parsed.values.push((flag, value));
    }
    let required = spec
        .positional
        .iter()
        .take_while(|(_, required)| *required)
        .count();
    if parsed.positional.len() < required {
        let missing = spec.positional[parsed.positional.len()..required]
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(" 和 ");
        return Err(format!("{} 需要指定{missing}", spec.name));
    }
    if parsed.positional.len() > spec.positional.len() {
        let extra = parsed.positional[spec.positional.len()..].join(" ");
        return Err(format!("{} 不接受多余的参数：{extra}", spec.name));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parse_accepts_declared_flags_and_positionals() {
        let parsed = parse(
            spec("claim").unwrap(),
            &args(&["--platform", "zcode-cn", "--all"]),
        )
        .unwrap();
        assert_eq!(parsed.value(Flag::Platform), Some("zcode-cn"));
        assert!(parsed.has(Flag::All));
        assert!(parsed.positional.is_empty());
        // 短选项与长选项等价；选项可以写在位置参数后面。
        let parsed = parse(
            spec("switch").unwrap(),
            &args(&["codex-intl", "2", "--close"]),
        )
        .unwrap();
        assert!(parsed.has(Flag::Close));
        assert_eq!(parsed.positional, args(&["codex-intl", "2"]));
        // 别的子命令的选项在这里同样不认识。
        let error = parse(spec("switch").unwrap(), &args(&["codex-intl", "-p"])).unwrap_err();
        assert!(error.contains("不认识的选项：-p"), "{error}");
    }

    #[test]
    fn parse_rejects_unknown_repeated_and_incomplete_options() {
        // 以前 `list --help` 会把 --help 当成普通参数，然后列出全部账号。
        let error = parse(spec("list").unwrap(), &args(&["--bogus"])).unwrap_err();
        assert_eq!(error, "list 不认识的选项：--bogus");
        let error = parse(
            spec("list").unwrap(),
            &args(&["-p", "codex-intl", "--platform", "zcode-cn"]),
        )
        .unwrap_err();
        assert_eq!(error, "list 重复的选项：--platform");
        let error = parse(spec("list").unwrap(), &args(&["--platform"])).unwrap_err();
        assert_eq!(error, "--platform 后面要跟平台");
        let error = parse(spec("list").unwrap(), &args(&["--json"])).unwrap_err();
        assert_eq!(error, "list 不认识的选项：--json");
    }

    #[test]
    fn parse_checks_positional_arity() {
        let error = parse(spec("switch").unwrap(), &args(&[])).unwrap_err();
        assert_eq!(error, "switch 需要指定<平台>");
        let error = parse(spec("history").unwrap(), &args(&["zcode-cn"])).unwrap_err();
        assert_eq!(error, "history 需要指定<别名或序号>");
        let error = parse(spec("list").unwrap(), &args(&["多余"])).unwrap_err();
        assert_eq!(error, "list 不接受多余的参数：多余");
        let error = parse(
            spec("account rename").unwrap(),
            &args(&["zcode-cn", "1", "新别名", "再多一个"]),
        )
        .unwrap_err();
        assert!(error.contains("不接受多余的参数：再多一个"), "{error}");
    }

    #[test]
    fn parse_treats_everything_after_double_dash_as_positional() {
        let parsed = parse(
            spec("account rename").unwrap(),
            &args(&["zcode-cn", "--", "--close", "-h"]),
        )
        .unwrap();
        assert_eq!(parsed.positional, args(&["zcode-cn", "--close", "-h"]));
        assert!(!parsed.has(Flag::Close));
        assert!(!parsed.help);
    }

    #[test]
    fn parse_reports_help_request() {
        assert!(
            parse(spec("list").unwrap(), &args(&["--help"]))
                .unwrap()
                .help
        );
        assert!(parse(spec("list").unwrap(), &args(&["-h"])).unwrap().help);
        assert!(!parse(spec("list").unwrap(), &args(&[])).unwrap().help);
    }

    #[test]
    fn signature_marks_required_and_optional_parts() {
        assert_eq!(
            spec("switch").unwrap().signature(),
            "switch [--close] [--next] <平台> [<别名或序号>]"
        );
        assert_eq!(
            spec("account export").unwrap().signature(),
            "account export [--out <文件>] [--yes] <平台>"
        );
        // 每个规格的名字唯一，位置参数里可选的排在必需的后面。
        for (index, spec) in SPECS.iter().enumerate() {
            assert!(
                SPECS[index + 1..]
                    .iter()
                    .all(|other| other.name != spec.name)
            );
            let optional = spec.positional.iter().position(|(_, required)| !required);
            if let Some(optional) = optional {
                assert!(
                    spec.positional[optional..]
                        .iter()
                        .all(|(_, required)| !required),
                    "{}",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn only_read_commands_accept_json() {
        for spec in SPECS {
            assert_eq!(
                spec.json,
                matches!(
                    spec.name,
                    "list" | "status" | "detect" | "usage" | "history"
                ),
                "{}",
                spec.name
            );
        }
    }
}
