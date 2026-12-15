# CaDt-Perch（栖木）接手文档

> 交接时间：2026-12-16 01:49（Asia/Shanghai）
> 项目根目录：`D:\OraSkyC\Project\CandySweet\CaDt-Perch`
> 当前阶段：**只完成了选型、命名、项目骨架、调研笔记**；业务代码尚未开始。下一步直接进入核心层 + WorkBuddy 适配器。

---

## 1. 产品目标与边界

**一句话**：多平台 AI 桌面客户端的「快捷账号切换 + 每日积分/签到领取」工具，Windows 原生桌面应用。

- 首个平台：**WorkBuddy（国内版 `WorkBuddy.exe` + 国际版 `WorkBuddyAI.exe`）**。
- 后续平台：ZCode（含 Global Build 活动套餐领取）、Qoder（国内 CN / 国际版）、MiniMax Code 等常见 AI coding harness。
- **不做 API 反代 / 网关 / 账号池转发 / 批量注册**（用户明确要求：`我们不做反代`）。
- 积分领取如果太难（验证码等）可降级：**能切号就是底线**；积分查询/领取失败不能影响切号。
- 所有平台接口均为逆向得到的非官方协议，须“探测失败即降级”，不能写死。

## 2. 已拍板的决策

| 项 | 决策 | 理由 |
| --- | --- | --- |
| 名字 | **CaDt-Perch（栖木）** | 沿用 CandySweet 的 `CaDt-` 前缀；用户从候选中选定 |
| 技术栈 | **Rust（edition 2024）+ Win32 原生窗口 + GDI/GDI+ 自绘**，`windows-sys` 直接调系统 API | 用户要求体积小、依赖少、占资源少；对比 Tauri/Wails 需要 WebView2 + 大量 crate + 60–150MB 内存；Electron 更重 |
| 依赖 | 目前仅 `windows-sys = "0.61.2"`（features 已配置齐全，见 `Cargo.toml`）；`serde/serde_json` 等真正用到时再加 | 避免空依赖警告 |
| 平台 | 仅 Windows（这些客户端桌面端本身在 Windows 上） | 降低适配成本 |
| 发布 profile | `opt-level="s"`、`lto=true`、`codegen-units=1`、`panic="abort"`、`strip=true` | 最小体积 |
| 范围 | 只做切号 + 积分/签到；不做反代 | 用户明确 |

**命名改动记录**：最初建目录叫 `CaDt-AccountHub`，后按用户要求改名为 `CaDt-Perch`，旧名字在仓库内已无残留。

## 3. 当前状态（已做完的）

> 更新于 2026-12-16 03:50：**首测（第一轮）已做**：fmt/clippy/115 项测试/release 全过；WorkBuddy 真实环境只读探针通过；release 启动 + `PrintWindow` 截图验证工作台渲染。修复两处：① `WM_NCCREATE` 改为调用 `DefWindowProcW`（此前标题栏为空）；② 侧栏宽 168→204 DIP（"MiniMax Code · 国内版" 此前被省略）。主窗口调用 `ShowWindow` 后按 `GetDpiForWindow` 重算 960×640 DIP（本机 150% DPI 下实测客户区 1440×960、窗口 1462×1016 正常；此前一张"溢出"截图是 PowerShell 未声明 DPI 感知导致的裁剪假象）。并行会话已加入 antigravity，共 8 项 `app::PLATFORMS`。
>
> 03:52 补充：**刷新列表自动捕获当前登录**——`WorkBuddy::accounts()` 在列列表前调用 `store.sync_current(false)`（尊重登出标记与解绑墓碑；凭据未写完/无权限静默降级，不影响已保存账号），首次启动即可看到客户端当前登录；「导入当前账号」按钮保留用于显式重新绑定已解绑账号（`rebind=true`）。新增 4 项临时夹具单测（自动捕获并保留别名、解绑不自动复活、登出/半写凭据不捕获、当前凭据损坏时仍列已存账号）。
>
> 03:30 记录：工作台 UI 已接入窗口（`main.rs` 持有 AppContext，`ui/` 新增 layout/text/draw/workbench/dialog；原生子控件 + owner-draw）。

