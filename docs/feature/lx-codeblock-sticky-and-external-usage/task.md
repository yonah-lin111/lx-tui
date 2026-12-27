# lx 代码块边框与顶部吸附 + Web 控制台多 Agent 用量统计：实施任务清单

> 状态：**已实现并执行 Review 修复**
> 对应设计文档：[design.md](./design.md) | 评审记录：[review.md](./review.md)
> 执行前提：用户审核确认并切换至 Build 模式后，按本清单分阶段执行。

---

## Task 0：拉取 `cc-switch` 最新代码并用双 Code MCP 初始化核对（Build 首步）

- [x] **0.1 拉取参考仓库**
  - 目录：`/Users/yonah/projects/reference/cc-switch`
  - 操作：若不存在则执行 `git clone https://github.com/farion1231/cc-switch.git /Users/yonah/projects/reference/cc-switch`；若已存在则 `git -C /Users/yonah/projects/reference/cc-switch pull --ff-only`。
- [x] **0.2 双 Code MCP 初始化**
  - 调用 `codebase-memory-mcp:index_repository(repo_path="/Users/yonah/projects/reference/cc-switch", mode="full")` 完成索引；
  - 对 `/Users/yonah/projects/reference/cc-switch` 初始化 `codegraph` 索引，并调用 `codegraph_explore(projectPath="/Users/yonah/projects/reference/cc-switch", query="session_usage codex opencode antigravity calculator")` 验证查询可用。
- [x] **0.3 上游最新源码精确核对**
  - 重点核对文件：
    1. `src-tauri/src/services/session_usage.rs`（Claude Code 扫描目录、字段、过滤与 `request_id` 前缀）
    2. `src-tauri/src/services/session_usage_codex.rs`（Codex 事件解析、重复快照签名、`service_tier`、`>272k` 长上下文与 `fast` / `ultrafast` 倍率）
    3. `src-tauri/src/services/session_usage_opencode.rs`（OpenCode `opencode.db` V1/V2 SQL、`tokens.reasoning` 处理、`cost` 采纳条件、`request_id` 前缀）
    4. `src-tauri/src/services/session_usage_antigravity.rs`（Antigravity 双根目录、`transcript_full.jsonl` JSON 结构、`conversation_summaries.db` / `conversations/<id>.db` protobuf field number、别名回退表与 `unknown` 成本记法）
    5. `src-tauri/src/proxy/usage/calculator.rs` & `src-tauri/src/services/sql_helpers.rs`（精确单价表与计算公式）
  - 若上游最新提交较 [design.md](./design.md) 基线有新增规则或字段偏移，先同步更新 [design.md](./design.md) 对应章节，再开始 Phase 4 编码。

---

## Phase 1（Pillar A）：`lx` 代码块完整边框、头部重排与选区隔离

- [ ] **1.1 边框字形常量登记**
  - 文件：`src/ui/text/workspace.rs`
  - 改动：新增 `CODE_BLOCK_TOP_LEFT` (`┌`)、`CODE_BLOCK_TOP_RIGHT` (`┐`)、`CODE_BLOCK_BOTTOM_LEFT` (`└`)、`CODE_BLOCK_BOTTOM_RIGHT` (`┘`)、`CODE_BLOCK_DIVIDER_LEFT` (`├`)、`CODE_BLOCK_DIVIDER_RIGHT` (`┤`)、`CODE_BLOCK_HORIZONTAL` (`─`)、`CODE_BLOCK_VERTICAL` (`│`)；清理不再使用的旧 `CODE_BLOCK_TOP_BORDER` / `CODE_BLOCK_BAR` 引用（或确认无外部依赖后移除）。
- [ ] **1.2 重构代码块渲染与共享头部布局**
  - 文件：`src/ui/markdown_render/code_block.rs`
  - 改动：
    - 升级 `CodeLineKind` 为 `TopBorder` / `Header { block_index, lang, button_cols }` / `Divider` / `Body { content_min_col, content_max_col }` / `BottomBorder`；
    - 实现单一真源 `body_chrome_widths(cols)` 与 `build_header_layout(lang, cols, bg)`（语言最左、复制按钮 `[c]` 最右、左右 1 列内边距、窄屏 1..=8 列分级降级）；
    - 实现 `top_border_line` (`┌─┐`)、`header_line`、`divider_line` (`├─┤`)、`frame_body_line` (`│ ` + 代码 + 右对齐补空格 + ` │`)、`bottom_border_line` (`└─┘`)；
    - 更新 `indented_code`：开启 `code_chrome` 时补齐 `TopBorder`、`Header`、`Divider` 与末尾 `BottomBorder`；
    - 确认 `extract_code_block` 与原逻辑一致，不受视觉 chrome 改动影响。
