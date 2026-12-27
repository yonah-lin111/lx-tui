# lx-tui 交互与视觉综合优化设计文档

- **Feature 目录**：`docs/feature/lx-ux-fold-plan-qa-polish/`
- **状态**：已合并至 `dev`
- **关联文档**：`docs/feature/lx-ux-fold-plan-qa-polish/task.md`、`docs/feature/lx-ux-fold-plan-qa-polish/review.md`
- **覆盖范围（6 项子需求 + 验收打磨与 3 路 Review 修复）**：
  1. **统一 lx 消息列表大折叠 & 消除正文闪现**：移除独立写操作大折叠（`SummaryGroupKind::Write` / `± `），将 `edit` / `apply_patch` / `write` 并入唯一大折叠（`» ` / `« `，1+ 工具混排），摘要头保留 `N edits, M writes` 与 `+A -R`（未知计数 `(?)`，仅成功完成态置位）；验收打磨阶段移除 `is_absorbable_commentary_step` 与 `muted_body`，任意非空可见正文永久留在大折叠外、不再先露出再被吸回造成闪现。
  2. **系统提示词关键正文规范**：更新 `src/chat/prompt.rs`（`PROMPT_VERSION: lx-32 -> lx-33`），严禁「我将调用/查看/编辑 xxx」式过程独白，明确要求在关键阶段边界输出简明结构化实质正文，防止整轮坍缩为单个大折叠。
  3. **Todo Item、lx Plan 与终端窗格删除线**：右侧 Todo 列表、Prompt 底部 Todo 栏、`/addTodo` 选择面板、lx `update_plan` 卡片 4 处统一为已完成内容（含 `<type>:` 前缀与折行正文）加 `Modifier::CROSSED_OUT`；`[x]`、`P(n)`、树连线 `├─`/`└─`/`│`、圆点 `•`、续行缩进空白、绑定标签与聊天正文 Markdown `- [x]` 均不加线；并在 `src/ui/main_content/mod.rs` 补齐 `alacritty_terminal` 的 `Flags::STRIKEOUT => Modifier::CROSSED_OUT`（非 `HIDDEN`）映射，使宿主终端窗格内的 `lx` Plan 与 Markdown 删除线完整透出。
  4. **Plan ↔ Build 切换交互升级**：新增 `Shift+Tab` 快捷键（Build 下直切 Plan 保留草稿；Plan 下弹选择面板；面板已开时再按 `Shift+Tab` 确认当前项），移除主输入框 `Shift+Tab` 的 Markdown 列表反缩进；多轮 Q&A 无待审 `request_build` 提案时统一弹出 4 项选择面板（含保留上下文执行、压缩后执行且 `>=40%` 置顶、仅切回 Build、留在 Plan），并在 `<plan_mode>` 提示词中引导模型 Q&A 收敛后主动调用 `request_build`；Review 阶段补齐了独立模式 `pump_work_mode_effects` 顺序、落库失败回滚撤回 `BeginChatTurn`、失败路径草稿还原与跨窗格忙态门禁。
  5. **`/plan` 与 `/build` 多行提示词检测与执行统一**：对齐 `/btw` 与 `/review`，仅全文首行首词触发（`line1\n/plan` 与裸 `\r` 不触发、且修复 lx 输入框第 2+ 行不再误弹 `/` 命令面板），支持空格 / Tab / 换行分隔多行正文；`/build\n补充指令` 自动剥离命令头并将多行正文留作输入框草稿，自然透传为审批附言。
  6. **消息列表 `ask` 与 `◆ Async answer` 卡片 QA 配色统一**：对齐 H1 · Crisp Slate 色板，题干与 `Qn:` 统一深麦黄 `#b89246`（仅 `Qn:` 加粗），回答与 `An:` 统一深岩灰 `#9aa6ba`（仅 `An:` 加粗），空答 `(no answer)` 使用 `muted()`。

---

## 0. 约束与遵循规范

- 严格遵守 `docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`：
  - `app/`（纯状态与更新）与 `ui/`（纯渲染）边界分离，渲染层禁改状态/IO；
  - 所有模型提示词与用户可见 UI 文案严格英文，中文仅用于代码注释与日志；
  - 生产代码禁止 `unwrap()` / `expect()`；
  - 所有单元测试编写在外部 `tests.rs` 或 `tests/` 目录，禁止内联 `#[test]`；
  - `AGENT_NAME = "lx"` 不可变；提示词变更同步递增 `PROMPT_VERSION`（`lx-32` -> `lx-33`）；
  - lx 页反馈 Toast 走 `show_lx_toast` / `show_toast_at`（留在 lx 窗格内，不污染全局槽）。

---

## 1. 统一 lx 消息列表大折叠（移除写操作大折叠）

### 1.1 现状问题（已核实代码）

- `src/app/state/lx/chat/queries.rs:16-69, 277-388` 当前定义了两套互斥的大折叠分组：
  - `SummaryGroupKind::Activity`：1+ 个非写、非交互工具（`read`/`search`/`glob`/`exec_command`/`web_search`/MCP 等），折叠前缀 `» `（`SUMMARY_COLLAPSED_PREFIX`）。
  - `SummaryGroupKind::Write`：2+ 个连续写工具（`edit`/`apply_patch`/`write`），折叠前缀 `± `（`WRITE_SUMMARY_COLLAPSED_PREFIX`），永不与 `Activity` 合并，单次写工具单独渲染为 `■ Edit` 卡片。
- `src/ui/main_content/lx/history/tool_summary.rs:93-106, 273-296, 409-431` 按 `stats.is_write_group` 分叉前缀（`± ` vs `» `）与 `+A -R` 行数统计输出。
- 结果：一次包含「读文件 -> 编辑 -> 跑测试 -> 再编辑」的连贯步骤会被割裂成多个不同前缀的碎片折叠（`»`、`■ Edit`、`±`、`»`），心智负担重且不符合单一摘要带设计。

### 1.2 目标设计

