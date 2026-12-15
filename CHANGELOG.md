# 更新日志

本项目遵循 [语义化版本](https://semver.org/lang/zh-CN/)。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)。

## [未发布]

### 计划中

- 在真实客户端上验证切换、领取、添加与解绑的写流程。
- 多平台侧栏折叠：8 项平台在紧凑布局下改为「更多」菜单。
- 真实屏幕手测：键鼠、焦点、读屏、输入法、跨屏 DPI、最小窗、高对比。

## [0.1.0] - 2026-12-16

首个公开版本。账号切换与积分/签到能力目前只覆盖 WorkBuddy，其余平台为只读识别与手动指引。

### 新增

- **工作台**：Win32 原生窗口 + GDI/GDI+ 自绘，8 个平台入口（WorkBuddy 国内版 / 国际版、ZCode 国内版、Qoder 国内版 / 国际版、MiniMax Code 国内版、Antigravity 国际版、Codex 国际版）。
- **WorkBuddy 适配**：账号列表与当前登录自动捕获、导入当前账号、切换并启动、添加账号、重命名、解绑；积分与签到查询、今日积分领取。
- **MiniMax Code 适配**：管理用户自行创建的官方 CLI 配置引用，可添加、重命名、启动与移除，不读取或保存登录凭据。
- **只读平台**：ZCode、Qoder、Antigravity、Codex 提供安装与运行状态探测、官方手动核对路径，不接管登录、不代领。
- **公共层**：DPAPI 凭据保护、临时文件 + 原子替换写入、覆盖前备份轮转、进程探测与启动、后台任务队列（工作线程结果回投主线程）。
- **应用层**：纯状态机管理选中、忙碌与提示；请求代次识别过期响应，重复点击只接受一次。
- **界面基线**：`docs/ui-system.md` 定义颜色用途、字级、密度、焦点与验收矩阵；令牌集中在 `src/ui/tokens.rs`，系统外观由 `src/ui/system.rs` 解析。
- **图标**：甜澄栖枝 SVG / PNG / 七帧 ICO，由 `build.rs` 嵌入 EXE。

### 已知限制

- 仅 Windows；切换、领取、添加、解绑的写流程只在合成夹具上测试，尚未在真实客户端验证。
- 真实屏幕上的键鼠、读屏、输入法与跨屏 DPI 行为未测。

[未发布]: https://gitee.com/candysweet-cdt/CaDt-Perch/compare/v0.1.0...main
[0.1.0]: https://gitee.com/candysweet-cdt/CaDt-Perch/releases/tag/v0.1.0
