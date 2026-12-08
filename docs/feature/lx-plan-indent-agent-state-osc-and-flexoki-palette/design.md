# `lx` Plan 工具悬挂缩进、后台面板左侧 Agent 状态同步（`OSC 777;lx-state`）与 H1-Soft（Crisp Slate + 柔化步骤色）色板设计文档

> 状态：**已完成 Phase 1–7 全部实现、Code Review 修复（P0–P3 全部清零）与验证，并已合并至 `dev`（合并提交 `66994de1`，已移除工作区、分支及隔离开发库）**
> 关联文档：[task.md](task.md) · [review.md](review.md) · [verification.md](verification.md)
> 桌面交互配色预览：`/Users/yonah/Desktop/lx-body-palette-preview.html` · `/Users/yonah/Desktop/lx-step-palette-preview.html` · `/Users/yonah/Desktop/lx-holistic-palette-preview.html`
> 目标目录：`docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/`
> 涉及模块：`src/ui/main_content/lx/` · `src/ui/markdown_render/` · `src/ui/style/` · `src/event/` · `src/terminal/` · `src/app/` · `src/ui/left_panel/`

---

## 1. 背景与源码级根因分析

### 1.1 问题一：`Plan`（`update_plan`）工具卡片长步骤折行缺少悬挂缩进与词边界折行

- **现象**：长步骤折行后续行直接顶到 `TREE_PAD`（第 5 列 `[` 下方），而非对齐步骤正文首列（第 9 列），且英文词在行尾被硬劈（如 `E` / `sc`）。
- **源码根因**：`src/ui/main_content/lx/history/tool/plan.rs` 原实现将所有步骤构造为单逻辑行直接交给 `tree::layout` → `header::wrap_spans` 按列硬切，无首行/续行悬挂缩进，也无词边界与中文避头点（Kinsoku）保护。
- **目标**：
  - 保留 `[x] ` / `[>] ` / `[ ] ` 在树干 5 列之后的起始位置不变；
  - 当 `body_width >= 8`（`MARKER_COLS(4) + MIN_HANG_BODY_WIDTH(4)`）时，续行额外缩进 4 列与正文首字对齐（总前缀 9 列），支持中英文词边界软折行、中文避头点（`、` `，` `。` `）` 等不落行首）及零宽/ZWJ 组合符顺延；极窄屏（`body_width < 8`）安全降级；
  - 单卡 `plan::rows` / `plan::draw` 与 `GroupMode::Snapshot`（`snapshot/steps.rs` → `tool::body_rows` → `group::body_tree_rows` → `plan::rows` / `plan::draw_body`）行数与绘制严格一致。

### 1.2 问题二：主 Agent 工作时打开后台管理面板，左侧 `Agents` 条目「工作中」状态消失

- **现象**：主 Agent 运行中打开后台管理面板（`Processes / Agents / External / Btw`）后，左侧 `Agents` 状态圆点从绿实心 `●` 掉回暗灰空心 `○`，关闭面板才恢复。
- **源码根因**：
  - 外层 `lx-tui` 仅靠抓取子终端底部 24 行可见字符（`Tail::lx_working()`）猜测嵌套 `lx` 是否工作；打开 `TaskPage` 后主对话、`chat_bar` 加载行与 `status` 底栏均被隐藏/替换，导致抓屏误判为 `Idle`，同时触发虚假 `Working → Idle` git 刷新并让后台标签页停止轮询。
- **目标**：
  - 新增 `OSC 777;lx-state;<working|blocked|idle|none>` 权威带外通道（与 `lx-rc` / `lx-session` / `lx-cwd` 同源，抽离至 `src/event/standalone_osc.rs`）；
  - 将 `Lx::agent_state()` 独立抽离至 `src/app/state/lx/status.rs` 并补全全部活跃/阻塞口径（`background_tasks`、`btw.has_active_work()`、`detail_rewind`、`web_report`、`any_detail_compacting()`、`hooks.has_visible_live_runs()`、`blocked_subagents`）；
  - 外层 `Terminal::feed` 解析与退屏清理、`feed_pane` 即时更新（含 `Some(None)` 回退仲裁与 `Working → Idle` 时间戳刷新）、`poll_active_agents_with_tracker` 优先采信与旧二进制抓屏回退、非激活标签页对全部存活/阻塞已识别窗格持续轮询。

### 1.3 问题三：`lx` 消息列表正文与步骤渲染文字刺眼 / 配色层级演进