- **彻底移除 `SummaryGroupKind` 枚举与 `± ` 前缀**，整个 lx 消息列表只保留**唯一一种大折叠**（`» ` 折叠 / `« ` 展开）。
- **纳入与排除边界**：
  - **纳入唯一大折叠**（`is_summary_collapsible_tool_name` 返回 `true` 且 `!has_anomalous_tool_hooks`）：
    - 所有常规工具，包括 `edit`、`apply_patch`、`write`、`read`、`search`、`glob`、`exec_command`、`write_stdin`、`inspect_command`、`web_search`、`curr_time`、MCP、`skill` 等。
  - **始终保持独立可见、绝不折叠**：
    - `ask`、`ask_async`、`update_plan`、`enter_plan`、`request_build`、`spawn_agent`、`send_input`、`resume_agent`、`hybrid_agent`；
    - 任何挂载了异常工具 Hook（`has_anomalous_tool_hooks`）的工具调用。
- **门槛统一为 `>= 1`**：任意 1 个及以上连续可折叠工具（可夹带 `Reasoning` 思考块与可吸收短独白）合并为一个大折叠组，读/搜/写/命令/MCP 自由混排。
- **摘要头与统计**：
  - 折叠态恒为 `» `（`SUMMARY_COLLAPSED_PREFIX`），展开态恒为 `« `（`SUMMARY_EXPANDED_PREFIX`）。
  - `SummaryStats` 将 `is_write_group: bool` 改为 `has_writes: bool`：只要组内出现过任意 `edit` / `apply_patch` / `write`，就照常累计 `edit_done` / `write_done` / `added_lines` / `removed_lines` / `counts_unknown`，并在摘要头末尾附加 `+A -R`（或计数未知时附加 `+?`）。
  - 视觉示例：
    - `» 2 thoughts, 3 reads, 2 edits, 1 command +42 -10`
    - `« 2 thoughts, 3 reads, 2 edits, 1 command +42 -10`（展开后深色底内按原顺序展示思考、Read、Edit diff、Command 等步骤）
- **保留纯分类 helper**：将 `is_write_collapsible_tool_name` 更名为 `is_write_tool_name`（仅用于 `tool_summary.rs` 累加 diff 统计和 `cache/signature.rs` 决定是否把 `call.summary` 纳入摘要头缓存指纹，不再用于分组隔离）。

### 1.3 关键代码变更

#### A. `src/app/state/lx/chat/queries.rs`

```rust
/// 属于写文件操作（需在统一大折叠摘要头累计 `+A -R` 变更统计）的工具名。
pub(crate) fn is_write_tool_name(name: &str) -> bool {
    matches!(name, "edit" | "apply_patch" | "write")
}

/// 属于统一大折叠摘要组（`»` / `«`）的工具名：
/// 除人机交互、计划控制与子代理编排外的全部常规工具（含 `edit`/`apply_patch`/`write`）统一归组。
pub(crate) fn is_summary_collapsible_tool_name(name: &str) -> bool {
    !matches!(
        name,
        "ask"
            | "ask_async"
            | "update_plan"
            | "enter_plan"
            | "request_build"
            | "spawn_agent"
            | "send_input"
            | "resume_agent"
            | "hybrid_agent"
    )
}

/// 判断步骤是否为可纳入统一大折叠的工具调用。
pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool {
    is_summary_collapsible_tool_name(&call.name) && !has_anomalous_tool_hooks(call)
}
```

- 删除 `SummaryGroupKind`、`is_write_collapsible_tool_name`、`is_write_collapsible_tool`、`step_summary_group_kind`。
- `scan_summary_group_in` 简化为单一扫描逻辑：
  - 仅要求首步满足 `is_collapsible_tool(call)` 或（前置 `Reasoning` 且向后能扫到至少 1 个 `is_collapsible_tool(call)`）；
  - 向后连续吸收 `is_collapsible_tool(call)`、`Reasoning`、以及被 `is_absorbable_commentary_step` 判定的短独白（尾部孤立短独白与孤立思考块仍按既有规则截断，不挂出组外）；
  - 只要 `tool_count >= 1` 即返回 `Some(SummaryGroupScan { first_step, count, anchor_key, has_reasoning, first_tool_step })`（移除 `SummaryGroupScan.kind` 字段）。
- `find_summary_anchor_step` 与 `toggle_summary_group` 同步移除 `group_kind` 判定与写组 >=2 二次验证，统一沿单一 `is_collapsible_tool` 链路向前后扫描并清理同组残留槽位与 `thinking_toggled`。

#### B. `src/ui/main_content/lx/history/tool_summary.rs`

```rust
// SummaryStats 中将 is_write_group 替换为 has_writes
#[derive(Default)]
struct SummaryStats {
    // ... 既有计数不变 ...
    /// 组内是否包含至少一个写操作（edit / apply_patch / write），用于决定是否附加 `+A -R`。
    has_writes: bool,
    // ...
}

// collect_stats 中：
if crate::app::state::lx::chat::is_write_tool_name(&call.name) {
    stats.has_writes = true;
}

// summary_prefix 统一使用 SUMMARY_COLLAPSED_PREFIX / SUMMARY_EXPANDED_PREFIX：
fn summary_prefix(expanded: bool) -> &'static str {
    if expanded {
        a::SUMMARY_EXPANDED_PREFIX
    } else {
        a::SUMMARY_COLLAPSED_PREFIX
    }
}

// build_parts 末尾仅把 `if stats.is_write_group` 改为 `if stats.has_writes`：
if stats.has_writes {
    // 仍附加 `+A -R` 或未知计数 `+?`
}
```

#### C. `src/ui/text/agent.rs` & `src/ui/main_content/lx/history/cache/signature.rs`

- `src/ui/text/agent.rs:244`：删除常量 `WRITE_SUMMARY_COLLAPSED_PREFIX`（`"± "`），同步清理 `src/ui/text/agent/tests.rs` 对该常量的断言。
- `src/ui/main_content/lx/history/cache/signature.rs:454-462`：`step_signature` 中简化为只判 `is_collapsible_tool(call)`；`:548` 中将 `is_write_collapsible_tool_name` 改为 `is_write_tool_name`，保证写工具 diff 统计更新时摘要头缓存正确失效。
- `docs/standards/tui-design-requirements.md:133`：更新大折叠规范说明，注明 `edit`/`apply_patch`/`write` 已统一并入唯一 `»` / `«` 大折叠并在摘要头保留 `+A -R`。

---

## 2. 系统提示词关键正文规范（防单一大折叠 & 杜绝内心独白）

### 2.1 现状分析

