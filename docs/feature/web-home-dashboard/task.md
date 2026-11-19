# Web 控制台首页仪表盘与使用热力图重构 — 执行任务清单

> 状态：**已完成（工作区 `.worktrees/web-home-dashboard`，分支 `feature/web-home-dashboard`，待用户确认合并）**
> 设计依据：[design.md](design.md)
> 阶段划分：P0（开工核对）→ P1（后端只读聚合接口 `/api/home` 与快照抽取）→ P2（前端 `web.html`、`home.css`、`home_charts.js`、`home.js` 与跨视图接线）→ P3（双主题适配、规范文档与测试回归）→ P4（精确校验与交付）。

---

## P0. 开工门槛与基线核对

- [x] 等待用户审核确认 [design.md](design.md) 与本 `task.md`，获批后再动手改代码。
- [x] 开工前复核 `AGENTS.md`、`docs/standards/html-assets.md` 与 `docs/standards/code-writing-standards.md` 红线：
  - 生产 Rust 代码禁止 `unwrap()` / `expect()`；
  - 所有单文件控制在 `< 1000` 行（新增文件目标 `250~450` 行）；
  - 前端零外部链接、零内联 `<style>` / `<script>`、禁止 `.innerHTML`、全英文 UI 文案；
  - 严禁修改数据库 Schema 或向 `/api/home` 泄漏任何密钥。

---

## P1. 后端只读聚合接口 `GET /api/home`（`src/db/`、`src/settings/service/`）

- [x] **新增本地日零点毫秒查询辅助（`src/db/usage/queries.rs`）**：
  - 在 `impl Database` 新增 `pub fn local_day_start_ms(&self, date: &str) -> Result<Option<i64>>`，使用 SQLite `SELECT CAST(strftime('%s', ?1 || ' 00:00:00', 'utc') AS INTEGER) * 1000` 计算与 `localtime` 分桶完全一致的本地零点 epoch 毫秒。
- [x] **在 4 个子服务中抽出最小 `pub(super)` 只读快照函数（避免复制逻辑与密钥泄漏）**：
  - `src/settings/service/mcp.rs`：新增 `McpServerBrief`、`McpOverview` 及 `pub(super) fn overview(state: &ServiceState) -> Result<McpOverview, String>`，复用用户/已信任项目配置读取与 `aggregate_status`，仅输出脱敏状态与计数（绝不读取/返回 `bearer_token` / `client_secret`）。
  - `src/settings/service/skills.rs`：抽出 `pub(super) fn catalog(state: &ServiceState) -> Result<(Vec<SkillEntry>, Vec<(PathBuf, String)>), String>`，让 `list_skills` 复用之。
  - `src/settings/service/subagents.rs`：抽出 `pub(super) fn load_section(state: &ServiceState) -> Result<SubagentsSection, String>`，让 `load_current` 复用之。
  - `src/settings/service/sandbox.rs`：抽出 `pub(super) struct SandboxSnapshot` 与 `pub(super) fn snapshot(state: &ServiceState) -> Result<SandboxSnapshot, String>`，让 `get_sandbox` 复用之。
- [x] **实现 `src/settings/service/home.rs`（目标 ~280 行）**：
  - 实现 `pub(super) fn route(request: &Request, state: &ServiceState) -> Response`：仅允许 `GET /api/home`（非 GET 回 405，其余路径回 404）；校验 `usageRange` 参数（`7d` 默认 / `30d`，非法回 422）。
  - 单次打开 SQLite（`Database::open(&state.db_path())`），按 `usage.rs` 同口径执行 `sync_usage_provider_names` 与 `backfill_usage_costs`。
  - 实现 `build_heatmap`：查询近 365 天（含前推 1 天安全边界并用 `start_date..=today` 精确裁剪）的每日 `UsageDailyPoint`，计算 `activeDays`、`currentStreak`（允许今天尚无调用时从昨天延续）、`longestStreak`、`totalTokens`、`totalRequests`、`totalCostUsd`。
  - 实现 `build_usage`：基于 `local_day_start_ms` 查询近 `7d` 或 `30d` 的 `UsageSummary`、`UsageDailyPoint` 序列与 Top 5 `UsageModelStats`。
  - 实现 `build_todo`：汇总 `query_todo_home(&today, 5)`、近 7 天 `query_todo_summary` 与 `query_todo_priority_counts`。
  - 实现 `build_settings`：汇总 `defaultModel`、`providers`（total/enabled/connectedPresets/totalPresets/totalModels）、`mcp`、`skills`、`subagents`、`sandbox`、`commands` 计数，全程不序列化任何密钥字段；任一子项加载异常时记录进 `errors` 并降级默认值，不阻断其它板块。
