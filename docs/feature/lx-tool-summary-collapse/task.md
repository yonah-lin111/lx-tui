# lx 消息列表工具调用折叠摘要（Claude Code 风格）：实施任务清单

> 状态：**已完成 Phase 1–6 实施与验证，待用户确认是否合并入 `dev`**（分支 `feat/lx-tool-summary-collapse` @ `.worktrees/lx-tool-summary-collapse`）。
> 对应设计：`docs/feature/lx-tool-summary-collapse/design.md`。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
| --- | --- | --- | --- |
| Phase 1 | 状态类型与英文文案层（`chat/cards.rs`、`chat/queries.rs`、`ui/text/agent.rs`） | 无 | 可并行 / `simple-task` |
| Phase 2 | 核心摘要模块（`history/tool_summary.rs` + `tool_summary/tests.rs`）与 `queries.rs` 扫描算法 | Phase 1 | `medium-task` |
| Phase 3 | 快照、绘制、缓存指纹接入（`snapshot/steps.rs`、`paint.rs`、`paint/legacy.rs`、`paint/thinking.rs`、`cache.rs`、`cache/signature.rs`、`anchor.rs`） | Phase 2 | `medium-task` |
| Phase 4 | 点击命中与三视图事件路由（`history/cards.rs`、`history_hit.rs`、`viewport.rs`、`subagent_page.rs`、`btw/mod.rs`、`process.rs`） | Phase 1, 3 | `medium-task` |
| Phase 5 | 新增专项测试 + 适配既有历史快照测试 + 规范文档同步 | Phase 4 | 并行（测试 + 文档） |
| Phase 6 | 精确校验与全量门禁（`cargo fmt`、`cargo clippy`、`cargo test`） | Phase 5 | 主 Agent 亲自校验 |

---

## Phase 1：状态类型拆分与英文文案基础

### T1.1 拆分 `CardTarget` / `CardSection` 守住 `chat.rs` 1000 行红线
- **目标文件**：
  - 新增 `src/app/state/lx/chat/cards.rs`（**73 行**）
  - 修改 `src/app/state/lx/chat.rs`（996 行 → **935 行**）
- **具体工作**：
  1. 将 `CardTarget`、`CardSection`、`SHELL_SLOT` 从 `src/app/state/lx/chat.rs` 迁移到 `src/app/state/lx/chat/cards.rs`，在 `chat.rs` 中 `mod cards; pub use cards::{...};`，保证全仓库路径完全兼容。
  2. 在 `CardTarget` 中新增变体（**不携带** `first_step` / `count`，点击时状态可能已被流式追加改变）：
     ```rust
     /// 工具折叠摘要组头（按消息 ID + 组内首个可折叠工具锚点键定位）。
     ToolSummary {
         message_id: String,
         anchor_call_id: String,
     },
     ```