- `src/chat/prompt.rs:28` 当前 `PROMPT_VERSION = "lx-32"`；`## Responsiveness`（`:69-73`）为：
  - `Before the first tool call of a multi-step task, send at most 1 brief sentence on direction (skip simple lookups).`
  - `Do not narrate routine reads, searches, code-graph lookups, edits, or checks; keep reasoning in the thinking channel.`
  - `During work, send a 1-sentence update only for a new phase, concrete discovery, tradeoff/blocker, or plan change; never end after a preamble without tool calls.`
- **统一大折叠后的新风险**：
  - 当 `edit`/`write` 也进入唯一大折叠后，如果模型整轮只输出思考+工具调用，或只在工具间输出一句 `<= 2` 行、`<= 220` 字符的纯文本（会被 `is_absorbable_commentary_step` 吸收），用户看到的将是「整轮一个长达几十次调用的巨型折叠 + 最后才出最终回复」，丧失过程可观测性。
  - 反之，若无约束鼓励输出，模型容易退化成流水账式内心独白（`"I will call read on foo.rs"` / `"Let me check bar.rs next"`），污染消息流。

### 2.2 目标设计（提示词 + UI 协同）

- **UI 侧（`src/app/state/lx/chat/queries.rs:101-117`）**：**保持现行 `is_absorbable_commentary_step` 不变**，继续作为兜底防线，把夹在工具之间 `<= 2` 非空行且 `<= 220` 字符的无结构纯文本短独白收进大折叠（展开后压暗显示）。
- **提示词侧（`src/chat/prompt.rs`）**：
  - 递增 `PROMPT_VERSION`：`"lx-32"` -> `"lx-33"`；
  - 精准重写 `## Responsiveness`（全英文，严守字节预算 `<= 12 KiB` 基础提示 / `<= 16 KiB` 全量）：
    1. **明确禁止内心独白 / 工具播报**：点名禁止 `"I will call ..."`, `"Let me inspect ..."`, `"Now I'll edit ..."` 等宣布下一步工具动作的独白，这类推理留在 thinking 通道。
    2. **明确要求在关键阶段边界输出实质正文**（用于自然切开多阶段任务，避免整轮只有一个大折叠）：
       - 仅在真正有信息增量的节点输出：例如**调查/根因定位完成后切入修改前**、**遇到关键发现/权衡/阻塞时**、**完成主要实现阶段切入验证前**；
       - 内容必须是**结论性干货**（根因、影响文件、设计取舍、变更摘要），使用紧凑的结构化表达（例如 2-3 条短要点或小节标题 + 结论），从而既对用户有高阅读价值，又天然具备结构化特征不会被 UI 当作废话短独白吞进大折叠；
       - 简单单步查询不强行加中间正文；绝不在前言后不调工具就结束回合。

### 2.3 关键代码变更（`src/chat/prompt.rs`）

```rust
pub const PROMPT_VERSION: &str = "lx-33";
```

```markdown
## Responsiveness

- Before the first tool call of a multi-step task, send at most 1 brief sentence on direction (skip simple lookups).
- Never emit inner monologue or play-by-play tool narration (e.g., "I will call X", "Let me check Y", "Now I'll edit Z"); keep tool-selection reasoning in the thinking channel.
- At major phase checkpoints on multi-step work (after root-cause or architecture discovery before editing, on a concrete tradeoff/blocker, or after implementation before verification), emit a concise substantive checkpoint—such as a short heading or 2-3 compact bullets stating key findings, root cause, or design decisions—so long turns do not collapse into one opaque tool block. Never end a turn after a checkpoint without continuing work or finishing.
```

- 同步更新 `src/chat/prompt/tests.rs`：
  - `PROMPT_VERSION == "lx-33"`；
  - `prompt_enforces_phase_driven_commentary_and_self_contained_final` 校验新关键词（禁止内心独白与关键阶段实质正文要求）；
  - 保持 `model_facing_prompts_are_english_only` 与大小预算测试全绿。

---

## 3. Todo Item 与 lx Plan 完成项添加删除线

### 3.1 现状与风险核查

- `src/ui/style/todo.rs:21-23` 中 `todo_status_done()` 仅返回 `muted()`（无 `CROSSED_OUT`），且 `todo_type_prefix`（`:90-112`）在 `TodoStatus::Done` 时也返回 `todo_status_done()`。
- 全仓库 4 处 Todo/Plan 渲染位现状与**关键折行隐患**：
  1. **lx `update_plan` 卡片**（`src/ui/main_content/lx/history/tool/plan.rs:196-226`）：
     - 当前 `Completed` 设 `(marker_style, step_style) = (style::todo_status_done(), style::todo_status_done())`；
     - **折行陷阱（`:221`）**：多行折行续行（`idx > 0`）的缩进空白 `hang_pad` 当前直接用 `step_style` 绘制！若直接给 `step_style` 加 `CROSSED_OUT`，续行左侧空白会出现一条丑陋的悬空删除线！必须将 `hang_pad` 改为无删除线样式（如 `style::text()` 或 `marker_style`）。
  2. **右侧 Todo 列表**（`src/ui/right_panel/todo/item.rs:268-282, 470-569`）：
     - `status_style`（绘制 `[x]`）与 `text_style`（绘制正文）已拆分，树连线用 `style::todo_group_connector`，优先级用 `style::todo_priority_badge`；
     - `render_wrapped_text` 对首行拆出 `<type>:` 前缀用 `style::todo_type_prefix(color, status)`，剩余正文与续行用 `cell_style`（来源 `text_style`）；拖拽淡化态用 `style::muted()`（仍需保留非拖拽时的 `CROSSED_OUT`，或拖拽时若原项已完成是否保留：保持 `drag_dimmed` 走 `muted()` 或跟随 `text_style` 均可，推荐 `text_style(row.status)` 仅按状态决定，拖拽态在原有逻辑中覆盖为 `muted()`，已完成项本身已是 `muted()` 叠加 `CROSSED_OUT`，因此在拖拽态对 `Done` 保留 `todo_text_done()` 更自然）。
  3. **Prompt 底部 Todo 栏**（`src/ui/right_panel/prompt/todo_bar.rs:481-610`）：
     - 顶部分割线 `[x]` 走 `status_style(Done)`；正文行前导 `• ` 与续行前导 `"  "` 走非删除线样式（`status_style(Done)` / `muted()`），正文内容（含 `<type>:` 前缀）走 `text_style(Done)`。
  4. **Prompt `/addTodo` 选择面板**（`src/ui/right_panel/prompt/panels/slash.rs:210-280`）：
     - 主行 `[x]`、`P(n)`、绑定标签 `[current]`/`[bound]` 走 `todo_status_done()` / 各自标签色（无删除线）；正文（含 `<type>:`）与子项 `├─ `/`└─ ` 后的正文文本走 `todo_text_done()`（`├─ `/`└─ ` 树连线本身无删除线）。
