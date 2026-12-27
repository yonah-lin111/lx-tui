# lx-tui 交互与视觉综合优化任务清单（Task Checklist）

- **状态**：已合并至 `dev`（工作区与分支已清理）
- **对应设计文档**：`docs/feature/lx-ux-fold-plan-qa-polish/design.md`、`docs/feature/lx-ux-fold-plan-qa-polish/review.md`
- **实施顺序原则**：先独立、低耦合模块（1/2/3/6），再做状态机联动较深的模块（5 -> 4），每完成一组即跑定向 `cargo test`，全部完成后执行精确 clippy / fmt / 回归验证。
- **执行与交付硬约束（用户已明确授权与要求）**：
  1. **Git Worktree 隔离开发**：进入 Build 模式后先在 `.worktrees/lx-ux-fold-plan-qa-polish` 新建 git worktree（基于当前分支新建 feature 分支），并调用 `change_directory` 切入该工作区后再编写代码；同时把当前 `docs/feature/lx-ux-fold-plan-qa-polish/` 文档带入工作区。
  2. **代码检索 MCP 初始化与使用**：在新建 `.worktrees/lx-ux-fold-plan-qa-polish` 工作区后对新工作区初始化 `codebase-memory-mcp` 并结合 `codegraph` 分析代码结构与引用关系。
  3. **逐任务提交（Commit per Task/Phase）**：每完成一个 Phase（含对应单元测试并通过验证）即在 worktree 分支做一次清晰、原子化的 `git commit`。
  4. **测试驱动验收**：每个 Phase 完成后必须编写/更新外部单元测试并运行通过；全部完成后运行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与全量受影响测试。
  5. **Subagent 约束**：需要大量搜索时仅允许委派 `explorer`（最大并行 3 个），**禁止委派其他类型的 subagent**（所有编码、测试与 git 操作由主 agent 直接完成）。
  6. **完成后询问合并**：所有 Phase 提交并验证完毕后，汇报完整变更与测试结果，询问用户是否合并回目标分支（未经确认不执行合并）。

---

## Phase 1：统一 lx 消息列表大折叠（移除写操作大折叠）

- [x] **T1.1 合并分组模型（`src/app/state/lx/chat/queries.rs`, `src/app/state/lx/chat.rs`）**
  - 删除 `SummaryGroupKind`、`is_write_collapsible_tool_name`、`is_write_collapsible_tool`、`step_summary_group_kind`。
  - 新增纯分类函数 `is_write_tool_name(name: &str) -> bool`（`edit | apply_patch | write`），仅供 diff 统计与缓存指纹使用。
  - 更新 `is_summary_collapsible_tool_name`：移出 `edit`/`apply_patch`/`write` 的排除项，使所有常规工具（读/搜/写/命令/MCP/skill）归入唯一大折叠；继续排除 `ask`/`ask_async`/`update_plan`/`enter_plan`/`request_build`/`spawn_agent`/`send_input`/`resume_agent`/`hybrid_agent` 及带异常工具 Hook 的调用。
  - 简化 `SummaryGroupScan`（移除 `kind`）、`scan_summary_group_in`（统一 `tool_count >= 1` 门槛、不再隔离读/写组）、`find_summary_anchor_step` 与 `toggle_summary_group`。
  - 同步 `src/app/state/lx/chat.rs` 导出列表。

- [x] **T1.2 更新摘要渲染与缓存指纹（`src/ui/main_content/lx/history/tool_summary.rs`, `cache/signature.rs`, `src/ui/text/agent.rs`）**
  - `tool_summary.rs`：将 `SummaryStats::is_write_group` 改为 `has_writes`；`collect_stats` 通过 `is_write_tool_name` 置位 `has_writes = true` 并照常累计 `edit_done`/`write_done`/`added_lines`/`removed_lines`/`counts_unknown`；`summary_prefix` 恒用 `» ` / `« `；`build_parts` 在 `stats.has_writes` 为真时末尾附加 `+A -R`（或 `+?`）。
  - `src/ui/text/agent.rs`：删除 `WRITE_SUMMARY_COLLAPSED_PREFIX`（`"± "`）。
  - `src/ui/main_content/lx/history/cache/signature.rs`：`step_signature` 简化为仅判 `is_collapsible_tool(call)`；`tool_summary_header_signature` 改调 `is_write_tool_name(&call.name)`。
  - `docs/standards/tui-design-requirements.md`：同步大折叠规则描述。

