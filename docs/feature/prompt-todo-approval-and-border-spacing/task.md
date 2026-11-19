# Prompt Todo 布局重构、`lx` 会话级内存全放行审批与全 App 边框文字间距统一 — 执行任务

> 状态：**阶段 1–4 自动化验证全部通过，待用户确认是否合并及实机验收**
> 设计依据：[design.md](design.md)

---

## 阶段 1：边框与分割线内嵌文字间距统一（方案 A：`─ 文字 ─`）

> 优先落地基础 `border_text` 原语，后续阶段 2 的 `todo_bar` 分割线直接复用，避免二次修改。

- [x] **1.1 新增共享绘制辅助模块**
  - 新建 `src/ui/widgets/border_text.rs`，实现 `EDGE_DASHES = 1`、`TEXT_PAD = 1`、`left_padded_start`、`max_left_content_width`、`paint_left_spans`、`paint_right_spans`（含宽字符 `CellDiffOption::Skip` 处理）。
  - 在 `src/ui/widgets/mod.rs` 导出 `pub mod border_text;`。
  - 在 `src/ui/widgets/border_text/tests.rs`（或内联 `#[cfg(test)]`）补充单测：左/右对齐留 1 格 `─` + 左右各 1 空格、窄宽省略保护、CJK 宽字符 `Skip` 标记。
- [x] **1.2 侧栏顶边框与 `Agents` 分割线**
  - `src/ui/left_panel/mod.rs`：
    - `render`（`:37-44`）：去掉 `Block::title`，绘制边框后经 `border_text::paint_left_spans` 绘制 `┌─ Workspaces ───`；
    - `add_button_area`（`:363-373`）：同步 `min_x` 为 `left_padded_start(sidebar.x) + SIDEBAR_TITLE.chars().count() + 2`；
    - `render_agents_header`（`:546-576`）：起点改为 `row.x + 1`，经 `border_text::paint_left_spans` 绘制 `│─ Agents ───[▼]│`（与上方 `Workspaces` 首字母保持同列），窄宽保护同步 +1。
- [x] **1.3 主区窗格顶边框标题与 `agent:` 右标签**
  - `src/ui/main_content/panes.rs`：
    - `render_panes`（`:40-58`）与 `max_title_width`（`:80-82`）：去掉 `Block::title`，使用 `border_text::max_left_content_width` 与 `border_text::paint_left_spans` 绘制 `┌─ Title ───`；
    - `render_pane_agent_label` / `render_border_right_label`（`:86-169`）：去掉手写前导空格，改用 `border_text::paint_right_spans` 绘制 `─ agent:claude ─┐`，左侧避让起点同步计入左侧 `─ ` 宽度。
- [x] **1.4 右栏底边框身份标签**
  - `src/ui/right_panel/mod.rs`（`render_bottom`，`:152-189`）：
    - `start = border_text::left_padded_start(area.x)`，桌面态 `end = pin.x - 1` / 无 pin 回退，紧凑态 `end = area.right() - 2`；
    - 扣除左右各 1 空格后调用 `workspace_identity_spans(avail)`，经 `border_text::paint_left_spans` 绘制 `└─ lx-tui · b:dev ───`（桌面与紧凑态均统一）。
- [x] **1.5 Prompt `recent` 分割线 & Agents 标题弹窗 `recent` 分割线**
  - `src/ui/right_panel/prompt/recent.rs`（`close_rect` `:29-36`、`render` `:52-62`）：起点改为 `divider.x + 1`，`close_rect` 重叠保护同步 +1，绘制 `├─ recent ───[x]┤`。
  - `src/ui/overlay/agent_title.rs`（`render_recent_rule` `:147-161`）：起点由 `inner.x + 2` 修正为 `inner.x + 1`，绘制 `│─ recent ───│`。
- [x] **1.6 `lx` 输入框底部分割线右侧标签**
  - `src/ui/main_content/lx/input.rs`（`draw` `:83-106`）：底部分割线候选文案改为 `format!(" {label} ")`，宽度守卫同步调整，绘制 `─ 2 queued ─` / `─ Shell mode ─` / `─ Shell mode · 2 queued ─`。
- [x] **1.7 阶段 1 测试更新与精确验证**
  - 同步既有断言：`src/ui/tests.rs`（`Agents` 同列、`─lx-tui` 底边框、`agent:` 样式）、`src/ui/main_content/panes.rs` 单测、`src/ui/right_panel/tests.rs`、`src/ui/overlay/agent_title/tests.rs`、`src/ui/main_content/lx/input/tests.rs`。
  - 精确测试：`cargo test ui::widgets::border_text ui::left_panel ui::main_content::panes ui::right_panel ui::overlay::agent_title ui::main_content::lx::input ui::tests`。

---

