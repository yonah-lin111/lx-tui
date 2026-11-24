# lx 消息列表工具调用折叠摘要（Claude Code 风格）— 验证报告

- **分支**：`feat/lx-tool-summary-collapse`
- **工作区**：`.worktrees/lx-tool-summary-collapse`
- **设计文档**：`docs/feature/lx-tool-summary-collapse/design.md`
- **任务文档**：`docs/feature/lx-tool-summary-collapse/task.md`
- **验证日期**：2026-11-24
- **端到端验证测试文件**（全新编写，不与 `history/tool_summary/tests.rs` 及 `history/tests/tool_summary.rs` 重复）：`src/event/tests/lx_tool_summary.rs`（1277 行，共 10 个完整事件循环与数据库回放测试）
- **实机 CLI 会话验证**：使用新工作区编译产物 `./target/debug/lx-tui exec` + 默认模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium` 创建持久化会话 `sess-18eaf305c3196f30-1`

---

## 1. 静态门禁与验证命令总览

| 检查项 | 执行命令（在 `.worktrees/lx-tool-summary-collapse` 下） | 实测结果 |
| --- | --- | --- |
| 格式检查 | `cargo fmt --check` | 通过（0 差异） |
| 静态检查 | `cargo clippy --all-targets -- -D warnings` | 通过（0 errors，0 clippy warnings） |
| 端到端事件循环 & DB 回放验证 | `cargo test --lib event::tests::lx_tool_summary` | **9 passed, 0 failed** |
| 状态与文案回归 | `cargo test --lib ui::text::agent`（含 Option I `» ` 2 列对齐单测；前次全量基线含 `app::state::lx::chat` 99 + `app::update::chat` 603） | **11 passed, 0 failed**（`ui::text::agent`） |
| 历史视图与工具卡回归 | `cargo test --lib ui::main_content::lx` | **870 passed, 0 failed**（5 ignored） |
| 二进制构建 | `cargo build --bin lx-tui` | 通过（0 errors） |
| CLI 默认模型真实会话 | `./target/debug/lx-tui exec "..."` + `session show sess-18eaf305c3196f30-1 --tools --thinking --json` | 通过（成功创建持久化会话并记录 3 类真实工具调用） |

---

## 2. 全功能验证清单（V-01 ~ V-10）

> 说明：以下 10 项验证均为本次验证阶段**重新编写的端到端事件循环验证、数据库回放验证与真实 CLI 会话验证**，直接驱动 `handle_terminal_event`、`ui::render_cached`（`TestBackend`）、`view_message_of` 与真实二进制 `./target/debug/lx-tui`，与此前阶段编写的模块单测（`tool_summary/tests.rs`）及纯快照测试（`history/tests/tool_summary.rs`）互不重复。

---

### V-01：主对话鼠标点击摘要行原地展开与二次点击收起（完整渲染 + 事件闭环）

- **对应验证用例**：`event::tests::lx_tool_summary::v01_mouse_click_summary_toggles_expand_and_collapse_end_to_end`
- **输入内容**：
  - 独立 `lx` 窗格内构造 1 条助手消息，步骤依次为：
    1. MCP 工具 `mcp__codebase-memory-mcp__list_projects`（已完成，`server = "codebase-memory-mcp"`）
    2. Shell 工具 `exec_command`（已完成，`command = "git status"`）
    3. 助手正文 `Text`（`"Worktree ready."`）
- **验证步骤**：
  1. 调用 `ui::standalone::render`（经 `ui::render_cached`）渲染初始帧至 `TestBackend`，读取缓冲文本与单元格样式。
  2. 向事件循环 `handle_terminal_event` 发送真实鼠标左键按下事件 `MouseEventKind::Down(Left)`，坐标落在摘要行首字符列。
  3. 检查 `state.lx_card_press` 捕获目标。
  4. 在同一坐标发送 `MouseEventKind::Up(Left)`，重绘画面并读取展开后的逐行文本。
  5. 再次向展开态顶行 `« ...` 文字区域发送 `Down(Left)` + `Up(Left)`，重绘画面检查收起状态。
- **期望结果**：
  1. 初始帧中两个工具折叠为 1 行无方块/圆点的压暗（`DIM`）文本 `» Called codebase-memory-mcp, ran 1 shell command`，与正文之间保留 1 个空行。
  2. 左键按下后 `state.lx_card_press` 精准记录 `CardTarget::ToolSummary`。
  3. 左键松开后 `summary_is_expanded == true`，重绘显示顶行 `« Called codebase-memory-mcp, ran 1 shell command`，紧贴其下（0 空行）展示原有 `■ MCP` 身份卡与 `■ Run command` 卡片。
  4. 二次点击顶行 `«` 后 `summary_is_expanded == false`，画面完整收起回 1 行压暗摘要 `» Called codebase-memory-mcp, ran 1 shell command`。
- **实测结果**：**PASS**（`v01_mouse_click_summary_toggles_expand_and_collapse_end_to_end ... ok`）。

---

### V-02：仅命中实际文字列（行尾空白点击不触发折叠）

- **对应验证用例**：`event::tests::lx_tool_summary::v02_mouse_click_trailing_blank_space_does_not_toggle_summary`
- **输入内容**：
  - 与 V-01 相同的已折叠摘要行 `» Called codebase-memory-mcp, ran 1 shell command`（宽度 100 列，实际文字远短于窗格宽度）。
- **验证步骤**：
  1. 渲染初始帧，定位摘要行所在屏幕纵坐标 `y`。
  2. 在同一行 `y` 上，选取超出摘要文本末列之后的空白列 `x`（仍位于窗格内容区内）。
  3. 依次通过 `handle_terminal_event` 发送 `MouseEventKind::Down(Left)` 与 `MouseEventKind::Up(Left)`。
- **期望结果**：
  1. 左键按下后 `state.lx_card_press` 必须为 `None`（不命中摘要卡片）。
  2. 左键松开后 `summary_is_expanded` 保持 `false`，不误触发展开。
- **实测结果**：**PASS**（`v02_mouse_click_trailing_blank_space_does_not_toggle_summary ... ok`）。

---

### V-03：摘要行上横向拖拽选区复制不误触折叠切换

- **对应验证用例**：`event::tests::lx_tool_summary::v03_mouse_drag_selection_on_summary_copies_without_toggling`
- **输入内容**：
  - 处于折叠态的摘要行 `» Called codebase-memory-mcp, ran 1 shell command`。
- **验证步骤**：
  1. 渲染初始帧，获取摘要行首段文字坐标 `(col_start, y)`。
  2. 发送 `MouseEventKind::Down(Left)` 于 `(col_start, y)`，随后发送 `MouseEventKind::Drag(Left)` 拖过 10 列至 `(col_start + 10, y)`，最后发送 `MouseEventKind::Up(Left)`。
  3. 检查选区结果与 `summary_is_expanded` 状态。
- **期望结果**：
  1. 拖拽过程正常建立文本选区并消费本次松开事件。
  2. 松开鼠标后 `summary_is_expanded` 保持 `false`，拖拽复制文字绝不意外展开摘要组。
- **实测结果**：**PASS**（`v03_mouse_drag_selection_on_summary_copies_without_toggling ... ok`）。

---

### V-04：展开态组内 `Thought` 与同名合并卡独立交互 + 收起同步复位内部 `Thought`

- **对应验证用例**：`event::tests::lx_tool_summary::v04_expanded_inner_thought_and_card_work_and_collapse_resets_inner_thought`
- **输入内容**：
  - 助手消息步骤序列：`[Reasoning(320ms, "secret reasoning"), exec_command(多行输出), exec_command(多行输出)]`。
- **验证步骤**：
  1. 渲染并点击折叠摘要行 `» Thought for 320ms, ran 2 shell commands` 展开整组。
  2. 验证展开后内部包含 `● Thought · 320ms` 以及自动复用的连续同名合并组 `■ Run command · 2 calls`。
  3. 用鼠标点击内部 `● Thought · 320ms` 展开思考正文，校验 `"secret reasoning"` 渲染可见且摘要组仍保持展开。
  4. 用鼠标点击内部某条命令的 `… N more lines` 折叠输出区，校验该单条命令输出可独立展开。
  5. 最后点击组顶行 `« Thought for 320ms, ran 2 shell commands` 收起整组并重绘。
- **期望结果**：
  1. 展开后完整复用原有思考块、同名合并组与单卡折叠区，互不冲突。
  2. 展开内部 `Thought` 不会把 `Thought` 弹出组外导致组键漂移。
  3. 点击顶行 `«` 收起整组后，`summary_is_expanded == false` 且组内 `reasoning_expanded` 被同步复位为 `false`，画面干净收回 1 行 `» Thought for 320ms, ran 2 shell commands`，不残留散落在外的思考块。
- **实测结果**：**PASS**（`v04_expanded_inner_thought_and_card_work_and_collapse_resets_inner_thought ... ok`）。

---

### V-05：Subagent 详情页与 BTW 面板三视图统一生效（鼠标点击 + 解除 follow + 标记 `rows_dirty`）

- **对应验证用例**：`event::tests::lx_tool_summary::v05_subagent_and_btw_panels_toggle_summary_via_mouse_events`
- **输入内容**：
  - **场景 A（Subagent 详情页）**：打开 `/tasks` 的 `TaskTab::Agents`，注入 1 个 `SubagentRun`，其助手消息含 `[read, read, search, Text]`，`run.follow = true`。
  - **场景 B（BTW 面板）**：打开 `/tasks` 的 `TaskTab::Btw`，注入 1 个活跃 `BtwThread`，其助手消息含 `[exec_command, Text]`，`thread.follow = true`。
- **验证步骤**：
  1. 分别渲染两个面板，核对初始折叠摘要行（Agents 页为 `» Read 2 files, searched for 1 pattern`；BTW 页为 `» Ran 1 shell command`）。
  2. 向两个面板的摘要行文字坐标通过 `handle_terminal_event` 发送真实左键 `Down` + `Up`。
  3. 检查 `summary_is_expanded`、`follow`、`rows_dirty` 及重绘结果（Agents 展开后内部保留 `■ Read · 2 calls` 合并组）。
  4. 再次点击 `«` 顶行验证收起。
- **期望结果**：
  1. 两处面板均与主对话一致，默认折叠为 1 行无方块压暗摘要（`» ` 2 列左对齐前缀）。
  2. 点击后均通过 `toggle_agent_card` / `toggle_btw_card` 正确展开并解除 `follow`、置 `rows_dirty = true`（确保后续帧经 `HistoryAnchor` 锚定补偿无跳动），再次点击对称收起。
- **实测结果**：**PASS**（`v05_subagent_and_btw_panels_toggle_summary_via_mouse_events ... ok`）。

---

### V-06：现有 `Ctrl+O` 快捷键行为保持不变、不误触摘要组

- **对应验证用例**：`event::tests::lx_tool_summary::v06_ctrl_o_keeps_existing_behavior_without_toggling_summary`
- **输入内容**：
  - 主对话窗格含 1 条助手消息：先有可折叠的 `read` 工具（默认折叠为 `» Read 1 file`），其后紧跟 1 个带多行 diff 的 `edit` 卡片（不折叠，默认预览态）。
- **验证步骤**：
  1. 渲染初始帧，确认 `read` 处于摘要折叠态、`edit` 的 diff 主体处于折叠预览态。
  2. 向 `handle_terminal_event` 发送真实键盘事件 `KeyEvent(KeyCode::Char('o'), KeyModifiers::CONTROL)`。
  3. 检查 `read` 摘要组与 `edit` 卡片的展开状态。
- **期望结果**：
  1. `Ctrl+O` 沿用既有逻辑仅切换 `edit` 卡片的详情展开态（`detail_is_expanded(msg_id, edit_call_id) == true`）。
  2. `read` 的折叠摘要组不受影响，`summary_is_expanded` 保持 `false`。
- **实测结果**：**PASS**（`v06_ctrl_o_keeps_existing_behavior_without_toggling_summary ... ok`）。

---

### V-07：数据库记录 `/resume` 回放一致性 + `edit` 打断分组保护

- **对应验证用例**：`event::tests::lx_tool_summary::v07_db_record_resume_replay_matches_live_collapse_and_preserves_edit`
- **输入内容**：
  - 直接构造底层持久化结构 `ChatMessage` + `ChatPart`（Reasoning + Text）+ `ToolCallRecord`（`read`、`search`、`exec_command`、`mcp__codegraph__codegraph_explore`、`edit` 含完整 `result_json`）。
- **验证步骤**：
  1. 通过与 `/resume` 完全相同的投影入口 `app::update::chat::view_message_of(&db_msg, &ModelsSnapshot::default())` 重建 `ChatMessageView`。
  2. 载入窗格并经 `ui::render_cached` 渲染至 `TestBackend`。
  3. 验证渲染输出中 `edit` 前的全部步骤折叠为单行，而 `■ Edit` 与最终正文保持直接展开。
  4. 鼠标点击回放出的摘要行，验证其完整展开出各条回放工具卡片。
- **期望结果**：
  1. 回放后 `edit` 之前的步骤自动聚合为 1 行 `» Thought for 450ms, read 1 file, searched for 1 pattern, called codegraph, ran 1 shell command`。
  2. `■ Edit` 不被折叠、直接展示文件与 diff 预览；助手正文正常展示。
  3. 点击摘要行可正常展开查看每条历史工具详情，与实时会话 100% 一致，且零数据库 schema 改动。
- **实测结果**：**PASS**（`v07_db_record_resume_replay_matches_live_collapse_and_preserves_edit ... ok`）。

---

### V-08：流式进行时 → 完成过去时、失败红标 vs 非零退出码不误报、尾随 `Thought` 不倒吸

- **对应验证用例**：`event::tests::lx_tool_summary::v08_streaming_tense_failure_nonzero_exit_and_trailing_thought_e2e`
- **输入内容**：
  - **阶段 1（流式中）**：`[Reasoning(streaming), exec_command(Running)]`。
  - **阶段 2（完成后）**：`[Reasoning(4.0s), exec_command(Failed), exec_command(Completed + ProcessStateView::Exited { code: Some(1) }), Reasoning(500ms, 位于末工具之后), Text("Done.")]`。
- **验证步骤**：
  1. 阶段 1 渲染，检查进行时摘要行文本。
  2. 更新消息至阶段 2 并重新渲染，检查摘要行文本、`1 failed` 单元格前景色/样式，以及尾随 `Thought · 500ms` 的可见性。
- **期望结果**：
  1. 阶段 1 实时渲染单行进行时摘要 `» Thinking, running 1 shell command…`。
  2. 阶段 2 切换为过去时 `» Thought for 4.0s, ran 2 shell commands · 1 failed`：其中仅有进程级失败的调用计入 `1 failed`（渲染为 `style::agent_fail()` 红粗），非零退出码 `Exited(1)` 的已完成命令不被误标为失败。
  3. 位于末工具之后、正文之前的尾随思考块 `● Thought · 500ms` 保持独立显示，不被倒吸进前面的工具摘要组。
- **实测结果**：**PASS**（`v08_streaming_tense_failure_nonzero_exit_and_trailing_thought_e2e ... ok`）。

---

### V-09：窄视口（28×16）与中文宽字符 MCP Server 名安全单行裁切与点击

- **对应验证用例**：`event::tests::lx_tool_summary::v09_narrow_viewport_and_wide_cjk_mcp_server_truncate_and_click_cleanly`
- **输入内容**：
  - 视口尺寸 `Rect::new(0, 0, 28, 16)`；助手消息包含 MCP 工具（`server = "代码知识图谱服务"`）与 `exec_command`。
- **验证步骤**：
  1. 在 `28×16` 窄终端下调用 `ui::render_cached` 渲染。
  2. 核对摘要行只占 1 个物理行、以 `…` 结尾、无软换行、无宽字符越界或 panic。
  3. 点击该被截断摘要行的可见文字区域（`Down` + `Up`），验证仍能正常展开。
- **期望结果**：
  1. 摘要行严格限制在单行内，尾部以 `…` 省略且不破坏中文双宽字符对齐。
  2. 点击可见文字区域成功触发 `summary_is_expanded == true`。
- **实测结果**：**PASS**（`v09_narrow_viewport_and_wide_cjk_mcp_server_truncate_and_click_cleanly ... ok`）。

---

### V-10：真实 CLI 在新工作区新建会话（默认模型）端到端测试

- **执行环境**：工作目录 `/Users/yonah/projects/agent/lx-tui/.worktrees/lx-tool-summary-collapse`，使用本分支刚编译的 `./target/debug/lx-tui`（不传 `-m`，自动解析默认模型）。
- **输入内容**：
  - 命令：
    ```bash
    ./target/debug/lx-tui exec "Do not modify any files. Please: 1) read src/ui/main_content/lx/history/cache.rs around SUMMARY_GROUP_SLOT_BASE; 2) search for 'SUMMARY_EXPANDED_PREFIX' in src/; 3) run the shell command 'git rev-parse --abbrev-ref HEAD'. Then reply with a 2-sentence verification summary."
    ```
- **验证步骤**：
  1. 在 `.worktrees/lx-tool-summary-collapse` 编译 `./target/debug/lx-tui`。
  2. 执行上述 `exec` 命令，验证默认模型解析、会话创建、3 类工具实际执行（`read`、`search`、`exec_command`）以及工作区零文件脏改。
  3. 执行 `./target/debug/lx-tui session show sess-18eaf305c3196f30-1 --tools --thinking --json` 检查隔离开发库中落盘的会话消息、工具调用与结果 JSON 结构。
- **期望结果**：
  1. 自动解析默认模型并创建新持久化会话（返回 `session id`），退出码为 0。
  2. 助手在单条回复消息中依次调用 `read`、`search`、`exec_command` 并准确返回 `SUMMARY_GROUP_SLOT_BASE = (usize::MAX / 8) * 3`、`SUMMARY_EXPANDED_PREFIX` 定义（执行该历史会话时为 `"▾ "`，后续按用户审阅在 `11614b2b` 更新为 `"« "`）及当前分支名 `feat/lx-tool-summary-collapse`。
  3. 持久化记录格式完整、兼容 `view_message_of` 回放（在 TUI 中打开 `/resume` 加载该会话 `sess-18eaf305c3196f30-1` 时，3 次相邻工具调用折叠为单行 `» Read 1 file, searched for 1 pattern, ran 1 shell command`）。
- **实测结果**：**PASS**
  - 默认模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`
  - 新建会话 ID：`sess-18eaf305c3196f30-1`（落盘于 worktree 隔离开发库，不影响主库）
  - 真实落盘工具序列（已由 `session show --tools --thinking --json` 核实）：
    1. `read`: `src/ui/main_content/lx/history/cache.rs` → `completed`（686 lines）
    2. `search`: `SUMMARY_EXPANDED_PREFIX` in `src` → `completed`（当时命中 7 matches）
    3. `exec_command`: `git rev-parse --abbrev-ref HEAD` → `completed`（exit 0，输出 `feat/lx-tool-summary-collapse`）
  - 消耗用量：`57,964 tokens`（in 57,609 · cached 30,976 · out 355），工作区 `git status` 保持干净。

