# 国内平台接入状态

本批次只接适配器与应用层注册，不变更 WorkBuddy 的实现。原生欢迎页尚未接应用层，因此本表不等于桌面入口已经上线。

| 平台 | 已实现的适配能力 | 暂不提供 |
| --- | --- | --- |
| MiniMax Code 中国区 | 校验受支持的本地 CLI 安装布局，按 Perch 本地别名关联官方 --profile；用户主动打开官方登录或指定配置 | 不导入登录文件，不代替本人授权，不自动查询或领取用量和签到 |
| ZCode 中国区 | Windows 安装、版本、运行状态探测；切区、重新登录及用量查看的官方手动指引 | 不自动切号、不将运行态当登录态，不代查额度或领取 |
| Qoder 中国区 | Windows 安装、版本、运行状态探测；按中国站规则引导到客户端头像 → 权益中心 | 不复用国际站规则，不猜测个人资格、余额和领用结果，不自动签到、不设自动提醒 |

官方资料：[MiniMax Code CLI](https://github.com/MiniMax-AI/minimax-code) · [ZCode 配置](https://zcode.z.ai/cn/docs/configuration) · [ZCode 使用统计](https://zcode.z.ai/cn/docs/usage-stats) · [Qoder 中国站活动规则](https://docs.qoder.cn/events/100credits)（规则可能更新）。

接界面时应区分“安装”“已登录”“手动引导”“服务端已确认”，不以空值显示 0，不给 ZCode 和 Qoder 渲染自动领取按钮。MiniMax 的登录／打开配置应由用户明确点击，先确认信任本机官方 CLI 安装。未测试第三方真实账号。
