# 任务清单：左侧栏 WS Agent 状态、Worktree 连接符固定色与 `lx` 字符图表边框优化

> 关联设计文档：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/design.md`
> **状态：全部任务（含补充需求 Phase 5–7）已在 `.worktrees/sidebar-ws-status-and-lx-diagram-borders` 完成并验证，待用户确认是否合并。**

---

## 实施阶段与任务分解

### Phase 1：工作区 Agent 状态模型、未读完成态流转与后台轮询

- [x] **1.1 扩展 `Workspace` 瞬态未读标记与纯状态查询**
  - 文件：`src/app/state/workspace.rs`、`src/app/state/compact.rs`、`src/app/state.rs`
  - 内容：
    - `Workspace` 新增 `pub agent_done_unread: bool`（所有构造点初始化为 `false`，不落库、不改 DB Schema）。
    - `src/app/state/compact.rs` 新增 `pub enum WorkspaceAgentStatus { Idle, DoneUnread, Working, Blocked }`（派生 `PartialOrd, Ord`，枚举序即优先级）。
    - 实现 `AppState::workspace_own_agent_status`（忽略 `exited == true` 条目；纯 Shell 返回 `None`）、`AppState::workspace_row_agent_status`（折叠态父项聚合隐藏的已打开子 worktree，排除当前激活可见子项）、`AppState::workspace_display_agent_status`（供 Tooltip 文案查询）。
    - `src/app/state.rs` 新增 `workspace_index_for_pane(&self, id: PaneId) -> Option<usize>` 并重导出 `WorkspaceAgentStatus`。

- [x] **1.2 未读完成态状态转换与切入清除**
  - 文件：`src/app/update/pane/runtime.rs`、`src/app/update/workspace.rs`、`src/app/update/worktree.rs`、`src/app/update/workspace_history/mod.rs`
  - 内容：
    - `update_pane_agent` 在写入 `pane.agent` 前记录 `prev_state` 与所属工作区索引；更新后若该工作区无存活 agent 或处于激活态则清零 `agent_done_unread`，否则当 `prev_state == Some(AgentState::Working) && next_state == Some(AgentState::Idle)` 时置 `agent_done_unread = true`。
    - 在 `switch_workspace`、`close_workspace` 以及通过 worktree/history 切入已有工作区的激活路径中统一清除目标工作区的 `agent_done_unread = false`。

- [x] **1.3 扩展后台已激活 PTY 的工作区轮询**
  - 文件：`src/event/session.rs`
  - 内容：
    - 修改 `poll_active_agents_at`，将轮询目标扩展为 `active_pane_ids()` ∪ `all_active_pty_pane_ids()`（去重），保持对 `pty_active == false` 懒启动工作区零触碰。

- [x] **1.4 Phase 1 单元测试**
  - 文件：`src/app/state/compact/tests.rs`、`src/app/update/pane/runtime_tests.rs`、`src/event/tests/layout_persistence.rs`
  - 覆盖：4 态优先级、纯 Shell/已退出过滤、折叠父项聚合与激活子项去重、非激活 `Working -> Idle` 置位与切入/全员退出清除、后台 `pty_active == true` 轮询与 `pty_active == false` 豁免。

---

### Phase 2：左侧栏 WS 状态渲染、Tooltip 集成与 Git Worktree 连接符固定色

- [x] **2.1 样式与文案 Token 补齐**
  - 文件：`src/ui/style.rs`、`src/ui/text/workspace.rs`、`src/app/tooltip.rs`、`src/ui/text/tooltip.rs`
  - 内容：
    - `style.rs`：新增 `pub fn workspace_agent_status(status: WorkspaceAgentStatus) -> Style`；更新 `workspace_worktree()` 注释。
    - `text/workspace.rs`：新增 `WORKSPACE_AGENT_DONE_ICON = "✓"` 与 `workspace_agent_status_icon`。
    - `app/tooltip.rs`：`TooltipTarget` 新增 `WorkspaceAgentStatus(usize)`。
    - `text/tooltip.rs`：`tooltip_hint` 穷尽匹配 `WorkspaceAgentStatus`，输出英文文案（`Agent blocked` / `Agent working` / `Agent done` / `Agent idle`）。

- [x] **2.2 左侧栏 Active 列表渲染、Tooltip 几何与连接符固定色**
  - 文件：`src/ui/left_panel/mod.rs`、`src/ui/tooltip.rs`
  - 内容：
    - `workspace_items` 中将 `Open { child: true }` 的 `prefix_style` 改为 `highlight.patch(style::muted_on_border())`，仅标题保持 `worktree_style`（青色）。
    - `workspace_items` 在已打开工作区行最右侧右对齐绘制状态图标（至少留 1 列间距，采用 `UnicodeWidthStr::width` 与 `text::ellipsize_width` 保证 CJK 宽字符不偏移，优先保留前缀、去重序号、`*` 与状态图标；悬停叠底色不覆盖状态前景色）。
    - 新增 `workspace_status_targets(view, state)` 并接入 `src/ui/tooltip.rs` 的 `targets()`。
    - 确认 `src/ui/left_panel/mod.rs` 总行数保持 `< 1000`。

- [x] **2.3 左侧栏 History 列表连接符固定色**
  - 文件：`src/ui/left_panel/history.rs`
  - 内容：
    - `paint_rows` 中 `row.child` 的 `prefix_style` 统一固定为 `highlight.patch(style::muted_on_border())`，不再随 `entry.exists` 变青或变红；仅标题 `item_style` 随状态着色。

- [x] **2.4 Phase 2 单元测试与回归更新**
  - 文件：`src/ui/left_panel/tests/workspace_status.rs` [新增]、`src/ui/left_panel/tests/mod.rs`、`src/ui/left_panel/tests/git_worktrees.rs`、`src/ui/left_panel/tests/history.rs`
  - 内容：
    - 新增 `workspace_status.rs` 覆盖 4 态渲染、纯 Shell 留白、未打开 worktree 留白、CJK 截断右对齐、折叠聚合、悬停保留状态色、Tooltip 锚点命中与文案。
    - 更新 `git_worktrees.rs` 与 `history.rs` 中原有对 `├─`/`└─` 为青/红色的断言，改为断言连接符固定暗灰、仅标题变色。

---

### Phase 3：`lx` 字符图表去围栏、边框自动闭合对齐、弱化灰描边与提示词强化

- [x] **3.1 系统提示词强化与版本递增**
  - 文件：`src/chat/prompt.rs`、`src/chat/prompt/tests.rs`
  - 内容：
    - `PROMPT_VERSION` 从 `"lx-19"` 递增为 `"lx-20"`。
    - 强化 `### Logic chains and flow diagrams` 与 `### Layout sketches`：明确禁止任何 Markdown 代码围栏（含 ```` ``` ```` / ```` ```text ````），要求矩形精确闭合、禁用混用 ASCII `|`、避免在对齐框内使用宽窄不确定的特殊符号（优先 ASCII 令牌）。
    - 验证提示词大小（≤ 12 KiB / 首段 ≤ 2000 UTF-16）与全英文约束单测通过。