- 根目录：`D:\OraSkyC\Project\CandySweet\CaDt-Perch`（**还不是 git 仓库**，未 `git init`；`.gitignore` 已备好）。
- 文件清单：

```
CaDt-Perch/
├── .gitignore                  /target /reference /.cadt *.pdb *.log
├── AGENTS.md                   项目规则（范围/技术栈/架构/代码风格约束）
├── CONTRIBUTING.md             Rust / Win32 代码约定与本地检查命令
├── README.md                   简介与文档入口
├── Cargo.toml / Cargo.lock     cadt-perch 0.1.0，edition 2024；依赖 windows-sys + serde + serde_json
├── build.rs                    用 rc.exe / windres 把 assets/perch.ico 嵌入 EXE（资源号 1）
├── assets/                     perch.svg / perch-small.svg / perch.ico / perch.png / perch.rc
├── tools/export-icon.ps1       SVG → ICO/PNG 导出脚本（仅改图时运行，普通构建不跑）
├── docs/
│   ├── HANDOVER.md             ← 本接手文档
│   ├── ui-system.md            界面基线（颜色用途、字级、密度、焦点、图标、验收矩阵）
│   └── research/platforms.md   各平台逆向逻辑调研笔记（自行整理，无第三方源码）
├── src/
│   ├── main.rs                 窗口宿主：AppContext(USERDATA)、DPI、图标、主题刷新、WM_JOB_READY/WM_COMMAND/WM_DRAWITEM 分派、WM_DESTROY 释放
│   ├── core/                   平台无关公共层（暂由单测覆盖，尚未接入 UI；mod.rs 里暂留 allow(dead_code)）
│   │   ├── mod.rs              模块声明 + 宽字符串辅助（拒绝内嵌 NUL）
│   │   ├── secret.rs           DPAPI protect/unprotect、write_atomic、write_with_backup/backup 轮转、random_hex、state_dir
│   │   ├── model.rs            PlatformKind/Edition/PlatformId、Account、CreditsState、CheckinState、ClaimOutcome、Failure、mask_phone/mask_email
│   │   ├── jobs.rs             JobQueue/JobSender：工作线程结果入队 + PostMessageW(WM_JOB_READY) 唤醒主线程
│   │   ├── platform.rs         Platform trait（detect/accounts/import_current/switch/refresh_credits/refresh_checkin/claim_daily/rename/begin_add_account/remove）+ Installation + PlatformError
│   │   └── process.rs          list_processes、find_by_image/executable、close_all（WM_CLOSE→超时强杀）、launch
│   ├── app/                    应用层（已接入 UI；mod.rs 暂留 allow(dead_code)）
│   │   ├── mod.rs              App 控制器：平台实例、JobQueue、attach/detach/drain、dispatch、语义动作包装、run_command
│   │   ├── types.rs            Command/JobResult/PlatformEvent、InstallView/StatusView、BusyKind/GlobalBusy、Notice/NoticeKind、PlatformState
│   │   ├── state.rs            Workbench 纯状态机：选中、忙碌、全局操作、请求号代次、本地校验；动作返回命令
│   │   ├── state/apply.rs      后台结果处理：过期结果丢弃、成功/失败提示、后续命令（失败切换只刷新列表不回滚重试）
│   │   └── state/tests.rs      状态机单测（10 组：过期响应、重复点击、失败刷新、领取后刷新、删除后选中相邻行等）
│   ├── platforms/              平台适配器（mod.rs 暂留 allow(dead_code)，待 UI 接入）
│   │   ├── mod.rs
│   │   └── workbuddy/          WorkBuddy 国内版 + WorkBuddy AI 国际版
│   │       ├── mod.rs          Platform trait 实现、begin_add_account、live_probe 忽略测试
│   │       ├── paths.rs        Locations、auth 新旧路径、登出标记、安装探测、Electron 载荷解析（测试在 paths/tests.rs）
│   │       ├── identity.rs     凭据校验、账号键派生（个人=uid；企业/其他=作用域 SHA-256）、域名兜底
│   │       ├── store.rs        账号库：DPAPI 快照、meta、同步/捕获、改名、解绑、nonce、auth 备份（测试在 store/tests.rs）
│   │       ├── credits.rs      调用内嵌 JS 助手（12s 超时、失败降级）、积分/签到/领取结果解析
│   │       └── helper.cjs      Electron 运行时内嵌脚本：信封解密、积分/签到/领取 HTTP（仅官方域名）
│   └── ui/
│       ├── mod.rs              模块导出（system/tokens/layout/text/draw/workbench/dialog）
│       ├── tokens.rs           唯一产品色板与字级、间距、Density、Scale（含对比度/缩放单测）
│       ├── system.rs           读取 Windows 外观（AppsUseLightTheme / 高对比）→ Palette
│       ├── layout.rs           工作台纯布局：平台/全局/账号按钮、列表框、提示区；紧凑密度与换行（含重叠/越界/DPI 单测）
│       ├── text.rs             字体/文本测量/填充/圆角绘制（GDI 对象调用内创建并释放）
│       ├── draw.rs             自绘按钮（焦点环画在预留外框内）与账号行（选中/焦点/当前使用/积分/签到/忙碌）
│       ├── workbench.rs        WorkbenchUi：子控件创建、sync（启用状态/列表项/选中）、relayout、WM_DRAWITEM、WM_COMMAND、列表子类化（Enter 切换）
│       ├── dialog.rs           重命名模态对话框（原生 EDIT + 确定/取消；Tab/Enter/Esc，居中于主窗口）
│       └── native_test.rs      内存 DC 绘制测试（明暗主题的标题/状态文字、选中行底色与行内容像素）
└── tests/ui_contract.rs        源码扫描（禁硬编码颜色/字体/UI 层 I/O）+ ICO 七帧结构校验
```

