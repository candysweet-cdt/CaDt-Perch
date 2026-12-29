<div align="center">
  <h1>CaDt-Perch · 栖木</h1>
  <p><b>多平台 AI 账号的栖木 · 快捷切号 · 每日积分 / 签到领取 · 定时任务 · 本机 API 反代</b></p>
  <p>单个 EXE · 全本地 · 免安装 · Windows 原生桌面端</p>
  <p>
    <a href="https://perch.candysweet.top"><img src="https://img.shields.io/badge/官网-perch.candysweet.top-1f8a70" alt="官网"></a>
    <a href="https://gitee.com/candysweet-cdt/CaDt-Perch"><img src="https://img.shields.io/badge/repo-Gitee-C71D23" alt="Gitee"></a>
    <a href="https://gitee.com/candysweet-cdt/CaDt-Perch/releases"><img src="https://img.shields.io/badge/download-Releases-C71D23" alt="Download"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MITNC--1.1-red.svg" alt="License: MITNC-1.1"></a>
    <a href="#系统要求"><img src="https://img.shields.io/badge/platform-Windows%2010%2F11-0078D6?logo=windows" alt="Platform"></a>
    <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024_edition-000000?logo=rust" alt="Rust"></a>
    <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-0.3.8-green" alt="Version"></a>
  </p>
  <p>
    <a href="https://perch.candysweet.top"><b>官网</b></a> ·
    <a href="CHANGELOG.md">更新日志</a> ·
    <a href="#简介">简介</a> ·
    <a href="#功能特性">功能特性</a> ·
    <a href="#平台支持">平台支持</a> ·
    <a href="#快速开始">快速开始</a> ·
    <a href="#命令行">命令行</a> ·
    <a href="#数据位置">数据位置</a> ·
    <a href="#从源码构建">从源码构建</a> ·
    <a href="#已知限制">已知限制</a>
  </p>
</div>

## 简介

同时用几家 AI 客户端的人，每天都要在「退出当前账号 → 登录另一个 → 回来领今天的积分」之间来回折腾：登录态藏在不同目录，积分入口在客户端深处，换号时还容易忘掉没保存的工作。

CaDt-Perch（栖木）用一个本地绿色程序解决这些：**账号在这里停一停，随手换一只，顺手把每日积分收了。**

