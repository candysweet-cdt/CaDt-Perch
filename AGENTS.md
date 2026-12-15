# CaDt-Perch（栖木）项目规则（AGENTS.md）

多平台 AI 账号的“栖木”：快捷账号切换 + 每日积分/签到领取（不做反代）。

## 1. 范围（硬性）

- **只做**：账号列表/识别、账号切换（关闭客户端 → 写回凭据 → 重新拉起）、积分/签到查询与领取、添加/解绑账号。
- **不做**：API 反代、网关、账号池转发、批量注册、自建多号轮询发请求。
- 所有第三方平台的接口均为**逆向得到的非官方协议**，必须设计为“探测失败即降级”，不能因积分领取失败影响账号切换。
- 凭据、Token 只存本机，不进日志、不进错误提示、不发往除该平台官方域名以外的任何地址。

## 2. 技术栈（体积小 / 依赖少 / 占用低）

| 层 | 选型 |
| --- | --- |
| 语言 | Rust edition 2024，仅 Windows（原生 Win32） |
| UI | Win32 窗口 + GDI/GDI+ 自绘，不使用 WebView / Electron / Node 运行时 |
| 系统 API | `windows-sys`（DPAPI、进程、窗口、WinHTTP） |
| 数据 | `serde` + `serde_json`；本地状态放 `%USERPROFILE%\.cadt-perch` |
| 禁止 | 新增 UI 框架、异步运行时、重型 HTTP crate，除非有明确收益并经确认 |

release 配置：`opt-level="s"`、`lto=true`、`panic="abort"`、`strip=true`。

## 3. 架构约定

- 平台适配器实现统一 trait（`platform` 模块），每个平台只暴露：`detect`、`accounts`、`import_current`、`switch`、`refresh_credits`、`refresh_checkin`、`claim_daily`、`rename`、`begin_add_account`、`remove`。
- 平台间**不共享**任何登录文件读写代码；公共能力（DPAPI、原子写、进程关闭/启动、备份）放公共模块。
- 每个平台的数据目录、凭据路径都按“版本探测 + 兼容回退”解析，不写死单一版本路径。
- 写任何凭据/状态文件前必须备份；写入用临时文件 + 原子替换。
- 参考第三方实现只用于理解协议，**不复制其源码/文案**；研究结论写入 `docs/research/`。

## 4. 代码风格

- 模块按职责拆分，单文件尽量 < 500 行；业务逻辑（解析、路径、协议拼装）与 Win32/UI 分离，能单测就单测。
- 错误信息给用户看的中文短句，不包含本地路径以外的敏感数据。
- 中文注释解释“为什么”，不逐行复述代码。

## 5. UI 与工程检查

- 修改窗口、控件或资源前读 [界面规范](docs/ui-system.md) 与 [代码约定](CONTRIBUTING.md)。颜色、排版、间距、密度与 DPI 换算取自 `src/ui/tokens.rs`；系统外观统一由 `src/ui/system.rs` 读取。不得在页面另开配色、复制控件或用 emoji 作图标。
- 绘制、命中、焦点使用同一布局；窗口消息不得同步执行账号 I/O。自绘须保留键盘和可访问性语义。敏感数据不进入日志、样例、截图或测试。
- 改动后运行格式、测试、Clippy 和 release 构建（命令见 CONTRIBUTING）；不随意放宽测试阈值，未测的原生行为明确标记。