## 阶段 2：Prompt 底部 Todo 栏重构 & `/addTodo` 选择面板重构与高度上限

- [x] **2.1 底部固定 Todo 栏几何与渲染**
  - `src/app/prompt/geometry.rs`：
    - 精简 `BoundTodoRow::Item`（移除 `priority`、`show_status`、`show_priority`）；
    - 替换旧列偏移常量为 `PROMPT_TODO_TEXT_OFFSET = 1`、`PROMPT_TODO_GROUP_BRANCH_WIDTH = 3`、`PROMPT_TODO_GROUP_TEXT_OFFSET = 4`；
    - 更新 `bound_todo_layout`：单条正文按 `width - 1` 折行，聚合组正文按 `width - 4` 折行。
  - `src/ui/right_panel/prompt/todo_bar.rs`：
    - 更新 `collapse_rect(divider)`：`min_label_right` 计入左侧 1 格 `─`（`divider.x + 1 + " todo ".width()`）；
    - 新增 `binding_meta(resolved)` 与 `render_divider_title`，在分割线绘制 `├─ todo · [ ] · P1 ───[▼]┤`（展开与折叠态均显示，`Missing` 仅 ` todo `，窄宽按 `todo · [ ] · P1` → `todo · [ ]` → `todo` 顺序降级，绝不覆盖 `[▼]/[▲]`）；
    - 正文渲染去掉状态框与优先级徽标绘制，单条从 `area.x + 1` 绘制，聚合组树形连接符从 `area.x + 1`、成员正文从 `area.x + 4` 绘制。
- [x] **2.2 `command_panel` 支持纵向 Todo 卡片与半高紧凑降级保护**
  - `src/ui/widgets/command_panel.rs`：
    - 更新 `CommandItem::TreeRow` 字段为 `status / status_style / badge / badge_style / prefix1 / line1 / prefix2 / line2 / suffix2 / prefix_style / text_style / suffix_style`；
    - 更新 `item_height`：元信息 1 行 + 非空行 1 + 非空行 2（2 或 3 行）；
    - 修复 `layout` 的 `roomy` 判定：使用 `effective_rows = available_rows.min(max_height)` 与 `roomy_frame + max_item_rows`，避免 `area.height / 2` 为 7–8 行时 3 行 Todo 卡片导致 `visible == 0` 面板消失。
  - `src/ui/widgets/command_panel/items.rs`：
    - 重构 `tree_row_width` 与 `render_item` 的 `TreeRow` 分支：
      - 第 1 行：`[lead][marker][status]` + `" · "`（muted）+ `[badge]`；
      - 第 2 行：`[lead + marker][prefix1][line1]`；
      - 第 3 行（如有）：`[lead + marker][prefix2][line2][suffix2]`；
      - 整块统一由 `Paragraph::new(lines).style(row_style)` 渲染选中/悬停底色。
- [x] **2.3 `/addTodo` 选择面板数据构造与最大高度对齐 `@Command`**
  - `src/ui/right_panel/prompt/panels.rs`：
    - `SlashPanelData` 增加 `is_todo_chooser: bool`；
    - `slash_row` 的 `SlashInsertion::TodoBind(entry)` 分支重构为纵向卡片构造：
      - 正文可用宽 `body_w = content_avail.saturating_sub("• ".width()).max(1)`；
      - 单条：`prefix1 = "• "`，最多 2 行折行（第 2 行 `prefix2 = "  "`）；
      - 聚合组：`prefix1 = "• "` + 成员 1，第 2 成员 `prefix2 = "• "` + 成员 2 + 可选 ` (+N)`；
    - `slash_view` 接收 `max_height: Option<u16>`，在 `render_panels`、`slash_layout`、`slash_item_at` 统一为 `TodoChooser` 传入 `Some(area.height / 2)`（与 `mention_view` 完全一致）。
    - 检查 `panels.rs` 行数不超 1000 行上限（当前 988 行）。
- [x] **2.4 阶段 2 测试更新与新增回归测试**
  - 更新既有测试：`src/app/prompt/geometry/tests.rs`、`src/ui/right_panel/prompt/todo_bar/tests.rs`、`src/ui/right_panel/prompt/panels/tests.rs`、`src/ui/widgets/command_panel/tests.rs`、`src/event/tests/prompt_todo.rs`。
  - 新增单测覆盖：
    - 底部 Todo 栏展开态 & 折叠态分割线显示 `todo · [ ] · P1`、`Missing` 态仅显示 `todo`、窄宽逐级降级不撞 `[▼]/[▲]`；
    - 单条/聚合组正文左对齐全宽折行（不含 `[ ]`/`P(n)`）；
    - `/addTodo` 选择面板单条 1 行正文（2 行高）、单条 2 行折行（3 行高）、聚合组 2/3+ 成员（3 行高 + ` (+N)`）；
    - `/addTodo` 选择面板高度上限 `<= area.height / 2`（含溢出滚动条），且 `area.height = 16`（半高 8 行）时自动降级紧凑边框正常展示而非返回 `None`。
  - 精确测试：`cargo test app::prompt::geometry ui::right_panel::prompt ui::widgets::command_panel event::tests::prompt_todo`。