### T1.2 摘要组展开态读写与收起清理逻辑
- **目标文件**：`src/app/state/lx/chat/queries.rs`（**364 行**）与新增 `src/app/state/lx/chat/queries/tests.rs`（**194 行**）
- **具体工作**：
  1. 新增 `pub const SUMMARY_SLOT_PREFIX: &str = "summary:";`、`pub fn summary_anchor_key(call: &ToolCallView) -> String`（空 `call_id` 回退 `format!("pos:{}", call.position)`）与 `pub fn summary_slot(anchor_call_id: &str) -> String`。
  2. 新增纯状态函数 `pub fn is_summary_collapsible_tool_name(name: &str) -> bool`（`app` 层唯一分类来源，`ui` 层委托它，避免 `app -> ui` 反向依赖）。
  3. 新增 `pub struct SummaryGroupSpan { start, end, anchor_step, anchor_call_id, expanded }` 与 `impl LxChat::scan_summary_group_in(message_index, message, start) -> Option<SummaryGroupSpan>`（扫描算法本体，见 design §3.3）。
  4. 在 `impl LxChat` 中新增：
     - `pub fn summary_is_expanded(&self, message_id: &str, anchor_key: &str) -> bool`
     - `pub fn has_summary_anchor(&self, message_id: &str, anchor_key: &str) -> bool`（三视图点击前的判空）
     - `pub fn toggle_summary_group(&mut self, message_id: &str, anchor_key: &str) -> bool`
       - 用 `find_summary_anchor_step` 校验锚点确实是**可折叠**工具（不是任意工具），否则返回 `false`；
       - 调用 `self.toggle_detail(message_id, &summary_slot(anchor_key))`；
       - 若切换后变为折叠态（`!now_expanded`），基于**当前实时** `message.steps` 重算区间：向左并入紧邻 `Reasoning` 得到 `start`、向右吸收 `Reasoning` 与可折叠工具得到 `last_tool_end`，再对 `self.thinking_toggled` 执行 `retain(|(msg_idx, step_idx, _)| !(*msg_idx == message_index && *step_idx >= start && *step_idx < last_tool_end))`（整条移除，不是置 `false`），确保组内曾手动展开的 `Thought` 随整组一起干净收起。
     - `pub fn tool_hidden_by_collapsed_summary(&self, message_id: &str, call_id: &str) -> bool`（供 `process.rs` 的 `Ctrl+O` / `Alt+↑/↓` 跳过屏幕不可见工具）。

### T1.3 新增折叠摘要英文文案常量与短语构造器
- **目标文件**：`src/ui/text/agent.rs`（**668 行**）与新增 `src/ui/text/agent/tests.rs`（**123 行**，内联测试按规范迁出）
- **具体工作**：
  1. 新增常量：
     - `pub const SUMMARY_COLLAPSED_PREFIX: &str = "» ";`（`U+00BB` + 空格）
     - `pub const SUMMARY_EXPANDED_PREFIX: &str = "« ";`（`U+00AB` + 空格）
     - `pub const SUMMARY_CLAUSE_SEP: &str = ", ";`
     - `pub const SUMMARY_ELLIPSIS: &str = "…";`
  2. 新增格式化函数（均为纯英文、单复数严格区分）：
     - `summary_thought_label(running: bool, duration_ms: i64) -> String`
       - `running` → `"thinking"`
       - `duration_ms > 0` → `format!("thought for {}", crate::ui::text::format_duration(duration_ms))`
       - 其余 → `"thought"`
     - `summary_read_label(count: usize, running: bool) -> String`（`reading`/`read` + `file`/`files`）
     - `summary_search_label(count: usize, running: bool) -> String`（`searching for`/`searched for` + `pattern`/`patterns`）
     - `summary_web_search_label(count: usize, running: bool) -> String`（运行中 `n >= 2` 为 `searching the web ({count})`）
     - `summary_shell_label(count: usize, running: bool) -> String`（`running`/`ran` + `shell command`/`shell commands`）
     - `summary_mcp_label(server: &str, count: usize, running: bool) -> String`（`calling`/`called` + `{server}` + 可选 ` {count} times`）
     - `summary_curr_time_label(count: usize, running: bool) -> String`（运行中 `n >= 2` 为 `checking time ({count})`；完成 `checked time` / `checked time {count} times`）
     - `summary_tool_label(name: &str, count: usize, running: bool) -> String`（兜底未知工具）
     - `capitalize_ascii_sentence(text: &str) -> String`（整句首个 ASCII 字母大写）
     - `group_cancelled_label(count: usize) -> String`（`"{count} cancelled"`，与既有 `group_failed_label` / `group_interrupted_label` 同风格）
  3. 主文件仅保留 `#[cfg(test)] mod tests;`，全部单测迁到 `src/ui/text/agent/tests.rs`；`:226` 附近注释统一写 `tool_summary`，避免与 `app::state::ToolSummary` 混淆。

---

## Phase 2：核心摘要模块实现

### T2.1 新建 `src/ui/main_content/lx/history/tool_summary.rs`
- **目标文件**：
  - 新增 `src/ui/main_content/lx/history/tool_summary.rs`（**387 行**）
  - 新增 `src/ui/main_content/lx/history/tool_summary/tests.rs`（**724 行**，模块级单测随模块目录拆分）
  - 修改 `src/ui/main_content/lx/history.rs`（注册 `mod tool_summary;`）
