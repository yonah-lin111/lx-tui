# Web 控制台首页仪表盘与使用热力图重构 — 设计文档

> 状态：**已在工作区 `.worktrees/web-home-dashboard`（分支 `feature/web-home-dashboard`）完成实现与校验，等待用户确认合并**
> 关联目标：`assets/web.html`、`assets/home.css`、`assets/home.js`、`assets/home_charts.js`、`assets/web.css`、`assets/web.js`、`assets/theme.css`、`assets/usage.js`、`src/settings/service/home.rs` 等
> 执行任务清单见 [task.md](task.md)。

---

## 0. 现状核实（已通过 codegraph / codebase-memory-mcp 与源码逐项核验）

| 核验事实 | 现有代码位置 | 对本设计的影响 |
|---|---|---|
| 当前首页 `#view-home` 包含约 200px 居中 `.home-hero`、左侧 1 张只读 Todo 摘要卡（3 计数 + 最多 5 条清单 + `Open todo →`），以及右侧 `.home-links` 中的 2 张跳转卡片（Settings / Usage） | `assets/web.html:51-98`、`assets/web.css:165-233` | 顶栏导航 `.web-tabs` 已提供 Home / Settings / Usage / Todo 入口，移除跳转卡片与大 Hero 后可将首屏空间释放给热力图与三大板块 |
| 当前 `VIEW_CSS` 仅托管 `settings / usage / todo` 三张表，`home` 视图展示时这三张表均处于 `media="not all"` 挂起状态 | `assets/web.html:8-10`、`assets/web.js:332, 604-608` | Home 上若直接依赖 `usage.css`/`todo.css` 的 `.chart-svg`、`.chart-tooltip`、`.range-group`、`.chart-empty` 会失去几何与定位样式；必须新增独立 `assets/home.css` 纳入 `VIEW_CSS.home = 'css-home'`，实现严格视图级样式隔离 |
| `showView('home')` 目前直接调 `window.loadHomeSummary()`，未走 `initOnce`，且 `showView` 只在 `view !== 'usage'` 时隐藏 `#chart-tooltip` | `assets/web.js:611-620` | 1. 需在 `showView` 入口统一调用 `hideChartTooltip()` 与 `todoChartHideTooltip()`，避免 Home 热力图/图表 tooltip 切到 Usage 时残留；<br>2. Home 新增 `initHomeView()` 负责一次性绑定控件事件与绘制首屏骨架，后续每次回到 Home 调用 `loadHomeDashboard()` 静默刷新（保留旧数据 + 旋转 `.status-spinner`） |
| `assets/usage.js` 的 `initUsageDashboard()` 无条件用 `today - 6d .. today` 覆盖 `usageState.customStart / customEnd`，且 `resolveTimeRange('custom', day, day)` 在起止同日时自动采用 `granularity: 'hour'` | `assets/usage.js:51-89, 680-703` | Home 热力图点击某一天跳转到 Usage 单日视图时，必须新增 `usageFocusDateFromHome(dateKey)`，并修补 `initUsageDashboard()` 不覆盖已预置的自定义日期与范围态；单日自动按小时桶展示恰好适合日内复盘 |
| `assets/usage_charts.js` 与 `assets/todo_charts.js` 在 `web.html` 中早于 `home.js` 加载，共享同一全局作用域，且所有 SVG 调色板均为 JS 内联颜色 | `assets/web.html:1003-1016`、`tests/web_assets.rs:14-29` | 1. `home_charts.js` / `home.js` 可直接复用 `domEl`、`apiGet`、`svgEl`、`formatCompact`、`formatNumber`、`formatUsd`、`formatUsdShort`、`formatPercent`、`calcCacheHitRate`、`fillUsageSeries`、`renderTrendChart`、`showChartTooltip`、`hideChartTooltip`、`TODO_CHART_COLORS`；<br>2. 严禁重名声明全局标识符，全部新建函数/常量使用 `home*` / `HOME_*` 前缀 |
| 后端本地 HTTP 服务为 `Connection: close` 短连接；现有 `GET /api/models/settings` 返回明文 `apiKey`，且无 `/api/home` 聚合端点 | `src/settings/service.rs:453`、`src/settings/service/handlers.rs:244-275`、`src/settings/service/models/mod.rs:166` | 若前端并发拉取 8~9 个现有接口既慢又会向首页暴露明文密钥；在 `src/settings/service/home.rs` 新增只读脱敏聚合接口 `GET /api/home` 最安全高效 |
| SQLite `usage_log` 已有 `idx_usage_log_created_at(created_at_ms DESC, id DESC)` 索引及 `Database::usage_series` / `usage_summary` / `usage_model_stats`；`todo` 已有 `query_todo_home` / `query_todo_summary` / `query_todo_priority_counts` | `src/db/usage/queries.rs:15-175`、`src/db/todo/query.rs:170-304`、`src/db/todo/date.rs:11-80` | 现有表结构与索引完全满足 365 天热力图、7d/30d 用量与 Todo 统计，**无需任何数据库 Schema 变更或迁移** |
| `mcp.rs` / `skills.rs` / `subagents.rs` / `sandbox.rs` 的核心加载与聚合函数目前均为模块私有 | `src/settings/service/{mcp,skills,subagents,sandbox}.rs` | 在 4 个模块内各自抽出最小 `pub(super)` 只读快照函数（15~25 行），由 `home.rs` 复用，避免重复扫描/trust/容错逻辑并严格禁止暴露任何密钥 |

---

## 1. 已确认决策汇总（Grill Me 8 轮收口）

