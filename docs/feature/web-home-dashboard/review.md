# Review Report: `web-home-dashboard`（含 TUI Todo 日/周切换器）

- **审查对象**：工作区 `.worktrees/web-home-dashboard`（分支 `feature/web-home-dashboard`，相对 `merge-base(dev, HEAD)` 共 33 个变更文件）
- **审查范围**：
  1. 后端聚合接口 `GET /api/home`、DB 日期边界查询与 `settings/service` 汇总辅助模块
  2. Web 前端 Home Editorial 仪表盘、Default/Glass 双主题拆分与跨 Tab 下钻
  3. TUI 右侧面板 Todo 日/周切换器（`‹`/`›` 切日 + `< DD-DD >` 翻周）
  4. 特性文档（`design.md` / `task.md`）与项目规范符合度
- **严重度定义**：
  - `P0`：崩溃、安全/密钥泄漏、XSS、数据破坏或违反不可妥协安全/恢复约束
  - `P1`：功能缺陷、错误吞并/状态失真、接口契约错位或严重文档失实
  - `P2`：跨浏览器兼容问题、UI/交互细节缺陷、并发阻塞或工程规范超限
  - `P3`：边缘健壮性、代码整洁与轻度视觉微调

---

## 审查结论总览

- **P0**：0 项（无 `.innerHTML` / XSS、无外部资源链接、无生产代码 `unwrap()`/`expect()`、`/api/home` 脱敏有效、渲染路径无状态修改或 IO、终端退出/panic 恢复路径未改动）
- **P1**：8 项（已全部修复并验证）
- **P2**：6 项（已全部修复并验证）
- **P3**：2 项（已全部修复并验证）

### 修复验证结果

- `node --check assets/web.js assets/usage.js assets/todo.js assets/home_charts.js assets/home.js`：通过
- `rtk cargo fmt --check`：通过
- `rtk cargo clippy --all-targets -- -D warnings`：0 errors
- `rtk cargo test --test web_assets`：3 passed
- `rtk cargo test --lib settings::service::`：83 passed
- `rtk cargo test --lib db::usage::`：5 passed
- `rtk cargo test --lib ui::right_panel::todo::`：41 passed
- `rtk cargo test --lib app::update::todo::`：55 passed
- `rtk cargo test --lib app::state::todo::`：20 passed
- `rtk cargo test --lib ui::tooltip`：16 passed
- `rtk cargo test --lib ui::text::`：48 passed

---

## P0（阻断级）

无发现。

---

## P1（高优先级：功能 / 正确性 / 契约 / 文档失实）

### P1-1：`ai.json` 损坏时静默丢弃 `connect.json` 与环境变量预设，且单次请求重复读盘

- **关键点**：`src/settings/service/home.rs:311-312, 538-578`
- **错误原因**：
  1. `home::route` 调用 `load_runtime_ai_or_empty(&ai_path).unwrap_or_else(|_| AiSettings::empty())`。当 `ai.json` 解析或校验失败时，`load_runtime_ai_or_empty` 直接返回 `Err`，导致整份运行时配置被回退为空，原本健康的 `connect.json` 快捷连接和环境变量预设被一并丢弃。
  2. `build_settings` 随后又独立调用 `load_connect` 计算 `connectedPresets`，造成响应里 `connectedPresets > 0` 但 `providers.total == 0`、`providers.enabled == 0`、`providers.totalModels == 0` 的自相矛盾，同时 usage 成本回填也丢失预设单价。
  3. 单次 `GET /api/home` 重复读取 `ai.json` 2 次、`connect.json` 4 次。
- **修复方案**：单次加载 `raw_ai` 与 `connect`（记录各自解析错误到 `settings.errors`），然后用 `merge_runtime_ai_settings(&raw_ai, &connect)` 合并运行时配置，消除重复 IO 与状态分裂。

### P1-2：只读 `GET /api/home` 经 `skills::catalog` 触发磁盘写副作用、吞错并重复计入被遮蔽条目