- [ ] **1.3 更新块解析、软换行与流式增量闭合**
  - 文件：`src/ui/markdown_render.rs`、`src/ui/markdown_render/wrap.rs`、`src/ui/markdown_render/incremental.rs`
  - 改动：
    - `render_blocks_stateful`：开启围栏推入 `TopBorder` + `Header` + `Divider`；闭合围栏推入 `BottomBorder`；
    - 新增 `finish_open_code_block`：仅在全量渲染结束和 `IncrementalMarkdownState` 活跃尾部 `tail` 结束时为未闭合围栏补 `BottomBorder`（绝不写进 `stable_lines`）；
    - `wrap_md_line`：`TopBorder`/`Header`/`Divider`/`BottomBorder` 直通不折行；`Body` 按 `cols - left_c - right_c` 折行并调用 `frame_body_line` 写入 `CodeLineKind::Body { content_min_col, content_max_col }`。
- [ ] **1.4 更新绘制网格与选区/复制边界**
  - 文件：`src/ui/main_content/lx/grid.rs`、`src/ui/main_content/lx/history/paint.rs`、`src/ui/main_content/lx/selection.rs`
  - 改动：
    - `GridCodeRow::Body` 升级为 `{ content_min_col, content_max_col }`，写入 `GridRowMeta { content_min_col, content_max_col: Some(content_max_col), selectable: content_min_col < content_max_col, .. }`；
    - `draw_markdown` 按新 `CodeLineKind` 5 态登记 `GridCodeRow::Chrome` 或 `GridCodeRow::Body`；
    - 验证 `selection.rs` 拖拽高亮与复制正确跳过顶/头/分割/底边行，以及左右 `│ ` / ` │` 与右填充空格。
- [ ] **1.5 Phase 1 定向验证**
  - 更新/补充外部测试：`src/ui/markdown_render/code_block/tests.rs`、`src/ui/main_content/lx/tests/selection_copy.rs`、`src/ui/markdown_render/tests.rs`；
  - 运行：`cargo test markdown_render` 与 `cargo test selection_copy`。

---

## Phase 2（Pillar A）：`lx` 代码块顶部吸附与点击复制/跳转

- [ ] **2.1 快照收集 `CodeBlockRange`**
  - 文件：`src/ui/main_content/lx/history/snapshot.rs`、`src/ui/main_content/lx/history.rs`
  - 改动：
    - 定义 `CodeBlockRange { message_index, message_id, part_index, block_index, lang, top_border_row, body_start, block_end }`；
    - `HistorySnapshot` 新增 `code_block_ranges: Vec<CodeBlockRange>`；
    - 在 `snapshot::build` 构建 `BlockPaint::Markdown` 时遍历 `prefix` + `tail`（跟踪全局行号与 `part_index`）收集全部带正文行（`body_start < block_end`）的代码块区间，保证按 `top_border_row` 单调递增。
- [ ] **2.2 扩展双层置顶模型与防抖保留**
  - 文件：`src/ui/main_content/lx/history/sticky.rs`、`src/ui/main_content/lx/history.rs`
  - 改动：
    - 新增 `StickyCodeRow`（含 `from_range`）；`StickyHeaders` 与 `HistoryView` 新增 `sticky_code: Option<StickyCodeRow>`；
    - 新增 `sticky::code_block_at(ranges, scroll)` 二分查找 `[body_start, block_end)`；
    - 在 `history.rs` 第二层置顶判定中，于 `summary_at` 未命中时检查 `code_block_at`，复用 `body_after_2` / `scroll_2` 双重防抖校验（`MIN_HEIGHT = 4` / `MIN_HEIGHT_DOUBLE = 5`）；
    - 在 `render_sticky_overlay` 中实现 `draw_sticky_code`：整行铺 `style::chat_sticky_bg()`，跳过 `STEP_GUTTER = 2`，复用 `code_block::build_header_layout(&row.lang, code_cols, Some(bg))` 逐列对齐绘制到 `Buffer`。
