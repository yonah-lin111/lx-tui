# Design: lx 后台任务状态栏直达、`/review` 命令、Plan/Todo 样式统一（去删除线）、`/model` 修复与收藏、Plan 多轮追问与改文档

本文档覆盖 6 项经需求澄清与补充确认的 `lx` 端交互、渲染与持久化改进，均遵循 `app/`（纯状态与更新）与 `ui/`（纯渲染与几何命中）边界、TUI 英文可见文案规范、以及外部测试文件规范。

---

## 总览与范围确认

| # | 模块 | 目标 | 关键结论（已与用户确认） |
|---|------|------|--------------------------|
| 1 | 底部状态栏后台任务直达 | 点击 `process / subagent / external / blocked` 指标打开后台任务管理页 | 指标位于底部状态栏 `src/ui/main_content/lx/status.rs`；按分段精确命中：`process -> Processes`、`subagent`/`blocked -> Agents`、`external -> External`。 |
| 2 | `/review` 代码评审命令与内置 `reviewer` 角色 | 新增 `/review` 命令与第 4 个内置角色 `reviewer` | 混合方案（Codex 目标选择面板 + Claude Code 内联参数 + 独立只读内置 `reviewer` 后台子代理）：无参打开 4 项预设面板，带参直接启动；`BaseRole::Reviewer` / `AgentRole::Reviewer` 拥有只读工具面并允许派发最多 4 个并行 `explorer`（最大深度 2）；发起时立即渲染常显 `◆ Code review` 系统卡片（对齐 `Spawn agent` 样式，点击直达 `TaskTab::Agents`）且不立刻唤醒主代理；完成后自动回传 `[P0]`–`[P3]` 结构化报告唤醒主会话。 |
| 3 | `update_plan` 与 Todo 样式统一（去删除线 + 三态配色统一） | Plan 卡片与 Todo / Prompt Todo 全面统一 | `update_plan`、右侧 Todo 面板、Prompt 绑定 Todo 栏、`/addTodo` 选择器四处三态标记与配色完全统一：`[ ]` 未完成默认正文色、`[~]` 进行中**黄色**（`Color::Yellow`）、`[x]` 已完成**灰色压暗**（纯 `muted()`，全局移除 Todo/Plan 删除线）。 |
| 4 | `/model` 最近使用模型重启消失（Bug 修复） | 修复重启应用后 `Recent` 丢失 | 修复 3 处 `ai.json` 持久化/覆盖漏洞：`validate_selection_with_connect` 缺 `connect.json` 时拒存 env 预设；`catalog_refresh.rs` 异步探测后用旧快照覆盖 `ai.json`；`db/service.rs` 写入前采用容错加载并保留 `recentModels`/`favoriteModels`。 |
| 5 | `/model` 模型收藏 | 参考 `/resume` 增加收藏功能 | 完全对齐 `/resume`：`Ctrl+F` 与点击 2 列宽 `★` 原地切换不关面板；空过滤按 `Favorites` -> `Recent` -> `All models` 分组去重；持久化为 `ai.json` 的 `favoriteModels`（紧邻 `recentModels`，无需 DB 迁移）。 |
| 6 | Plan 模式与 `update_plan` 隔离、对齐 Claude Code 的 Build Approval | 清晰区分 Plan 模式与 `update_plan`；简化审批交互无 XML 污染 | `BuildReviewPanel` 精简为 3 项（`Approve and build`、`Compact context ... and build`、`Stay in plan`）；关闭审批面板后发送普通消息不再弹窗拦截，直接发送纯净用户输入（禁止向用户消息注入 `<plan_follow_up>`/`<plan_revision>`），自动作废旧提案并通过系统 `<turn_context><runtime_context><plan_review_superseded>` 通知模型继续修订。 |
| 7 | 写操作工具独立大折叠组 | 连续写操作与读/搜折叠分离 | `SummaryGroupKind::Write` 在连续 `>= 2` 个 `edit`/`write`/`apply_patch` 时独立折叠，吸收短过渡独白，折叠态前缀 `± ` + 彩色 `+N -M`（展开态 `« `），支持自由点击展开/收起。 |
| 8 | `TaskTab::Agents` 列对齐与嵌套紧凑树 | 顶层 `[role]` 对齐、子代理紧凑树形展示 | 顶层行拆分 `name` 与 `[role]` 两列垂直对齐；`depth >= 2` 嵌套子代理紧凑显示为 `  ├─ ■ <identity>` / `  └─ ■ <identity>`（保留完整选中/查看/追问能力）。 |
| 9 | `ask` 面板去除 `Other...` 虚线分隔 | 精简 `ask` 面板视觉噪音 | 移除 `OtherDivider`（`┄┄┄`），改用 `RowKind::OptionGap` 空行分隔。 |

---

## 模块 1：底部状态栏后台任务指标点击直达

### 1.1 现状与缺口

- **渲染位置**：`src/ui/main_content/lx/status.rs:335-363` 与 `activity_text_with_blocked` (`:431-459`) 在窗格底部的 `bottom_bar` 绘制运行指标：`1 process · 2 subagents · 1 external · 1 blocked`。
- **缺口**：`StatusLayout.activity` 只记录整段合并矩形，未导出各分段矩形；`handle_lx_pane_mouse_down_left` (`src/event/mouse/press/lx.rs:314-365`) 未对 `status::activity` 做点击命中检测。
- **已有目标入口**：`app::update::open_task_page_at(state, pane, tab)` (`src/app/update/chat/task_page.rs:52`) 支持按 `TaskTab::{Processes, Agents, External, Btw}` 直接打开后台任务页并切到对应 Tab。

### 1.2 数据结构与命中几何（唯一真相）

在 `src/ui/main_content/lx/status.rs` 中，把 `activity_text_with_blocked` 的拼接逻辑抽象为带分段矩形的纯布局函数 `activity_segments`，确保**渲染与鼠标命中共用同一套分段坐标**（遵循 ` 所见即所点 ` 原则）：