| 编号 | 决策维度 | 确认结论 |
|---|---|---|
| **D1** | 热力图统计口径 | 基于 `usage_log` 每日汇总数据，默认按 **每日总 Token 数（Total Tokens）** 决定格子深浅，右上角提供 `Tokens / Requests` 轻量切换；悬停任意格子显示当天日期、Requests、Total Tokens、Cost（USD）。 |
| **D2** | 热力图时间跨度与形态 | **滚动近一年（52 周 / 365 天）** 经典日历热力图（7 行星期 Mon–Sun × 53 列，最右列对齐今天）；含顶部月份刻度、左侧 Mon/Wed/Fri 标签、底部 `Less □□□□□ More` 5 级图例，以及头部摘要统计（Active Days / Current Streak / 365d Total）。桌面端对齐 `max-width: 1480px` 一屏铺开，窄屏支持横向滚动。 |
| **D3** | 热力图配色与点击下钻 | 采用 **翠绿 5 级色阶**（`--heatmap-0` 至 `--heatmap-4`，分别适配 `Default` 暗黑主题与 `Glass` 液态玻璃主题）；**点击有数据的日期格子**直接切换至 `#/usage` 并将时间范围设为当天 `Custom` 单日视图（按小时分桶展示当天调用与请求日志）。 |
| **D4** | Usage 首页板块内容 | 展示 **4 项核心 KPI 卡片**（Total Tokens、Total Cost、Requests、Cache Hit Rate 含命中率条）+ **Token & Cost 趋势图**（复用 `renderTrendChart` 堆叠面积与成本折线）+ **Top 5 Models 横向占比条**；卡片右上角提供 **`7d / 30d` 分段切换**（默认 `7d`）。 |
| **D5** | Todo 首页板块内容 | 展示 **4 项核心 KPI 卡片**（Today Open、In Progress、Overdue、7d Completion Rate）+ **状态分布环图（Open / In Progress / Done，圆心显示完成率）** + **P0–P3 优先级占比条**（近 7 天窗口，与 Todo Tab 默认对齐）+ 底部保留 **最多 5 条高优今日/逾期未完成清单**；**保留点击条目跳转到 `#/todo` 并定位搜索该任务的交互**。 |
| **D6** | Settings 首页板块内容 | 纯只读环境总览：**4 张核心状态卡**（Default Model、Providers & Models、Sandbox、Capabilities）+ **MCP Servers 健康分布分段条与状态胶囊列表**（直观展示 `Ready / Starting / Needs Login / Failed / Disabled` 分布并高亮异常项）+ **Skills / Providers 启用占比条**。 |
| **D7** | 首页整体布局与移除跳转卡 | 彻底移除原 `.home-links` 跳转卡片、`Open todo/settings/usage →` 入口与 200px 居中大 Hero；顶部改为一行紧凑页头（`Overview` + 今日日期 + 状态点/更新时间/spinner + `Refresh` 按钮）；主体采用三层自适应仪表盘网格（`max-width: 1480px`）：<br>1. **Row 1（全宽）**：52 周使用热力图<br>2. **Row 2（双列 `1.35fr : 1fr`）**：左 Usage，右 Todo<br>3. **Row 3（全宽）**：Settings / Environment |
| **D8** | 后端数据接口策略 | 新增只读脱敏聚合接口 **`GET /api/home?usageRange=7d\|30d`**（`src/settings/service/home.rs`），不返回任何 API Key / Bearer Token / Client Secret；单次打开 SQLite + 各板块独立容错降级（单个配置损坏只填该板块 `error`，不阻断整页渲染）；**不修改数据库 Schema**。 |

---

## 2. 模块结构与变更文件清单

所有新增/修改文件严格遵守 `docs/standards/code-writing-standards.md`（单文件 `< 1000` 行，生产代码禁止 `unwrap()` / `expect()`）与 `docs/standards/html-assets.md`（零外部依赖、零内联样式/脚本、禁止 `.innerHTML`、全英文 UI 文案、视图级样式隔离）：

```text
src/settings/service/
  mod/service.rs              注册 `mod home;`（+1 行）
  handlers.rs                 路由表新增 `(_, path) if path.starts_with("/api/home") => super::home::route(request, state)`
  page.rs                     `page::asset` 注册 `/home.css` 与 `/home_charts.js`
  home.rs                     【新增，~280 行】`GET /api/home` 只读脱敏聚合处理器、热力图 streak/活跃天计算、各板块独立容错
  home/tests.rs               【新增，~240 行】`/api/home` 鉴权、参数校验、脱敏断言（无密钥泄漏）、热力图/Usage/Todo/Settings 聚合与局部降级单测
  mcp.rs                      抽出 `pub(super) fn overview(state: &ServiceState) -> Result<McpOverview, String>`（供 `home.rs` 复用，不暴露密钥）
  skills.rs                   抽出 `pub(super) fn catalog(state: &ServiceState) -> Result<(Vec<SkillEntry>, Vec<(PathBuf, String)>), String>`（`list_skills` 改为复用它）
  subagents.rs                抽出 `pub(super) fn load_section(state: &ServiceState) -> Result<SubagentsSection, String>`（`load_current` 改为复用它）
  sandbox.rs                  抽出 `pub(super) fn snapshot(state: &ServiceState) -> Result<SandboxSnapshot, String>`（`get_sandbox` 改为复用它）
  tests.rs                    同步更新静态资源契约断言（`web.html`、`web.css`、`home.css`、`home.js`、`home_charts.js`、`theme.css`）

assets/
  web.html                    引入 `/home.css`（`id="css-home" media="not all"`）与 `/home_charts.js`；重构 `#view-home` 为紧凑页头 + 三层仪表盘骨架；移除原跳转卡片与大 Hero
  home.css                    【新增，~360 行】Home 专属仪表盘布局、热力图 5 级色阶令牌、KPI 卡、Usage/Todo/Settings 板块、MCP 健康分段条、自包含图表/tooltip/分段按钮/骨架样式与响应式断点
  home_charts.js              【新增，~420 行】52 周热力图 SVG 渲染与分档算法、Top 5 Models 横向占比条、Todo 状态环图与 P0–P3 优先级条、MCP 健康分段条与启用占比条
  home.js                     【重构，~320 行】Home 状态管理、`initHomeView` / `loadHomeDashboard`、首屏骨架与刷新 spinner、`7d/30d` 与 `Tokens/Requests` 切换、点击热力图跳 Usage、点击 Todo 跳 Todo
  web.css                     移除已迁入 `home.css` 的 `.home-*` 旧规则，保留全局外壳/顶栏/toast/loading/骨架原语
  web.js                      `VIEW_CSS` 新增 `home: 'css-home'`；`showView` 统一收起 tooltip 并在首次进入 Home 走 `initOnce('home', ...)`、后续回访静默刷新 `loadHomeDashboard()`
  usage.js                    新增 `usageFocusDateFromHome(dateKey)`；调整 `initUsageDashboard()` 尊重已预置的 `rangePreset / customStart / customEnd`
  theme.css                   在 `html[data-theme="glass"]` 下为新版 Home 仪表盘卡片、热力图翠绿色阶、MCP 状态胶囊与分段条补充液态玻璃覆盖，清理已废弃的 `.home-links` 规则

tests/
  web_assets.rs               `SCRIPTS` 列表按 `web.html` 顺序补入 `"home_charts.js"`（位于 `"home.js"` 之前）