- **明确不改**：聊天正文 Markdown 渲染（`src/ui/markdown_render/`）中的 `- [x] item` 按 `docs/standards/tui-design-requirements.md` 保持无删除线。

### 3.2 关键代码变更

#### A. `src/ui/style/todo.rs`

```rust
/// 已完成行的状态框、优先级、树连线、圆点等结构元素：压暗灰色，不加删除线。
pub fn todo_status_done() -> Style {
    muted()
}

/// 已完成行的内容文本（含 `<type>:` 类型前缀）：压暗灰色 + 删除线。
pub fn todo_text_done() -> Style {
    muted().add_modifier(Modifier::CROSSED_OUT)
}

/// Todo `<type>:` 前缀样式：已完成时随正文统一压暗并加删除线。
pub fn todo_type_prefix(color: TodoTypeColor, status: TodoStatus) -> Style {
    if status == TodoStatus::Done {
        return todo_text_done();
    }
    // ... 原有未完成/进行中着色不变 ...
}
```

#### B. `src/ui/main_content/lx/history/tool/plan.rs`

```rust
let (marker_style, step_style) = match status {
    PlanStepView::Pending => (style::todo_status_open(), style::md_read_body()),
    PlanStepView::InProgress => (style::todo_status_active(), style::md_read_body()),
    PlanStepView::Completed => (style::todo_status_done(), style::todo_text_done()),
};
// 续行缩进空白绝不带 CROSSED_OUT：
let pad_style = style::text();
let lines = wrapped
    .into_iter()
    .enumerate()
    .map(|(idx, piece)| {
        if idx == 0 {
            vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(piece, step_style),
            ]
        } else {
            vec![
                Segment::new(hang_pad.clone(), pad_style),
                Segment::new(piece, step_style),
            ]
        }
    })
    .collect();
```

#### C. 其余 3 处 Todo 渲染位

- `src/ui/right_panel/todo/item.rs:277-282`：`text_style(TodoStatus::Done)` 返回 `style::todo_text_done()`；`status_style(TodoStatus::Done)` 维持 `style::todo_status_done()`；`todo_group_connector` 与 `todo_priority_badge` 维持 `style::todo_status_done()`。
- `src/ui/right_panel/prompt/todo_bar.rs:601-607`：`text_style(TodoStatus::Done)` 返回 `style::todo_text_done()`；检查 bullet `• ` 与续行缩进 `"  "` 使用 `status_style(status)`（不带 `CROSSED_OUT`），仅内容文本与 `<type>:` 前缀用 `text_style(status)` / `todo_type_prefix`。
- `src/ui/right_panel/prompt/panels/slash.rs:215-275`：已完成条目的 `[x]`、`P(n)`、树连线 `├─ `/`└─ ` 与标签保持 `todo_status_done()` / 标签色，条目正文与子项正文改用 `style::todo_text_done()`（含 `<type>:` 前缀）。

---

## 4. Plan ↔ Build 交互升级（`Shift+Tab` + 多轮 Q&A 4 项选择面板 + 提示词引导）

### 4.1 业界参考：最新 Claude Code（2026）处理机制

通过联网调研 Claude Code 官方文档（Permission Modes / Interactive Mode / ExitPlanMode）：
1. **`Shift+Tab` 模式切换**：无审批面板时按 `Shift+Tab` 切换工作模式；当 `ExitPlanMode` 审批面板已打开时，按 `Shift+Tab` 直接批准进入执行（或 `Esc` 先关闭面板）。
2. **多轮 Q&A 后的审批面板**：Claude Code 通过 Plan Mode 系统提示词强约束模型——在 Q&A 收敛后回合末尾必须调用 `ExitPlanMode` 弹出选项面板（如「保留上下文自动执行 / 清空上下文自动执行 / 手动审批 / 留在 Plan」），而不是纯文本问「准备好了吗？」。
3. **结合 lx-tui 痛点的超越点**：
   - 在 lx-tui 中，用户在 Plan 模式下连续讨论多轮 Q&A 后，模型可能尚未调用 `request_build`（或者用户追问新消息自动清空了之前的 `pending_build_review`）；
   - 当前代码此时按 `/build` 会落入 `for_empty_plan()`（只有「Return to build / Stay in plan」2 项，无法保留上下文直启或压缩上下文直启），甚至在存在 `plan_bound_docs` 时直接报 toast 拦死！
   - 本设计采用**「快捷键 + 统一 4 项面板 + `<plan_mode>` 提示词引导」三路闭环**彻底解决。

### 4.2 完整交互流与面板布局

#### `Shift+Tab`（`LxInput::PrevStep`）路由决策流

Shift+Tab in lx pane (`LxInput::PrevStep`)
  ├─> [when overlay / ask / btw / task_page active] keep existing behavior
  ├─> [when SlashPanel::BuildReview open] confirm active option -> `apply_build_review_enter`
  ├─> [when other slash / mention / refer / paste open] ignore (no mode switch)
  ├─> [when Automation entry] cycle `openclaw.send_mode` (unchanged)
  ├─> [when AiWeb home toggleable] toggle prompt injection (unchanged)
  └─> [when Native / Hybrid entry] (list outdent REMOVED)
        ├─> [when WorkMode::Build] switch to Plan (preserve draft + busy guard + toast)
        └─> [when WorkMode::Plan] open BuildReviewPanel (preserve draft as optional custom note)

#### 统一 4 项 Build 选择面板（`SlashPanel::BuildReview`）

情况 A：已有正式 `request_build` 待审提案（`pending_build_review = Some(req)`），或 Plan 会话已有对话 / 已绑定文档（`!messages.is_empty() || !plan_bound_docs.is_empty()`）

┌──────────────────────────────────────────────────────────────────────┐
│ Switch to Build · context 48%                                        │
├──────────────────────────────────────────────────────────────────────┤
│ > Compact context (48% used) and build  Summarize, switch & build    │
│   Build with current context            Keep Q&A context & implement │
│   Switch to Build only                  Exit Plan, no auto-start     │
│   Stay in plan                          Keep discussing in Plan      │
└──────────────────────────────────────────────────────────────────────┘
（注：上下文使用率 < 40% 时，`Approve and build` / `Build with current context` 排第 1，`Compact context ...` 排第 2；>= 40% 时自动将 `Compact` 置顶为默认第 1 项。）