- **关键点**：`src/settings/service/skills.rs:77-128`、`src/settings/service/home.rs:603-615`
- **错误原因**：
  1. `skills::catalog` 在只读 `GET /api/home` 内调用 `crate::skills::install_system_skills(&user_root)`，向只读 GET 接口引入磁盘写入副作用。
  2. `disabled_set` 与 `enabled_set` 连续两次读取并解析 `config/skills.json`，并用 `.ok().flatten()` 静默吞掉 JSON 语法错误。
  3. `skills::discover` 会保留同名低优先级的 `shadowed_by: Some(...)` 条目，且 `home.rs` 直接对 `snapshot.entries` 计数，把实际未生效的被遮蔽 skill 重复计入 `total` / `enabled`。
  4. `skills.rs:85-86` 无条件读取真实宿主机 `$HOME/.agents/skills`，在测试注入 `state.user_root()` 时会被宿主机环境污染。
- **修复方案**：拆出只读扫描路径 `skills::catalog_readonly(state)`（不触发 `install_system_skills`）；单次读取 `skills.json` 并透传解析错误；测试注入 `user_root` 时隔离 `user_agents` 根；`home.rs` 仅统计 `entry.shadowed_by.is_none()` 的生效条目并按名称去重。

### P1-3：`mcp::overview` 静默吞掉损坏的项目级 MCP 配置；`sandbox` 二次扫规则且警告未入 `settings.errors`

- **关键点**：`src/settings/service/mcp.rs:153-155`、`src/settings/service/sandbox.rs:89-95, 122-131`、`src/settings/service/home.rs:595-664`
- **错误原因**：
  1. `mcp::overview` 对用户级 `mcp.json` 返回 `Err`，但对已信任项目配置写成 `let Ok(Some(file)) = load_mcp(&path) else { continue; };`，损坏的项目级 `mcp.json` 被静默跳过，既不计入列表也不上报健康警告。
  2. `sandbox::get_sandbox` 调用 `snapshot(state)` 扫描解析整个 `rules/` 后丢弃 `snap.rules`，紧接着 `body()` 再次扫描解析整个 `rules/` 目录。
  3. `sandbox.json` 损坏时 `sandbox::snapshot` 返回 `Ok(SandboxSnapshot { warning: Some(..), .. })`，`home.rs` 未将其归入 `settings.errors`，导致报错归口与其他配置不一致。
- **修复方案**：`mcp::overview` 收集项目级 `load_mcp` 错误并经 `McpOverview.errors`（或在 `home.rs` 汇总进 `settings.errors`）暴露；`sandbox::body` 复用已扫描的 `&RulesStatus` 消除二次扫描；`home.rs` 将 `sandbox.warning` 同步写入 `settings.errors`。

### P1-4：Todo 焦点上限三方契约错位且未测到截断；`build_usage` 降级边界与 `enabled_providers` 去重缺陷

- **关键点**：`src/settings/service/home.rs:28, 452-456, 564-568`、`assets/home.js:16`、`src/settings/service/home/tests.rs:326, 387-391`
- **错误原因**：
  1. 后端 `HOME_TODO_ITEM_LIMIT = 8` 与前端 `HOME_TODO_LIMIT = 6` 不一致；且 `home/tests.rs:326-391` 仅写入 5 条未完成待办 + 1 条已完成待办，断言 `len == 5` 并未真正测到截断边界。
  2. `build_usage` 在 `local_day_start_ms` 不可用时回退 `days * ONE_DAY_MS`（多回退 1 天覆盖到 `today - 7`），与 `start_date = shift_date(today, -(days - 1))` 口径不齐。
  3. `home.rs:564-568` 统计 `enabled_providers` 未去重，`AiSettings` 允许重复条目时可能算出 `enabled > total`。
- **修复方案**：前后端统一上限为 `6`（并在测试中插入 8 条未完成待办验证真实截断）；`build_usage` 降级起点改为 `i64::from(days - 1) * ONE_DAY_MS`；`enabled_providers` 使用 `HashSet<&str>` 去重。

### P1-5：首屏 `/api/home` 请求失败后骨架屏与 `"Loading…"` 永久卡死

