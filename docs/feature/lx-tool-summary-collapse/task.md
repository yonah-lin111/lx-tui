# lx 消息列表工具调用折叠摘要（Claude Code 风格）：实施任务清单

> 状态：**已完成 Phase 1–6 实施与验证，待用户确认是否合并入 `dev`**（分支 `feat/lx-tool-summary-collapse` @ `.worktrees/lx-tool-summary-collapse`）。
> 对应设计：`docs/feature/lx-tool-summary-collapse/design.md`。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
| --- | --- | --- | --- |
| Phase 1 | 状态类型与英文文案层（`chat/cards.rs`、`chat/queries.rs`、`ui/text/agent.rs`） | 无 | 可并行 / `simple-task` |
| Phase 2 | 核心摘要模块（`history/tool_summary.rs`）与槽位/锚点基础设施 | Phase 1 | `medium-task` |
| Phase 3 | 快照、绘制、缓存指纹接入（`snapshot/steps.rs`、`paint.rs`、`paint/legacy.rs`、`cache.rs`、`cache/signature.rs`、`anchor.rs`） | Phase 2 | `medium-task` |
| Phase 4 | 点击命中与三视图事件路由（`cards.rs`、`history_hit.rs`、`viewport.rs`、`subagent_page.rs`、`btw/mod.rs`） | Phase 1, 3 | `medium-task` |
| Phase 5 | 新增专项测试 + 适配既有历史快照测试 + 规范文档同步 | Phase 4 | 并行（测试 + 文档） |
| Phase 6 | 精确校验与全量门禁（`cargo fmt`、`cargo clippy`、`cargo test`） | Phase 5 | 主 Agent 亲自校验 |

---

## Phase 1：状态类型拆分与英文文案基础

### T1.1 拆分 `CardTarget` / `CardSection` 守住 `chat.rs` 1000 行红线
- **目标文件**：
  - 新增 `src/app/state/lx/chat/cards.rs`
  - 修改 `src/app/state/lx/chat.rs`（当前 996 行，拆分后降至 ~935 行）
- **具体工作**：
  1. 将 `CardTarget`、`CardSection`、`SHELL_SLOT` 从 `src/app/state/lx/chat.rs` 迁移到 `src/app/state/lx/chat/cards.rs`，在 `chat.rs` 中 `mod cards; pub use cards::{CardSection, CardTarget, SHELL_SLOT};`，保证全仓库路径完全兼容。
  2. 在 `CardTarget` 中新增变体：
     ```rust
     /// 工具折叠摘要组头（按消息 ID + 组内首个可折叠工具 call_id 定位）。
     ToolSummary {
         message_id: String,
         anchor_call_id: String,
         first_step: usize,
         count: usize,
     },
     ```

### T1.2 摘要组展开态读写与收起清理逻辑
- **目标文件**：`src/app/state/lx/chat/queries.rs`
- **具体工作**：
  1. 新增 `pub const SUMMARY_SLOT_PREFIX: &str = "summary:";` 与 `pub fn summary_slot(anchor_call_id: &str) -> String`。
  2. 在 `impl LxChat` 中新增：
     - `pub fn summary_is_expanded(&self, message_id: &str, anchor_call_id: &str) -> bool`
     - `pub fn toggle_summary_group(&mut self, message_id: &str, anchor_call_id: &str, first_step: usize, count: usize) -> bool`
       - 校验 `message_id` 存在且 `message.tool(anchor_call_id).is_some()`；
       - 调用 `self.toggle_detail(message_id, &summary_slot(anchor_call_id))`；
       - 若切换后变为折叠态（`!now_expanded`），同步从 `self.thinking_toggled` 移除该消息 `[first_step..first_step + count)` 区间内的记录，确保组内曾手动展开的 `Thought` 随整组一起干净收起。

