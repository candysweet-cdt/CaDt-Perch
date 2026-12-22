<div align="center">
  <h1>CaDt-Perch</h1>
  <p><b>多平台 AI 账号的栖木 · 快捷账号切换 + 每日积分/签到领取 + 定时任务 + 本机 API 反代</b></p>
  <p>单个 EXE · 全本地 · 无需安装</p>
  <p><a href="https://gitee.com/candysweet-cdt/CaDt-Perch"><img src="https://img.shields.io/badge/repo-Gitee-C71D23" alt="Gitee"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="License"></a> <a href="https://gitee.com/candysweet-cdt/CaDt-Perch/releases"><img src="https://img.shields.io/badge/download-Gitee_Releases-C71D23" alt="Download"></a> <a href="#系统要求"><img src="https://img.shields.io/badge/platform-Windows-0078D6?logo=windows" alt="Platform"></a> <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024_edition-000000?logo=rust" alt="Rust"></a> <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-0.3.0-green" alt="Version"></a></p>
  <p>简体中文 · <a href="CHANGELOG.md">更新日志</a></p>
  <p><a href="#简介">简介</a> · <a href="#功能特性">功能特性</a> · <a href="#平台支持">平台支持</a> · <a href="#快速开始">快速开始</a> · <a href="#使用说明">使用说明</a> · <a href="#数据位置">数据位置</a> · <a href="#从源码构建">从源码构建</a> · <a href="#项目结构">项目结构</a> · <a href="#已知限制">已知限制</a> · <a href="#许可证">许可证</a></p>
</div>

## 简介

同时用几家 AI 编程客户端的人，日常要在「退出当前账号 → 登录另一个 → 回来领今天的积分」之间反复折腾：登录态藏在各自不同的目录里，积分入口散落在客户端深处，换号时还容易忘掉没保存的工作。

CaDt-Perch（栖木）用一个本地绿色程序解决这些麻烦：**账号在这里停一停，随手换一只，顺手把每日积分收了。** 它把多平台账号切换、每日积分 / 签到领取、定时自动领取、御三家（Codex / Claude / Antigravity）账号管理与用量分析、以及只监听本机的 API 反代收进同一个 Windows 原生桌面程序：

- **技术栈**：Rust（edition 2024）+ `egui` / `eframe`（winit 窗口、glow 渲染、AccessKit）自绘界面，`windows-sys` 调用系统 API。主界面不使用 WebView、Electron 或 Node 运行时；唯一例外是 ZCode 领取验证码的独立辅助小窗口（`wry` / 系统 WebView2 Runtime，缺失时降级为在官方客户端手动领取）。
- **体积**：单个 `cadt-perch.exe`，release 构建约 8.1 MB，免安装、不写注册表、不装服务；图标与版本信息由 `build.rs` 编译进 EXE。
- **数据留在本机**：凭据只存本机（Windows DPAPI 加密），不出日志、不进错误提示、不发往非授权地址；所有第三方平台接口均为逆向得到的非官方协议，按「探测失败即降级」设计——积分 / 额度 / 分析失败不影响账号切换。
- **更新内容**：见 [CHANGELOG.md](CHANGELOG.md)。

## 功能特性

### 账号管理

- **多平台账号列表**：每个平台一栏，列出已保存账号、脱敏后的邮箱 / 手机号、剩余额度与今日签到状态；当前客户端登录的账号带「当前使用」标记。支持账号拖拽排序（`Ctrl+↑/↓` 亦可）与「隐藏账号联系方式」开关。
- **一键切换**：确认客户端已退出 → 备份当前登录 → 写回目标账号凭据 → 恢复设备标识 / 登录入口 → 重新拉起客户端；需要时提供「关闭并切换」。
- **添加与导入导出**：把当前登录收进来（「导入当前账号」）、清空登录态后等待手动登录（「添加账号」）、官方 OAuth 授权添加（Codex / Claude / Antigravity / MiniMax 设备码）、API Key 账户（Claude），以及账号文件导入 / 导出。
- **重命名与解绑**：别名 1–80 个字符；解绑默认取消，只移除栖木保存的绑定记录与可核实的托管快照。
- **安全写入**：凭据 / 状态文件写入前先备份，临时文件 + 原子替换；中途失败保留加密恢复记录，不覆盖新状态。
- **切号保留本地会话**：Codex 默认开启（切号前把当前账号会话迁移到「非活动」槽位）；WorkBuddy 提供实验开关（默认关闭，只维护 `session → owner` 归属台账并强校验 schema，失败降级为普通切号）。

