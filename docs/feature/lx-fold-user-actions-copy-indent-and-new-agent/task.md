# `lx` 工具大折叠增强、用户消息操作、消息复制去缩进与 `New agent` 显示修复：任务清单

> 对应设计文档：`docs/feature/lx-fold-user-actions-copy-indent-and-new-agent/design.md`
> 审查报告：`docs/feature/lx-fold-user-actions-copy-indent-and-new-agent/review.md`
> 状态：**已合并入 `dev`（T1–T7 全部完成，含 `review.md` P0–P3 评审修复与回归验证全绿）**
> 数据库迁移：**无**

---

## 执行阶段总览与完成状态

```text
Phase 1 (已完成)
  ├─> [x] Track A: New agent 弹窗 lx 显示异常修复（T1, commit d8ac7836）
  └─> [x] Track B: 消息列表折展快捷键清理（T2, commit 41816835）
  │
  ▼
Phase 2 (已完成 + 二次稳定化重构)
  ├─> [x] Track C: 工具大折叠稳定计数重构 + B1 辅助工具折叠 + MCP `<N> <server> call(s)`（T3, commits 43039dcb -> 344d1c8a）
  └─> [x] Track D: 消息列表复制去缩进 + 软换行合并核心底座（T4, commit af030965）
  │
  ▼
Phase 3 (已完成)
  └─> [x] Track E: 用户消息 [c] 一键复制 + 点击/右键操作菜单 + OSC 777 多矩形透传（T5, commit 1c51359b）
  │
  ▼
Phase 4 (已完成 + 评审修复)
  ├─> [x] T6: 受影响测试更新与规范文档同步（commit e77d9547）
  └─> [x] T7: 按 review.md 修复 P0–P3 审查发现并全量精确回归验证
```

---

## Phase 1：`New agent` 显示修复 & 折展快捷键清理

### T1. 修复 `New agent` 弹窗中内置 `lx` 显示为截断绝对路径的 Bug

- **涉及文件**：
  - `src/ui/overlay/new_agent.rs`
  - `src/ui/overlay/new_agent/tests.rs`
  - `src/app/overlay/new_agent/tests.rs`
- **实施步骤**：
  1. **先写复现单测**（`src/ui/overlay/new_agent/tests.rs`）：
     - 构造 `InstalledAgent { kind: AgentKind::Lx, command: "'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat".into() }`，在默认弹窗宽 `48` 下渲染，断言行内完整出现 `lx` 且不包含 `/Users/`、`target/` 或 `…`。
     - 构造超长外部命令别名（如 `AgentKind::OpenCode`, `command: "very-long-custom-opencode-wrapper-binary-name"`），断言左侧 `opencode` 不被压成 `…`、右侧命令在剩余空间内截断且不越界。
  2. **修复渲染实现**（`src/ui/overlay/new_agent.rs`）：
     - 新增 `display_command(agent, label) -> Option<&str>`：`AgentKind::Lx` 恒返回 `None`；其余仅 `agent.command != label` 时返回 `Some(...)`。
     - 重写 `render_row` 宽度分配：先扣除 `marker` 宽度，剩余预算优先全额满足左侧 `label`（仅极窄窗口截断 `label`）；再在 `remain >= 2` 时将右侧 `command` 按 `remain - 1` 经 `text::ellipsize_width` 截断并右对齐。
  3. **补充搜索边界测试**（`src/app/overlay/new_agent/tests.rs`）：
     - 断言搜索 `"target"` / `"debug"` / `"users"` 不误命中带绝对路径的内置 `lx`，而搜索 `"lx"` / `"lxc"` 仍精确命中首位 `lx`。
- **验收标准**：
  - `cargo test ui::overlay::new_agent` 与 `cargo test app::overlay::new_agent` 全绿。

---

### T2. 彻底移除消息列表中的展开/折叠快捷键（`Ctrl+O` 与 `Alt+↑/↓` 选卡）

