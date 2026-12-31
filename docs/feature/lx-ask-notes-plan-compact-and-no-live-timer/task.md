# 任务拆解（Task List）

> 对应设计文档：`docs/feature/lx-ask-notes-plan-compact-and-no-live-timer/design.md`  
> 状态：**已完成并合入 `dev`**（Phase 2 紧凑卡片方案已由 `docs/feature/lx-todo-tool-and-persistent-checklist/design.md` 的 `update_todo` 更名与顶部连续已完成折叠方案取代）

---

## Phase 1：移除 `lx` 消息列表运行中实时计时器（风险最低、独立闭环）

### T1.1 移除 Running Compact / Report 与 Running Recap 的实时计时文案
- **涉及文件**：
  - `src/ui/main_content/lx/history/compact.rs`
  - `src/ui/main_content/lx/history/recap.rs`
- **关键改动**：
  - `compact::running_header_segments`：删除 `compact.elapsed_ms` 拼接 ` · {dur}` 的逻辑，仅渲染 `StepMark` + `COMPACTING_LABEL` / `REPORTING_LABEL`。
  - `recap::running_card`：删除 `pending.elapsed_ms` 格式化与 ` · {dur}` 拼接，仅渲染 `StepMark` + `LX_RECAP_RUNNING`。
- **验收标准**：
  - 消息列表中运行中 Compact/Report/Recap 均不显示 `· Ns`；
  - 底部 `chat_bar` 的 loading 计时逻辑零改动。

### T1.2 清理运行中 Compact / Recap 的秒级快照缓存失效指纹
- **涉及文件**：
  - `src/ui/main_content/lx/history/cache/block_signature.rs`
  - `src/ui/main_content/lx/history/cache/signature.rs`
  - `src/ui/main_content/lx/history/snapshot/tail.rs`
- **关键改动**：
  - 移除 `running_compact_block_signature`、`RECAP_RUNNING_SLOT_BLOCK` 与总快照签名中对 `elapsed_seconds(elapsed_ms)` 的依赖。
- **验收标准**：
  - `elapsed_ms` 每秒增长时，历史快照签名保持稳定不触发重建；
  - 更新/补充外部单测（`compact/tests.rs`、`recap/tests.rs`、`cache/tests.rs`）全部通过。

---

## Phase 2：`update_plan` 紧凑展示与简洁约束

### T2.1 收紧 Plan Item 简洁引导（Prompt & Tool Schema）
- **涉及文件**：
  - `src/chat/prompt.rs`
  - `src/chat/tools/schema.rs`
- **关键改动**：
  - `src/chat/prompt.rs`（`## Planning`）：补充每条 `step` 必须是简短动宾短语（~5–10 词、单行、禁止括号解释与长句）。
  - `src/chat/tools/schema.rs`：`update_plan` 工具描述与 `step` 字段 description 同步补充简洁短语要求；保持 `MAX_STEP_CHARS = 512` 不变。
- **验收标准**：
  - 所有模型可见文案为英文；
  - `chat::prompt` 长度预算与 UTF-16 2000 限制单测全绿。

### T2.2 实现 `plan` 工具卡片紧凑态渲染与展开/折叠切换
- **涉及文件**：
  - `src/ui/main_content/lx/history/tool/plan.rs`
  - `src/ui/main_content/lx/history/tool.rs`
  - `src/ui/main_content/lx/history/snapshot/steps.rs`
  - `src/ui/text/agent.rs`
- **关键改动**：
  - `src/ui/text/agent.rs`：新增英文摘要文案辅助函数（全完成折叠提示、隐藏已完成计数、超 5 条 `+N more` 提示）。
  - `plan.rs`：
    - 新增 `COMPACT_MAX_VISIBLE_STEPS = 5`；
    - 新增 `compact_nodes(view, width)`：全完成时折叠为单行提示；部分完成时按 `InProgress → Pending` 优先最多取 5 条、单行截断加 `…`、隐藏已完成项并在末尾加 muted 摘要行；
    - 保留 `expanded_nodes(view, width)`（原顺序全量 + 4 列悬挂缩进折行）；
    - 新增 `has_more(view, width)`、`header_cols(call, width)`、`body_cols(view, width, expanded)`；
    - `rows` / `draw` / `body_rows` / `draw_body` 接收 `expanded: bool`，保证布局行高与绘制严格相等。
  - `tool.rs`：
    - `has_expandable_content_with_group` 对 `ToolDetailView::Plan(view)` 返回 `plan::has_more(view, width)`；
    - `card_regions` 为 `ToolDetailView::Plan(view)` 注册 `CardRegion::toggle(CardSection::Body, ...)`（文字区命中）；
    - 透传 `folds.body` 至 `plan::rows` / `plan::draw` / `plan::body_rows` / `plan::draw_body`。
  - `snapshot/steps.rs`：核对并确保 `GroupMode::Snapshot` 下的合并 `Plan` 卡片同样支持点击展开/收起。
- **验收标准**：
  - 默认折叠态下：10+ 条步骤或大量已完成步骤不会刷屏（最多 5 条未完成 + 1 行摘要；全完成仅标题 + 1 行折叠摘要；单条长文本单行 `…` 截断）；
  - 点击卡片文字区可在紧凑态与全量展开态间切换；
  - `src/ui/main_content/lx/history/tool/plan/tests.rs` 覆盖：空计划、全完成、部分完成（隐藏已完成）、超 5 条待办、单行截断触发 `has_more`、展开态全量折行、`rows == draw` 行数恒等。

---

## Phase 3：`ask` 工具 Submit Tab 每题备注与总备注