---

### V-11：多屏非跟随态滚动锚点防跳动 + 展开期流式追加后收起清理内层 `Thought`（Review 修复后新增）

- **对应验证用例**：`event::tests::lx_tool_summary::v10_multi_screen_non_follow_anchor_and_streaming_collapse_e2e`
- **输入内容**：
  - **Part A**：在 Main、`/tasks` Agents、`/tasks` BTW 三个视图均构造超出一屏的历史消息（`total_rows > visible + 1`），滚轮回滚至中部（`follow == false`、`scroll > 0`），视口内呈现可折叠摘要行。
  - **Part B**：展开摘要组 `[Thought(0), Tool(1)]` 并手动展开 `Thought(0)` 后，模拟流式在尾部追加 `Thought(2)`（手动展开）+ `Tool(3)`。
- **验证步骤**：
  1. Part A：在三视图下通过真实鼠标 `Down` + `Up` 展开并再次收起可见摘要行，每步重绘后核查 `scroll` 与摘要头屏幕行号。
  2. Part B：流式追加后点击顶行 `«` 收起整组，校验 `thinking_toggled` 与画面行数。
- **期望结果**：
  1. Part A：三视图下 `scroll` 均不跳回第 0 行，摘要头锚定在原屏幕行不抖动。
  2. Part B：实时重算区间的 `toggle_summary_group` 同时清空 `Thought(0)` 与新增 `Thought(2)` 的 `thinking_toggled`，整组干净收起为 1 行。
