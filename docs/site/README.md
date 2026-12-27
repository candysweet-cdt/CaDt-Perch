# 栖木官网源文件（perch.candysweet.top）

CaDt-Perch 的官网页面源文件：静态 HTML + CSS + 少量内联 JavaScript，无构建步骤、无外部字体 / 脚本 / 图片请求。双击 `index.html` 即可在浏览器预览。

- `index.html`：顶部公告（可关闭并记住）、吸顶导航、首屏、核心功能、界面预览、平台支持表、下载、常见问题、关于项目、深色页脚。
- `site.css`：WorkBuddy 风格的白底 + 大圆角 + 松针绿主色；默认**浅色**主题，右上角月亮 / 太阳图标可切换全站深浅（`localStorage` 的 `perch-theme`），页脚为深色并带 `PERCH` 描边水印。
- `assets/`：品牌素材与截图。
  - `perch.svg`、`perch-small.svg`：仓库品牌 SVG 副本。
  - `banner.png`：CandySweet 品牌横幅（来源 `docs/brand/banner.png`），压缩为 256 色 PNG。
  - `screenshots/`：**浅色主题、合成演示数据**的 0.3.0 界面截图（`workbench-light.png`、`tasks.png`、`analysis.png`），不含真实账号与打码块，全部 256 色 PNG 压缩；不要与 `docs/screenshots/`（README 用的真实运行 + 打码截图）混用。
- 交互：滚动到哪个区块，导航对应项亮起下划线；模块进入视口时渐入，离开顶部时渐出（`[data-reveal]`，尊重 `prefers-reduced-motion`）；界面预览顶部为胶囊分段切换（工作台 / 定时任务 / 账号分析），下方为横向滚动吸附轮播（左右箭头、方向键，隐藏原生滚动条），分段与轮播双向同步；公告栏可关闭。
- 深色主题：墨绿黑底 + 渐变面板 / 卡片微光 / 黄太阳切换按钮 / 深色页脚绿光，表格带斑马纹；右上角切换并记住选择（默认浅色）。
- 文档：顶部导航、页脚站内导航、FAQ 与「关于项目」渠道里的「文档 / 在线文档」统一指向 `/docs/`（由文档站在同一域名下托管，不随本目录部署）。部署到 `C:\perch` 时 `/docs/` 需已在 nginx 同站点下提供。
- 下载：首屏「立即下载 cadt-perch.exe」直接指向 GitHub latest 直链 `https://github.com/candysweet-cdt/CaDt-Perch/releases/latest/download/cadt-perch.exe`（自动跟随最新发行版，发版不用改页面）；按钮右侧圆形 ↓ 按钮悬停（触屏点按、键盘聚焦）展开 GitHub Releases / Gitee Releases 两个发布页入口（`.dl-more` / `.dl-more-menu`，浅深主题都适配，Esc 或点外部收起）。

## 维护

- 改版后用桌面（1440）与窄屏（390）两种宽度检查：无横向溢出、图片与锚点正常、浅深主题都可读。
- 替换 `screenshots/` 时同步更新页面上的 `width` / `height` 与 `alt`。
- 页面不展示本机 API 反代相关信息；新增功能请先确认是否适合公开在官网上。
- 官网由维护者自行发布；本目录只保存页面源文件，不包含部署脚本、凭据或服务器配置。