- **源码根因**：原 `ui::markdown_render` 与工具/用户消息正文普遍直接用 `style::text()`（暗色终端下为纯白 `#ffffff`，眩光刺眼），步骤标记与 `◆` 系统事件则使用高饱和 256 色霓虹（`Indexed 42 / 208 / 218 / 222`）与 ANSI `Cyan` / `Red` / `Yellow`。
- **迭代演进与终版定案**：
  1. 初版预览选定 Flexoki Dark V2 正文（`#cecdc3`）+ S1 同源步骤色；
  2. 实机目视全工具 + Hook 会话（`sess-18ef30ff2d520d18-0`）后，用户指出 Flexoki V2 + S1 整体偏暗发闷、缺少视觉主次（「感觉全部内容都不重要」）；
  3. 经一体化三层层级预览（`/Users/yonah/Desktop/lx-holistic-palette-preview.html`）对比 H1 与 H5 后，最终定版为 **H1-Soft（`crisp_slate` 12 枚清透冷银白阅读色板 + 8 枚柔化低眩光步骤/系统/错误色，`sysBold = true`）**，同时保持全局 `style::text()`、`style::accent()` 与编辑器 `markdown_*` ANSI 色板 100% 独立。

---

## 2. 已确认的设计边界（Grill Me & 实机验收决策记录）

| 序号 | 所属域 | 决策项 | 最终结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | `Plan` 工具卡片 | 缩进与折行策略 | 保留 `[x] ` / `[>] ` / `[ ] ` 在树干 5 列后；超宽折行续行额外缩进 4 列（第 9 列）+ 词边界软折行 + 中文避头点（Kinsoku）+ 零宽/ZWJ 组合符保护；`body_width < 8` 安全降级 | `rows == draw == Snapshot` 在全部宽度严格相等；单分片宽 ≤ `text_width`，不触发二次无悬挂折行 |
| Q2 | 左侧 `Agents` 状态 | 修复架构 | 新增 `OSC 777;lx-state;<working\|blocked\|idle\|none>` 权威通道，优先采信，未收到过时兼容回退抓屏；退出/切 Agent/离屏自动清理并向 `feed_pane` 投递 `Some(None)` | 非激活标签页保留对 `Blocked` 及存活已识别窗格轮询；`Working → Idle` 刷新 `agent_last_working_at` |
| Q3 | `Lx::agent_state()` | 状态真源口径 | 对齐 `has_streaming_lx`：纳入 `background_tasks`、`btw.has_active_work()`、`detail_rewind`、`web_report`、`any_detail_compacting()`、`hooks.has_visible_live_runs()`（→ `Working`）与 `blocked_subagents`（→ `Blocked`）；保留 `!main_stopped && agents.running_count() > 0` | 拆离至 `src/app/state/lx/status.rs`，确保 `lx.rs` 远低于 1000 行红线 |
| Q4–Q6 | `lx` 整体色板 | 阅读与步骤/系统色定版 | **H1-Soft（`crisp_slate` + 柔化步骤色，`sysBold = true`）**：12 枚阅读 RGB 与 8 枚步骤/状态 RGB 100% 不相交；同步正文圆点、用户/置顶行正文、全部 `lx` 工具卡与通知正文至 `md_read_body()`（`#dce2ec`）；`◆` 系统事件及 `→` 独立走 `chat_system_event()`（`#5ca8cc + BOLD`） | 不改全局 `style::text()`、`style::accent()` 与编辑器 `markdown_*`；粗体/引用块嵌套超链接严格保留 `#60a5fa` |

---

## 3. 总体架构、模块影响面与 1000 行红线实测审计

经 `wc -l` 实测，本分支相对 `dev` 修改/新增的全部 **44 个生产 `.rs` 文件** 均严格 `<= 1000` 行，两套 PTY E2E 集成测试文件均 `<= 1500` 行：

