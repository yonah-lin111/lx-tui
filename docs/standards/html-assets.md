# HTML 资源规范

本文定义 `assets/` 目录下的浏览器前端资源的目录划分、文件格式、提供方式与编辑约束。设置页等浏览器前端以独立静态文件维护，经 `include_str!` 编译进二进制，并按独立路由提供给浏览器。

## 定位与范围

- `assets/` 存放**浏览器前端资源**（HTML / CSS / JS）与其它需要原样嵌入二进制的静态文件。
- 前端资源与 TUI 渲染无关：页面通过本地回环服务的 JSON API 与 `app` 通信，不由 ratatui 绘制。
- 不使用 Rust 模板引擎生成 HTML，不引入 WASM 前端；资源以原生 HTML/CSS/JS 编写，保持零构建工具链。
- 未使用的资源不提前创建；`assets/` 按需增长。

## 目录与命名

```text
assets/
  web.html                统一 Web 控制台结构（Home / Settings / Usage / Todo 单文档；src/settings/service/page.rs 经 include_str! 加载）
  web.css                 全局外壳样式（顶部 bar、共享 toast、视图容器、统一滚动条、全局 hidden、加载遮罩与骨架原语）
  web.js                  共享核心（token、DOM 帮助函数、toast、自绘 select）、hash 路由、主题切换、懒初始化与全局加载编排
  i18n_dict.js            Web 控制台简体中文翻译字典（`I18N_ZH`，以英文原文为键）
  i18n.js                 Web 控制台多语言运行时（`EN` / `中文` 切换、静态 DOM 翻译、动态重绘订阅与 `web_language` 持久化）
  theme.css               可选主题样式（`html[data-theme="glass"]` 下的 iOS 液态玻璃覆盖；Default 主题不受影响）
  home.css                Home 仪表盘样式（非当前视图时以 media="not all" 挂起；Default 主题 Editorial 叙事布局：无框 Hero、4 格 KPI 遥测条、全宽 52 周热力图、7:5 焦点区与自包含 tooltip，不含 Glass 规则）
  home_charts.js          Home 52 周使用热力图渲染（分位数 5 级色阶、悬停明细与点击下钻 Usage 单日）
  home.js                 Home 聚合仪表盘控制器（读取 `/api/home`，驱动 Editorial Hero / 4 格 KPI / 52 周热力图 / Focus Todos / Runtime & Settings，处理 `Tokens/Requests` 与顶部统一 `Today/7d/30d` 切换、下钻 Usage 单日与 Todo 搜索）
  settings.css            Settings 视图样式（非当前视图时以 media="not all" 挂起）
  settings_paste.js       General 页粘贴菜单自定义项编辑组件
  settings_md_lex.js      Settings 长文本 Markdown + `&&&`/`+++` 词法扫描、块触发与缩进/列表纯函数引擎
  settings_md_editor.js   Settings 8 个 Markdown/提示词文本框的原位高亮叠层与光标锚定快捷菜单
  settings.js             设置页骨架、侧栏分组、操作条与 General 业务（首次进入 Settings 视图才初始化）
  settings_commands.js    Right Panel -> Prompt 自定义斜杠命令管理（`command/{agentMD,agentBlock}`）
  settings_docs.js        Right Panel -> Docs 全局纯 Markdown `/` 模板管理（`command/docsMD`）
  settings_todo_types.js  Right Panel -> Todo 页 Todo 类型前缀（内置只读类型、自定义类型与预设调色板）
  settings_models_card.js 模型卡片渲染、单价（Pricing）、模态与思考等级编辑组件
  settings_models.js      Models 视图脚本（全局草稿、供应商编辑与保存）
  settings_connect.js     Quick Connect 视图脚本（预设列表、表单、OAuth、连接状态与预设草稿）
  settings_mcp.js         MCP 视图脚本（服务器草稿、探测与保存）
  settings_skills.js      Skills 视图脚本（技能草稿与保存）
  settings_agents.js      Agents 视图脚本（外部 Agent CLI 与 Hybrid ACP 适配器探测、远端更新检查与后台安装/更新日志）
  settings_subagents.js   Subagents 视图脚本（角色、委派模式与模型锁定）
  settings_sandbox.js     Sandbox 视图脚本（全局模式、网络、提权开关、额外可写根与规则状态）
  settings_plan.js        Plan Mode 视图脚本（Plan 模式内置工具、`inspect_command` 程序白名单与 MCP 三态覆写策略）
  settings_hooks_tools.js Hooks 视图工具选择器组件（三态匹配模式切换、内置与 MCP 工具芯片渲染及反向解析）
  settings_hooks.js       Hooks 视图脚本（三层配置查看/编辑、正则与字段实时校验、启停与仓库信任审批）
  settings_openclaw.js    OpenClaw 视图脚本（多主机卡片、配对指引、Quick Import 远程探测与全局开关）
  settings_ai_web.js      AI Web 视图脚本（DeepSeek / Gemini / Grok 三站点首轮 XML 注入提示词与默认开关）
  usage.css               模型用量统计看板样式（非当前视图时以 media="not all" 挂起）
  usage_charts.js         模型用量统计看板原生 SVG 图表渲染与格式化工具
  usage.js                模型用量统计看板状态、筛选、汇总卡、表格与分页脚本（首次进入 Usage 视图才初始化）
  todo.css                Todo 看板样式（非当前视图时以 media="not all" 挂起；刻意与 usage.css 重复以保持视图隔离）
  todo_charts.js          Todo 看板原生 SVG 图表：日趋势分组柱、状态环图、P0–P3 横条与分桶
  todo.js                 Todo 看板状态、筛选、汇总卡、图表调用、表格与分页脚本（首次进入 Todo 视图才初始化）
  oauth_callback.html     OAuth 浏览器回调结果页模板（src/config/ai/oauth/browser.rs 经 include_str! 加载）
```

