# 浏览器登录别名

> 已停用：Qoder 国内版 / 国际版与 ZCode 国内版已改为客户端登录快照切换（见 `docs/research/login-switch.md`），不再在界面启用浏览器资料别名。本模块代码与已有本机绑定数据保留，但 `Site::active` 返回空。

浏览器别名用于在指定 Microsoft Edge Stable 资料中打开对应区服的官方网页，不代表检测到该网页或客户端已登录；客户端账号须本人核对。支持 Qoder 国内版、Qoder 国际版和 ZCode 国内版，不接管其他客户端的登录或回调，也不替换已有的官方换号说明。

- 第一次用「添加别名」，选择本机 Edge 资料和易认的名称，按「绑定并登录」。资料目录需已在 Edge 中创建。之后选中该别名按「登录」即可，不反复选择和确认。冷启动时只有一个别名可直接打开；多个别名不自动指定，删除当前别名也不跳到其他账号。更换绑定和移除本机别名位于「更多」。
- 别名只记录栖木生成的 ID、显示名称、目录名、用于区分目录是否被删除重建的本机标识，按平台与区服分别保存。使用 Windows DPAPI、原子替换和本机备份。移除别名不删除或退出浏览器资料。栖木不读账号、Cookie、密码、`Local State`、`Preferences` 正文或历史记录，不导出、同步或后台访问网站。
- 只在用户明确操作时核对 Edge 默认稳定版安装路径、离线发行者签名及目录身份。存在可改写资料根目录的相关策略、缺少原绑定资料或验证失败时停止；绝不改用另一个资料。系统保存登录及官网授权由 Edge 与网站处理。目录命名遵循 Chromium 的 [`--profile-directory` 选项](https://chromium.googlesource.com/chromium/src/+/main/chrome/common/chrome_switches.cc)；微软的 [Edge `UserDataDir` 策略](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-policies/userdatadir) 可覆盖命令行数据目录，因此按保守路径拒绝相关显式策略。
- 官方固定入口来自 [Qoder 国内站](https://qoder.cn/)、[Qoder 国际站](https://qoder.com/) 和 [ZCode 登录说明](https://zcode.z.ai/cn/docs/configuration)。站点可能引导本人去官方其他地址完成验证；栖木只打开预定义起点，不转发验证码、自动提交或推断会话身份。
- 回归：`cargo test --offline --locked native_window_browser_fixture -- --ignored --nocapture --test-threads=1` 通过真实 Win32 窗口及隔离假 Edge 驱动验证首绑、一键重复、资料失效、重绑与区服隔离；`cargo test --offline --locked installed_edge_signature_only -- --ignored` 只检查本机 Edge 的可执行文件与签名，不启动浏览器或读取其资料。原生回归不验证真实网页授权或客户端登录。