| 域 / 文件路径 | 实测行数 | 核心职责与红线管控 |
|---|---:|---|
| **Domain 1：`Plan` 卡片** | | |
| `src/ui/main_content/lx/history/tool/plan.rs` | 678 | `wrap_step_text`（4 列悬挂缩进 + 词边界 + 中文避头点 + 零宽/ZWJ 保护）、`nodes(view, width)`、`rows` / `draw` / `draw_body` 统一口径、待办步骤使用 `md_read_body()` |
| **Domain 2：`OSC 777;lx-state` 与 `Lx::agent_state()`** | | |
| `src/app/state/lx/status.rs` *(新增)* | 102 | 从 `lx.rs` 抽离 `Lx::agent_state()` 及只读状态查询，补全 `web_report` / `any_detail_compacting` / `hooks` / `background_tasks` / `btw` / `detail_rewind` / `blocked_subagents` |
| `src/app/state/lx.rs` | 910 | 注册 `mod status;`，较原 998 行净降 88 行 |
| `src/app/state/lx/btw.rs` | 456 | 新增 `LxBtw::has_active_work()` |
| `src/event/standalone_osc.rs` *(新增)* | 245 | 从 `standalone.rs` 抽离全部 `OSC 777` 通道（`lx-rc`/`lx-session`/`lx-cwd`/`lx-state`），统一以 `state.nested_in_tui` 门控 |
| `src/event/standalone.rs` | 786 | 委托 `standalone_osc` 并在主循环与退出清理接入 `sync_state_osc` / `reset_state_osc`（较原 969 行净降 183 行） |
| `src/event/mod.rs` / `src/event/session.rs` | 859 / 771 | 注册 `standalone_osc`；`polled_pane_snapshot` 优先采信 `lx_agent_state()`；`should_poll_inactive_pane` 覆盖 `Blocked` 与存活已识别 Agent 窗格 |
| `src/terminal/mod.rs` | 736 | `ClearWatcher` 解析 `OSC 777;lx-state`；同帧 `!ALT_SCREEN` 清理时保留 `Some(None)` 更新通知 |
| `src/app/update/pane/runtime.rs` | 463 | `feed_pane` 即时消费 `Some(Some(s))` 与 `Some(None)` 回退仲裁、刷新 `Working → Idle` `agent_last_working_at`；切离/退出清空 `lx_agent_state` |
| **Domain 3：`H1-Soft` 色板与渲染迁移** | | |
| `src/ui/style/markdown.rs` | 507 | `mod crisp_slate`（12 枚 H1 阅读 RGB）、新增 `md_read_body()`，编辑器 `markdown_*` 零改动 |
| `src/ui/style/lx.rs` / `src/ui/style.rs` | 599 / 475 | 8 枚柔化步骤/系统/状态色、新增 `chat_system_event()`（`#5ca8cc + BOLD`）、`chat_user_prefix_with(bg)`、`chat_user_text_with(bg)`；`text()` 与 `accent()` 零改动 |
| `src/ui/markdown_render/`（5 个生产文件） | 511–991 | 全面切换阅读正文至 `md_read_body()`；`inline.rs` 修复引用 `patch_base`、嵌套强调与**粗体/引用嵌套超链接**样式合成（`diagram/mod.rs` 991 行，零越线） |
| `src/ui/main_content/lx/`（`history.rs`、`paint.rs`、`sticky.rs`、`notice.rs`、8 类 `◆` 系统事件卡与全部工具卡，25 个生产文件） | 39–972 | 8 类 `◆` 系统事件及 `→` 迁至 `chat_system_event()`；用户/置顶行与全部工具卡/通知正文迁至 `md_read_body()`；附件树连接符迁至 `chat_notice_connector()` |
| **新建 / 更新的集成测试（≤ 1500 行）** | | |
| `tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs` | 1463 | 全新 5 项 PTY / 子进程 / `TestBackend` 端到端验证套件（V4–V8） |
| `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs` | 1483 | 同步 H1-Soft 红黄状态色匹配并压回 `<= 1500` 行红线内 |

---

## 4. 详细设计

### 4.1 域一：`Plan` 悬挂缩进、词边界软折行与避头点保护（`src/ui/main_content/lx/history/tool/plan.rs`）

- 常量：`MARKER_COLS = 4`（`"[x] "` / `"[>] "` / `"[ ] "`）、`MIN_HANG_BODY_WIDTH = 4`；
- 宽度计算：`body_width = tree::content_width(width)`，`can_hang = body_width >= 8`，`text_width = body_width.saturating_sub(4).max(1)`；
- `wrap_step_text(text, max_width)`：
  1. 使用 `char_indices().peekable()` 扫描，按 `ch.width().unwrap_or(0)` 累计显示宽；
  2. ASCII 空白、CJK 宽字符与中文句读后记录合法断点，但若**下一字符**属于 `is_cjk_closing_punct`（`、` `，` `。` `；` `：` `？` `！` `）` `】` `》` `」` `』` 等），则不在此处记录断点，防止中文收尾标点落于续行行首；
  3. 遇到零宽组合符/ZWJ（`w == 0` 且非空白/非左括号）时保留与前导基字符的连接，若存在紧邻断点则顺延至簇尾，避免拆断组合记号或 ZWJ 表情；
  4. 单分片总宽恒 `<= text_width`，拼回 4 列前缀后恒 `<= body_width`，经 `tree::layout` → `wrap_spans` 1:1 透传不触发无悬挂二次折行；
  5. `rows`、`draw`、`draw_body` 全部传入一致宽度，`GroupMode::Snapshot` 经 `snapshot/steps.rs` → `tool::body_rows` → `group::body_tree_rows` → `plan::rows` 复用同一行数计算。