### 积分与签到

- **查询**：额度 / 积分与今日签到状态分开显示，离线、未知、需重新登录、暂不可用都与「0 分」区分；过期读数附最近更新时间。
- **领取**：单账号「领取积分」按幂等语义处理重复领取；WorkBuddy、Qoder、MiniMax（国内版）、ZCode 支持列表表头「一键领取」（逐个串行、不切换登录，限流即停）。
- **ZCode 活动套餐**：按套餐领取，遇到交互验证码时弹出独立 WebView2 小窗；主窗口在托盘时改为托盘提醒、超时跳过。

### 定时任务

- 左侧栏置顶「定时任务」页（窄窗收进平台选择菜单），可为 WorkBuddy / Qoder（国内、国际）、MiniMax 国内、ZCode 添加定时领取任务。
- **五种规则**：单次 / 每天 / 每周 / 间隔 / Cron；可限定指定桌面账号。
- **错峰与重试**：默认开启 0–5 分钟随机错峰（10 秒–120 分钟可调）；可选失败自动重试（1–5 次、1/3/5/10 分钟指数退避）。
- **实时状态与记录**：列表显示启停开关、任务名称（留空时显示「平台 · 规则」占位名称）、平台徽标、下次触发时间、错峰 / 重试 / 验证码等待 / 上次结果；右侧可「立即执行」「编辑」「删除（二次确认）」。下方保留最近执行记录。
- **Codex 自动预热接入列表**：Codex 自动预热作为内置任务行「Codex · 自动预热 5h 窗口」出现在列表中（启停开关写回设置、右侧「配置」跳转 Codex 配置页），不写入 `schedules.json`。
- 任务保存在 `%USERPROFILE%\.cadt-perch\schedules.json`（不含凭据，写前留备份）。窗口收进托盘后后台排期照常运行。

### Codex / Claude / Antigravity

- **Codex**：桌面账号快照切换（含关闭并切换）、5 小时 / 一周窗口额度进度、重置卡列表与消费、手动预热与自动预热（5 小时窗口重置后触发，可限定时段 06:00–22:00 与参与账号，在「Codex 配置」页维护）、OAuth 粘贴回调、账号导入导出；CLI 独立配置与桌面账号同一叠加页管理。
- **Claude**：OAuth 凭据切换、API Key 账户（别名 / Base URL / Key / 模型，密钥掩码）、额度查询、OAuth 添加、导入导出。
- **Antigravity**：Google 账号凭据读写（凭据管理器 + 回退文件）、OAuth 添加、额度查询、快照切换、导入导出。

### 账号分析