- 已有测试：`cargo test --locked` 119 项全绿（117 单元 + 2 合同；含另一会话并行加入的平台测试），另有 1 个默认忽略的真实环境只读探针 `live_probe_read_only`。
- **工作台 UI（03:30）**：平台按钮（owner-draw BUTTON，文字=可访问名称）、账号列表（原生 LISTBOX，`LBS_OWNERDRAWFIXED`，上下键/滚动/双击原生可用；子类化拦截 Enter 投递 `WM_SWITCH_SELECTED` 触发切换）、操作按钮（刷新列表/导入当前账号/添加账号/领取今日积分/切换并启动（当前账号显示“启动客户端”）/重命名/解绑）、底部反馈行（成功/信息/警告/危险文字 + 文字说明本身，不靠颜色区分状态）、空列表/读取失败提示。账号行可访问文本包含别名、当前使用、脱敏联系方式、积分、签到状态、操作进行中。解绑用 `MessageBoxW(MB_OKCANCEL|MB_ICONWARNING|MB_DEFBUTTON2)`（默认取消）。重命名用模态对话框，确认后交给 `App::rename_account`。UI 只读 `App::workbench()` 并调用 `App` 语义动作；`WM_JOB_READY` → `App::drain()` → `sync` + 重绘；`WM_DESTROY` 前 `detach`/`dispose`。
- **首测记录（2026-12-16 03:50）**：
  - 自动检查：`cargo fmt -- --check`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo test --locked`（113 单元 + 2 合同通过，1 ignored）、`cargo build --release --locked` 全部通过；release 约 658 KB。
  - 真实环境只读：`cargo test --locked live_probe_read_only -- --ignored --nocapture` 通过（WorkBuddy 国内 5.13.1 / 国际 5.12.4 检测、当前登录捕获、昵称/手机号/邮箱脱敏、积分与签到状态均正常）。
  - 界面：release 启动正常（150% DPI，窗口 1462×1016 / 客户区 1440×960），`PrintWindow` 截图可见标题栏 `CaDt · 栖木`、WorkBuddy 副标题“5.13.1 · 运行中”、8 个平台按钮（选中项强调色边框、标签完整）、刷新/导入/添加按钮、空列表引导文案、4 个账号操作按钮处于禁用态。
  - 截图与辅助脚本在 `.cadt/tmp/`（`capture.ps1` / `inspect.ps1`，含 DPI 感知声明，避免裁剪假象）。
  - 首测修掉：`WM_NCCREATE` 未调用 `DefWindowProcW` 导致标题栏为空；侧栏宽度不足截断 MiniMax 标签；创建后按窗口 DPI 重算初始尺寸（原实现隐藏期可能取到 96 DPI）。
- **未验证项（UI）**：未做真实键鼠点击/窗口交互（受当前工具限制，不能用脚本模拟输入），因此导入/切换/领取/重命名/解绑按钮的实际点击流程、读屏（UIA/讲述人）、输入法、跨屏 DPI 切换、最小窗/最大化/高对比手测均**未测**；多平台（8 项）在紧凑布局下的平台按钮仍被平均压窄（宽屏侧栏 640 DIP 高可完整显示 8 项），待后续做折叠/更多菜单。`workbench.rs` 约 888 行，超过 500 行约定，后续可拆。
- `core/` 已实现：DPAPI 加解密、临时文件 + `MoveFileExW` 原子替换、`.1.bak…N.bak` 备份轮转、`%USERPROFILE%\.cadt-perch` 状态目录、随机 hex、账号/积分/签到模型、`Platform` trait、进程枚举/按路径匹配/关闭/启动、`jobs.rs` 轻量后台任务（线程结果入队 + `PostMessageW(WM_JOB_READY)` 唤醒主线程，窗口销毁前 `detach`）。
- `Platform` trait 现有 10 个方法：原 7 个 + 用户确认保留的只读 `refresh_checkin`、UI 所需的 `rename` 与 `begin_add_account`（`AGENTS.md` 已同步）。
- `app/` 应用层已实现（纯状态机 + 控制器，UI 未接入）：按稳定账号 ID 管理选中/忙碌/提示；请求号识别过期响应；重复点击忽略；切换失败只刷新列表不自动重试；领取成功后自动刷新该账号状态；解绑被选中账号后选中相邻行；本地校验别名 1–80 字符；全局操作（导入/添加）与账号级写操作互斥。
- `platforms/workbuddy/` 已实现 `detect`、`accounts`、`import_current`、`switch`、`refresh_credits`、`refresh_checkin`、`claim_daily`、`remove`，以及“添加账号”用的 `WorkBuddy::begin_add_account`（保存并关闭当前登录 → 清空登录文件 + 写按版本派生的登出标记 → 启动客户端等待手动登录）。
- **真实环境只读验证通过**（2026-12-16 02:45，`cargo test --locked live_probe_read_only -- --ignored --nocapture`）：国内版 5.13.1 与国际版 5.12.4 均能探测安装与运行状态；捕获当前登录写入临时状态目录；昵称、手机号（脱敏）、邮箱均正确；积分（国内约 1722.93、国际约 405.4，当时值）与签到状态（国内已领 / 国际可领）均查到。探针只读客户端凭据、状态目录用临时路径并在结束时删除，不打印凭据。
- **未在真实客户端上执行**：`switch`（关客户端 → 写凭据 → 恢复 nonce → 启动）、`claim_daily`（领取）、`begin_add_account`、`remove`；这些只有合成夹具单测。真实切换前提醒用户保存客户端里的工作；`process.rs` 的 `WM_CLOSE` 优雅关闭分支同样未用真实客户端验证（**未测**）。
- Cargo 依赖：`windows-sys`、`serde`、`serde_json`（`Cargo.lock` 已更新）。
- 窗口可正常启动，标题 `CaDt · 栖木`，图标已嵌入 EXE；release 产物约 196 KB。
- `docs/research/platforms.md` 已写好：WorkBuddy / ZCode / Qoder / MiniMax Code / 通用多账号切换经验。

## 4. 开发环境与构建

- 机器：Windows，Git Bash 默认 shell；项目路径是纯 ASCII（`D:\OraSkyC\Project\CandySweet\CaDt-Perch`），**没有**旧项目那种中文路径 RC 编译问题，不需要 `subst`。
- **`cargo` 不在 Git Bash 默认 PATH**，先：
  ```bash
  export PATH="$HOME/.cargo/bin:$PATH"
  cd "/d/OraSkyC/Project/CandySweet/CaDt-Perch"
  cargo build --release
  ```
- rustc/cargo 1.100.0，默认 toolchain `stable-x86_64-pc-windows-msvc`（另装有 gnu toolchain，未用）；crates 源已配 rsproxy（可正常下载）。Node v24、Python 3.13、Go、Wails CLI 也都在本机。
- 运行产物：`target/release/cadt-perch.exe`。
- 本地检查入口（见 `CONTRIBUTING.md` §3）：`cargo fmt -- --check`、`cargo test --locked`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo build --release --locked`。
- 用户偏好：中文回复；禁止用 `git checkout` 等直接回滚文件；Git Bash 下不要用 `> nul`（用 `/dev/null`）。

