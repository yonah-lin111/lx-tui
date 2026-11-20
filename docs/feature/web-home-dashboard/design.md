# Web Home 仪表盘与 TUI Todo 日/周切换器 — 设计文档

- **分支**：`feature/web-home-dashboard`（已合并至 `dev` `569e4c33`，并移除 `.worktrees/web-home-dashboard`、分支及隔离库 `~/.lx-t-dev/db/worktrees/web-home-dashboard-53231c36`）
- **状态**：已合入 `dev`（完成 Editorial 开发者控制台、Default/Glass 双主题拆分、TUI Todo 日/周切换器、P1–P3 Review 修复与合并验证）
- **依赖规范**：`docs/standards/html-assets.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`

---

## 核心决策

| 决策 | 结论 | 说明 |
|---|---|---|
| **D1** | 只读脱敏聚合接口 | 新增 `GET /api/home?usageRange=7d\|30d`，单次请求返回 52 周热力图、7d/30d 用量摘要、Todo 状态与焦点清单（最多 6 条）、以及 Settings 脱敏环境概览。所有板块独立容错，严禁输出任何 API Key、Bearer Token、OAuth 凭证或环境变量值。 |
| **D2** | Editorial 开发者控制台布局 | 版心 `max-width: 1480px`（与 `Usage` / `Todo` 对齐），全页仅保留 **1 张图表**（52 周使用热力图）并移除 3 张旧导航跳转卡：<br>• **无框 Hero 顶栏**：大像素徽标框（`#lx-logo-art`）+ `lx-tui` + 运行态标识 + 当日日期 + 更新时间与 `Refresh`<br>• **4 格 KPI 遥测条**：`Spend (7d/30d)`｜`Tokens (7d/30d)`｜`365d Activity`（活跃天数 / 连续天数 / 最长连续）｜`Todo Completion (7d)`（含进度条）<br>• **全宽 52 周热力图卡**：`cell=20, gap=5` 大方块，含 `Tokens / Requests` 切换、悬停明细与点击下钻 `#/usage` 单日<br>• **下半 7:5 焦点区**：左 `Focus Todos`（最多 6 条，点击下钻 `#/todo` 搜索）｜右 `Runtime & Settings`（2×2 状态小格 + 健康徽标） |
| **D3** | Default / Glass 主题严格分离 | `assets/home.css` 只包含 Default 主题（黑白灰直角工业风，完全复用 `web.css` 令牌与等宽字体，零 `data-theme="glass"` 与零 `backdrop-filter`，热力图 `rx=0`）；全部 Glass 覆盖集中在 `assets/theme.css`（透出深色壁纸、SF Pro + 等宽数字混排、20px 圆角磨砂玻璃、胶囊按钮与 `.seg-pill` 滑块、`rx=4`）。 |
| **D4** | TUI 右侧面板 Todo 日/周切换器 | 在 `src/ui/right_panel/todo/` 明确区分“按天”与“按周”两级导航：周感知带两端 `‹` / `›` 与键盘 `[` / `]` 改为逐日步进（±1 天，跨周一/周日自动翻周）；分割线右上角周跨度升级为 `< DD-DD >` 翻周按钮（±1 周，窄屏自动退化为纯 `DD-DD` 且不暴露命中区），并为 4 个控件提供统一 hover tooltip。 |

---

## 一、Web Home 页面布局（Editorial）