### T3.1 扩展 `ask` 数据模型、序列化与历史视图（向后兼容）
- **涉及文件**：
  - `src/chat/tools/ask.rs`
  - `src/chat/tools/types.rs`
  - `src/chat/tools/output.rs`
  - `src/app/state/lx/chat/tool_view.rs`
  - `src/app/effect.rs`（或 `Effect::AnswerAsk` / `Effect::AnswerAsyncAsk` 定义处）
  - `src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/streaming_step.rs`
  - `src/event/chat/ask.rs`、`src/event/chat/ask_async.rs`、`src/event/chat/hybrid/elicitation.rs`
  - `src/chat/agent/exec/events.rs`（如有引用 `ToolExecutionResult::Ask`）
- **关键改动**：
  - 新增 `AskSubmission { answers, notes, overall_note }` 与 `AskResult { questions, overall_note }`；`AnsweredQuestion` 新增 `note: Option<String>`。
  - `format_ask` 与 `to_result_json` 仅在备注非空时序列化 `note` 与 `overall_note`；无备注时输出与既有格式逐字节一致。
  - `AskAnsweredView` 新增 `note: Option<String>`，`AskDetailView` 新增 `overall_note: Option<String>`，`ToolDetailView::from_result_json` 兼容缺失字段的旧记录。
  - 保持必填题 `answers` 非空校验不被 `note` 绕过。
- **验收标准**：
  - `ask` 与 `ask_async` 均正确回传与持久化每题备注和总备注；
  - 旧历史 JSON 反序列化零报错；
  - 外部单测（`src/chat/tools/ask/tests.rs`、`src/event/chat/tests/ask.rs`）通过。

### T3.2 扩展 `AskState` 状态与 Submit Tab 焦点/输入交互
- **涉及文件**：
  - `src/app/state/lx/ask.rs`
  - `src/app/update/chat/ask.rs`
- **关键改动**：
  - `AskState` 新增 `question_notes: Vec<AskEditor>`、`overall_note: AskEditor`、`confirm_focus: ConfirmFocus`（默认 `ConfirmFocus::SubmitButton`）。
  - `AskHit` 新增 `ReviewNote(usize)`、`OverallNote`、`SubmitButton`。
  - 统一 `active_editor()` / `active_editor_mut()`，让编辑、粘贴、光标、选区、撤销、宽度同步复用同一路径。
  - `app/update/chat/ask.rs` 实现 Submit Tab 焦点导航（`↑`/`↓` 切换槽位并清空 `viewport`、`Enter`/`Space` 在 `SubmitButton` 提交或在备注框进编辑态、备注框直接打字进编辑态、编辑态 `Enter` 退出编辑/`Shift+Enter` 换行/`Esc` 退出编辑/`Up`/`Down` 跨框退出、鼠标点击各命中区）。
  - `submit_all` 组装完整 `AskSubmission`（含 `notes` 与 `overall_note`）。
- **验收标准**：
  - 单题单选/单题自由文本行为零变化；
  - 进入 Submit Tab 默认聚焦 `SubmitButton`，直接按 `Enter` 仍可一键提交；
  - 切回题目 Tab 再切回 Submit Tab，已输入的备注内容完整保留；
  - 备注字节上限沿用 `MAX_ASK_CUSTOM_BYTES`，超限弹窗格内 toast；
  - 外部单测（`src/app/state/lx/ask/tests.rs`、`src/app/update/chat/tests/ask.rs`）全绿。

### T3.3 实现 Submit Tab 备注 UI 布局渲染与历史 `Ask` 卡片回显
- **涉及文件**：
  - `src/ui/main_content/lx/ask.rs`
  - `src/ui/main_content/lx/ask/render.rs`
  - `src/ui/main_content/lx/history/tool/ask.rs`
  - `src/ui/text/agent.rs`
- **关键改动**：
  - `ui/text/agent.rs`：新增英文常量 `ASK_NOTE_PREFIX`、`ASK_NOTE_PLACEHOLDER`、`ASK_OVERALL_NOTE_HEADER`、`ASK_OVERALL_NOTE_PLACEHOLDER`、`ASK_SUBMIT_BUTTON`，更新 `ASK_FOOTER_KEYS_CONFIRM`。
  - `ui/main_content/lx/ask.rs`：`RowKind` 新增 `ReviewNote` / `OverallNoteHeader` / `OverallNote` / `SubmitButton`；`rows_model`、`AskLayout::compute`、`hit`、`ask_editor_cell_at`、`ask_editor_drag_cell_at`、`windows_and_editor_width` 全部统一支持 Submit Tab 备注输入框与按钮行。
  - `ui/main_content/lx/ask/render.rs`：抽取/复用行内多行编辑器绘制逻辑，渲染单题备注、总备注与底部 `Submit answers` 按钮，并正确计算编辑态硬件光标位置 `cursor_cell`。
  - `ui/main_content/lx/history/tool/ask.rs`：在 `An:` 下方回显非空 `Note:`，在卡片末尾回显非空 `Overall note:`。
- **验收标准**：
  - Submit Tab 几何、滚动条、点击命中、拖拽选区与硬件光标完全同源对齐；
  - 历史 `Ask` 卡片正确展示备注，无备注时与原渲染一致；
  - 外部单测（`src/ui/main_content/lx/ask/tests.rs`、`src/ui/main_content/lx/history/tool/ask/tests.rs`）全绿。

---

## Phase 4：统一校验

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] 受影响模块及全量 `cargo test`
- [ ] 输出简洁变更总结与用户 `cargo run` 手工验证清单