- 文件名使用小写 `snake_case`，一名一页；同一页面的 HTML / CSS / JS 共用词干（`<name>.html` / `.css` / `.js`）。
- `web.html` 是唯一 HTML 文档：`GET /`、`GET /settings`、`GET /usage`、`GET /todo` 都返回它，前端读取 `location.pathname` / `location.hash` 决定初始视图；页面内顶部 bar 用 hash（`#/`、`#/settings`、`#/usage`、`#/todo`）切换，旧地址启动时规范化为 `/?token=...#/<view>`。
- **视图级样式隔离**：`home.css`、`settings.css`、`usage.css` 与 `todo.css` 都以 `media="not all"` 引入，`web.js` 只切换当前视图样式表的 `media`，多套通用选择器不会同时生效；`web.css` 只放全局外壳、共享反馈组件、统一滚动条与全局 `.hidden`，`.select-*` 等存在视图差异的样式仍留在各自视图 CSS。视图 CSS 不得再重复定义这些全局能力；`home.css` / `todo.css` 为保持视图隔离刻意重复必要的图表/tooltip 样式，修改任一侧不得连带另一侧。**主题覆盖集中在 `theme.css`**：全部规则以 `html[data-theme="glass"]` 前缀限定，并在视图样式表之后加载；不得把玻璃主题规则散落到视图 CSS。
- **脚本职责与加载顺序**：共享核心与路由固定在 `web.js`，各视图主脚本保留页面骨架与业务函数并暴露 `init<View>View`，其余子视图脚本按 `<name>_<section>.js` 组织，均在 `page::asset` 登记并按 HTML 中的顺序加载（`web.js` → `i18n_dict.js` → `i18n.js` → `settings_paste.js` → `settings_md_lex.js` → `settings_md_editor.js` → `settings.js` → `settings_commands.js` → `settings_docs.js` → `settings_todo_types.js` → `settings_models_card.js` → `settings_models.js` → `settings_connect.js` → `settings_mcp.js` → `settings_skills.js` → `settings_agents.js` → `settings_subagents.js` → `settings_sandbox.js` → `settings_plan.js` → `settings_hooks_tools.js` → `settings_hooks.js` → `settings_openclaw.js` → `settings_ai_web.js` → `settings_remote.js` → `usage_charts.js` → `usage.js` → `todo_charts.js` → `todo.js` → `home_charts.js` → `home.js`）。这些脚本共享同一全局作用域，加载顺序即依赖顺序：后加载文件可调用先加载文件定义的全局函数与变量；`web.js` 必须最先加载，且只定义共享核心与路由，不立即发数据请求。跨文件禁止重复声明顶层 `const` / `let` / `function`。
- **首屏加载态**：`init<View>View` 必须返回首次数据加载 Promise（同步视图除外），由 `web.js` 的顶部进度条 `#page-loading` 等待 settle，进度条最短 180ms、不遮挡内容；数据容器在首次加载时绘制与最终布局同尺寸的局部骨架（骨架原语在 `web.css`），骨架切数据只淡入一次，刷新/筛选保留旧数据。状态指示器（`.action-status`）宽度跟随文案、不预留固定 `min-width`，使用 `tabular-nums` 与 `nowrap`；spinner 只占自身槽位，容器整体右对齐保证右侧按钮位置稳定。已有数据时刷新只转 `.status-spinner`，不得把 `Updated HH:MM:SS` 改成 `Refreshing…`。
- **结构、样式、脚本分文件维护**：HTML 不含内联 `<style>` / `<script>` 正文，改为 `<link rel="stylesheet" href="/<name>.css">` 与 `<script src="/<name>.js"></script>`。
- 若确需嵌入非 HTML 资源（图标、字体等二进制），单独放置并以扩展名区分；二进制用 `include_bytes!`，文本用 `include_str!`。