- **核心导出函数与职责**：
  1. `pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool`
     - 薄委托 `app::state::lx::chat::is_summary_collapsible_tool_name(&call.name)`（分类唯一来源在 app 层）。
  2. `pub(crate) fn scan_group(source: HistorySource<'_>, message_index: usize, message: &ChatMessageView, start: usize) -> Option<SummaryGroup>`
     - 薄包装 `LxChat::scan_summary_group_in`，把 `SummaryGroupSpan` 映射为带 `anchor_step` 的 `SummaryGroup`（算法本体见 design §3.3）。
  3. `pub(crate) fn mcp_server_name(call: &ToolCallView) -> String`
     - 优先 `ToolDetailView::Mcp(view).server`，回退 `crate::mcp::naming::split_qualified(&call.name)`，兜底 `"mcp"`；所有来源先 `single_line(.., TEXT_SAMPLE_CHARS)` 净化。
  4. `struct SummaryStats` + `collect_stats(source, message_index, first_step, count)`
     - 固定字段桶（思考/read/search/web_search/MCP 列表/shell/curr_time/其他工具列表 + failed/interrupted/cancelled），`any_running()` 汇总运行位。
  5. `fn build_segments(...) -> Vec<Segment>`（模块私有）
     - 按固定桶顺序拼装英文句子、`capitalize_ascii_sentence`、运行中追加 `…`；
     - 展开态行首加 `« `、折叠态 `» `（均 `style::muted()`）；
     - 异常计数依次追加 ` · N failed`（`style::agent_fail()`）、` · N interrupted`（`style::agent_warn()`）、` · N cancelled`（`style::muted()`）。
  6. `fn segments_char_cols(&[Segment]) -> usize`（模块私有）
     - 逐字符 `ch.width().unwrap_or(0)` 累加，与 `Grid::put_clipped` 1:1。
  7. `fn fit_single_line(segments: Vec<Segment>, width: u16) -> Vec<Segment>`（模块私有）
     - 严格单行不换行、按字符显示宽度截断并补 `…`，杜绝半个宽字符与越界。
  8. `pub(crate) fn header_cols(...) -> Option<(u16, u16)>`
     - 计算裁切后的实际显示列宽，供 `CardCols::Text` 精准命中文字区域。
  9. `pub(crate) fn draw_header(...)`
     - `width == 0` 直接返回；命中可见行时调用 `put_segments` 绘制，`*row_index += 1`。
  10. 复用 `super::paint::thinking_duration`（`paint/thinking.rs` 已提升为 `pub(crate)`），确保时长口径与独立 `Thought` 卡 100% 一致。

---

## Phase 3：快照、绘制、缓存指纹与滚动锚点接入

### T3.1 缓存槽位与指纹更新
- **目标文件**：
  - `src/ui/main_content/lx/history/cache.rs`（**686 行**）
  - `src/ui/main_content/lx/history/cache/signature.rs`（**470 行**）
- **具体工作**：
  1. `cache.rs` 新增常量：
     ```rust
     pub(crate) const SUMMARY_GROUP_SLOT_BASE: usize = (usize::MAX / 8) * 3;
     ```
  2. `cache/signature.rs`：
     - 在 `step_signature` 的 `AssistantStepView::Tool { call, .. }` 分支中，当 `tool_summary::is_collapsible_tool(call)` 时写入 `u8::from(source.chat.summary_is_expanded(&message.id, &summary_anchor_key(call)))`；
     - 在 `list_signature(..., skip_streaming_tail: true)` 尾部的流式消息快速路径里，遍历 `detail_expanded`，把该消息内 `expanded == true` 且以 `SUMMARY_SLOT_PREFIX` 开头的槽写入轻量哈希，保证流式期间点击展开/收起绝不被离屏节流误挡；
     - 新增 `pub(crate) fn tool_summary_header_signature(source, message_index, message, first_step, count, expanded) -> u64`，哈希范围、展开位、组内各 `Reasoning` 流式态与终态起止时间戳（哨兵统一 `unwrap_or(-1)`）、各 `Tool` 的 `call_id`/`name`/`effective_status`/MCP server 名。