- **关键点**：`assets/home.js:312-333`、`assets/web.html:66, 115`
- **错误原因**：`initHomeView()` 先注入骨架节点；当首次 `loadHomeDashboard()` 失败（`homeState.data === null`）时，`catch` 分支仅显示 `#home-error` 并更新 `#home-last-updated`，未清理 `#home-heatmap-wrap` / `#home-todo-list` 中的 `.skeleton` 动画，且 `#home-hero-health-text` 停留在 `"Loading…"`、`#home-todo-pct` 停留在初始 `"0%"`。
- **修复方案**：将 `web.html` 初始 `#home-todo-pct` 改为 `--`；在 `loadHomeDashboard()` 首次失败（`!homeState.data`）时回退渲染明确的错误占位与 Hero `Unavailable` 错误状态，彻底清除骨架节点。

### P1-6：Home 分段切换破坏 Glass 弹簧动画；热力图重绘与 `Escape` 残留悬浮 Tooltip

- **关键点**：`assets/home.js:335-342`、`assets/home_charts.js:74-80`、`assets/web.js:223-230`
- **错误原因**：
  1. `homeToggleSegment` 在切换 `.active` 后手动调用 `syncSegmentPills(true)`（`immediate = true`），会给 `.seg-pill` 挂上 `.no-transition` 24ms，抢断了 `web.js` `MutationObserver` 的弹簧平滑过渡，导致 Home 的 `7d/30d` 与 `Tokens/Requests` 失去 Glass 动效。
  2. `homeRenderHeatmap` 在 `host.replaceChildren()` 前未调用 `hideChartTooltip()`，键盘触发切换或刷新时悬停中的 `<rect>` 被移除导致 `#chart-tooltip` 滞留屏幕；全局也未监听 `Escape` 关闭图表 tooltip。
- **修复方案**：删除 `homeToggleSegment` 中多余的 `syncSegmentPills(true)`；在 `homeRenderHeatmap` 开头调用 `hideChartTooltip()`；在 `web.js` 注册全局 `keydown`（`Escape`）关闭图表 tooltip。

### P1-7：`Todo Completion` KPI 卡片未标注 `(7d)` 口径，与全历史 `overdue` / `Focus Todos` 混用语义

- **关键点**：`assets/web.html:114`、`assets/home.js:195-207`
- **错误原因**：后端 `todo.summary.done / total` 统计近 7 天窗口（`TODO_OVERVIEW_DAYS = 7`），而 `overdue` 与 `Focus Todos` 为截至今日的全部历史未完成。前端标题仅写 `Todo Completion`，当用户仅有 7 天前的逾期任务时会出现 `0 / 0 (0%)` 与下方 `N overdue` 并存的认知冲突。
- **修复方案**：将标题明确为 `Todo Completion (7d)`（并由 `home.js` 根据 `todo.rangeDays` 动态同步），与 `Tokens (7d)`、`365d Activity` 口径一致。

### P1-8：`design.md` 与 `task.md` 严重滞后于现行实现，且遗漏 TUI Todo 日/周切换器

- **关键点**：`docs/feature/web-home-dashboard/design.md`、`docs/feature/web-home-dashboard/task.md`
- **错误原因**：代码经多次迭代已定型为 Editorial 开发者控制台布局与 Default/Glass 严格分离，同时分支合入了 commit `23297f33`（TUI 右侧面板 Todo 日/周切换器）；但 `design.md` 仅替换了 `D2`，其余章节与 `task.md` 全部仍为已废弃的 20 栏 Bento 规格，出现 `D2`/`D3` 互斥、文件行数/测试断言/线框图失实以及 TUI 改动缺失。
- **修复方案**：全面重写 `design.md` 与 `task.md`，对齐 Editorial 实现、最新 `/api/home` 契约、TUI Todo 日/周切换器与本次 Review 修复项。

---

## P2（中优先级：跨浏览器 / UI 细节 / 并发 / 规范）

### P2-1：热力图 `<rect>` 硬编码 `rx=4, ry=4` 依赖 CSS 覆写，WebKit/Safari Default 主题失效