- [x] **T1.3 更新并补充 Phase 1 外部测试**
  - 更新 `src/app/state/lx/chat/queries/tests.rs`、`src/ui/main_content/lx/history/tool_summary/tests.rs`、`src/ui/main_content/lx/history/tests/tool_summary/mod.rs`、`streaming.rs`、`src/ui/text/agent/tests.rs`。
  - 新增/核验用例：
    - 单个 `edit`/`write` 独立成 `» 1 edit +A -R`；
    - `read + edit + exec_command + write` 连续步骤合并为单个 `» ` 大折叠且包含 `+A -R`；
    - 展开后切换为 `« `，点击摘要头可整组展开/折叠并正确清理嵌套槽位；
    - 带异常 Hook 的 `edit` 仍保持独立不被折叠。
  - 验收命令：`cargo test tool_summary`、`cargo test queries::tests`、`cargo test ui::text::agent::tests`

---

## Phase 2：系统提示词关键正文规范（`lx-32` -> `lx-33`）

- [x] **T2.1 更新基础系统提示词（`src/chat/prompt.rs`）**
  - 递增 `PROMPT_VERSION`：`"lx-32"` -> `"lx-33"`。
  - 重写 `## Responsiveness`（纯英文）：
    - 严禁内心独白与工具播报（`"I will call X"`, `"Let me check Y"`, `"Now I'll edit Z"`）；
    - 明确要求在多步任务的关键阶段边界（根因/架构调查完毕切入编辑前、关键权衡/阻塞点、核心实现完毕切入验证前）输出简明结构化实质正文（短标题或 2-3 条结论要点），防止整轮坍缩为单个不透明大折叠；
    - 简单单步查询不强行加中间正文；绝不在阶段小结后不继续干活就结束回合。
  - 确认 `src/app/state/lx/chat/queries.rs` 的 `is_absorbable_commentary_step` 保持不变。

- [x] **T2.2 更新 Phase 2 外部测试（`src/chat/prompt/tests.rs`）**
  - 更新 `PROMPT_VERSION == "lx-33"` 断言。
  - 更新 `prompt_enforces_phase_driven_commentary_and_self_contained_final`，验证反独白与关键阶段实质正文约束，确认 `model_facing_prompts_are_english_only` 与大小预算（`<= 12 KiB` / `<= 16 KiB` / `<= 2000 UTF-16`）全绿。
  - 验收命令：`cargo test chat::prompt::tests`

---

## Phase 3：Todo Item 与 lx Plan 完成项添加删除线

- [x] **T3.1 新增已完成正文删除线样式（`src/ui/style/todo.rs`）**
  - 保持 `todo_status_done()` 为 `muted()`（无 `CROSSED_OUT`），服务 `[x]`、`P(n)`、树连线、圆点、标签等结构元素。
  - 新增 `pub fn todo_text_done() -> Style { muted().add_modifier(Modifier::CROSSED_OUT) }`。
  - 更新 `todo_type_prefix(color, status)`：当 `status == TodoStatus::Done` 时返回 `todo_text_done()`。

- [x] **T3.2 更新全部 4 处 Todo/Plan 渲染位**
  - `src/ui/main_content/lx/history/tool/plan.rs`：
    - `PlanStepView::Completed` 使用 `(style::todo_status_done(), style::todo_text_done())`；
    - **关键修复**：多行折行续行的 `hang_pad` 改为无删除线样式（`style::text()`），严禁在缩进空白上画删除线。
  - `src/ui/right_panel/todo/item.rs`：
    - `text_style(TodoStatus::Done)` 返回 `style::todo_text_done()`；
    - 核验拖拽淡化态下已完成项样式、树连线 `├─`/`└─`/`│`、`[x]`、`P(n)` 均不带 `CROSSED_OUT`。
  - `src/ui/right_panel/prompt/todo_bar.rs`：
    - `text_style(TodoStatus::Done)` 返回 `style::todo_text_done()`；
    - 核验顶部分割线 `[x]`、`• ` 圆点及续行缩进 `"  "` 不带 `CROSSED_OUT`，正文与 `<type>:` 带 `CROSSED_OUT`。
  - `src/ui/right_panel/prompt/panels/slash.rs`（`/addTodo` 选择面板）：
    - 已完成主行正文（含 `<type>:`）与子项正文改用 `style::todo_text_done()`；`[x]`、`P(n)`、`├─`/`└─`、`[current]`/`[bound]` 保持无删除线。