### T3.2 块来源、绘制分派与滚动锚点
- **目标文件**：
  - `src/ui/main_content/lx/history/paint.rs`（**903 行**）
  - `src/ui/main_content/lx/history/paint/legacy.rs`（**188 行**）
  - `src/ui/main_content/lx/history/paint/thinking.rs`（**140 行**）
  - `src/ui/main_content/lx/history/anchor.rs`（**271 行**）
- **具体工作**：
  1. `paint.rs`：`BlockSource` 新增：
     ```rust
     ToolSummaryHeader {
         message_index: usize,
         first_step: usize,
         anchor_step: usize, // 组内首个可折叠工具下标，稳定锚点身份
         count: usize,
         expanded: bool,
     },
     ```
  2. `paint/legacy.rs`：`draw_legacy` 新增 `BlockSource::ToolSummaryHeader` 分支，调用 `super::super::tool_summary::draw_header(...)`。
  3. `paint/thinking.rs`：`thinking_duration` 改为 `pub(crate)` 并由 `paint.rs` 重导出，供 `tool_summary` 复用。
  4. `anchor.rs`：提取 `same_anchor_source(left: BlockSource, right: BlockSource) -> bool`，对 `ToolSummaryHeader` 按 `(message_index, anchor_step)` 匹配（忽略 `first_step` / `count` / `expanded` 变化），确保展开/收起、前导 `Thought` 进出组或流式追加步骤时视口锚定在摘要组首行不跳动。

### T3.3 快照步骤构建器接入（双层嵌套）
- **目标文件**：`src/ui/main_content/lx/history/snapshot/steps.rs`（**407 行**）
- **具体工作**：
  1. 将原单步/同名组循环抽出为辅助方法 `emit_one_or_same_tool_group(..., range_end: usize, has_previous: &mut bool, blocks: &mut Vec<SnapBlock>) -> usize` 与 `emit_step_range(..., start: usize, end: usize, spacer_before_first: bool, blocks: &mut Vec<SnapBlock>)`，同时为 `tool_group_range` 增加 `range_end` 上界参数。
  2. 新增 `emit_summary_header(...)`：构建 `SUMMARY_GROUP_SLOT_BASE.saturating_sub(first_step)` 的 1 行块（`BlockSource::ToolSummaryHeader` 带上 `anchor_step`），并登记 `CardKind::ToolSummary { message_id, anchor_call_id, expanded }` + `CardCols::Text(vec![Some(cols)])`。
  3. 在 `steps()` 主循环中优先调用 `tool_summary::scan_group`：
     - 命中且 `!group.expanded`：只发 1 行 `ToolSummaryHeader`；
     - 命中且 `group.expanded`：发 1 行 `ToolSummaryHeader`，紧接调用 `emit_step_range(group.start, group.end, false, blocks)`（首块不额外插 spacer，复用现有 `Thought`、单卡、同名合并组）。

---

## Phase 4：点击命中与三视图事件路由

### T4.1 点击区域类型与映射
- **目标文件**：
  - `src/ui/main_content/lx/history/cards.rs`（**150 行**）
  - `src/ui/main_content/lx/history_hit.rs`（**798 行**）
- **具体工作**：
  1. `cards.rs`：`CardKind` 新增 `ToolSummary { message_id: String, anchor_call_id: String, expanded: bool }`（**不携带** `first_step` / `count`）。
  2. `history_hit.rs`：`target_of` 补齐 `CardKind::ToolSummary => CardTarget::ToolSummary { message_id, anchor_call_id }`。

