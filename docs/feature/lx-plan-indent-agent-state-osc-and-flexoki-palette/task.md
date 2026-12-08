# 执行任务清单：`lx` Plan 悬挂缩进、左侧 Agent 状态 OSC 同步与 Flexoki Dark 阅读色板

> 状态：**已完成 Phase 1–4 全部任务与校验（待用户确认是否合并至 `dev`）**
> 关联设计：[design.md](design.md)
> 目标目录：`docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/`

---

## Phase 1：`Plan`（`update_plan`）工具卡片 4 列悬挂缩进与词边界软折行

### Task 1.1：实现词边界软折行与 4 列悬挂缩进排版
- **目标文件**：`src/ui/main_content/lx/history/tool/plan.rs`
- **关键改动**：
  1. 新增常量 `MARKER_COLS = 4`、`MIN_HANG_BODY_WIDTH = 4`；
  2. 新增纯函数 `wrap_step_text(text: &str, max_width: usize) -> Vec<String>`：
     - 支持中英文混排词边界软折行（ASCII 空白、CJK 双宽字符边界、中文标点后允许折行；避免 `Esc`、`PendingTurnAction` 等英文单词在行尾被硬劈）；
     - 折行处跳过续行前导 ASCII 空格，确保续行正文首字严格对齐第 9 列；
     - 单个超宽 token 安全按显示列硬切，绝不切断宽字符；空字符串返回 `vec![String::new()]`；
  3. 改造 `nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node>`：
     - 通过 `tree::content_width(width)` 计算可用内容宽 `body_width`；
     - `body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH`（`>= 8`）时，将每条步骤按 `text_width = body_width - 4` 预折行：首行 `[Segment("{marker} ", marker_style), Segment(chunk, step_style)]`，续行 `[Segment("    ", step_style), Segment(chunk, step_style)]`；
     - `body_width < 8` 时降级为原单行逻辑，交给 `tree::layout` 安全硬折行；
  4. `rows`、`draw`、`draw_body` 统一向 `nodes(view, width)` 传入各自实际宽度，确保单卡与 `GroupMode::Snapshot` 行数/绘制完全一致。
- **验收标准**：
  - 截图中 `[>] 实施 ...、Esc LIFO ...` 折行后，`Esc` 完整移至下一行并严格对齐 `实施` 左缘（`TREE_PAD` 5 列 + 4 列空白 = 9 列）；
  - 任意宽度 `[0, 1, 2, 4, 5, 7, 8, 9, 10, 20, 30, 40, 120]` 下 `plan::rows == draw` 推进总行数。

### Task 1.2：补齐 Plan 悬挂缩进与合并快照回归测试
- **目标文件**：
  - `src/ui/main_content/lx/history/tool/plan.rs`（`mod tests`）
  - `src/ui/main_content/lx/history/tool/tests/command_cards.rs`
  - `src/ui/main_content/lx/history/tests/tool_grouping.rs`
- **关键改动**：
  1. 新增测试验证 4 列悬挂缩进（续行前缀为 `TREE_PAD + "    "`）与英文词边界不断词（`、Esc LIFO`）；
  2. 新增极窄屏降级测试（`width = 0..=12`）验证 `rows == draw` 且无 `U+FFFD`；
  3. 更新/新增 `GroupMode::Snapshot` 测试，验证多次 `update_plan` 合并后最新快照同样具备 4 列悬挂缩进且布局总行数与渲染行数一致。
- **阶段验证**：
  - `cargo test ui::main_content::lx::history::tool::plan`
  - `cargo test ui::main_content::lx::history::tool::tests::command_cards`
  - `cargo test ui::main_content::lx::history::tests::tool_grouping`

---

## Phase 2：左侧 `Agents` 状态同步（`OSC 777;lx-state` + `Lx::agent_state()`）

### Task 2.1：补全 `Lx::agent_state()` 状态真源口径
- **目标文件**：
  - `src/app/state/lx/btw.rs`
  - `src/app/state/lx.rs`（当前 998 行，**严格控制在 ≤ 1000 行**）