docs/standards/
  html-assets.md              同步更新 `assets/` 目录清单与静态资源列表说明（补入 `home.css`、`home_charts.js`）
```

---

## 3. 核心设计详解与关键代码

### 3.1 后端聚合接口契约：`GET /api/home`

#### 3.1.1 请求与鉴权规则

- **路径**：`GET /api/home`（走 `handlers::route` 既有鉴权链：校验 `?token=`，非 GET 返回 `405 Method Not Allowed`，未知子路径如 `/api/home/xxx` 返回 `404 Not Found`）。
- **查询参数**：
  - `usageRange`（可选）：仅允许 `"7d"`（默认）或 `"30d"`；传入其它值返回 `422 Unprocessable Entity`（`{"error":"invalid query parameter 'usageRange'"}`）。
- **只读与脱敏红线**：
  - 严禁返回任何供应商 `apiKey`、MCP `bearer_token` / `client_secret`、`web_search` 的 `exa_api_key` / `tavily_api_key` 或用户自定义 Prompt 正文。
  - 在 `home/tests.rs` 中写入显式安全断言：构造包含明显哨兵密钥（如 `sk-secret-must-not-leak`、`mcp-bearer-secret`）的配置文件后请求 `GET /api/home`，断言响应体不包含任何哨兵子串。

#### 3.1.2 响应 JSON 结构

```json
{
  "date": "2026-11-19",
  "usageRange": "7d",
  "heatmap": {
    "startDate": "2025-11-20",
    "endDate": "2026-11-19",
    "activeDays": 142,
    "currentStreak": 8,
    "longestStreak": 21,
    "totalTokens": 48219000,
    "totalRequests": 1640,
    "totalCostUsd": 64.28,
    "days": [
      {
        "date": "2026-11-18",
        "requestCount": 24,
        "inputTokens": 420000,
        "outputTokens": 38000,
        "cacheReadTokens": 310000,
        "cacheWriteTokens": 12000,
        "totalTokens": 458000,
        "totalCostUsd": 0.84
      }
    ],
    "error": null
  },
  "usage": {
    "range": "7d",
    "days": 7,
    "startDate": "2026-11-13",
    "endDate": "2026-11-19",
    "summary": {
      "requestCount": 128,
      "successCount": 125,
      "errorCount": 2,
      "abortedCount": 1,
      "inputTokens": 3120000,
      "outputTokens": 284000,
      "cacheReadTokens": 2190000,
      "cacheWriteTokens": 95000,
      "totalTokens": 3404000,
      "pricedRequestCount": 120,
      "totalCostUsd": 9.42,
      "successRate": 97.65,
      "avgDurationMs": 3210.5
    },
    "daily": [
      {
        "date": "2026-11-19",
        "requestCount": 18,
        "inputTokens": 510000,
        "outputTokens": 42000,
        "cacheReadTokens": 350000,
        "cacheWriteTokens": 15000,
        "totalCostUsd": 1.35
      }
    ],
    "topModels": [
      {
        "model": "claude-sonnet-4",
        "requestCount": 64,
        "inputTokens": 1800000,
        "outputTokens": 160000,
        "cacheReadTokens": 1200000,
        "cacheWriteTokens": 50000,
        "totalTokens": 1960000,
        "totalCostUsd": 5.82,
        "avgCostPerRequestUsd": 0.0909
      }
    ],
    "error": null
  },
  "todo": {
    "date": "2026-11-19",
    "rangeDays": 7,
    "summary": {
      "todayOpen": 4,
      "inProgress": 2,
      "overdue": 1,
      "total": 18,
      "open": 5,
      "done": 11
    },
    "priority": { "p0": 1, "p1": 4, "p2": 8, "p3": 5 },
    "items": [
      {
        "id": "todo-1",
        "date": "2026-11-18",
        "text": "Fix heatmap tooltip clipping",
        "status": "todo",
        "priority": "P0",
        "groupId": null,
        "groupLabel": null,
        "completedDate": null,
        "position": 0
      }
    ],
    "error": null
  },
  "settings": {
    "defaultModel": {
      "provider": "anthropic",
      "providerName": "Anthropic",
      "model": "claude-sonnet-4",
      "variant": "high"
    },
    "providers": {
      "total": 5,
      "enabled": 3,
      "connectedPresets": 2,
      "totalPresets": 6,
      "totalModels": 19
    },
    "mcp": {
      "total": 4,
      "enabled": 4,
      "ready": 3,
      "starting": 0,
      "failed": 1,
      "needsLogin": 0,
      "disabled": 0,
      "unknown": 0,
      "servers": [
        { "name": "codegraph", "scope": "user", "status": "ready", "enabled": true },
        { "name": "github", "scope": "user", "status": "failed", "enabled": true }
      ]
    },
    "skills": { "total": 12, "enabled": 10, "errors": 0 },
    "subagents": {
      "maxConcurrent": 4,
      "maxDepth": 2,
      "delegationMode": "auto",
      "builtinCount": 3,
      "customRoleCount": 2,
      "totalRoles": 5
    },
    "sandbox": {
      "mode": "workspace-write",
      "networkAccess": false,
      "escalation": "ask",
      "rulesLoaded": 3,
      "rulesTotal": 3,
      "rulesErrors": 0,
      "warning": null
    },
    "commands": { "total": 6 },
    "errors": []
  }
}
```

#### 3.1.3 本地日期边界精确对齐（避免时区/夏令时偏移）

`Database::usage_series` 按 `date(created_at_ms / 1000, 'unixepoch', 'localtime')` 分桶。为避免手动用 `UTC` 推算导致凌晨数据错位一天，`home.rs` 在查询范围时直接取宽 1 天的安全时间戳窗口（如 `start_ms` 提前 24 小时），拿到按 `localtime` 分桶的 `Vec<UsageDailyPoint>` 后，再按 `point.date >= start_date && point.date <= today` 精确过滤；而 `usage_summary` / `usage_model_stats` 则通过 `db.local_day_start_ms(&start_date)`（执行 SQLite 原生 `SELECT CAST(strftime('%s', ?1 || ' 00:00:00', 'utc') AS INTEGER) * 1000`）获取与 SQLite `localtime` 100% 同源的本地零点毫秒时间戳！

> 细节说明：在 SQLite 中，`strftime('%s', 'YYYY-MM-DD 00:00:00', 'utc')` 的 `'utc'` 修饰符会将输入的本地时间字符串换算为对应 UTC Unix 秒数，天然遵循宿主机本地时区与夏令时规则，且不需要新增任何第三方日期 crate。

#### 3.1.4 关键 Rust 实现骨架

**1) `src/settings/service/home.rs` 核心代码：**

```rust
//! Web 控制台首页聚合 API（`GET /api/home`）。
//!
//! 单次请求汇总 52 周使用热力图、7d/30d 用量摘要、Todo 状态与清单、以及
//! Settings 脱敏环境概览。所有板块独立容错，严禁输出任何密钥或 Token。

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::ai::connect::{load_connect, load_runtime_ai_or_empty};
use crate::config::ai::presets::all_presets;
use crate::config::ai::{AiSettings, load_ai};
use crate::db::todo::{TodoFilter, shift_date, today_date};
use crate::db::{
    Database, UsageDailyPoint, UsageGranularity, UsageModelStats, UsageQuery, UsageSummary,
};