### T1.3 新增折叠摘要英文文案常量与短语构造器
- **目标文件**：`src/ui/text/agent.rs`
- **具体工作**：
  1. 新增常量：
     - `pub const SUMMARY_EXPANDED_PREFIX: &str = "« ";`
     - `pub const SUMMARY_CLAUSE_SEP: &str = ", ";`
     - `pub const SUMMARY_ELLIPSIS: &str = "…";`
  2. 新增格式化函数（均为纯英文、单复数严格区分）：
     - `summary_thought_label(running: bool, duration_ms: i64) -> String`
       - `running` → `"thinking"`
       - `duration_ms > 0` → `format!("thought for {}", crate::ui::text::format_duration(duration_ms))`
       - 其余 → `"thought"`
     - `summary_read_label(count: usize, running: bool) -> String`（`reading`/`read` + `file`/`files`）
     - `summary_search_label(count: usize, running: bool) -> String`（`searching for`/`searched for` + `pattern`/`patterns`）
     - `summary_web_search_label(count: usize, running: bool) -> String`
     - `summary_shell_label(count: usize, running: bool) -> String`（`running`/`ran` + `shell command`/`shell commands`）
     - `summary_mcp_label(server: &str, count: usize, running: bool) -> String`（`calling`/`called` + `{server}` + 可选 ` {count} times`）
     - `summary_curr_time_label(count: usize, running: bool) -> String`（`checking time`/`checked time` + 可选 ` {count} times`）
     - `summary_tool_label(name: &str, count: usize, running: bool) -> String`（兜底未知工具）
     - `group_cancelled_label(count: usize) -> String`（`"{count} cancelled"`，与既有 `group_failed_label` / `group_interrupted_label` 同风格）

---

## Phase 2：核心摘要模块实现

### T2.1 新建 `src/ui/main_content/lx/history/tool_summary.rs`
- **目标文件**：
  - 新增 `src/ui/main_content/lx/history/tool_summary.rs`（控制在 ~350 行）
  - 修改 `src/ui/main_content/lx/history.rs`（注册 `mod tool_summary;`）
- **核心导出函数与职责**：
  1. `pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool`
     - 精确排除 `edit` / `write` / `ask` / `update_plan` 及 8 个子 agent 控制工具，其余全部返回 `true`。
  2. `pub(crate) fn scan_group(source: HistorySource<'_>, message_index: usize, message: &ChatMessageView, start: usize) -> Option<SummaryGroup>`
     - 严格实现 design.md §3.3 的状态机：
       - 用户消息返回 `None`；
       - 独立 `Thought`（后无紧邻可折叠工具）返回 `None`；
       - 折叠态下前导区间含手动展开 `Thought` 返回 `None`（保留给独立思考块渲染）；
       - 向右扩张吸收相邻可折叠工具与工具间允许吸收的 `Thought`，**不倒吸**末工具之后的尾随 `Thought`。
  3. `pub(crate) fn mcp_server_name(call: &ToolCallView) -> String`
     - 优先 `ToolDetailView::Mcp(view).server`，回退 `crate::mcp::naming::split_qualified(&call.name)`，兜底 `"mcp"`。
  4. `pub(crate) fn build_segments(source: HistorySource<'_>, message_index: usize, first_step: usize, count: usize, expanded: bool) -> Vec<Segment>`
     - 按固定桶顺序（Thinking → Read → Search → WebSearch → MCP(按首次出现保序) → Shell → curr_time → Other(按首次出现保序)）拼装英文句子，首字母大写；
     - 任一成员运行中追加 `…`；
     - 展开态行首加 `« `（`style::muted()`）；
     - 异常计数依次追加 ` · N failed`（红 `style::agent_fail()`）、` · N interrupted`（黄 `style::agent_warn()`）、` · N cancelled`（`style::muted()`）。
  5. `pub(crate) fn fit_single_line(segments: Vec<Segment>, width: u16) -> Vec<Segment>`
     - 严格单行不换行、按字符显示宽度截断并补 `…`，杜绝半个宽字符与越界。
  6. `pub(crate) fn header_cols(source: HistorySource<'_>, message_index: usize, first_step: usize, count: usize, expanded: bool, width: u16) -> Option<(u16, u16)>`
     - 计算单行裁切后的实际显示列宽，供 `CardCols::Text` 精准命中文字区域。
  7. `pub(crate) fn draw_header(grid: &mut Grid, rect: Rect, scroll: usize, row_index: &mut usize, source: HistorySource<'_>, message_index: usize, first_step: usize, count: usize, expanded: bool)`
     - `width == 0` 直接返回；命中可见行时调用 `put_segments` 绘制，`*row_index += 1`。
  8. 复用思考耗时计算：将 `paint/thinking.rs` 的 `thinking_duration` 提升为 `pub(crate)`（或在 `tool_summary.rs` 直接复用），确保时长口径与独立 `Thought` 卡片 100% 一致。

---

## Phase 3：快照、绘制、缓存指纹与滚动锚点接入

### T3.1 缓存槽位与指纹更新
- **目标文件**：
  - `src/ui/main_content/lx/history/cache.rs`
  - `src/ui/main_content/lx/history/cache/signature.rs`