### T4.2 三视图点击处理接入
- **目标文件**：
  - `src/app/update/chat/viewport.rs`（**858 行**，主对话 `toggle_lx_card`）
  - `src/app/update/chat/subagent_page.rs`（**432 行**，Subagent 详情页 `toggle_agent_card`）
  - `src/app/update/chat/btw/mod.rs`（**755 行**，BTW 面板 `toggle_btw_card`）
  - `src/app/update/chat/process.rs`（**782 行**，`Ctrl+O` / `Alt+↑/↓` 与隐藏工具过滤）
- **具体工作**：
  1. **主对话**：`has_summary_anchor` 判空 → `pin_lx_viewport(state, pane)` → `target.lx.chat.toggle_summary_group(&message_id, &anchor_call_id)`。
  2. **Subagent 详情页**：`ToolSummary` 分支返回 `run.chat.toggle_summary_group(...)`，收尾统一走 `if changed { ... }`：`if run.follow && run.visible > 0 && run.total_rows > 0 { ...; run.follow = false; }` + `run.rows_dirty = true` + `clear_lx_selection_for(state, pane)`。
  3. **BTW 面板**：同上——`follow` 解除移入 `if changed` 内部并带 `thread.follow && thread.visible > 0 && thread.total_rows > 0` 守卫 + `thread.rows_dirty = true` + `clear_lx_selection_for(state, pane)`。
  4. **`Ctrl+O` / `Alt+↑/↓`**：`expandable_cards(chat)` 过滤 `tool_hidden_by_collapsed_summary`；`open_task_for_selected_tool` 丢弃指向隐藏工具的陈旧 `selected_tool`，避免静默切换不可见卡片或空转。
  5. 检查所有其他 `match` `CardTarget` 的位置（`src/event/mouse/press/lx.rs`、`src/ui/main_content/lx/selection.rs` 等），确认 `ToolSummary` 走标准「按下记录 `lx_card_press` → 松开无拖选才触发 toggle」路径，拖拽选中文字时绝不误触折叠。

---

## Phase 5：测试建设、存量测试适配与文档同步

### T5.1 新增专项测试套件
- **目标文件（全部已落地）**：
  - `src/ui/main_content/lx/history/tests/tool_summary.rs`（**1374 行**，场景级，21 测试）
  - `src/ui/main_content/lx/history/tool_summary/tests.rs`（**724 行**，模块级）
  - `src/app/state/lx/chat/queries/tests.rs`（**194 行**）
  - `src/event/tests/lx_tool_summary.rs`（**1277 行**，事件级，10 测试）
  - `src/ui/text/agent/tests.rs`（**123 行**）
  - `src/app/update/chat/tests/process_cards.rs`、`src/app/update/chat/btw/tests.rs`