- 「Codex → 分析」页扫描本机 Codex / Claude / Antigravity 会话日志与反代用量记录，展示累计估算费用、累计 Token、会话数、星期 × 小时活跃热力图、来源 / 项目 / 会话汇总；按文件指纹增量缓存到 `%USERPROFILE%\.cadt-perch\analysis\`。
- 不读取、不上传日志正文；费用按公开 API 价目估算，不是账单（未内置单价的模型只计 Token）。

### 本机 API 反代

- 「Codex → API 反代」页显式启动 / 停止只监听 `127.0.0.1` 的本地服务（默认端口 8787），提供 `/health`、`/v1/models`、`/v1/chat/completions`、`/v1/responses`、`/v1/messages`，支持 SSE 流式翻译与工具调用。
- 上游使用账号库中的 Codex 桌面账号，可选「平均 / 逐个（会话绑定）/ 优先级 / 按余量」策略；支持账号池（限流冷却、单账号停用、运行中定时只读刷新额度）、模型目录与 Responses Lite 兼容改写；本地用量写入 `usage.jsonl`。
- **客户端绑定**：一键把全局 Codex 配置或独立 CLI 配置指向本机反代，再点一次即解除并逐字节还原（本地 Key 明文写入 `config.toml`，覆盖前留备份）。
- **公网访问**：用你自己选定的 `cloudflared.exe`（栖木不代为下载）临时暴露到公网；开启前核对数字签名（签发者非 Cloudflare 则拒绝）并需二次确认，请求仍需本地 Key。请只在需要时开启、用完即停。

### 常驻与提醒

- **系统托盘**：关闭窗口收进通知区域，后台任务继续运行；左键恢复窗口，右键菜单可「显示主窗口 / 退出栖木」。
- **托盘摘要**：汇总「可领 N · 需重新登录 M ｜ 各平台窗口剩余」，有待办时图标带角标；后台额度刷新默认每小时一次。
- **重置倒计时与额度历史**：有重置时间的额度窗口显示「N 小时 N 分后重置」，ZCode 套餐显示「N 分钟后结束」；每次查询自动记入本地历史（保留 90 天），「更多 → 额度历史…」查看最近 7 天曲线与摘要。
- **活动提醒（默认关闭）**：设置页开启后每天在设定时间刷新一次，有可领项或需重新登录时弹托盘气泡；可领套餐 30 分钟内结束时另提醒一次。
- **开机自启（默认关闭）**：开启后登录 Windows 直接收进托盘（启动文件夹快捷方式，不写注册表）。

### 备份与迁移

- 设置页「备份与迁移」把所有平台账号（含登录凭据）与账号排列加密成一个 `.cadt-backup` 文件：口令经 PBKDF2-HMAC-SHA-256 派生，AES-256-GCM 认证加密。**口令只由你保管，忘记后无法解开**，栖木不保存口令。
- 导出前输入两遍口令并确认风险；恢复时先解密预览各平台账号数，再确认导入；只新增或合并，不删除本机已有账号。
- 换机后部分平台的登录凭据与设备或系统账户绑定（如 WorkBuddy 5.13+、MiniMax 的刷新令牌），可能需要在对应客户端重新登录。

### 界面与可达性

- **原生界面**：egui / eframe 自绘，沿用「茶纸与松针」色板与融合标题栏，跟随 Windows 应用主题与高对比度，按 DPI 自动缩放；颜色、字级、间距只在 `src/ui/tokens.rs` 定义。
- **响应式布局**：宽窗显示左侧平台导航（含可折叠的 Codex 分组与底部设置齿轮），窄窗收成一个平台选择按钮；紧凑密度只减留白，不缩小字与焦点环。
- **键盘可达**：`Tab` / `Shift+Tab` 遍历操作区，方向键与 `Home` / `End` 浏览列表 / 平台 / 分段，`Enter` / 空格激活，`F5` 刷新，`Esc` 取消对话框；自绘控件保留可访问名称、角色与状态。
- **状态用文字表达**：成功、警告、失败并列文案，不靠颜色区分；图标全部为内联矢量，不使用 emoji。
- **设置页**：五组卡片——隐私与显示（隐藏账号联系方式、WorkBuddy 切号保留本地会话）、提醒、启动、备份与迁移、关于与更新；只留标题与一行状态，开关 / 输入框 / 按钮可操作。
- **检查更新**：读取 Gitee Releases 的 latest 重定向比较版本号，有新版本时提供「打开发布页」；不在程序内下载、替换或重启。

### 命令行

```text
cadt-perch.exe list   [--platform <平台>]        列出各平台账号（别名、当前使用标记）
cadt-perch.exe status [--platform <平台>]        查询额度与签到状态
cadt-perch.exe claim  [--platform <平台>] --all  领取今日可领积分（需 --all 确认）
cadt-perch.exe switch <平台> <别名或序号>        切换账号（序号来自 list）
cadt-perch.exe tui                              简易交互界面：↑/↓ 选择，Enter 确认，Esc 退出
cadt-perch.exe --tray                           启动后直接收进托盘
cadt-perch.exe --version / --help
```

平台取值：`workbuddy-cn` `workbuddy-intl` `zcode-cn` `qoder-cn` `qoder-intl` `minimax-cn` `minimax-intl` `antigravity-intl` `codex-intl` `claude-intl` `zhipu-qingyan-cn` `trae-cn` `doubao-work-cn`。子命令直接调用平台适配器，不启动界面；主程序已在运行时只提示并退出。

## 平台支持

| 平台 | 区服 | 账号切换 | 积分 / 签到 | 说明 |
| --- | --- | --- | --- | --- |
| **WorkBuddy** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取（含一键领取） | 凭据位置按 5.13 前后版本回退；5.13+ 支持客户端加密信封导入导出；「切号保留本地会话」为实验开关（默认关闭） |
| **Qoder** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取（含一键领取） | Electron `safeStorage` 合并写回；国际版查询 / 领取带客户端设备身份（`umid` 运行时组件，离线签名校验）；定时任务可选 |
| **ZCode** | 单一客户端 · 多登录入口 | ✅ 完整 | ✅ 查询 + 套餐领取（单个 / 一键 / 定时） | 账号徽标区分 BigModel / Z.ai / Z.ai (CN)；验证码由独立 WebView2 小窗完成，缺失时仅给指引 |
| **MiniMax Code** | 国内版 / 国际版 | ✅ 桌面账号快照切换（含关闭并切换）+ CLI 独立配置 | ✅ 桌面账号额度与签到（国内版可领、支持一键领取与定时任务；国际版签到仅指引） | 桌面账号 DPAPI 快照保存 / 切换、OAuth 设备码添加；CLI 配置只启动官方终端、不推断登录 |
| **Codex** | 国际版 | ✅ 桌面账号快照切换（含关闭并切换、可保留本地会话）+ CLI 独立配置 | ✅ 5 小时 / 一周窗口额度、重置卡、预热（无签到） | OAuth 添加、导入导出、定时任务内置「自动预热」行；同一左侧分组还提供「分析」与「API 反代」页 |
| **Claude** | 国际版 | ✅ OAuth 凭据切换 + API Key 账户 | ✅ 额度查询（无签到） | OAuth 授权 / 导入导出；未实现桌面端 Cookie / SQLite 快照切换 |
| **Antigravity** | 国际版 | ✅ Google 账号快照切换 | ✅ 额度查询（无签到） | 凭据管理器 + 回退文件读写、OAuth 添加、导入导出；预热暂未实现 |
| **智谱清言** | 国内版 | —（首版不改写登录文件） | ✅ 每日登录积分查询 + 签到状态核对（只读，不代领） | 从清言客户端 Cookie 库导入当前账号并保存为 DPAPI 账号快照，支持导入导出；Cookie 库被占用或只有加密 Cookie 时降级为「暂不可用」；不切换、不代领 |
| **TRAE** | 中国版 | —（首版不改写登录文件） | ✅ 积分查询 + 每日签到领取 | 从可读的旧版 CLI / 明文 token 导入当前账号并保存为 DPAPI 账号快照，支持导入导出；桌面端 `storage.json` 的 `byteCrypto` 加密登录态不解析；同一设备每天只允许一个账号签到 |
| **豆包工作** | 国内版 | —（仅官方客户端内操作） | —（仅官方指引） | 仅本机检测与官方入口指引，预留空账号库；不读取加密登录态、不代领、不改写 User Data |

所有第三方平台接口均为**逆向得到的非官方协议**，可能随客户端升级失效。栖木按「探测失败即降级」：积分或签到读不到时显示「暂不可用」，账号切换照常可用；不会把「查看指引」当成「已切换」或「已领取」。

## 快速开始

### 下载

在 [Gitee Releases](https://gitee.com/candysweet-cdt/CaDt-Perch/releases) 下载最新的 `cadt-perch.exe`。仓库源码可能超前于最新发行版，稳定使用请以 Releases 为准。当前不提供安装包：直接运行单文件 exe 即可。

### 系统要求

- Windows 10 / 11（x64）。
- 不需要管理员权限，不需要另装 Node / 数据库 / 解释器。
- ZCode 验证码小窗使用系统 WebView2 Runtime（Windows 11 与新版 Windows 10 通常已随 Edge 安装）；缺失或初始化失败时自动降级为在 ZCode 官方客户端领取。
- 目标客户端需自行安装并至少登录过一次；栖木不代替你在客户端完成首次登录。

### 首次使用

1. 双击 `cadt-perch.exe` 打开主窗口。
2. 在左侧选平台（窄窗用页面顶部的平台选择按钮），如 WorkBuddy，再选「国内版 / 国际版」。
3. 点「导入当前账号」收录当前登录；需要第二个账号时点「添加账号」，在客户端里完成登录后刷新列表。
4. 选中账号后点「切换并启动」换号，或点「领取积分」收下今天的积分；也可以在「定时任务」页设置每天自动领取。

> 切换、添加、解绑前请先在客户端里保存工作并退出客户端。除「关闭并切换」外，栖木不会强制结束进程。

## 使用说明

### 工作台

| 区域 | 内容 |
| --- | --- |
| 左侧导航 | 顶部为「定时任务」，下方为各平台行，窄窗收成平台选择按钮。WorkBuddy、Qoder、MiniMax Code 在标题旁切换国内版 / 国际版（只切换视图，不切换客户端账号）；Codex 分组下含「账号 / 配置 / 分析 / API 反代」；底部版本号与设置齿轮 |
| 顶部 | 平台名与区服、客户端版本与运行状态、「刷新」「导入当前账号」「添加账号」等操作 |
| 账号列表 | 别名、脱敏联系方式、额度 / 积分与更新时间、今日签到状态；选中行用左侧标记表示；支持拖拽排序 |
| 底部 | 所选账号、次要操作「更多」（重命名 / 解绑 / 移动 / 额度历史 / 导入导出等）、「领取积分」、「切换并启动」 |
| 提示行 | 成功、警告、失败原因与下一步；空列表时给出引导说明 |

### 键盘

| 按键 | 作用 |
| --- | --- |
| `Tab` / `Shift+Tab` | 在操作区之间移动焦点 |
| `←` / `→` / `Home` / `End` | 在分段控件（区服、账号策略等）中切换 |
| `↑` / `↓` / `Home` / `End` | 在账号列表、平台导航或菜单中移动 |
| `Enter` / 双击 | 对选中账号执行主操作（切换并启动） |
| `空格` | 打开获得焦点的按钮 |
| `Ctrl+↑` / `Ctrl+↓` | 调整所选账号排序 |
| `F5` | 刷新当前平台的账号列表与状态 |
| `Esc` | 关闭对话框 / 菜单（等同取消） |

### 数据位置

| 内容 | 位置 |
| --- | --- |
| 栖木状态与账号库 | `%USERPROFILE%\.cadt-perch` |
| 设置 | `%USERPROFILE%\.cadt-perch\settings.json` |
| 定时任务（写前留备份） | `%USERPROFILE%\.cadt-perch\schedules.json` |
| 额度历史（保留 90 天） | `%USERPROFILE%\.cadt-perch\history\<平台>.jsonl` |
| 账号分析缓存 | `%USERPROFILE%\.cadt-perch\analysis\events-cache.json` |
| 反代设置、本地 Key 与用量 | `%USERPROFILE%\.cadt-perch\proxy\`（用量 `usage.jsonl`） |
| 整库备份文件 | 导出时由你选择保存位置；文件已加密，口令不写入任何文件 |
| 凭据保护 | Windows DPAPI，只有保存它的 Windows 账户能解开 |
| 目标客户端登录文件 | 各平台适配器按「版本探测 + 兼容回退」解析，不写死单一版本路径 |

栖木不读取、不记录、不外传凭据正文：日志只记操作类型、耗时与脱敏错误类别，错误提示不含 Token、Cookie 或完整账号。

### 界面预览

> 以下为较早版本（0.1.x）的界面截图，数据为合成数据，不含真实账号信息；当前版本另有定时任务页、Codex 配置 / 分析 / API 反代页与设置页，以实际程序为准。

| 工作台（浅色主题） | 工作台（深色主题） |
| --- | --- |
| ![工作台（浅色）](docs/screenshots/workbench-light.png) | ![工作台（深色）](docs/screenshots/workbench-dark.png) |
| **只读平台的手动指引** | **紧凑布局**：窄窗收成平台选择按钮，「更多」收纳次要操作 |
| ![手动指引](docs/screenshots/guide.png) | ![紧凑布局](docs/screenshots/compact.png) |

## 文档

| 文档 | 内容 |
| --- | --- |
| [界面规范](docs/ui-system.md) | 颜色用途、字级、密度、焦点、图标与界面验收矩阵 |
| [代码约定](CONTRIBUTING.md) | Rust / egui / Win32 边界、资源配对、异步与错误处理、本地检查入口 |
| [项目规则](AGENTS.md) | 产品范围、技术栈选型、架构约定 |
| [CHANGELOG.md](CHANGELOG.md) | 版本变更记录 |
| [NOTICE](NOTICE) | 第三方组件与许可说明 |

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

一键构建（格式检查 → Clippy → 测试 → release 构建，并把便携副本复制到根目录 `cadt-perch.exe`）：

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
│   ├── main.rs            eframe 宿主：单实例、窗口与托盘、字体、后台结果 drain 与定时重绘
│   ├── cli/               命令行子命令（list / status / claim / switch / tui）与控制台接管
│   ├── core/              平台无关公共层：DPAPI / 加密、原子写与备份、进程、HTTP、WinHTTP、
│   │                      定时规则与 Cron、设置、托盘与角标、自动启动、单实例、更新检查
│   ├── app/               应用层：纯状态机、后台任务控制、定时任务（scheduler/）、Codex 预热、
│   │                      反代账号池与隧道、额度历史、整库备份、设置页数据、文件对话框
│   ├── platforms/         平台适配器（各自独立读写登录文件）：workbuddy、qoder、zcode、
│   │                      minimax、antigravity、codex、claude、qingyan、trae、doubao
│   ├── analysis/          本地会话日志与反代用量的 Token 统计和费用估算
│   ├── proxy/             本机 API 反代：HTTP/1.1 服务、协议转换、模型目录、账号池、隧道
│   ├── captcha/           ZCode 领取验证码的独立 WebView2 小窗
│   └── ui/                egui 界面：tokens / theme / system、自绘控件、workbench、各页面与对话框
├── assets/                图标源稿（SVG / PNG / ICO）与资源脚本
├── docs/                  界面规范、浏览器别名说明、界面截图
├── tests/ui_contract.rs   源码扫描（禁硬编码颜色 / 字体 / UI 层 I/O）+ ICO 结构校验
└── tools/                 export-icon.ps1（SVG → ICO / PNG）、rebuild-exe.ps1（一键构建）
```