情况 B：真正空 Plan（`pending_build_review == None && messages.is_empty() && plan_bound_docs.is_empty()`）

┌──────────────────────────────────────────────────────────────────────┐
│ Exit Empty Plan                                                      │
├──────────────────────────────────────────────────────────────────────┤
│ > Switch to Build only                  Exit Plan, no auto-start     │
│   Stay in plan                          Keep discussing in Plan      │
└──────────────────────────────────────────────────────────────────────┘

### 4.3 详细状态机与边界处理

#### A. 移除主输入框 `Shift+Tab` 列表反缩进

- `src/app/update/pane.rs:715-717`：删除 `if list_edit::can_edit_list(lx) { list_edit::apply_main_list_edit(state, pane_id, false); }`；
- `src/app/update/pane/list_edit.rs`：检查 `apply_main_list_edit` 是否仅剩 `indent = true`（`Tab` 缩进）调用，清理多余的 `indent: bool` 参数或保留 `DetailComposer` 自己的反缩进（不破坏右侧 Prompt 编辑器和 DetailComposer 的 `BackTab`）；
- `src/app/update/pane.rs` 在 `SlashPanel` 拦截分支内，为 `LxInput::PrevStep` 增加：
  ```rust
  LxInput::PrevStep
      if matches!(slash, super::super::state::SlashPanel::BuildReview(_)) =>
  {
      super::chat::work_mode::apply_build_review_enter(state, pane_id);
      return;
  }
  ```
- 在主输入框 `LxInput::PrevStep` 分支（无浮层/无 `ask`/`btw`/无其他 slash/mention/refer/paste 面板时），对 `LxEntry::Native | LxEntry::Hybrid` 分派：
  ```rust
  if matches!(lx.entry, LxEntry::Native | LxEntry::Hybrid) {
      super::chat::work_mode::toggle_work_mode_shortcut(state, pane_id);
      return;
  }
  ```

#### B. `BuildReviewOptionKind` 与 `BuildReviewPanel`（`src/app/state/lx/work_mode.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildReviewOptionKind {
    /// 正式提案审批：批准并保留上下文立即在 Build 模式实施。
    ApproveAndBuild,
    /// 正式提案审批：先 `/compact` 压缩再批准实施。
    CompactAndBuild,
    /// 无正式 `request_build` 提案（多轮 Q&A / 未提交绑定文档）：直接切 Build 并按当前 Plan 上下文开始实施。
    BuildFromPlanContext,
    /// 无正式提案：先 `/compact` 压缩当前 Q&A 上下文，完成后自动切 Build 并开始实施。
    CompactAndBuildFromPlanContext,
    /// 仅切回 Build 模式，不自动发送实施轮次（保留输入框草稿供用户自由编辑）。
    ReturnToBuildEmpty,
    /// 留在 Plan 模式，关闭面板（保留草稿与待审提案）。
    StayInPlan,
}
```

- **构造器升级**：
  - `BuildReviewPanel::for_review_with_usage(req, used_percent)`：由原 3 项升级为 **4 项**（新增 `ReturnToBuildEmpty` -> `"Switch to Build only"` 位于 `Stay in plan` 之前，方便有正式提案时也能一键只切回 Build 不自动开跑）。
  - 新增 `BuildReviewPanel::for_plan_context_with_usage(bound_docs: &[String], used_percent: Option<u8>)`：
    - `request: None`；
    - 若 `bound_docs` 非空，在 `context_lines` 展示已绑定文档路径 + 提示 `"Bound docs (not formally submitted — will be referenced in Build)"`，不再被 `LX_WORK_MODE_REVIEW_MISSING_DOCS` 报错拦截；
    - 构造 4 项：`BuildFromPlanContext`、`CompactAndBuildFromPlanContext`（`>= 40%` 置顶）、`ReturnToBuildEmpty`、`StayInPlan`。
  - `BuildReviewPanel::for_empty_plan()`：仅在 `request.is_none() && messages.is_empty() && bound_docs.is_empty()` 时使用（2 项：`Switch to Build only` / `Stay in plan`）。

#### C. 无提案直启与压缩后直启的完整链路

1. **`BuildFromPlanContext`（保留上下文立即执行）**：
   - 在 `apply_build_review_enter` (`src/app/update/chat/work_mode.rs`) 中：
     - 先检查忙态拦截（`compact.running.is_some()` 或 `chat.request.is_busy()` / `pending_actions` 非空时拒绝并弹 lx toast，不关闭面板）；
     - 取出输入框草稿作为 `custom_message`（清空输入框并关闭面板）；
     - 读取当前 `bound_docs = lx.plan_bound_docs.clone()`；
     - 同步切换 `work_mode = WorkMode::Build`，`work_mode_epoch += 1`，清空 `plan_bound_docs` / `pending_build_review` / `dismissed_build_review_id` / `superseded_build_review_title`，调用 `sync_work_mode_across_panes`，发射 `Effect::PersistWorkMode`；
     - 构造执行指令 `let prompt = crate::chat::work_mode::build_plan_context_execution_prompt(&bound_docs, custom_message.as_deref(), false);`；
     - 写入 `lx.import_full_text(&prompt)` 并调用 `super::try_send(state, pane)` 立即启动 Build 实施轮次！
2. **`CompactAndBuildFromPlanContext`（先压缩再自动切 Build 执行）**：
   - 泛化 `PendingBuildAfterCompact` (`src/app/state/lx/work_mode.rs`)：
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq)]
     pub enum PendingBuildSource {
         Reviewed {
             request_id: String,
             content_version: String,
             approval_operation_id: String,
             review_title: String,
             review_body: ReviewBody,
         },
         DirectPlanContext {
             bound_docs: Vec<String>,
         },
     }

     pub struct PendingBuildAfterCompact {
         pub compact_operation_id: String,
         pub session_id: String,
         pub epoch: u64,
         pub source: PendingBuildSource,
         pub custom_message: Option<String>,
     }
     ```
   - 在 `apply_build_review_enter` 中：
     - 校验同 `CompactAndBuild` 一致的忙态门禁（`compact.running`、`chat.request.is_busy()`、子代理/shell/steer 等）；
     - 仍留在 `WorkMode::Plan`，冻结并取出 `custom_message`，发射 `Effect::StartDirectBuildAfterCompact { pane, session_id, epoch, bound_docs, custom_message }`（或在 `Effect::CompactSession` 外统一由 `src/event/chat/work_mode.rs` 启动 `/compact` 并写入 `pending_build_after_compact`）；
   - 当 `src/event/chat/compact.rs` 收到 `CompactOutcome::Committed` 时：
     - `PendingBuildSource::Reviewed { .. }` -> 走既有 `finalize_approve_and_build(..., compacted: true)`；
     - `PendingBuildSource::DirectPlanContext { bound_docs }` -> 调用新函数 `finalize_direct_build_from_plan(state, persistence, pane, &pending.session_id, pending.epoch, &bound_docs, pending.custom_message, true)`：校验 `epoch` 仍一致且仍在 `Plan` -> 切 `Build` + `epoch += 1` + 持久化 `PersistWorkMode` -> 构造 `build_plan_context_execution_prompt(&bound_docs, custom_message.as_deref(), true)` -> 触发发送；
   - 当 `CompactOutcome::Failed | Empty` 时：与既有 `CompactAndBuild` 完全一致，保持在 Plan 模式、若输入框为空自动还原冻结的 `custom_message` 草稿。