- [x] **T3.3 更新 Phase 3 外部测试**
  - 更新以下 7 处测试文件，同时断言「内容与 `<type>:` 有 `CROSSED_OUT`」且「`[x]`、`P(n)`、树连线、`• `、续行空白无 `CROSSED_OUT`」：
    - `src/ui/main_content/lx/history/tool/plan/tests.rs`（新增多行折行续行缩进无删除线回归断言）
    - `src/ui/right_panel/todo/tests.rs`
    - `src/ui/right_panel/todo/tests/grouping.rs`
    - `src/ui/right_panel/todo/tests/type_prefix.rs`
    - `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`
    - `src/ui/right_panel/prompt/todo_bar/tests/type_prefix.rs`
    - `src/ui/right_panel/prompt/panels/tests.rs`
  - 验收命令：`cargo test ui::right_panel::todo::tests`、`cargo test todo_bar::tests`、`cargo test prompt::panels::tests`、`cargo test history::tool::plan::tests`

---

## Phase 4：消息列表 `ask` 卡片 QA 配色重设计

- [x] **T4.1 新增语义色板 Token（`src/ui/style/lx.rs`）**
  - 新增常量 `CHAT_ASK_QUESTION_PREFIX = Color::Rgb(0xb8, 0x92, 0x46)`（深麦黄）与 `CHAT_ASK_ANSWER_PREFIX = Color::Rgb(0x9a, 0xa6, 0xba)`（深岩灰）。
  - 新增 5 个语义函数：
    - `chat_ask_question_prefix()`：`#b89246` + `Modifier::BOLD`
    - `chat_ask_question_text()`：`CHAT_TOOL_PARAM_YELLOW`（`#dfc17a`）
    - `chat_ask_answer_prefix()`：`#9aa6ba` + `Modifier::BOLD`
    - `chat_ask_answer_text()`：`md_read_body()`（`#dce2ec`）
    - `chat_ask_no_answer()`：`muted()`

- [x] **T4.2 应用到 `ask` 卡片渲染并补齐测试（`src/ui/main_content/lx/history/tool/ask.rs`, `ask/tests.rs`）**
  - 更新 `nodes()` 中 `Qn:` / 题干 / `An:` / 回答 / `(no answer)` 的样式调用。
  - 在 `src/ui/main_content/lx/history/tool/ask/tests.rs` 中更新并新增颜色断言（验证深麦黄+BOLD `Qn:`、柔麦黄题干、深岩灰+BOLD `An:`、亮岩灰答案、`muted()` 无答案）。
  - 验收命令：`cargo test history::tool::ask::tests`

---

## Phase 5：`/plan` 与 `/build` 多行提示词检测与执行统一

- [x] **T5.1 新增首行首词解析器并修复 lx `slash_trigger`（`src/app/state/lx/slash/parse.rs`, `src/app/state/lx/slash.rs`）**
  - 新增 `parse_head_slash_command`、`parse_plan_command`、`parse_build_command`（允许首行前导空格/Tab，禁止前导换行；支持 `' '`/`'\t'`/`'\n'`/`'\r'` 分隔多行正文；严格词边界拦截 `/planner` `/builder`）。
  - 修改 `lx::slash::parse::slash_trigger`：若 `input[..cursor].contains('\n')` 直接返回 `None`（第 2+ 行永不误弹 `/` 面板）。确认不触碰 `src/app/markdown/slash.rs`。
  - 在 `src/app/state/lx/slash.rs` 导出 `parse_plan_command` 与 `parse_build_command`。

- [x] **T5.2 接入工作模式提交与附言透传（`src/app/update/chat/work_mode.rs`, `src/app/update/chat/slash.rs`）**
  - `try_submit_work_mode_command` 改用 `parse_plan_command` 与 `parse_build_command`。
  - `apply_plan_command` 支持 `preserve_input_when_none: bool`（`/plan` 清空输入，`Shift+Tab` 保留草稿）；带多行 `task` 时原样导入并触发 `try_send`。
  - `apply_build_command` 支持 `note: Option<&str>` 与 `preserve_existing_input: bool`：
    - `/build <note>` 或 `/build\n<note>`：剥离命令头后将 `note` 写回输入框草稿再打开面板，后续批准/直启自然作为 `custom_message` 透传，选「仅切回 Build」/「留在 Plan」/`Esc` 均不丢稿；
    - 已在 Build 模式带 `note` 执行 `/build`：保留 `note` 在输入框并弹提示 toast。