- **一个 EXE 搞定**：Rust（edition 2024）+ `egui` / `eframe` 自绘界面，release 约 8 MB，不写注册表、不装服务、不依赖 Node / WebView / 数据库。
- **数据留在本机**：凭据用 Windows DPAPI 加密，只存本机，不进日志、不进错误提示、不发往非授权地址。
- **失败即降级**：所有第三方接口均为逆向得到的非官方协议；积分 / 额度 / 分析读不到时显示「暂不可用」，不影响账号切换。
- **官网**：[perch.candysweet.top](https://perch.candysweet.top)（功能说明、文档与下载入口）。

## 功能特性

### 全平台总览

- 启动默认打开「总览」。宽窗从侧栏顶部返回，窄窗从「选择平台」进入。「今日」显示桌面账号数、今日已领、待领取、需重新登录、当前账号额度与今日用量。点击「查看」只定位到对应账号，切号仍需另行确认。
- 「全部账号」按平台列出桌面账号。总数包含已冻结账号，待办、账号明细、提醒和日历跳过已冻结账号。独立 CLI 配置不计入桌面账号。按 `F5` 或点击刷新可重新读取空闲平台并扫描本机用量。
- 「重置日历」按本地日期与时间排列平台返回的下一次重置，支持筛选日期。过期读数标明「上次读数」，已过去的重置点自动移出日历，不推算后续周期。
- 在「设置 → 提醒」开启「额度预警」，初始阈值为剩余 20%，可改为 1–100%。预警只使用成功查询到的百分比读数，沿用后台或手动刷新。相同窗口内至少相隔 10 分钟的两次读数可估算能否撑到重置，额度回升、重置变化或样本跨度超过 24 小时会重新估算。预警显示在今日待办里，进入预警状态时发送托盘通知。预警默认关闭。

### 账号管理

- **一栏一个平台**：列出已保存账号（脱敏邮箱 / 手机号）、剩余额度与今日签到状态，当前登录账号带「当前使用」标记；支持拖拽排序（`Ctrl+↑/↓`）与「隐藏账号联系方式」开关。
- **一键切换**：确认客户端已退出 → 备份当前登录 → 写回目标凭据 → 恢复设备标识 / 登录入口 → 重新拉起客户端；需要时提供「关闭并切换」。
- **添加与导入导出**：导入当前账号、清空后手动登录（添加账号）、官方 OAuth / 设备码（Codex、Claude、Antigravity、MiniMax）、API Key 账户（Claude），以及账号文件导入 / 导出。
- **安全写入**：重命名（1–80 字）与解绑；写任何凭据前先备份，临时文件 + 原子替换，中途失败保留加密恢复记录。
- **切号保留本地会话**：Codex 默认开启；WorkBuddy 为实验开关（默认关闭，仅维护 `session → owner` 归属台账并强校验 schema，失败降级为普通切号）。

### 积分与签到

- **查询与领取**：额度 / 积分与今日签到状态分开显示，离线、需重新登录、暂不可用都与「0 分」区分；过期读数附更新时间。
- **一键领取**：WorkBuddy、Qoder（国内 / 国际）、MiniMax 国内、ZCode 支持列表表头「一键领取」——逐个串行、不切换登录、限流即停。
- **ZCode 活动套餐**：按套餐领取，遇到交互验证码时弹出独立 WebView2 小窗；主窗口在托盘时改为托盘提醒、超时跳过。

### 定时任务

- 左侧栏「总览」下的「定时任务」页（窄窗收进平台选择菜单），支持 WorkBuddy、Qoder、MiniMax 国内、ZCode。
- **五种规则**：单次 / 每天 / 每周 / 间隔 / Cron，可限定指定桌面账号。
- **错过任务补执行** 在任务编辑框的「防高峰与容错」内按任务开启，默认关闭。原有 15 分钟宽限期仍有效。超过宽限期后，启动或唤醒时只补当天最近一次未处理的计划，不逐条追赶，不另加随机延迟。仅检查开启后到点的计划，停用期间不补。普通签到须先确认可领，ZCode 只处理当前可领的活动套餐。结果在最近执行记录中标为「补执行」。
- **错峰与重试**：默认 0–5 分钟随机错峰（10 秒–120 分钟可调）；可选失败重试（1–5 次、1/3/5/10 分钟指数退避）。
- 列表显示启停开关、下次触发时间、错峰 / 重试 / 验证码等待与上次结果，右侧「立即执行 / 编辑 / 删除（二次确认）」，下方保留最近执行记录。
- **Codex 自动预热**以内置任务行「Codex · 自动预热 5h 窗口」出现（不写入 `schedules.json`，右侧「配置」跳转 Codex 配置页）。
- 任务保存在 `%USERPROFILE%\.cadt-perch\schedules.json`（不含凭据，写前留备份）；窗口收进托盘后照常运行。

### Codex / Claude / Antigravity

**Codex → 配置 → 重置检测与通知**：默认关闭，独立勾选桌面订阅账号，每 30 分钟检查一次（可设 5–1440 分钟）。栖木运行时生效，隐藏到托盘仍可检测。首次只记录现状；以后新出现可用重置卡，或原定周重置前剩余额度增加至少 5 个百分点（如 20% 到 25%）并在约一分钟后复查确认，会发送 Windows 托盘提醒。配置页保留最近 100 条本地记录，系统拦截通知时仍可查看。

不监听 5h，不提醒正常跨周，不自动用卡。在栖木内主动用卡成功或提交结果不确定后，下一次有效周读数只重建基线。其他客户端用卡无法与平台恢复区分。轮询只能看到采样间净变化，期间已被消耗的额度可能无法发现。关闭或取消勾选后重新启用，不补报停用期间变化。

- **Codex**：桌面账号快照切换（含关闭并切换）、5 小时 / 一周窗口额度、重置卡列表与消费、手动与自动预热（5 小时窗口重置后触发，可限定时段与账号）、OAuth 粘贴回调、账号导入导出；CLI 独立配置与桌面账号同页管理。
- **Claude**：OAuth 凭据切换、API Key 账户（别名 / Base URL / Key / 模型，密钥掩码）、额度查询、OAuth 添加、导入导出。
- **Antigravity**：Google 账号凭据读写（凭据管理器 + 回退文件）、OAuth 添加、额度查询、快照切换、导入导出。

### 用量分析

- 从「总览 → 用量分析」或「Codex → 分析」进入。栖木扫描本机 Codex / Claude / Antigravity 会话日志与反代用量记录，展示累计估算费用、累计 Token、会话数、星期 × 小时活跃热力图、来源 / 项目 / 会话汇总；按文件指纹增量缓存到 `%USERPROFILE%\.cadt-perch\analysis\`。
- 「趋势」切换近 14 天、12 周、12 个月的 Token 与费用，包含当前周期。每日 CSV 只含有记录的本地日期和数值汇总，不写项目路径、会话或账号标识。「周报」自动汇总本周至今和上周的用量、费用与项目费用前三，周一为一周起点。「明细」按 Token 显示模型占比，按估算费用排列项目。
- 缓存命中率按命中的输入 Token 占总输入的比例计算。估算节省按普通输入与缓存输入的单价差计算，缺少缓存字段的记录无法推断命中量。费用按模型单价估算，实际金额以平台账单为准。缺少单价时只统计 Token。
- 「计价」可设置每月整数美元预算，0 表示关闭。按完整模型名自定义每百万 Token 的普通输入、缓存输入和输出单价，保存后重新估算全部历史。「总览」首次显示时在后台扫描，主窗口可见时每小时更新。启用预算后，托盘运行期间也会扫描，同一运行期每月首次达到预算时提醒，不会中断使用。统计保存在本机，不上传会话正文。

### 本机 API 反代

- 「Codex → API 反代」页显式启动 / 停止只监听 `127.0.0.1` 的本地服务（默认端口 8787）：`/health`、`/v1/models`、`/v1/chat/completions`、`/v1/responses`、`/v1/messages`，支持 SSE 流式翻译与工具调用。
- 上游使用账号库中的 Codex 桌面账号，策略可选「平均 / 逐个（会话绑定）/ 优先级 / 按余量」；账号池支持限流冷却、单账号停用、运行中只读刷新额度；本地用量写入 `usage.jsonl`。
- **客户端绑定**：一键把全局 Codex 配置或独立 CLI 配置指向本机反代，再点一次解除并逐字节还原（本地 Key 明文写入 `config.toml`，覆盖前留备份）。
- **公网访问**：用用户自己选定的 `cloudflared.exe`（栖木不代为下载）临时暴露到公网；开启前核对数字签名并需二次确认，请求仍需本地 Key。请只在需要时开启、用完即停。

### 常驻与提醒

- **系统托盘**：关闭窗口收进通知区域，后台任务照常运行；左键恢复窗口，右键「显示主窗口 / 退出栖木」。
- **托盘摘要**：汇总「可领 N · 需重新登录 M ｜ 各平台窗口剩余」，待办时图标带角标；后台额度刷新默认每小时一次。
- **重置倒计时与额度历史**：窗口显示重置倒计时、ZCode 套餐显示结束倒计时；每次读数记入本地历史（保留 90 天），账号行「…」菜单（按分组位于二级菜单，如「额度与维护 → 额度历史…」）查看最近 7 天曲线。
- **活动提醒**（默认关闭）：每日定时刷新一次，有可领项或需重新登录时弹托盘气泡；可领套餐 30 分钟内结束时另提醒。
- **开机自启**（默认关闭）：启动文件夹快捷方式（`--tray`），不写注册表。

### 备份与迁移

- 设置页「备份与迁移」将所有平台账号（含凭据）与排列加密为一个 `.cadt-backup` 文件：PBKDF2-HMAC-SHA-256（60 万次）+ AES-256-GCM。**口令只由你保管，忘记无法解开。**
- 导出需输入两遍口令并确认风险；恢复先解密预览各平台账号数，再确认导入；只新增或合并，不删除本机已有账号。
- 换机后部分平台凭据与设备 / 系统账户绑定（如 WorkBuddy 5.13+、MiniMax 刷新令牌），可能需在对应客户端重新登录。

### 界面与可达性

- **原生界面**：egui / eframe 自绘，沿用「茶纸与松针」色板与融合标题栏；外观主题默认跟随 Windows，也可在设置页选择「跟随系统 / 浅色 / 深色」（立即生效并保存），高对比度时优先使用系统高对比配色；按 DPI 缩放，颜色、字级、间距只在 `src/ui/tokens.rs` 定义。
- **设置页**：五组卡片——隐私与显示（外观主题、隐藏账号联系方式、切号时保留本地会话）、提醒、启动、备份与迁移、关于与更新；每行只留标题与一行状态。
- **响应式**：宽窗显示左侧平台导航，窄窗收成平台选择按钮；紧凑密度只减留白，不缩小字与焦点环。
- **键盘可达**：`Tab` / `Shift+Tab` 移动焦点，方向键与 `Home` / `End` 浏览，`Enter` / 空格激活，`F5` 刷新，`Esc` 取消；自绘控件保留可访问名称、角色与状态。
- **状态用文字表达**：成功、警告、失败并列文案，不靠颜色区分；图标全部为内联矢量，不使用 emoji。
- **检查更新**：设置页可开启「自动检查更新」（默认开启：启动或开启开关时检查一次，之后每 6 小时一次）；侧栏底部版本号可点击手动检查；发现新版本时设置图标左侧出现「更新」按钮，点击打开发布页，不在程序内下载或替换。

## 平台支持

| 平台 | 区服 | 账号切换 | 积分 / 签到 | 说明 |
| --- | --- | --- | --- | --- |
| **WorkBuddy** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取（含一键） | 凭据按 5.13 前后版本回退；5.13+ 支持客户端加密信封导入导出；「切号保留本地会话」为实验开关 |
| **Qoder** | 国内版 / 国际版 | ✅ 完整 | ✅ 查询 + 领取（含一键） | Electron `safeStorage` 合并写回；国际版带设备身份（`umid` 组件，离线签名校验）；支持定时任务 |
| **ZCode** | 单一客户端 · 多入口 | ✅ 完整 | ✅ 查询 + 套餐领取（单个 / 一键 / 定时） | 账号徽标区分 BigModel / Z.ai / Z.ai (CN)；验证码由独立 WebView2 小窗完成，缺失时仅给指引 |
| **MiniMax Code** | 国内版 / 国际版 | ✅ 桌面快照切换（含关闭并切换）+ CLI 配置 | ✅ 桌面额度与签到（国内版可领 / 一键 / 定时；国际版仅指引） | DPAPI 快照、OAuth 设备码添加；CLI 配置只启动官方终端、不推断登录 |
| **Codex** | 国际版 | ✅ 桌面快照切换（含关闭并切换、可保留会话）+ CLI 配置 | ✅ 5 小时 / 一周窗口额度、重置卡、预热（无签到） | OAuth 添加、导入导出、内置「自动预热」任务行；同分组含「分析」「API 反代」页 |
| **Claude** | 国际版 | ✅ OAuth 凭据切换 + API Key 账户 | ✅ 额度查询（无签到） | OAuth 授权 / 导入导出；未实现桌面端 Cookie / SQLite 快照切换 |
| **Antigravity** | 国际版 | ✅ Google 账号快照切换 | ✅ 额度查询（无签到） | 凭据管理器 + 回退文件、OAuth 添加、导入导出；预热暂未实现 |
| **智谱清言** | 国内版 | —（不改写登录文件） | 只读查询积分 + 签到状态核对（不代领） | 从客户端 Cookie 库导入为 DPAPI 快照，支持导入导出；Cookie 库被占用或仅加密 Cookie 时「暂不可用」 |
| **TRAE** | 中国版 | —（不改写登录文件） | 积分查询 + 每日签到领取 | 从可读的旧版 CLI / 明文 token 导入为 DPAPI 快照；不解析 `byteCrypto` 加密登录态；同设备每天仅一个账号可签到 |
| **豆包工作** | 国内版 | —（仅官方客户端内操作） | —（仅官方指引） | 仅本机检测与官方入口指引，预留空账号库；不读取登录态、不代领、不改写 User Data |

> 所有第三方接口均为逆向得到的非官方协议，可能随客户端升级失效。失效时降级为手动指引或「暂不可用」，账号切换不受影响；不会把「查看指引」当成「已切换」或「已领取」。

## 快速开始

### 下载

- 官网：[perch.candysweet.top](https://perch.candysweet.top)
- [Gitee Releases](https://gitee.com/candysweet-cdt/CaDt-Perch/releases)

下载最新的 `cadt-perch.exe` 直接运行即可；仓库源码可能超前于最新发行版，稳定使用以 Releases 为准。不提供安装包。

### 系统要求

- Windows 10 / 11（x64），无需管理员权限，无需另装 Node / 数据库 / 解释器。
- ZCode 验证码小窗使用系统 WebView2 Runtime（Win11 与新版 Win10 通常已随 Edge 安装）；缺失或初始化失败时自动降级为在官方客户端领取。
- 目标客户端需自行安装并至少登录过一次。

### 首次使用

1. 双击 `cadt-perch.exe` 打开「总览」。
2. 在左侧选平台与区服（窄窗用顶部平台选择按钮）。
3. 点「导入当前账号」收录当前登录；需要第二个账号时点「添加账号」，在客户端完成登录后刷新列表。
4. 选中账号后点「切换并启动」换号，或点「领取积分」；也可在「定时任务」页设置每天定时领取。

> 切换、添加、解绑前请先保存工作并退出客户端。除「关闭并切换」外，栖木不会强制结束进程。

## 命令行

```text
cadt-perch.exe list    [-p <平台>]                        列出账号（别名、当前使用标记、已冻结）
cadt-perch.exe status  [-p <平台>]                        查询额度、今日签到与可领的活动套餐
cadt-perch.exe claim   [-p <平台>] [--all]                领取今日积分 / 签到（不带 --all 只列出可领取的账号）
cadt-perch.exe claim   <平台> <别名或序号>                 只领取这一个账号
cadt-perch.exe switch  <平台> <别名或序号> [--close]       切换账号（序号来自 list；--close 先关闭运行中的客户端）
cadt-perch.exe switch  <平台> --next [--close]            轮换到下一个账号
cadt-perch.exe detect  [-p <平台>]                        客户端是否安装、版本与是否在运行
cadt-perch.exe usage   [--top <数量>]                     Token 用量分析（只读本机会话日志）
cadt-perch.exe history <平台> <别名或序号> [--days <天数>]  最近几天的额度趋势与消耗速度
cadt-perch.exe account rename|remove|import-current|freeze|unfreeze <平台> <别名或序号>
cadt-perch.exe account export <平台> --out <文件> --yes    导出账号库（含明文凭据）
cadt-perch.exe account import <平台> --file <文件>         从导出文件导入
cadt-perch.exe tui                                        简易交互界面：↑/↓ 选择，Enter 确认，c 领取，r 刷新，Esc 退出
cadt-perch.exe --tray                                     启动 GUI 并直接收进托盘
cadt-perch.exe --version / --help
```

平台取值：`workbuddy-cn` `workbuddy-intl` `zcode-cn` `qoder-cn` `qoder-intl` `minimax-cn` `minimax-intl` `antigravity-intl` `codex-intl` `claude-intl` `zhipu-qingyan-cn` `trae-cn` `doubao-work-cn`。子命令直接调用平台适配器，不打开界面；主程序已在运行时提示后照常执行，账号库的写操作沿用各平台自己的文件锁，完成后请在主窗口刷新。`help <子命令>` 查看单个子命令的用法。

- `--json`：`list` / `status` / `detect` / `usage` / `history` 以 JSON 输出，只含平台、别名、按设置脱敏的联系方式和状态，不含账号内部标识与凭据；提示与诊断走标准错误。
- 退出码：`0` 成功；`1` 命令没有执行成功（平台调用出错、被拒绝、操作中断）；`2` 用法错误；`3` 一个账号都没有。额度「不可用」「需重新登录」是查到的状态，不算查询失败，需要区分时读 `--json` 里的 `state` 与 `reason`。
- 批量领取跳过已冻结的账号，平台要求限流时停止该平台剩余的账号；显式指定账号的单次领取不受冻结影响。
- `account freeze` / `account unfreeze` 在主程序运行时拒绝执行：主程序使用内存里的设置，命令行的修改会被它下次保存时覆盖，也不会立即生效。
- `account export` 必须显式指定输出文件并加 `--yes`，目标文件已存在时不覆盖。

## 数据位置

| 内容 | 位置 |
| --- | --- |
| 栖木状态与账号库 | `%USERPROFILE%\.cadt-perch` |
| 设置 | `%USERPROFILE%\.cadt-perch\settings.json` |
| 定时任务（写前留备份） | `%USERPROFILE%\.cadt-perch\schedules.json` |
| 额度历史（保留 90 天） | `%USERPROFILE%\.cadt-perch\history\<平台>.jsonl` |
| 账号分析缓存 | `%USERPROFILE%\.cadt-perch\analysis\events-cache.json` |
| 反代设置、本地 Key 与用量 | `%USERPROFILE%\.cadt-perch\proxy\`（用量 `usage.jsonl`） |
| 整库备份文件 | 导出时自行选择位置；已加密，口令不写入任何文件 |
| 凭据保护 | Windows DPAPI，仅保存它的 Windows 账户可解开 |
| 目标客户端登录文件 | 各平台适配器按「版本探测 + 兼容回退」解析，不写死单一版本路径 |

栖木不读取、不记录、不外传凭据正文：日志只记操作类型、耗时与脱敏错误类别，错误提示不含 Token、Cookie 或完整账号。

### 界面预览

> 截图为 0.3.0 实际界面与真实运行数据；账号名称、手机号、邮箱与本地 API Key 已打码，积分、定时任务、用量统计等为真实读数，仅作展示参考。浅色与深色主题由设置页的「外观主题」切换。

| 工作台（浅色主题） | 工作台（深色主题） |
| --- | --- |
| ![工作台（浅色）](docs/screenshots/workbench-light.png) | ![工作台（深色）](docs/screenshots/workbench-dark.png) |
| **定时任务**：任务列表与最近执行记录 | **设置页**：外观主题（跟随系统 / 浅色 / 深色）、提醒与启动 |
| ![定时任务](docs/screenshots/tasks.png) | ![设置页](docs/screenshots/settings.png) |
| **Codex 分析**：本机会话与反代用量的估算 | **API 反代**：仅监听本机，默认未启动 |
| ![账号分析](docs/screenshots/analysis.png) | ![API 反代](docs/screenshots/proxy.png) |
| **紧凑布局**：窄窗收成平台选择按钮，「更多」收纳次要操作 | |
| ![紧凑布局](docs/screenshots/compact.png) | |

## 从源码构建

前置条件：Windows 10 / 11（x64）、Rust stable（edition 2024 需 1.85+）、MSVC 工具链 + Windows SDK 的 `rc.exe`（或 MinGW 的 `windres`）。

```bash
git clone https://gitee.com/candysweet-cdt/CaDt-Perch.git
cd CaDt-Perch
cargo build --release --locked
# 产物：target/release/cadt-perch.exe
```

- 找不到 `rc.exe` 时可用环境变量 `RC` 指向完整路径；MinGW 用 `WINDRES` 或 PATH 中的 `windres`。
- 普通构建只读取已导出的 `assets/perch.ico`，不需要 Node、网络字体或运行时图片目录。
- 只有修改图稿时才运行 `powershell.exe -NoProfile -NonInteractive -File .\tools\export-icon.ps1`，并把 ICO 与 PNG 一起提交。

一键构建（格式检查 → Clippy → 测试 → release 构建，并复制便携副本到根目录 `cadt-perch.exe`）：

```bat
tools\rebuild-exe.cmd
```

支持 `-SkipTest`、`-KeepRunning`（不停运行中的实例，改名让路后替换）、`-NoWaitKey`。

提交前的本地检查：

```bash
cargo fmt -- --check
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo build --release --locked
```

依赖已缓存时后三条可加 `--offline`。尚无远程 CI，以上即本地检查入口。

## 项目结构

```text
CaDt-Perch/
├── src/
│   ├── main.rs            eframe 宿主：单实例、窗口与托盘、字体、后台结果 drain 与定时重绘
│   ├── cli/               命令行子命令与控制台接管
│   ├── core/              平台无关公共层：DPAPI / 加密、原子写与备份、进程、WinHTTP、
│   │                      定时规则与 Cron、设置、托盘、自启、单实例、更新检查
│   ├── app/               应用层：状态机、后台任务、定时任务、Codex 预热、反代账号池与隧道、
│   │                      额度历史、整库备份、设置页数据、文件对话框
│   ├── platforms/         平台适配器（各自独立读写登录文件）
│   ├── analysis/          本地会话日志与反代用量的 Token 统计和费用估算
│   ├── proxy/             本机 API 反代：HTTP/1.1、协议转换、模型目录、账号池、隧道
│   ├── captcha/           ZCode 领取验证码的独立 WebView2 小窗
│   └── ui/                egui 界面：tokens / theme / system、自绘控件、页面与对话框
├── assets/                图标源稿（SVG / PNG / ICO）
├── docs/                  界面规范、研究结论、界面截图
├── tests/ui_contract.rs   源码扫描（禁硬编码颜色 / 字体 / UI 层 I/O）+ ICO 结构校验
└── tools/                 export-icon.ps1（SVG → ICO / PNG）、rebuild-exe.cmd（一键构建）
```

## 已知限制

- **仅 Windows**：面向 Windows 10 / 11，不做跨平台适配。
- **写操作未在真实账号上全量验收**：切换、添加、解绑、领取主要由单元测试与合成夹具覆盖；建议首次使用前保存工作，并先在小号上确认。
- **真实屏幕行为未测**：读屏（UIA / 讲述人）、输入法、跨屏 DPI、高对比、最小窗 / 最大化手测尚未完整进行。
- **协议会变**：客户端升级后非官方接口可能失效，失效时降级为手动指引或「暂不可用」，不影响账号切换。
- **部分功能未真机验收**：托盘气泡在 Win11 专注助手下的表现、`--tray` 隐藏启动、TUI 真实终端输出、`cloudflared.exe` 签发者名称、跨机恢复备份、Qoder 国际版真实领取，以及智谱清言 / TRAE / 豆包与真实客户端数据的交互。
- **尚未实现**：任务栏额度组件、图片接口、Claude Desktop 快照切换、Antigravity 预热；浏览器登录别名模块已停用。
- **不做的事**：不提供对外公开的匿名网关、批量注册，不向非本人账号或非授权地址转发凭据；反代默认只监听 `127.0.0.1` 且由用户显式启动。

## 文档与贡献

| 文档 | 内容 |
| --- | --- |
| [界面规范](docs/ui-system.md) | 颜色用途、字级、密度、焦点、图标与验收矩阵 |
| [代码约定](CONTRIBUTING.md) | Rust / egui / Win32 边界、资源配对、异步与错误处理 |
| [项目规则](AGENTS.md) | 产品范围、技术栈选型、架构约定 |
| [更新日志](CHANGELOG.md) | 版本变更记录 |
| [NOTICE](NOTICE) | 第三方组件与许可说明 |

欢迎提 Issue 与 PR：

- **Issue**：说明复现步骤、Windows 版本、客户端版本与期望结果；界面问题附主题、DPI 与窗口尺寸。
- **PR**：先跑通本地检查；提交信息用 conventional commits + 中文，一次提交一个主题；新增依赖需说明必要性与体积影响；改界面前先读界面规范与代码约定。
- **红线**：不得提交真实凭据、Token、Cookie、客户端登录文件或含真实账号的截图；开发截图请用合成数据。

## 许可证

项目代码按 **MIT + No Capture License (MITNC-1.1)** 发布（源码可用，不是 OSI 开源许可），详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

- 许可对个人、研究与商业使用免费：除排除方外，授权与 MIT 类似（可使用、修改、分发、再许可与出售）；排除方是「用公开作品训练通用 AI 模型，同时限制公众科研访问，或只向受邀群体开放前沿模型」的机构及其受控集团、代其运行的服务。停止相关行为满 30 天后自动恢复；文本与数据挖掘权利保留。
- MITNC-1.1 原文与说明见 [the-shop/mitnc](https://github.com/the-shop/mitnc)。
- 第三方依赖许可见 [NOTICE](NOTICE)，精确版本见 [Cargo.lock](Cargo.lock)。
- 界面字体使用系统自带的 Microsoft YaHei UI，不随项目分发字体文件。
- 本项目与 WorkBuddy、ZCode、Qoder、MiniMax、Antigravity、Codex、Claude、智谱清言、TRAE、豆包等平台运营方无隶属关系；平台名称与商标归各自所有者所有。

### 第三方组件

| 许可 | 组件 |
| --- | --- |
| MIT OR Apache-2.0 | [windows-sys](https://github.com/microsoft/windows-rs) · [serde](https://github.com/serde-rs/serde) · [serde_json](https://github.com/serde-rs/json) · [egui](https://github.com/emilk/egui) · [eframe](https://github.com/emilk/egui) · [image](https://github.com/image-rs/image) |
| MIT OR Apache-2.0 OR Zlib | [raw-window-handle](https://github.com/rust-windowing/raw-window-handle) |
| Apache-2.0 OR MIT | [wry](https://github.com/tauri-apps/wry)（仅 ZCode 验证码辅助窗口） |
| BSL-1.0 | [clipboard-win](https://github.com/DoumanAsh/clipboard-win) |

<div align="center">
  <img src="docs/brand/banner.png" width="60%" alt="CandySweet">
  <p>
    <sub>OraSkyC · CandySweet</sub><br>
    <sub>Copyright © 2026 CandySweet · All Rights Reserved</sub>
  </p>
</div>
