# Antigravity 国际版：当前 CLI 配额

2026-12-16 核对。代码：[适配器入口](../../src/platforms/antigravity/mod.rs) · [安装核验](../../src/platforms/antigravity/install.rs) · [子进程](../../src/platforms/antigravity/cli.rs) · [窗口解析](../../src/platforms/antigravity/quota.rs) · [合成测试](../../src/platforms/antigravity/tests.rs)。

## 已实现的边界

只查官方默认安装中**当前登录的 CLI**。登录状态不能证明用户的账号身份，不能自动创建账号卡片，也不能据此推断 IDE、桌面 App 或其他配置中的账号。通用 `accounts()` 返回空数组，`refresh_credits()` 返回不可加总的说明，不启动程序。未实现切号、代登录、导出、签到、领取或轮询。

在后续 UI 中，将“刷新当前 CLI”作为单独动作，点击时在工作线程实例化或复用 `Antigravity::new(Edition::International)`，调用 `query_current(&cancel)`。不要塞进账号批刷。每次创建新的 `AtomicBool(false)`；切换目标、关闭窗口时把旧标记置为 true，不要复位旧标记。只在请求代次和当前选中平台仍匹配时接收结果。返回的 `UsageSnapshot` 包含采集时间、已知窗口和不能解释的窗口数；它不是账号积分。失败时禁止把旧值当作刚刷新；换目标后不能继续显示原目标结果。本适配器不落盘或保存上一次快照。**此批不包含可点击的 UI。**

## 命令与信任边界

- [Google 安装排错](https://antigravity.google/docs/cli/troubleshooting/)给出的 Windows 目录是 `%LOCALAPPDATA%\agy\bin`。Perch 用系统已知文件夹定位 `agy.exe`，不从 PATH、工作目录或用户输入的命令启动。列表探测只打开本地文件核对路径，版本留空；存在文件不代表已验证或已登录。
- [官方命令](https://antigravity.google/docs/cli/reference/)及[配额说明](https://antigravity.google/docs/cli/commands/usage/)确认，1.5.22 起可在不启动交互会话的情况下查询。先执行一次 `agy login --status`；成功后再执行一次 `agy usage --json`。不回退到提示词、模型调用或私有 HTTP 接口。认证未完成、明确不支持、网络故障和不可解释的响应分别处理。
- 只有显式查询才计算 SHA-512。首批认可 [1.5.31](https://github.com/google-antigravity/antigravity-cli/releases/tag/1.5.31) 的 [Windows x64 清单](https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/windows_amd64.json)与 [ARM64 清单](https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/windows_arm64.json)核对的单文件摘要。两份清单在核对时均指向 Google 存储中的构建 `1.5.31-6688508300099584`。清单会滚动，运行中不下载或信任新清单。升级后未核实的新版本也会拒绝执行；请手动使用官方 `/usage`，待确认新版本文件类型、版本、摘要及脱敏样本后再维护 `RELEASES`。不能把压缩包摘要当作 exe 摘要，不能从用户本机文件学习信任。
- 文件路径逐级排除重解析点与非固定盘，校验及启动时保留目录和文件句柄；用 Windows 10+ 的 [CNG SHA-512](https://learn.microsoft.com/en-us/windows/win32/seccng/cng-algorithm-pseudo-handles)。校验、状态和查询共用 20 秒预算；标准输入关闭，标准输出每步最多 128 KiB，错误流最多 16 KiB。超时、取消或超限只终止本次创建的直接子进程，不操作其他客户端。预算在文件分块读取、进程运行及结果接收时检查，不能抢占已阻塞的系统调用。
- 不读取账号文件、令牌、浏览器或系统凭据。仅检测若干替代认证来源的环境变量是否存在，不取其值；有 API Key 等覆盖配置时拒绝，以免移除覆盖后查到另一账号。官方 CLI 自行处理登录和联网；不承诺其不更新自身缓存。

## 可验证的数据

官方文档说明剩余量可能是比例或次数，但没有承诺稳定 JSON 键名。此次结构参考[1.5.22 实际输出的去账号记录](https://github.com/pingdotgg/t3code/pull/47750)和[该记录中的字段](https://github.com/pingdotgg/t3code/blob/main/apps/server/src/provider/antigravityUsageLimits.test.ts)，独立写了合成数据；它们不是 Google 对未来格式的保证。仅当成功响应明确声明 `command.name = usage` 才读取 `command.data.groups[].buckets[]`，按已知模型组、桶 ID 和窗口共同匹配 Gemini 或 Claude/GPT 的五小时、每周窗口。保留 `remaining_fraction` 原始剩余比例（含 0），不跨组、跨窗口求和。保留合法 UTC 秒级重置时间，缺失、纪元占位或非预期格式不显示。对缺少窗口的企业桶、未知模型组、未证实的次数单位单列未知；无可用窗口时返回 `UnknownFormat`，不解析自由文本。原始错误与响应不传进 UI。

离线检查：`cargo test --offline --locked --bin cadt-perch platforms::antigravity`。使用合成 runner、结构化 JSON、CNG 已知向量和当前测试二进制的独立子进程，覆盖固定参数、登录失败、版本、取消、超时、双路输出上限、未知单位、重复桶、重置时间和脱敏。未运行真实 agy，未验证真实登录、网络额度读数、ARM64 实机或实际按钮。