- **实测结果**：**PASS**（`v10_multi_screen_non_follow_anchor_and_streaming_collapse_e2e ... ok`）。

---

## 3. 人工目视验收建议（可选）

你可在 `.worktrees/lx-tool-summary-collapse` 运行 `cargo run`，执行 `/resume` 选中刚才 CLI 新建的真实会话 **`sess-18eaf305c3196f30-1`**，直接目视核对：
- [ ] `I'll run the three read-only checks now.` 与最终总结之间，3 次工具调用折叠为 1 行无方块压暗摘要 `» Read 1 file, searched for 1 pattern, ran 1 shell command`（行首 `» ` 与 `● ` / `■ ` 同宽 2 列左对齐）。
- [ ] 点击该摘要行原地展开为 `« Read 1 file, searched for 1 pattern, ran 1 shell command` + 原有 3 张工具卡片，再次点击 `«` 收回 1 行。
- [ ] 点击摘要行右侧空白不触发折叠，拖选摘要文本复制不误触折叠。

---

## 4. Review 修复（P1–P3）与符号终版（`» ` / `« `）全项复验记录

完成 `review.md` 全部 P1–P3 修复（提交 `12284f69`、`e099c749`、`0ac9a0ef`、`a1ee579f`）后，在 `.worktrees/lx-tool-summary-collapse` 执行完整校验：

