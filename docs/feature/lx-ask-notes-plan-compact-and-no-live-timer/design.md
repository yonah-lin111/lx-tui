# LX Ask 备注输入、Plan 紧凑展示与消息列表去实时计时设计方案

## 1. 背景与目标

本次改造聚焦 `lx` 对话视图与工具链的三项高影响体验优化，所有边界已在 `grill-me` 阶段逐项确认：

1. **`ask` 工具 Submit Tab 附加备注输入**
   - 在存在 `Submit` Tab 的场景（多题或单题多选）下，为每个问题下方提供独立的**单题备注输入框**，并在最底部提供本轮 QA 的**总备注输入框**。
   - 备注以独立结构化字段（每题 `note: Option<String>` + 整轮 `overall_note: Option<String>`）贯穿状态、模型返回 JSON、持久化 JSON 与历史 `Ask` 卡片，向后兼容既有历史记录。
   - `Submit` Tab 升级为焦点槽位模型（默认聚焦底部 `Submit` 按钮，保持原有“一键 `Enter` 提交”的零摩擦体验）。

2. **`update_plan`（Plan 工具）紧凑展示与内容简洁约束**
   - 借鉴最新 Codex CLI（`codex-rs/tui/src/history_cell/plans.rs` 的 `compact_hyperlink_lines`）与 Claude Code（`TaskList` 最多 5 项 + `… +N more` 收口）的设计，将 `update_plan` 卡片接入现有工具卡片的点击展开/折叠体系，默认**紧凑折叠态**（单行截断、最多展示 5 条未完成优先项、全完成时自动折叠、点击展开全量与完整折行）。
   - 在系统提示词（`src/chat/prompt.rs`）与工具 Schema（`src/chat/tools/schema.rs`）中增加简洁短语强引导，保留 `MAX_STEP_CHARS = 512` 防滥用上限不误伤模型重试。

3. **`lx` 消息列表移除运行中实时计时器**
   - 移除消息列表（`src/ui/main_content/lx/history/`）中仅有的两处每秒跳动的实时计时器：运行中 Compact/Report（`◇ Compacting context... · 3s` / `◇ Generating report... · 3s`）与运行中 Recap（`◇ Generating recap... · 0s`）。
   - 同步清理对应的秒级缓存指纹失效逻辑，避免每 1s 触发无意义的历史快照重算。
   - 保留已完成静态耗时（`Thought` / Assistant 底部统计 / 工具卡片 / `Usage`）、系统事件卡壁钟时间 `HH:MM` 与底部 `chat_bar` 的实时计时。

### 非目标（Explicit Non-Goals）

- 单题单选或单题自由文本（`single_question_without_tabs() == true`）**不新增** Submit Tab，保持现有选中/回车即提交的快捷流。
- 不新增底部常驻（pinned）Plan 面板，不改变 `GroupMode::Snapshot` 的同消息连续合并规则。
- 不修改 `MAX_STEP_CHARS = 512` 的硬校验上限，不引入新的 `PlanInvalid` 拒绝条件。
- 不改动底部 `chat_bar`、后台 `task/` 面板或已完成卡片的静态耗时与 `HH:MM` 时间戳。

---

## 2. 模块一：`ask` 工具 Submit Tab 附加备注输入

### 2.1 现状分析

- `src/chat/tools/ask.rs`：
  - `AskAnswers = BTreeMap<String, Vec<String>>`（仅承载每题选项/手写答案数组）。
  - `AnsweredQuestion { id, header, question, answers: Vec<String> }`。
- `src/chat/tools/output.rs:576-582`：
  - `format_ask` 输出 `{"answers":{"<id>":{"answers":[...]}}}`；
  - 持久化 JSON 输出 `{"tool":"ask","questions":[{"id","header","question","answers"}]}`。
- `src/app/state/lx/ask.rs`：
  - `AskState` 仅支持单题页的 `Other` 行内编辑（`custom: Vec<AskEditor>` + `editing: bool`）；
  - `confirm: bool` 表示停留在 `Submit` Tab，无独立焦点槽位，无备注编辑器。
- `src/ui/main_content/lx/ask.rs` & `render.rs`：
  - `Submit` Tab 仅渲染 `ReviewHeader` / `ReviewQuestion` / `ReviewAnswer` / `ReviewGap`；
  - `Up`/`Down` 仅滚动视口，`Enter`/`Space` 直接 `submit_or_warn`。