- [x] **3.2 重构 `diagram` 模块：围栏拆壳判定 + 两阶段边框闭合 + 边框弱化灰描边**
  - 文件：`src/ui/markdown_render/diagram/mod.rs`（由 `diagram.rs` 迁为目录模块以容纳 `tests.rs`）
  - 内容：
    - 实现 `is_diagram_fence_lang`、`is_diagram_block`、`try_unwrap_fenced_diagram`。
    - 实现 `is_box_frame_line_relaxed`（含末尾 ASCII `|` 与框块内缺右边框内容行识别）。
    - 实现两阶段框图规范化器：
      1. 公共左缩进处理、末尾 ASCII `|` 归一为 `│`/`║`、缺失右边框补全；
      2. Pass 1 内嵌子框优先按 `unicode_width` 闭合对齐；
      3. Pass 2 外框统一延展水平边框（`─`/`═`）与内容行空格至最大显示宽度 `target`；
      4. 框线字符使用 `style::md_read_rule()`（`#7d8590`）、框内正文保持 `style::text()` 且不做行内 Markdown 折叠。
    - 实现 `render_unwrapped_diagram` 与 `render_box_frame_block`。

- [x] **3.3 三路扫描器接入（渲染 + 复制序号 + 增量流式等价）**
  - 文件：`src/ui/markdown_render.rs`、`src/ui/markdown_render/code_block.rs`、`src/ui/markdown_render/incremental.rs`
  - 内容：
    - `markdown_render.rs`：`PrevBlock` 新增 `Diagram`（与前后顶层块间隔 1 行空行）；围栏分支先走 `diagram::try_unwrap_fenced_diagram`；裸框图连续行批量走 `diagram::render_box_frame_block`（确认文件总行数 `< 1000`）。
    - `code_block.rs`：`extract_code_block` 同步调用 `diagram::try_unwrap_fenced_diagram` 跳过拆壳图表，不递增 `current_block`，保证 `[❐]` 按钮序号严格同步。
    - `incremental.rs`：`safe_line_count` 对未闭合候选图表围栏（前 4 行含图表特征或不足 4 行）与未闭合裸框图块暂留活跃尾部，长普通裸围栏（≥ 4 行无图表特征）正常固化，确保增量与全量逐行等价。