- **关键点**：`assets/home_charts.js:160-161`、`assets/home.css:334-336`、`assets/web.js:246-254`
- **错误原因**：SVG `<rect>` 直接写死 `rx: 4, ry: 4` 属性并寄望 `home.css` 用 CSS 覆盖为 `0`。部分 WebKit/Safari 渲染上下文中 CSS `rx`/`ry` 不覆盖 SVG 几何属性，导致 Default 主题格子呈圆角而图例为直角。
- **修复方案**：`home_charts.js` 按当前主题（`document.documentElement.dataset.theme === 'glass'`）直接输出 `rx: 4/0, ry: 4/0`，并在 `web.js` 的 `applyWebTheme` 中于 Home 有数据时即时重绘热力图。

### P2-2：Tooltip `z-index` 压过 Toast；`.home-sys-val` 省略号失效；组件存在硬编码色值

- **关键点**：`assets/home.css:4, 505-514, 524`、`assets/home_charts.js:124, 142, 175-177`
- **错误原因**：
  1. `home.css:4` 定义 `--z-tooltip: 1200`，高于 `web.css` 的 `--z-toast: 1000`，tooltip 会遮挡错误提示。
  2. `.home-sys-val` 使用 `display: flex` 叠加 `text-overflow: ellipsis`，CSS 规范中 flex 容器不触发省略号，长模型名会被生硬截断。
  3. `home.css:524` 硬编码 `#38bdf8`、`home_charts.js` 硬编码 `#78787f` / `#39d353` / `#38bdf8` / `#fb7185`，违反 `docs/standards/html-assets.md`“具体色值只允许出现在令牌定义处”。
- **修复方案**：将 `--z-tooltip` 改为 `200`；`.home-sys-val` 改为 `display: block`，仅对 `#home-settings-mcp` 用 `display: flex` 并给 `#home-settings-mcp-text` 补齐 `min-width: 0; overflow: hidden; text-overflow: ellipsis`；将色值收口到 `:root` 令牌与 `.home-heat-axis` CSS 类 / `CHART_COLORS`。

### P2-3：`MCP Servers` 漏展示 `starting` 计数；Usage/Todo 下钻 Tab 与搜索防抖不同步

- **关键点**：`assets/home.js:272-295`、`assets/usage.js:697-717`、`assets/todo.js:569-595`
- **错误原因**：
  1. `mcp.starting > 0` 会让状态灯与 Hero 徽标进入 `Degraded`/`Warning`，但 `mcpText` 未拼接 `N starting`，卡片仍只显示 `0 ready`。
  2. `usageFocusDateFromHome` 未即时同步 `.usage-tabs .provider-tab` 与分页状态；`todoFocusFromHome` 未清除在途 `todoSearchTimer`，250ms 内下钻会重复请求。
- **修复方案**：在 `home.js` 为 `mcp.starting > 0` 补充 `starting` 文案；在 `todoFocusFromHome` 清理 `todoSearchTimer` 并仅在已有缓存时重绘表头/内容，统一 `usageFocusDateFromHome` 的 tab 同步逻辑与 `homeOpenUsageDate` / `homeOpenTodo` 的导航顺序。

### P2-4：TUI Todo 分割线 `<` / `>` 继承 `DIM`、窄屏过早隐藏日期、缺少 Tooltip 与拖拽态清理

- **关键点**：`src/ui/right_panel/todo.rs:608-613`、`src/ui/right_panel/todo/schedule.rs:246-288`、`src/ui/tooltip.rs:133-142`、`src/event/mouse/press.rs:51-72`、`src/app/update/todo.rs:218-243`
- **错误原因**：
  1. `render_divider_labels` 先用带 `DIM` 的 `style::border_title()` 绘制 `"< DD-DD >"`，再通过 `write_cell` patch `style::accent()`；因 `write_cell` 未先 `cell.reset()`，导致 `<` / `>` 残留 `DIM` 而偏暗。
  2. `schedule.rs:246` 硬写 `if inner.width < 14 { return; }`，导致 10–13 列宽时明明放得下 `yyyy/mm/dd`（10 列）却整行不画。
  3. 1 列宽的 `<`/`>` 与 `‹`/`›` 缺少 hover tooltip，用户难以分辨翻周与切日。
  4. `handle_mouse_down_left` 与 `select_todo_date` / `shift_todo_day` 遗漏重置 `state.todo_input_drag = false`。