- [ ] **2.3 吸附栏点击命中与跳转/复制分发**
  - 文件：`src/ui/main_content/lx/history_hit.rs`、`src/event/mouse/hit.rs`、`src/app/update/chat/sticky.rs`
  - 改动：
    - `LxChatHit` 新增 `CodeBlockHeader { surface: StickyTargetSurface, target_row: usize }`；
    - `sticky_hit_for_view` 依次判定 `PromptHeader` -> `SummaryHeader` -> `sticky_code`：
      - 若命中 `sticky_code.rect` 内 `[btn_start, btn_end)`：通过 `extract_sticky_code_source` 提取源码，非空返回 `LxChatHit::CopyCode(raw)`，空块返回 `LxChatHit::StickyBlocked`；
      - 若命中 `sticky_code.rect` 内其他任意列：计算 `target_row = code.top_border_row.min(max_top)` 返回 `LxChatHit::CodeBlockHeader { surface, target_row }`；
    - `apply_lx_chat_hit` 将 `CodeBlockHeader` 分派至 `update::jump_sticky_prompt`（复用与用户消息置顶完全相同的跳转、清选区与清抑制逻辑，支持 `MainChat` 与 `TaskAgents`）。
- [ ] **2.4 Phase 2 定向验证**
  - 更新/补充外部测试：`src/ui/main_content/lx/history/tests/sticky.rs`、`src/ui/main_content/lx/history_hit/tests.rs`；
  - 覆盖：进入/离开 `[body_start, block_end)`、双层叠放（用户消息 + 代码块）、极矮视口（height 3/4/5）、点 `[c]` 复制不跳转、点语言/空白跳回 `top_border_row` 后吸附自动消失、`TaskAgents` 子视图支持；
  - 运行：`cargo test sticky` 与 `cargo test history_hit`。

---

## Phase 3（Pillar B）：SQLite `SCHEMA_V58` 迁移与 `usage_log` 多 Agent 查询层

- [ ] **3.1 数据库 Schema v58 迁移**
  - 文件：`src/db/mod.rs`、`src/db/migration/mod.rs`、`src/db/migration/schema/recent.rs`
  - 改动：
    - `SCHEMA_VERSION` 由 `57` 升级为 `58`（改动前核对当前分支无版本号冲突）；
    - 新增 `SCHEMA_V58`：`ALTER TABLE usage_log ADD COLUMN agent TEXT NOT NULL DEFAULT 'lx' CHECK (agent IN ('lx', 'claude_code', 'codex', 'opencode', 'antigravity'))`、`idx_usage_log_agent_created`、`external_usage_sync_state` 表；
    - 确认全新建库与 v57->v58 增量升级两条路径均正确通过。
- [ ] **3.2 `src/db/usage/` 模型、写入与聚合查询扩展**
  - 文件：`src/db/usage/mod.rs`、`src/db/usage/queries.rs`
  - 改动：
    - 新增 `UsageAgent` 枚举、`UsageAgentStats`、`ExternalUsageRow`、`ExternalSyncCursor`；
    - `UsageQuery` 新增 `pub agent: Option<String>`；`UsageLogEntry` 新增 `pub agent: String`；`UsageFilterOptions` 新增 `pub agents: Vec<String>`；
    - `Database::backfill_usage_costs` 必须加 **`AND agent = 'lx'`**，防止误改外部 Agent 计费；
    - 实现 `Database::usage_agent_stats`、`Database::load_external_sync_cursors`、`Database::upsert_external_usage_batch`（单事务原子写 `usage_log` + `external_usage_sync_state`）；
    - 更新 `build_where`、`usage_filter_options`（排除 `agent` 自身维度级联）、`usage_logs`（`SELECT` 含 `u.agent`）。
- [ ] **3.3 Phase 3 定向验证**
  - 更新/补充外部测试：`src/db/usage/tests.rs`、`src/db/migration/tests.rs`（或现有迁移测试）；
  - 运行：`cargo test db::usage` 与 `cargo test db::migration`。

---

## Phase 4（Pillar B）：外部 Agent 扫描器（`src/usage_external/`）与 Web API 对接