- [x] **3.4 Phase 3 单元测试与回归更新**
  - 文件：`src/ui/markdown_render/diagram/tests.rs` [新增]、`src/ui/markdown_render/code_block/tests.rs`、`src/ui/markdown_render/incremental/tests.rs`
  - 内容：
    - 用 `sess-18ead8f4dab974f8-0` Turn 5 Layout A/B/C 真实内容做端到端回归测试（验证拆壳、58 列完全闭合、边框弱化灰 + 正文默认色）。
    - 覆盖候选语言拆壳、真实代码防误伤、拆壳后紧跟真实代码块 `extract_code_block` 序号对齐、缺右边框 / ASCII `|` / 内嵌子框 / CJK 宽字符、以及流式增量逐字符等价性。
    - 同步更新 `code_block/tests.rs` 的 `box_drawing_frame_preserves_inline_markdown_delimiters_verbatim`。

---

### Phase 4：规范文档同步与精确校验

- [x] **4.1 同步项目设计规范文档**
  - 文件：`docs/standards/tui-design-requirements.md`
  - 内容：补充侧栏 WS Agent 四态标识与悬停 Tooltip 规范、git worktree 连接符固定暗灰规范、以及 `lx` 字符图表去围栏与边框自动闭合/弱化灰着色规范。

- [x] **4.2 代码格式化、Lint 与测试验证**
  - 检查受修改文件行数（生产 ≤ 1000 行，测试 ≤ 1500 行）。
  - 执行：
    1. `cargo fmt`
    2. `cargo clippy --all-targets -- -D warnings`
    3. `cargo test`（先分模块精确测试，再全量测试确认零回归）。

---

## Subagent 执行编排（批准后启用，并行上限 ≤ 3）

审核确认后，可将互不耦合的 2–3 条主线并行推进：
1. **Subagent A（`medium-task`）**：Phase 1 + Phase 2（`app/state`、`app/update`、`event/session`、`ui/left_panel`、`ui/tooltip`、`ui/style`、`ui/text` 及全部对应单测）。
2. **Subagent B（`medium-task`）**：Phase 3（`chat/prompt`、`ui/markdown_render/` 三路扫描器与 `diagram/mod.rs` + `diagram/tests.rs`）。
3. **主 Agent 收口**：合并校验冲突点、更新 `docs/standards/tui-design-requirements.md`、检查行数红线并运行最终 `cargo fmt` / `cargo clippy` / `cargo test`。

---

## 补充需求实施阶段（Phase 5–7）

### Phase 5：移除 WS Item 运行状态（保留 Git Worktree 连接符固定暗灰）

