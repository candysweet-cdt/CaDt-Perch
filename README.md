# CaDt-Perch（栖木）

多平台 AI 账号的“栖木”：**快捷账号切换 + 每日积分/签到领取**（不做 API 反代）。
账号在这里停一停，随手换一只，顺便把每日积分收了。

**WorkBuddy 国内版 / 国际版**提供账号和积分操作；**MiniMax Code 国内版**管理独立终端配置；ZCode、Qoder 国内及国际版、Antigravity 和 Codex 提供分平台手动核对路径，未接管登录。

## 技术栈

| 项 | 选型 |
| --- | --- |
| 语言 | Rust（edition 2024） |
| UI | Win32 原生窗口 + GDI/GDI+ 自绘（owner-draw，无 WebView） |
| 系统能力 | `windows-sys`（DPAPI、进程/窗口、文件、WinHTTP） |
| 序列化 | `serde` + `serde_json` |
| 产物 | 单个 `cadt-perch.exe`，无运行时依赖 |

目标：exe 约 1–2 MB、常驻内存约 10–30 MB、启动 < 100 ms。

## 目录

```
src/                 应用入口与原生 UI
  main.rs            消息循环 / 窗口
docs/HANDOVER.md     接手文档（当前进度、架构计划、环境与注意事项）
docs/research/       参考工具的逆向逻辑笔记（自行整理，不含第三方源码）
```

## 开发

```bash
cargo build --release
cargo test
```

> 产品范围：只做账号快捷切换与积分领取，**不做反代/网关**。
> 所有凭据只保存在本机，不落日志、不外传。

## 界面与协作

- [栖木 UI 规范](docs/ui-system.md) · [Rust / Win32 代码约定](CONTRIBUTING.md) · [令牌定义](src/ui/tokens.rs)
- [甜澄栖枝预览](assets/perch.png) · [Windows 图标](assets/perch.ico) · [完整 SVG](assets/perch.svg) · [小尺寸 SVG](assets/perch-small.svg)
- 工作台按 Windows 应用主题和高对比设置绘制，窄窗通过左上角菜单选择平台。「更多」可重命名或解绑，切换及添加前请先保存工作并退出客户端。Cargo 构建会用 SDK 的 `rc.exe`（MSVC）或 `windres`（GNU）将 ICO 嵌入 EXE，无需另带图标目录。
- 开发检查：`cargo fmt -- --check`、`cargo test --locked`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo build --release --locked`。只有更改图稿时才需要 `powershell.exe -NoProfile -NonInteractive -File .\tools\export-icon.ps1`。