- **涉及文件**：
  - `src/app/actions.rs`
  - `src/input/mod.rs`
  - `src/app/state/lx/chat.rs`
  - `src/app/state/lx/chat/queries.rs`
  - `src/app/update/pane.rs`
  - `src/app/update/chat/mod.rs`
  - `src/app/update/chat/process.rs`
  - `src/app/update/chat/rewind.rs`
  - `src/app/update/chat/session.rs`
  - `src/ui/text/`（清理残留 `^o` / `Alt+↑/↓` 提示文案）
  - 对应测试：`src/input/tests/process_keys.rs`、`src/app/update/chat/tests/{process_cards,compact,task_page}.rs`、`src/app/update/chat/tests.rs`、`src/app/update/chat/openclaw/tests.rs`、`src/event/tests/lx_tool_summary.rs`、`src/ui/main_content/lx/history/tool/tests/cwd_cards.rs`
- **实施步骤**：
  1. **输入与动作清理**：
     - `src/app/actions.rs`：删除 `LxInput::ToggleToolDetail`、`LxInput::SelectNextTool`；将 `LxInput::SelectPrevTool` 重命名为 `LxInput::RecallQueued`。
     - `src/input/mod.rs`：删除 `route_lx_input` 中 `'o' | 'O' => Some(LxInput::ToggleToolDetail)` 与 `(false, true, KeyCode::Down) => Some(LxInput::SelectNextTool)`；将 `(false, true, KeyCode::Up)` 映射到 `Some(LxInput::RecallQueued)`。
  2. **状态与更新清理**：
     - `src/app/state/lx/chat.rs`：删除 `selected_tool`、`selected_compact` 字段及其初始化/清空代码（同步清理 `rewind.rs`、`session.rs`）。
     - `src/app/update/chat/process.rs` & `mod.rs`：删除 `open_task_for_selected_tool`、`select_adjacent_tool`、`expandable_cards`、`latest_expandable`、`latest_compact_checkpoint`（确认无其余生产调用方后一并清理 `queries.rs` 中的 `tool_hidden_by_collapsed_summary`）；**完整保留** `open_task_page_at`（供末行按 `↓` 与点击运行卡片使用）与 `toggle_tool_detail`（供鼠标点击卡片使用）。
     - `src/app/update/pane.rs`：删除 `ToggleToolDetail` / `SelectPrevTool` / `SelectNextTool` 分支；`RecallQueued` 仅在 Automation 队列非空分支生效，其余情况静默忽略。
  3. **更新存量测试**：
     - `src/input/tests/process_keys.rs`：验证 `Ctrl+O` 与 `Alt+↓` 在 `lx` 路由返回 `None`；`Alt+↑` 路由为 `LxInput::RecallQueued`；`Ctrl+T` / `Ctrl+B` 不受影响。
     - 更新 `process_cards.rs` / `compact.rs` / `task_page.rs` / `lx_tool_summary.rs` / `cwd_cards.rs`：移除对已删函数/字段的断言，确保鼠标点击折展与末行 `↓` / 点击卡片打开任务面板均有完整覆盖。
- **验收标准**：
  - `cargo test input::tests`、`cargo test app::update::chat`、`cargo test event::tests::lx_tool_summary` 全绿，且全局 `search` 确认无死代码/废弃符号残留。

---

## Phase 2：大折叠摘要优化 & 消息复制去缩进底座

### T3. 工具大折叠（`ToolSummary`）稳定计数重构与 B1 辅助工具折叠 `[x]`

- **涉及文件**：
  - `src/ui/text/agent.rs`（`summary_*_count_label`、`summary_busy_label`，MCP 统一 `1 <server> call` / `N <server> calls`）
  - `src/app/state/lx/chat/queries.rs`（`is_summary_collapsible_tool_name` 按 B1 折叠辅助工具）
  - `src/ui/main_content/lx/history/tool_summary.rs` & `cache/signature.rs`
  - 对应测试：`src/ui/text/agent/tests.rs`、`tool_summary/tests.rs`、`history/tests/tool_summary/`、`event/tests/lx_tool_summary.rs`、`queries/tests.rs`