## 提供方式

- 资源经**独立路由**提供，与页面同源：`GET /web.css`、`GET /theme.css`、`GET /web.js`、`GET /i18n_dict.js`、`GET /i18n.js`、`GET /home.css`、`GET /home_charts.js`、`GET /home.js`、`GET /settings.css`、`GET /usage.css`、`GET /todo.css`、`GET /todo_charts.js`、`GET /todo.js` 等已登记资源。浏览器对每个资源独立发起请求；服务端统一返回 `Cache-Control: no-store`，避免二进制重启后命中旧资源。
- 每个资源在 Rust 侧以 `include_str!` 嵌入，注册进静态资源表（`page::asset`：路径 → `(Content-Type, body)`），由路由分派；新增资源只需在表中加一行。
- `Content-Type` 必须正确：`.css` 用 `text/css; charset=utf-8`，`.js` 用 `text/javascript; charset=utf-8`，`.html` 用 `text/html; charset=utf-8`。
- 资源表按**白名单**匹配：只有登记过的裸路径在 token 校验之前放行；其它路径仍走正常校验与路由（未知路径回 404）。
- **静态资源不含敏感内容，故不要求 token**（浏览器 `<link>` / `<script>` 请求不携带 query token）；页面 `GET /` 与所有 JSON API 仍逐请求校验 token，写操作仍做同源校验。
- 页面所需数据一律经 JSON API 拉取，随每个请求附带 token；资源本身不做数据渲染。

## 格式约束

- **禁止外部请求**：不得出现 `http://` / `https://` 链接、CDN、外链字体或外链图片。全部资源本地嵌入，保证离线可用，并满足「无外部资源」的测试断言。
- CSS 以 `:root` 集中配色令牌（`--bg` / `--panel` / `--accent` 等），组件只引用变量，不写死颜色；页面声明 `color-scheme: dark`。可选主题在 `theme.css` 中以 `html[data-theme="<name>"]` 覆盖令牌与少量结构规则，默认主题保持原样；具体色值只允许出现在令牌定义处，组件规则仍引用变量。

## 主题、语言与持久化

- 顶栏右侧的自绘 select 提供语言（`EN` / `中文`）与主题（`Default` / `Glass`）切换：
  - 主题写入 `settings.json` 的 `web_theme`（取值 `default` / `glass`，默认 `default`）；
  - 语言写入 `settings.json` 的 `web_language`（取值 `en` / `zh`，默认 `en`）；
  - 两者均经 `PUT /api/config` 持久化，不使用 localStorage 作为权威来源。
- 页面响应前服务端读取 `web_theme` 与 `web_language`，并注入 `<html lang="..." data-theme="..." data-lang="...">`（`zh` 对应 `lang="zh-CN" data-lang="zh"`），保证刷新后首帧即呈现正确外观与语言；`web.js` / `i18n.js` 启动时再读一次 `/api/state` 兜底同步。用户已手动切换后到达的旧响应必须忽略，保存失败要回滚并提示。
- `Glass` 主题的壁纸用纯 CSS 渐变模拟，不打包位图；字体切换为系统 SF Pro 栈，`Default` 保持 monospace。
- **玻璃动效与分段控件契约**：顶栏 `.web-tab-pill` 与视图内 `.range-group` / `.provider-tabs` 的 `.seg-pill` 共用同一套滑动指示块（`transform` / `width` + `--spring-ease`）；设置页 `nav.side`、`.select-menu` 与 `.command-list` / `.provider-list` 使用竖向 `.seg-pill`（`transform` / `height`）。指示块只锁定在当前可见的 `.active` / `.selected` 选中项上，不在 hover / focus 时跟随漂移，点击切换或下拉菜单方向键切项时保留平滑滑动；整批重绘 `.command-list` / `.provider-list` 必须经 `clearSegmentList` 保留直属 `.seg-pill`，避免切项时销毁重建导致瞬移。文字颜色按三档令牌区分（非选中且非 hover 偏灰 `--glass-tab-idle`、hover 提亮 `--glass-tab-hover` 且保持透明底色、选中态最亮 `--text`），所有分段/导航/列表/菜单项均需通过内缩式 `:focus-visible`（`--glass-focus-ring`）提供不被滚动容器裁剪的键盘焦点指示，容器与按钮必须同为胶囊圆角。带左右外边距的竖向 tab 必须同步扣减宽度（`calc(100% - 16px)`），不得因 `overflow-y:auto` 产生横向滚动条；竖向定位优先用 `offsetTop` / `offsetHeight`，避免浮层 scale 动画导致尺寸漂移。视图切换只允许新视图 `glass-enter` 做透明度淡入，旧视图立即 `display:none`，禁止整页 `filter` / `transform` / 离场层；`animationend` 清理必须判断 `event.target` 是视图自身。所有动效在 `prefers-reduced-motion` 下关闭；不得在 Default 主题下新增玻璃动效。
- **UTF-8 编码**；HTML 以 `<!DOCTYPE html>` 开头，`</html>` 加换行结尾。
- 面向现代浏览器（系统自带浏览器即可），不使用需要构建或转译的语法。
- Web 控制台用户可见文案默认英文，支持切换简体中文（静态 HTML 保持英文原文并标注 `data-i18n*`，中文映射集中维护于 `i18n_dict.js`）；注释用简体中文，与代码规范一致。