- [x] **T5.3 补齐 Phase 5 外部测试**
  - 更新 `src/app/state/lx/slash/parse/tests.rs`（原 `first\n  /cd` 改为 `None`，新增 `/plan\n...`、`/plan a\nb`、`/build\n...`、`/build a\nb`、`line1\n/plan`、`\n/plan`、`/planner` 全矩阵单测）。
  - 在 `src/app/update/chat/tests/work_mode.rs` 补充多行 `/plan` 与 `/build` 端到端状态测试。
  - 验收命令：`cargo test state::lx::slash::parse::tests`、`cargo test update::chat::tests::work_mode`

---

## Phase 6：Plan ↔ Build 交互升级（`Shift+Tab` + 多轮 Q&A 统一 4 项选择面板 + `<plan_mode>` 引导）

- [x] **T6.1 扩展 `BuildReviewPanel` 与 `PendingBuildAfterCompact` 状态模型（`src/app/state/lx/work_mode.rs`, `src/ui/text/work_mode.rs`）**
  - `BuildReviewOptionKind` 新增 `BuildFromPlanContext` 与 `CompactAndBuildFromPlanContext`。
  - `BuildReviewPanel::for_review_with_usage` 升级为 4 项（加入 `ReturnToBuildEmpty` -> `"Switch to Build only"`）。
  - 新增 `BuildReviewPanel::for_plan_context_with_usage(bound_docs, used_percent)`（4 项，`>= 40%` 置顶压缩项；若 `bound_docs` 非空则在 `context_lines` 展示路径与未正式提交提示）。
  - 泛化 `PendingBuildAfterCompact` 为 `PendingBuildSource::{Reviewed { .. }, DirectPlanContext { bound_docs }}`。
  - 在 `src/ui/text/work_mode.rs` 新增对应英文文案常量（全部英文，严禁中文泄漏到 UI）。
  - 检查 `src/ui/main_content/lx/slash.rs` 中 `BuildReview` 面板标题与高度渲染，兼容有/无 `request` 及 4 项选项的展示。

- [x] **T6.2 实现 `Shift+Tab` 模式切换并移除主输入框列表反缩进（`src/app/update/pane.rs`, `src/app/update/pane/list_edit.rs`, `src/app/update/chat/work_mode.rs`）**
  - `src/app/update/pane.rs`：
    - 在 `SlashPanel` 拦截块新增 `LxInput::PrevStep` + `SlashPanel::BuildReview(_)` -> 调用 `apply_build_review_enter`；
    - 删除主输入框 `LxInput::PrevStep` 里的 `list_edit::can_edit_list` 反缩进调用；
    - 为 `LxEntry::Native | LxEntry::Hybrid` 接入 `toggle_work_mode_shortcut(state, pane_id)`：
      - `WorkMode::Build` -> 走忙态校验，直接切 `Plan` 并保留草稿、弹 `LX_WORK_MODE_ENTERED_PLAN` toast；
      - `WorkMode::Plan` -> 打开 `BuildReviewPanel` 并保留草稿（有 `pending_build_review` 用 `for_review_with_usage`；无提案但有聊天记录或 `plan_bound_docs` 用 `for_plan_context_with_usage`；真正空 Plan 用 `for_empty_plan`）。
  - `src/app/update/pane/list_edit.rs`：清理不再被主输入框使用的反缩进分支（保持 `Tab` 缩进与 `DetailComposer` 正常）。