- **最终落地口径**：
  - 移除动态实时 Hint 与思考耗时，改为对齐 `opencode-v2` 的单调稳定计数（仅统计已落定项，无 `(N)` 后缀）；
  - 尚无落定项时显示首个运行项固定短状态词（`Thinking…` / `Reading…` / `Searching…` / `Searching web…` / `Running command…` / `Checking time…` / `Calling <server>…` / `Running <tool_name>…`）；
  - `change_directory`、`inspect_command`、`list_agents`/`close_agent`/`interrupt_agent`/`cancel_agent_input`、`wait_agent`/`preview` 纳入大折叠；`edit`/`apply_patch`/`write`、`ask`/`ask_async`、`update_plan`、`enter_plan`/`request_build`、`spawn_agent`/`send_input`/`resume_agent`/`hybrid_agent` 及异常 Hook 保持独立。

---

### T4. 消息列表复制去缩进与软换行合并（`GridRowMeta` + `SoftWrapJoin`）

- **涉及文件**：
  - `src/ui/markdown_render.rs`（新增 `SoftWrapJoin`、`MdLine.hang_pad`、`MdLine.soft_wrap`）
  - `src/ui/markdown_render/wrap.rs`（`wrap_md_line` 精确标注 `hang_pad` 与 `SoftWrapJoin::Space | Direct`）
  - `src/ui/markdown_render/incremental.rs`（透传新字段）
  - `src/ui/main_content/lx/grid.rs`（新增 `GridRowMeta`、`row_meta` 存储与 `set_row_meta` / `row_meta_at`；同步 `set_code_row`）
  - `src/ui/main_content/lx/history/rows.rs`（`UserTextLine.soft_wrap` 与 `wrap_user_projection` 软换行标注）
  - `src/ui/main_content/lx/history/paint.rs`（`draw_markdown`、`draw_user_text`、`draw_ref_lines`、思考块等写入 `GridRowMeta`）
  - `src/ui/main_content/lx/history/tool_summary.rs`（摘要头写入 `GridRowMeta`）
  - `src/ui/main_content/lx/history/tool/`、`user_shell.rs`、`system_card.rs`、`hook_card.rs`（工具/命令/系统卡/Diff 卡写入精确 `content_min_col` 与 `selectable`）
  - `src/ui/main_content/lx/selection.rs`（`effective_row_bounds`、`paint_selection`、`unit_cell_range_opt`、`copy_text` 去缩进与软换行拼接）
  - 测试：`src/ui/main_content/lx/selection/tests.rs`、`src/ui/main_content/lx/tests/selection_copy.rs`、`src/ui/markdown_render/tests.rs`
