# Prompt Todo 布局重构、`lx` 会话级内存全放行审批与全 App 边框文字间距统一 — 执行任务

> 状态：**已合并至 `dev`（merge commit `23881a87`），阶段 1–4、实机精调（S1–S5）、审查修复（R1–R3）、合并后验证与工作区清理全部完成**
> 设计依据：[design.md](design.md) · 审查记录：[review.md](review.md)

---

## 阶段 1：边框与分割线内嵌文字统一原语落地（`9118e56a` → `15adbfb8` / `af2e93df`）

> 先落地共享 `border_text` 原语并接入全仓站点，后续经 S4 精调统一收口为紧凑格式（`EDGE_DASHES = 0, TEXT_PAD = 0`）。

- [x] **1.1 新增共享绘制辅助模块**
  - 新建 `src/ui/widgets/border_text.rs`，实现 `EDGE_DASHES = 0`、`TEXT_PAD = 0`、`left_padded_start`、`max_left_content_width`、`paint_left_spans`、`paint_right_spans`（含宽字符 `CellDiffOption::Skip` 处理与内联 `#[cfg(test)]` 单元测试）。
  - 在 `src/ui/widgets/mod.rs` 导出 `pub mod border_text;`。
- [x] **1.2 侧栏顶边框与 `Agents` 分割线**
  - `src/ui/left_panel/mod.rs`：`Workspaces` 顶边框标题与 `Agents` 分割线统一走 `border_text::paint_left_spans`，并在 S3/R2 完成外框 `├`/`┤` 衔接、窄宽避让 `[≡]`/`[+]`/`[▼]` 与矮高渲染对齐。
- [x] **1.3 主区窗格顶边框标题与 `agent:` 右标签**
  - `src/ui/main_content/panes.rs`：窗格标题与 `agent:` 右标统一走 `border_text`，呈现 `┌pane 1───agent:claude┐`。
- [x] **1.4 右栏顶边框 Tab 与底边框身份标签**
  - `src/ui/right_panel/mod.rs`：顶边框 Tab 在 S2 改为紧贴左角 + `│` 分隔（`┌ Prompt │ Todo ───┐`）；底边框身份标签统一走 `border_text::paint_left_spans`（`└lx-tui · b:dev───[pin]─[▶]┘`）。
- [x] **1.5 Prompt 标题/`recent`、Todo 日期与 Agents 标题弹窗 `recent` 分割线**
  - `src/ui/right_panel/prompt/header.rs`、`recent.rs`、`src/ui/right_panel/todo/schedule.rs`、`src/ui/overlay/agent_title.rs` 全部收口为紧凑格式。
- [x] **1.6 `lx` 输入框上下规则行**
  - `src/ui/main_content/lx/input.rs`、`src/ui/main_content/lx/task/{btw,agents}.rs` 在 S4/S5 收口为无外侧空格、外端保留 1 格 `─`（`─BTW───`、`─Subagent───`、`───Workspace Write─`、`───2 queued─`）。
- [x] **1.7 阶段 1 测试更新与精确验证**
  - 同步 `border_text`、`left_panel`、`panes`、`right_panel`、`agent_title`、`lx/input`、`lx/task`、`ui::tests` 断言并全部通过。

---

## 阶段 2：Prompt 底部 Todo 栏重构 & `/addTodo` 选择面板重构与高度上限（`9aa2a9fb`）

- [x] **2.1 底部固定 Todo 栏几何与渲染**
  - `src/app/prompt/geometry.rs`：精简 `BoundTodoRow::Item`；更新 `PROMPT_TODO_TEXT_OFFSET = 1` / `PROMPT_TODO_GROUP_BRANCH_WIDTH = 3` / `PROMPT_TODO_GROUP_TEXT_OFFSET = 4`；在 S1 移除内底空行（`desired = bound_todo_rows + 1`、`content_height = todo_height - 1`）。
  - `src/ui/right_panel/prompt/todo_bar.rs`：在分割线绘制 `├todo · [ ] · P1───[▼]┤`（展开/折叠态均展示，`Missing` 仅 `todo`，窄宽按 `todo · [ ] · P(n)` → `todo · [ ]` → `todo` 降级，绝不覆盖 `[▼]/[▲]`）；正文全宽排布。