- **具体工作**：
  1. `cache.rs` 新增常量：
     ```rust
     pub(crate) const SUMMARY_GROUP_SLOT_BASE: usize = (usize::MAX / 8) * 3;
     ```
  2. `cache/signature.rs`：
     - 在 `step_signature` 的 `AssistantStepView::Tool { call, .. }` 分支中，当 `tool_summary::is_collapsible_tool(call)` 时写入 `u8::from(source.chat.summary_is_expanded(&message.id, &call.call_id))`；
     - 在 `list_signature(..., skip_streaming_tail: true)` 路径中，对流式尾部消息也哈希其已展开的 `summary:` 槽位（仅扫描 `detail_expanded` 中属于 `message.id` 且以 `SUMMARY_SLOT_PREFIX` 开头的展开项），保证流式期间点击展开/收起绝不被离屏节流误挡；
     - 新增 `pub(crate) fn tool_summary_header_signature(source: HistorySource<'_>, message_index: usize, message: &ChatMessageView, first_step: usize, count: usize, expanded: bool) -> u64`，哈希范围、展开位、组内各 `Reasoning` 流式态与终态起止时间戳、各 `Tool` 的 `call_id`/`name`/`effective_status`/MCP server 名。

### T3.2 块来源、绘制分派与滚动锚点
- **目标文件**：
  - `src/ui/main_content/lx/history/paint.rs`
  - `src/ui/main_content/lx/history/paint/legacy.rs`
  - `src/ui/main_content/lx/history/anchor.rs`
- **具体工作**：
  1. `paint.rs`：`BlockSource` 新增：
     ```rust
     ToolSummaryHeader {
         message_index: usize,
         first_step: usize,
         count: usize,
         expanded: bool,
     },
     ```
  2. `paint/legacy.rs`：`draw_legacy` 新增 `BlockSource::ToolSummaryHeader` 分支，调用 `super::super::tool_summary::draw_header(...)`。
  3. `anchor.rs`：在 `anchor_row` 的块匹配逻辑中，提取 `same_anchor_source(left: BlockSource, right: BlockSource) -> bool`，对 `ToolSummaryHeader` 按 `(message_index, first_step)` 匹配（忽略 `count`/`expanded` 变化），确保展开/收起或流式追加步骤时视口锚定在摘要组首行不跳动。

### T3.3 快照步骤构建器接入（双层嵌套）
- **目标文件**：`src/ui/main_content/lx/history/snapshot/steps.rs`
- **具体工作**：
  1. 将原单步/同名组循环抽出为辅助方法 `emit_one_or_same_tool_group(..., range_end: usize, has_previous: &mut bool, blocks: &mut Vec<SnapBlock>) -> usize` 与 `emit_step_range(..., start: usize, end: usize, spacer_before_first: bool, blocks: &mut Vec<SnapBlock>)`，同时为 `tool_group_range` 增加 `range_end` 上界参数。
  2. 新增 `emit_summary_header(...)`：构建 `SUMMARY_GROUP_SLOT_BASE.saturating_sub(first_step)` 的 1 行块，并登记 `CardKind::ToolSummary` + `CardCols::Text(vec![Some(cols)])`。
  3. 在 `steps()` 主循环中优先调用 `tool_summary::scan_group`：
     - 命中且 `!group.expanded`：只发 1 行 `ToolSummaryHeader`；
     - 命中且 `group.expanded`：发 1 行 `ToolSummaryHeader`，紧接调用 `emit_step_range(group.start, group.end, false, blocks)`（首块不额外插 spacer，复用现有 `Thought`、单卡、同名合并组）。

---

## Phase 4：点击命中与三视图事件路由

### T4.1 点击区域类型与映射
- **目标文件**：
  - `src/ui/main_content/lx/history/cards.rs`
  - `src/ui/main_content/lx/history_hit.rs`
- **具体工作**：
  1. `cards.rs`：`CardKind` 新增 `ToolSummary { message_id: String, anchor_call_id: String, first_step: usize, count: usize, expanded: bool }`。
  2. `history_hit.rs`：`target_of` 补齐 `CardKind::ToolSummary => CardTarget::ToolSummary { message_id, anchor_call_id, first_step, count }`。

### T4.2 三视图点击处理接入
- **目标文件**：
  - `src/app/update/chat/viewport.rs`（主对话 `toggle_lx_card`）
  - `src/app/update/chat/subagent_page.rs`（Subagent 详情页 `toggle_agent_card`）
  - `src/app/update/chat/btw/mod.rs`（BTW 面板 `toggle_btw_card`）