## 5. 供参考的旧实现与外部参考（只读参考，不复制源码）

用户要求：**重写新的、不复用他们的代码，但要知道他们怎么写的、参考逻辑**。

### 5.1 本机旧实现：`D:\OraSkyC\Project\OpenSource\agent-tools\WorkBuddy签到器`

完整的 Rust Win32 账号启动器（v0.3.6，约 1.1MB exe），可直接阅读逻辑、**不要复制粘贴**。关键位置：

- `src/store.rs`
  - 凭据路径解析 `auth_path()`（约 597 行）：WorkBuddy 5.13.1 把国内版登录文件从 `%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\workbuddy-desktop.info` 迁到 `%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info`；按是否存在新文件/`.logged-out`/`.migrated` 决定走新路径还是旧路径。
  - `Store::marker()`（约 709 行）：登出标记必须按该版本凭据文件名派生（`<auth_file>.logged-out`）；之前写死国内版文件名导致国际版（5.12.4，用旧目录）被国内版残留标记判定“已登出”，列表空白。
  - `accounts()/capture()/sync()/current()/saved()/rename()/started()/unbind()`（约 720–840 行）：账号元数据 json + DPAPI 保护的凭据快照 `.dpapi` + `.nonce`；`unbound` 逻辑。
  - `identity()`（约 216 行）：凭据 JSON 校验；个人/企业身份键派生（BCrypt SHA256）。
  - `prepare_mode()`（约 1284 行）：切号（关客户端、备份、写凭据、恢复 device nonce、按需共享会话）。
  - `protect()`（约 180 行）：DPAPI CryptProtectData / CryptUnprotectData。