- [x] **接入模块与静态资源注册（`src/settings/service.rs`、`handlers.rs`、`page.rs`）**：
  - `src/settings/service.rs` 新增 `mod home;`。
  - `src/settings/service/handlers.rs` 在 `route` 分派表中新增 `(_, path) if path.starts_with("/api/home") => super::home::route(request, state),`。
  - `src/settings/service/page.rs` 在 `asset(path)` 表中登记 `"/home.css"`（`text/css; charset=utf-8`）与 `"/home_charts.js"`（`text/javascript; charset=utf-8`）。

---

## P2. 前端首页布局、图表与跨视图下钻（`assets/`）

- [x] **重构 `assets/web.html` 的 `#view-home` 与资源引用**：
  - 在 `<head>` 引入 `<link rel="stylesheet" href="/home.css" media="not all" id="css-home">`（位于 `/web.css` 之后、`/theme.css` 之前）。
  - 在脚本区按依赖顺序引入 `<script src="/home_charts.js"></script>`（位于 `/todo.js` 之后、`/home.js` 之前）。
  - 移除 `.home-hero` 与 `.home-links` 跳转卡片、`Open todo/settings/usage →` 入口；按 [design.md](design.md) §3.2.2 替换为紧凑页头 `.home-topbar` + 三层仪表盘（Row 1 热力图、Row 2 Usage/Todo 双列、Row 3 Settings/Environment 全宽）。
- [x] **新建 `assets/home.css`（目标 ~360 行）与精简 `assets/web.css`**：
  - 将 Home 专属样式迁移并重构到 `assets/home.css`，定义：
    - 翠绿 5 级热力图令牌 `--home-heat-0..4` 与 `--home-heat-border`；
    - 紧凑页头、三层自适应网格（`max-width: 1480px`）与 `1120px / 720px / 520px` 响应式断点；
    - KPI 卡片、缓存命中率进度条、Top 5 Models 横向条、Todo 状态环图/优先级条/Focus Queue、MCP 健康分段条与状态胶囊、Active Coverage 占比条；
    - 视图级隔离自包含的 `.chart-svg`、`.chart-empty`、`.chart-tooltip` / `.tooltip-*`（含 `--z-tooltip`）、`.range-group` / `.range-btn`、`.legend-swatch` / `.swatch-*`、局部骨架占位尺寸。
  - 清理 `assets/web.css` 中不再使用的旧 `.home-*` 规则，保持 `web.css` 只负责全局外壳与共享原语。
- [x] **新建 `assets/home_charts.js`（目标 ~420 行，严禁重名全局符号与 `.innerHTML`）**：
  - `homeRenderHeatmap(host, heatmap, metric, onSelectDay)`：构建 7×53 周历 SVG（Mon–Sun、月份刻度、Mon/Wed/Fri 轴标签）、分位数 5 级分档算法（含 `< 4` 活跃天均匀降级）、悬停调用 `#chart-tooltip` 显示日期/Tokens/Requests/Cost、活跃日支持点击与 `Enter`/`Space` 键盘下钻。
  - `homeRenderUsageTrend(host, daily, startDate, endDate)`：基于 `fillUsageSeries` 补齐 7d/30d 日桶并复用 `renderTrendChart` 渲染趋势图。
  - `homeRenderTopModels(host, models, noteEl)`：渲染 Top 5 模型横向占比条（优先按成本、无定价自动按 Token 排序与标注）。
  - `homeRenderTodoDonut(host, legendHost, summary)`：渲染 Open / In Progress / Done SVG 环图（圆心完成率 + 扇区悬停 tooltip + 图例），复用 `TODO_CHART_COLORS`。
  - `homeRenderTodoPriority(host, priority)`：渲染 P0–P3 横向占比条，复用 `TODO_CHART_COLORS`。
  - `homeRenderSettingsHealth(mcpHost, mcpMetaEl, ratioHost, settings)`：渲染 MCP 分段健康条（悬停 tooltip）+ 状态胶囊列表（异常优先排序）+ Active Coverage 3 条启用占比条。