```rust
/// 底部状态栏运行指标的单个可点击分段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActivitySegment {
    pub tab: crate::app::state::TaskTab,
    pub label: String,
    pub rect: Rect,
}

fn activity_segments(
    tasks: usize,
    subagents: usize,
    externals: usize,
    blocked: usize,
    origin_x: u16,
    y: u16,
    available: u16,
) -> Vec<ActivitySegment> {
    let candidates = [
        (tasks > 0).then(|| (TaskTab::Processes, text::lx_task_count_label(tasks))),
        (subagents > 0).then(|| (TaskTab::Agents, text::lx_subagent_count_label(subagents))),
        (externals > 0).then(|| (TaskTab::External, text::lx_external_count_label(externals))),
        (blocked > 0).then(|| (TaskTab::Agents, text::lx_subagent_blocked_label(blocked))),
    ];
    let sep_w = sep_w();
    let mut out = Vec::new();
    let mut used = 0u16;
    for (tab, label) in candidates.into_iter().flatten() {
        let label_w = u16::try_from(label.width()).unwrap_or(u16::MAX);
        let prefix_w = if out.is_empty() { 0 } else { sep_w };
        let next_used = used.saturating_add(prefix_w).saturating_add(label_w);
        if next_used <= available {
            let seg_x = origin_x.saturating_add(used).saturating_add(prefix_w);
            out.push(ActivitySegment {
                tab,
                label,
                rect: Rect::new(seg_x, y, label_w, 1),
            });
            used = next_used;
        }
    }
    out
}
```

### 1.3 命中导出与鼠标分派链路

1. `src/ui/main_content/lx/status.rs` 导出：
   - `pub(crate) fn status_activity_hit(bar: Rect, lx: &Lx, col: u16, row: u16) -> Option<TaskTab>`：当处于非 OpenClaw Automation 模式且 `lay.activity.width > 0` 时，调用 `activity_segments(...)` 判断 `(col, row)` 是否落在某段 `seg.rect` 内并返回 `seg.tab`。
2. `src/ui/main_content/lx/mod.rs` 导出 `pub(crate) fn status_activity_hit(area: Rect, lx: &Lx, col: u16, row: u16) -> Option<TaskTab>`：复用 `layout(area, lx)` 取出 `lay.bottom_bar` 后转发给 `status::status_activity_hit`。
3. `src/event/mouse/press/lx.rs` 在 `handle_lx_pane_mouse_down_left` 中（紧接 `chat_hit` / 滚动条之后、与 `openclaw_agent_pill_hit_with_ctx` 同级）：

```rust
if let Some(tab) = state.pane_anywhere(pane).and_then(|target| {
    ui::main_content::lx::status_activity_hit(inner, &target.lx, mouse.column, mouse.row)
}) {
    app::update::open_task_page_at(state, pane, tab);
    *dirty = true;
    return;
}
```

### 1.4 边界条件

- 当 `lx.task.is_some()`（任务页已打开）时，底部状态栏为任务页 hints，不绘制 `status.rs` 运行指标，点击由 `handle_lx_task_mouse_down_left` 接管。
- 当 `blocked > 0` 且 `subagents == 0` 时，点击 `1 blocked` 仍切到 `TaskTab::Agents`。
- 窄屏降级时被裁掉的段不会进入 `activity_segments`，命中结果与屏幕绘制严格一致。

---

## 模块 2：`/review` 代码评审命令

### 2.1 行业调研依据（Codex CLI & Claude Code）

- **OpenAI Codex CLI `/review`**：无参弹出 4 项交互预设（Base branch / Uncommitted changes / Commit / Custom instructions），支持 `/review <custom>`；启动独立只读子代理（clean context，无主会话偏见），使用高信噪比 `[P0]`–`[P3]` 评审 Rubric，仅报告可行动缺陷。
- **Anthropic Claude Code `/review` (`/code-review`)**：支持内联目标参数（无参评审当前分支+未提交变更，或分支/commit/路径/自定义指令），在后台独立只读子代理运行，不阻塞也不污染主会话上下文，完成后自动回传报告。

本设计融合两者优势：**Codex 交互预设面板 + Claude Code 内联参数 + lx 现有只读后台子代理管道**。

### 2.2 交互流程

```text
User types `/review`
  ├─> [when no args] open SlashPanel::Review (4 presets)
  │     ├─> [1] Review uncommitted changes -> dispatch ReviewTarget::Uncommitted
  │     ├─> [2] Review against base branch -> prompt/pick base branch -> ReviewTarget::BaseBranch(branch)
  │     ├─> [3] Review a commit -> prompt/input commit ref -> ReviewTarget::Commit(sha)
  │     └─> [4] Custom review instructions -> switch input to `/review ` echo prefix
  └─> [when inline args: `/review <args>`] dispatch ReviewTarget::Custom(args) directly
  │
  ▼
app::update::chat::review::start_review(state, pane, target)
  │  (validates active model/session, emits Effect::LaunchReview { pane, target })
  ▼
event::chat::review::launch_review(...)
  │  (creates DB-backed child session with BaseRole::Explorer, fork_context = false,
  │   ToolSurface::Explorer = [read, search, glob, web_search, inspect_command],
  │   specialized English REVIEW_PROMPT + target instructions)
  ▼
Background Subagent runs (visible in `Agents` tab & bottom status bar `1 subagent`)
  │
  ▼
On completion: existing subagent completion pipeline delivers `<background-result kind="subagent">`
and renders structured `[P0]`-`[P3]` review report in main lx pane.
```

### 2.3 状态与面板数据结构

1. **Slash 注册** (`src/app/state/lx/slash.rs` & `src/app/state/lx/slash/parse.rs`)：
   - 新增 `SlashCommand::Review`，加入 `SlashCommand::ALL`（不在 `AI_WEB_ALL` / `RIGHT_WEB_ALL` 中，仅本地代码会话可用）。
   - `name() => "review"`，`aliases() => &["code-review"]`，`argument_hint() => Some("[instructions]")`。
   - `parse_review_command(input: &str) -> Option<Option<String>>`：解析 `/review`（无参返回 `Some(None)`）或 `/review <args>`（返回 `Some(Some(args))`）。
