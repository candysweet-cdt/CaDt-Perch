<div align="center">
  <h1>CaDt-Perch</h1>
  <p><b>多平台 AI 账号的栖木 · 快捷账号切换 + 每日积分/签到领取</b></p>
  <p>单文件 · 零运行时依赖 · 全本地</p>
  <p><a href="https://gitee.com/candysweet-cdt/CaDt-Perch"><img src="https://img.shields.io/badge/repo-Gitee-C71D23" alt="Gitee"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="License"></a> <a href="https://gitee.com/candysweet-cdt/CaDt-Perch/releases"><img src="https://img.shields.io/badge/download-Gitee_Releases-C71D23" alt="Download"></a> <a href="#系统要求"><img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows" alt="Platform"></a> <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024_edition-000000?logo=rust" alt="Rust"></a> <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-0.2.5-green" alt="Version"></a></p>
  <p>简体中文 · <a href="CHANGELOG.md">更新日志</a></p>
  <p><a href="#简介">简介</a> · <a href="#仓库地址">仓库地址</a> · <a href="#特性">特性</a> · <a href="#快速开始">快速开始</a> · <a href="#使用">使用</a> · <a href="#平台支持">平台支持</a> · <a href="#文档">文档</a> · <a href="#从源码构建">从源码构建</a> · <a href="#项目结构">项目结构</a> · <a href="#已知限制">已知限制</a> · <a href="#贡献">贡献</a> · <a href="#许可证">许可证</a> · <a href="#第三方组件">第三方组件</a></p>
</div>

![工作台（浅色主题）](docs/screenshots/workbench-light.png)

## 简介

同时订阅几家 AI 编程客户端的人，日常要在「退出当前账号 → 登录另一个 → 回来领今天的积分」之间反复折腾：每个客户端的登录态藏在不同的目录里，积分入口散落在各自的网页或客户端深处，换号时还容易忘掉没保存的工作。

CaDt-Perch（栖木）用一个本地绿色程序回答这些痛点：**账号在这里停一停，随手换一只，顺便把每日积分收了。** 它支持多平台账号切换与积分/签到领取，并按计划扩展御三家（Codex / Claude / Antigravity）的账号管理与分析、以及仅绑定本机的 API 反代——凭据只在本机加解密，反代默认只监听 `127.0.0.1` 且由用户显式启动。

