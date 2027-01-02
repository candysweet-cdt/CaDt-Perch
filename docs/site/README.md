# 栖木官网源文件（perch.candysweet.top）

CaDt-Perch 的官网页面源文件：静态 HTML + CSS + 少量 JavaScript（首页内联，文档页共用一份本地 `docs.js`），无构建步骤、无外部字体 / 脚本 / 图片请求。双击 `index.html` 即可在浏览器预览。

- `index.html`：顶部公告（可关闭并记住）、吸顶导航、首屏、核心功能、界面预览、平台支持表、下载、常见问题、关于项目、深色页脚。
- `site.css`：WorkBuddy 风格的白底 + 大圆角 + 松针绿主色；默认**浅色**主题，右上角月亮 / 太阳图标可切换全站深浅（`localStorage` 的 `perch-theme`），页脚为深色并带 `PERCH` 描边水印。
- `assets/`：品牌素材与截图。
  - `perch.svg`、`perch-small.svg`：仓库品牌 SVG 副本。
  - `banner.png`：CandySweet 品牌横幅（来源 `docs/brand/banner.png`），压缩为 256 色 PNG。
  - `screenshots/`：**浅色主题、合成演示数据**的 0.3.0 界面截图（`workbench-light.png`、`tasks.png`、`analysis.png`），不含真实账号与打码块，全部 256 色 PNG 压缩；不要与 `docs/screenshots/`（README 用的真实运行 + 打码截图）混用。
- 交互：滚动到哪个区块，导航对应项亮起下划线；模块进入视口时渐入，离开顶部时渐出（`[data-reveal]`，尊重 `prefers-reduced-motion`）；界面预览顶部为胶囊分段切换（工作台 / 定时任务 / 账号分析），下方为横向滚动吸附轮播（左右箭头、方向键，隐藏原生滚动条），分段与轮播双向同步；公告栏可关闭。
- 深色主题：墨绿黑底 + 渐变面板 / 卡片微光 / 黄太阳切换按钮 / 深色页脚绿光，表格带斑马纹；右上角切换并记住选择（默认浅色）。
- 文档：顶部导航、页脚站内导航、FAQ 与「关于项目」渠道里的「文档 / 在线文档」统一指向 `/docs/`，即本目录下的 `docs/`（见下节）。服务器需按目录索引提供 `/docs/`（`/docs` 重定向到 `/docs/`，静态托管的默认行为）；部署到 `C:\perch` 时把 `docs/` 一起复制到 `C:\perch\docs\` 即可。
- 下载：首屏为分段胶囊按钮（`.hero-dl`）：主按钮「下载 Windows 版」直接指向 GitHub latest 直链 `https://github.com/candysweet-cdt/CaDt-Perch/releases/latest/download/cadt-perch.exe`（自动跟随最新发行版，发版不用改页面）；右上角黄色徽标（`.cta-tag`）显示 `最新版 · vX.Y.Z`，发版后同步改；右侧下拉区（`.dl-more` / `.dl-more-btn`，悬停、触屏点按、键盘聚焦展开，Esc 或点外部收起）展开 `.dl-more-menu` 卡片三项：Windows（64 位）直链下载、GitHub Releases、Gitee Releases（标题 + 小字说明，浅深主题都适配）。

## 文档页（`docs/`）

- 目录式 URL：`docs/index.html` → `/docs`（概览），`docs/gui/`、`docs/cli/`、`docs/tui/` 下的 `index.html` → `/docs/gui`、`/docs/cli`、`/docs/tui`。
- 样式与脚本在根目录：`site.css`（全站基础）+ `docs.css`（文档布局、正文排版、代码块、表格、按键、提示块，深色主题在同一文件后半段）+ `docs.js`（主题切换、`code[data-lang="cmd|json"]` 轻量高亮、命令块复制按钮、侧栏目录高亮、窄屏导航折叠；全部是渐进增强）。
- 页面之间、与首页之间一律用相对路径（`../`、`../../`），`file://` 双击也能预览；文档页依赖根目录的 `site.css`、`docs.css`、`docs.js` 与 `assets/`，不要把 `docs/` 单独拷走。
- 布局：宽 ≥ 64rem 时左侧是吸顶的文档导航（四个页面 + 本页目录），窄屏折叠为正文上方的 `<details>`；正文最大宽 52rem，表格在容器内横向滚动。
- 内容约定：
  - 命令行与终端界面页标注「对应 v0.4.1」，发版后同步改页面里的版本号；「0.3.5 新增」徽标是引入版本的历史标记，不要随发版改动；平台取值表与 `--help` 输出同序（`src/app/mod.rs` 的 `PLATFORMS`）。
  - 示例输出一律是合成数据（`a***e@example.com`、「工作」「备用」等），不贴真实账号；截图只用 `assets/screenshots/` 的浅色演示图。
  - 不展示本机 API 反代：桌面界面页不列该子页，命令行里 `account freeze` 的说明与 `usage` 的输出示例都略去了相关措辞。
  - 改命令行文档时以 `src/cli/args.rs` 的 `Spec`、`src/cli/help.rs` 与各子命令源码为准。

## 维护

- 改版后用桌面（1440）与窄屏（390）两种宽度检查：无横向溢出、图片与锚点正常、浅深主题都可读。
- 发版时同步更新页面里的版本号：公告文字与 notice key（`perch-notice-vX.Y.Z`）、首屏下载按钮徽标 `最新版 · vX.Y.Z`、下载区「vX.Y.Z 发行版」链接、关于项目「当前版本」与页脚。
- 替换 `screenshots/` 时同步更新页面上的 `width` / `height` 与 `alt`。
- 页面不展示本机 API 反代相关信息；新增功能请先确认是否适合公开在官网上。
- 官网由维护者自行发布；本目录只保存页面源文件，不包含部署脚本、凭据或服务器配置。
