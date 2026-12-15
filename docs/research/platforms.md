# 参考工具逆向笔记（自行整理，仅记录机制，不复制源码）

更新时间：2026-12-16。来源均为公开 GitHub 仓库的 README / 说明，协议可能随客户端升级失效。

---

## 1. WorkBuddy（国内版 `workbuddy-desktop.info` / 国际版 `workbuddy-desktop-ai.info`）

参考：`agent-tools/WorkBuddy签到器`（本机旧实现，Rust Win32）、`88lin/workbuddy-auto-signin`、
`Minatoxiaohu/agent-auto-signin`。

### 凭据位置
- 旧路径（≤5.13.0，以及国际版 5.12.4）：`%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\<info>`
- 新路径（国内版 5.13.1+）：`%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info`
  - 迁移标记 `<file>.migrated`；登出标记 `<file>.logged-out`。
  - 新版存在登录文件 / logged-out 标记 / `.migrated` 时用新路径，否则回退旧路径。
- 登出标记必须按版本各自的文件名派生，否则两版共用旧目录时会互相误判“已登出”。
- 数据目录：国内版 `%USERPROFILE%\.workbuddy`，国际版 `%USERPROFILE%\.workbuddy-ai`。
- 设备绑定：`login-device-nonce`，切号前按账号保存、切回时恢复，避免被判新设备。

### 账号识别与凭据
- 凭据 JSON 包含 `account.uid`、`account.type`（personal/enterprise）、`account.accountType`、`account.isIOA`、
  `account.isCurrentOneIdEnterprise`、`auth.domain`、`auth.accessToken`。
- 5.13+ 的敏感字段（accessToken / refreshToken / phoneNumber / nickname）为加密信封：
  `{"$wbEncrypted":1,"envelope":"<base64(JSON)>"}`；信封含 `keyId/suite/nonce/authTag/ciphertext`，
  算法 AES-256-GCM（`suite` = sym-v1），AAD 由 `WB-AAD\0` + 版本字节 + 长度前缀的 framing 标签/套件/keyId 拼成。
- 解密密钥由客户端原生存储能力提供：用客户端自带 Electron 运行时（`ELECTRON_RUN_AS_NODE=1`、`-e` 脚本）
  调用 `process._linkedBinding('electron_browser_workbuddy_storage').loggerGet()`，
  再经客户端 asar 内 `main/credential-protection.js`（旧版为 `src2.js`/`dist.js`）的导出函数取
  `symmetric` capability。密钥只在子进程内存中使用。
- 读取顺序：模块布局依次尝试；拿不到密钥则昵称/积分显示“暂不可用”，不影响账号切换。

### 切号逻辑
1. 关闭 WorkBuddy（先正常关闭，超时后强关）；运行中以管理员启动时启动器需同级权限。
2. 备份当前登录文件与数据库；把当前账号的凭据捕获入库（DPAPI 保护保存）。
3. 写入目标账号的已存凭据、移除 logged-out 标记、恢复该账号的 device nonce。
4. 重新启动 WorkBuddy；启动后记录 last_started_at。
5. “添加账号”：清空登录文件 + 写 logged-out 等待标记 → 启动客户端 → 登录成功后签名变化触发捕获。
6. 作为“快捷切换器”，个人账号普通本地会话的共享（`workbuddy.db` 的 user_id 改写与 bridge 同步）是可选项，
   v1 不做，后续按需加。

### 积分 / 签到
- 接口域：`www.workbuddy.cn` / `www.codebuddy.cn`（国内），`www.workbuddy.ai`（国际）。
- 积分：`POST /billing/meter/get-user-resource-summary`（个人）；
  企业：`POST /v2/billing/meter/get-enterprise-user-usage`。
  请求头：`Authorization: Bearer <token>`、`X-User-Id: <uid>`、`X-Domain: <domain>`（企业再加 `X-Enterprise-Id`/`X-Tenant-Id`）。
  个人返回 `data.Packages[].CycleRemainCapacity` 求和；401/403 → “需登录”。
- 签到状态：`POST /billing/meter/checkin-activity-status` → `data.active`、`data.today_checked_in`。
- 领取：`POST /billing/meter/daily-checkin` → `code 0` 成功，`10001` 视为今日已领，随后重查状态。
- 目前通过客户端 Electron 助手脚本发请求（免去在 Rust 侧解密信封），请求 12s 超时。

---

## 2. ZCode（z.ai / bigmodel）