### 4.2 域二：`OSC 777;lx-state` 与 `Lx::agent_state()` 全链路设计

- **发送侧（`src/event/standalone_osc.rs`）**：
  - 统一由 `state.nested_in_tui` 门控全部 4 条 `OSC 777` 通道（`lx-rc` / `lx-session` / `lx-cwd` / `lx-state`）；
  - `sync_state_osc` 仅在 `Lx::agent_state()` 状态真实变化时发射 `\x1b]777;lx-state;<working|blocked|idle>\x07`，退出时由 `reset_state_osc` 发射 `none`。
- **状态真源（`src/app/state/lx/status.rs`）**：
  - `Blocked`：`has_pending_ask() || !approvals.is_empty() || agents.blocked_count() > 0 || chat.status.blocked_subagents > 0`；
  - `Working`：`request_busy || idle_streaming || loading_session || has_running_shell() || compact.is_running() || recap.pending.is_some() || rewind.is_executing() || detail_rewind.is_executing() || background_tasks > 0 || btw.has_active_work() || web_report.is_some() || any_detail_compacting() || hooks.has_visible_live_runs() || (!main_stopped && agents.running_count() > 0) || external_agents.running_count() > 0`；
  - 其余为 `Idle`。
- **接收、回退与清理（`src/terminal/mod.rs`、`src/app/update/pane/runtime.rs`、`src/event/session.rs`）**：
  - `ClearWatcher::osc_dispatch` 解析 `working|blocked|idle|none`（忽略未知值）；`Terminal::feed` 离开 `ALT_SCREEN` 时清零 `lx_agent_state`，并在此前持有状态或本帧收到更新时保留 `lx_agent_state_update = Some(None)`，避免与 `tui.restore()` 同帧抵消；
  - `feed_pane` 消费 `Some(Some(next))` 即时同步 `pane.agent.state`，消费 `Some(None)` 时立即回退 `arbitrate_state` 重算，且在处于 `Working` 或从 `Working` 离开时刷新 `state.agent_last_working_at`；
  - `poll_active_agents_with_tracker` 对 `AgentKind::Lx` 优先采信 `terminal.lx_agent_state()`（无 OSC 时兼容回退抓屏），`should_poll_inactive_pane` 覆盖 `restoring_agent.is_some() || pane.agent.is_some() || terminal.lx_agent_state().is_some()`，保证后台 `Blocked` / 存活窗格退出时及时清理。

### 4.3 域三：H1-Soft（`crisp_slate` 阅读 + 柔化步骤/系统/错误色）色板设计

#### 4.3.1 终版 20 色完整映射表（12 阅读 + 8 步骤/状态，100% 不相交）