---

## 阶段 3：`lx` 申请权限面板内存态「放行当前所有申请」

- [x] **3.1 文案与状态模型**
  - `src/ui/text/sandbox.rs`：
    - 新增 `LX_APPROVAL_OPT_ALLOW_ALL`（`"Allow all for this session"`）、`LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW`（`"memory only"`）、`LX_APPROVAL_ALLOW_ALL_TOAST`（`"Auto-approving all requests for this session (in-memory)"`）、`LX_APPROVAL_ALLOW_ALL_BADGE`（`"Auto-approve"`）；
    - 更新 `LX_APPROVAL_FOOTER_ESCALATION`（`y/a/A/n`）、`LX_APPROVAL_FOOTER_ONCE`（`y/A/n`）、`LX_APPROVAL_FOOTER_RETRY`（`r/a/A/n`）。
  - `src/app/state/lx.rs`：
    - `Lx` 新增纯内存字段 `pub sandbox_allow_all: bool`（初始化 `false`）；
    - `Lx::reset_session_sandbox_state()` 中重置 `self.sandbox_allow_all = false;`。
  - `src/app/state/lx/approval.rs`：
    - 新增 `ApprovalAction { Decision(SandboxApprovalDecision), AllowAllForSession }`；
    - `ApprovalOption.decision` 改为 `action: ApprovalAction`；
    - `options()` 在三种 kind（`Escalation` / `Retry` / `Rule`）的 `Deny` / `Keep blocked` 之前追加 `AllowAllForSession` 项；
    - 新增 `active_action()` / `action_at(index)`。
- [x] **3.2 更新逻辑与会话复位联动**
  - `src/app/update/chat/approval.rs`：
    - `apply_input` 增加 `LxInput::Char('A') => commit_allow_all(state, pane)`，并将 `Enter`/`Tab` 改为 `front.active_action()`；
    - `select_approval` 使用 `front.action_at(index)`；
    - 实现 `commit_allow_all(state, pane)`：置当前窗格及同 `session_id` 其他 `lx` 窗格 `sandbox_allow_all = true`，清空 `target.lx.approvals` 并对每条排队项发射 `Effect::AnswerApproval { key, call_id, decision: Once }`，经 `show_lx_toast` 弹出窗格内提示。
  - `src/app/update/chat/permission_switch.rs`：
    - `sync_session_sandbox_mode` 在 `clear_rules` 时同步清零 `target.lx.sandbox_allow_all`；
    - `apply_permission_selection` 在 `mode_changed` 时清零 `target.lx.sandbox_allow_all`。
- [x] **3.3 事件层内存态静默放行拦截**
  - `src/event/chat/approval.rs`（`request`）：
    - 在 `main_live` / `subagent_meta` 活性与归属校验通过之后、`streams.approvals` 入队之前，若 `pane.lx.sandbox_allow_all == true`，直接 `reply.send(Ok(SandboxApprovalDecision::Once))`、记录 `tracing::info!` 审计日志并返回 `false`（不入队、不落库、不写 `default.rules`）。
- [x] **3.4 审批面板矮窗格预算与输入框状态提示**
  - `src/ui/main_content/lx/approval.rs`：
    - `PreparedApproval::new` 中矮窗格裁剪阈值从固定 `+ 6` 升级为基于 `options.len()` 的动态预算，确保 4 选项完整可见。
  - `src/ui/main_content/lx/input.rs` + `src/ui/main_content/lx.rs`：
    - `draw_permission_label` 新增 `allow_all: bool` 参数（调用点传 `lx.sandbox_allow_all`）；
    - `allow_all == true` 时优先绘制 `format!(" {} · {} ", mode.short_label(), text::LX_APPROVAL_ALLOW_ALL_BADGE)`，窄宽自动降级回仅 `mode.short_label()`。