- [x] **2.2 `command_panel` 支持纵向 Todo 卡片与半高紧凑降级保护**
  - `src/ui/widgets/command_panel.rs` 与 `items.rs`：重构 `CommandItem::TreeRow` 为元信息行 + 最多两行正文；修复 `layout` 的 `roomy` 判定（取 `available_rows.min(cap)` 与 `roomy_frame + max_item_rows`），防止半高限制下 3 行卡片消失。
- [x] **2.3 `/addTodo` 选择面板数据构造与最大高度对齐 `@Command`**
  - `src/ui/right_panel/prompt/panels.rs`：`SlashPanelKind::TodoChooser` 统一传 `max_height = Some(area.height / 2)`；单条正文经纯只读 `geometry::wrap_clamped_indented` 最多 2 行折行（R2 修复满两行误截断）；聚合组最多 2 成员 + 弱化 ` (+N)`。
- [x] **2.4 阶段 2 测试更新与新增回归测试**
  - 覆盖底部 Todo 栏展开/折叠/`Missing`/窄宽降级/无底空行、`/addTodo` 纵向卡片、满两行不误截断与半高退化保护。

---

## 阶段 3：`lx` 申请权限面板内存态「放行当前所有申请」（`2bbe0205`）

- [x] **3.1 文案与状态模型**
  - `src/ui/text/sandbox.rs`：新增 `LX_APPROVAL_OPT_ALLOW_ALL`、`LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW`、`LX_APPROVAL_ALLOW_ALL_TOAST`、`LX_APPROVAL_ALLOW_ALL_DISABLED_TOAST`、`LX_APPROVAL_ALLOW_ALL_BADGE` 并更新三套底栏快捷键提示。
  - `src/app/state/lx.rs` 与 `approval.rs`：`Lx` 新增纯内存 `sandbox_allow_all: bool`；新增 `ApprovalAction::{Decision, AllowAllForSession}`，三种 kind 在 `Deny`/`Keep blocked` 前插入选项。
- [x] **3.2 更新逻辑与会话复位/同步联动**
  - `src/app/update/chat/approval.rs`：`Shift+A` / `Enter` / 点击触发 `commit_allow_all`，清空排队申请并统一回执 `Once`、跨同会话窗格置 `sandbox_allow_all = true`、弹出 lx 窗格内 Toast。
  - `src/app/update/chat/permission_switch.rs` 与 `session.rs`：支持切档与同模式重选关闭 `Auto-approve`（R1）、Web 设置热更新联动清零（R1）、多窗格 `/resume` 继承（R1）。
- [x] **3.3 事件层内存态静默放行拦截**
  - `src/event/chat/approval.rs`：活性与归属校验后若 `pane.lx.sandbox_allow_all == true`，直接回执 `Once` 并记审计日志，不落 DB/rules，不绕过 `Forbidden` / `EscalationPolicy::Never`。
- [x] **3.4 审批面板矮窗格预算与输入框状态提示**
  - `src/ui/main_content/lx/approval.rs`：动态选项预算保护 4 选项可见；
  - `src/ui/main_content/lx/input.rs`：顶边框绘制 `───Workspace Write · Auto-approve─`，窄宽自动降级回 `───Workspace Write─`。
- [x] **3.5 阶段 3 测试更新与新增回归测试**
  - 覆盖 3 种 kind、`Shift+A` 排空队列、主/子 Agent 自动放行、过期子 Agent 拦截、不写 DB/rules、多窗格继承、同模式关闭、Web 设置联动与输入框降级。

---

## 补充修订（实机验收精调 S1–S5）