- [ ] **4.1 搭建 `src/usage_external/` 模块与计费引擎**
  - 新增文件：`src/usage_external/mod.rs`、`src/usage_external/pricing.rs`，在 `src/lib.rs` / `src/main.rs` 注册模块；
  - `pricing.rs`：严格按 Task 0 核对后的 `cc-switch` 规则实现外部模型名规范化、别名回退、内置价格表查找（复用 `src/config/ai/pricing.rs` 目录并补齐缺失模型）、Codex `> 272k` 长上下文（`2x` in/cache、`1.5x` out）+ `service_tier` 倍率、Antigravity 别名回退与 `unknown -> $0`；
  - `mod.rs`：实现 5 秒冷却协调器 `sync_external_usage(db, force)`、per-agent 错误隔离、workspace `cwd` 最长前缀反查。
- [ ] **4.2 实现 4 个外部 Agent 解析器**
  - `src/usage_external/claude.rs`：扫描 `~/.claude/projects/**/*.jsonl`（含 `subagents/` 与 `workflows/wf_*/`）、`message.id` 去重（`stop_reason` 优先 else max `output_tokens`）、任意 billable token > 0、fresh -> inclusive 换算、`purpose = subagent|chat`。
  - `src/usage_external/codex.rs`：扫描 `~/.codex/sessions/YYYY/MM/DD/*.jsonl` 与 `~/.codex/archived_sessions/*.jsonl`、`session_meta`/`turn_context`/`token_count`、`last_token_usage` 优先否则 `total_token_usage` 差值、重复总快照签名跳过、`cached <= input` clamp、保留 inclusive 口径。
  - `src/usage_external/opencode.rs`：`OPENCODE_DB` / `XDG_DATA_HOME` / `~/.local/share/opencode/opencode.db` 只读打开（`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` + `PRAGMA query_only = ON` + WAL mtime/size 检测）、V1 (`session`/`message`) + V2 (`session_v2`/`session_message`) 双扫去重、实报 `cost > 0` 优先、fresh -> inclusive 换算。
  - `src/usage_external/antigravity.rs`：双目录 `~/.gemini/antigravity-cli/brain/...` & `~/.gemini/antigravity/brain/...` 按 `session_id` 去重、只读 `conversation_summaries.db` + `conversations/<id>.db` 轻量 protobuf wire 解析恢复模型名、仅已完成 `PLANNER_RESPONSE`、`(session_id, step_index)` last-wins upsert、fresh -> inclusive 换算（`output` 已含 thinking 不重复累加）。
- [ ] **4.3 对接 `/api/usage/*` 与 `/api/home`**
  - 文件：`src/settings/service/usage.rs`、`src/settings/service/home.rs`、`src/settings/service/handlers.rs`
  - 改动：
    - 确保 `/api/usage/*` 在 `spawn_blocking` 中执行（不阻塞异步事件循环）；
    - 解析 `agent`（非法返回 `422`）与 `sync=1` 参数；
    - 调用 `usage_external::sync_external_usage(&db, force)`（冷却内快速跳过）；
    - `/api/usage/overview` 新增 `agents` 字段；新增路由 `GET /api/usage/agents`；
    - `/api/home` 在其 `spawn_blocking` 中调用 `sync_external_usage(&db, false)`，热力图与 7d/30d KPI 自动聚合全部 5 类 Agent。
- [ ] **4.4 Phase 4 定向验证**
  - 编写外部单元测试：`src/usage_external/tests.rs`（或 `src/usage_external/tests/{claude,codex,opencode,antigravity,pricing}.rs`）覆盖 4 类 Agent 的合成日志/只读 DB/边界用例；
  - 更新 `src/settings/service/tests.rs` 覆盖 `/api/usage/agents`、`agent=` 筛选、`422` 校验、`/api/home` 多 Agent 聚合；
  - 运行：`cargo test usage_external` 与 `cargo test settings::service`。

---

## Phase 5（Pillar B）：Web 控制台前端（`assets/`）与文档同步

- [ ] **5.1 更新 `assets/web.html`**
  - `#view-usage .usage-controls` 新增 `#usage-agent-group` 分段按钮组（`All` / `lx` / `Claude Code` / `Codex` / `OpenCode` / `Antigravity`）；
  - `#view-usage .usage-tabs` 新增 `#tab-btn-agents`（`Agent Stats (0)`）。
- [ ] **5.2 更新 `assets/usage.js`**
  - 增加 `usageState.agent`、`usageState.agents` 与 `formatAgentLabel`；
  - 绑定 `#usage-agent-group` 点击切换并联动 Glass `.seg-pill` 定位与级联筛选项重置；
  - 手动点击 `#refresh-btn` 时携带 `sync=1`；
  - `Request Logs` 表新增 `Agent` 徽标列；
  - 新增 `Agent Stats` 表格渲染（支持点击某 Agent 行快速切换筛选）；
  - 严格遵守零 `innerHTML`，全部通过 `document.createElement` + `textContent` 构建 DOM。