- [x] **3.5 阶段 3 测试更新与新增回归测试**
  - 更新既有测试：`src/app/update/chat/tests/approval.rs`、`src/app/update/chat/tests/permission.rs`、`src/event/chat/tests/approval.rs`、`src/ui/main_content/lx/input/tests.rs`、`src/ui/main_content/lx/tests/slash_panels.rs`、`src/event/chat/subagent/tests_sandbox.rs`。
  - 新增单测覆盖：
    - 三种审批 kind 均包含 `Allow all for this session` 且位于 `Deny`/`Keep blocked` 之前；
    - 按 `A` / 回车 / 点击触发 `commit_allow_all`：同时清空主会话 + 子 Agent 多条排队申请并全部回执 `Once`、置 `sandbox_allow_all = true`、弹出 lx 窗格内 Toast、**不写 DB 与 `default.rules`**；
    - 后续同会话主请求与子 Agent 请求进入 `approval::request()` 时自动回复 `Once`、不入 UI 队列；
    - 过期/非本会话子 Agent 请求仍被 `Cancelled` 拒绝（不串台）；
    - `/new`、切会话、`/permission` 切档后 `sandbox_allow_all` 自动清零，后续请求恢复弹窗；
    - 输入框顶边框在 `sandbox_allow_all = true` 时显示 `· Auto-approve`，窄宽自动降级，复位后消失。
  - 精确测试：`cargo test app::update::chat::tests::approval app::update::chat::tests::permission event::chat::tests::approval event::chat::subagent::tests_sandbox ui::main_content::lx event::tests::lx_ask_task`。

---

## 补充修订（实机验收后 4 项精调）

在实机验收并完成 4 轮 `grill-me` 边界确认后，对视觉与排版做如下收口：

- [x] **S1 移除 Prompt 底部 Todo 栏内底间隔行**（`82721fb`）
  - `src/app/prompt/geometry.rs::prompt_body_split_with_todo`：`desired = bound_todo_rows + 1`、`content_height = todo_height - 1`，正文最末行紧贴底边框，主区保底 2 行与 `body.height / 2` 上限不变；更新 `geometry/tests.rs`。
- [x] **S2 右侧栏顶边框 Tab 改用 `│` 分隔并紧贴左角**（`8e7aaa3`）
  - `src/ui/right_panel/mod.rs`：`tab_rects` 起排改为 `row.x + 1`，保留 `TAB_PAD = 1` 实心底色内边距；`paint_tabs` 在相邻可见 tab 间绘制边框色 `│`（`┌ Prompt │ Todo ───┐`），窄宽仅剩单 tab 时不画多余 `│`；更新 `right_panel/tests.rs`。
- [x] **S3 左侧栏 `Agents` 分割线外框衔接符对齐右侧 `recent`/`todo`**（`0d45339`）
  - `src/ui/left_panel/mod.rs::render_agents_header`：在侧栏左右边框列绘制 `├`/`┤`（展开与折叠态统一）；更新 `src/ui/tests.rs`。
- [x] **S4 全 App 边框与规则行裸文字统一为紧凑格式（`EDGE_DASHES = 0, TEXT_PAD = 0`）**（`15adbfb`）
  - `src/ui/widgets/border_text.rs` 及全部 10 处站点（`left_panel`、`panes`、`right_panel`、`recent`、`todo_bar`、`prompt/header`、`todo/schedule`、`agent_title`、`lx/input`、`lx/task/{btw,agents}`）统一为 `├todo───[▼]┤` / `┌Workspaces───` / `───agent:claude┐` / `───Workspace Write` 零空格零前导横线风格（带实心底色的 tab 与胶囊保留色块内边距）；同步更新全部 UI 单测（1607 passed）。

---

## 阶段 4：规范文档同步与全量验证

- [x] **4.1 更新规范文档**
  - 更新 `docs/standards/tui-design-requirements.md`（Prompt Todo 栏、`/addTodo` 选择面板、`lx` 审批全放行、全 App 边框文字间距规则）。
  - 更新 `docs/standards/project-directory-structure.md`（新增 `src/ui/widgets/border_text.rs` 与 `todo_bar.rs`）。
- [x] **4.2 格式化、静态检查与全量测试**
  - 执行 `cargo fmt --check`
  - 执行 `cargo clippy --all-targets -- -D warnings`
  - 执行 `cargo test --all-targets`
  - 核查所有改动生产文件行数 ≤ 1000、测试文件行数 ≤ 1500，无 `unwrap()`/`expect()` 泄漏到生产代码，无中文泄漏到 TUI 可见文案。
- [ ] **4.3 实机人工验收（待用户执行）**
  - 用户运行 `cargo run` 检查：
    1. Prompt 底部 Todo 栏 `├─ todo · [ ] · P1 ───[▼]┤`（展开/折叠/单条/聚合组）及 `/addTodo` 面板纵向卡片与半高上限；
    2. `lx` 审批面板 `Allow all for this session`（`Shift+A` / 点击）、排队全放行、后续免弹窗、输入框 `· Auto-approve` 标记与重启/切会话失效；
    3. 全 App 顶/底边框与 `Agents` / `recent` / `todo` / 窗格标题 / `agent:` / `lx-tui · b:dev` / `lx` 输入框标签统一为 `─ 文字 ─`。