### 2.2 协议与数据结构设计

#### 2.2.1 工具层结构（`src/chat/tools/ask.rs` & `src/chat/tools/types.rs`）

将单轮作答载荷升级为显式结构体（保持所有既有调用方语义清晰且类型安全）：

```rust
/// 单题作答结果（历史记录与模型回传共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsweredQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub answers: Vec<String>,
    /// 用户在 Submit Tab 为该题填写的可选备注（已 trim，空字符串归一化为 None）。
    pub note: Option<String>,
}

/// 一轮 `ask` / `ask_async` 提交的完整用户作答载荷。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskSubmission {
    /// 按题目 id 索引的选项/自由文本答案。
    pub answers: BTreeMap<String, Vec<String>>,
    /// 按题目 id 索引的可选单题备注（仅保留非空 trim 文本）。
    pub notes: BTreeMap<String, String>,
    /// 本轮 QA 底部的可选总备注（仅保留非空 trim 文本）。
    pub overall_note: Option<String>,
}

/// 工具执行结果中的 Ask 载荷（`ToolExecutionResult::Ask(AskResult)`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskResult {
    pub questions: Vec<AnsweredQuestion>,
    pub overall_note: Option<String>,
}
```

- **向后兼容**：
  - `AskSubmission::from_answers(answers: AskAnswers)` 保留便捷构造，便于既有单测与外部 ACP Elicitation（`src/event/chat/hybrid/elicitation.rs`）零阻力适配。
  - `answered_result(questions: &[AskQuestion], submission: AskSubmission) -> ToolExecutionResult`：
    - 每题对 `answers` 去重并归一化 `note`（`trim()` 非空才保留 `Some`）；
    - `overall_note` 同样 `trim()` 非空才保留 `Some`。
  - 校验守卫（`src/event/chat/ask.rs:answer`）：继续校验每道必填题 `answers` 非空（仅填写 `note` 不能绕过必答题未作答校验）。

#### 2.2.2 模型输出与持久化序列化（`src/chat/tools/output.rs`）

- **模型可见 JSON（`format_ask`）**：
  ```rust
  fn format_ask(result: &crate::chat::tools::AskResult) -> String {
      let answers = result
          .questions
          .iter()
          .map(|question| {
              let mut entry = serde_json::Map::new();
              entry.insert("answers".to_string(), json!(question.answers));
              if let Some(note) = question.note.as_deref().filter(|s| !s.trim().is_empty()) {
                  entry.insert("note".to_string(), json!(note));
              }
              (question.id.clone(), Value::Object(entry))
          })
          .collect::<serde_json::Map<_, _>>();
      let mut root = serde_json::Map::new();
      root.insert("answers".to_string(), Value::Object(answers));
      if let Some(overall) = result.overall_note.as_deref().filter(|s| !s.trim().is_empty()) {
          root.insert("overall_note".to_string(), json!(overall));
      }
      Value::Object(root).to_string()
  }
  ```
  - 无备注时与旧输出**逐字节一致**：`{"answers":{"q1":{"answers":["Option A"]}}}`。
  - 有备注时：`{"answers":{"q1":{"answers":["Option A"],"note":"keep existing API"}},"overall_note":"prioritize minimal diff"}`。

- **持久化 JSON（`to_result_json`）**：
  ```json
  {
    "tool": "ask",
    "questions": [
      {
        "id": "q1",
        "header": "Layout",
        "question": "Which layout?",
        "answers": ["Two columns"],
        "note": "keep sidebar collapsible"
      }
    ],
    "overall_note": "no breaking changes"
  }
  ```
  - `note` 与 `overall_note` 均为可选字段：仅在 `Some` 时写入；反序列化（`ToolDetailView::from_result_json`）时缺失则默认 `None`，完全兼容旧 SQLite 历史记录。
  - `ask_async` 回注（`src/event/chat/ask_async.rs:format_answer_injection`）自动复用 `answered_result` + `to_result_json`，无需另写序列化分支。

### 2.3 App 状态与焦点模型（`src/app/state/lx/ask.rs`）

#### 2.3.1 新增类型与字段

```rust
/// Submit Tab 上的可聚焦槽位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmFocus {
    /// 第 `index` 道题下方的单题备注输入框（`0..questions.len()`）。
    QuestionNote(usize),
    /// 最底部的整轮 QA 总备注输入框。
    OverallNote,
    /// 最底部的最终 `Submit` 提交按钮（进入 Submit Tab 时的默认焦点）。
    SubmitButton,
}
```

