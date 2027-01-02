# CaDt-Perch（栖木）项目规则（AGENTS.md）

多平台 AI 账号的“栖木”：快捷账号切换 + 每日积分/签到领取 + 御三家账号管理与本机 API 反代。

## 1. 范围（硬性）

- **做**：账号列表/识别、账号切换（关闭客户端 → 写回凭据 → 重新拉起）、积分/签到与额度查询领取、添加/解绑/导入导出账号、Token 用量分析、**用户本人账号的本机 API 反代**（默认只监听 `127.0.0.1`，由用户显式启动；必要时提供本机客户端绑定与用户主动开启的公网隧道）。
- **不做**：对外公开的匿名网关、向非本人账号转发、批量注册、自建多号轮询刷额度；凭据不转发到除上游平台官方域名（或用户明确配置的 API Base URL）以外的地址。
- 所有第三方平台的接口（含订阅账号反代上游）均为**逆向得到的非官方协议**，必须设计为“探测失败即降级”，不能因积分/额度/分析失败影响账号切换。
- 凭据、Token 只存本机，不进日志、不进错误提示、不进导出以外的文件默认路径、不发往非授权地址；导出文件含明文凭据时必须二次确认并提示风险。

## 2. 技术栈（体积小 / 依赖少 / 占用低）

| 层 | 选型 |
| --- | --- |
| 语言 | Rust edition 2024，仅 Windows（原生 Win32） |
| UI | `egui` + `eframe`（wgpu 渲染、AccessKit），自绘控件沿用 `tokens.rs`；主界面不使用 WebView / Electron / Node 运行时。**唯一例外**：ZCode 领取验证码可使用 `wry`（WebView2）创建独立辅助小窗口，不得嵌入或替换主界面；缺失 WebView2 时必须降级为官方客户端手动领取 |
| 系统 API | `windows-sys`（DPAPI、进程、WinHTTP、系统外观与打开官方说明）；窗口由 winit/eframe 托管 |
| 命令行 | `src/cli` 自实现参数解析与子命令（list / status / claim / switch / detect / usage / history / account / tui），严格解析，不认识的选项一律报错；经 `AttachConsole` 接管父控制台，结果走标准输出、提示走标准错误；在单实例判断之前分发，主程序运行时只提示。不引入 clap 等参数解析 crate |
| 数据 | `serde` + `serde_json`；本地状态放 `%USERPROFILE%\.cadt-perch` |
| 禁止 | 再引入第二套 UI 框架、异步运行时、重型 HTTP crate，除非有明确收益并经确认 |

release 配置：`opt-level="s"`、`lto="thin"`、`codegen-units=16`、`panic="abort"`、`strip=true`（thin LTO 换构建速度，体积略增）。

## 3. 架构约定

- 平台适配器实现统一 trait（`platform` 模块），基础方法：`detect`、`accounts`、`import_current`、`switch`、`close_and_switch`（默认不支持）、`refresh_credits`、`refresh_checkin`、`claim_daily`、`rename`、`begin_add_account`、`close_and_add_account`（默认不支持）、`remove`；可选扩展（默认不支持）：`claim_offers`、`prepare_claim`、`submit_claim`、`claim_settings`、`set_claim_settings`、`export_accounts`、`import_accounts`、`start_oauth_login`、`complete_oauth_login`、`add_api_account`、`list_reset_credits`、`consume_reset_credit`、`warmup`。
- 平台间**不共享**任何登录文件读写代码；公共能力（DPAPI、原子写、进程关闭/启动、备份）放公共模块。
- 每个平台的数据目录、凭据路径都按“版本探测 + 兼容回退”解析，不写死单一版本路径。
- 写任何凭据/状态文件前必须备份；写入用临时文件 + 原子替换。
- 参考第三方实现只用于理解协议，**不复制其源码/文案**；研究结论写入 `docs/research/`。

## 4. 代码风格

- 模块按职责拆分，单文件尽量 < 500 行；业务逻辑（解析、路径、协议拼装）与 Win32/UI 分离，能单测就单测。
- 错误信息给用户看的中文短句，不包含本地路径以外的敏感数据。
- 中文注释解释“为什么”，不逐行复述代码。

## 5. UI 与工程检查

- 修改窗口、控件或资源前读 [界面规范](docs/ui-system.md) 与 [代码约定](CONTRIBUTING.md)。颜色、排版与间距取自 `src/ui/tokens.rs`；系统外观统一由 `src/ui/system.rs` 读取；系统字体字节读取放在 `src/app/fonts.rs`。不得在页面另开配色、复制控件或用 emoji 作图标。
- 绘制、命中、焦点使用同一 egui 布局；界面帧回调不得同步执行账号 I/O。自绘控件须补可访问名称/角色与键盘路径。敏感数据不进入日志、样例、截图或测试。
- 改动后运行格式、测试、Clippy 和 release 构建（命令见 CONTRIBUTING）；不随意放宽测试阈值，未测的原生行为明确标记。