3. **`build_plan_context_execution_prompt` (`src/chat/work_mode.rs`)**：
   - 复用 `<build_approved>` / `<build_approved compacted="true">` 外层标签（无 `version` 属性），确保历史列表由 `src/ui/main_content/lx/history/build_approved.rs` 自动渲染为统一的 `◆ Build approved`（或 `◆ Build approved · compacted`）系统事件卡片，零数据库迁移！
   ```rust
   pub fn build_plan_context_execution_prompt(
       bound_docs: &[String],
       custom_message: Option<&str>,
       compacted: bool,
   ) -> String {
       let mut lines = Vec::new();
       if compacted {
           lines.push(
               "Switched to Build mode after compacting the Plan discussion. Implement the agreed plan based on the compacted summary and any referenced plan documents."
                   .to_string(),
           );
       } else {
           lines.push(
               "Switched to Build mode from the Plan discussion. Implement the agreed plan based on the Q&A and design decisions above."
                   .to_string(),
           );
       }
       if !bound_docs.is_empty() {
           lines.push("Referenced plan documents:".to_string());
           for path in bound_docs {
               lines.push(format!("- {path}"));
           }
       }
       if let Some(msg) = custom_message.map(str::trim).filter(|s| !s.is_empty()) {
           lines.push(String::new());
           lines.push(format!("Additional user instructions:\n{msg}"));
       }
       let open = if compacted {
           format!("{BUILD_APPROVED_OPEN_TAG} compacted=\"true\">")
       } else {
           format!("{BUILD_APPROVED_OPEN_TAG}>")
       };
       format!("{open}\n{}\n{BUILD_APPROVED_CLOSE_TAG}", lines.join("\n"))
   }
   ```
4. **注意 `ReturnToBuildEmpty` 在 `pending_build_review` 存在时的处理**：
   - 当存在 `pending_build_review` 时选择 `Switch to Build only`：除了本地切 `Build` + `PersistWorkMode` + 清空 `pending_build_review` 与 `plan_bound_docs`，在 daemon/持久化侧也需要取消待审记录（或在 `PersistWorkMode(Build)` 时 daemon 侧已按切回 Build 自动作废旧提案——实现阶段需核对 `src/event/chat/work_mode.rs` / daemon `set_work_mode` 逻辑，确保无孤儿 pending review）。

#### D. `<plan_mode>` 提示词引导增强（`src/chat/work_mode.rs:529-612`）

在 `render_plan_mode_context_with_tools` 的 `Workflow:` 段落强化 Q&A 收口规则（全英文）：
```text
3. Once your Q&A discussion converges on an actionable implementation plan (or bound plan docs are ready), proactively call `request_build` at the end of your turn to present the approval/build options panel, then end your turn. Do not end a converged planning turn by asking in plain text "ready to implement?"—use `ask` only when genuine ambiguities remain, and `request_build` once ready for Build sign-off.
```

---

## 5. `/plan` 与 `/build` 多行提示词检测与执行统一

### 5.1 现状问题（已核实代码）

| 输入示例 | 当前行为 | 问题 |
| --- | --- | --- |
| `/plan do X\nline 2` | 切 Plan 并发送 `do X\nline 2` | 仅碰巧命中 `strip_prefix("/plan ")` |
| `/plan\nline 2` | **不触发**，当普通文本发出 | 换行不是 ASCII 空格 `' '` |
| `/plan\tdo X` | **不触发** | Tab 不是 ASCII 空格 `' '` |
| `/build note` / `/build\nnote` | **不触发**，当普通文本发出 | 只判 `raw == "/build"` |
| `line 1\n/plan` | 提交时不触发，**但打字时第 2 行误弹 `/` 面板**，按回车直接清空 `line 1`！ | `lx::slash::parse::slash_trigger` 按当前行起算而非全文首行 |

### 5.2 目标设计（对齐 `/btw` 与 `/review`）

1. **统一首行首词解析器（`src/app/state/lx/slash/parse.rs`）**：
   - 新增 `parse_plan_command(input: &str) -> Option<Option<&str>>` 与 `parse_build_command(input: &str) -> Option<Option<&str>>`（复用通用内部 helper `parse_head_slash_command(input, "plan")`）：
   ```rust
   /// 仅当全文首行首词为 `/<cmd>`（允许行首空格/Tab，禁止前导换行）且其后为空或任意空白（含空格/Tab/换行）时匹配。
   /// 返回 `Some(None)` 表示裸命令，返回 `Some(Some(payload))` 表示剥离命令与首尾空白后的多行正文。
   fn parse_head_slash_command<'a>(input: &'a str, cmd: &str) -> Option<Option<&'a str>> {
       let trimmed = input.trim_start_matches([' ', '\t']);
       let rest = trimmed.strip_prefix('/')?.strip_prefix(cmd)?;
       if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
           return None;
       }
       let payload = rest.trim();
       Some((!payload.is_empty()).then_some(payload))
   }

   pub fn parse_plan_command(input: &str) -> Option<Option<&str>> {
       parse_head_slash_command(input, "plan")
   }

   pub fn parse_build_command(input: &str) -> Option<Option<&str>> {
       parse_head_slash_command(input, "build")
   }
   ```
   - 效果矩阵：
     - `"/plan"` -> `Some(None)`
     - `"  /plan do X\nline 2"` -> `Some(Some("do X\nline 2"))`
     - `"/plan\nline 2\nline 3"` -> `Some(Some("line 2\nline 3"))`
     - `"/build"` -> `Some(None)`
     - `"/build\n先改核心模块\n再补测试"` -> `Some(Some("先改核心模块\n再补测试"))`
     - `"/build 先改核心模块\n再补测试"` -> `Some(Some("先改核心模块\n再补测试"))`
     - `"line 1\n/plan"` -> `None`（普通多行消息）
     - `"\n/plan"` -> `None`（普通多行消息，不因前导换行误触）
     - `"/planner"` / `"/builder"` -> `None`（边界校验拦截）