- `src/reader.rs` + `src/account_info.cjs`：积分/签到/手机号/昵称读取。用 WorkBuddy 自带 Electron 运行时（`ELECTRON_RUN_AS_NODE=1`）跑内嵌 JS 助手：
  - 读 `$wbEncrypted` 信封（AES-256-GCM，AAD 由 `WB-AAD\0` 等按客户端格式拼成），密钥通过 `process._linkedBinding('electron_browser_workbuddy_storage').loggerGet()` + 客户端 asar 内 `main/credential-protection.js`（旧版 `src2.js`/`dist.js`）的导出取得；
  - 调积分/签到接口（见 `docs/research/platforms.md`）。
- `src/process.rs`：找安装位置、进程关闭/启动/激活窗口、签名检测。
- `src/main.rs`：Win32 消息循环、owner-draw 按钮自绘、卡片布局、GDI+ 绘制（`paint.rs`），可作为自绘 UI 的形态参考。
- 该旧实现已在本会话修过两个 bug（仅记录事实，新项目别重蹈覆辙）：
  1. 5.13.1 凭据路径迁移适配；
  2. 国际版登出标记命名冲突。

### 5.2 外部参考仓库（协议会变，引用时注明日期）

- ZCode：
  - https://github.com/L0NE-6/ZCode-Daily （国内/国际限时套餐领取、OAuth 登录、billing/marketing 双来源、青龙/Actions）
  - https://github.com/fangchunaappid/zcode-checkin （上面项目的整理版 + 飞书推送）
  - https://github.com/developerdh/zcode-plan-claim （ZCode 插件 + 技能 + 常驻 daemon，提醒为主）
  - https://github.com/c4elovek-cmd/zcode-global-build （专门领 Global Build：GLM-5.3-Flash 300M tokens，11:00–22:00 UTC 窗口；含自动关机 watchdog，不要启用）
  - https://github.com/FireLv/magpie-zcode-gift （magpie 插件，明确兼容 `ZCODE GLOBAL BUILD`；有头 Chrome 过无痕验证）
  - https://github.com/8797a/Xzcode （Windows Electron 多账号管理 + 一键领取额度）
  - https://github.com/pjpv/zcode-switch / https://github.com/7sen1ot/zcode2api / https://github.com/polybeta2/ZcodeAuto （切号/反代类，**反代不做**）