- **实施步骤**：
  1. **先补复现单测**（`src/ui/main_content/lx/tests/selection_copy.rs`）：
     - 助手多行软折段落拖选复制：不应含 2 列前导空格，且软换行合并为单行逻辑文本；
     - 嵌套 Markdown 列表跨行拖选：去掉 `STEP_GUTTER`（2 列）与续行悬挂对齐空白，但保留嵌套列表相对缩进（`  - subitem`）；
     - 中文/长英文无空格词软折：硬切续行无缝拼接（不插多余空格）；
     - 用户消息多行拖选：去掉 `> ` 与 2 列续行缩进，软折还原为原段落，硬换行保留 `\n`；
     - 代码块多行拖选：保持现有行为（去掉 `▎`、完整保留代码自身缩进与空行、不合并换行）；
     - 展开的思考块 / 工具卡树体多行拖选：去掉树前缀（`├─ ` / `└─ ` / `│  `）与 `  │  ` 纯分隔行；
     - 视觉高亮断言：`paint_selection` 不对 `col 0..content_min_col` 施加 `REVERSED`；三击选行仅选 `[content_min_col, max_allowed - 1]`。
  2. **实现 `SoftWrapJoin` 与 `MdLine` / `UserTextLine` 标注**：
     - 在 `wrap_md_line` 中区分空白断行（`SoftWrapJoin::Space`）与超宽硬切（`SoftWrapJoin::Direct`），续行写入 `hang_pad = cont_indent`；
     - 在 `wrap_user_projection` 中按同规则给 `UserTextLine` 写入 `soft_wrap`。
  3. **实现 `GridRowMeta` 与全量绘制路径登记**：
     - 在 `Grid` 中维护 `row_meta: Vec<GridRowMeta>`，与 `cells` 同生命周期；
     - 为所有 `history/paint.rs`、`tool_summary.rs`、`tool/*.rs`、`user_shell.rs`、`system_card.rs` 等绘制路径写入精确 `GridRowMeta`（注意表格行继续走 `GridTableRow`，不受干扰；代码块行经 `set_code_row` 自动同步 `selectable = false` 或 `content_min_col = bar_col + 1`）。
  4. **升级 `selection.rs`**：
     - 引入 `effective_row_bounds`，统一驱动 `paint_selection`、`unit_cell_range_opt`、`copy_text`；
     - 在 `copy_text` 中维护跨分块（`COPY_CHUNK_ROWS = 256`）的 `prev_reached_end` 状态，按三条件（`soft_wrap != None && prev_reached_end && started_at_content_min`）执行逻辑行拼接；
     - 保留宽字符边界对齐 `table::align_wide_char_cols`（夹在 `[content_min_col, max_allowed - 1]` 内，绝不越界回退到装饰槽）。
- **验收标准**：
  - `cargo test ui::markdown_render`、`cargo test ui::main_content::lx::selection`、`cargo test ui::main_content::lx::tests::selection_copy` 全绿。

---

## Phase 3：用户消息操作增强（`[c]` 一键复制 + 点击/右键操作菜单）

### T5. 实现用户消息 `[c]` 按钮、动作菜单、三个动作与嵌套右键透传

- **涉及文件**：
  - **文本与常量**：`src/ui/text.rs`（`MENU_USER_COPY = "Copy"`、`MENU_USER_EDIT_IN_INPUT = "Edit in input"`、`MENU_USER_FORK_FROM_HERE = "Fork from here"`）
  - **粘贴芯片解码 & 可撤销替换**：
    - `src/app/paste/`（新增/导出 `decode_folded_pastes(raw: &str) -> String`）
    - `src/app/state/lx/`（在 `Lx` / composer 编辑器上新增 `replace_text_undoable(&mut self, text: &str)`）
  - **卡片与菜单状态模型**：
    - `src/app/state/lx/chat/cards.rs`（新增 `CardTarget::UserCopy`、`CardTarget::UserAction`）
    - `src/app/overlay/mod.rs`（新增 `MenuAction::LxUserCopy`、`LxUserEditInInput`、`LxUserForkFromHere`）
    - `src/app/update/chat/fork.rs`（抽取 `pub fn fork_from_message(state, pane, message_id) -> bool`）
    - `src/app/update/chat/user_actions.rs`（新建模块：集中处理 `copy_user_message`、`edit_user_message_in_input`、`open_user_message_menu`，保持职责内聚）
    - `src/app/update/menu/`（路由新增的三个 `MenuAction`）
  - **渲染与命中几何**：
    - `src/ui/main_content/lx/history/cards.rs`（新增 `CardKind::UserCopy`、`CardKind::UserAction`）
    - `src/ui/main_content/lx/history/rows.rs`（`wrap_user_projection` 支持首行可用宽度 `first_line_width`）
    - `src/ui/main_content/lx/history/snapshot.rs`（共享 `user_first_line_width(width)`，登记 `UserCopy` 与 `UserAction` 区域，维持命中优先级：`UserCopy` > `UserPaste` > `UserMessage` > `UserAction`）
    - `src/ui/main_content/lx/history/paint.rs`（首行右端绘制 `[c]`，并将首行 `GridRowMeta.content_max_col` 设为 `[c]` 左缘减 1 列）
    - `src/ui/main_content/lx/history_hit.rs`（导出 `user_action_target_at` 与 `visible_user_message_rects`）
  - **鼠标事件与嵌套 `OSC 777;lx-rc` 多矩形透传**：
    - `src/event/mouse/drag.rs` & `press/lx.rs`（左键点击释放无拖动时执行 `UserCopy` 或打开 `UserAction` 菜单；右键命中用户消息直接打开 `UserAction` 菜单）
    - `src/event/standalone_osc.rs`（`desired_right_click_zones` 收集可见用户消息矩形 + 原有输入芯片/选区/浮层，发送 `;` 分隔多矩形 `OSC 777;lx-rc`）
    - `src/terminal/mod.rs`（`lx_right_click_zones: Vec<Rect>`，向后兼容解析单矩形与多矩形 `OSC 777;lx-rc`，新增 `contains_lx_right_click`）
    - `src/event/mouse/press/lx.rs`（`forward_nested_lx_right_click` 改调 `contains_lx_right_click`）