- **关键改动**：
  1. 在 `LxBtw` 上新增 `pub fn has_active_work(&self) -> bool`（检查任意线程 `thread.is_loading() || thread.compact.is_running()`）；
  2. 更新 `Lx::agent_state(&self)`：
     - `Blocked` 新增 `self.chat.status.blocked_subagents > 0`；
     - `Working` 新增 `self.detail_rewind.is_executing() || self.background_tasks > 0 || self.btw.has_active_work()`；
     - 保持 `(!self.chat.main_stopped && self.agents.running_count() > 0)` 语义；
  3. 用 `wc -l src/app/state/lx.rs` 核验不超过 1000 行（若超限则同步抽离辅助保持红线内）。

### Task 2.2：抽离 `src/event/standalone_osc.rs` 并接入 `OSC 777;lx-state`
- **目标文件**：
  - `src/event/standalone_osc.rs` *(新增)*
  - `src/event/mod.rs`（注册 `mod standalone_osc;`）
  - `src/event/standalone.rs`（当前 969 行 → 净降至 ~795 行）
- **关键改动**：
  1. 将 `standalone.rs` 中原有的 `OSC 777` 同步代码（`is_nested_lx_pane`、`desired_right_click_zone`、`sync_right_click_zone`、`reset_right_click_zone`、`next_session_osc_sequence`、`sync_session_osc`、`standalone_local_session_id`、`next_cwd_osc_sequence`、`sync_cwd_osc`、`reset_cwd_osc`、`standalone_local_cwd`）迁移到 `src/event/standalone_osc.rs`；
  2. 在 `standalone_osc.rs` 中新增 `next_state_osc_sequence`、`standalone_agent_state`、`sync_state_osc`、`reset_state_osc`：
     - 仅在 `state.nested_in_tui` 为真且状态真实变化时发射 `\x1b]777;lx-state;<working|blocked|idle>\x07`；
     - 退出清理时发送 `\x1b]777;lx-state;none\x07`；
  3. 在 `standalone.rs` 主循环新增 `let mut last_state_osc: Option<AgentState> = None;` 与 `standalone_osc::sync_state_osc(&mut last_state_osc, state);`，退出时调用 `standalone_osc::reset_state_osc(state.nested_in_tui);`。

### Task 2.3：外层 `Terminal` 解析与 `feed_pane` / 轮询 / 清理接入
- **目标文件**：
  - `src/terminal/mod.rs`
  - `src/app/update/pane/runtime.rs`
  - `src/event/session.rs`
- **关键改动**：
  1. `src/terminal/mod.rs`：
     - `ClearWatcher` 新增 `lx_agent_state_update: Option<Option<AgentState>>`，在 `osc_dispatch` 中解析 `[b"777", b"lx-state", payload]`（支持 `working`/`blocked`/`idle`/`none`，非法值忽略）；
     - `Terminal` 新增 `lx_agent_state`、`lx_agent_state_update` 及访问/清理方法 `lx_agent_state()`、`take_lx_agent_state_update()`、`clear_lx_agent_state()`；
     - 退出备用屏（`!ALT_SCREEN`）时自动清空 `lx_agent_state`；
  2. `src/app/update/pane/runtime.rs`：
     - `feed_pane` 消费 `take_lx_agent_state_update()`：当 `is_running_lx` 且状态变化时实时覆写 `pane.agent.state`（并在变 `Working` 时刷新 `state.agent_last_working_at`）；
     - `update_pane_agent`（切为 `None` 或非 `Lx` Agent）与 `mark_pane_exited` 调用 `pane.terminal.clear_lx_agent_state()`；
  3. `src/event/session.rs`：
     - `poll_active_agents_with_tracker` 在 `snap.kind == AgentKind::Lx` 时优先使用 `pane.terminal.lx_agent_state()`，缺失时回退原 `arbitrate_state` 抓屏结果；
     - 非激活标签页后台轮询筛选条件纳入 `pane.terminal.lx_agent_state() == Some(AgentState::Working)`。

### Task 2.4：补齐复现与全链路回归测试
- **目标文件**：
  - `src/terminal/tests.rs`（或同模块测试文件）
  - `src/event/standalone.rs` / `src/event/standalone_osc.rs` 对应测试
  - `src/app/update/pane/runtime_tests.rs`
  - `src/ui/left_panel/tests/mod.rs`
