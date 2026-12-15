# Codex CLI 国际版：只读限额接入

## 当前用户能用什么

栖木仅提供官方查看指引：在已有 Codex CLI 会话中输入 `/status`，或在 ChatGPT 的“设置 → 用量”核对当前账号和工作区。CLI 的身份不代表浏览器或 ChatGPT 桌面端身份；API Key 计费与 ChatGPT 订阅限额不同。

**自动读取尚未开启**。本次没有可核验的独立 CLI 和选择可信程序的授权入口。平台刷新不会自行执行 PATH 中的命令、寻找桌面端内置程序、读取用户登录文件或连接既有会话。未连接不等于未安装或已登出；不会建立虚拟账号、写回凭据或将未读到的限额显示成零。切换、添加账户、改名、解绑、签到和领取均不执行。

## 已实现及验证的边界

`src/platforms/codex/` 内提供一次性 `Codex::read_limits`。连接由调用者交付；当前只有合成数据的内存测试通道，不是已打开的 CLI 进程。

1. 每条连接只发送一次 `initialize`；握手确认稳定 API 字段和 Windows 运行目标后发送 `initialized`。不申请实验功能。握手字段只判断协议形态，不能证明可执行文件可信。
2. `account/read` 固定 `refreshToken: false`，只判断类型及 `requiresOpenaiAuth`，不保留邮箱或外部账户 ID。明确需要认证且身份为 ChatGPT 才继续。空账户结合是否要求认证区分未登录与不适用。API Key、Bedrock、未知类型不请求订阅限额。
3. `account/rateLimits/read` 读取全量桶。按当前请求 ID 接受响应；较旧响应不覆盖当前值，未来响应、含请求 ID 的服务端调用和含糊的封包直接拒绝。收到身份变更通知即丢弃本次结果，下次需重新授权读取。限额变更通知没有可靠的全量顺序号，不能直接覆盖另一时间窗口：查询中最多重读一次完整快照，再次变化则标为本次无有效结果。
4. 每次读取共享 6 秒截止时间，单行至多 64 KiB、合计 256 KiB、最多 32 行和 64 个桶。传输实现也必须能主动中断阻塞读写。错误只返回固定枚举，不回显原始消息或 stderr。

## 数据表示

- 优先 `rateLimitsByLimitId`；仅缺失或 null 时读取兼容视图 `rateLimits`。空映射不回填旧额度。拒绝重复桶键和内部标识冲突。
- 每桶主窗口、次窗口可分别缺失。保留已用百分比、时长（分钟）、重置时刻（Unix 秒）；不硬编码 5 小时或周。未知不是零，缺省不是无限。
- 工作区余额单列，十进制字符串不转浮点。可用重置次数只取 `rateLimitResetCredits.availableCount`，不据详情行数猜测，不消费。没有有效数据时返回 Unknown。
- 不把任何窗口、工作区余额、重置次数拼进个人 `CreditsState::Ready`，也不把重置称为签到。通用积分入口仅返回官方用量查看指引。

## 启用真实读取前的验收门槛

需要用户主动选定并核验官方 CLI（绝对路径、可信来源、启动时版本/文件一致性），明确同意为当前 CLI 身份发起一次查询。实现独占 stdio 连接，只接收协议层固定的请求；禁用 shell、网络监听及连接已在运行的服务，限制 stdout/stderr、进程生命周期和超时回收；界面以专用分项视图展示，用户身份变化时清空过期结果。官方进程仍可能自行联网运行，不能把 `refreshToken: false` 解释成整个客户端绝不会变更登录态。在这些条件未通过前保持手动模式。

离线回归：`cargo test --offline --locked --bin cadt-perch platforms::codex::`。测试只用合成响应，无真实登录、模型调用、真实额度、进程退出或联网验证。

依据：[官方 App Server 协议](https://developers.openai.com/codex/app-server/) 的 Initialization、Account 和 Rate limits 章节；[官方用量指引](https://help.openai.com/en/articles/11369540-using-codex-with-your-chatgpt-plan)；[仓内平台研究 E 节](platform-integration-research.md)。
