# MiniMax Code 国内版：按配置打开官方终端

适配器：`src/platforms/minimax/`，入口 `MiniMax::new(Edition::China)`，平台键 `minimax-cn`。不注册国际版，不操作桌面版，没有读取默认登录、替换令牌或关闭其他实例的流程。

## 接入 UI 时的操作约定

- **添加独立配置**：必须由本人确认来自官方安装器的 CLI 和运行时后发起；取消就不调用。提前提示「这会打开新的国内版配置，原有会话不会搬过来。请在浏览器完成本人授权。」仅此动作运行等价于 `mcode login --region cn --profile <id>` 的指令。配置名由系统随机生成，不使用别名、邮箱或用户输入。启动失败撤回新增引用；浏览器授权若取消，配置不视为已登录，可从栖木解绑后重试。
- **打开配置**：用户明确选择后以 `mcode --profile <id>` 新开终端，不改原有会话。仅访问所选配置 `preferences/mcode-region.json` 的区服偏好，版本为 1 且 `regions.prod=cn` 才继续。缺失、国际区或启动环境覆盖时停止，不回落默认账号。区服偏好并非身份认证。
- **状态**：进程创建成功只代表发出启动请求，不能报告登录成功。无法核对身份，`Account.current` 固定为 false；不把任意 Node 进程当作正在使用该配置，`running` 也不作为在线指示。用户本人在终端用 `/status` 核对身份，`/usage` 查看用量。查询返回不可用，不显示 0 分。
- **签到**：仅提示在支持的官方终端核实活动、本人执行 `/checkin`。该命令可能直接领取，不用于探测，不承诺固定积分，也不返回领取成功。没有自动领取、轮转或账号凭据导入。
- **重命名 / 解绑**：只改 `%USERPROFILE%\.cadt-perch\minimax-cn\profiles.json`。清单仅有版本、随机配置名、显示别名、上次打开时间。别名是普通明文，请勿填密钥或隐私。原子写，覆盖前轮转两份备份，解绑不删除 CLI 配置与会话文件。

## 启动边界

仅识别 Windows 官方安装器默认目录 `%USERPROFILE%\.minimax-code` 下的平铺包或 `current` 指向的 `releases` 安装。核对包名 `@minimax-ai/code`、版本白名单（0.8.5–0.8.8）、`bin.mcode=cli.js` 与安装器包装文件中的固定入口。版本白名单是兼容性策略，不代表每一版均真机验收。未知版本、其他布局、仅 PATH 上的命令均不自动启动。

不执行 `.cmd` 或 `.ps1`。仅选取对应安装器托管的版本化运行时，或系统已知 Program Files 目录中的 Node.js。传入固定绝对入口、分离的参数及仅对子进程生效的 `MINIMAX_PROFILE`。拒绝重解析点、路径穿越和已知配置/数据目录/运行时覆盖。栖木不下载 Node、不改执行策略、不引入新依赖。布局检查不能证明发布者身份，也不防本机同权限篡改，不能代替用户的来源确认。

## 验证和依据

- `cargo test --offline --locked --bin cadt-perch platforms::minimax`：8 个合成测试通过，涵盖两种目录、两类运行时、A→B→A、拒绝未知参数来源、区服/环境冲突、取消与解绑。静态检查 `cargo clippy --all-targets --offline --locked -- -D warnings` 通过。未登录真实账号，未执行外部 CLI，未验证终端交互、浏览器授权和在线活动。
- [官方 README](https://github.com/MiniMax-AI/minimax-code#quick-start) · [Windows 安装脚本](https://filecdn.minimax.chat/public/install.ps1) · [npm 包入口](https://registry.npmjs.org/@minimax-ai%2fcode/0.8.8)
- [登录和区服参数](https://github.com/MiniMax-AI/minimax-code/blob/main/packages/tui/src/cli/program.ts) · [配置和目录覆盖优先级](https://github.com/MiniMax-AI/minimax-code/blob/main/packages/tui/src/runtime/data-dir.ts) · [区服偏好结构](https://github.com/MiniMax-AI/minimax-code/blob/main/packages/tui/src/auth/region-preference.ts)
- [TUI 更新记录](https://github.com/MiniMax-AI/minimax-code/blob/main/packages/tui/CHANGELOG.md) · [国内积分规则](https://code.minimax.cn/doc/zh/credit-rules.html)
