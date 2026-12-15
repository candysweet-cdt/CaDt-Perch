# 栖木｜WorkBuddy 之外的账号切换、额度和签到怎么接

核查于 2026-12-16（UTC+8） · Windows 桌面版 · 14 个产品族 · 设计稿，未接入真实账号

**先做 MiniMax Code 的分配置启动、Qoder 国际版的领取提醒、Antigravity CLI 的配额查询。** 这三件事分别验证栖木最需要的三种能力，可以并行，不依赖 WorkBuddy。若最关心“一键切换”而非额度，先做 MiniMax Code CLI；不能把它宣传为桌面端无感切号。

这次核的是公开的一手资料和本仓库接口，没读取第三方客户端的登录文件、会话或令牌，没用任何账号登录、请求余额、领取、退出或切换。下文的命令是给开发者核对的入口，不是已执行的测试。**“未核到”指所列资料没有给出足够的公开契约，不等于平台内部没有这个功能。**

## 1. 先定用户能看到的结果

| 阶段 | 平台与范围 | 在栖木能先提供什么 | 不能承诺什么 |
|---|---|---|---|
| P0 | MiniMax Code CLI，国内 / 全球分开 | 选择配置后打开对应终端；指引本人登录、看用量和签到 | 不改已开的桌面实例；不保证每天固定积分 |
| P0 | Qoder 国际版桌面 / IDE | 按活动窗口提醒，定位到用量面板的礼物入口 | 不是后台领取；国区规则另核 |
| P0 | Google Antigravity CLI | 查登录状态、模型组各窗口的剩余量与重置时间 | 登录成功不证明是哪位用户；API Key 不适用 |
| P1 | ZCode 中国区 / 全球站 | 切区重登导航、分套餐查看额度、活动入口 | 不支持两区同时在线，不把套餐切换算成换号 |
| P1 | OpenAI Codex CLI / 本地 App Server | 读当前账号与多组限额；更新后使旧读数失效 | 不代切 ChatGPT 桌面端；重置券非签到 |
| P1 | Claude Code CLI | 判断登录方式和登录状态，按需引导到用量页 | 状态栏不是通用余额查询口 |
| P1 | Kiro CLI | 读取当前身份并脱敏；查看积分入口 | 不把退出所有工作区当成解绑 |
| P1 | GitHub Copilot CLI | 打开内置账号选择器的操作指引 | 不改 Git / gh 登录态，不把会话消耗算成余额 |
| P2 | Kimi Code CLI | 官方登录与工作区选择指引 | 个人 / 企业工作区不是两个登录账号 |
| P2 | Qwen Code | 识别用户选择的认证渠道，引导订阅登录 | 本地统计不是服务端余量 |
| P2 | TRAE | 国区账号管理、积分明细入口；国际版独立识别 | 两端不能互认，不处理设备解绑 |
| P2 | 腾讯 CodeBuddy 编程端 | 区分编程端、办公端和企业配额 | 品牌相近不代表共用登录状态 |
| P2 | Cursor 相关客户端 | 核对具体发行版，提供本机打开入口 | 不拿 worker 或 SDK 的身份当 IDE 身份 |
| P2 | Windsurf / Devin Desktop | 核对产品版本，打开官方登录和套餐入口 | 不用旧企业积分公式推算新套餐 |

表中“指引”是用户在前台操作官方客户端；“查询”才是程序可读。没有单列签到的产品，此次均未确认可用的个人每日领取契约，**默认不显示签到按钮**。首版没有任何需要代用户执行的领取请求。

### 旧笔记里最容易做错的三件事

- [旧研究笔记](platforms.md)可作为排查线索，不能直接注册成当前可用功能。**Qoder 的 100 Credits 有区服、套餐和时间限制**；MiniMax 公开 TUI 有签到入口，但“每日 400”不是固定合同；ZCode 有体验套餐和不定期活动，不能统一成零点签到。逐项证据在下文。
- “新窗口已打开”“当前配置是 B”“平台确认当前是账号 B”是三件不同的事。若不能证明最后一项，卡片只能写“已打开 B 配置，待核对账号”。
- 用量有积分、次数、百分比、重置券和会话消耗。不能把它们相加，也不能因未登录、读失败或套餐无此限制就显示 0。