### 1.1 桌面端线框（`> 1100px`，版心 `max-width: 1480px`）

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ [pixel logo]  lx-tui  [● Operational]            Updated 14:20:05 [Ref] │  ← .home-hero（无外框）
│               Local Agent Console · Fri, Nov 20                         │
├──────────────────┬──────────────────┬──────────────────┬────────────────┤
│ SPEND   [7d|30d] │ TOKENS (7D)      │ 365D ACTIVITY    │ TODO COMPL(7D) │  ← .home-kpis（4 等分）
│ $9.42            │ 3.4M             │ 244 days         │ 11 / 18    61% │
│ 128 req·72%cache │ cbcn/deepseek... │ 9d · best 24d    │ ████████░░░░░░ │
├──────────────────┴──────────────────┴──────────────────┴────────────────┤
│ Activity  48.2M tokens · $64.28 in 365d              [Tokens|Requests]  │  ← .home-heat-card（全宽）
│   Dec  Jan  Feb  Mar  Apr  May  Jun  Jul  Aug  Sep  Oct  Nov            │
│ M ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓                 │
│ W ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓                 │
│ F ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓                 │
│ Click any active day to inspect in Usage           Less □ ▓ ▓ ▓ ▓ More  │
├───────────────────────────────────────────┬─────────────────────────────┤
│ Focus Todos  5 today · 1 overdue          │ Runtime & Settings ●Healthy │  ← .home-bottom（7fr : 5fr）
│ [P0] Fix tooltip clipping...      overdue │ ┌────────────┬────────────┐ │
│ [P1] Sync cache hit rate...         today │ │ DEFAULT    │ PROVIDERS  │ │
│ [P1] Verify todo switcher...        today │ │ cbcn/...   │ 3/3 · 92 m │ │
│ ... (最多 6 条，点击下钻 #/todo)           │ ├────────────┼────────────┤ │
│                                           │ │ MCP SERVER │ SANDBOX    │ │
│                                           │ │ ● 4 ready  │ Full Acc.. │ │
│                                           │ └────────────┴────────────┘ │
└───────────────────────────────────────────┴─────────────────────────────┘
```

### 1.2 响应式断点

- `<= 1100px`：`.home-kpis` 变为 2×2；`.home-bottom` 转为单列堆叠。
- `<= 720px`：Hero 上下折叠；KPI 与 `Runtime & Settings` 子格均转为单列；热力图保留 `min-width: 780px` 横向滚动，不压扁方块。

### 1.3 图表与交互契约

- **52 周热力图（`assets/home_charts.js`）**：
  - 7 行（Mon–Sun）× 53 列，`cell = 20, gap = 5, leftPad = 36, topPad = 22`；按当前主题设置 `<rect>` 的 `rx`/`ry`（Default `0`，Glass `4`），主题切换时即时重绘避免 WebKit/Safari 偏差。
  - 5 级分位数色阶（`lv-0` 到 `lv-4`）；支持鼠标悬停与键盘聚焦（`Tab` / `Enter` / `Space`）；重绘前及按下 `Escape` / 滚动 / 切页时自动收起 `#chart-tooltip`。
  - 点击有数据的日期调用 `usageFocusDateFromHome(dateKey)` 并切到 `#/usage`（自动切 `custom` 单日范围、`logs` 标签并同步 UI）。
- **Focus Todos 下钻**：点击任意条目切到 `#/todo` 并调用 `todoFocusFromHome(text)`（放宽至 `all` 范围、清除状态/优先级筛选与防抖定时器、填入搜索词并切到 `todos` 标签）。
- **首屏与错误处理**：首次加载展示局部骨架；若首次请求失败则清除骨架、回退错误占位并将 Hero 状态置为 `Unavailable`；已有数据后点击 `Refresh` 仅旋转 `.status-spinner` 而不覆写 `Updated HH:MM:SS`。

---

## 二、后端接口契约（`GET /api/home`）

- **路由**：`GET /api/home?token=<token>&usageRange=7d|30d`（走 `tokio::task::spawn_blocking`，不阻塞 Tokio worker）。
- **只读与脱敏约束**：
  - 不执行 `install_system_skills` 等磁盘写操作；单次读取 `ai.json` 与 `connect.json` 后调用 `merge_runtime_ai_settings`，即使 `ai.json` 损坏也保留健康的 `connect.json` / 环境变量预设。
  - 禁止输出任何 `apiKey`、`oauth` token、`bearerToken`、`clientSecret`、`systemPrompt` 或本地敏感路径（数据库打开错误只写 `tracing::warn!`，响应返回简洁错误码）。
- **核心返回结构（camelCase）**：
  - `date` / `usageRange`
  - `heatmap`：`startDate`, `endDate`, `activeDays`, `currentStreak`, `longestStreak`, `totalTokens`, `totalRequests`, `totalCostUsd`, `days[]`, `error?`
  - `usage`：`range`, `days`, `startDate`, `endDate`, `summary`, `topModels[]`（最多 5 条）, `error?`（不重复查 `usage.daily`）
  - `todo`：`date`, `rangeDays`（`7`）, `summary`（`todayOpen`, `inProgress`, `overdue`, `total`, `open`, `done`）, `items[]`（上限 `HOME_TODO_ITEM_LIMIT = 6`）, `error?`
  - `settings`：`defaultModel`, `providers`（去重后的 `enabled` / `total` / `connectedPresets` / `totalPresets` / `totalModels`）, `mcp`（含 `ready`/`starting`/`failed`/`needsLogin`/`disabled`/`unknown`/`servers` 及项目级错误汇总）, `skills`（仅统计未遮蔽生效条目）, `subagents`（`BaseRole::ALL.len()`）, `sandbox`（含 `warning` 归口入 `errors`）, `commands`, `errors[]`

---

## 三、双主题设计规范

- **Default 主题（`assets/home.css`）**：
  - 严格复用 `assets/web.css` 令牌（`--bg`、`--panel`、`--field`、`--border`、`--border-strong`、`--accent`/`--accent-ink`、`--ok`/`--warn`/`--err`），所有扩展色值统一定义在 `:root`（`--home-heat-0..4`、`--home-heat-border`、`--home-starting`），组件规则禁止写死色值。
  - 直角边框、`rx=0` 热力图方块、继承全站等宽字体、`--z-tooltip: 200`（低于 `--z-toast: 1000`）。
- **Glass 主题（`assets/theme.css`）**：
  - 全部以 `html[data-theme="glass"]` 限定：透明 `.home-shell` 透出深色壁纸、SF Pro 混排等宽数字、20px 圆角磨砂 `.home-card`、徽标框冰蓝/粉微光、2×2 子格一级材质（避免玻璃叠玻璃）、胶囊 `Refresh` 与状态标识、`.home-kpi-top` 统一 `min-height: 28px`、`.range-group` 交由 `web.js` `MutationObserver` 驱动 `.seg-pill` 弹簧过渡、`rx=4` 透明翡翠热力图。

---

## 四、TUI 右侧面板 Todo 日/周切换器

- **交互分工**：
  - **按天切换（±1 天）**：周感知带左侧 `‹`（`TODO_DAY_PREV_LABEL`）、右侧 `›`（`TODO_DAY_NEXT_LABEL`）及快捷键 `[` / `]`，调用 `app::update::todo::shift_todo_day(state, ±1)`（跨周一/周日自动翻周并加载当日数据，同时重置行选择与 `todo_input_drag`）。
  - **按周切换（±1 周）**：顶部工具栏分割线右侧 `< DD-DD >`（`TODO_WEEK_PREV_LABEL` / `TODO_WEEK_NEXT_LABEL`），命中 `WeekStripHit::PrevWeek` / `NextWeek`，调用 `shift_todo_week(state, ±1)`。
- **渲染与窄屏降级**：
  - `render_divider_labels` 渲染左侧 `yyyy/mm/dd` 与右侧 `< DD-DD >`；宽度不足容纳 `< DD-DD >` 时退化为纯 `DD-DD` 且 `divider_week_button_rects` 返回 `None`；宽度 `10..=13` 时仍保留左侧 `yyyy/mm/dd`。
  - `write_cell` 覆写单元格前先执行 `cell.reset()`，保证 `<` / `>` 显示纯 `style::accent()`（无 `border_title()` 残留 `DIM`）。
  - 为 `TodoDayPrev` / `TodoDayNext` / `TodoWeekPrev` / `TodoWeekNext` 接入全局悬停 Tooltip。

---

## 五、文件清单

| 层级 | 文件 | 职责 |
|---|---|---|
| **Web 前端** | `assets/web.html`、`assets/home.css`、`assets/theme.css`、`assets/home.js`、`assets/home_charts.js`、`assets/web.js`、`assets/usage.js`、`assets/todo.js`、`assets/web.css` | Editorial 首页结构、Default/Glass 分离样式、热力图与交互、跨 Tab 下钻与全局 Escape 收起 tooltip |
| **后端 API & DB** | `src/settings/service/home.rs`、`src/settings/service/home/tests.rs`、`src/settings/service/{handlers,page,mcp,skills,sandbox,subagents}.rs`、`src/settings/service.rs`、`src/db/usage/{queries,tests}.rs` | `/api/home` 只读脱敏聚合、`spawn_blocking` 调度、本地零点时间戳查询与测试 |
| **服务测试拆分** | `src/settings/service/tests.rs`、`src/settings/service/tests/{page,api,subagents}.rs`、`tests/web_assets.rs` | 按场景拆分服务测试（单文件 < 1000 行）与前端静态契约校验 |
| **TUI Todo 切换器** | `src/ui/right_panel/todo.rs`、`src/ui/right_panel/todo/schedule.rs`、`src/ui/right_panel/todo/tests/schedule.rs`、`src/ui/text/{todo,tooltip}.rs`、`src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/app/state/todo/schedule.rs`、`src/app/update/todo.rs`、`src/app/update/todo/key.rs`、`src/app/update/todo/tests/schedule.rs`、`src/event/mouse/press.rs` | 切日/翻周几何、渲染、Tooltip、键鼠事件分发与回归测试 |
| **文档** | `docs/feature/web-home-dashboard/{design,task,review}.md`、`docs/standards/html-assets.md` | 设计说明、任务跟踪、审查与修复记录、静态资源规范同步 |