- **具体工作**：
  1. **主对话**：`pin_lx_viewport(state, pane)` → `target.lx.chat.toggle_summary_group(...)`。
  2. **Subagent 详情页**：命中有效时，若 `run.follow` 则先冻结 `run.scroll` 并置 `run.follow = false`，标记 `run.rows_dirty = true`，调用 `run.chat.toggle_summary_group(...)`。
  3. **BTW 面板**：同上，解 `follow` + `thread.rows_dirty = true` + `thread.chat.toggle_summary_group(...)`。
  4. 检查所有其他 `match` `CardTarget` 的位置（`src/event/mouse/press/lx.rs`、`src/ui/main_content/lx/selection.rs` 等），确认 `ToolSummary` 走标准「按下记录 `lx_card_press` → 松开无拖选才触发 toggle」路径，拖拽选中文字时绝不误触折叠。

---

## Phase 5：测试建设、存量测试适配与文档同步

### T5.1 新增专项测试文件 `src/ui/main_content/lx/history/tests/tool_summary.rs`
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
     - 尾随 `Thought`（位于末工具之后、正文之前）不被倒吸；
     - 折叠态下，已被用户手动展开的前导 `Thought` 留在组外，不吞掉正在读的思考。
  3. **时态与异常语义色**：
     - 运行中显示进行时 + `…`（`Running 1 shell command…`、`Thinking, reading 2 files…`）；
     - 完成后平滑切为过去时；
     - 失败/中断/取消行尾分别追加 `· N failed`（红）、`· N interrupted`（黄）、`· N cancelled`（dim），且不误将命令非零退出码标成失败。
  4. **展开/收起对称性与嵌套复用**：
     - 点击摘要行文字命中 `CardTarget::ToolSummary`，行尾空白不命中；
     - 展开后顶部显示 `« <summary>`，下方紧接原有 `Thought` / 单工具卡 / 连续同名 `■ Read · 3 calls` 合并组，内部卡片点击面仍完整可用；
     - 展开后在组内点开某条 `Thought`，再点 `«` 顶行收起，整组干净收起回 1 行且不再残留展开的 `Thought`。
  5. **宽度、缓存、锚点与三视图一致**：
     - `width == 0`、`width == 1`、`width == 12` 及含宽字符 server 名时单行截断不越界不 panic；
     - 切换展开态使 `PaneCache` 快照失效并重建，而 `loading_frame` / `hover` 变化不使摘要块失效；
     - `HistoryAnchor` 在摘要组展开/收起时稳定锚定在摘要头行；
     - 主对话（`toggle_lx_card`）、Subagent（`toggle_agent_card`）、BTW（`toggle_btw_card`）三处点击均生效且互不干扰。

### T5.2 适配既有历史快照测试
- 逐一检查并适配以下受默认折叠影响的历史级测试（工具渲染层单测不动）：
  - `src/ui/main_content/lx/history/tests/tool_grouping.rs`
  - `src/ui/main_content/lx/history/tests/tool_geometry.rs`
  - `src/ui/main_content/lx/history/tests/cards.rs`
  - `src/ui/main_content/lx/history/tests/transcript.rs`
  - `src/ui/main_content/lx/history/tests/text_hit.rs`
  - `src/ui/main_content/lx/history/cache/tests.rs`
- 适配原则：涉及验证「展开后的工具卡片/同名合并组」的用例，先调用 `toggle_summary_group` 展开该组再断言原有行为，不删除有效断言。

### T5.3 同步项目规范文档
- 更新 `docs/standards/lx-message-block-display.md`：补充折叠摘要组规则、无标记单行例外、纳入/排除范围与交互口径。
- 更新 `docs/standards/project-directory-structure.md`（若需补充新子模块条目）。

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
1. 主对话里连续执行 `Thought` + `Run command` + `Read` + `MCP` 时，实时显示单行进行时摘要，完成后变为无方块压暗单行（如 `Thought for 1s, read 2 files, called codebase-memory-mcp, ran 2 shell commands`）。
2. 中间穿插的 `Edit` / `Write` / `Ask` / `Plan` / 子 agent 卡片与助手正文正常直接展开，不被折叠。
3. 失败/中断调用在摘要行尾部标红/标黄（`· 1 failed`），点击摘要行文字原地展开看到完整报错与原有卡片，再点顶行 `« ...` 收回 1 行。
4. 在 `/tasks` 的 Subagent 详情页和 BTW 面板中效果一致，点击展开/收起不跳动视口，拖选复制文字不误触折叠，`Ctrl+O` 原有行为不变。