- [x] **重构 `assets/home.js`（目标 ~320 行）**：
  - 维护 `homeState`（`usageRange: '7d'`、`heatmapMetric: 'tokens'`、`loading`、`loaded`、`requestSeq`、`data`、`initialRendered`）。
  - 实现 `initHomeView()`：绑定 `Refresh`、`Tokens / Requests` 热力图指标切换（纯前端重绘，不发冗余请求）、`7d / 30d` Usage 区间切换（重新请求 `/api/home?usageRange=...`）、绘制首屏局部骨架并触发首次 `loadHomeDashboard()`。
  - 实现 `loadHomeDashboard()`：请求 `apiGet('/api/home', { usageRange })`，处理 `requestSeq` 竞态、首屏 `.data-enter` 淡入、状态指示器 `Updated HH:MM:SS` + `.status-spinner`、各板块局部错误降级与顶部 `#home-error` 兜底。
  - 保留 `homeOpenTodo(item)` 跳 `#/todo` + `todoFocusFromHome(item.text)`；新增 `homeOpenUsageDate(dateKey)` 收起 tooltip → 跳 `#/usage` + `usageFocusDateFromHome(dateKey)`。
- [x] **接入跨视图调度与 Usage 单日下钻（`assets/web.js`、`assets/usage.js`）**：
  - `assets/web.js`：`VIEW_CSS` 新增 `home: 'css-home'`；`showView` 入口统一调用 `hideChartTooltip()` 与 `todoChartHideTooltip()`；进入 `home` 时首次走 `initOnce('home', 'Loading overview…', window.initHomeView)`，已初始化后回访调用 `window.loadHomeDashboard()`。
  - `assets/usage.js`：抽取 `syncUsageRangeControls()`；改造 `initUsageDashboard()` 仅在未预置时写入默认 `customStart/customEnd` 并按当前 `usageState.rangePreset` 同步控件；新增 `usageFocusDateFromHome(dateKey)` 聚焦该日 `custom` 单日视图并清空可能隐藏数据的筛选器。

---

## P3. 双主题适配、文档同步与自动化测试

- [x] **更新 `assets/theme.css` 的 Glass 主题覆盖**：
  - 仅在 `html[data-theme="glass"]` 前缀下新增新版 Home 面板（`.home-panel`）、KPI 卡（`.home-kpi`）、翠绿热力图令牌（`--home-heat-0..4`）、MCP 状态胶囊与健康条的液态玻璃样式与 `prefers-reduced-motion` 兜底。
  - 移除已废弃的 `.home-links` 玻璃样式规则，确保 Default 主题完全不受 `theme.css` 影响。
- [x] **同步规范文档（`docs/standards/html-assets.md`）**：
  - 在资产清单与独立路由列表中登记 `home.css` 与 `home_charts.js`，更新 `home.js` 职责描述。
- [x] **补充后端与前端回归测试**：
  - 新建 `src/settings/service/home/tests.rs`：
    - 校验 token 鉴权（无 token 403）、方法限制（POST 405）、非法 `usageRange`（422）；
    - 校验 365 天热力图计数、activeDays、currentStreak（含今日未用从昨日延续与昨日断档归零）、longestStreak；
    - 校验 `usageRange=7d` 与 `30d` 摘要、趋势与 Top 5 Models 截断；
    - 校验 Todo 摘要、近 7 天优先级分布与最多 5 条开放清单；
    - 校验 Settings 汇总（Default Model / Providers / MCP / Skills / Subagents / Sandbox / Commands）与 **密钥脱敏红线断言**（写入哨兵 `apiKey` / `bearer_token` / `client_secret` / `exa_api_key`，断言响应体完全不含这些字符串）；
    - 校验空白数据库与损坏 `sandbox.json` 场景下的局部降级行为。
  - 更新 `tests/web_assets.rs`：`SCRIPTS` 列表按顺序补入 `"home_charts.js"`，确保 `node --check` 单文件与拼接全局作用域语法检查、静态 `getElementById` 存在性检查与禁止 `element()` 检查全部覆盖新脚本。
  - 更新 `src/settings/service/tests.rs`：更新 Home 页面 DOM 断言、`/home.css` 与 `/home_charts.js` 独立资源断言、无 `.innerHTML` 断言、无外部链接断言与新版 `web.css` / `theme.css` 断言。

---

## P4. 精确校验与交付确认

- [x] 执行受影响范围的精确校验（优先使用 `rtk`）：
  - `rtk cargo test --test web_assets`
  - `rtk cargo test settings::service::`
  - `rtk cargo test db::usage::`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo fmt --check`
- [x] 检查变更文件行数（确保所有涉及生产文件 `< 1000` 行）与英文 UI 文案完整性（无中文泄漏到界面）。
- [x] 向用户汇报改动摘要与验证结果，提示用户运行 `cargo run` 在浏览器中确认 Default / Glass 双主题的视觉与交互效果。