2. **`/build <note>` / `/build\n<note>` 与面板的优雅衔接（`src/app/update/chat/work_mode.rs`）**：
   - `apply_build_command(state, pane, note: Option<&str>, preserve_existing_input: bool)`：
     - 若通过 `/build` 提交且带 `note = Some(text)`：在打开 `SlashPanel::BuildReview` 时，**将输入框替换为 `text`**（剥离 `/build` 命令头，保留多行补充指令在输入框中）！
       - 选 `Approve and build` / `Build with current context` / `Compact and build` -> 自动读取 `lx.input` 作为 `custom_message` 注入 `<build_approved>`；
       - 选 `Switch to Build only` / `Stay in plan` 或按 `Esc` -> 多行补充指令安稳留在输入框中，零丢稿！
     - 若通过 `/build` 裸命令（`note = None, preserve_existing_input = false`）：按原行为清空输入框 `"/build"` 后打开面板。
     - 若通过 `Shift+Tab`（`note = None, preserve_existing_input = true`）：原样保留输入框已有草稿并打开面板。
     - 若已在 Build 模式执行 `/build`：
       - 裸命令 `note = None`：清空输入，提示 `LX_WORK_MODE_ALREADY_BUILD`；
       - 带正文 `note = Some(text)`：将输入替换为 `text`（不丢用户正文！），提示 `LX_WORK_MODE_ALREADY_BUILD`，方便用户直接回车发送。

3. **修复 lx 输入框第 2+ 行误弹 `/` 面板（`src/app/state/lx/slash/parse.rs:52-75`）**：
   ```rust
   pub fn slash_trigger(input: &str, cursor: usize) -> Option<String> {
       if cursor > input.len() || !input.is_char_boundary(cursor) {
           return None;
       }
       let before = &input[..cursor];
       // lx 聊天斜杠命令只认首行首词；第 2 行起（输入中光标前已有换行）永不触发 `/` 候选面板。
       if before.contains('\n') {
           return None;
       }
       let trimmed_prefix = before.trim_start_matches([' ', '\t']);
       if !trimmed_prefix.starts_with('/') || trimmed_prefix.contains(char::is_whitespace) {
           return None;
       }
       Some(trimmed_prefix.to_string())
   }
   ```
   - 注意：**绝不动 `src/app/markdown/slash.rs`**（右侧 Prompt 文档中的 `/addTodo` / `/add` 模板命令仍支持任意行触发）。
   - 同步更新 `src/app/state/lx/slash/parse/tests.rs`（原 `first\n  /cd` 断言更新为 `None` 并补齐 `/plan` / `/build` 多行测试）。

---

## 6. 消息列表 `ask` 卡片 QA 配色重设计

### 6.1 现状问题（`src/ui/main_content/lx/history/tool/ask.rs:50-62`）

- 当前 `Q1: ` 与题干同为 `style::agent_step_detail()`（普通终端 `DIM`，暗淡且前缀与内容无区分）；
- `A1: ` 与回答同为 `style::md_read_body()`（冷岩板灰 `#dce2ec`，前缀与内容无区分）；
- 回答为空时的 `(no answer)` 也错误使用亮正文色 `style::md_read_body()`。

### 6.2 目标配色设计（严格遵循用户指定 & H1 · Crisp Slate 色板）

| 语义元素 | Style Token（`src/ui/style/lx.rs`） | RGB / 修饰符 | 视觉层次说明 |
| --- | --- | --- | --- |
| `Qn: ` 前缀 | `chat_ask_question_prefix()` | `#b89246` (`Rgb(0xb8, 0x92, 0x46)`) + `Modifier::BOLD` | 深麦黄加粗，稳重锚定问题行首，不与运行中琥珀橙 `#de8f54` 撞色 |
| Question 题干 | `chat_ask_question_text()` | `#dfc17a` (`CHAT_TOOL_PARAM_YELLOW`) | 柔麦黄，同色系比 `Qn:` 略亮柔和，清晰易读 |
| `An: ` 前缀 | `chat_ask_answer_prefix()` | `#9aa6ba` (`Rgb(0x9a, 0xa6, 0xba)`) + `Modifier::BOLD` | Crisp Slate 深岩灰加粗（对齐 `crisp_slate::QUOTE`），锚定回答行首 |
| Answer 回答正文 | `chat_ask_answer_text()` | `#dce2ec` (`md_read_body()`) | Crisp Slate 亮冷岩板灰，同色系比 `An:` 更亮，突出用户最终决策 |
| `(no answer)` 空答 | `chat_ask_no_answer()` | `muted()` (`Modifier::DIM`) | 压暗区分未作答与真实回答 |

### 6.3 关键代码变更

#### A. `src/ui/style/lx.rs`

```rust
/// Ask 卡片 `Qn:` 前缀：深麦黄（`#b89246`），与题干柔麦黄 `#dfc17a` 形成同色系深浅层次。
const CHAT_ASK_QUESTION_PREFIX: Color = Color::Rgb(0xb8, 0x92, 0x46);
/// Ask 卡片 `An:` 前缀：深岩灰（`#9aa6ba`，对齐 Crisp Slate `QUOTE`），与回答亮岩灰 `#dce2ec` 形成同色系深浅层次。
const CHAT_ASK_ANSWER_PREFIX: Color = Color::Rgb(0x9a, 0xa6, 0xba);