- Qoder：https://github.com/Minatoxiaohu/agent-auto-signin （`Cosy-ClientType: 10`、campaigns 接口、safeStorage）、https://github.com/88lin/workbuddy-auto-signin （Qoder 每日 100 Credits）
- MiniMax Code：同上 `Minatoxiaohu/agent-auto-signin`（`~/.minimax/auth/<env>/<region>/mcode-public/auth.json`、`mmoat_` token、refresh 轮换须原子写回）
- 多平台一站式参考（看产品形态与覆盖面，不抄代码）：
  - https://github.com/techysy/CreditDaddy （★257，多账号管理 + 切号 + 每日领取，守护进程 + 本地 Web 面板）
  - https://github.com/AIcivilization/dsh-checkin-all （★15，DSH 插件，九个服务）
  - https://github.com/NextAgentX/qoder-trae-workbuddy-switch （★623，Tauri，WorkBuddy/Trae/Qoder 双版本切号+签到）
  - https://github.com/smart-open/TraeWorkAssistant （★649）

> 以上仓库只看了 README/描述，协议细节以实际逆向为准。全部为第三方非官方工具，可能有风控/封号风险，**不要引入反代逻辑、不要高频轮询、不把 token 写日志或发到非官方域名**。

## 6. 计划架构（建议，接手会话可微调但要保持一致）

```
src/
├── main.rs            入口、Win32 消息循环、窗口
├── ui/                原生 UI（自绘组件：侧栏/平台页/账号卡片/按钮/菜单/重命名对话框）
├── core/
│   ├── model.rs       Account、PlatformId/Edition、CreditsState、CheckinState、操作结果
│   ├── platform.rs    trait Platform { detect, accounts, import_current, switch, refresh_credits, claim_daily, remove }
│   ├── secret.rs      DPAPI protect/unprotect、原子写、备份轮转、唯一 id
│   ├── process.rs     按镜像/路径查进程、关闭（优雅→超时强关）、启动、等待
│   └── jobs.rs        简单后台线程 + PostMessage 回主线程（参考旧实现，不引 async）
└── platforms/
    ├── workbuddy/     第一个适配器（国内 + 国际）
    │   ├── paths.rs     安装定位、旧/新 auth 路径、data dir、自身状态目录
    │   ├── store.rs     账号元数据 + DPAPI 快照 + 当前登录捕获 + 切号 + 解绑
    │   └── credits.rs   内嵌 JS 助手（自己重写）+ 积分/签到/领取协议（Rust 侧 WinHTTP 或子进程）
    └── (后续) zcode/ qoder/ minimax/
```

约定：