| 验证命令（`.worktrees/lx-tool-summary-collapse`） | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过（0 差异） |
| `cargo clippy --all-targets -- -D warnings` | 通过（0 errors，0 clippy warnings） |
| `cargo test --lib app::state::lx::chat` | **101 passed, 0 failed** |
| `cargo test --lib app::update::chat` | **606 passed, 0 failed** |
| `cargo test --lib ui::text::agent` | **11 passed, 0 failed** |
| `cargo test --lib ui::main_content::lx` | **875 passed, 0 failed**（5 ignored） |
| `cargo test --lib event::tests::lx_tool_summary` | **10 passed, 0 failed** |
| `cargo build --bin lx-tui` | 通过（0 errors，已用最新代码重编二进制） |

---

## 5. 合并后主工作区复验记录

- **合并提交**：`add02069`（`--no-ff` 合并 `feat/lx-tool-summary-collapse` 至 `dev`，无冲突）。
- **清理**：临时工作区 `.worktrees/lx-tool-summary-collapse`、特性分支及其隔离开发库 `~/.lx-t-dev/db/worktrees/lx-tool-summary-collapse-51ba8e7d/` 已删除；`git worktree list` 仅剩主 checkout。
- **文档同步**：`design.md` / `task.md` 状态与合并记录更新提交为 `fed8324e`。

| 验证命令（主工作区 `dev`） | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过（0 差异） |
| `cargo clippy --all-targets -- -D warnings` | 通过（0 errors；仅 `src/main.rs` 多 target 的既有 Cargo 警告） |
| `cargo test`（全量） | **lib: 6929 passed, 0 failed, 6 ignored**；全部集成测试通过 |
| `cargo build --bin lx-tui` | 通过（0 errors） |

> 合并后全量测试发现 3 个 `event::tests::workspace_history::*` 用例因既有 active-workspace 持久化（`cd3d7938` 起 `Persistence::pump` 会把测试进程 cwd 写入 `workspace` 表）而失败，与本特性无关；已用 `dafdfe35` 将测试夹具初始工作区指向夹具自身的历史路径修复，全量测试恢复绿色。