- [x] **T6.3 实现无提案直启与压缩后直启事件闭环（`src/chat/work_mode.rs`, `src/app/effect.rs`, `src/app/update/chat/work_mode.rs`, `src/event/chat/work_mode.rs`, `src/event/chat/compact.rs`）**
  - `src/chat/work_mode.rs`：
    - 新增 `build_plan_context_execution_prompt(bound_docs, custom_message, compacted) -> String`（复用 `<build_approved>` 标签，`parse_build_approved_prompt` 与 `◆ Build approved` 卡片自动兼容）；
    - 增强 `render_plan_mode_context_with_tools` 的 `Workflow:` 提示，要求模型在多轮 Q&A 收敛后主动调用 `request_build` 而不是纯文本询问是否开始实施。
  - `src/app/update/chat/work_mode.rs`：
    - `apply_build_command` 移除原先「有 `bound_docs` 且无 `pending_build_review` 时报错拦死」分支，统一按三档（`pending_build_review` / Q&A 或 bound_docs / 空 Plan）打开面板；
    - `apply_build_review_enter` 实现 `BuildFromPlanContext`（忙态门禁 -> 切 Build + `PersistWorkMode` + 发送 `build_plan_context_execution_prompt`）与 `CompactAndBuildFromPlanContext`（忙态门禁 -> 发射压缩后直启 Effect）；
    - 核验 `ReturnToBuildEmpty` 在存在 `pending_build_review` 时同步清理待审态（含 daemon 侧 `PersistWorkMode(Build)` 作废旧 pending review）。
  - `src/event/chat/work_mode.rs` & `src/event/chat/compact.rs`：
    - 新增直接压缩后切 Build 的启动处理与 `finalize_direct_build_from_plan` 收口函数；
    - 压缩失败 / Empty 时留在 Plan 模式并自动还原冻结的草稿。

- [x] **T6.4 补齐 Phase 6 外部测试**
  - `src/chat/work_mode/tests.rs`：`build_plan_context_execution_prompt` 往返解析 `parse_build_approved_prompt` 测试 + `<plan_mode>` Q&A 收口提示词断言。
  - `src/app/update/chat/tests/work_mode.rs`：
    - `Shift+Tab` Build -> Plan（保留草稿、忙态拦停）；
    - `Shift+Tab` Plan -> 弹 4 项面板（无提案多轮 Q&A / 有未提交 bound_docs / 有正式提案 / 空 Plan 2 项）；
    - 面板打开时再按 `Shift+Tab` 直接确认当前项；
    - 主输入框在 Markdown 列表行按 `Shift+Tab` 触发模式切换而非反缩进；
    - `BuildFromPlanContext` 切 Build 并立即发送 `<build_approved>` 附带草稿；
    - `ReturnToBuildEmpty` 在有提案时清空提案切 Build 且不发轮次。
  - `src/event/chat/tests/work_mode_compact.rs`：
    - `CompactAndBuildFromPlanContext` 完整链路（先留在 Plan 跑 compact -> Committed 后自动切 Build 发 `<build_approved compacted="true">` -> Failed/Empty 留在 Plan 并还原草稿）。
  - 验收命令：`cargo test work_mode`、`cargo test list_edit`

---

## Phase 7：精确静态检查、全量受影响测试与人工验收

- [x] **T7.1 格式化与静态检查**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
- [x] **T7.2 受影响模块回归测试**
  - `cargo test tool_summary`
  - `cargo test chat::prompt`
  - `cargo test work_mode`
  - `cargo test slash`
  - `cargo test ui::right_panel::todo`
  - `cargo test todo_bar`
  - `cargo test history::tool::plan`
  - `cargo test history::tool::ask`
- [x] **T7.3 用户本地 `cargo run` 视觉与终端交互确认项**
  - 消息列表读/搜/写/命令混排仅出现单一 `» ` 大折叠并带 `+A -R`，点击展开为 `« `；
  - Todo 面板、底部 Todo 栏、`/addTodo` 面板、lx `update_plan` 卡片已完成项正文（含 `<type>:` 与多行折行）显示删除线，`[x]` / `P(n)` / 树连线 / 缩进空白无删除线；
  - `ask` 卡片 `Qn:`（深麦黄加粗）+ 题干（柔麦黄）、`An:`（深岩灰加粗）+ 答案（亮岩灰）、`(no answer)`（压暗）对比度舒适；
  - Ghostty / 终端下 `Shift+Tab` 在 Build <-> Plan 切换顺滑，多轮 Q&A 后弹出 4 项选择面板且再按 `Shift+Tab` 可直接确认；
  - `/plan\n多行内容` 与 `/build\n多行指令` 生效，且 `首行\n/plan` 不误弹 `/` 面板、按普通多行消息发送。