- **修复方案**：`write_cell` 先 `cell.reset()`；去掉 `inner.width < 14` 提前返回；在 `TooltipTarget` / `ui::tooltip::targets` / `ui::text::todo` 注册 `<`/`>` 与 `‹`/`›` 的 tooltip；同步重置 `todo_input_drag` 并补齐回归测试。

### P2-5：`home::route` 在 Tokio worker 阻塞执行、存在未消费 DB 查询与硬编码角色数

- **关键点**：`src/settings/service/handlers.rs:272`、`src/settings/service/home.rs:467-475, 494-533, 630`
- **错误原因**：
  1. `home::route` 直接在异步 worker 上同步打开 SQLite、回填成本与遍历技能/规则目录。
  2. `build_usage` 重复调用 `db.usage_series` 生成前端未消费的 `usage.daily`；`build_todo` 额外调用 `db.query_todo_priority_counts` 生成前端未消费的 `todo.priority`。
  3. `home.rs:630` 硬编码 `let builtin_count = 3usize;`，未引用 `BaseRole::ALL.len()`。
- **修复方案**：`handlers::route` 接收 `&Arc<ServiceState>`，将 `home::route` 的同步聚合放入 `tokio::task::spawn_blocking`；裁剪前端未消费的 `usage.daily` 与 `todo.priority` 两次冗余 SQL 查询；改用 `BaseRole::ALL.len()`。

### P2-6：`src/settings/service/tests.rs` 突破 1500 行规范上限，且多处测试存在覆盖缺口

- **关键点**：`src/settings/service/tests.rs`（1976 行）、`src/settings/service/home/tests.rs`、`src/db/usage/tests.rs:456-498`
- **错误原因**：
  1. `tests.rs` 达到 1976 行，超出 `docs/standards/code-writing-standards.md` 单测试文件 1500 行上限。
  2. `home/tests.rs` 未覆盖 `connect.json` OAuth/apiKey 脱敏、坏配置独立容错（`ai.json` 损坏保留 `connect.json`、损坏项目 `mcp.json`、损坏 `skills.json`）及真实 Todo 上限截断。
  3. `db/usage/tests.rs` 的 `local_day_start_ms` 测试未断言 `start_ms - 1` 落入前一天。
- **修复方案**：将 `src/settings/service/tests.rs` 按场景拆分为 `tests.rs`（入口与夹具）+ `tests/{page,api,subagents}.rs`（每文件 < 1000 行）；补齐上述单元与边界测试。

---

## P3（低优先级：健壮性与细节打磨）

### P3-1：`compute_streaks` 循环硬编码天数；数据库打开错误暴露底层路径

- **关键点**：`src/settings/service/home.rs:325, 419-447`
- **错误原因**：`compute_streaks` 的 `longest` 循环写死 `0..HEATMAP_DAYS` 而忽略入参 `end_date`；`Database::open` 失败直接把含本地路径的 `DbError` 文本返回给前端。
- **修复方案**：改为按 `start_date` 递增至 `end_date` 终止；`Database::open` 失败用 `tracing::warn!` 记录详细错误，对外返回简洁 `database unavailable (<code/reason>)`。

### P3-2：前端次要边界与 Glass KPI 对齐微调

- **关键点**：`assets/home.js:136-142`、`assets/home_charts.js:12-18, 73, 82`、`assets/theme.css:243`
- **错误原因**：
  1. `usage.error` 分支重置 `#home-usage-model` 文本为 `'--'` 时未清空残留 `title`。
  2. `homeParseDateKey` 未校验日期合法性与进位，fallback `endDate` 未归零到当日 00:00，且 73 行注释仍写旧尺寸 `cell=10, gap=3`。
  3. Glass 主题下 `Spend` 卡片内 `.range-group` 高 28px，而 `.home-kpi-top` 仅 `min-height: 20px`，导致 4 张 KPI 主数字基线轻微错位。
- **修复方案**：清空错误态 `title`；严格校验 `YYYY-MM-DD` 并按 UTC 整日算跨度、更新注释；在 `theme.css` 设置 `html[data-theme="glass"] .home-kpi-top { min-height: 28px; }`。