## 已知限制

- **仅 Windows**：面向 Windows 10 / 11，不做跨平台适配。
- **未在真实账号上全量验收的写操作**：切换、添加、解绑、领取等主要由单元测试与合成夹具覆盖；建议首次在真实客户端使用前先保存工作，并在小号上确认。
- **真实屏幕行为未测**：读屏（UIA / 讲述人）、输入法、跨屏 DPI 切换、高对比桌面、最小窗 / 最大化下的手测尚未完整进行。
- **协议会变**：所有接口均为逆向得到的非官方协议，客户端升级后可能失效；失效时降级为手动指引或「暂不可用」，不影响账号切换。
- **部分功能未在真机验收**：托盘气泡在 Windows 11 专注助手下的表现、`--tray` 隐藏启动、TUI 在真实终端的输出、`cloudflared.exe` 的签发者名称、跨机器恢复备份、Qoder 国际版设备身份的真实领取，以及智谱清言 / TRAE / 豆包三个首版平台与真实客户端数据的交互，均只有单元测试与合成夹具覆盖。
- **尚未实现**：任务栏额度组件、图片接口、Claude Desktop 凭据快照切换、Antigravity 预热；浏览器登录别名模块已停用（界面不再启用）。
- **不做的事**：不提供对外公开的匿名网关、批量注册，也不向非本人账号或非授权地址转发凭据；API 反代默认只监听 `127.0.0.1` 且由用户显式启动。