/// Ask 卡片问题前缀（`Q1: `）：深麦黄加粗。
pub fn chat_ask_question_prefix() -> Style {
    Style::default()
        .fg(CHAT_ASK_QUESTION_PREFIX)
        .add_modifier(Modifier::BOLD)
}

/// Ask 卡片问题题干：柔麦黄（`#dfc17a`）。
pub fn chat_ask_question_text() -> Style {
    Style::default().fg(CHAT_TOOL_PARAM_YELLOW)
}

/// Ask 卡片回答前缀（`A1: `）：深岩灰加粗。
pub fn chat_ask_answer_prefix() -> Style {
    Style::default()
        .fg(CHAT_ASK_ANSWER_PREFIX)
        .add_modifier(Modifier::BOLD)
}

/// Ask 卡片回答正文：Crisp Slate 亮冷岩板灰（`#dce2ec`）。
pub fn chat_ask_answer_text() -> Style {
    super::md_read_body()
}

/// Ask 卡片无回答占位（`(no answer)`）：压暗次要信息。
pub fn chat_ask_no_answer() -> Style {
    muted()
}
```

#### B. `src/ui/main_content/lx/history/tool/ask.rs`

```rust
let (answers, answer_style) = if question.answers.is_empty() {
    (a::ASK_NO_ANSWER.to_string(), style::chat_ask_no_answer())
} else {
    (
        question
            .answers
            .iter()
            .map(|answer| single_line(answer, SAMPLE_CHARS))
            .collect::<Vec<_>>()
            .join(", "),
        style::chat_ask_answer_text(),
    )
};
Node::block(vec![
    vec![
        Segment::new(a::ask_question_prefix(index), style::chat_ask_question_prefix()),
        Segment::new(
            single_line(prompt, SAMPLE_CHARS),
            style::chat_ask_question_text(),
        ),
    ],
    vec![
        Segment::new(a::ask_answer_prefix(index), style::chat_ask_answer_prefix()),
        Segment::new(answers, answer_style),
    ],
])
```

---

## 7. 影响文件与测试清单总览

| 模块 | 涉及核心文件 | 涉及外部测试文件 |
| --- | --- | --- |
| 1. 统一大折叠 | `src/app/state/lx/chat/queries.rs`, `src/app/state/lx/chat.rs`, `src/ui/main_content/lx/history/tool_summary.rs`, `src/ui/main_content/lx/history/cache/signature.rs`, `src/ui/text/agent.rs`, `docs/standards/tui-design-requirements.md` | `src/app/state/lx/chat/queries/tests.rs`, `src/ui/main_content/lx/history/tool_summary/tests.rs`, `src/ui/main_content/lx/history/tests/tool_summary/mod.rs`, `src/ui/main_content/lx/history/tests/tool_summary/streaming.rs`, `src/ui/text/agent/tests.rs` |
| 2. 系统提示词 | `src/chat/prompt.rs` | `src/chat/prompt/tests.rs` |
| 3. Todo/Plan 删除线 | `src/ui/style/todo.rs`, `src/ui/main_content/lx/history/tool/plan.rs`, `src/ui/right_panel/todo/item.rs`, `src/ui/right_panel/prompt/todo_bar.rs`, `src/ui/right_panel/prompt/panels/slash.rs` | `src/ui/right_panel/todo/tests.rs`, `src/ui/right_panel/todo/tests/grouping.rs`, `src/ui/right_panel/todo/tests/type_prefix.rs`, `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`, `src/ui/right_panel/prompt/todo_bar/tests/type_prefix.rs`, `src/ui/right_panel/prompt/panels/tests.rs`, `src/ui/main_content/lx/history/tool/plan/tests.rs` |
| 4. Plan↔Build & Shift+Tab | `src/app/state/lx/work_mode.rs`, `src/app/update/pane.rs`, `src/app/update/pane/list_edit.rs`, `src/app/update/chat/work_mode.rs`, `src/app/effect.rs`, `src/event/chat/work_mode.rs`, `src/event/chat/compact.rs`, `src/chat/work_mode.rs`, `src/ui/text/work_mode.rs`, `src/ui/main_content/lx/slash.rs` | `src/app/update/chat/tests/work_mode.rs`, `src/app/update/pane/tests.rs`（或对应 pane 测试）, `src/event/chat/tests/work_mode_compact.rs`, `src/chat/work_mode/tests.rs` |
| 5. `/plan` `/build` 多行 | `src/app/state/lx/slash/parse.rs`, `src/app/state/lx/slash.rs`, `src/app/update/chat/work_mode.rs`, `src/app/update/chat/slash.rs` | `src/app/state/lx/slash/parse/tests.rs`, `src/app/update/chat/tests/work_mode.rs` |
| 6. Ask 卡片 QA 配色 | `src/ui/style/lx.rs`, `src/ui/main_content/lx/history/tool/ask.rs` | `src/ui/main_content/lx/history/tool/ask/tests.rs` |

---

## 8. 风险与回滚考量

1. **Daemon / 会话持久层兼容性**：
   - 本次改动**不涉及数据库 Schema 变更**；`build_plan_context_execution_prompt` 复用既有 `<build_approved>` 标签，`parse_build_approved_prompt` 与 `ui/main_content/lx/history/build_approved.rs` 已原生支持无 `version` 的 `<build_approved>` 卡片渲染。
   - 需特别确认在有 `pending_build_review` 时用户选 `Switch to Build only`（`ReturnToBuildEmpty`），daemon 与本地状态同步清理旧 `pending_build_review`，防止 SSE 重连回弹旧面板。
2. **`Shift+Tab` 误触与已有测试回归**：
   - 移除 lx 主输入框 `Shift+Tab` 列表反缩进后，需检查所有 `list_edit` 单元测试并更新对应断言（保留右侧 Prompt 面板与 `DetailComposer` 的 `BackTab` 反缩进）。
3. **缓存指纹一致性**：
   - `tool_summary_header_signature` 保留对 `is_write_tool_name(&call.name)` 的 `call.summary` 哈希，确保混排组内写工具流式完成时 `+A -R` 实时刷新不出现脏缓存。
4. **视觉与交互人工验证**：
   - TUI 真实色彩观感（Ask 麦黄/亮岩灰对比度、Todo/Plan 删除线折行对齐）与终端快捷键（Ghostty / iTerm2 下 `Shift+Tab` -> `BackTab`）需用户在 `cargo run` 中实测确认。