- **实施步骤**：
  1. 实现 `decode_folded_pastes` 与 `replace_text_undoable` 及其单元测试（验证多芯片解码、嵌套/转义闭合标签还原、非芯片原文不变、覆盖草稿后 `Undo` 精确还原原草稿）。
  2. 实现用户消息首行 `[c]` 布局共享函数 `user_first_line_width(width)`，接入 `rows.rs`、`snapshot.rs`、`paint.rs`（同步设 `content_max_col`）与 `history_hit.rs`；确保窄屏（`< 7` 列）平滑隐藏 `[c]` 且不越界。
  3. 在 `app/update/chat/fork.rs` 抽取 `fork_from_message`，新建 `app/update/chat/user_actions.rs` 实现三个动作与视图能力裁剪矩阵（Main / Web / Subagent / BTW / External）。
  4. 接入 `Overlay::Menu`（`MenuAction::LxUser*`）与左键释放/右键按下路由；确保拖选、双击选词、三击选行、点击芯片、点击 `… N more lines` 绝不误弹菜单。
  5. 升级 `OSC 777;lx-rc` 为多矩形列表，打通嵌套 `lx` 窗格内右键用户消息透传，同时保证右键历史空白区仍弹出外层窗格菜单。
  6. 编写外部单元测试覆盖：
     - `[c]` 渲染、窄宽隐藏、点击复制解码芯片并弹 `pane.lx.toast` 且保留已有选区；
     - 拖选覆盖首行时 `[c]` 不反显、不进剪贴板；
     - 左键单击用户消息正文弹菜单（拖选松开不弹、点芯片展开不弹、点 fold hint 不弹）；
     - 右键用户消息弹菜单（含右侧 `Web` Tab 与嵌套 `lx` 透传测试）；
     - 视图裁剪断言：Main 本地显示 3 项，Web/Subagent/BTW 显示 2 项（无 Fork），External 仅显示 `Copy`；
     - `Edit in input` 覆盖草稿并验证一次 `Undo` 完整恢复旧草稿；
     - `Fork from here` 在空闲时派发 `Effect::ForkSession { before_message_id: Some(id) }`，流式忙碌时弹 `LX_FORK_BUSY` Warning Toast；
     - `terminal/tests.rs` & `standalone_osc/tests.rs` 验证多矩形 `OSC 777;lx-rc` 编码、解析、去重与退出清空。
- **验收标准**：
  - `cargo test app::update::chat`、`cargo test ui::main_content::lx`、`cargo test event::standalone_osc`、`cargo test terminal::tests`、`cargo test event::tests::right_web` 全绿。