在 `AskHit` 中新增命中目标：

```rust
pub enum AskHit {
    Option(usize),
    Other,
    Tab(usize),
    PrevAsyncAsk,
    NextAsyncAsk,
    /// Submit Tab：第 `index` 题下方的备注输入框。
    ReviewNote(usize),
    /// Submit Tab：最底部总备注输入框。
    OverallNote,
    /// Submit Tab：最底部 `Submit` 提交按钮。
    SubmitButton,
}
```

在 `AskState` 中新增字段（所有编辑器均复用独立 `AskEditor`，绝不触碰 `Lx.input`）：

```rust
pub struct AskState {
    // ... 既有字段 ...
    /// Submit Tab 每题下方的独立备注编辑器（与 `questions` 等长）。
    pub question_notes: Vec<AskEditor>,
    /// Submit Tab 最底部的整轮总备注编辑器。
    pub overall_note: AskEditor,
    /// Submit Tab 当前焦点槽位；进入 Submit Tab 时重置为 `ConfirmFocus::SubmitButton`。
    pub confirm_focus: ConfirmFocus,
}
```

- 统一编辑态管理：
  - 复用 `pub editing: bool`，并新增辅助方法 `active_editor(&self) -> Option<&AskEditor>` 与 `active_editor_mut(&mut self) -> Option<&mut AskEditor>`：
    - 非 `is_confirm()` 时返回 `self.custom.get(self.current)`；
    - `is_confirm()` 时按 `self.confirm_focus` 返回 `QuestionNote(i) => self.question_notes.get(i)`、`OverallNote => Some(&self.overall_note)`、`SubmitButton => None`。
  - 这样做的好处是：`apply_edit_input`、`apply_ask_paste`、`ask_editor_cell_at`、`ask_editor_drag_cell_at`、`sync_editor_width` 与 `cursor_cell` 可以统一通过 `active_editor()` 工作，不产生重复的编辑器路由分支。
  - 字节上限：所有备注编辑器共用 `MAX_ASK_CUSTOM_BYTES`（8192 字节），超限时沿用 `ASK_HINT_TOO_LONG` 窗格内 toast。
  - 切入 `Submit` Tab（`select_tab(questions.len())` / `step_next` 进入 confirm）时：`self.editing = false; self.confirm_focus = ConfirmFocus::SubmitButton; self.viewport = None;`。
  - 离开 `Submit` Tab 切回某题 Tab 时：若此前在备注框编辑态，先 `self.editing = false`（已输入的备注文本保留在 `question_notes` / `overall_note` 中不丢失）。

#### 2.3.2 Submit Tab 键盘与鼠标交互（`src/app/update/chat/ask.rs`）

1. **非编辑态（`ask.is_confirm() && !ask.editing`）**：
   - `↑` / `↓`：在焦点序列 `[QuestionNote(0), …, QuestionNote(N-1), OverallNote, SubmitButton]` 内循环或边界钳制移动（与选项列表移动手感一致），同时清空 `viewport = None` 让视口自动跟随焦点行。
   - `PageUp` / `PageDown` / 鼠标滚轮：仍滚动 `viewport`，不改变 `confirm_focus`。
   - `Enter`：
     - `ConfirmFocus::SubmitButton` → 调用 `submit_or_warn`；
     - `ConfirmFocus::QuestionNote(_)` / `ConfirmFocus::OverallNote` → 进入编辑态（`begin_confirm_edit()`，光标移到末尾、`editing = true`）。
   - `Space`：
     - `ConfirmFocus::SubmitButton` → 调用 `submit_or_warn`；
     - 备注槽位 → 进入编辑态。
   - 直接键入普通字符（`type_key`）：
     - 若焦点在 `QuestionNote(_)` 或 `OverallNote` → 自动进入编辑态并插入该字符（与 `Other` 行手感完全一致）；
     - 若焦点在 `SubmitButton` → 吞掉不误触。
   - `Tab` / `Shift+Tab`（`PrevStep`）：维持既有跨 Tab 切换行为（切换回第 0 题或最后一题）。
   - `Esc`：维持既有 `cancel_or_escape` 行为。