## 贡献

欢迎提 Issue 与 PR。

- **提 Issue**：说明复现步骤、Windows 版本、目标客户端版本与期望结果。涉及界面时请附上主题（浅色 / 深色 / 高对比）、DPI 与窗口尺寸。
- **提 PR**：
  - 先跑通本地检查（见 [从源码构建](#从源码构建)）。
  - 提交信息用 conventional commits + 中文描述，一次提交一个主题。
  - 新增依赖需说明必要性、替代方案与 release 体积差异；不因一个动画或图标引入整套 UI 框架。
  - 修改窗口、控件或资源前先读 [界面规范](docs/ui-system.md) 与 [代码约定](CONTRIBUTING.md)。
- **红线**：不得提交真实账号凭据、Token、Cookie、客户端登录文件或含真实账号的截图；开发截图请用合成数据。

## 许可证

项目代码基于 **Apache License 2.0** 开源，详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

- 第三方依赖的许可说明见 [NOTICE](NOTICE)，精确版本见 [Cargo.lock](Cargo.lock)。
- 界面字体使用系统自带的 Microsoft YaHei UI，不随项目分发字体文件。
- 本项目与 WorkBuddy、ZCode、Qoder、MiniMax、Antigravity、Codex、Claude、智谱清言、TRAE、豆包等平台的运营方无隶属关系；平台名称与商标归各自所有者所有。

## 第三方组件

直接依赖：

| 许可 | 组件 |
| --- | --- |
| MIT OR Apache-2.0 | [windows-sys](https://github.com/microsoft/windows-rs) · [serde](https://github.com/serde-rs/serde) · [serde_json](https://github.com/serde-rs/json) · [egui](https://github.com/emilk/egui) · [eframe](https://github.com/emilk/egui) · [image](https://github.com/image-rs/image) |
| MIT OR Apache-2.0 OR Zlib | [raw-window-handle](https://github.com/rust-windowing/raw-window-handle) |
| Apache-2.0 OR MIT | [wry](https://github.com/tauri-apps/wry)（仅 ZCode 验证码辅助窗口） |
| BSL-1.0 | [clipboard-win](https://github.com/DoumanAsh/clipboard-win) |

完整依赖（含传递依赖）的精确版本见 [Cargo.lock](Cargo.lock)，许可说明见 [NOTICE](NOTICE)。

<div align="center">
  <img src="docs/brand/banner.png" width="60%" alt="CandySweet">
  <p>
    <sub>OraSkyC · CandySweet</sub><br>
    <sub>Copyright © 2026 CandySweet · All Rights Reserved</sub>
  </p>
</div>