- [x] **5.1 回滚 WS 状态模型、流转与后台轮询扩展**
  - 文件：`src/app/state/workspace.rs`、`src/app/state/compact.rs`、`src/app/state/compact/tests.rs`、`src/app/state.rs`、`src/app/update/pane/runtime.rs`、`src/app/update/pane/runtime_tests.rs`、`src/app/update/workspace.rs`、`src/app/update/worktree.rs`、`src/app/update/workspace_history/mod.rs`、`src/event/session.rs`、`src/event/tests/layout_persistence.rs`
- [x] **5.2 回滚侧栏 WS 状态图标渲染、样式/文案与 Tooltip 集成**
  - 文件：`src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/style.rs`、`src/ui/text/workspace.rs`、`src/ui/text/tooltip.rs`、`src/ui/left_panel/mod.rs`、`src/ui/left_panel/tests/mod.rs`、删除 `src/ui/left_panel/tests/workspace_status.rs`
  - 保留：`src/ui/left_panel/mod.rs` 与 `src/ui/left_panel/history.rs` 的 `├─`/`└─` 固定暗灰连接符及 `git_worktrees.rs`/`history.rs` 测试。

### Phase 6：`ask` 工具字符布局图表对齐 `lx` 消息列表规则

- [x] **6.1 复用 `diagram` 模块提供 `ask` 预览渲染入口**
  - 文件：`src/ui/markdown_render/diagram/mod.rs`、`src/ui/markdown_render/diagram/tests.rs`
  - 内容：新增 `pub fn render_preview_diagram(source: &str) -> Vec<MdLine>`（Tab 展开 + 围栏自动拆壳 + 两阶段边框闭合对齐 + 边框 `md_read_rule()` 弱化灰与正文 `text()`）。
- [x] **6.2 接入 `ask` 面板预览排版与同步 `ask` Schema 英文说明**
  - 文件：`src/ui/main_content/lx/ask.rs`（严守 ≤ 1000 行）、`src/ui/main_content/lx/ask/tests.rs`、`src/chat/tools/schema.rs`
  - 内容：`rows_model` 与 `draw_preview_line` 共用 `render_preview_diagram`；更新 `schema.rs` 中 `ask` 与 `preview` 说明；补齐 `ask/tests.rs` 对围栏拆壳、边框闭合对齐与弱化灰着色的单测。

### Phase 7：修复 `malformed tool arguments` 整轮崩溃（`sess-18eadd7380ad75a8-0`，加固版方案 A）

- [x] **7.1 传输层无损归一与错误延迟至工具结算层**
  - 文件：`src/chat/transport/tools/mod.rs`、`src/chat/transport/tools/tests.rs`、`src/chat/transport/{openai,anthropic,responses,google}/mod.rs` 及各自 `tests.rs`
  - 内容：`ToolCallBuffer::push_delta` 兼容重复/累计快照重发；新增 `normalize_tool_arguments`（去空白/BOM、剥 ```` ```json ```` 围栏、解包双重编码 JSON 对象、去重串联相同对象）；四协议在正常闭合后畸形参数不再杀流，记录 `tracing::warn!` 并交由 `agent_loop` 结算；`openai` `finish_reason="length"` 后未闭合工具调用按超长截断语义结束。
- [x] **7.2 Agent Loop 工具级自纠、安全占位 `{}` 与 3 步熔断**
  - 文件：`src/chat/agent_loop/mod.rs`（严守 ≤ 1000 行）、`src/chat/agent_loop/tests.rs`、`src/app/state/lx/chat/stream.rs`、`src/app/state/lx/chat/stream/tests.rs`
  - 内容：畸形参数调用转为 `StepCall { call: ReadyToolCall { arguments_json: "{}" }, malformed_error: Some(...) }`，不执行任何 IO，走 `BeginTool -> FinishTool(Failed)` 回传简洁 `serde_json` 错因（不回显原始坏串），连续 3 步全畸形熔断；`stream.rs::settle_tool_result` 补齐早期 `Failed` 卡片的 `result_json` 与详细 `error`。
- [x] **7.3 同步规范文档与最终校验**
  - 文件：`docs/standards/tui-design-requirements.md`、`task.md`
  - 验证：行数红线、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块精确测试与全量验证。

