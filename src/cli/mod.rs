//! 命令行入口：list / status / claim / switch / tui 与 `--tray`。
//! 子命令直接调用各平台适配器（沿用它们自己的文件锁），不启动界面，也不经过单实例判断。

mod commands;
mod console;
mod tui;

use crate::core::autostart::TRAY_ARG;

/// 解析命令行后的去向。
pub(crate) enum Outcome {
    /// 启动界面；`hidden` 表示以 `--tray` 启动，窗口先不显示。
    Gui { hidden: bool },
    /// 子命令已执行完毕，以给定退出码结束进程。
    Exit(i32),
}

const USAGE: &str = "用法：cadt-perch.exe [子命令] [--tray]
  list    [--platform <平台>]        列出已保存的账号
  status  [--platform <平台>]        查询各账号的额度与签到状态
  claim   [--platform <平台>] --all  领取今日积分 / 签到
  switch  <平台> <别名或序号>          切换并启动客户端
  tui                               简易终端界面（方向键选择，Enter 切换）
  --tray                            启动后直接收进托盘
  --version / --help
平台取值：workbuddy-cn workbuddy-intl zcode-cn qoder-cn qoder-intl minimax-cn minimax-intl antigravity-intl codex-intl claude-intl";

pub(crate) fn run(args: impl IntoIterator<Item = String>) -> Outcome {
    let mut args: Vec<String> = args.into_iter().collect();
    let hidden = args.iter().any(|arg| arg == TRAY_ARG);
    args.retain(|arg| arg != TRAY_ARG);
    let Some(command) = args.first().cloned() else {
        return Outcome::Gui { hidden };
    };
    // 有子命令就要往终端输出：先接入父控制台，再取标准句柄。
    console::attach();
    let out = console::out();
    let code = match command.as_str() {
        "--help" | "-h" | "help" => {
            out.write(USAGE);
            out.write("\n");
            0
        }
        "--version" | "-V" => {
            out.write(&format!("CaDt-Perch {}\n", env!("CARGO_PKG_VERSION")));
            0
        }
        other if other.starts_with('-') => {
            out.write(&format!("不认识的参数：{other}\n{USAGE}\n"));
            2
        }
        _ => commands::execute(&args),
    };
    Outcome::Exit(code)
}