- **测试覆盖矩阵**：
  1. **分类与门槛**：
     - 单个 `exec_command` / `read` / `search` / `web_search` / `mcp` / `curr_time` / 未知工具均默认折叠为 1 行无方块纯文本；
     - 独立 `Thought`（前后无工具或前后为 `Text`/`edit`）不折叠；
     - `edit` / `write` / `ask` / `update_plan` / 全部子 agent 工具不折叠且打断前后摘要组；
     - 助手正文打断前后摘要组。
  2. **跨类型合并与思考吸收**：
     - `[Thought(320ms), exec_command, Thought(581ms), exec_command]` → `Thought for 901ms, ran 2 shell commands`；
     - `[mcp(codebase-memory-mcp), exec_command]` → `Called codebase-memory-mcp, ran 1 shell command`；
     - 多 MCP server 保序聚合：`[codegraph, codebase-memory-mcp, codegraph]` → `Called codegraph 2 times, called codebase-memory-mcp`；
     - `exec_command` + `write_stdin` 同组展开；MCP resources 端到端合并；同消息多摘要组互不干扰；
     - 尾随 `Thought`（位于末工具之后、正文之前）不被倒吸；
     - 折叠态下，已被用户手动展开的前导 `Thought` 留在组外，不吞掉正在读的思考。
  3. **时态与异常语义色**：
     - 运行中显示进行时 + `…`（`Running 1 shell command…`、`Thinking, reading 2 files…`；`checking time (2)`、`searching the web (2)`）；
     - 完成后平滑切为过去时；
     - 失败/中断/取消行尾分别追加 `· N failed`（红）、`· N interrupted`（黄）、`· N cancelled`（dim），且不误将命令非零退出码标成失败；
     - 后台进程终态 `TimedOut` / `Interrupted` / `Failed` 正确计入异常后缀。
  4. **展开/收起对称性与嵌套复用**：
     - 点击摘要行文字命中 `CardTarget::ToolSummary`，行尾空白（含 `» ` / `« ` 前缀列之外的空白）不命中；
     - 展开后顶部显示 `« <summary>`，下方紧接原有 `Thought` / 单工具卡 / 连续同名 `■ Read · 3 calls` 合并组，内部卡片点击面仍完整可用；
     - 展开后在组内点开某条 `Thought`，再点 `«` 顶行收起，整组干净收起回 `» ` 1 行且不再残留展开的 `Thought`。
  5. **宽度、缓存、锚点与三视图一致**：
     - `width == 0`、`width == 1`、`width == 12` 及含宽字符 server 名时单行截断不越界不 panic；窄宽展开态 `« ...` 正确截断；
     - 切换展开态使 `PaneCache` 快照失效并重建，而 `loading_frame` / `hover` 变化不使摘要块失效；`tool_summary_header_signature` 变更与 `skip_streaming_tail` 展开→收起缓存复位；
     - `HistoryAnchor` 在多屏非跟随态（`total_rows > visible + 1 && !follow`）展开/收起时稳定锚定在摘要头行；
     - 主对话（`toggle_lx_card`）、Subagent（`toggle_agent_card`）、BTW（`toggle_btw_card`）三处点击均生效且互不干扰；
     - `[edit, search]` / `[edit, read]` 顺序下 `Ctrl+O` / `Alt+↑/↓` 跳过折叠隐藏工具。

### T5.2 适配既有历史快照测试
- 逐一检查并适配以下受默认折叠影响的历史级测试（工具渲染层单测不动）：
  - `src/ui/main_content/lx/history/tests/tool_grouping.rs`
  - `src/ui/main_content/lx/history/tests/tool_geometry.rs`
  - `src/ui/main_content/lx/history/tests/cards.rs`
  - `src/ui/main_content/lx/history/tests/transcript.rs`
  - `src/ui/main_content/lx/history/tests/text_hit.rs`
  - `src/ui/main_content/lx/history/cache/tests.rs`
  - `src/ui/main_content/lx/tests/open_entry.rs`（`Ctrl+O` 入口）
  - `src/ui/main_content/lx/task/tests/btw_list.rs`（BTW 列表点击）
  - `src/app/update/chat/tests/process_cards.rs`（可展开卡片导航）
- 适配原则：涉及验证「展开后的工具卡片/同名合并组」的用例，先调用 `toggle_summary_group` 展开该组再断言原有行为，不删除有效断言。

### T5.3 同步项目规范文档（已完成）
- `docs/standards/lx-message-block-display.md`：新增 §3.5「工具折叠摘要组（Tool Summary Collapse）」，补充 `» ` / `« ` 2 列左槽位例外、纳入/排除范围与交互口径。
- `docs/standards/project-directory-structure.md`：登记 `history/tool_summary.rs` 与 `app/state/lx/chat/cards.rs` 两个新模块。

---

## Phase 6：验证与验收标准

### 6.1 自动化验证命令
```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test ui::main_content::lx::history
cargo test app::update::chat
cargo test
```

### 6.2 静态红线检查
- 检查所有改动与新增生产文件行数 **≤ 1000 行**（重点确认 `src/app/state/lx/chat.rs`、`paint.rs`、`snapshot.rs`）。
- 确认生产代码零 `unwrap()` / `expect()`、零 `println!` / `eprintln!`、零中文文案泄漏到 UI。
- 确认 `git status` 未意外修改无关文件或数据库迁移。