- [ ] **5.3 更新样式与国际化**
  - `assets/usage.css`：`.agent-group` 响应式排版与 `.agent-badge` / 各 Agent 语义色变量；
  - `assets/theme.css`：`html[data-theme="glass"]` 下 `.agent-group` 的 `.seg-pill` 滑动胶囊样式；
  - `assets/i18n_dict.js`：补充新增英文词条的简体中文翻译。
- [ ] **5.4 更新项目规范文档**
  - `docs/standards/tui-design-requirements.md`：更新「代码块格式」与「置顶覆盖层」条款以匹配全边框/分割线/左语言右复制/代码块单行吸附与点击跳转；
  - `docs/standards/html-assets.md`（若新增或变更前端资源说明则同步）。
- [ ] **5.5 Phase 5 定向验证**
  - 运行：`cargo test --test web_assets` 与 `cargo test settings::service`。

---

## Phase 6：最终整体验收

- [x] `cargo fmt --check`（通过，无格式漂移）
- [x] `cargo clippy --all-targets -- -D warnings`（零 warning）
- [x] 定向全覆盖测试（`markdown_render` / `selection_copy` / `sticky` / `history_hit` / `db::usage` / `v58_usage_external_agents` / `usage_external` / `settings::service::{usage,home}` / `web_assets`）
- [x] 核查所有新增/修改代码遵守：无生产 `unwrap()`/`expect()`、测试全部在外部 `tests.rs` / `tests/`、无外部 URL、TUI 文案全英文、Web 默认英文支持中英切换、不触碰未授权 git 操作。

---

## Phase 7：实机反馈迭代、P0/P1 性能优化与 Review 修复（详见 [review.md](./review.md)）

- [x] **7.1 代码块粗外框与 3 行透明无底色吸顶**（`1b8424f`）
  - 改为 `┏━┓` / `┃ ... ┃` / `┠─┨` / `┗━┛`；3 行透明吸顶框（`Color::Reset`，单层高度 `>= 6`、双层 `>= 7`）；显式 `PartKind::Text` 守卫排除思考块与工具卡片。
- [x] **7.2 Web 首屏非阻塞并行后台同步与增量游标**（`80baec3`）
  - `SettingsService` 启动后台预热；`/api/home` 与 `/api/usage/*` 毫秒级直接读库并返回 `syncing: bool`；4 Agent `std::thread::scope` 并行扫盘；Claude 字节偏移续读、OpenCode 水位增量、Antigravity 原生库批量预取。
- [x] **7.3 Review P0-P2 缺陷逐项修复**
  - P0-1：`opencode.rs` 仅在完成态后推进水位（防跳过未完成消息）并改用绑定参数 `>= ?1`；
  - P0-2：`claude.rs` `seek` 失败回退 0 时同步重置 `last_complete_offset = 0`；
  - P1-1：`claude.rs` 无换行末行仅在 JSON 解析成功时推进偏移；
  - P1-2：`db/usage/mod.rs` 防回退 `DO UPDATE` 守卫 + 禁止将 `created_at_ms == 0` 改写为 `now_ms()`（扫描器回退文件 `mtime_ms`）；
  - P1-3：`opencode.rs` 完成态校验通过后再 `seen_msg_ids.insert`；
  - P1-4：`codex.rs` `TokenSnapshot::signature()` 补入 `cache_write_input`；
  - P1-5：`history_hit.rs` 跳转 `max_top` 按跳回后视口高度计算（不再用减去 3 行的 `view.body.height`）；
  - P1-6/P1-7/P1-8/P2-4：前端新增 `'syncing'` 状态分支、切页/错误清理 `syncPollTimer` 并切回 `#/usage` 补刷、`.usage-agent-badge` 隔离命名、`var(--hover)` 与窄屏 `.agent-group` 滚动、`Agent Stats` 选中行高亮与点击复位；
  - P2-1/P2-3：`antigravity.rs` 原生库 `busy_timeout(200ms)` + 伴生 DB 纳入游标、`usage_external/mod.rs` `RESYNC_REQUESTED` 补跑与失败更新 `LAST_SYNC`。