---

## Phase 4：规范同步与全链路验证

### T6. 文档同步与精确回归校验

- **涉及文件**：
  - `docs/standards/tui-design-requirements.md`（同步更新四项最新规范：大折叠摘要与 Hint、移除 `Ctrl+O` 与 `Alt+↑/↓` 选卡、用户消息 `[c]` 与 `Message Actions` 菜单、消息列表去缩进/软换行复制口径、`New agent` 内置 `lx` 展示规则）
  - `docs/standards/project-directory-structure.md`（若新增 `src/app/update/chat/user_actions.rs`，补充模块说明）
- **验证命令清单**（执行阶段优先经 `rtk` 封装，失效时退回原命令）：
  1. `cargo fmt --check`
  2. `cargo clippy --all-targets -- -D warnings`
  3. 精确单测套件：
     - `cargo test ui::overlay::new_agent`
     - `cargo test app::overlay::new_agent`
     - `cargo test ui::main_content::lx`
     - `cargo test ui::markdown_render`
     - `cargo test input::tests`
     - `cargo test app::update::chat`
     - `cargo test app::update::menu`
     - `cargo test terminal::tests`
     - `cargo test event::standalone_osc`
     - `cargo test event::tests::lx_tool_summary`
     - `cargo test event::tests::right_web`
     - `cargo test event::tests::paste_menu`
  4. 最终交付给用户通过 `cargo run` 进行 TUI 真实终端视觉与交互确认。

---

### T7. 按 `review.md` 执行 P0–P3 评审修复与精确回归 `[x]`

- **P0 修复**：
  - P0-1：修复 `cwd_cards.rs`、`hook_events.rs`、`external_list.rs` 受 `344d1c8a` 影响的 3 处回归测试；
  - P0-2：修复 Automation `Fork from here` 缺少忙碌检查及 RPC 返回前清空草稿导致失败丢草稿的问题。
- **P1 修复**：
  - P1-1：`user_first_line_layout` 要求 `first_avail >= 2`（`content_width >= 8`）才展示 `[c]`，消除窄屏 CJK 丢字；
  - P1-2：修复用户消息正文双击选词 / 三击选行与单击弹菜单的冲突；
  - P1-3：更新 `src/skills/assets/lx-guide/references/commands-and-mentions.md:114` 移除已删的 `Ctrl+O` / `Alt+↑/↓`；
  - P1-4：已完成 `design.md` 与 `task.md` 同步更新。
- **P2 修复**：
  - P2-1：`tool_summary_header_signature` 补哈希 `is_attached_tool_hook(event)` 并移除废弃的思考时间戳哈希；
  - P2-2：`visible_user_message_rects` 排除顶部置顶覆盖行，`terminal/mod.rs` 为 `OSC 777;lx-rc` 增加矩形上限保护；
  - P2-3：`mcp_server_name` 将 `"all servers"` 归一化为 `"mcp"`；
  - P2-4：`copy_text` 的 `started_at_content_min` 改用宽字符对齐后的 `clamped_col0`；
  - P2-5：`tool_summary::SummaryLine` 记录真实 `soft_wrap: SoftWrapJoin`；
  - P2-6：清理 `docs/standards/tui-design-requirements.md:127` 与 `docs/standards/lx-message-block-display.md:159,567` 残留 `Ctrl+O`；
  - P2-7：删除死函数 `tool_hidden_by_collapsed_summary` 与 `capitalize_ascii_sentence`。
- **P3 修复**：
  - P3-1：`draw_assistant_ref_lines` 补充 `GridRowMeta`；
  - P3-2：`New agent` `display_command` 过滤空白且 `remain == 2` 时不渲染 `" …"`；
  - P3-3：`user_copy_at_source` 校验 `m.role == "user"`、`Edit in input` 过滤非普通聊天消息；
  - P3-4：清理源码与测试中的过期注释。