- **技术栈**：Rust（edition 2024）+ `egui` / `eframe`（winit 窗口、glow 渲染、AccessKit）自绘界面，`windows-sys` 负责系统 API。主界面不使用 WebView、Electron 或 Node 运行时；唯一例外是 ZCode 领取验证码的独立辅助小窗口（`wry` / 系统 WebView2 Runtime，缺失时降级为官方客户端手动领取）。
- **体积**：单个 `cadt-perch.exe`，release 构建约 6.8 MB，主程序无需安装；ZCode 领取验证码的独立辅助窗口使用系统 WebView2 Runtime，缺失时降级为在官方客户端领取。图标与版本信息（`FileDescription` 等，任务管理器显示名）由 `build.rs` 编译进 EXE。
- **更新内容**：见 [CHANGELOG.md](CHANGELOG.md)。
- **阶段一（账号管理）**：Codex 桌面账号（DPAPI 快照切换、5h/一周窗口额度、重置卡、手动预热、导入导出，保留 CLI 独立配置）、Claude（OAuth 凭据切换、API Key 账户、额度、导入导出）、Antigravity（Google 账号快照切换、OAuth/导入导出、额度）；均沿用现有 `egui` 界面与 `%USERPROFILE%\.cadt-perch` 状态目录。研究记录见 `docs/research/codex-tools-*.md`。
- **阶段二（账号分析）**：左侧「Codex → 分析」页扫描本机 Codex / Claude / Antigravity 会话日志与反代用量记录，展示累计估算费用、累计 Token、会话数、星期×小时活跃分布、来源/项目/会话汇总，按文件指纹缓存到 `%USERPROFILE%\.cadt-perch\analysis\`。费用为按公开 API 价目的估算，不是账单。
- **阶段三（本机 API 反代）**：左侧「Codex → API 反代」页可显式启动/停止只监听 `127.0.0.1` 的本地服务（默认 8787），对外提供 `/v1/models`、`/v1/chat/completions`、`/v1/responses`、`/v1/messages`，上游使用账号库中的 Codex 桌面账号并支持平均 / 逐个（会话绑定）/ 优先级策略。实现记录与未验证项见 `docs/research/codex-proxy.md`。
- **系统托盘**：点击关闭（或 Alt+F4 / 任务栏关闭）收进右下角通知区域，后台代理与分析任务继续运行；左键托盘图标恢复窗口，右键菜单可「显示主窗口 / 退出栖木」。
- **阶段四（进行中）**：已实现重置倒计时与「即将结束」提醒、额度历史曲线、反代账号池（限流冷却 / 按余量排序 / 单账号停用）、整库备份与换机恢复、开机自启并收进托盘、每日活动提醒、命令行子命令与简易 TUI、Codex 配置一键绑定本机反代（可解除）、用户自选 `cloudflared.exe` 的公网隧道。**尚未实现**：任务栏额度组件、图片接口与 Claude Desktop 快照切换。未验证项见 [docs/research/perch-resident-features.md](docs/research/perch-resident-features.md)。

## 仓库地址

| 平台 | 地址 | 说明 |
| --- | --- | --- |
| **Gitee（主仓库）** | <https://gitee.com/candysweet-cdt/CaDt-Perch> | 主开发仓库；[Issues](https://gitee.com/candysweet-cdt/CaDt-Perch/issues) 与 [Releases](https://gitee.com/candysweet-cdt/CaDt-Perch/releases) 都以这里为准 |

## 特性

### 账号切换

- **账号列表**：每个平台一栏，列出已保存的账号、脱敏后的邮箱或手机号、剩余积分与今日签到状态。当前客户端登录的账号带「当前使用」标记。
- **一键切换**：确认客户端已退出 → 备份当前登录 → 写回目标账号的凭据 → 恢复该账号的设备标识 → 重新拉起客户端。切换前会提示先保存工作。
- **添加与导入**：把客户端当前登录收进来（「导入当前账号」），或清空登录态后启动客户端等待手动登录（「添加账号」）。
- **重命名与解绑**：别名 1–80 个字符；解绑默认取消，移除已绑定记录与该账号可核实的托管快照。
- **安全写入**：任何凭据/状态文件写入前先备份，写入走临时文件 + 原子替换；中途失败保留加密恢复记录，不覆盖新状态。

### 积分与签到

- **查询**：积分与今日签到状态分开显示，失败不影响账号切换。
- **领取**：「领取积分」按幂等语义处理重复领取，领取成功后自动刷新该账号状态。
- **状态不混用**：离线、未知、需重新登录、暂不可用都与「0 分」区分；过期积分显示最近更新时间。

### 界面

- **原生界面**：egui/eframe 自绘，沿用“茶纸与松针”色板与融合标题栏，跟随 Windows 应用主题与高对比度设置，按 DPI 自动缩放。
- **响应式布局**：宽窗显示左侧平台导航，窄窗收成一个平台选择按钮；紧凑密度只减留白，不缩小字与焦点环。
- **键盘可达**：`Tab` / `Shift+Tab` 遍历操作区，方向键与 `Home` / `End` 浏览平台，`Enter` / 空格打开，`F5` 刷新；自绘控件保留可访问名称与状态。
- **状态用文字表达**：成功、警告、失败都并列文案，不靠颜色区分；焦点环画在控件外，不被滚动容器裁切。

### 常驻与提醒

- **托盘摘要**：收进托盘后提示文字汇总「可领 N · 需重新登录 M ｜ 各平台窗口剩余」，有待办时图标带角标；后台额度刷新默认每小时一次。
- **重置倒计时**：有重置时间的额度窗口直接显示「N 小时 N 分后重置」，ZCode 可领套餐显示「N 分钟后结束」。
- **额度历史**：每次查到的读数自动记在本机（保留 90 天），账号「更多 → 额度历史…」查看最近 7 天的曲线与摘要，不产生额外请求。
- **活动提醒（默认关闭）**：设置页开启后每天在设定时间刷新一次，有可领项或需重新登录的账号时弹托盘气泡；可领套餐 30 分钟内结束时另提醒一次。
- **开机自启（默认关闭）**：设置页开启后登录 Windows 直接收进托盘，不弹主窗口、不写注册表。

### 检查更新

- 设置页「关于与更新」显示当前版本；点「检查更新」访问 Gitee Releases 的 latest 入口，读取其重定向到的最新发行标签（`/releases/tag/vX.Y.Z`），发现新版本时提示并可打开 Gitee Releases 发布页。不调用会被匿名限流的 Gitee API。
- 只做版本号比对，不在程序内下载、替换或重启；接口失败、限流或暂无发行版时只显示提示，不影响账号切换与领取。

### 命令行

```text
cadt-perch.exe list   [--platform <key>]        列出各平台账号（别名、当前使用标记）
cadt-perch.exe status [--platform <key>]        查询额度与签到状态
cadt-perch.exe claim  [--platform <key>] --all  领取今日可领积分（需 --all 确认）
cadt-perch.exe switch <key> <别名或序号>        切换账号（序号来自 list）
cadt-perch.exe tui                              简易交互界面：↑/↓ 选择，Enter 两次确认，Esc 退出
cadt-perch.exe --tray                           启动后直接收进托盘
```

子命令在主程序运行时只提示并退出；ZCode 需要验证码的活动套餐请到主窗口领取。

### 备份与迁移

- 设置页「备份与迁移」把所有平台的账号（含登录凭据）与账号排列加密成一个 `.cadt-backup` 文件：口令 + PBKDF2 + AES-256-GCM。**口令只由你保管，忘记后无法解开**，栖木不保存口令。
- 导出前需输入两遍口令并确认风险；恢复时先解密预览各平台账号数，再确认导入。恢复只新增或合并，不删除本机已有账号。
- 换机：在新电脑上安装栖木，选择同一个文件并输入同一口令。部分平台的登录凭据与设备或系统账户绑定（如 WorkBuddy 5.13+、MiniMax 的刷新令牌），换机后可能需要在对应客户端重新登录。

### 反代增强

- **账号池**：被上游限流的账号按重置时间冷却，所有策略都会跳过；新增「按余量」排序，可单独停用某个账号；运行期间定时只读刷新额度。
- **客户端绑定**：一键把全局 Codex 配置或某个独立 CLI 配置指向本机反代，再点一次即解除并逐字节还原。本地 Key 会以明文写进该配置的 `config.toml`（覆盖前留 `config.toml.1.bak`）。
- **公网访问**：用你自己下载的 `cloudflared.exe`（栖木不代为下载）临时把反代暴露到公网；开启前核对数字签名，签发者不是 Cloudflare 则拒绝运行。地址每次开启都会变，请求仍需本地 Key，请只在需要时开启、用完即停。

### 截图

> 全部为内存 DC 合成数据渲染（`cargo test native_window_fixture -- --ignored`），不含真实账号信息。

| 工作台（浅色主题） | 工作台（深色主题） |
| --- | --- |
| ![工作台（浅色）](docs/screenshots/workbench-light.png) | ![工作台（深色）](docs/screenshots/workbench-dark.png) |
| **只读平台的手动指引**：Qoder 显示官方核对路径，不接管登录 | **紧凑布局**：窄窗收成平台选择按钮，「更多」收纳次要操作 |
| ![手动指引](docs/screenshots/guide.png) | ![紧凑布局](docs/screenshots/compact.png) |

## 快速开始

### 下载

在 [Gitee Releases](https://gitee.com/candysweet-cdt/CaDt-Perch/releases) 下载最新的 `cadt-perch.exe`。仓库源码可能超前于最新发行版，稳定使用请以 Releases 为准。

当前版本尚未提供安装包：直接运行单文件 exe 即可，不写注册表，不安装服务。

### 系统要求

- Windows 10 / 11（x64）。
- 不需要管理员权限，不需要另装 Node / 数据库 / 解释器。
- ZCode 领取验证码窗口使用系统 WebView2 Runtime（Windows 11 与新版 Windows 10 通常已随 Edge 安装）；缺失或初始化失败时自动降级为在 ZCode 官方客户端领取，不影响其他功能。
- 目标客户端需自行安装并至少登录过一次；栖木不代替你在客户端完成首次登录。

### 首次使用

1. 双击 `cadt-perch.exe`，窗口标题为 `CaDt · 栖木`。
2. 选「WorkBuddy」，在标题旁选「国内版」或「国际版」，再点「导入当前账号」（小窗在「管理」里）。
3. 需要第二个账号时点「添加账号」，在客户端里完成登录；登录成功后刷新列表即可看到新账号。
4. 选中账号后点「切换并启动」换号，或点「领取积分」收今天的积分。

> 切换、添加、解绑前请先在客户端里保存工作并退出客户端。栖木不会强制结束进程。

## 使用

### 工作台

| 区域 | 内容 |
| --- | --- |
| 左侧导航 | 6 个平台各占一行，窄窗收成平台选择按钮。WorkBuddy、Qoder、MiniMax Code 在标题旁切换国内版 / 国际版；只切换视图，不切换客户端账号 |
| 顶部 | 平台名与区服、客户端版本与运行状态、「刷新」「导入当前账号」「添加账号」 |
| 账号列表 | 别名、脱敏联系方式、剩余积分与更新时间、今日签到状态；选中行用左侧标记表示 |
| 底部 | 所选账号、次要操作「更多」（重命名 / 解绑）、「领取积分」、「切换并启动」 |
| 提示行 | 成功、警告、失败原因与下一步；空列表时给引导文案 |

### 键盘

| 按键 | 作用 |
| --- | --- |
| `Tab` / `Shift+Tab` | 在操作区之间移动焦点 |
| `←` / `→` | 聚焦区服选项后切换国内版 / 国际版 |
| `↑` / `↓` / `Home` / `End` | 在账号列表中移动 |
| `Enter` / 双击 | 对选中账号执行主操作（切换并启动） |
| `空格` | 打开获得焦点的按钮 |
| `F5` | 刷新当前平台的账号列表与状态 |
| `Esc` | 关闭重命名对话框（取消） |

### 数据位置

| 内容 | 位置 |
| --- | --- |
| 栖木自己的状态与账号库 | `%USERPROFILE%\.cadt-perch` |
| 额度历史（每次查询的读数，保留 90 天） | `%USERPROFILE%\.cadt-perch\history\<平台>.jsonl` |
| 整库备份文件 | 由你在导出时选择保存位置；文件已加密，口令不会写入任何文件 |
| 凭据保护 | Windows DPAPI，只有保存它的 Windows 账户能解开 |
| 目标客户端的登录文件 | 由各平台适配器按「版本探测 + 兼容回退」解析，不写死单一版本路径 |

栖木不读取、不记录、不外传凭据正文：日志只记操作类型、耗时与脱敏错误类别，错误提示不含 Token、Cookie 或完整账号。

## 平台支持

| 平台 | 区服 | 账号切换 | 积分 / 签到 | 说明 |
| --- | --- | --- | --- | --- |
| **WorkBuddy** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取 | 凭据位置按 5.13 前后版本回退；积分通过客户端运行时查询与领取 |
| **MiniMax Code** | 国内版 / 国际版 | ✅ 桌面账号快照切换（含关闭并切换）+ CLI 独立配置 | ✅ 桌面账号额度与签到领取（国际版签到仅指引） | [桌面账号与 CLI 叠加](docs/research/minimax-cn.md)：桌面账号用 DPAPI 快照保存/切换，OAuth 设备码添加，查额度与每日签到；CLI 配置只打开官方终端 |
| **ZCode** | 单一客户端 · 多登录入口 | ✅ 完整 | ✅ 查询 + 套餐领取（含批量/可选自动；验证码独立 WebView2 小窗，缺失时仅指引） | 不区分国内版/国际版；账号徽标区分 BigModel / Z.ai / Z.ai (CN)；凭据快照切换 + 每账号 `deviceMid` / `_arms_uid` + `setting.json` 登录入口对齐；活动套餐来自 billing + marketing 双来源，领取前补报激活；后端仅访问 `zcode.z.ai` |
| **Qoder** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取（含一键领取） | Electron safeStorage 合并写回；额度与活动积分查询/领取（国内版已实测；国际版查询与领取带客户端的设备身份，身份链路已在国内版实测，国际版待真机验收） |
| **Antigravity** | 国际版 | ❌ 仅指引 | ❌ 仅指引 | 只识别官方默认目录中的 CLI，不代查配额 |
| **Codex** | 国际版 | 检测并打开官方 Microsoft Store 桌面版；CLI 独立配置 | 已核验独立 CLI 可手动查额度，无签到 | 两端分开，桌面入口不改现有登录，不读取桌面用量 |

所有第三方平台接口均为**逆向得到的非官方协议**，可能随客户端升级失效。栖木按「探测失败即降级」设计：积分或签到读不到时显示「暂不可用」，账号切换照常可用；只读平台不会把「查看指引」当成「已切换」或「已领取」。

## 文档

| 文档 | 内容 |
| --- | --- |
| [界面规范](docs/ui-system.md) | 颜色用途、字级、密度、焦点、图标与验收矩阵 |
| [代码约定](CONTRIBUTING.md) | Rust / egui / Win32 边界、资源配对、异步与错误处理、本地检查入口 |
| [项目规则](AGENTS.md) | 产品范围、技术栈选型、架构约定 |
| [CHANGELOG.md](CHANGELOG.md) | 版本变更记录 |

## 从源码构建

前置条件：

- Windows 10 / 11（x64）
- Rust stable（edition 2024 需要 1.85+）
- MSVC 工具链 + Windows SDK 的 `rc.exe`（用于编译图标资源），或 MinGW 的 `windres`

```bash
git clone https://gitee.com/candysweet-cdt/CaDt-Perch.git
cd CaDt-Perch
cargo build --release --locked
# 产物：target/release/cadt-perch.exe
```

- 资源编译器自动查找 Windows SDK；找不到时可把环境变量 `RC` 指向完整的 `rc.exe` 路径，MinGW 用 `WINDRES` 或 PATH 中的 `windres`。
- 普通构建只读取已导出的 `assets/perch.ico`，不运行图标导出脚本，也不需要 Node、网络字体或运行时图片目录。
- 只有修改图稿时才需要 `powershell.exe -NoProfile -NonInteractive -File .\tools\export-icon.ps1`，之后连同 ICO 与 PNG 一起提交。

一键构建（格式检查 → Clippy → 测试 → release 构建，并把便携副本放到根目录 `cadt-perch.exe`）：

```bat
tools\rebuild-exe.cmd
```

支持 `-SkipTest`（跳过测试门）、`-KeepRunning`（不停运行中的实例，改名让路后替换）、`-NoWaitKey`（结束不等待按键）。

提交前的本地检查：

```bash
cargo fmt -- --check
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo build --release --locked
```

依赖已缓存时可给后三条加 `--offline`。尚无远程 CI，以上即本地检查入口。

## 项目结构

```text
CaDt-Perch/
├── src/
│   ├── main.rs            窗口宿主：消息循环、DPI、图标、主题刷新、消息分派
│   ├── cli/               命令行子命令（list / status / claim / switch / tui）与控制台接管
│   ├── core/              平台无关公共层
│   │   ├── secret.rs        DPAPI 加解密、原子写、备份轮转、随机标识
│   │   ├── model.rs         平台标识、账号与积分/签到状态模型、脱敏函数
│   │   ├── platform.rs      Platform trait、Installation、PlatformError
│   │   ├── jobs.rs          后台任务队列（工作线程结果回投主线程）
│   │   └── process.rs       进程枚举、按路径匹配、关闭与启动
│   ├── app/               应用层：纯状态机 + 后台任务控制器
│   │   ├── state.rs         选中、忙碌、请求代次、本地校验
│   │   ├── state/apply.rs   后台结果处理：过期结果丢弃、提示、后续命令
│   │   └── types.rs         Command / JobResult / 视图类型
│   ├── platforms/         平台适配器（每个平台一个目录，互不共享登录文件读写）
│   │   ├── workbuddy/       WorkBuddy 国内版 + 国际版
│   │   ├── minimax/         MiniMax Code 国内版
│   │   ├── zcode/           ZCode 桌面客户端（多登录入口）
│   │   ├── qoder/           Qoder 国内版 + 国际版
│   │   ├── antigravity/     Antigravity 国际版
│   │   └── codex/           Codex 国际版
│   └── ui/                界面层
│       ├── tokens.rs        唯一的产品色板、字级、间距、密度与 DPI 换算
│       ├── system.rs        读取 Windows 外观 → Palette
│       ├── layout.rs        纯布局计算（绘制与命中共用）
│       ├── text.rs          字体、文本测量、圆角绘制
│       ├── draw.rs          自绘按钮与账号行
│       ├── surface.rs       静态区绘制
│       ├── workbench.rs     子控件生命周期、列表子类化、消息分派
│       ├── workbench/       控件与输入分发
│       └── dialog.rs        重命名模态对话框
├── assets/                图标源稿（SVG / PNG / ICO）与资源脚本
├── docs/                  界面规范与截图
├── tests/ui_contract.rs   源码扫描（禁硬编码颜色/字体/UI 层 I/O）+ ICO 结构校验
└── tools/                 export-icon.ps1（SVG → ICO / PNG）、rebuild-exe.cmd（一键构建）
```

## 已知限制

- **仅 Windows**：桌面端面向 Windows 10/11，不做跨平台适配。
- **写流程未在真实客户端验证**：切换、领取、添加、解绑目前只有合成夹具单测；首次在真实客户端使用前请先保存工作。
- **真实屏幕行为未测**：键鼠点击、读屏（UIA / 讲述人）、输入法、跨屏 DPI 切换、最小窗 / 最大化 / 高对比下的手测尚未进行。
- **平台覆盖不均**：WorkBuddy、Qoder（国内 / 国际）、ZCode（单一客户端多登录入口）已完成账号切换写流程；积分与签到领取已接入 WorkBuddy 与 Qoder，ZCode 支持活动套餐查询、单账号/批量领取与可选自动领取（验证码由独立 WebView2 小窗完成，真实领取写操作仍需本人在真实账号验收），其余平台为只读识别与手动指引。
- **协议会变**：所有接口均为逆向得到的非官方协议，客户端升级后可能失效；失效时降级为手动指引，不影响账号切换。
- **阶段四新增功能未在真机验收**：托盘气泡在 Windows 11 专注助手下的表现、`--tray` 隐藏启动、TUI 在真实终端的输出、Codex 0.177 是否接受自定义提供方的 `http_headers`（以及是否默认压缩请求体）、`cloudflared.exe` 的签发者名称、跨机器恢复备份，均只有单元测试与合成夹具覆盖；详见 `docs/research/perch-resident-features.md`。
- **不做的事**：不提供对外公开的匿名网关、批量注册，也不向非本人账号或非授权地址转发凭据；API 反代仅限本机 `127.0.0.1` 且由用户显式启动。

## 贡献

欢迎提 Issue 与 PR。

- **提 Issue**：说明复现步骤、Windows 版本、目标客户端版本与期望结果。涉及界面时请附上主题（浅色/深色/高对比）、DPI 与窗口尺寸。
- **提 PR**：
  - 先跑通本地检查（见 [从源码构建](#从源码构建)）。
  - 提交信息用 conventional commits + 中文描述，一次提交一个主题。
  - 新增依赖需说明必要性、替代方案与 release 体积差异；不因一个动画或图标引入整套 UI 框架。
  - 修改窗口、控件或资源前先读 [界面规范](docs/ui-system.md) 与 [代码约定](CONTRIBUTING.md)。
- **红线**：不得提交真实账号凭据、Token、Cookie、客户端登录文件或含真实账号的截图；开发截图请用合成数据。

## 许可证

项目代码基于 **Apache License 2.0** 开源，详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

- 第三方依赖的完整许可说明见 [NOTICE](NOTICE)，精确版本见 [Cargo.lock](Cargo.lock)。
- 界面字体使用系统自带的 Microsoft YaHei UI，不随项目分发字体文件。
- 本项目与 WorkBuddy、ZCode、Qoder、MiniMax、Antigravity、Codex 等平台的运营方无隶属关系；平台名称与商标归各自所有者所有。

## 第三方组件

| 许可 | 组件 |
| --- | --- |
| MIT OR Apache-2.0 | [windows-sys](https://github.com/microsoft/windows-rs) · [serde](https://github.com/serde-rs/serde) · [serde_json](https://github.com/serde-rs/json) · [itoa](https://github.com/dtolnay/itoa) · [proc-macro2](https://github.com/dtolnay/proc-macro2) · [quote](https://github.com/dtolnay/quote) · [syn](https://github.com/dtolnay/syn) |
| Apache-2.0 OR MIT | [wry](https://github.com/tauri-apps/wry)（仅 ZCode 验证码辅助窗口） · [dpi](https://github.com/rust-windowing/dpi) |
| MIT | [webview2-com](https://github.com/wravery/webview2-rs) |
| MIT OR Apache-2.0 OR Unicode-3.0 | [unicode-ident](https://github.com/dtolnay/unicode-ident) |
| Unlicense OR MIT | [memchr](https://github.com/BurntSushi/memchr) |
| MIT | [zmij](https://github.com/dtolnay/zmij) |

Rust 侧依赖的完整版本清单见 [Cargo.toml](Cargo.toml) / [Cargo.lock](Cargo.lock)。

<div align="center">
  <img src="docs/brand/banner.png" width="60%" alt="CandySweet">
  <p>
    <sub>OraSkyC · CandySweet</sub><br>
    <sub>Copyright © 2026 CandySweet · All Rights Reserved</sub>
  </p>
</div>