2. **编辑态（`ask.is_confirm() && ask.editing`）**：
   - `Enter`：提交当前备注编辑并退出编辑态（`editing = false`，保留已编辑文本，焦点停留在当前备注框或自动推进到下一个焦点槽位；推荐**停留在当前备注框**以便用户按 `↓` 继续或查看，避免误触直接落到 `SubmitButton` 后再按一次 `Enter` 意外提交）。
   - `Shift+Enter` / `Ctrl+Enter`：在备注框内换行（最多 3 行可见视口，超出框内滚动，同 `MAX_OTHER_EDIT_ROWS = 3`）。
   - `Esc`：退出编辑态（`editing = false`，保留文本，不直接取消整个 `ask`）。
   - `Up`（位于编辑框第 0 视觉行）/`Down`（位于编辑框末视觉行）：退出编辑态并移动 `confirm_focus` 到上一个/下一个槽位，支持键盘顺滑跨框浏览。
   - `Tab` / `Shift+Tab`：先 `editing = false` 再切 Tab。
   - 剪贴板粘贴（`apply_ask_paste`）与文本选区/撤销/删词快捷键：直接走 `active_editor_mut()`，与 `Other` 完全一致。

3. **鼠标点击（`apply_ask_click`）**：
   - `AskHit::ReviewNote(index)` → `confirm_focus = ConfirmFocus::QuestionNote(index)` + `begin_confirm_edit()`（若点击到正在编辑的备注框内字符格，沿用 `ask_editor_cell_at` 定位光标与拖选）。
   - `AskHit::OverallNote` → `confirm_focus = ConfirmFocus::OverallNote` + `begin_confirm_edit()`。
   - `AskHit::SubmitButton` → `confirm_focus = ConfirmFocus::SubmitButton; editing = false;` + 调用 `submit_or_warn`。
   - `AskHit::Tab(idx)` 当 `idx >= questions.len()` 且已在 `is_confirm()` → 退出编辑态并调用 `submit_or_warn`（保留既有行为）。

### 2.4 Submit Tab 视觉布局与渲染（`src/ui/main_content/lx/ask.rs` & `render.rs`）

#### 2.4.1 `RowKind` 扩展

```rust
enum RowKind {
    // ... 既有 Option / ReviewHeader / ReviewQuestion / ReviewAnswer / ReviewGap ...
    /// Submit Tab：第 `index` 题下方的备注输入框第 `line` 行（0 基，最多 3 行）。
    ReviewNote { index: usize, line: usize },
    /// Submit Tab：总备注区标题（`Overall note`）。
    OverallNoteHeader,
    /// Submit Tab：最底部总备注输入框第 `line` 行（0 基，最多 3 行）。
    OverallNote { line: usize },
    /// Submit Tab：最底部提交按钮行（`❯ [ Submit answers ]`）。
    SubmitButton,
}
```

#### 2.4.2 视觉结构示意

```text
── Ask · Review ────────────────────────────────────────────────
  ✓ Layout   ✓ Theme   [ Submit ]
  ✓ Layout
    Which layout do you prefer?
    → Two columns
    Note: keep sidebar collapsible          ← ReviewNote(0)（空时显示 muted 占位 Add note…）

  ✓ Theme
    Light or dark?
    → Dark
    Note: Add note…                         ← ReviewNote(1)

  Overall note
  > prioritize minimal diff                 ← OverallNote（空时显示 muted 占位 Add overall note…）

  ❯ Submit answers                          ← SubmitButton（默认焦点，Enter 提交）
────────────────────────────────────────────────────────────────
  [↑↓ move] [↵ edit / submit] [⇧↵ newline] [tab switch] [esc cancel]
```

- **单题备注行样式**：
  - 缩进与 `ReviewAnswer` 对齐（`REVIEW_INDENT`）；焦点命中时左侧游标 `❯` 高亮（与选项行一致）。
  - 非编辑态且为空：显示 `Note: `（`style::muted()`）+ `Add note…`（`style::muted()`）。
  - 非编辑态且有内容：显示 `Note: ` + 多行文本（最多 `MAX_OTHER_EDIT_ROWS = 3` 行，与 `Other` 编辑框复用同一渲染函数 `draw_inline_editor`）。
  - 编辑态：高亮边框/前缀 + 硬件光标跟随 + 选区反显（完全复用 `draw_other` 的多行视口切片与 `cursor_cell` 逻辑）。
- **总备注区**：
  - 前置 1 行 `ReviewGap`，标题行 `Overall note`（`style::muted()`），下方为 `> ` 前缀的多行输入框（空时占位 `Add overall note…`，最多 3 行视口）。