2. **交互面板状态** (`src/app/state/lx/slash_review.rs` 新模块或 `src/app/state/lx/slash.rs`)：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewTarget {
    /// Staged, unstaged, and untracked changes in current working tree.
    Uncommitted,
    /// Diff against a base branch (e.g. `main`, `master`, or auto-detected default branch).
    BaseBranch(String),
    /// A specific commit SHA or rev (e.g. `HEAD~1`, `abc1234`).
    Commit(String),
    /// User-supplied custom review instructions or target expression.
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPreset {
    Uncommitted,
    BaseBranch,
    Commit,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewPanelStage {
    /// Step 1: pick one of the 4 presets.
    Presets,
    /// Step 2 (for BaseBranch / Commit): inline text input with default suggestion (e.g. detected base branch or recent commit list).
    PickBaseBranch { branches: Vec<String> },
    PickCommit { commits: Vec<(String, String)> }, // (short_sha, subject)
}

#[derive(Debug, Clone)]
pub struct ReviewPanel {
    pub stage: ReviewPanelStage,
    pub selected: usize,
    pub viewport: Option<usize>,
    pub filter: String,
    pub default_base_branch: Option<String>,
}
```

- 在 `SlashPanel` 枚举中新增 `Review(Box<ReviewPanel>)`。
- 面板文案全部使用英文（放 `src/ui/text/chat.rs`）：
  - `Review uncommitted changes` — `Review staged, unstaged, and untracked changes`
  - `Review against a base branch` — `Compare current HEAD against a base branch`
  - `Review a commit` — `Inspect changes introduced by a specific commit`
  - `Custom review instructions` — `Provide a custom focus, path, or PR/commit range`

### 2.4 只读 Git 探测辅助 (`src/git/review.rs`)

为 `BaseBranch` 与 `Commit` 二级选择提供轻量只读 Git 探测（无写操作，使用 `Command::new("git")` 只读参数，超时保护）：
- `detect_default_base_branch(cwd: &Path) -> Option<String>`：优先 `git symbolic-ref --short refs/remotes/origin/HEAD`（剥离 `origin/`），回退检查本地 `main` / `master`。
- `list_local_branches(cwd: &Path, limit: usize) -> Vec<String>`：`git for-each-ref --sort=-committerdate --format=%(refname:short) refs/heads/`。
- `list_recent_commits(cwd: &Path, limit: usize) -> Vec<(String, String)>`：`git log -n <limit> --format=%h%x09%s`。

### 2.5 评审子代理执行与英文 `REVIEW_PROMPT`

1. **Effect 定义** (`src/app/effects.rs`)：
   ```rust
   Effect::LaunchReview {
       pane: PaneId,
       target: ReviewTarget,
   }
   ```
2. **运行时派发** (`src/event/chat/review.rs`)：
   - 校验当前 pane 存在可用模型与工作目录（无活跃会话时先按常规发消息流程创建/绑定根会话，确保子代理可挂靠根会话并在 `Agents` Tab 展示）。
   - 构造独立子代理记录：
     - `role`: `"reviewer"`（基于 `BaseRole::Explorer` -> `ToolSurface::Explorer`，只读工具：`read`、`search`、`glob`、`inspect_command`，禁用所有写工具、shell 写命令与二次委派）。
     - `fork_context`: `false`（干净上下文，消除主会话确认偏见）。
     - `title`: 如 `"Review: uncommitted changes"` / `"Review: vs main"` / `"Review: commit abc1234"` / `"Review: custom"`。
     - `task_text`: 拼接英文 `REVIEW_PROMPT` 与目标指令（明确告诉子代理用 `inspect_command(git, ...)` 获取精确 diff/status/log，并用 `read`/`search` 阅读周围上下文验证假设）。
   - 调用现有 `subagent::launch::launch_child_turn(...)`（`notify_parent = true`），从而**免费复用**全部子代理生命周期：
     - 底部状态栏自动显示 `1 subagent`（结合模块 1 点击可直达 `Agents` 页查看实时工具调用与思考过程）。
     - 支持 `Agents` 页中途取消/查看输出。
     - 评审完成后自动触发 `<background-result kind="subagent">` 回传主对话并渲染汇报卡片。
3. **英文 `REVIEW_PROMPT` 核心结构** (`src/chat/agent/review_prompt.rs`，遵循“模型提示词一律英文”规范)：
   - Role & independence: Senior code reviewer, read-only, verify claims by inspecting actual files & git diff via `inspect_command` (`git status`, `git diff`, `git log`, `git show`) and `read`/`search`.
   - Severity rubric: `[P0]` Critical (data loss/security/crash), `[P1]` High (bug/logic error/regression), `[P2]` Medium (edge case/maintainability/perf), `[P3]` Low (nit/style, include sparingly).
   - Output contract:
     - `## Verdict`: `APPROVE` | `REQUEST CHANGES` | `COMMENT` + 1-2 sentence summary.
     - `## Findings`: grouped by severity, each item with `[Px] Title — path:line`, concrete bug mechanism, and concise fix suggestion. If no actionable issues, explicitly state `No actionable issues found.`
     - Strict anti-noise rule: do not invent issues, do not report style-only nits unless they cause bugs, do not review untouched code outside the target diff unless directly broken by the diff.

---

## 模块 3：`update_plan` 卡片对齐 Todo 样式 & 全局去除 Todo/Plan 删除线

### 3.1 现状对比与目标规范

| 状态 | 当前 `plan.rs` (`src/ui/main_content/lx/history/tool/plan.rs`) | 当前 `todo` (`src/ui/style/todo.rs`) | 目标统一规范（Todo 面板 / Prompt Todo / Plan 卡片） |
|------|---------------------------------------------------------------|--------------------------------------|-----------------------------------------------------|
| Pending / Todo | 标记 `[ ]` (`agent_step_detail`) + 正文 (`md_read_body`) | 标记 `[ ]` (`todo_status_open()`) + 正文 (`style::text()`) | 标记 `[ ]` (`todo_status_open()`) + 正文 (`style::text()`) |
| InProgress | 标记 `[>]` (`chat_step_label_alive`) + 正文 (`chat_tool_verb_running`) | 标记 `[~]` (`todo_status_active()`) + 正文 (`todo_status_active()`) | 标记 `[~]` (`todo_status_active()`) + 正文 (`todo_status_active()`) |
| Completed / Done | 标记 `[x]` (`agent_step_detail`) + 正文 (`agent_step_detail`) | 标记 `[x]` + 正文（`muted() + CROSSED_OUT`）；类型前缀（`DIM + CROSSED_OUT`） | 标记 `[x]` + 正文（`todo_status_done()` = **纯 `muted()`，无删除线**）；类型前缀（**`DIM`，无删除线**） |

> 注意：Markdown 正文语法 `~~strikethrough~~`（`src/ui/style/markdown.rs:83,207`）属于正常文档排版，**保持不变**；仅移除 Todo 与 Plan 条目的删除线。

### 3.2 关键修改点

1. **从唯一样式源移除 Todo 删除线** (`src/ui/style/todo.rs`)：
   - 第 22 行 `todo_status_done()`：从 `muted().add_modifier(Modifier::CROSSED_OUT)` 改为 `muted()`。
   - 第 105 行 `todo_type_prefix_style`（已完成分支）：从 `base.add_modifier(Modifier::DIM | Modifier::CROSSED_OUT)` 改为 `base.add_modifier(Modifier::DIM)`。
   - 影响范围自动覆盖：
     - 右侧 Todo 面板条目 (`src/ui/right_panel/todo/item.rs`)
     - 右侧 Prompt 面板 Todo 栏 (`src/ui/right_panel/prompt/todo_bar/`)
     - Prompt 斜杠 `/todo` 面板条目 (`src/ui/right_panel/prompt/panels/slash.rs`)
     - `update_plan` 工具卡片 (`src/ui/main_content/lx/history/tool/plan.rs`)
2. **统一 `plan_marker` 字符来源** (`src/ui/text/agent.rs:586`)：
   直接复用 `crate::ui::text::todo::{TODO_MARKER_OPEN, TODO_MARKER_ACTIVE, TODO_MARKER_DONE}`（`"[ ]"` / `"[~]"` / `"[x]"`），保证单一来源。
3. **Prompt 面板与 Todo 面板三态配色完全统一（进行中黄色 / 已完成灰色 / 未完成默认）**：
   - `src/ui/style/todo.rs`：`todo_status_open()` = `text()`、`todo_status_active()` = `Style::default().fg(Color::Yellow)`、`todo_status_done()` = `muted()`；`todo_group_connector(status)` 同样复用三态样式。
   - `src/ui/right_panel/prompt/todo_bar.rs` & `src/ui/right_panel/prompt/panels/slash.rs`：`status_style` 与 `text_style` 均按三态着色（未完成默认、进行中黄色、已完成灰色），与右侧 Todo 面板及 `update_plan` 卡片保持一致。
4. **改造 `update_plan` 卡片渲染** (`src/ui/main_content/lx/history/tool/plan.rs:195-231`)：

```rust
for (step, status) in &view.steps {
    let marker = text::agent::plan_marker(*status);
    let (marker_style, step_style) = match status {
        PlanStepView::Pending => (style::todo_status_open(), style::text()),
        PlanStepView::InProgress => (style::todo_status_active(), style::todo_status_active()),
        PlanStepView::Completed => (style::todo_status_done(), style::todo_status_done()),
    };
    let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
    if !can_hang {
        lines.push(vec![
            Segment::new(format!("{marker} "), marker_style),
            Segment::new(cleaned, step_style),
        ]);
        continue;
    }
    let wrapped = wrap_step_text(&cleaned, text_width);
    for (idx, chunk) in wrapped.into_iter().enumerate() {
        if idx == 0 {
            lines.push(vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(chunk, step_style),
            ]);
        } else {
            lines.push(vec![
                Segment::new(hang_pad.clone(), style::muted()),
                Segment::new(chunk, step_style),
            ]);
        }
    }
}
```

- 同步更新既有测试中断言 `CROSSED_OUT` 或 `[>]` 的用例：
  - `src/ui/right_panel/todo/tests.rs` (`done_row_is_muted_and_crossed_out` -> 改为断言 `muted` 且无 `CROSSED_OUT`)
  - `src/ui/right_panel/todo/tests/type_prefix.rs`
  - `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`
  - `src/ui/right_panel/prompt/todo_bar/tests/type_prefix.rs`
  - `src/ui/right_panel/prompt/panels/tests.rs`
  - `src/ui/main_content/lx/history/tool/tests/`

---

## 模块 4：修复重启应用后 `/model` 最近使用模型消失（Bug 修复）

### 4.1 根因分析（已代码实证 3 处）

1. **根因 A — 无 `connect.json` 时 env 预设触发 `save_ai` 静默校验失败** (`src/config/ai/mod.rs:752-768` & `:666-671`)：
   ```rust
   // 当前有漏洞的代码：
   if presets::find_preset(&selection.provider).is_some()
       && let Some(settings) = connect
   {
       return connect::validate_connected_preset_selection(settings, role, selection);
   }
   ```
   当用户仅通过环境变量（如 `OPENAI_API_KEY`、`GEMINI_API_KEY`、`ANTHROPIC_API_KEY`）使用预设供应商而尚未生成 `connect.json` 时，`load_connect_for_ai(path)` 返回 `None`。上述条件不成立，退回到 `validate_selection` 并报错 `default model provider '...' is not defined`。`src/db/service.rs:689` 捕获 `Err` 仅打 `tracing::warn`，**导致 `defaultModel` 与 `recentModels` 从未写入 `ai.json`**，重开应用后自然消失。
2. **根因 B — 启动后台 `catalog_refresh` 用过期快照覆盖 `ai.json`** (`src/config/ai/catalog_refresh.rs:558-629`)：
   启动时 `event/mod.rs:124` 立刻触发 `Effect::RefreshModelsCatalog`。`catalog_refresh.rs:558` 在执行耗时异步 HTTP 探测**之前**加载了 `ai.json` 到 `mut custom`，探测结束后在第 628 行直接 `super::save_ai(ai_path, &custom)`，**未重新加载磁盘最新 `ai.json`**（而第 632 行对 `connect.json` 明确写了“网络探测期间可能已被其它入口改写：重新加载后再合并写入”）。如果用户在启动刷新期间切换过 `/model` 或发送过消息，刚写入的 `recentModels` 与 `defaultModel` 会被旧快照直接抹掉。
3. **根因 C — `db/service.rs:676` 写入前使用严格 `load_ai` 而非容错加载**：
   `src/db/service.rs:676` 在处理 `Effect::SaveModelChoice` 时调用严格 `load_ai(&path)`；若 `ai.json` 中存在曾绑定但已断开/移除的旧槽位（如 `titleSummary` / `recapSummary` 或下线模型），启动路径 `load_custom_for_runtime` (`src/config/ai/connect.rs:562-575`) 会容错清洗，但 `load_ai` 可能直接失败，导致后续所有 `SaveModelChoice` 全部放弃写盘。

### 4.2 修复方案

1. **修复 `validate_selection_with_connect` 与 `sanitize_selection_slot_with_connect`** (`src/config/ai/mod.rs`)：
   当 `presets::find_preset(&selection.provider).is_some()` 时，即便 `connect` 为 `None`，也以 `&connect::ConnectSettings::default()` 调用 `connect::validate_connected_preset_selection`（其内部 `materialize_preset_provider` 会检查环境变量凭证），从而允许合法的 env 预设持久化到 `ai.json`。
2. **修复 `catalog_refresh.rs` 写回竞态** (`src/config/ai/catalog_refresh.rs:627-629`)：
   在异步探测结束、确认 `custom_changed` 后，**重新加载磁盘最新 `ai.json`**，仅把本次探测更新的 `provider.models` 合并进去（完整保留最新的 `default_model`、`recent_models`、`favorite_models` 及其他用户字段），再执行 `save_ai`。
3. **加固 `Effect::SaveModelChoice` 读-改-写路径** (`src/db/service.rs:665-697`)：
   复用与启动一致的容错加载（`load_ai_tolerant` / `load_custom_for_runtime` 语义），在合并 `default_model`、`recent_models`、`favorite_models` 前先清洗无效悬空槽位，确保不会因无关旧字段导致整次模型偏好保存失败。
4. **同步检查 `settings/service/models/`**：
   确认设置页 PUT 更新 `ai.json` 时同时保留 `recent_models` 与新增的 `favorite_models`（扩展 `src/settings/service/models/tests.rs` 回归测试）。

---

## 模块 5：`/model` 模型收藏（对齐 `/resume`）

### 5.1 交互与视觉规格（完全镜像 `/resume`）

- **快捷键**：`Ctrl+F`（复用 `Action::ToggleFavorite`，与 `/resume` 一致），原地切换当前高亮模型（`ModelPickerStage::Models` 阶段）的收藏状态，**不关闭 `/model` 面板**。
- **鼠标交互**：点击每行模型左侧 2 列宽的星标槽位（`★` / 空白占位）原地切换收藏状态不关面板；点击行其余区域选择该模型（镜像 `slash_history.rs::HistoryHit::{ToggleFavorite, SelectSession}`）。
- **分组与去重（空过滤时）**：
  - 存在收藏或最近使用时，按 `Favorites` -> `Recent` -> `All models` 顺序分组渲染，分组头复用 `style::panel_section_header()`。
  - **严格去重**：
    1. `Favorites`：展示所有在当前 `candidates` 中可用且已收藏的模型（按收藏顺序或最近收藏优先，与 `favorite_models` 存储顺序一致）。
    2. `Recent`：展示 `recent_models` 中可用且**未在 `Favorites` 中出现**的模型（上限沿用 `MODEL_PICKER_RECENT_LIMIT`）。
    3. `All models`：展示剩余未在 `Favorites` 与 `Recent` 中出现的全部候选模型。
  - **有搜索过滤词时**：不显示分组头，按模糊匹配分排序，但每行依然保留 2 列宽 `★` 星标槽位（可随时 `Ctrl+F` 或点击 `★` 收藏/取消收藏）。
- **底部提示**：在 `/model` 面板 footer 提示中补充 `ctrl+f favorite`（英文，与 `/resume` 对齐）。

### 5.2 持久化数据结构（`ai.json`）

在 `src/config/ai/mod.rs` 的 `AiSettings` 中新增字段（紧邻 `recent_models`）：

```rust
/// 用户在 `/model` 中收藏的模型列表（按收藏顺序存储，靠前优先展示）。
#[serde(
    default,
    rename = "favoriteModels",
    skip_serializing_if = "Vec::is_empty"
)]
pub favorite_models: Vec<ModelSelection>,
```

- 复用 `ModelSelection`（含 `provider`、`model`、`variant`），与 `recent_models` 同一模型键匹配规则。
- 在 `Effect::SaveModelChoice` (`src/app/effects.rs:509`) 中扩展 `favorites: Option<Vec<ModelSelection>>` 字段（或复用同一保存入口），避免与 `recent_models` / `default_model` 写盘产生竞态。
- `ModelsSnapshot` (`src/app/state/lx/chat/models.rs`) 新增 `toggle_favorite(&mut self, selection: &ModelSelection) -> bool`（若已存在则按 `provider + model + variant` 移除返回 `false`；否则插入头部返回 `true`）。

### 5.3 状态层与 UI 层改造

1. **状态层 `ModelPicker`** (`src/app/state/lx/slash.rs` & `src/app/update/chat/slash_model.rs`)：
   - 新增字段：`pub favorites: Vec<usize>`（解析到 `candidates` 下标的收藏列表）与 `pub favorite_flags: Vec<bool>`（与 `candidates` 等长，O(1) 查询星标状态）。
   - `ModelPicker::for_local` 接收 `recent_models` 与 `favorite_models`，先解析 `favorites`，再解析 `recent`（排除已在 `favorites` 中的下标），最后构建去重排序后的 `filtered`（`favorites` -> `recent` -> `rest`）。
   - 新增 `toggle_favorite_in_model_picker(state, pane)`：
     - 仅在 `ModelPickerStage::Models` 阶段生效；
     - 调用 `state.models.toggle_favorite(&selection)` 更新内存快照并推入 `Effect::SaveModelChoice { default_model: None, recent: None, favorites: Some(...) }`；
     - 原地重算 `picker.favorites` / `picker.recent` / `picker.filtered`，并尽量保持光标锚定在刚刚切换的同一模型上（不关闭面板）。
   - 键盘分派：在 `Action::ToggleFavorite` (`Ctrl+F`) 的处理链中，除 `SlashPanel::History` 外新增 `SlashPanel::Model` 分支。
2. **UI 层 `slash_model.rs` & `command_panel`** (`src/ui/main_content/lx/slash_model.rs`、`src/ui/widgets/command_panel/`)：
   - 为模型行复用或扩展带星标槽位的 `CommandItem`（类似 `CommandItem::SessionRow`，保留 `show_favorite_slot: bool`、`is_favorite: bool`、`label`、`preview`、`tag`，星标使用 `text::chat::SESSION_FAVORITE_STAR` 与 `style::session_favorite()`）。
   - `build_model_panel_model` 支持最多 3 个分组头：`LX_MODEL_SECTION_FAVORITES` (`"Favorites"`)、`LX_MODEL_SECTION_RECENT` (`"Recent"`)、`LX_MODEL_SECTION_ALL` (`"All models"`)。
   - 新增 `ModelHit::{ToggleFavorite(usize), SelectModel(usize)}` 并在 `src/event/mouse/press/lx.rs` 的 `SlashPanel::Model` 点击处理中接入，星标列宽与坐标计算完全对齐 `slash_history.rs`。

---

## 模块 6：Plan 模式输出 `.md` 后支持多轮继续追问与修改 `.md`

### 6.1 行业调研（最新 Claude Code `ExitPlanMode` 处理方式）

结合对 Claude Code 官方文档及最新 `ExitPlanMode` 交互的调研：
- 当模型在 Plan 模式下完成方案 `.md` 并触发审批弹窗（`ExitPlanMode`）时，Claude Code 提供明确的多路径选择：
  1. **批准实施路径**：`Yes, and use auto mode` / `Yes, manually approve edits`（以及可选的 `showClearContextOnPlanAccept` 清空上下文执行）。
  2. **留在 Plan 模式继续迭代路径**：`No, keep planning` / `Type here to tell Claude what to change` —— 用户输入追问或修改要求后保持在 Plan 模式，模型只读回答或直接修改计划 `.md`，完成后**再次触发 `ExitPlanMode`**，天然形成“输出 `.md` -> 追问/修订 -> 再审批 -> 再追问/修订 -> 最终批准”的**无限多轮闭环**。
  3. **快捷编辑**：支持 `Ctrl+G` 在默认编辑器中直接编辑计划文件（或通过 PreToolUse hook 计算 diff 反馈给模型继续修订）。

### 6.2 lx 现状痛点分析

当前 lx 的 `BuildReviewPanel` (`src/app/state/lx/work_mode.rs:12-210`) 与 `resolve_build_review` (`src/event/chat/work_mode.rs:99-134`) 存在 3 处明显短板：
1. **缺少「继续追问（不作废提案）」与「要求修改 `.md`（修订后重审）」的清晰区分**：
   - 无草稿态只有 `Request changes`（点击后直接 `reject_build_review` 清空 `pending_build_review`，不引导输入也不区分追问还是改文档）与 `Stay in plan`。
   - 带草稿态只有 `Send as plan feedback`（同样直接 `reject_build_review` 作废 `pending_build_review`，把原始草稿发给模型，既没有告诉模型“只需回答追问”还是“必须修改绑定 `.md` 并重新提交审批”）。
2. **不支持丝滑的“多次选择”闭环**：
   - 用户追问一个问题（例如“为什么这里用方案 A 不用方案 B？”）后，`pending_build_review` 已被清空；模型回答完后不会自动回到 `Build Approval` 面板，用户无法顺畅地继续第二次追问、第三次要求改 `.md`、最后点批准。
3. **无草稿态点击追问/改文档无法直接衔接输入**：
   - 用户想追问或改 `.md` 时，若面板打开着，必须先 `Esc`/`Stay in plan` 关面板 -> 输入 -> 按回车被二次拦截 -> 再选 `Send as plan feedback`，交互割裂。

### 6.3 目标交互设计（支持无限次多轮选择）

在 `Build Approval` 面板中，无论**无草稿态**还是**带草稿拦截态**，统一提供清晰的 5 项动作（所有 UI 文案为英文，放在 `src/ui/text/work_mode.rs`）：

| 选项 | `BuildReviewOptionKind` | 无草稿态行为 | 带草稿态行为 | `pending_build_review` 与多轮行为 |
|------|-------------------------|--------------|--------------|-----------------------------------|
| 1. `Approve and build` (`... with message`) | `ApproveAndBuild` / `ApproveAndBuildWithDraft` | 批准并切 Build 实施 | 批准、切 Build 并附带草稿实施 | 消费提案并切入 Build 模式 |
| 2. `Compact context (N% used) and build` (`... with message`) | `CompactAndBuild` / `CompactAndBuildWithDraft` | 先 `/compact` 再切 Build | 先 `/compact` 再切 Build 并附带草稿 | 消费提案并切入 Build 模式（上下文 `>= 40%` 时自动置顶第 1 项） |
| 3. **`Ask follow-up in plan`** (`Ask follow-up with message`) | **`AskFollowUpInPlan`** | 关闭面板、保持 `pending_build_review` 与 `plan_bound_docs`、聚焦输入框并提示输入追问（记录草稿发送意图为追问或下次回车默认高亮此项） | 保持 Plan 模式、**保留 `pending_build_review` 与 `plan_bound_docs`**、发出追问（注入只读问答系统提示，不修改源码），**本轮回答结束后自动重新弹出 `Build Approval` 面板** | **可无限次重复选择**：追问 1 -> 自动重弹面板 -> 追问 2 -> 选修订 `.md` -> 自动重弹面板 -> 最终批准 |
| 4. **`Revise plan docs`** (`Revise plan docs with message`) | **`RevisePlanDocs`**（升级原 `RequestChanges` / `SendAsPlanFeedback`） | 关闭面板、保持 Plan 模式与 `plan_bound_docs`、聚焦输入框等待输入修订指令 | 保持 Plan 模式与 `plan_bound_docs`、调用 `reject_build_review` 作废旧 `content_version`，将草稿包装为明确修订指令发给模型（要求更新绑定的 `.md` 文件后**必须再次调用 `request_build`**） | 模型更新 `.md` 并再次调用 `request_build` 后，以新 `v:<new_ver>` 自动弹出新 `Build Approval` 面板，**可无限次重复选择** |
| 5. `Stay in plan` | `StayInPlan` | 关闭面板，保留 `pending_build_review` | 关闭面板，保留草稿与 `pending_build_review` | 随时可通过 `/build` 或回车草稿重新唤起面板 |

### 6.4 状态流转图

```text
Agent finishes design.md & task.md -> calls request_build
  │
  ▼
Host opens Build Approval panel (v:old_ver)
  ├─> [Approve / Compact & build] -> switch to Build mode -> implement
  ├─> [Ask follow-up in plan]
  │     ├─> [with draft] keep pending_build_review + keep Plan mode
  │     │     -> send follow-up Q&A turn (do NOT edit code)
  │     │     -> on turn finish: auto re-open Build Approval (same v:old_ver)
  │     └─> [no draft] close panel, keep pending_build_review, focus input
  │           (default active option next time draft is submitted = AskFollowUpInPlan)
  ├─> [Revise plan docs]
  │     ├─> [with draft] reject old review (keep plan_bound_docs bound!)
  │     │     -> send revision prompt telling agent to edit bound .md & call request_build
  │     │     -> agent updates .md & calls request_build -> opens Build Approval (v:new_ver)
  │     └─> [no draft] close panel, keep plan_bound_docs bound, focus input
  │           (default active option next time draft is submitted = RevisePlanDocs)
  └─> [Stay in plan] -> close panel, keep draft & pending_build_review
```

### 6.5 关键代码设计

1. **扩展状态枚举** (`src/app/state/lx/work_mode.rs` & `src/chat/work_mode.rs`)：
   ```rust
   pub enum BuildReviewOptionKind {
       ApproveAndBuild,
       ApproveAndBuildWithDraft,
       CompactAndBuild,
       CompactAndBuildWithDraft,
       /// 在 Plan 模式下继续追问（保留 pending_build_review，回复结束后自动重弹审批面板，支持多次选择）。
       AskFollowUpInPlan,
       /// 在 Plan 模式下要求修订绑定 .md 文档（保留 plan_bound_docs，更新后模型再次 request_build）。
       RevisePlanDocs,
       StayInPlan,
       ReturnToBuildEmpty,
   }

   /// 记录用户上次无草稿态点击的意图，供下次输入草稿回车弹面板时自动高亮对应项。
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum PlanReviewDraftIntent {
       AskFollowUp,
       ReviseDocs,
   }
   ```
   - 在 `Lx` (`src/app/state/lx.rs`) 增加两个轻量状态字段：
     - `pub plan_review_draft_intent: Option<PlanReviewDraftIntent>`：无草稿态选 `AskFollowUpInPlan` / `RevisePlanDocs` 时记录，下次带草稿打开 `BuildReviewPanel` 时自动把光标 `window.active` 定位到对应选项，减少反复按方向键。
     - `pub reopen_build_review_after_turn: bool`：在 `AskFollowUpInPlan` 发出追问轮次时置 `true`；该轮 assistant 正常结束且仍处于 `WorkMode::Plan` 且 `pending_build_review.is_some()` 时，自动重新打开 `SlashPanel::BuildReview(...)` 并复位为 `false`。

2. **扩展裁决类型** (`src/chat/work_mode.rs`)：
   ```rust
   pub enum BuildReviewDecision {
       ApproveAndBuild,
       ApproveAndBuildWithMessage { message: String },
       CompactAndBuild,
       CompactAndBuildWithMessage { message: String },
       /// 追问模式：不作废 pending_build_review，不清空 plan_bound_docs，在 Plan 模式发出追问轮次。
       AskFollowUp { question: String },
       /// 修订模式：作废旧 review（保留 plan_bound_docs），发给模型修订 .md 并重新 request_build。
       RevisePlanDocs { feedback: String },
       StayInPlan,
       ReturnToBuildEmpty,
   }
   ```

3. **运行时处理与防误触发** (`src/event/chat/work_mode.rs` & `src/event/chat/mod.rs`)：
   - `BuildReviewDecision::AskFollowUp { question }`：
     - **不调用** `db.reject_build_review`（保留当前 `pending_build_review` 与 `plan_bound_docs`）。
     - 设置 `target.lx.reopen_build_review_after_turn = true`。
     - 向当前 Plan 会话发送追问轮次（通过运行时上下文标注 `<plan_follow_up>` 英文提示：answer the user's question in Plan mode based on the current plan docs; do not modify source code; only edit bound docs and re-call `request_build` if the user explicitly asks to change the plan）。
     - 在本轮流式完成回调中，若 `target.lx.reopen_build_review_after_turn` 为 `true` 且 `work_mode == WorkMode::Plan` 且 `pending_build_review.is_some()`，自动清标志并重新调用 `open_build_review_panel(state, pane)`，实现**多轮无缝继续选择**。
   - `BuildReviewDecision::RevisePlanDocs { feedback }`：
     - 调用 `db.reject_build_review` 作废旧提案，但**明确保留 `plan_bound_docs`**（不清空绑定文档，保证模型下一轮仍有权编辑 `design.md`/`task.md`）。
     - 发送修订轮次（附加轻量英文引导：revise the bound plan documents according to user feedback and call `request_build` again once updated; do not implement source code）。
     - 模型修改 `.md` 并再次调用 `request_build` 后，主机收到新 `BuildReviewRequest`（新 `content_version`）自动弹出 `Build Approval` 面板。
   - `try_send` 拦截配合：当 `AskFollowUp` 发送追问或 `RevisePlanDocs` 发送修订时，走受控发送入口绕过 `pending_build_review` 拦截，避免死循环重弹。

---

## 后续演进补充（模块 2 / 6 / 7 / 8 / 9 最终实现口径）

1. **模块 2 升级为内置 `reviewer` 角色 + `◆ Code review` 卡片**：
   - `BaseRole::Reviewer` / `AgentRole::Reviewer` 作为第 4 个内置角色（`ToolSurface::Reviewer` 只读工具面 + 允许派发最多 4 个并行 `explorer` 子代理，最大深度 2），在设置页 Subagents、CLI `exec` 与 `spawn_agent` 中统一可见与可配置。
   - `/review` 发起时立即持久化独立 `<reviews>` 注入记录，渲染为常显 `◆ Code review` 卡片（`└─ <nick> [reviewer] — <title> (<model>)`），点击通过 `CardKind::AgentLink` 直达 `TaskTab::Agents` 对应子代理；发起时不唤醒主代理，评审完成后经子代理汇报管道唤醒主代理。
2. **模块 6 收敛为对齐 Claude Code 的无干扰 3 项审批**：
   - `BuildReviewPanel` 仅保留 3 项：`Approve and build`、`Compact context (N% used) and build`、`Stay in plan`（移除 `AskFollowUpInPlan`、`RevisePlanDocs`、`PlanReviewDraftIntent` 与草稿拦截弹窗）。
   - 关闭审批面板后在 Plan 模式发送普通消息时，不再二次弹窗拦截，也不向用户消息注入任何 XML；在通过发送校验后自动作废旧 `pending_build_review`（保留 `plan_bound_docs`），并通过 `<turn_context><runtime_context><plan_review_superseded>` 告知模型（含 Daemon 模式跨进程透传）。
   - 系统提示词与工具 schema 明确区分 Plan 模式（`enter_plan`/`request_build`）与 `update_plan` 进度清单工具，`PROMPT_VERSION` 递增。
3. **模块 7 写操作独立大折叠组**：
   - `SummaryGroupKind::{Activity, Write}`：连续 `>= 2` 个写工具（`edit`/`write`/`apply_patch`）独立折叠，吸收短过渡独白，折叠态前缀 `± ` + 彩色 `+N -M`（`counts_known == false` 时附加 `(?)`），展开态 `« `，缓存指纹纳入写工具 diff 计数，支持自由切换展开/折叠。
4. **模块 8 `TaskTab::Agents` 列对齐与嵌套紧凑树**：
   - 顶层行拆分为 `name` 列与 `[role]` 列，仅按顶层行测宽，不同长度昵称后的 `[role]` 严格垂直对齐；窄宽自动回退整段省略号。
   - 嵌套子代理（`depth >= 2`）缩进渲染为 `  ├─ ■ <identity>` / `  └─ ■ <identity>`，省略状态/时长/描述保持紧凑，仍支持选中查看与追问输入。
5. **模块 9 `ask` 面板去虚线**：
   - 移除 `OtherDivider`（`┄┄┄`），改用 `RowKind::OptionGap` 留白分隔。

---

## 测试与验证策略

所有新增单元测试均放在外部 `tests.rs` 或 `tests/` 目录，禁止内联 `#[cfg(test)] mod tests { ... }`：

1. **模块 1**：`src/ui/main_content/lx/tests/` 覆盖多指标分段矩形、窄屏裁切后命中一致性、`blocked -> Agents` 映射及鼠标点击打开对应 `TaskTab`。
2. **模块 2**：
   - `src/app/state/lx/slash/tests/`：`/review` 注册、别名、无参/有参解析、`ReviewPanel` 阶段流转。
   - `src/git/tests.rs`：只读默认分支探测与最近提交解析测试。
   - `src/chat/agent/tests/`：`REVIEW_PROMPT` 组装与只读工具面校验。
3. **模块 3**：更新并补充 `src/ui/right_panel/todo/tests.rs`、`src/ui/right_panel/todo/tests/type_prefix.rs`、`src/ui/right_panel/prompt/todo_bar/tests/`、`src/ui/right_panel/prompt/panels/tests.rs` 及 `src/ui/main_content/lx/history/tool/tests/`，断言三处已完成项均为 `muted`/`DIM` 且**不含 `Modifier::CROSSED_OUT`**，`update_plan` 标记统一为 `[ ]` / `[~]` / `[x]`。
4. **模块 4**：
   - `src/config/ai/tests/`：无 `connect.json` 时 env 预设 `save_ai` 保留 `recentModels` 回归测试；`catalog_refresh` 写回不覆盖并发写入的 `recentModels`/`defaultModel` 回归测试；`SaveModelChoice` 容错加载回归测试。
5. **模块 5**：
   - `src/config/ai/tests/`：`favoriteModels` JSON 序列化/反序列化与设置页 PUT 保留测试。
   - `src/app/update/chat/tests/`：`Ctrl+F` 原地收藏/取消收藏不关面板、分组去重顺序（`Favorites` -> `Recent` -> `All models`）、筛选态星标显示与点击星标列命中测试。
6. **模块 6**：
   - `src/app/update/chat/tests/work_mode.rs`：验证无草稿/带草稿 `BuildReviewPanel` 均包含 `AskFollowUpInPlan` 与 `RevisePlanDocs`；`AskFollowUp` 保留 `pending_build_review` 且 `reopen_build_review_after_turn` 在回复结束后自动重弹面板（支持连续多次追问）；`RevisePlanDocs` 保留 `plan_bound_docs` 并允许模型修订 `.md` 后再次 `request_build` 形成多轮闭环；`plan_review_draft_intent` 正确高亮默认选项。
7. **精确与全量验证**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 先跑受影响模块 `cargo test <module>`，最后跑完整 `cargo test`。
