# Qoder 区服接入边界

## Qoder 中国站

入口：`Qoder::new(Edition::China)?`，稳定键 `qoder-cn`。中国站适配不复用国际版参数、登录数据或活动状态。没有新增依赖。

- **检测安装**：只查 Windows 用户安装根目录 `%LOCALAPPDATA%\Programs` 与系统 Program Files 的有限候选目录。仅当普通 EXE 的版本资源 `ProductName` 明确为 Qoder CN 或国区 IDE 时才接受；按完整路径判断运行状态。名称仅为只读展示依据，不证明签名、登录或活动资格。自定义安装、未识别的产品名、目录连接和缺元数据的 EXE 都可能漏报，未探测到不等于用户没有账号。没有本机真机安装样本，目录/产品名候选是保守推断，尚不能称为已验证兼容。
- **界面**：展示对应区服的指引。仅用户点击“查看中国站活动规则”后才由宿主在默认浏览器打开固定 `GUIDE_URL`，不传账户信息。中国站桌面端左下角“头像 → 权益中心”手动查看；官网右上角“头像 → Settings → Usage”核对余额。未检测到电脑客户端也可查看规则。
- **状态**：`accounts()` 为空表示栖木没有保存任何账号；余额、领取状态均为 `Unknown`，不等同于零、未登录、可领或已领。不申请凭据、不读会话、不代切号、不自动领。所有写操作显式返回提示；界面应隐藏这些动作。打开指引不会更改账号、资格、提醒或领取状态。

## 规则快照（2026-12-16 核对，仅供开发参考）

[中国站活动说明](https://docs.qoder.cn/events/100credits)列出的 2026-11-19 起规则：有效试用、个人专业/高级/旗舰订阅或有效会员卡用户可能参加；免费体验及企业套餐不适用。按北京时间每天 10:00 换轮，每账号每轮本人主动领取一次 100 通用 Credits，每笔有效 30 天；桌面、移动或 IDE 可领，CLI 只能看用量。结束日待公告。**不能由此判断某个账号是否符合资格、是否已领，也不能把活动折算成现有余额。** 当前没有用户订阅提醒及资格确认流程，不安排定时任务、不展示动态承诺；后续如扩展需复核国区规则及活动有效期。

依据：[中国站下载页](https://qoder.com.cn/download)、[Windows 安装范围](https://docs.qoder.cn/qoder/install-windows)、[IDE 安装目录说明](https://docs.qoder.cn/user-guide/installation-guide)、[CLI 用量查询](https://docs.qoder.cn/cli/usage)、[微软版本资源读取约定](https://learn.microsoft.com/windows/win32/api/winver/nf-winver-verqueryvaluew)。

复核：`cargo test --locked --offline platforms::qoder`。单元测试使用合成产品元数据和运行状态，另以系统 DLL 只读核实 Win32 版本资源读取；不调用真实登录、领取或账号操作。

## Qoder 国际版

入口 `Qoder::new(Edition::International)?`，键 `qoder-intl`。只匹配独立的 `Qoder` / `Qoder IDE` 安装目录候选和版本资源产品名；中国站候选仍保持原样，两个区服都不根据屏幕语言、进程名或账号推断。安装与运行状态一次只来自同一个候选。Windows 安装范围见[国际版安装指南](https://docs.qoder.com/qoder/install-windows)，[IDE 官方 FAQ](https://docs.qoder.com/troubleshooting/common-issue)提供用户级程序目录参考；实际桌面发行包与自定义路径未验证。

`guide(Edition)` 统一给出当前区服指引和固定链接。国际版在客户端左下角“用量面板 → 礼物图标”核对活动；官网头像下的 “Settings → Usage” 看积分。这不是可领、已领或当前余额的证据。未探测到安装时仍可给出手动说明。

[国际站官方活动说明](https://docs.qoder.com/zh/events/100credits)，2026-12-16 核对：2026-11-19 10:00 新加坡时间（UTC+8）之后，仅 Pro 试用和个人 Lite / Pro / Pro+ / Ultra 套餐适用。Free、Teams 和 Enterprise 不适用；不能照搬中国站会员卡。按新加坡时间每天 10:00 换轮，符合条件的用户本人每轮主动领取 100 通用 Credits；每笔入资源包，有效 30 天。活动结束时间另行公告。没有个人账号状态或领取回执的受支持接口接入；组织用量 API 不等于个人账户状态。

### 离线提醒策略（仅测试，无 UI、无定时任务）

- `campaign::evaluate` 接受特定国际区服、当前本地用户、可选官方复核和可选用户偏好，返回 `GuideOnly` 或 `VerifyInClient`。后者只允许提示用户前往核对，不能标成“可领”或“未领”。结果不写入 `CheckinState` 或积分状态。
- 单个本地用户主动 opt-in 才创建 `ReminderPreference`；当前选择必须与该用户一致，ID 是宿主的不透明本地编号。套餐是当前用户自述，必须在 7 天内确认并明确有效期，且仍在有效期内。未知、未确认、过期、换号、跨区均静默保留指引。
- `OfficialReview` 仅代表人工核对了**当前代码所表达的**国际版规则。公告变更后先传 `None`，不可把旧策略标记为已复核。记录超过 7 天、未来时间、缺失或已到活动结束时均静默。默认不注入规则快照，不联网轮询。
- 用 Unix 时间计算新加坡 10:00 边界，不取 Windows 时区。同一轮不因规则重新核对而变更 ID；点“本轮不再提醒”只影响本地偏好，旧卡不能抑制另一用户或清除更新的屏蔽。保存、调度或生成通知均留给另行评审，不操作真实账户。