- **底部 Submit 按钮行**：
  - 前置 1 行 `ReviewGap`，焦点在 `SubmitButton` 时显示 `❯ Submit answers`（强调色/加粗），未聚焦时显示 `  Submit answers`（正常色），鼠标点击直接提交。
- **宽度同步**：
  - `sync_editor_width` 在 `is_confirm()` 模式下，使用备注输入框的文本可用宽度同步 `question_notes` 与 `overall_note` 的 `AskEditor` 宽度，确保光标与滚动条列精确对齐。
- **新增文案常量（`src/ui/text/agent.rs`，全英文）**：
  - `ASK_NOTE_PREFIX = "Note: "`
  - `ASK_NOTE_PLACEHOLDER = "Add note…"`
  - `ASK_OVERALL_NOTE_HEADER = "Overall note"`
  - `ASK_OVERALL_NOTE_PLACEHOLDER = "Add overall note…"`
  - `ASK_SUBMIT_BUTTON = "Submit answers"`
  - `ASK_FOOTER_KEYS_CONFIRM` 更新为 `"[↑↓ move] [↵ edit/submit] [tab switch] [esc cancel]"`

### 2.5 历史 `Ask` 工具卡片回显（`src/ui/main_content/lx/history/tool/ask.rs`）

- `AskAnsweredView` 新增 `pub note: Option<String>`，`AskDetailView` 新增 `pub overall_note: Option<String>`。
- `history/tool/ask.rs::nodes(view)` 渲染：
  - 每题 `Node::block` 在 `Qn:` 与 `An:` 后，若 `question.note` 非空，追加第 3 行：
    `Note: <single_line(note, SAMPLE_CHARS)>`（前缀 `style::muted()`，正文 `style::agent_step_detail()`）。
  - 若 `view.overall_note` 非空，在所有题目节点末尾追加独立 `Node`：
    `Overall note: <single_line(overall, SAMPLE_CHARS)>`（前缀 `style::muted()`，正文 `style::agent_step_detail()`）。
- `rows` 与 `draw` 同源调用 `nodes(view)`，保证行高严格一致。

---

## 3. 模块二：`update_plan` 紧凑展示与内容简洁约束

### 3.1 外部标杆调研结论（Codex CLI & Claude Code）

- **Codex CLI（`codex-rs/tui/src/history_cell/plans.rs`）**：
  - `PlanUpdateCell::compact_hyperlink_lines`：
    - 标题行：`• Updated Plan · {completed}/{total} complete`；
    - 紧凑预览按状态优先级排序：`InProgress (0) → Pending (1) → Completed (2)`，最多截取 `DETAIL_PREVIEW_LINES` 行，每条强制**单行截断**（`clipped_line`）；
    - 当存在超出预览上限的条目或单行被截断时，`activity_disclosure` 返回 `Some(Generic)` 允许展开完整折行列表。
- **Claude Code（`TaskList` / `TodoWrite`）**：
  - 紧凑视图最多展示 **5 条**任务，长标题单行省略 `…`，其余收口为 `… +N more` / `… +N pending`。

### 3.2 `lx` Plan 卡片紧凑/展开设计（`src/ui/main_content/lx/history/tool/plan.rs`）

#### 3.2.1 常量与状态筛选规则

```rust
/// 紧凑态最多展示的步骤条数（对齐 Claude Code 5 条上限）。
const COMPACT_MAX_VISIBLE_STEPS: usize = 5;
```

设总步数 `total = view.steps.len()`，已完成数 `completed = view.completed()`：

1. **空计划（`total == 0`）**：
   - 保持现状：显示单行 `Plan cleared`（`PLAN_EMPTY`），不可展开。
2. **全部已完成（`completed == total && total > 0`）**：
   - **紧凑态（默认）**：不平铺全部已完成条目，仅渲染标题行 `■ Plan · N/N completed` + 单行 muted 提示 `All N steps completed (click to expand)`（或仅 1 行摘要节点，避免“已完成内容过多导致消息列表满屏都是已完成项”）。
   - **展开态**：按原顺序完整折行展示全部 `N` 条 `[x]` 步骤。
   - **可展开判定**：`total > 0` 时恒为 `true`，点击标题或提示行即可展开/收起。
