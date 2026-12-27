//! 用法说明的文本渲染：总览、单个子命令、带动作的分组。
//! 中英文混排按显示宽度对齐（CJK 占两列），用纯函数生成，便于单测。

use super::args::{SPECS, Spec};

/// 用法说明里的程序名。
const EXE: &str = "cadt-perch.exe";
/// 总览用法里签名栏目的宽度（显示列数）。
const GUTTER: usize = 46;

/// 一个子命令的用法说明。
pub(crate) fn usage(spec: &Spec) -> String {
    format!("用法：{EXE} {}\n  {}\n", spec.signature(), spec.summary)
}

/// 带动作的子命令（`account`）的用法：签名一行、缩进的说明一行。
pub(crate) fn group_usage(prefix: &str) -> String {
    let mut text = format!("用法：{EXE} {prefix} <动作> [选项]\n");
    for spec in SPECS
        .iter()
        .filter(|spec| spec.name.starts_with(&format!("{prefix} ")))
    {
        text.push_str(&format!("  {}\n      {}\n", spec.signature(), spec.summary));
    }
    text
}

/// 总览用法：全部子命令、全局选项、退出码与平台取值。
pub(crate) fn overview(platforms: &[&str]) -> String {
    let mut text = format!("用法：{EXE} [子命令] [选项]\n");
    let mut line = |left: &str, right: &str| {
        // 签名放不进栏目时单独占一行，说明另起一行并缩进，窄终端里也不会错位。
        if display_width(left) > GUTTER - 2 {
            text.push_str(&format!("  {left}\n  {} {right}\n", pad_to("", GUTTER)));
        } else {
            text.push_str(&format!("  {} {right}\n", pad_to(left, GUTTER)));
        }
    };
    for spec in SPECS {
        line(&spec.signature(), spec.summary);
    }
    line("--tray", "启动 GUI 并直接收进托盘");
    line("--version / --help", "显示版本 / 这份用法");
    line(
        "help <子命令>",
        "查看单个子命令的用法（也可写 <子命令> --help）",
    );
    line("--json", "全局选项：以 JSON 输出结果，提示走标准错误");
    text.push_str(&format!(
        "退出码：0 成功；1 命令没有执行成功；2 用法错误；3 一个账号都没有\n平台取值：{}\n",
        platforms.join(" ")
    ));
    text
}

/// 终端里的显示宽度：CJK 文字与全角符号占两列，其余占一列。
pub(crate) fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let point = c as u32;
            usize::from(matches!(point,
                    0x1100..=0x115F
                        | 0x2E80..=0xA4CF
                        | 0xAC00..=0xD7A3
                        | 0xF900..=0xFAFF
                        | 0xFE30..=0xFE4F
                        | 0xFF00..=0xFF60
                        | 0xFFE0..=0xFFE6))
                + 1
        })
        .sum()
}

/// 按显示宽度补空格到 `width` 列，用来对齐中英文混排的说明。
pub(crate) fn pad_to(text: &str, width: usize) -> String {
    let mut padded = text.to_owned();
    for _ in display_width(text)..width {
        padded.push(' ');
    }
    padded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_lists_platforms_and_exit_codes() {
        let text = overview(&["zcode-cn", "codex-intl"]);
        assert!(text.starts_with("用法：cadt-perch.exe [子命令] [选项]\n"));
        assert!(text.contains("account export"));
        assert!(text.contains("平台取值：zcode-cn codex-intl\n"));
        assert!(text.contains("退出码：0 成功"));
        // 中文按两列计算宽度。
        assert_eq!(display_width("ab中文"), 6);
        assert_eq!(pad_to("中文", 6), "中文  ");
    }

    #[test]
    fn group_usage_lists_only_that_group() {
        let text = group_usage("account");
        assert!(text.starts_with("用法：cadt-perch.exe account <动作> [选项]\n"));
        let lines: Vec<&str> = text.lines().skip(1).collect();
        // 签名与说明成对出现，签名都是这个分组里的动作。
        assert!(!lines.is_empty() && lines.len().is_multiple_of(2));
        for pair in lines.chunks(2) {
            assert!(pair[0].contains("  account "), "{}", pair[0]);
            assert!(pair[1].starts_with("      "), "{}", pair[1]);
        }
        assert!(text.contains("account export [--out <文件>] [--yes] <平台>"));
        // 没有匹配的动作时只剩标题行。
        assert_eq!(
            group_usage("nothing"),
            "用法：cadt-perch.exe nothing <动作> [选项]\n"
        );
    }

    #[test]
    fn single_usage_shows_signature_and_summary() {
        let text = usage(&super::super::args::ACCOUNT_EXPORT);
        assert_eq!(
            text,
            "用法：cadt-perch.exe account export [--out <文件>] [--yes] <平台>\n  导出账号库（含明文凭据）；需 --out 与 --yes\n"
        );
    }
}