- **关键改动**：
  1. **核心 Bug 复现回归测试**：主 Agent 流式工作 + 打开后台管理面板（屏幕仅含后台管理底栏、无 `Working...`）→ 经 `OSC 777;lx-state;working` 后，`pane.agent.state == AgentState::Working` 且 `left_panel` 渲染绿色 `●`；
  2. `Lx::agent_state()` 全分支单测（含 `background_tasks`、`btw`、`detail_rewind`、`blocked_subagents`、`main_stopped`）；
  3. `Terminal` 解析/忽略非法载荷/退出备用屏清空、`update_pane_agent` 切换与退出清空、以及旧版无 OSC 回退抓屏的兼容测试。
- **阶段验证**：
  - `cargo test terminal::`
  - `cargo test event::standalone`
  - `cargo test app::update::pane::runtime`
  - `cargo test ui::left_panel::tests`

---

## Phase 3：`lx` 消息列表 Flexoki Dark（V2 纸墨暖灰）阅读色板改造

### Task 3.1：定义 Flexoki Dark 阅读色板与正文/用户消息语义 Token
- **目标文件**：
  - `src/ui/style/markdown.rs`
  - `src/ui/style/lx.rs`
  - `src/ui/style.rs`
- **关键改动**：
  1. `src/ui/style/markdown.rs`：
     - 将 `mod github_dark` 替换为 `mod flexoki_dark`（完整 12 色：`BODY #cecdc3`、`STRONG #e6e4d9`、`QUOTE #9f9d96`、`COMMENT #878580`、`RULE #6f6e69`、`LINK #5e9ac9`、`CONSTANT #66a0c8`、`ENTITY #a699d0`、`KEYWORD #d87166`、`STRING #7db8ae`、`TASK_DONE #879a39`、`TASK_OPEN #d0a215`）；
     - 新增 `pub fn md_read_body() -> Style`；
     - 更新全部 `md_read_*` 与 `code_*` 函数（不触碰任何 `markdown_*` 编辑器高亮函数）；
  2. `src/ui/style/lx.rs`：
     - `chat_step_mark_running_body` / `chat_step_mark_done_body` / `chat_step_label_running_body` / `chat_step_label_done_body` 改用 `super::md_read_body()`（运行中标记仍保留 `BOLD`）；
     - 新增 `pub fn chat_user_text_with(bg: Style) -> Style`（`super::md_read_body().patch(bg)`）；
  3. `src/ui/style.rs` 重导出 `md_read_body` 与 `chat_user_text_with`（`style::text()` 保持 `Style::default()` 绝不动）。

### Task 3.2：阅读渲染管线与 `lx` 消息绘制全面接入 `md_read_body()`
- **目标文件**：
  - `src/ui/markdown_render.rs`
  - `src/ui/markdown_render/inline.rs`
  - `src/ui/markdown_render/table.rs`
  - `src/ui/markdown_render/code_block.rs`
  - `src/ui/markdown_render/diagram/mod.rs`
  - `src/ui/main_content/lx/history/paint.rs`
  - `src/ui/main_content/lx/history/sticky.rs`
  - `src/ui/main_content/lx/history/tool/plan.rs`（`PlanStepView::Pending => style::md_read_body()`）
- **关键改动**：
  1. `inline.rs`：
     - `flush()` 使用 `style::md_read_body()`；
     - 修复 `build_spans_and_links` 的 `patch_base` 合并，防止引用块内普通/粗体文本的 `fg` 覆写引用色 `#9f9d96`；
     - 修复 `push_nested_spans`，防止外层斜体/删除线（`#cecdc3`）覆写内层粗体（`#e6e4d9`）或链接色；
  2. `markdown_render.rs`、`table.rs`、`code_block.rs`、`diagram/mod.rs` 将阅读侧 `style::text()` / `Style::default()` 统一替换为 `style::md_read_body()`；
  3. `paint.rs`（`UserSpanKind::Plain`）与 `sticky.rs`（`render_sticky_prompt_with_style` 置顶文本）改用 `style::chat_user_text_with(bg)`。

### Task 3.3：更新色板与渲染单测、补充边界回归测试
- **目标文件**：
  - `src/ui/style/tests.rs`
  - `src/ui/markdown_render/tests.rs`（及 `code_block/tests.rs`、`diagram/tests.rs`、`hang_prefix/tests.rs` 等受影响断言）
  - `src/ui/main_content/lx/history/tests/`（用户消息 / 置顶行颜色验证）