3. **存在未完成项（`completed < total`）**：
   - **紧凑态（默认）筛选算法**：
     - 收集所有未完成项（`InProgress` 优先置前，其余 `Pending` 保持原顺序，与 Codex `plans.rs` 优先级一致）；
     - 最多取前 `COMPACT_MAX_VISIBLE_STEPS`（5）条渲染；
     - **已完成的条目默认折叠隐藏**（不再占用消息区高度）；
     - 每条可见步骤强制**单行截断**（`truncate_single_line(&cleaned, text_width)`，超宽末尾加 `…`，绝不折成多行）；
     - 统计 `hidden_completed = completed` 与 `hidden_remaining = incomplete.len().saturating_sub(COMPACT_MAX_VISIBLE_STEPS)`；
     - 统计是否有任意可见条目的文本被单行截断 `any_truncated: bool`；
     - 若 `hidden_completed > 0 || hidden_remaining > 0`，在列表末尾追加 1 行 muted 折叠摘要：
       - 同时存在隐藏已完成与隐藏待办：`… {hidden_completed} completed · +{hidden_remaining} more`
       - 仅有隐藏已完成：`… {hidden_completed} completed hidden`
       - 仅有隐藏待办：`… +{hidden_remaining} more`
   - **展开态**：
     - 按原顺序展示 `view.steps` 全部条目（包含已完成、进行中、待办），使用既有 `wrap_step_text` + 4 列悬挂缩进完整折行。
   - **可展开判定（`has_more(view, width)`）**：
     - `completed > 0`（含全完成与部分完成）
     - 或 `incomplete.len() > COMPACT_MAX_VISIBLE_STEPS`
     - 或任意可见条目在当前 `width` 下单行放不下（`any_truncated`）。
     - 当且仅当上述任一条件成立时，`has_expandable_content_with_group` 返回 `true`，并生成点击区域。

#### 3.2.2 视觉效果对比

**改造前（10 步已完成 6 步，每步 2~3 行，单张卡占 24 行）**：
```text
■ Plan · 6/10 completed
  └─ [x] Audit all existing ask tool state fields and serialization paths across chat and app layers
     [x] Refactor AskAnswers to support structured per-question and round-level notes ...
     ...（中间 6 条已完成 + 长折行）...
     [~] Implement Submit tab focus slot navigation and inline note editor rendering ...
     [ ] Add unit tests ...
```

**改造后（默认紧凑态，仅占 5 行）**：
```text
■ Plan · 6/10 completed
  └─ [~] Implement Submit tab focus navigation and note editors
     [ ] Add unit tests for ask submission and UI layout
     [ ] Update plan card compact preview and fold toggle
     [ ] Remove live elapsed timers from lx message list
     … 6 completed hidden
```
点击卡片任意文字区即可切换展开态查看全部 10 步与完整折行；再次点击收起。

#### 3.2.3 接入工具卡片展开/折叠与 `GroupMode::Snapshot`

需要同步打通 4 处分发（确保单卡与快照合并组两种渲染路径都支持折叠/展开与点击命中）：

1. **`src/ui/main_content/lx/history/tool.rs`**：
   - `has_expandable_content_with_group`（L730）：
     ```rust
     Some(crate::app::state::ToolDetailView::Plan(view)) => plan::has_more(view, width),
     ```
   - `card_regions`（L983）：
     ```rust
     Some(crate::app::state::ToolDetailView::Plan(view)) => {
         if !plan::has_more(view, width) {
             return Vec::new();
         }
         let cols = card_text_cols(
             plan::header_cols(call, width),
             plan::body_cols(view, width, folds.body),
             step_rows,
         );
         vec![CardRegion::toggle(
             CardSection::Body,
             RowSpan { offset: 0, rows: step_rows },
             cols,
             true,
         )]
     }
     ```
   - `rows` / `draw` / `body_rows` / `draw_body`：把 `folds.body`（即 `expanded: bool`）透传给 `plan::rows`、`plan::draw`、`plan::body_rows`、`plan::draw_body`，确保 `rows` 与 `draw` 严格同源。
2. **`src/ui/main_content/lx/history/snapshot/steps.rs`**：
   - 确认 `GroupMode::Snapshot` 下的 `latest_snapshot_step` 在构造 `ToolBody` 块时已经读取 `folds_of(source, &message.id, call)` 并注册点击区域（若组内 `card_regions` 仅在 `GroupMode::List` 注册，则同步为 `GroupMode::Snapshot` 开放 `CardSection::Body` 区域）。