### 6.3 人工验收清单（实施后由用户运行 `cargo run` 确认）
1. 主对话里连续执行 `Thought` + `Run command` + `Read` + `MCP` 时，实时显示单行进行时摘要（`» Thought for 1s, read 2 files, called codebase-memory-mcp, running 2 shell commands…`），完成后切为过去时压暗单行。
2. 中间穿插的 `Edit` / `Write` / `Ask` / `Plan` / 子 agent 卡片与助手正文正常直接展开，不被折叠。
3. 失败/中断调用在摘要行尾部标红/标黄（`· 1 failed` / `· 1 interrupted`），点击摘要行文字原地展开看到完整报错与原有卡片，再点顶行 `« ...` 收回为 `» ...` 1 行。
4. 在 `/tasks` 的 Subagent 详情页和 BTW 面板中效果一致，点击展开/收起不跳动视口，拖选复制文字不误触折叠；`Ctrl+O` / `Alt+↑/↓` 的原有语义不变，且不会选中被折叠摘要隐藏的工具卡。

---

## Review Fix Record（对照 `review.md`）

`review.md` 提出的 **P1-1 ~ P1-5、P2-1 ~ P2-3、P3-1 ~ P3-4** 已全部修复并回归，具体落点：

| 编号 | 结论 | 落点 |
| --- | --- | --- |
| P1-1 | `effective_status` 后台进程终态失败映射 | `tool/group.rs::process_effective_status`：`TimedOut \| Failed => Failed`、`Interrupted => Interrupted`，非零退出仍回落 `call.status` |
| P1-2 | `Ctrl+O` / `Alt+↑/↓` 跳过折叠隐藏工具 | `queries.rs::tool_hidden_by_collapsed_summary` + `process.rs::expandable_cards` / `open_task_for_selected_tool` |
| P1-3 | BTW/Subagent 误解除 `follow` | `btw/mod.rs` 与 `subagent_page.rs`：`follow` 置位移入 `if changed`，并加 `visible > 0 && total_rows > 0` 守卫与 `clear_lx_selection_for` |
| P1-4 | 旧展开符号 `▾` 残留 | `docs/standards/lx-message-block-display.md` 与 `history/cards.rs` 注释统一为 `« ` |
| P1-5 | 三份文档与实现滞后 | 本次同步 `design.md` / `task.md`（本表即其一），`verification.md` 另有记录 |
| P2-1 | `(first_step, count)` 冻结区间漏清 `thinking_toggled` | `Cards`/`CardTarget` 仅存 `message_id` + `anchor_call_id`；`toggle_summary_group` 用实时 `steps` 重算区间后 `retain`，并校验锚点可折叠 |
| P2-2 | `anchor.rs` 按 `first_step` 匹配失配导致跳行 | `BlockSource::ToolSummaryHeader` 增 `anchor_step`，`same_anchor_source` 按 `(message_index, anchor_step)` 匹配 |
| P2-3 | 测试覆盖缺口 | 多屏锚点、后台进程终态、隐藏工具 `Ctrl+O`、块级缓存失效、`v03` 复制正文等用例已补齐（见 T5.1） |
| P3-1 | 单行净化与列宽口径分歧 | `mcp_server_name` / 未知工具名统一 `single_line(.., TEXT_SAMPLE_CHARS)`；列宽统一逐字符 `ch.width()`（`segments_char_cols`） |
| P3-2 | 时间戳哨兵不一致 & 空 `call_id` 兜底 | `tool_summary_header_signature` 统一 `unwrap_or(-1)`；新增 `summary_anchor_key` 空 `call_id` 回退 `pos:<position>` |
| P3-3 | `ui/text/agent.rs` 内联测试 | 迁至 `src/ui/text/agent/tests.rs`，注释改为 `tool_summary` |
| P3-4 | 规范杂项与双组吸并取舍 | `lx-message-block-display.md` 细节修正；`build_segments` / `fit_single_line` 收窄为模块私有 `fn`；design.md §3.2 补记双组吸并边界取舍 |