## 2. 第一批：三个独立交付

### A. MiniMax Code：不搬登录文件，按官方 profile 打开

**官方依据。** [CLI README](https://github.com/MiniMax-AI/minimax-code)区分中国大陆的 `mcode login` 与全球账号的 `mcode login --region global`，浏览器完成授权，TUI 的 `/status` 用于核对账号。[Accounts and data](https://github.com/MiniMax-AI/minimax-code/blob/main/docs/installation.md)说明选中目录关联登录、配置、缓存和会话。`--profile` 或 `MINIMAX_PROFILE` 可选择配置，显式数据目录覆盖可能改变落点。官方 [TUI 变更记录](https://github.com/MiniMax-AI/minimax-code/blob/main/packages/tui/CHANGELOG.md)在 0.2.5 记录了 `/checkin`，包括连续签到、总天数和奖励结果；另有 `/usage` 面板。这是交互命令，不是已核实的后台写入 API。[国内积分规则](https://code.minimax.cn/doc/zh/credit-rules.html)把促销条件交给具体活动；[国际版用量页](https://code.minimax.io/docs/code/account/usage)区分订阅、积分余额和用量。

**建议目录：** `src/platforms/minimax/{paths,profile,guide}.rs`。只支持已安装、用户确认来源的官方 CLI。把 `MiniMax × Edition × CLI × 本地配置 ID` 作为启动目标；保存本地别名和不透明配置名，不复制用户目录。

1. 添加时先选区服，生成仅含 ASCII 小写字母和数字的短配置名，不用邮箱、标签、文件名充当启动参数。已有配置仅接受用户明确选择，不扫描其他配置。
2. 检查该版本是否支持配置选择。若发现数据目录覆盖、已有配置选择冲突或无法确认隔离，提示“当前启动环境指定了其他目录，请在官方终端核对”，不要静默回落默认账号。只判断覆盖是否存在，不记录值。
3. 用户点击“登录这个配置”后，仅为本次子进程设置 `MINIMAX_PROFILE`，按区服执行上面的登录入口。浏览器授权交给本人。之后仍用同一配置启动 `mcode`；保留原有会话，不关闭其他进程。新配置内没有旧会话是预期行为，首次打开前应提醒。
4. 返回后显示“配置已打开”，提示本人用 `/status` 核对。只有可验证的身份结果才更新 `Account.current`。如果用户在同一配置内另登他号，旧账号的额度、签到记录不能跟过去。
5. 给“查看用量”“去签到”两个短指引。`/checkin` 按**可能立即产生写操作**处理，绝不能作为只读探针、启动指令或健康检查。版本不支持就显示官方用量入口，不把“进入面板”算“已领”。解绑只删栖木的关联，不碰配置目录和其中的会话。

**Windows 容易踩坑。** 官方 README 的 Windows 安装器提供 `mcode.ps1` / `mcode.cmd`，不能假定存在 `mcode.exe`。对用户确认的官方安装，可评估使用固定的系统 PowerShell 路径，传 `-NoProfile`、`-File`、已校验脚本绝对路径和固定登录参数，各占一个参数位；交互终端可见，遵守本机策略。只见未核实的包装器、脚本被策略禁止时给手动指引，不降低执行策略，不把用户输入拼成脚本。[微软参数定义](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1) · [Rust Windows 参数注意事项](https://doc.rust-lang.org/std/process/struct.Command.html)

**验收。** 用假启动器记录 A → B → A 三次的非敏感配置标识；两区同名别名也须分开。用户取消、同目录覆盖、旧版无 profile、只有桌面无 CLI、包装器未核实时必须明确退回指引，不得登录默认号。真实版本及跨端影响待使用授权测试账户核实。

### B. Qoder：把可领取时间、用户资格、是否已领分开

[国际版活动规则](https://docs.qoder.com/zh/events/100credits)明确使用新加坡时间 UTC+8。自 2026-11-19 10:00 起仅 Pro 试用、个人 Lite / Pro / Pro+ / Ultra 符合套餐条件，免费、Teams、Enterprise 不适用。每日 10:00 开新窗口，次日 10:00 前结束；本人在 Qoder 桌面端、移动端或 IDE 主动领取。每次 100 通用 Credits，入资源包，各自有效 30 天，不补领。结束日另行公告。**这是国际版活动快照，不是永久规则。** [中国站](https://qoder.com.cn/)独立处理，不复制窗口、数额和套餐条件。

**建议目录：** `src/platforms/qoder/{campaign,guide}.rs`。不需要账号 API 或网络轮询。保存用户选择的区服、套餐来源、活动版本及“本轮不再提醒”；套餐自述只用来筛提醒，不作为平台核验结果。

- 本轮键的日期 = `floor((unix_seconds + 8×3600 − 10×3600) / 86400)`，实现用整数欧氏除法；键还含平台、区服、本地账号、活动 ID。规则版本仅用于失效判断，更正文案不应重复提醒。不可按 Windows 本地零点清除。
- 资格不符隐藏提醒；未知只显示“查看活动条件”；匹配且用户订阅提醒则显示“本轮可去核对”。点击后提示“用量面板 → 礼物图标”，不自动操作客户端。关闭提醒只记本轮不再提醒；用户自报与平台确认分栏。
- 规则保留 `checked_at / review_after / ends_at?`。建议每 7 天复核活动，过期未复核则收起数量及主动提醒，只保留入口。公告结束、账号变更、跨区均重新判定；无已领回执，`refresh_checkin` 不能返回 `Claimed` 或 `Available`。
- [CLI 认证排故](https://docs.qoder.com/cli/troubleshoot-auth)给出 `/status`、`/logout`、`/login`，环境认证优先；[自定义配置目录](https://docs.qoder.com/cli/authentication)不证明凭据彼此隔离。不要复用 MiniMax 的 profile 方案。[CLI 用量](https://docs.qoder.com/cli/usage)可看套餐、资源包、组织额度及会话统计；[组织 Usage API](https://docs.qoder.com/account/teams/openapi/usage)需组织密钥，不是个人签到口，首版不索取。

**验收。** 北京时间 12 月 16 日 09:59:59 与 10:00:00 分属两轮；机器切到其他时区结果不变。试用转免费、国区、套餐未知和活动过复核期均没有领取成功态。测试用户已从手机领取、随后在 PC 打开，仅可再次核对，不重复代领。

### C. Google Antigravity CLI：先做能自动读的配额页

[命令参考](https://antigravity.google/docs/cli/reference/)提供 `agy login --status`（登录为 0，未登录为 1）、`agy login` 和 `agy logout`。[配额文档](https://antigravity.google/docs/cli/commands/usage/)确认 v1.5.22 起有 `agy usage --json`，按模型组和窗口给剩余百分比或次数、重置时间。Gemini API Key 登录不支持该命令。Google [旧版个人入口变更](https://developers.google.com/gemini-code-assist/docs/deprecations/code-assist-individuals?hl=en)涉及 2026-06-18 后的消费级 Google 登录，不应将旧 Gemini CLI 的所有企业或 API Key 使用方式一概当作已停服。

**建议目录：** `src/platforms/antigravity/{cli,quota}.rs`。探测安装不运行命令；在用户点“刷新当前 CLI”后才发起查询。

1. 先核可信发行版本和登录状态。启动失败、超时、命令不识别不能当成未登录。老版本提示在终端用 `/usage` 或 `/quota`。账号类型不支持时不要自动改用 API Key。
2. 成功且版本支持，再执行一次 `agy usage --json`。字段语义以官方为准，确切键名与嵌套结构须凭该版脱敏样例锁定；本报告不捏造 wire schema。按“模型组 × 限额窗口”显示，用量按组共享，不按模型数量相乘。未知单位不换算。
3. 若只拿到登录布尔值，则界面是“当前 CLI”，不把数据写进某张昵称卡。登录态变化、目标切换、缺字段或超时丢弃失效响应，保留带时间的上次成功结果。屏幕上的“刷新”不等于重新登录。
4. 同一工作区现在已在 [Cargo.toml](../../Cargo.toml) 声明 `serde` 和 `serde_json`，直接复用。正式读数须用版本化夹具核对，不用正则切 JSON，不增加依赖。

**验收。** 已登录但无身份、未登录、旧版、API Key、坏 JSON、模型组共享、剩余 0 次、重置时间缺失、先发请求后切号，逐一测试。禁止用一次模型调用试余额。

## 3. 第二批：复用相同底座，按证据开放能力

### D. ZCode｜区服、身份和套餐是三层

[连接模型与套餐](https://zcode.z.ai/cn/docs/configuration)写明 ZCode 同时只保留一个登录身份。国内走 Z.ai 中国区，可关联 BigModel 权益；全球站另登。登录页可以切区，语言只影响默认入口。个人套餐和组织套餐可在同一身份下切换。[使用统计](https://zcode.z.ai/cn/docs/usage-stats)将本机应用用量与套餐余额分开；[官方 FAQ](https://zcode.z.ai/cn/docs/qa)说明体验套餐只能在官方客户端使用。

**实现 `zcode/guide`：** 两张区服卡共用一个“此安装正在登录”的互斥状态。用户选择中国区 / 全球站 → 提示检查当前任务 → 在客户端退出、切区、浏览器授权 → 本人回到“设置 → 使用统计 → 个人 / 组织套餐”。同一身份换套餐时不触发重登。只凭语言不能识别真实区服，手机号相同也不合并两区。候选展示项为窗口剩余比例、重置时间、工具调用和 MCP 配额；无公开读数契约时仅引导查看。体验套餐、周末和 Global 活动按不同活动处理，[更新记录](https://zcode.z.ai/en/changelog)只证明出现过领取提醒，不证明当前可领。资格、时间、验证码由官方入口处理。**测试：** 英文界面下登录中国区、已付费但体验套餐不可用、切区中取消，均不能改变另一账号的状态。

### E. Codex｜只读本地 App Server，不读会话

[CLI 参考](https://developers.openai.com/codex/cli/reference/)的 `codex login status` 返回 0 只证明存在本地认证信息，不能确认具体账号或订阅额度。[App Server 协议](https://developers.openai.com/codex/app-server/)提供更适合本项目的账号和限额请求。这里仅指用户授权的本地 Codex CLI 上下文，不代表浏览器、ChatGPT 桌面端或其他安装。

**实现 `codex/{transport,identity,limits}`：**

1. 用户允许后由栖木启动自己的 `codex app-server`，限子进程 stdio、逐行 JSON；不监听网络、不连接其他会话。每条连接恰好一次 `initialize`，收到成功响应后发 `initialized`。
2. 请求 `account/read`，参数 `refreshToken: false`。看 `account.type`，邮箱可空且只显示脱敏值。`account: null` 要结合 `requiresOpenaiAuth` 理解；如无需 OpenAI 认证，显示“当前供应商不适用”。API Key 等模式不查 ChatGPT 订阅额度。
3. ChatGPT 账号才请求 `account/rateLimits/read`。优先 `rateLimitsByLimitId`，缺失才用 `rateLimits`，不是两份额度。逐 `limitId` 展示 `primary` / `secondary`，`usedPercent` 是**已用**，`windowDurationMins` 为分钟，`resetsAt` 为 Unix 秒。工作区余额和可用重置次数分别展示，不能折成个人积分。不调用消费重置券或请求加额度的方法。
4. 用请求 ID 匹配响应。收到 `account/updated` 后废弃旧请求，重新核身份；`account/rateLimits/updated` 只更新匹配的桶，不匹配则重读。退出时只关闭栖木自己的连接。没有稳定主体标识的结果只留在当前连接，不跨重启认人。
5. 登录另立入口，以官方登录流程为准，完成后重读身份。首版不做自动换号、不传外部令牌、不读线程、模型输出或工作区文件。若协议版本不兼容，退回 CLI 登录状态与手动查看。

**测试：** 双视图同时返回、邮箱为空、登录模式从 ChatGPT 切到 API Key、事件早于响应、两个旧响应晚到、`primary` 为空或者只有重置券都要能显示正确状态。

### F. Claude Code｜先做登录状态，用量是可选信息

[官方命令](https://code.claude.com/docs/en/cli-reference)中 `claude auth status` 默认返回 JSON，成功登录退出码 0，未登录为 1。区分 `authMethod` 中的订阅、API Key、第三方等；`configDirectory`、`loginExpiresAt` 有版本条件，不能要求每版都有。`claude auth login` 和 `claude auth logout` 交用户明确发起，绝不在刷新中执行。

**实现 `claude/identity`：** 首版只做当前 CLI 的认证状态和 [`/status`、`/usage` 查看指引](https://code.claude.com/docs/en/commands)。[状态栏文档](https://code.claude.com/docs/en/statusline)有 `rate_limits.five_hour`、`seven_day` 的 `used_percentage` 与 `resets_at`，受套餐限制，且通常要先有会话响应。若未来单独选择接入，只接受用户主动提供的已筛选字段，不改现有状态栏、不收完整会话事件、不主动生成请求。**测试：** 旧版缺可选字段、首次响应前无额度、用 API Key 时不显示订阅余额。

### G. Kiro｜先验身份，退出影响全局

[CLI 指令](https://kiro.dev/docs/reference/cli-commands/)提供 `kiro-cli whoami --format json`，可由用户发起查询；登录类型含 Builder ID、Identity Center、社交登录。`kiro-cli logout` 对当前系统用户的全部工作区生效。[`/usage` 面板](https://kiro.dev/docs/cli/terminal-ui/)提供限额、余额和当前会话消耗。

**实现 `kiro/identity`：** 真实版本尚未采样，身份标识、认证方式、会话状态、配置档先按语义建模，不猜字段拼写。邮箱只用于遮罩显示。切换改为“在 Kiro 中重新登录”，操作提示说明全局范围。免去栖木对登录文件的读写。**测试：** 无邮箱、企业 SSO 不同组织同名、无 JSON 支持、解绑后其他工作区仍保持登录。

### H. GitHub Copilot CLI｜原生账号切换，不改 Git 凭据

[认证说明](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/authenticate-copilot-cli)和[指令参考](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference)提供 `/user show`、`/user list`、`/user switch` 和 `copilot login`。`/usage` 涵盖会话及按模型消耗，不能据此计算订阅余额。[故障排查](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/troubleshoot-copilot-cli-auth)说明环境认证可能盖过用户选择。

**实现 `copilot/guide`：** 在新开或用户自己选择的终端提示“`/user switch` → 选账号 → `/user show`”。不向活动终端模拟按键，不以 `gh auth switch` 代替 Copilot 操作。切换后身份不符就提醒检查环境覆盖或组织授权，不替用户改系统变量。**测试：** 两账号同名但不同主机、仅一个账号、组织禁用、切换取消。

## 4. 第三批：先做官方入口，保持产品边界

以下均未核到足够的个人静默换号或每日领取契约。启动时只需定位用户指定的官方安装；登录、授权及可见权益归本人。找不到安装就显示帮助，不自动安装或打开同名程序。

| 适配器 | 一手证据和可提供的入口 | 映射、降级和测试 |
|---|---|---|
| `kimi/guide` | [Kimi CLI 登录](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-command.html)支持 `kimi login` 设备授权。[交互命令](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/slash-commands.html)包含 `/login`、`/logout`、`/workspace`、`/usage`。 | 会员登录、开放平台 API Key 分开；工作区是账号下的选择。设备码只给本人看，不收集命令错误流。测试取消、过期、个人切企业后不新增账号，旧工作区用量失效。 |
| `qwen/guide` | [认证方式](https://qwenlm.github.io/qwen-code-docs/en/users/configuration/auth/)区分 Qwen OAuth 订阅、ModelStudio Coding Plan、Token Plan、标准密钥；入口 `/auth`。[订阅设计](https://github.com/QwenLM/qwen-code/blob/main/docs/design/qwen-subscription.md)说明本地用量含义。 | 只显示用户选定的渠道；`/usage` 不充当服务端余量，切模型不算换号。测试渠道切换、不支持 OAuth 的构建、未订阅。 |
| `trae/guide` | [国区账号升级](https://docs.trae.cn/ide_important-notice-for-trae-account-upgrade-and-integration)面向个人用户；[订阅管理](https://docs.trae.cn/ide_subscription-management)可查积分和明细；[设备限制](https://docs.trae.cn/ide_device-limit)由本人在官方界面处理。 | 只引导账号管理及“右上角头像 → 用量管理”。昵称头像变化不新建账号；手机号不用于自动合并，不能代退其他设备。测试账号升级、设备上限、国区和国际安装并存。国际站不继承国区规则。 |
| `codebuddy/guide` | [编程端 CLI](https://www.codebuddy.ai/docs/cli/slash-commands)可 `/login`、`/logout`，`/stats` 是运行统计；[国内用量](https://www.codebuddy.cn/docs/ide/Account/usage)有资源包和企业额度，[国际站](https://www.codebuddy.ai/docs/ide/Account/usage)支持用量明细导出。 | 即使官网出现 WorkBuddy Code 字样也要核具体产品。用户自愿导出的历史扣费只能作账单，不能反推即时余额。测试两个安装同品牌、导出时间缺口、企业与个人并存。 |
| `cursor/guide` | 核查时[旧 CLI 参数页](https://cursor.com/docs/cli/reference/parameters)重定向至 [Grok Build 自托管 worker 文档](https://docs.grok.com/build/agents-window/cloud-agent/self-hosted/worker-reference)。该文的 `cursor-agent status` 仅就该命令环境成立。 | 暂只识别并打开用户选定的 IDE；不请求团队服务密钥，不把 worker、SDK、同名 `agent` 的身份映射成桌面账号。测试旧版、改名、PATH 上其他同名工具。 |
| `devin/guide` | [Windsurf 旧入口](https://docs.windsurf.com/windsurf/getting-started)现指向 [Devin Desktop 登录文档](https://docs.devin.ai/desktop/getting-started)。[套餐说明](https://docs.devin.ai/desktop/accounts/usage)区分旧企业 Credits 与 ACU 等计量。 | 分版本打开官方登录和套餐管理，保留原产品标签，不把旧安装自动迁成新账号。测试旧版、个人订阅、团队池、新旧单位同时存在。 |

## 5. 对接现有 Rust 代码：先做能力分发，再考虑扩充 trait

### 5.1 以代码而不是旧清单为准

- [当前平台接口](../../src/core/platform.rs)含 `id`、`detect`、`accounts`、`import_current`、`switch`、`refresh_credits`、`refresh_checkin`、`claim_daily`、`remove` 九项。`refresh_checkin` 是只读方法，不能用 `claim_daily` 探测。`switch` 的契约是保存、关闭、写回、重启；打开一个配置或网页不满足该契约。
- [当前模型](../../src/core/model.rs)中 `PlatformKind` 已有 WorkBuddy、ZCode、Qoder、MiniMax，`Edition` 只有 China / International。保留现有八个稳定键；新平台按需注册，只有全球版的只枚举一个合法组合，不用笛卡尔积生成虚构的国内版。`Edition` 表示产品区服，不是 CLI / IDE、登录方式或个人 / 团队。
- [WorkBuddy 路径模块](../../src/platforms/workbuddy/paths.rs)中的按区服解析方式可作目录组织参考；只共享平台无关的辅助函数，不复用它的登录路径、存储布局或网络行为。本稿不要求该适配器为其他产品改接口。

### 5.2 可并行的最小边界

新增一个注册描述和可选能力接口即可。下面是**待实现的草图**，`QuotaSnapshot` 等是建议类型，未写入工程。只接引导的平台注册静态入口，无需伪造 `Platform` 的九个方法。

```rust
enum Surface { Desktop, Ide, Cli }
enum Access { Unsupported, Guide, Read, NativeAction }

struct Features {
    identity: Access,       // 当前是谁
    switch_account: Access,
    launch_profile: Access,// 新进程使用哪份配置
    quota: Access,
    reward_status: Access,
    claim: Access,
}

trait Companion {
    fn features(&self) -> Features;
    fn inspect_current(&self) -> Result<IdentityView, PlatformError>;
    fn quota_current(&self) -> Result<QuotaSnapshot, PlatformError>;
    fn start_profile(&self, local_id: &str) -> Result<LaunchReceipt, PlatformError>;
}
```

- 注册键：`(PlatformId, Surface, install_id)`。`install_id` 是栖木分配的本地标识；另存 `profile_id?`、`subject_id?`、`org_id?`。只有平台确实提供稳定主体时才跨启动绑定；不按显示名、邮箱后缀、同一台电脑或地区语言合并。
- `Features` 取平台、版本、安装形态和当前认证方式的交集。`Guide` 由 UI 展示固定指引，不调用写方法。可选方法默认返回明确的“不支持此能力”，不要拿 `NotAvailable` 伪装“平台确认今天无奖励”。已实现 `Platform` 的适配器可直接保留，由分发层按能力决定调用哪个接口。
- `IdentityView` 区分未知、未登录、登录但未核实主体、已核实主体。`LaunchReceipt` 只证明进程已启动，可记录进程号、配置标识和启动时间。`accounts()` 只读本地，`detect()` 不启动程序；登录查询或刷新由单独动作触发。不可导入时提供“关联配置 / 添加别名”，不给 `import_current` 塞假快照。
- `QuotaSnapshot` 包含来源、观察时间、归属范围和一组桶。每桶用 `(scope, bucket_id, window)` 去重，记录方向（已用 / 剩余）、单位（积分 / 次 / 比例 / 券）、值与可空的重置或到期时间。显示比例时保留精度；无重置时间不显示倒计时。仅同账户、同单位、同可用范围、互不重叠且有完整证据的剩余整数积分可做检查加法后投影为 `CreditsState::Ready`。不能投影就只画桶，绝不填假总数。
- 奖励键独立于客户端：`(平台, 区服, 主体, 活动, 窗口)`。同一账号手机和 IDE 共享的活动不因端不同重复提醒；没有稳定主体只能按本地关联做提醒，不能保证跨端去重。`Unknown`、`Unavailable`、已关闭提醒与平台确认已领分开。只有存在官方可写契约、身份匹配且本人明确授权，才可能分发 `claim_daily`；本次新增候选一律不开放后台领取。

### 5.3 Windows 执行和失败处理

[进程模块](../../src/core/process.rs)的 `launch(executable, args, working_dir)` 返回 PID，不能代替带独立环境、管道、超时和退出码的 CLI 请求。建议用标准库 `std::process::Command` 分两类执行，不增加跨平台运行时：

1. **前台交互**：用户主动打开登录、查看或选择配置。固定可执行路径、固定操作枚举、参数分离，目录经确认，不从当前项目搜索可执行程序。只在子进程选择配置，不写机器环境。用户登录或设备授权不采集终端内容，不自动点确认。终端退出不等于退出登录。
2. **后台查询**：仅允许固定的非交互查询，使用中性工作目录，不附带项目上下文；在后台线程并发排空 stdout、stderr，限制总量和时间。建议普通查询 10 秒、结构化输出 1 MiB 上限，超限拒绝解析；长期 stdio 连接按单条消息限额。不得把原始响应、邮箱、环境变量值、授权链接或设备码写日志、错误框或夹具。
3. **竞态**：每个安装 / 配置串行处理改变身份的操作。读请求携带 `(target, generation, request_id)`；切区、换登录、解绑均递增 generation。旧响应晚到直接丢弃。平台共用登录的多个区服按安装互斥；解绑只撤销本地关联，不关闭用户原有进程。
4. **失败**：没有安装 → `NotInstalled`；明确认证失效 → `NeedsLogin`；权限不足、超时、结构漂移 → 解释原因并给官方入口，不自动退出。最近成功值可保留时间并标“上次读取”，不覆盖成 0。查询失败不锁住打开配置或人工登录。未来若有写操作结果不确定，应先查状态，不重试领取。
5. **落盘**：只保留栖木自己的必要元数据。复用 [secret.rs](../../src/core/secret.rs) 的随机 ID、必要时 DPAPI 保护、带备份原子写。拒绝将任意网页、MCP 工具、模型密钥或组织 API 当用户登录凭证；本方案不复制浏览器数据、不代理请求，也不设置跨账号自动轮换。

## 6. 离线验收和交付顺序

### 可直接给开发者的样例

下列是**栖木内部的假数据**，不对应任何厂商的真实 JSON。用假时钟、假进程、内存存储、假 stdio 实现；未授权显式实测前，命令只捕获结构化调用意图。

```json
{
  "target": "fixture-cli",
  "generation": 7,
  "identity": "signed_in_unverified",
  "buckets": [
    {"scope":"group-a","window":"5h","direction":"remaining","unit":"percent","value":0},
    {"scope":"group-a","window":"week","direction":"remaining","unit":"percent","value":63.5},
    {"scope":"group-b","window":"day","direction":"remaining","unit":"count","value":3}
  ]
}
```

期望：界面显示当前 CLI 的三条独立数据，第一桶明确耗尽，其余各自有效；既不是“总积分 66.5”也不是“未登录”。若当前代次已为 8，三条全部丢弃。

| 夹具 | 关键断言 |
|---|---|
| 空目录、版本未知、同名工具、包装器被策略拦截 | 探测零启动、零网络；不自动安装，不认成其他发行版 |
| 配置 A、B 重名；路径含空格中文；标签含引号 | 仅内部标识进入选择器；参数不含标签，无字符串脚本拼接 |
| 未登录、权限受限、真实 0、超时、额度单位未知 | 五种结果不混淆；最近成功值不会被错误刷新清零 |
| 活动前一秒、边界、次日、变更时区、过期规则 | 一轮最多一次本地提醒；用户未核对不算领取；不发写请求 |
| 旧身份响应晚到、解绑后刷新、错区结果 | 零错绑、零已删账号复活；其他配置和客户端未被关闭 |
| 内含假邮箱、假短码、无效 JSON、超长行 | 日志只含平台、阶段、错误类别和耗时；没有原始响应 |
| 未实现能力被直接调用 | 服务层拒绝，不能只靠 UI 隐藏按钮；查询失败不阻断配置启动 |

### 目录分工与放行条件

| 批次 | 可并行任务 | 通过条件 |
|---|---|---|
| 0 | 一人维护平台注册、能力分发和只读进程边界；另外三路用本地假实现开发 | 不改变已存在的稳定键、WorkBuddy 调用与状态含义 |
| 1A / 1B / 1C | `minimax/profile`、`qoder/campaign`、`antigravity/quota` 各自独立 | A→B→A 不串配置；国区绝不显示国际活动；多窗口不错误求和。三路均可单独回退到指引 |
| 2 | Codex、Claude、Kiro 共用进程执行器，独立解码；ZCode、Copilot 共用指引框架 | 假事件乱序、缺字段与身份变化全部通过，并验证读取不产生领取、登出或模型调用 |
| 3 | 其余六个产品按实际安装需求逐项开放 | 有明确版本、官方依据、可复现失败样例和回退；不足时只显示入口 |

实施后再执行仓库已有的格式检查、锁定依赖测试、Clippy、release 构建。只有经本人授权，才用专门的 Windows 测试账号检查实际启动器、用户取消、前台读数对照和跨端影响；发布记录须标清客户端形态、版本、区服、认证渠道和未验项目。**本文仅是调研与实现计划，没有新增依赖、修改产品代码或完成真实平台验收。**