- **关键改动**：
  1. 更新 `src/ui/style/tests.rs` 中阅读色板断言为 Flexoki Dark V2 全部精确 RGB 值，并更新 `step_roles_use_distinct_colors` 验证正文圆点 = `#cecdc3`；
  2. 保持 `markdown_palette_is_disjoint_from_chat_steps` 与 `editor_palette_stays_ansi_and_independent_from_reading` 全绿；
  3. 新增 `blockquote_keeps_quote_fg_over_flexoki_body` 与 `nested_emphasis_preserves_strong_fg_inside_italic` 回归测试；
  4. 更新 `markdown_render` 子测试中期待普通阅读文本为 `style::text()` 的断言为 `style::md_read_body()`。
- **阶段验证**：
  - `cargo test ui::style::tests`
  - `cargo test ui::markdown_render`
  - `cargo test ui::main_content::lx::history`

---

## Phase 4：项目规范同步与全量校验

### Task 4.1：同步更新项目规范文档
- **目标文件**：
  - `docs/standards/tui-design-requirements.md`
  - `docs/standards/lx-message-block-display.md`（核对相关章节同步更新）
  - `docs/standards/project-directory-structure.md`（如新增 `src/event/standalone_osc.rs`，同步补录目录清单）
- **关键改动**：
  1. 更新 `tui-design-requirements.md` 中的阅读色板规则（由 GitHub Dark 切换为 Flexoki Dark V2 纸墨暖灰色板及正文/圆点/用户消息同步范围，保留编辑器色板独立性与工具翡翠绿隔离约束）；
  2. 补充 `OSC 777;lx-state` 嵌套状态同步协议说明与 `Plan` 卡片 4 列悬挂缩进说明。

### Task 4.2：全量校验与红线审计
- **执行检查**：
  1. 核查所有改动/新增生产文件行数 `wc -l` 均严格 `<= 1000`；
  2. 核查无新增 `unwrap()`/`expect()` 于生产代码、无中文文案泄漏到 TUI 界面；
  3. 执行全量格式、静态检查与测试：
     ```bash
     cargo fmt --check
     cargo clippy --all-targets -- -D warnings
     cargo test
     ```
  4. 同步回写本 `design.md` 与 `task.md` 的完成状态（并告知用户通过 `cargo run` 交互确认 TUI 外观与后台面板状态效果）。

---

## Phase 5（补充迭代）：S1 · Flexoki Ink Unified 思考 / 工具 / `◆` 系统事件低眩光色板

### Task 5.1：落地 S1 步骤与系统事件色板并更新全量测试与规范
- **目标文件**：`src/ui/style/lx.rs`、`src/ui/style.rs`、`src/ui/style/tests.rs`、`src/ui/main_content/lx/history/{mod,compact,model_switch,permission_switch,cwd_switch,rewind,recap,hook_event,usage,paint,sticky,tool/cwd}.rs` 及对应单测、`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`、`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`、`docs/standards/{tui-design-requirements.md,lx-message-block-display.md}`、`docs/feature/.../{design.md,verification.md}`
- **完成状态**：**已完成并通过校验**（`fmt` / `clippy` / `ui::` 2109 passed / `lx_tool_summary` 11 passed / 新 PTY E2E 5/5 passed / 旧工具错误 PTY E2E 8/8 passed，所有生产文件 ≤ 1000 行，并重新构建 `./target/debug/lx` 与 `./target/debug/lxc`）。

---

## Phase 6（最终定版）：H1-Soft（Crisp Slate 阅读 + 柔化步骤/系统/错误色，`sysBold = true`）

### Task 6.1：恢复 H1 阅读色板并将工具/思考/`◆`/红黄错警柔化至低眩光区间，复测全部单测与 E2E
- **目标文件**：`src/ui/style/{markdown,lx,tests}.rs`、`src/ui/style.rs`、`src/ui/main_content/lx/**` 受影响单测、`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`、`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`、`docs/standards/{tui-design-requirements.md,lx-message-block-display.md}`、`docs/feature/.../{design.md,verification.md}`
- **完成状态**：**已完成并通过校验**（`fmt` 0 diff、`clippy --all-targets -- -D warnings` 0 errors、`ui::` 2109 passed、`lx_tool_summary` 11 passed、新 PTY E2E 5/5 passed、旧工具错误 PTY E2E 8/8 passed，重新构建 `./target/debug/lx` 与 `./target/debug/lxc`）。