| 分组 | 语义函数（`ui::style`） | 终版色值（H1-Soft） | 修饰符 |
|---|---|---|---|
| **阅读 12 色（`mod crisp_slate`）** | `md_read_body()` / `md_read_code_block()` | `#dce2ec` (`0xdc, 0xe2, 0xec`) | 无 |
| | `md_read_strong()` / `md_read_strong_emphasis()` | `#f5f8fc` (`0xf5, 0xf8, 0xfc`) | `BOLD`（/`ITALIC`） |
| | `md_read_emphasis()` / `md_read_strikethrough()` | `#dce2ec` | `ITALIC` / `CROSSED_OUT` |
| | `md_read_heading_level(_)` / `code_type()` | `#c4b5fd` (`0xc4, 0xb5, 0xfd`) | 标题 `BOLD \| UNDERLINED` |
| | `md_read_inline_code()` / `code_number()` | `#7cc4fa` (`0x7c, 0xc4, 0xfa`) | 无（透明底） |
| | `md_read_link_text()` / `md_read_url()` / `md_read_bullet()` / `md_read_ordered()` | `#60a5fa` (`0x60, 0xa5, 0xfa`) | 链接 `UNDERLINED` |
| | `code_keyword()` | `#f4727c` (`0xf4, 0x72, 0x7c`) | 无 |
| | `code_string()` | `#7dd3c0` (`0x7d, 0xd3, 0xc0`) | 无 |
| | `code_comment()` | `#78849a` (`0x78, 0x84, 0x9a`) | 无 |
| | `md_read_quote()` | `#9aa6ba` (`0x9a, 0xa6, 0xba`) | 无 |
| | `md_read_marker()` / `md_read_rule()` / `md_read_image()` | `#5c667a` (`0x5c, 0x66, 0x7a`) | 无 |
| | `md_read_task_done()` / `md_read_task_open()` | `#4ade80` / `#f5c542` | 无 |
| **步骤与状态 8 色（`style/lx.rs` & `style.rs`）** | `chat_step_mark_done()` / `chat_tool_verb()` / `agent_ok()` | `#56b88e` (`0x56, 0xb8, 0x8e`) | `agent_ok` `BOLD` |
| | `chat_step_mark_alive()` / `chat_tool_verb_running()` | `#de8f54` (`0xde, 0x8f, 0x54`) | 标记 `BOLD` |
| | `chat_tool_param()` | `#dfc17a` (`0xdf, 0xc1, 0x7a`) | 无 |
| | `chat_step_*_thinking(true / false)` | `#d48aa8` / `#a6748a` | 运行标记 `BOLD` |
| | `chat_system_event()` / `chat_user_prefix_with(bg)` | `#5ca8cc` (`0x5c, 0xa8, 0xcc`) | `BOLD`（前缀叠 `bg`） |
| | `agent_fail()` / `agent_warn()` | `#d96b6b` / `#deb052` | `BOLD` |

#### 4.3.2 `inline.rs` 样式合成不变量（引用块 + 嵌套强调 + 嵌套超链接）

- `push_nested_spans`：
  ```rust
  let merged = if child.style == body {
      outer_style
  } else if child.style == style::md_read_inline_code() {
      child.style
  } else if child.style.fg == body.fg {
      child.style.patch(outer_style)
  } else {
      child.style.add_modifier(outer_style.add_modifier)
  };
  ```
- `build_spans_and_links`（引用块 `patch_base = Some(md_read_quote())`）：
  - 当 `span.style.fg == body_fg || span.style.fg == strong_fg` 时执行 `base.add_modifier(span.style.add_modifier)`，保留 `#9aa6ba` 引用基色；
  - 其余语义前景色（行内代码 `#7cc4fa`、链接 `#60a5fa`——含 `> **bold [link](...)**`）走 `base.patch(span.style)` 完整保留。

---

## 5. 测试策略与验证标准

- **单元测试**：
  - `Plan`：`wrap_step_text_handles_empty_whitespace_cjk_and_overwide_tokens`、`wrap_step_text_respects_cjk_kinsoku_closing_punctuation`、`wrap_step_text_preserves_zero_width_combining_and_zwj_clusters`、`wrapped_step_indents_continuations_to_text_column_and_avoids_word_split`、`narrow_width_falls_back_cleanly_and_rows_equal_draw`、`pending_step_uses_crisp_slate_body_color`、`plan_long_step_uses_hanging_indent_and_preserves_word_boundaries`、`plan_snapshot_group_also_applies_hanging_indent_and_matches_rows`；
  - `OSC 777;lx-state` & `Lx::agent_state()`：`terminal::tests`、`event::standalone_osc::tests`、`event::session::tests`、`app::update::pane::runtime_tests`、`app::state::lx::tests`、`ui::left_panel::tests::agents_lifecycle`；
  - `H1-Soft` 色板与渲染：`ui::style::tests`（`markdown_palette_is_crisp_slate_truecolor`、`markdown_palette_is_disjoint_from_chat_steps`、`editor_palette_stays_ansi_and_independent_from_reading`、`step_roles_use_distinct_colors`）、`ui::markdown_render::tests`（含引用、嵌套强调与粗体/引用嵌套超链接）、`ui::main_content::lx` 全套卡片测试。
- **全新 PTY / 子进程端到端验证**：`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`（V4–V8，5/5 通过）与 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`（8/8 通过）。
- **静态校验**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`CARGO_INCREMENTAL=0 cargo build --bin lx --bin lxc`。