use super::ServiceState;
use super::handlers::{Request, Response};

const HEATMAP_DAYS: i32 = 365;
const HOME_TODO_ITEM_LIMIT: usize = 5;
const HOME_TOP_MODEL_LIMIT: usize = 5;
const TODO_OVERVIEW_DAYS: i32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeUsageRange {
    Days7,
    Days30,
}

impl HomeUsageRange {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|v| !v.is_empty()) {
            None | Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some(_) => Err("invalid query parameter 'usageRange'".to_string()),
        }
    }

    fn days(self) -> i32 {
        match self {
            Self::Days7 => 7,
            Self::Days30 => 30,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Days7 => "7d",
            Self::Days30 => "30d",
        }
    }
}

pub(super) fn route(request: &Request, state: &ServiceState) -> Response {
    if request.path != "/api/home" {
        return Response::error(404, "not found");
    }
    if request.method != "GET" {
        return Response::error(405, "method not allowed");
    }
    let usage_range = match HomeUsageRange::parse(request.query.get("usageRange").map(String::as_str))
    {
        Ok(range) => range,
        Err(msg) => return Response::error(422, &msg),
    };

    let today = today_date();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    let runtime_ai = load_runtime_ai_or_empty(&super::ai_path(state));
    let db_result = Database::open(&state.db_path());

    let (heatmap, usage, todo) = match db_result {
        Ok(db) => {
            let _ = db.sync_usage_provider_names(&runtime_ai.provider_name_map());
            let _ = db.backfill_usage_costs(&runtime_ai);
            (
                build_heatmap(&db, &today, now_ms),
                build_usage(&db, &today, now_ms, usage_range),
                build_todo(&db, &today),
            )
        }
        Err(err) => {
            let msg = format!("database unavailable: {err}");
            (
                HomeHeatmapSection::failed(&today, msg.clone()),
                HomeUsageSection::failed(&today, usage_range, msg.clone()),
                HomeTodoSection::failed(&today, msg),
            )
        }
    };

    let settings = build_settings(state, &runtime_ai);
    let payload = HomeOverviewResponse {
        date: today,
        usage_range: usage_range.as_str(),
        heatmap,
        usage,
        todo,
        settings,
    };
    match serde_json::to_string(&payload) {
        Ok(body) => Response::json(200, body),
        Err(err) => Response::error(500, &format!("failed to serialize home payload: {err}")),
    }
}
```

**2) 连续活跃天数（`currentStreak` & `longestStreak`）纯函数计算规则：**
- `active_dates: HashSet<&str>` 仅包含 `request_count > 0 || total_tokens > 0` 的日期（且在 `[start_date, today]` 内）。
- `current_streak`：从 `today` 开始向前回溯；**如果今天尚未有调用，允许从昨天起算**（避免上午刚开机打开首页看到连续 20 天的 streak 归零，符合 GitHub/Duolingo 直觉；若昨天也没有，则为 `0`）。
- `longest_streak`：按 `[start_date..=today]` 逐日线性扫描（固定 365 步，O(365)）。

```rust
fn compute_streaks(start_date: &str, end_date: &str, active: &HashSet<&str>) -> (usize, usize) {
    let mut longest = 0usize;
    let mut run = 0usize;
    for offset in 0..HEATMAP_DAYS {
        let day = shift_date(start_date, offset);
        if active.contains(day.as_str()) {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }

    // 今天尚未使用时允许从昨天延续 streak，避免早间打开即归零。
    let mut current = 0usize;
    let anchor = if active.contains(end_date) {
        Some(end_date.to_string())
    } else {
        let yesterday = shift_date(end_date, -1);
        active.contains(yesterday.as_str()).then_some(yesterday)
    };
    if let Some(mut cursor) = anchor {
        while cursor.as_str() >= start_date && active.contains(cursor.as_str()) {
            current += 1;
            cursor = shift_date(&cursor, -1);
        }
    }
    (current, longest)
}
```

**3) 四个模块抽出的 `pub(super)` 只读辅助函数：**
- `src/settings/service/mcp.rs`：
  ```rust
  #[derive(Debug, Clone, Serialize)]
  #[serde(rename_all = "camelCase")]
  pub(super) struct McpServerBrief {
      pub name: String,
      pub scope: String,
      pub status: String,
      pub enabled: bool,
  }

  #[derive(Debug, Clone, Default, Serialize)]
  #[serde(rename_all = "camelCase")]
  pub(super) struct McpOverview {
      pub total: usize,
      pub enabled: usize,
      pub ready: usize,
      pub starting: usize,
      pub failed: usize,
      pub needs_login: usize,
      pub disabled: usize,
      pub unknown: usize,
      pub servers: Vec<McpServerBrief>,
  }

  pub(super) fn overview(state: &ServiceState) -> Result<McpOverview, String> { ... }
  ```
  内部复用 `get_servers` 的用户 + 已信任项目配置读取与 `aggregate_status`，且只构造 `McpServerBrief`（完全不触碰密钥字段）。
- `src/settings/service/skills.rs`：
  抽出 `pub(super) fn catalog(state: &ServiceState) -> Result<(Vec<SkillEntry>, Vec<(PathBuf, String)>), String>`，`list_skills` 改调 `catalog`。
- `src/settings/service/subagents.rs`：
  抽出 `pub(super) fn load_section(state: &ServiceState) -> Result<SubagentsSection, String>`，`load_current` 改调 `load_section`。
- `src/settings/service/sandbox.rs`：
  抽出 `pub(super) struct SandboxSnapshot { pub settings: SandboxSettings, pub warning: Option<String>, pub rules: RulesStatus }` 与 `pub(super) fn snapshot(state: &ServiceState) -> Result<SandboxSnapshot, String>`，`get_sandbox` 改调 `snapshot`。
- `src/db/usage/queries.rs`（新增 10 行通用本地日零点辅助）：
  ```rust
  /// 将本地 `YYYY-MM-DD` 的 00:00:00 转为 UTC epoch 毫秒，保证与 SQLite `localtime` 分桶同源。
  pub fn local_day_start_ms(&self, date: &str) -> Result<Option<i64>> {
      let mut stmt = self
          .conn
          .prepare("SELECT CAST(strftime('%s', ?1 || ' 00:00:00', 'utc') AS INTEGER) * 1000")?;
      stmt.query_row([date], |row| row.get::<_, Option<i64>>(0))
          .map_err(DbError::from)
  }
  ```

---

### 3.2 前端 HTML 结构设计（`assets/web.html`）

#### 3.2.1 资源加载顺序与样式隔离

```html
<link rel="stylesheet" href="/web.css">
<link rel="stylesheet" href="/home.css" media="not all" id="css-home">
<link rel="stylesheet" href="/settings.css" media="not all" id="css-settings">
<link rel="stylesheet" href="/usage.css" media="not all" id="css-usage">
<link rel="stylesheet" href="/todo.css" media="not all" id="css-todo">
<link rel="stylesheet" href="/theme.css">
```

脚本尾部按依赖顺序新增 `home_charts.js`（位于 `todo.js` 之后、`home.js` 之前）：
```html
<script src="/todo_charts.js"></script>
<script src="/todo.js"></script>
<script src="/home_charts.js"></script>
<script src="/home.js"></script>
```
`tests/web_assets.rs::SCRIPTS` 与 `src/settings/service/page.rs::asset` 同步加入 `home_charts.js` / `/home.css`。

#### 3.2.2 `#view-home` 三层仪表盘结构（完全移除跳转卡片与大 Hero）

```html
<section id="view-home" class="web-view active" aria-label="Home">
  <div class="home-shell">
    <header class="home-topbar" aria-label="Overview controls">
      <div class="home-topbar-left">
        <h1 class="home-title">Overview</h1>
        <span id="home-today-date" class="home-date-pill"></span>
      </div>
      <div class="home-topbar-actions">
        <span id="home-status" class="action-status">
          <span id="home-status-dot" class="status-dot clean"></span>
          <span id="home-last-updated">Loading…</span>
          <span id="home-status-spinner" class="status-spinner" aria-hidden="true"></span>
        </span>
        <button id="home-refresh" type="button" class="ghost">Refresh</button>
      </div>
    </header>

    <main class="home-main">
      <div class="home-content">
        <div id="home-error" class="home-error hidden" role="alert"></div>

        <!-- Row 1: Full-width 52-Week Activity Heatmap -->
        <section class="home-panel home-heatmap-panel" aria-labelledby="home-heatmap-title">
          <div class="home-panel-head">
            <div>
              <h2 id="home-heatmap-title" class="home-panel-title">Activity Heatmap</h2>
              <p id="home-heatmap-subtitle" class="home-panel-subtitle">Last 365 days · click any active day to inspect in Usage</p>
            </div>
            <div class="home-panel-tools">
              <div id="home-heatmap-meta" class="home-heatmap-meta" aria-live="polite"></div>
              <div class="range-group" role="group" aria-label="Heatmap metric">
                <button type="button" class="range-btn active" data-home-metric="tokens" aria-pressed="true">Tokens</button>
                <button type="button" class="range-btn" data-home-metric="requests" aria-pressed="false">Requests</button>
              </div>
            </div>
          </div>
          <div id="home-heatmap-wrap" class="home-heatmap-wrap"></div>
          <div class="home-heatmap-foot">
            <span id="home-heatmap-note" class="home-panel-note"></span>
            <div class="home-heatmap-legend" aria-label="Activity intensity legend">
              <span>Less</span>
              <span class="home-heat-swatch lv-0" aria-hidden="true"></span>
              <span class="home-heat-swatch lv-1" aria-hidden="true"></span>
              <span class="home-heat-swatch lv-2" aria-hidden="true"></span>
              <span class="home-heat-swatch lv-3" aria-hidden="true"></span>
              <span class="home-heat-swatch lv-4" aria-hidden="true"></span>
              <span>More</span>
            </div>
          </div>
        </section>

        <!-- Row 2: Two-column Bento (Usage 1.35fr | Todo 1fr) -->
        <div class="home-mid-grid">
          <!-- Left: Usage Summary + Trend + Top 5 Models -->
          <section class="home-panel home-usage-panel" aria-labelledby="home-usage-title">
            <div class="home-panel-head">
              <div>
                <h2 id="home-usage-title" class="home-panel-title">Usage</h2>
                <p id="home-usage-subtitle" class="home-panel-subtitle">Token volume, spend, and top models</p>
              </div>
              <div class="range-group" role="group" aria-label="Usage window">
                <button type="button" class="range-btn active" data-home-usage-range="7d" aria-pressed="true">7d</button>
                <button type="button" class="range-btn" data-home-usage-range="30d" aria-pressed="false">30d</button>
              </div>
            </div>
            <div id="home-usage-kpis" class="home-kpi-grid home-kpi-4" aria-live="polite"></div>
            <div class="home-subblock">
              <div class="home-subhead">
                <span class="home-subtitle">Token &amp; Cost Trend</span>
                <div class="home-mini-legend">
                  <span class="legend-item"><span class="legend-swatch swatch-fresh-input"></span>Input</span>
                  <span class="legend-item"><span class="legend-swatch swatch-cache-read"></span>Cache</span>
                  <span class="legend-item"><span class="legend-swatch swatch-output"></span>Output</span>
                  <span class="legend-item"><span class="legend-line swatch-cost"></span>Cost</span>
                </div>
              </div>
              <div id="home-usage-trend" class="home-chart-box home-chart-trend"></div>
            </div>
            <div class="home-subblock">
              <div class="home-subhead">
                <span class="home-subtitle">Top 5 Models</span>
                <span id="home-usage-models-note" class="home-submeta">By cost</span>
              </div>
              <div id="home-usage-models" class="home-models-bars"></div>
            </div>
          </section>

          <!-- Right: Todo KPIs + Donut + Priority + Top 5 Open List -->
          <section class="home-panel home-todo-panel" aria-labelledby="home-todo-title">
            <div class="home-panel-head">
              <div>
                <h2 id="home-todo-title" class="home-panel-title">Todo</h2>
                <p class="home-panel-subtitle">Last 7 days overview &amp; focus queue</p>
              </div>
            </div>
            <div id="home-todo-kpis" class="home-kpi-grid home-kpi-4" aria-live="polite"></div>
            <div class="home-todo-visuals">
              <div class="home-subblock">
                <span class="home-subtitle">Status</span>
                <div class="home-donut-wrap">
                  <div id="home-todo-donut" class="home-donut-box"></div>
                  <div id="home-todo-donut-legend" class="home-donut-legend"></div>
                </div>
              </div>
              <div class="home-subblock">
                <span class="home-subtitle">Priority</span>
                <div id="home-todo-priority" class="home-priority-bars"></div>
              </div>
            </div>
            <div class="home-subblock home-todo-queue">
              <div class="home-subhead">
                <span class="home-subtitle">Focus Queue</span>
                <span class="home-submeta">Click an item to open in Todo</span>
              </div>
              <ul id="home-todo-list" class="home-todo-list"></ul>
              <p id="home-todo-note" class="home-todo-note"></p>
            </div>
          </section>
        </div>

        <!-- Row 3: Full-width Settings / Environment -->
        <section class="home-panel home-settings-panel" aria-labelledby="home-settings-title">
          <div class="home-panel-head">
            <div>
              <h2 id="home-settings-title" class="home-panel-title">Settings &amp; Environment</h2>
              <p class="home-panel-subtitle">Active model, providers, sandbox policy, and runtime health</p>
            </div>
          </div>
          <div id="home-settings-kpis" class="home-kpi-grid home-kpi-4" aria-live="polite"></div>
          <div class="home-settings-visuals">
            <div class="home-subblock">
              <div class="home-subhead">
                <span class="home-subtitle">MCP Server Health</span>
                <span id="home-mcp-summary-meta" class="home-submeta"></span>
              </div>
              <div id="home-settings-mcp" class="home-mcp-health"></div>
            </div>
            <div class="home-subblock">
              <div class="home-subhead">
                <span class="home-subtitle">Active Coverage</span>
                <span class="home-submeta">Enabled vs configured</span>
              </div>
              <div id="home-settings-ratios" class="home-ratio-bars"></div>
            </div>
          </div>
        </section>
      </div>
    </main>
  </div>
</section>
```

> **Glass 主题分段胶囊自动对接**：两个 `.range-group` 静态写在 `web.html` 中，`bootWeb()` 执行 `initSegmentPills()` 时会自动为其挂载滑动 `.seg-pill` 胶囊，无需额外手动绑定。

---

### 3.3 52 周使用热力图核心算法与视觉规范（`assets/home_charts.js` + `assets/home.css`）

#### 3.3.1 网格对齐算法（7 行 Mon–Sun × 53 列）

- 以 `heatmap.endDate`（本地今天）为最后一个有效日期，向前推 364 天得到 `startDate`。
- 计算 `startDate` 所在周的**周一**（`startDow = (date.getDay() + 6) % 7`，`gridStart = startDate - startDow`），保证第 0 行恒为 Monday、第 6 行恒为 Sunday。
- 网格列数 `cols = Math.ceil((totalSpanDays) / 7)`（通常为 53 列）。
- 对落在 `[startDate, endDate]` 范围之外的补齐格子（首列周一到 `startDate - 1`，以及末列 `endDate + 1` 到周日）不渲染方块，保持起止日精准。
- 月份标签：每当某列包含某月 1 日（或第 0 列且与下一月标签间距 ≥ 3 列）时，在该列顶部渲染英文三字母缩写（`Jan`..`Dec`）。
- 星期标签：仅在左侧显示 `Mon`（row 0）、`Wed`（row 2）、`Fri`（row 4），避免纵向拥挤。

#### 3.3.2 5 级分档算法（抗极值偏态）

直接线性按 `max / 4` 分档会导致“某天跑一次大任务 10M Token，其余 300 天全是浅绿 1 级”。因此采用 **分位数（Quantile）+ 最小正值兜底** 算法：

```javascript
function homeComputeHeatThresholds(values) {
  const positives = values.filter((v) => v > 0).sort((a, b) => a - b);
  if (!positives.length) { return [0, 0, 0, 0]; }
  const pick = (q) => positives[Math.min(positives.length - 1, Math.floor((positives.length - 1) * q))];
  // 25% / 50% / 75% 三个切点将正值切分为 lv-1..lv-4，保证全年颜色梯度饱满有层次。
  const t1 = pick(0.25);
  const t2 = Math.max(t1, pick(0.50));
  const t3 = Math.max(t2, pick(0.75));
  return [0, t1, t2, t3];
}

function homeHeatLevel(value, thresholds) {
  if (!value || value <= 0) { return 0; }
  if (value <= thresholds[1]) { return 1; }
  if (value <= thresholds[2]) { return 2; }
  if (value <= thresholds[3]) { return 3; }
  return 4;
}
```

- 当 `positives.length < 4`（新用户刚开始用几天）时，退化为基于最大值的均匀四档（`max * 0.25 / 0.5 / 0.75`），避免仅有 1 天数据时被分到 `lv-1` 而不是 `lv-4`。

#### 3.3.3 翠绿 5 级双主题色阶令牌

**Default 暗黑主题（`assets/home.css`）：**
```css
:root {
  --home-heat-0: #19191b;
  --home-heat-1: #0e4429;
  --home-heat-2: #006d32;
  --home-heat-3: #26a641;
  --home-heat-4: #39d353;
  --home-heat-border: rgba(255, 255, 255, .05);
}
```

**Glass 液态玻璃主题（`assets/theme.css`）：**
```css
html[data-theme="glass"] {
  --home-heat-0: rgba(255, 255, 255, .06);
  --home-heat-1: rgba(52, 211, 153, .24);
  --home-heat-2: rgba(52, 211, 153, .46);
  --home-heat-3: rgba(52, 211, 153, .72);
  --home-heat-4: #34d399;
  --home-heat-border: rgba(255, 255, 255, .08);
}
```

#### 3.3.4 交互与无障碍

- 悬停格子：调用全局 `showChartTooltip(evt, formattedDate, rows)`，展示：
  - `Tokens`: `formatNumber(day.totalTokens)`（并附 `Input` / `Output` 简述或独立行）
  - `Requests`: `formatNumber(day.requestCount)`
  - `Cost`: `day.totalCostUsd !== null ? formatUsd(day.totalCostUsd) : '--'`
  - 若当天有数据，底部提示行 `Click to inspect in Usage`。
- 点击/键盘激活（`Enter` / `Space`）：仅当 `day.requestCount > 0 || day.totalTokens > 0` 时，格子带 `class="home-heat-cell clickable"`、`cursor: pointer`、`tabindex="0"`、`role="button"`，触发 `homeOpenUsageDate(dateKey)` → 隐藏 tooltip → 切 `location.hash = '#/usage'` → 调用 `usageFocusDateFromHome(dateKey)`。
- SVG 尺寸策略：`cell = 13`，`gap = 3`，`leftPad = 32`，`topPad = 20`，53 列总宽 `32 + 53 * 16 + 4 = 884`、总高 `20 + 7 * 16 + 4 = 136`；设 `viewBox="0 0 884 136"`，桌面端容器宽时自适应铺满（保持 crisp 圆角 `rx="2.5"`），`< 900px` 窄屏设 `min-width: 760px` 允许 `.home-heatmap-wrap` 流畅横向滚动，绝不压扁成小点。

---

### 3.4 三大板块图表与卡片细节

#### 3.4.1 Usage 板块（左栏 `1.35fr`）

- **4 张 KPI 卡**：
  1. `Total Tokens`：主值 `formatCompact(summary.totalTokens)`，副文 `In {compact} · Out {compact}`
  2. `Total Cost`：主值 `formatUsd(summary.totalCostUsd)`，副文 `{pricedRequestCount}/{requestCount} priced`
  3. `Requests`：主值 `formatNumber(summary.requestCount)`，副文 `{successRate}% ok · {avgDuration}`
  4. `Cache Hit`：主值 `formatPercent(hitRate)`，底部附 `.home-meter-track > .home-meter-fill` 进度条，副文 `{compact} read`
- **Token & Cost 趋势图**：
  - 使用 `fillUsageSeries(usage.daily, { granularity: 'day', startTime, endTime })` 补齐 7 天或 30 天零值桶后，直接调用 `renderTrendChart(host, filled, 'day')`！零重复造轮子，自动享有悬停提示与双 Y 轴交互。
- **Top 5 Models 横向占比条**：
  - 按 `totalCostUsd`（若全无定价则按 `totalTokens`）归一化最大值绘制横向进度条；每行显示模型名（左截断 + `title` 全名）、占比条、右侧显示金额（有定价）+ Token 数与请求数。空态展示 `No model usage in this period.`。
- **`7d / 30d` 切换**：
  - 点击按钮更新 `homeState.usageRange`，同步 `.range-btn.active` 与 `aria-pressed`，重新请求 `/api/home?usageRange=...`（不清空页面，仅转 `.status-spinner`，用 `requestSeq` 防竞态）。

#### 3.4.2 Todo 板块（右栏 `1fr`）

- **4 张 KPI 卡**：
  1. `Today Open`（主值 `todayOpen`）
  2. `In Progress`（主值 `inProgress`）
  3. `Overdue`（主值 `overdue`，`> 0` 时附加 `.alert` 标红）
  4. `Completion`（近 7 天完成率 `done / total`，无任务显示 `0%`）
- **状态分布环图 + P0–P3 优先级条**（并排双列，窄屏自动折行）：
  - **状态环图**（`homeRenderTodoDonut`）：复刻 `todo_charts.js` 的配色（`TODO_CHART_COLORS.open / inProgress / done`）与圆弧数学，但接收任意容器参数而不写死 `#todo-chart-status`；圆心居中显示完成率百分比与 `done` 小字，右侧配紧凑 3 行图例（Open / In Progress / Done + 数量），悬停扇区弹 `#chart-tooltip`。
  - **P0–P3 优先级条**（`homeRenderTodoPriority`）：4 行横向占比条，配色复用 `TODO_CHART_COLORS.p0..p3`，右侧显示精确数量与百分比。
- **Focus Queue（最多 5 条高优今日/逾期清单）**：
  - 保留并美化现有 `.home-todo-row`（Priority 徽章 + 标题 + `MM-DD · overdue` / `today · in progress` / `today`），点击调用 `homeOpenTodo(item)` 跳 `#/todo` 并执行 `todoFocusFromHome(item.text)`。

#### 3.4.3 Settings & Environment 板块（底部全宽）

- **4 张状态卡片（横向 4 列）**：
  1. `Default Model`：主值显示 `model`（未设置显示 `Not configured`），副文显示 `providerName` + `variant`
  2. `Providers`：主值 `{enabled} / {total}`，副文 `{totalModels} models · {connectedPresets} quick connect`
  3. `Sandbox`：主值显示当前模式（如 `Workspace Write` / `Read Only` / `Danger Full Access`），副文 `Network On/Off · {rulesLoaded}/{rulesTotal} rules`（有 `warning` 或 `rulesErrors > 0` 时标黄提醒）
  4. `Capabilities`：主值 `{skills.enabled} skills · {subagents.totalRoles} roles`，副文 `Delegation: {mode} · {commands.total} commands`
- **下方可视化双栏**：
  - 左栏 **MCP Server Health**：
    - 顶部分段堆叠健康条（`.home-health-bar`），按 `ready`（绿 `--ok`）、`starting`（蓝 `#38bdf8`）、`needsLogin`（黄 `--warn`）、`failed`（红 `--err`）、`disabled/unknown`（灰 `--faint`）比例分段，悬停各段弹 tooltip；
    - 下方展示紧凑服务器状态胶囊列表（`.home-mcp-pills`，每个胶囊带彩色状态圆点 + 服务器名，异常状态自动排在前面方便一眼发现）；若未配置 MCP 显示友好空态 `No MCP servers configured.`。
  - 右栏 **Active Coverage**：
    - 3 条简洁横向启用占比条：`Providers Enabled (x/y)`、`Skills Enabled (x/y)`、`MCP Ready (x/enabled)`，一眼看出环境就绪度。

---

### 3.5 `usageFocusDateFromHome` 与 `showView` 协同设计

#### 3.5.1 `assets/usage.js` 关键改动

```javascript
// Home 热力图点击某一天：切换到 Usage 并聚焦该日（单日自定义范围，自动按小时分桶）。
function usageFocusDateFromHome(dateKey) {
  const day = String(dateKey || '').trim();
  if (!day) { return; }
  usageState.rangePreset = 'custom';
  usageState.customStart = day;
  usageState.customEnd = day;
  usageState.provider = '';
  usageState.model = '';
  usageState.workspaceId = '';
  usageState.sessionId = '';
  usageState.activeTab = 'logs';
  usageState.page = 1;
  syncUsageRangeControls();
  if (selects.provider) { selects.provider.setValue(''); }
  if (selects.model) { selects.model.setValue(''); }
  if (selects.workspace) { selects.workspace.setValue(''); }
  if (selects.session) { selects.session.setValue(''); }
  if (window.__webInit && (window.__webInit.usage === 'done' || window.__webInit.usage === 'running')) {
    loadUsageDashboard();
  }
}
```

同时抽取 `syncUsageRangeControls()` 并在 `initUsageDashboard()` 中改造：
```javascript
// 仅在尚未预置（例如非 Home 热力图下钻）时填入默认 7 天自定义日期区间。
if (!usageState.customStart) {
  usageState.customStart = toLocalDateKey(now - 6 * 86400000);
}
if (!usageState.customEnd) {
  usageState.customEnd = toLocalDateKey(now);
}
syncUsageRangeControls();
```
这样无论 Usage 视图之前是否初始化过（`undefined` / `running` / `done`），点击热力图任意活跃日都能精准落在当天单日视图，绝不被默认 `7d` 覆盖！

#### 3.5.2 `assets/web.js` 关键改动

1. `VIEW_CSS` 补入 `home: 'css-home'`：
   ```javascript
   const VIEW_CSS = {
     home: 'css-home',
     settings: 'css-settings',
     usage: 'css-usage',
     todo: 'css-todo'
   };
   ```
2. `showView(view)` 生命周期与 tooltip 清理：
   - 切页时无条件收起两个 tooltip（`hideChartTooltip()`、`todoChartHideTooltip()`），彻底杜绝跨视图残留。
   - Home 视图首次进入走 `initOnce('home', 'Loading overview…', window.initHomeView)`；已初始化后再切回 Home 则调用 `window.loadHomeDashboard()` 静默刷新（更新数据与时间戳，不闪烁骨架）。

---

### 3.6 加载态、容错降级与响应式设计

- **首屏骨架**：遵循 `docs/standards/html-assets.md` 首屏加载契约——`initHomeView()` 立即绘制与最终布局同尺寸的局部骨架（热力图骨架块 + 4 KPI 骨架 + 图表骨架 + 列表骨架），`loadHomeDashboard()` 返回 Promise 交给顶部 2px `#page-loading` 进度条；首次真实数据落位时加 `.data-enter` 淡入一次；后续刷新与切换 `7d/30d` 保留旧数据并只旋转 `.status-spinner`。
- **局部降级**：若 `data.heatmap.error` / `data.usage.error` / `data.todo.error` 非空，只在对应板块内显示行内错误提示与重试按钮，其余板块正常渲染；仅当整个 `/api/home` 网络/HTTP 失败时显示顶部 `#home-error` 提示条。
- **响应式断点（`assets/home.css`）**：
  - `> 1120px`：3 层完整布局（热力图全宽 → Usage `1.35fr` + Todo `1fr` → Settings 4 列卡 + 2 列可视化）。
  - `<= 1120px`：Row 2 退化为单列堆叠（Usage 上、Todo 下）；Settings 状态卡转为 2×2；热力图开启平滑横向滚动。
  - `<= 720px`：KPI 网格转为 2×2；Todo 的环图与优先级条转为上下堆叠；Settings 可视化转为单列。
  - `<= 520px`：紧凑页头允许换行，KPI 网格保持 2 列不溢出。

---

## 4. 风险与边界核查

| 风险点 | 缓解措施 |
|---|---|
| `usage.css` 在 Home 挂起导致 `#chart-tooltip` 与 `.chart-svg` 样式缺失 | `home.css` 自包含定义 `--z-tooltip`、`.chart-tooltip`、`.tooltip-*`、`.chart-svg`、`.chart-empty`、`.range-group`、`--chart-*` 色块样式，不修改 `usage.css`/`todo.css` |
| Classic script 全局变量/函数重名导致整页 `SyntaxError` | 全部新建符号加 `home` / `HOME_` 前缀，并通过 `cargo test --test web_assets`（内含 `node --check` 拼接全局作用域校验）强门禁验证 |
| 首页聚合接口意外泄漏 API Key / MCP Bearer Token | 后端构造专用只读摘要结构体，完全不序列化密钥字段；并在 `src/settings/service/home/tests.rs` 添加明文哨兵密钥不可出现断言 |
| 已有 `src/settings/service/tests.rs` 断言旧 `.home-shell` 在 `web.css` 及旧 `home-stat-*` DOM id | 同步更新 `tests.rs` 断言覆盖 `/home.css`、`/home_charts.js`、新版 `#view-home` 结构与无 `.innerHTML` 契约 |
| 新用户空白数据库（0 条 usage、0 条 todo、未配 MCP/Provider） | 热力图渲染全 0 暗格 + `0 active days`；Usage 显示 `$0.00` / `0` 与优雅空态；Todo 显示 `0%` 与 `No open todos.`；Settings 显示 `Not configured` 与空态文案，零 `NaN` / `Infinity` |
| `Glass` 主题视觉一致性与 `prefers-reduced-motion` | 在 `assets/theme.css` 下为 `.home-panel`、`.home-kpi`、`.home-heat-swatch`、`.home-mcp-pill` 补齐玻璃材质、圆角与动效降级规则 |

---

## 5. 验收标准

1. 打开 `GET /?token=...` 默认进入 Home：顶部仅一行紧凑 `Overview` 页头，**不再存在**居中大 Hero 及原有的跳转卡片。
2. Row 1 完整展示 52 周（365 天）翠绿 5 级热力图，支持 `Tokens / Requests` 切换、悬停显示当天 Requests/Tokens/Cost、点击活跃日期直达 `#/usage` 当天单日视图。
3. Row 2 左侧展示 Usage（4 KPI + Token & Cost 趋势图 + Top 5 模型占比条，支持 `7d / 30d` 切换），右侧展示 Todo（4 KPI + 状态分布环图 + P0–P3 优先级条 + 最多 5 条今日/逾期清单，点击清单直达 `#/todo` 定位搜索）。
4. Row 3 展示 Settings & Environment（4 张只读状态卡 + MCP 服务器健康分段条与状态胶囊 + Active Coverage 启用占比条），且 `/api/home` 响应体绝对不包含任何密钥。
5. `Default` 与 `Glass` 两种主题下排版、对比度、胶囊滑动与图表提示均正常；所有用户可见文案均为英文。
6. 全部测试与检查通过：`cargo test --test web_assets`、`cargo test settings::service::`、`cargo test db::usage::`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`。