- 自身状态目录用 `%USERPROFILE%\.cadt-perch\`（**不要**复用旧启动器的 `~/.workbuddy-launcher`；但可以读旧数据做迁移或只读展示，需谨慎）。
- 平台之间不共用凭据读写；公共能力（DPAPI、原子写、备份、进程、子进程）只在 `core/`。
- 写任何凭据/状态文件前先备份；临时文件 + `MoveFileExW(REPLACE_EXISTING)` 原子替换。
- 耗时操作（启动客户端、调用 Electron 助手、HTTP）放后台线程，主线程只处理 UI；不要在 UI 线程阻塞。
- 每个平台先能只读预览（查状态/查积分），再开放写操作。

## 7. 第一个平台：WorkBuddy 落地要点

1. **版本与路径**
   - 国内版（本机 5.13.1）：auth = `%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info`；data = `~/.workbuddy`；安装目录 `D:\Program Files\WorkBuddy`，Electron 在 `versions\<ver>\WorkBuddy-app.exe`。
   - 国际版（本机 5.12.4）：auth = `%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\workbuddy-desktop-ai.info`（旧路径，5.12.4 没有迁移）；data = `~/.workbuddy-ai`；安装目录 `D:\Program Files\WorkBuddyAI`，而当前运行进程是 `versions\5.12.4\WorkBuddyAI-app.exe`。
   - 按“新路径存在任一迁移标志/文件才用新路径，否则旧路径”的规则解析；登出标记按各自 auth 文件名派生。
   - 安装位置探测顺序建议：自有配置里保存的路径 → 注册表/常见目录（Program Files、`D:\Program Files` 等）→ 运行中进程路径。找不到时弹文件选择框（不要写死）。
2. **账号快照**：读取 auth JSON → `identity()` 规则判断 uid（`account.uid`；企业/个人区分）→ 账号元数据（label=别名或昵称/企业名、saved_at、last_started_at）→ 凭据原文经 DPAPI 加密后存到 `.cadt-perch\workbuddy\<cn|intl>\accounts\<uid>.dpapi`，元数据存 `.json`，device nonce 存 `.nonce`。
   - 保存快照不要依赖明文 token；拦截“未完整写入”的登录文件（缺 auth/accessToken 等）和 logged-out 标记。
3. **积分/签到**：沿用“Electron 助手”思路但**自己重写 JS**（协议见 `docs/research/platforms.md` 第 1 节）：
   - 助手内嵌到 Rust 二进制，运行时写到临时目录（用完删除），通过 stdin 传字段 JSON、stdout 收 JSON；
   - 用 `WorkBuddy-app.exe`（或 `WorkBuddyAI-app.exe`）加 `ELECTRON_RUN_AS_NODE=1`、`-e <helper>`、参数 `workbuddy-reader <modules> <mode>` 运行；模块路径为 `versions\<最新版本>\resources\app.asar\main\{credential-protection.js,src2.js,dist.js}` 用 `|` 连接（以实际存在的版本为准）；
   - modes：`credits`、`checkin-status`、`checkin-claim`、`phones`、`names`；请求超时 ~12s；子进程失败返回空对象并降级显示“暂不可用”，不要弹错误打断；
   - 也可考虑在 Rust 侧用 WinHTTP 直接调接口，但 token 是 `$wbEncrypted` 信封，仍需先解密；助手方案已被旧实现验证可用（本机实测国内版积分/签到状态、国际版积分都能拿到）。
4. **切号**：
   - 校验安装有效 → 备份当前 auth + 标记 → 保存当前登录（若有效）→ 关闭正在运行的对应版本（只关该版本，别误关另一版本）→ 写入目标凭据并恢复该账号 nonce、移除自己的 logged-out 标记 → 启动客户端 → 记录 last_started_at。
   - 注意两个版本可以同时运行（本机就同时装了国内 5.13.1 和国际 5.12.4）；关闭和进程判定要按版本区分。
   - 个人账号的本地会话共享（改写 `workbuddy.db`）v1 可不做；先保证切号后登录态正确。
5. **添加/删除**：添加 = 清空当前登录 + 写 logged-out 标记 → 启动客户端让用户登录 → 轮询/签名变化后自动捕获；删除 = 移除元数据与快照（可保留历史备份）。
6. **验证注意**：不要关闭正在运行的 WorkBuddy 来做破坏性测试；先在只读路径（列表、积分、签到状态）用真实环境验证；切号测试前提醒用户保存内容。

## 8. 后续平台（调研已完成，实现按优先级）

- **ZCode**：切号（退出客户端 → 写回凭据/登录态 → 重启；每账号独立 device_mid）+ 活动套餐预览/领取。领取需要阿里云验证码参数，做不了全自动时降级为“只查询 + 提示用户去客户端领”。注意接口版本号头/参数（默认 app_version 会影响活动投递）。
- **Qoder**：每日 100 Credits，campaigns 接口，`Cosy-ClientType: "10"`；CN 与国际站凭据/域名不同。
- **MiniMax Code**：每日 400 积分；新版 auth.json OAuth（`mmoat_`）+ 轮换 refresh token（写回要原子），旧版 leveldb 回退。
- 均参考 `docs/research/platforms.md`；先查本机已安装客户端与凭据位置再动手。

## 9. 下一步（接手后从这里继续）

1. 先读 `AGENTS.md`（硬性规则）、`CONTRIBUTING.md`、`docs/ui-system.md`、`docs/research/platforms.md`、本文件。
2. UI 基线已完成（见 §3）。后续页面必须遵守 `docs/ui-system.md` 与 `src/ui/tokens.rs`；`tests/ui_contract.rs` 会拦截硬编码颜色/字体与 UI 层 I/O。
3. （已完成 02:20）`core/`：`secret.rs`、`model.rs`、`platform.rs`、`process.rs` 与单测；`jobs.rs` 留到接入 UI 时再加。
4. （已完成 02:45）`platforms/workbuddy/`：路径、身份、账号库、Electron 助手、适配器与只读探针；真实环境只读验证通过，写操作待真实客户端验证（见 §3）。
5. （已完成 03:00）`core/jobs.rs` + `app/` 应用层状态机/控制器（见 §3）。
6. （已完成 03:30）工作台 UI 接入（见 §3 与 `docs/ui-system.md` 的“当前工作台实现”）。
7. **下一步建议**：① 真实屏幕手测工作台（键鼠/焦点/读屏/DPI/跨屏/最小窗/浅深色/高对比），修交互细节；② 在真实客户端上验证写操作（switch/claim/add/remove，先让用户保存工作）；③ 处理多平台侧栏折叠（7 项时紧凑布局挤）与应用层注册表范围（目前 `app::PLATFORMS` 被并行会话扩为 7 项，确认是否要全部启用）；④ 移除 `app/mod.rs`、`platforms/mod.rs` 的临时 `allow(dead_code)` 并清理未用导入；⑤ `workbench.rs` 拆分。
8. 每阶段跑 `cargo fmt -- --check`、`cargo test --locked`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo build --release --locked`；改完更新本文件/研究笔记中的状态与结论。

## 10. 已知注意事项 / 坑

- Git Bash 里先 `export PATH="$HOME/.cargo/bin:$PATH"`。
- 旧启动器项目在 `agent-tools\WorkBuddy签到器`（中文路径，构建时曾用 `subst` 规避 `rc.exe` 路径问题）；**新项目路径是 ASCII，不存在该问题**。
- WorkBuddy 两个版本的凭据目录可能相同（都是旧目录时），所有“按文件名的标记/临时文件”都要带版本命名，避免互相覆盖。
- 不要把 `~/.workbuddy*` 的真实凭据、token、JWT 写进文档、日志、聊天或提交到仓库。
- 不要添加反代、网关、请求转发；不要主动高频轮询平台接口（旧启动器积分轮询 10 秒是本地展示需要；签到状态每天只在首次/手动刷新时查）。
- 权限档：当前会话是全权限；接手会话按自己工作区规则执行。