参考：`L0NE-6/ZCode-Daily`、`fangchunaappid/zcode-checkin`、`developerdh/zcode-plan-claim`、
`c4elovek-cmd/zcode-global-build`、`FireLv/magpie-zcode-gift`、`8797a/Xzcode`、`pjpv/zcode-switch`。

- 形态：限时套餐/活动套餐领取（含 **ZCODE GLOBAL BUILD**、周末礼包等），并非传统签到。
- 账号体系分国内（bigmodel）与国际（z.ai），令牌不通用；默认客户端版本号影响活动投递（如 marketing 需 ≥3.17.1）。
- 接口：`GET /api/v1/zcode-plan/billing/preview`、`GET /api/v1/marketing/touch?seq=0`、
  `POST /api/v1/event/report`（app_launch / app_daily_active 补报资格）、
  `POST /api/v1/zcode-plan/billing/claim {plan_id}`、`POST /api/v1/marketing/touch/action`（confirm 回执）。
  基址 `https://zcode.z.ai`。
- 结果码：`0` 成功；`1003` 已领过（按成功）；`1005` 今日次数/名额用完；`3007` 验证码未通过；`401` 登录失效。
- 验证码：领取接口需要阿里云 `X-Aliyun-Captcha-Verify-Param`；脚本无法自动求解，需用户从客户端抓一次；
  部分工具用有头 Chrome 过无痕验证或只做通知、在 ZCode 会话内触发领取。
- 凭据：客户端登录态加密保存在本机（`credentials.json` / 加密凭据 / magpie 的 plugin-auth.json 等）；
  各工具用各自方式解密或走 OAuth 设备码拿 JWT + device_mid。
- 切号：退出客户端 → 写回目标账号凭据/登录态 → 重启；每账号独立 device_mid。

## 3. Qoder（国内 CN / 国际）

参考：`Minatoxiaohu/agent-auto-signin`、`88lin/workbuddy-auto-signin`、`techysy/CreditDaddy`、
`NextAgentX/qoder-trae-workbuddy-switch`、`Serennity007/super-qoder`。

- 每日 100 Credits（北京时间 10:00 刷新，领取后 30 天有效），走 campaign 活动体系。
- 凭据：`auth.v1.dat`，Electron safeStorage 密文；Windows 走 DPAPI；钥匙串条目 `Qoder CN App Safe Storage`。
  解密后为账号会话（Cookie / token）。
- 请求头 `Cosy-ClientType` 必须为 `"10"`（客户端逆向值），否则活动列表恒为空。
- 查询：`GET https://openapi.qoder.com.cn/sash/api/v1/me/campaigns`；
  领取：`POST .../campaigns/{id}/claim`（找 `actionType=CLAIM_BENEFIT`、`benefit.kind=CREDITS`、
  `claimStatus=CLAIMABLE` 的项；`replayed=true` 或已 CLAIMED 按已领处理）。
- 国际版还带设备风控凭据；账号切换即替换客户端的登录态文件后重启客户端。

## 4. MiniMax Code

参考：`Minatoxiaohu/agent-auto-signin`、`AIcivilization/dsh-checkin-all`、`KaraBilly/auto-checkin`。

- 每日 400 积分（连签第 4/7 天 1000）。
- 新版（2026-10-19 起）：`~/.minimax/auth/<env>/<region>/mcode-public/auth.json`，
  OAuth 不透明 token（`mmoat_` 前缀），`Authorization: Bearer`，域名 `agent.minimax.cn`；
  旧版回退 webview leveldb 里的 JWT。
- 积分接口：`.../signin/status`、`.../signin/claim`（以实际版本为准）。
- 刷新 token 为**轮换制**：刷新后必须原子写回 `auth.json`，否则原客户端会被登出。
- 支持 device flow + PKCE 重新授权。

## 5. 其他同类的通用经验

- 多账号切换的通用做法：每个账号保存一份凭据快照（本机 DPAPI/加密），切号时关闭客户端 → 写快照 → 重启；
  能保留独立设备标识（device_mid / nonce）就保留以降低风控。
- 每个适配器都要有“只读预览”能力，先查状态再领，重复运行幂等。
- 自动签到类工具通常支持：本机凭据自动导入、多账号、定时/GitHub Actions、结果 JSON 输出；
  海外/云端定时任务无法使用本机 DPAPI 解密，所以本项目定位桌面端本地执行。
