# Qoder 区服接入边界

## 换号交接（2026-12-16 核对）

账号登录和活动领取是两件事。宿主按**用户选择的区服**调用 `qoder::account_handoff(edition)`；`.rows` 是三行短指引，`.text` 是完整换号提示，`.url` 固定指向对应区服的 CLI 登录排障页，不含参数。原有 `guide(edition)` 只管活动。两种说明都不启动程序、不打开网页，不记录用户操作。安装探测只覆盖桌面产品，不能用它判断 CLI 是否存在。

- **中国站 IDE**：保存任务后在客户端退出当前账号，按目标账号原有方式登录，在「设置 → 通用」核对账号、订阅和组织。原灵码／阿里云、Qoder 中国站全家桶、企业专属域名各有适用范围；**升级合并是不可逆操作，不是换号**。若提示升级、迁移或注册，先停下核对。依据：[IDE 快速入门](https://docs.qoder.cn/getting-started/qodercn-ide-get-started)、[阿里云登录方式说明](https://help.aliyun.com/zh/lingma/qoder-cn-ide-jetbrains)、[个人版升级影响](https://help.aliyun.com/zh/lingma/qoder-cn-qoder-cn)。
- **国际版 IDE**：在客户端退出当前账号，从右上角用户图标重新登录，浏览器中确认目标账号后授权，返回 IDE 核对账号与计划。依据：[国际版 IDE 快速入门](https://docs.qoder.com/zh/quick-start)。独立桌面产品可分别在[中国站](https://docs.qoder.cn/qoder/security-and-authorization)／[国际版](https://docs.qoder.com/zh/qoder/security-and-authorization)的「设置 → 个人资料」核对身份。不要用 CLI 登录状态推断 IDE 或桌面端已经换号。
- **CLI**：仅在本人已安装并信任的对应版本的**交互会话内**操作。先用 `/status` 核对。若当前身份正确则结束，未登录可直接 `/login`。确需换号时先确认没有环境令牌覆盖，输入 `/logout` 并自行确认，再 `/login` 选择浏览器授权，最后用 `/status` 核对。环境令牌优先于交互登录；若存在须先按该站文档停用，受管环境咨询管理员。栖木不读写这些变量，也不发送、拼接或执行任何命令。

| 区服 | 交互终端 | 登录与身份优先级 | 换号顺序 | 启动参数和斜杠命令 |
| --- | --- | --- | --- | --- |
| 中国站 | `qodercn` | [认证](https://docs.qoder.cn/cli/authentication) | [登录排障](https://docs.qoder.cn/cli/troubleshoot-auth) | [参数](https://docs.qoder.cn/cli/cli-reference) / [命令](https://docs.qoder.cn/cli/slash-reference) |
| 国际版 | `qoder` | [认证](https://docs.qoder.com/zh/cli/authentication) | [登录排障](https://docs.qoder.com/zh/cli/troubleshoot-auth) | [参数](https://docs.qoder.com/zh/cli/cli-reference) / [命令](https://docs.qoder.com/zh/cli/slash-reference) |

两站均有 `login` 子命令，但它不按本地编号选择某个账号；`--config-dir` 覆盖配置根目录，未提供账号凭据隔离保证；`/profile` 是性能分析。未核实可直接指定已有身份的官方切换接口。因此 `switch` 和 `begin_add_account` 返回对应区服的 `Err(PlatformError::Message(...))`，前者给出换号步骤，后者只提示如何登录，不引导退出。不会同步、创建、删除或切换身份；不能根据外部页面或手动动作标记“已登录”“已切换”。

## Qoder 中国站

入口：`Qoder::new(Edition::China)?`，稳定键 `qoder-cn`。中国站适配不复用国际版参数、登录数据或活动状态。没有新增依赖。

- **检测安装**：只查 Windows 用户安装根目录 `%LOCALAPPDATA%\Programs` 与系统 Program Files 的有限候选目录。仅当普通 EXE 的版本资源 `ProductName` 明确为 Qoder CN 或国区 IDE 时才接受；按完整路径判断运行状态。名称仅为只读展示依据，不证明签名、登录或活动资格。自定义安装、未识别的产品名、目录连接和缺元数据的 EXE 都可能漏报，未探测到不等于用户没有账号。没有本机真机安装样本，目录/产品名候选是保守推断，尚不能称为已验证兼容。
- **界面**：展示对应区服的指引。固定 `GUIDE_URL` 只作规则参考；若宿主将来提供跳转，须由用户明确点击，不传账户信息。中国站桌面端左下角“头像 → 权益中心”手动查看；官网右上角“头像 → Settings → Usage”核对余额。未检测到电脑客户端也可查看规则。
- **状态**：`accounts()` 为空表示栖木没有保存任何账号；余额、领取状态均为 `Unknown`，不等同于零、未登录、可领或已领。不申请凭据、不读会话、不代切号、不自动领。所有写操作显式返回提示；界面应隐藏这些动作。打开指引不会更改账号、资格、提醒或领取状态。

## 规则快照（2026-12-16 核对，仅供开发参考）

[中国站活动说明](https://docs.qoder.cn/events/100credits)列出的 2026-11-19 起规则：有效试用、个人专业/高级/旗舰订阅或有效会员卡用户可能参加；免费体验及企业套餐不适用。按北京时间每天 10:00 换轮，每账号每轮本人主动领取一次 100 通用 Credits，每笔有效 30 天；桌面、移动或 IDE 可领，CLI 只能看用量。结束日待公告。**不能由此判断某个账号是否符合资格、是否已领，也不能把活动折算成现有余额。** 当前没有用户订阅提醒及资格确认流程，不安排定时任务、不展示动态承诺；后续如扩展需复核国区规则及活动有效期。

依据：[中国站下载页](https://qoder.com.cn/download)、[Windows 安装范围](https://docs.qoder.cn/qoder/install-windows)、[IDE 安装目录说明](https://docs.qoder.cn/user-guide/installation-guide)、[CLI 用量查询](https://docs.qoder.cn/cli/usage)、[微软版本资源读取约定](https://learn.microsoft.com/windows/win32/api/winver/nf-winver-verqueryvaluew)。

复核：`cargo test --locked --offline platforms::qoder`。单元测试使用合成产品元数据和运行状态，另以系统 DLL 只读核实 Win32 版本资源读取；不调用真实登录、领取或账号操作。

## Qoder 国际版

入口 `Qoder::new(Edition::International)?`，键 `qoder-intl`。只匹配独立的 `Qoder` / `Qoder IDE` 安装目录候选和版本资源产品名；中国站候选仍保持原样，两个区服都不根据屏幕语言、进程名或账号推断。安装与运行状态一次只来自同一个候选。Windows 安装范围见[国际版安装指南](https://docs.qoder.com/qoder/install-windows)，[IDE 官方 FAQ](https://docs.qoder.com/troubleshooting/common-issue)提供用户级程序目录参考；实际桌面发行包与自定义路径未验证。

`guide(Edition)` 统一给出当前区服指引和固定链接。国际版在客户端左下角“用量面板 → 礼物图标”核对活动；官网头像下的 “Settings → Usage” 看积分。这不是可领、已领或当前余额的证据。未探测到安装时仍可给出手动说明。

[国际站官方活动说明](https://docs.qoder.com/zh/events/100credits)，2026-12-16 核对：2026-11-19 10:00 新加坡时间（UTC+8）之后，仅 Pro 试用和个人 Lite / Pro / Pro+ / Ultra 套餐适用。Free、Teams 和 Enterprise 不适用；不能照搬中国站会员卡。按新加坡时间每天 10:00 换轮，符合条件的用户本人每轮主动领取 100 通用 Credits；每笔入资源包，有效 30 天。活动结束时间另行公告。没有个人账号状态或领取回执的受支持接口接入；组织用量 API 不等于个人账户状态。

### 每日积分活动的设备身份（2026-12-21）

国际版服务端只对带设备风控身份的请求下发每日 100 Credits 活动，基础请求头查不到活动。栖木在查询与领取前调用客户端自带的 `resources\umid\runtime-info.exe`（只运行已核验安装目录内、离线签名有效的文件；优先 `.qoder-versions\<版本>\resources`，再退回顶层 `resources`）生成 `Cosy-MachineToken / MachineCode / MachineType`，并补上 `Cosy-MachineId`、`Cosy-MachineHostname`、`Cosy-MachineOS` 与真实客户端版本，与官方客户端的活动请求一致。组件缺失、签名不符或运行失败时照常发请求，并在没有活动时明确提示缺少设备身份，不再只显示「暂不可用」；国内版不带这组头。身份只在内存中按账号缓存约 50 分钟，不落盘、不进日志。协议细节见 `docs/research/login-switch.md`。

这条链路只在国内版客户端上做过只读实测（组件定位、验签、运行、活动列表接口接受带身份头的请求）；国际版真机未验证。手动核对：`cargo test --locked --offline platforms::qoder::live_probe::live_probe_device_identity_read_only -- --ignored --nocapture`，只查询活动列表，不领取，也不输出令牌与身份值。

### 离线提醒策略（仅测试，无 UI、无定时任务）

- `campaign::evaluate` 接受特定国际区服、当前本地用户、可选官方复核和可选用户偏好，返回 `GuideOnly` 或 `VerifyInClient`。后者只允许提示用户前往核对，不能标成“可领”或“未领”。结果不写入 `CheckinState` 或积分状态。
- 单个本地用户主动 opt-in 才创建 `ReminderPreference`；当前选择必须与该用户一致，ID 是宿主的不透明本地编号。套餐是当前用户自述，必须在 7 天内确认并明确有效期，且仍在有效期内。未知、未确认、过期、换号、跨区均静默保留指引。
- `OfficialReview` 仅代表人工核对了**当前代码所表达的**国际版规则。公告变更后先传 `None`，不可把旧策略标记为已复核。记录超过 7 天、未来时间、缺失或已到活动结束时均静默。默认不注入规则快照，不联网轮询。
- 用 Unix 时间计算新加坡 10:00 边界，不取 Windows 时区。同一轮不因规则重新核对而变更 ID；点“本轮不再提醒”只影响本地偏好，旧卡不能抑制另一用户或清除更新的屏蔽。保存、调度或生成通知均留给另行评审，不操作真实账户。