## 与 Rust 的对接

- 每个资源以一个纯函数暴露，签名固定返回 `&'static str`，内部用 `include_str!`：

  ```rust
  pub fn html() -> &'static str {
      include_str!("../../../assets/web.html")
  }

  pub fn asset(path: &str) -> Option<(&'static str, &'static str)> {
      match path {
          "/web.css" => Some(("text/css; charset=utf-8", include_str!("../../../assets/web.css"))),
          "/web.js"  => Some(("text/javascript; charset=utf-8", include_str!("../../../assets/web.js"))),
          _ => None,
      }
  }
  ```

- `include_str!` 路径相对源文件；资源参与增量编译，修改后重新 `cargo build` 即生效，**无需额外构建步骤**。
- 路由层在 token 校验前先查静态资源表，命中即按登记的 `Content-Type` 返回；未命中继续走原有 token/同源校验与路由。
- 页面与 API 的契约（路径、方法、字段名）由服务端 `handlers` 定义；改接口时同步更新页面脚本中的 `fetch` 调用与相关测试。

## 安全约束

- 服务仅监听回环地址且带 capability token；页面从 `location.search` 读取 `token` 并在数据请求中附带，不改写这一约定。
- 写操作（非 GET/HEAD）会被服务端做同源校验；页面不得从第三方来源发请求。
- 不引入 `innerHTML` 注入等 XSS 面：动态文本使用 `textContent`，避免拼接未经转义的用户数据。
- 资源内不内联任何密钥；token 只经 URL 传入。

## 编辑与验证

- 直接编辑 `assets/` 下的文件即改变前端，遵循上述格式约束。
- 迁移或拆分必须保持**输出字节不变**时，用 `git show HEAD:<旧文件>` 或抽取脚本做逐字节比对，再跑测试。
- 设置页相关测试位于 `src/settings/service/tests.rs`：统一 shell 与四个页面地址的断言在页面响应内，CSS / JS 断言需**单独请求对应资源**再断言；改动结构、样式或脚本时同步更新这些断言，避免测试与资源漂移。
- 浏览器资源契约测试位于 `tests/web_assets.rs`：按 `web.html` 顺序校验脚本清单，Node.js 可用时逐文件检查并按同一顺序拼接后再 `node --check`，同时校验 `getElementById('静态 id')` 必须存在于 `web.html`。改动脚本或页面结构后至少运行 `cargo test --test web_assets`。
- 提交前按影响范围执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。
- 交互与外观改动无法由 Agent 在终端内验证，需由用户运行 `cargo run` 并在浏览器中确认。

## 不使用 Tailwind CSS

本项目**不引入 Tailwind CSS**，理由如下（评估结论，非临时取舍）：

- 三种引入方式都不符合项目定位：
  - **Play CDN**（`<script src="https://cdn.tailwindcss.com">`）：违反「零外部资源」约束，且官方声明仅用于开发；不可用于本项目。
  - **Standalone CLI**：需下载并随仓库分发一个外部可执行文件，在 `justfile` / CI 增加构建步骤与产物管理，破坏「纯 `cargo` 构建」。
  - **npm + Vite / PostCSS**：重新引入 Node 工具链，与本项目「单二进制、零前端工具链」定位冲突最大。
- 页面规模小（2 个视图、约 10 个字段），现有原生 CSS 变量主题已足够；Tailwind 的收益不足以覆盖新增的构建链与产物治理成本。
- 现有测试断言精确 CSS 片段，替换为 Tailwind 需大面积重写断言，回归风险高。

若未来确需引入，应作为独立决策走 `docs/feature/` 设计评审，并优先评估 **Standalone CLI**（唯一不引入 Node 的选项），同时把构建产物（生成的 `.css`）与扫描配置一并纳入版本管理。