3. **工具树规则合规检查**（遵循 `AGENTS.md`）：
   - `plan` 卡片只有一个 `└─` 节点块（`Node::block`），展开后续行使用等宽空白、不补 `│`，完全符合工具树规范。
   - 点击命中严格限定在文字区（`card_text_cols`），符合 `lx-fold-hit-text-only` 规范。

### 3.3 Plan Item 简洁约束（Prompt & Schema）

1. **`src/chat/prompt.rs`（`## Planning`，约 L77）**：
   - 现文：
     > ``- `update_plan`: optional Build-mode checklist (1-7 steps, max one `in_progress`; disabled in Plan mode). Skip simple tasks. Batch edits/work first and mark completed steps together; never tick off one by one or spend a turn calling only `update_plan` (bundle with real tools).``
   - 改为：
     > ``- `update_plan`: optional Build-mode checklist (1-7 steps, max one `in_progress`; disabled in Plan mode). Skip simple tasks. Keep each `step` a short verb phrase (~5-10 words, single line, no parenthetical notes or multi-sentence details). Batch edits/work first and mark completed steps together; never tick off one by one or spend a turn calling only `update_plan` (bundle with real tools).``
   - 同步核对 `PROMPT_VERSION` 与系统提示词字节预算测试（12 KiB / 16 KiB / 2000 UTF-16 首段限制）。

2. **`src/chat/tools/schema.rs`（L69-75 & L1063-1096）**：
   - 工具 description 补充：`Keep each step concise (short verb phrase, ~5-10 words, single line; no long explanations).`
   - `plan.items.properties.step.description` 明确改为：
     `"Short, single-line action phrase (~5-10 words); avoid long sentences, file listings, or implementation details."`

---

## 4. 模块三：`lx` 消息列表移除运行中实时计时器

### 4.1 现状与精确变更点

消息列表（`src/ui/main_content/lx/history/`）中仅存在两处每秒跳动的运行中实时计时器：

1. **运行中 Compact / Report（`src/ui/main_content/lx/history/compact.rs:150-173`）**
   - 现实现：
     ```rust
     fn running_header_segments(
         compact: &LxCompact,
         loading_frame: usize,
         animating: bool,
     ) -> Vec<Segment> {
         let mark = StepMark::Running.segment(StepKind::System, loading_frame, animating);
         let title = if compact.running_report {
             text::chat::REPORTING_LABEL
         } else {
             text::chat::COMPACTING_LABEL
         };
         let mut segments = vec![
             Segment::new(mark, style::chat_step_mark_alive()),
             Segment::new(title, style::chat_step_label_alive()),
         ];
         if let Some(elapsed) = compact.elapsed_ms.filter(|&ms| ms > 0) {
             let dur = text::format_duration_seconds(elapsed);
             segments.push(Segment::new(
                 format!(" · {dur}"),
                 style::chat_step_label_alive(),
             ));
         }
         segments
     }
     ```
   - 改造后：删除 `if let Some(elapsed) ...` 分支，只输出 `◇ Compacting context...` / `◇ Generating report...`。

2. **运行中 Recap（`src/ui/main_content/lx/history/recap.rs:46-62`）**
   - 现实现：
     ```rust
     pub(super) fn running_card(
         pending: &RecapPending,
         width: u16,
         loading_frame: usize,
         animating: bool,
     ) -> SystemCard {
         let mark = StepMark::Running.segment(StepKind::System, loading_frame, animating);
         let dur = text::format_duration_seconds(i64::try_from(pending.elapsed_ms).unwrap_or(i64::MAX));
         let header = vec![
             Segment::new(mark, style::chat_step_mark_alive()),
             Segment::new(
                 format!("{} · {dur}", text::LX_RECAP_RUNNING),
                 style::chat_step_label_alive(),
             ),
         ];
         SystemCard::new(width, header, Vec::new(), Vec::new(), false)
     }
     ```
   - 改造后：去掉 `dur` 与 ` · {dur}`，只输出 `◇ Generating recap...`（签名不再依赖 `pending.elapsed_ms`，可保留参数或精简为仅需的字段）。