- [x] **S1 移除 Prompt 底部 Todo 栏内底间隔行**（`82721fb7`）
- [x] **S2 右侧栏顶边框 Tab 改用 `│` 分隔并紧贴左角**（`8e7aaa34`）
- [x] **S3 左侧栏 `Agents` 分割线外框衔接符对齐右侧 `recent`/`todo`**（`0d453390`）
- [x] **S4 全 App 带拐角边框与分割线统一为紧凑格式（`EDGE_DASHES = 0, TEXT_PAD = 0`）**（`15adbfb8`、`af2e93df`）
- [x] **S5 `lx` 输入框无拐角规则行外端保留 1 格 `─`（`─BTW───` / `─Subagent───` / `───Workspace Write─` / `───N queued─`）**（`7ce8adcc`）

---

## 代码审查与按优先级修复（详见 [review.md](review.md)）

- [x] **R1 修复审批与会话生命周期缺陷（P1-1、P2-1、P2-2、P3-3）**（`7e23b79`）
  - 多窗格 `/resume` 同一已授权会话继承 `sandbox_allow_all`；
  - `/permission` 重选当前相同模式可关闭 `Auto-approve`（同步同会话窗格、不写切换历史、不清空规则、弹出 `Auto-approve disabled for this session`）；
  - Web 设置热更新（`apply_sandbox_changed`）在默认模式变更或 `escalation == Never` 时同步清零受影响窗格的 `sandbox_allow_all`；
  - 新增完整回归单测。
- [x] **R2 修复布局边界、折行截断与注释漂移（P1-2、P2-3、P2-4、P3-1、P3-2、P3-4）**（`3aa6f05`）
  - `left_panel/mod.rs`：顶边框 `Workspaces` 标题避让 `[≡]`/`[+]` 且在 `sidebar_sections` 早退前绘制按钮，消除窄宽覆写与 `height == 3` 幽灵按钮；`Agents` 分割线避让 `[▼]` 留 1 格 `─`；
  - `panels.rs` + `geometry.rs`：`/addTodo` 改用纯只读 `geometry::wrap_clamped_indented`，修复满两行文本误追加 `…`；
  - `right_panel/mod.rs`：无 `[pin]` 时底边框身份标签与 `[▶]` 间补留 1 格 `─`；
  - `recent.rs`：绘制 `[x]` 前 `cell.reset()` 消除继承 `DIM`；同步清理全仓 7 处过时注释并补齐回归单测。
- [x] **R3 同步规范文档与 feature 文档（P2-5）**
  - 修复 `docs/standards/tui-design-requirements.md:21, 25` 与第 48 行矛盾处；
  - 全面同步 `design.md`、`task.md` 并完结 `review.md`。

---

## 阶段 4：规范文档同步与全量验证

- [x] **4.1 更新规范文档**
  - `docs/standards/tui-design-requirements.md`、`docs/standards/project-directory-structure.md` 已与最终代码完全对齐。
- [x] **4.2 格式化、静态检查与测试**
  - `cargo fmt --check` 通过；
  - `cargo clippy --all-targets -- -D warnings` 0 错误；
  - 全部受影响模块单测通过；生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、无 `unwrap()`/`expect()`、无中文 UI 文案泄漏。
- [x] **4.3 合并、主仓库全量验证与 worktree 清理**
  - 已无冲突合并 `feature/prompt-todo-approval-and-border-spacing` 至 `dev`（`23881a87`）；
  - 合并后同步修复 `tests/prompt_border_title.rs` 紧凑标题行断言（`├paged`）；
  - 主仓库验证：`cargo fmt --check` 通过、`cargo clippy --all-targets -- -D warnings` 0 错误、`cargo test --lib` 6220 passed（仅剩 3 条因仓库内另存并行 worktree `.worktrees/sandbox-dirty-lx-copy-and-settings-reload` 产生的既有环境差异）、`env -u LX_TUI_PANE cargo test --test '*'` 全部 15 套集成测试 65 passed, 0 failed；
  - 已移除 worktree `.worktrees/prompt-todo-approval-and-border-spacing`、删除分支 `feature/prompt-todo-approval-and-border-spacing` 并清理对应隔离库 `~/.lx-t-dev/db/worktrees/prompt-todo-approval-and-border-spacing-d7da84df`。