3. **缓存指纹与快照失效清理（性能附带收益）**
   - `src/ui/main_content/lx/history/cache/block_signature.rs:158-166`：`running_compact_block_signature` 移除对 `elapsed_seconds(compact.elapsed_ms.unwrap_or(0))` 的哈希，仅保留 `compact.running_report`。
   - `src/ui/main_content/lx/history/snapshot/tail.rs:160-163`：`RECAP_RUNNING_SLOT_BLOCK` key 移除 `elapsed_seconds(pending.elapsed_ms)`。
   - `src/ui/main_content/lx/history/cache/signature.rs:218-220, 283-285`：总快照指纹移除 `pending.elapsed_ms` 与 `source.compact.elapsed_ms` 的 `elapsed_seconds` 混入，避免 Compact/Recap 运行期间每秒触发整张消息快照失效。

4. **明确保留项（不修改）**
   - `LxCompact.elapsed_ms`、`RecapPending.elapsed_ms`、`advance_lx_loading`（`src/app/update/chat/loading.rs`）继续保留，供底部 `chat_bar` loading 行实时计时使用。
   - `Thought · 6.3s`、Assistant 底部统计行 `· 2.7s`、工具卡片完成耗时、系统事件卡壁钟时间 `· HH:MM`、`◆ Usage` 卡全部保持不变。

---

## 5. 影响范围与风险分析

| 模块 | 涉及文件 | 潜在风险 | 缓解措施 |
| --- | --- | --- | --- |
| `ask` 协议与状态 | `src/chat/tools/ask.rs`, `output.rs`, `types.rs`, `src/app/state/lx/ask.rs`, `chat/tool_view.rs`, `src/app/update/chat/ask.rs`, `src/event/chat/ask.rs`, `ask_async.rs`, `hybrid/elicitation.rs` | 1. 外部 ACP Elicitation 复用 `AskState` / `AskSubmission`；2. 旧 DB 记录无 `note`/`overall_note` 字段；3. Submit Tab 光标/滚轮/选区几何不一致 | 1. 保留 `AskSubmission::from_answers` 兼容；2. 反序列化全可选默认 `None`；3. 所有几何严格经 `AskLayout::compute` 单一真源计算并补单测 |
| `ask` UI 渲染 | `src/ui/main_content/lx/ask.rs`, `ask/render.rs`, `history/tool/ask.rs`, `src/ui/text/agent.rs` | 窄窗格下多题 + 多备注框高度溢出与滚动条列宽同步 | 复用 `AskLayout::compute` 既有 `windows_and_editor_width` 与滚动条扣减 1 列机制，聚焦备注框自动滚动进视口 |
| `plan` 卡片与提示词 | `src/ui/main_content/lx/history/tool/plan.rs`, `tool.rs`, `snapshot/steps.rs`, `src/ui/text/agent.rs`, `src/chat/prompt.rs`, `src/chat/tools/schema.rs` | 1. `GroupMode::Snapshot` 下折叠点击区域与单卡不一致；2. Prompt 修改触碰 UTF-16 2000 长度或总预算单测 | 1. 单卡与 Snapshot 组共享 `plan::has_more` / `body_cols` 并分别补单测；2. 跑通 `chat::prompt::tests` 与 `chat::tools::schema::tests` |
| 消息列表去计时 | `src/ui/main_content/lx/history/compact.rs`, `recap.rs`, `cache/block_signature.rs`, `cache/signature.rs`, `snapshot/tail.rs` | 既有单测断言了 `· 3s` / `· 0s` 文案或快照指纹随 `elapsed_ms` 变化 | 更新受影响单测为断言不含实时计时且快照指纹稳定，确认 `chat_bar` 计时单测不受影响 |

---

## 6. 验证计划

1. 单元测试（全部写在外部 `tests.rs` / `tests/*.rs`，严禁内联 `#[test]`）：
   - `ask`：`src/chat/tools/ask/tests.rs`、`src/app/state/lx/ask/tests.rs`、`src/app/update/chat/tests/ask.rs`、`src/ui/main_content/lx/ask/tests.rs`、`src/ui/main_content/lx/history/tool/ask/tests.rs`
   - `plan`：`src/ui/main_content/lx/history/tool/plan/tests.rs`、`src/chat/prompt/tests.rs`（或对应 prompt 测试）
   - `compact`/`recap`：`src/ui/main_content/lx/history/compact/tests.rs`、`src/ui/main_content/lx/history/recap/tests.rs`、`src/ui/main_content/lx/history/cache/tests.rs`
2. 静态检查与编译验证：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 受影响模块 `cargo test` 及最终全量 `cargo test`
3. 人工 TUI 验证（由用户 `cargo run` 确认交互与视觉效果）。
