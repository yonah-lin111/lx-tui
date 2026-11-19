# 代码审查报告（Prompt Todo / lx Allow-All / 边框紧凑间距与精调）

> 审查范围：worktree `.worktrees/prompt-todo-approval-and-border-spacing`（分支 `feature/prompt-todo-approval-and-border-spacing` 相对 `dev`，commits `9118e56a`..`7ce8adcc`）
> 审查维度：Prompt 底部 Todo 栏与 `/addTodo` 选择器、`lx` 纯内存会话全放行（`Allow all for this session`）、全局紧凑边框/分割线/Tab/规则行、项目规范与 `design.md`/`task.md` 一致性。
> 排序规则：按严重程度 `P0 → P3` 降序排列。

---

## P0（阻断级：崩溃 / 数据落盘破坏 / 越权）

**无。**

已专项核验通过的关键不变量：
- 生产代码无 `unwrap()` / `expect()`，无渲染期状态修改或 IO，所有修改生产文件均 `< 1000` 行，无中文文案泄漏到 TUI 界面。
- `Allow all for this session`（`Lx.sandbox_allow_all`）严格纯内存：不写 SQLite `chat_sandbox_rules`、不写 `~/.lx-t/rules/default.rules`；不绕过 `RuleDecision::Forbidden` 与 `EscalationPolicy::Never`；审批反馈 Toast 落在 `pane.lx.toast`（符合 `AGENTS.md` lx 页 toast 约束）。
- 底部 Todo 栏、`command_panel` 半高 `roomy` 降级与 `/addTodo` 卡片渲染/命中坐标口径一致。

---

## P1（核心状态撕裂 / 明显视觉遮挡与幽灵命中）

### P1-1：多窗格打开同一已开启 `Allow all for this session` 会话时状态撕裂
- **状态**：已修复（`7e23b79`）
- **关键点**：
  - `src/app/update/chat/session.rs:251-283`（`on_session_loaded_full`）
  - `src/db/service/chat_load.rs:135-149`（`load_chat_session_into_pane`）
  - `src/app/update/chat/approval.rs:135-146`（`commit_allow_all`）
- **错误原因**：
  - `commit_allow_all` 与 `sync_session_sandbox_mode` 均把 `sandbox_allow_all` 定义为同一 `session_id` 在本进程内所有绑定窗格共享的内存态。
  - 但当窗格 A 对会话 `S1` 启用 `sandbox_allow_all` 且处于空闲态时，在窗格 B 通过 `/resume` 打开同一会话 `S1`，`on_session_loaded_full` 因 `session_changed == true` 执行 `target.lx.reset_session_sandbox_state()` 将窗格 B 清为 `false`；随后 `load_chat_session_into_pane` 只从 DB 恢复了 `sandbox_mode` 与持久化规则，**未从已绑定 `S1` 的同进程在途窗格继承内存态 `sandbox_allow_all`**。
  - 结果：同一会话在窗格 A 显示 `· Auto-approve` 且自动放行，在窗格 B 却无标记且继续拦截。
- **修复方案**：
  - 在 `on_session_loaded_full` 的 `session_changed` 复位后，扫描其他已绑定 `session_id` 的存活窗格，若存在 `sandbox_allow_all == true`，立即同步继承给当前加载窗格；补充多窗格 `/resume` 回归单测。

### P1-2：左侧栏顶边框 `Workspaces` 标题未避让 `[≡]`/`[+]` 按钮导致窄宽覆盖与 `height == 3` 幽灵按钮
- **状态**：已修复（`3aa6f05`）
- **关键点**：
  - `src/ui/left_panel/mod.rs:40-96`（`render`）
  - `src/ui/left_panel/mod.rs:343-387`（`mode_button_area` / `add_button_area`）
- **错误原因**：
  1. **窄宽标题与按钮重叠**：`render` 直接把 `title_limit` 设为 `area.right() - 1`，未像 `recent.rs` / `todo_bar.rs` 那样以最左可见右侧按钮的 `x - 1` 约束标题宽度。当侧栏宽为 `5..=15`（如 `compact` 全屏或窄 `--sidebar-min-width`）时，`[≡]` 直接覆写 `"Workspaces"` 末尾字符（宽 14 渲染为 `┌Workspace[≡]┐`）或零横线紧贴（宽 15 渲染为 `┌Workspaces[≡]┐`）。
  2. **`height == 3` 幽灵命中按钮**：`render_workspace_mode_button` 与 `render_add_workspace_button` 位于 `layout::sidebar_sections` 为 `None` 的提前返回分支之后；当 `area.height == 3`（`inner.height == 1 < 2`）时按钮未被绘制，但 `mode_button_area` / `add_button_area` 仍返回 `Some(Rect)`，导致不可见区域仍可点击触发。
- **修复方案**：
  - 在 `render` 绘制顶边框标题前先计算 `mode_btn = mode_button_area(area)` 与 `add_btn = add_button_area(area)`，取 `add_btn.or(mode_btn).map(|b| b.x.saturating_sub(1))` 约束 `title_limit`（确保按钮左侧至少留 1 格 `─`）；并在 `inner.height == 0` / `sidebar_sections` 提前返回之前完成顶边框按钮绘制，使视觉与命中在任意尺寸下 100% 一致；补充窄宽与矮高单测。

---

## P2（交互缺口、边界截断 bug 与规范/设计文档漂移）

### P2-1：开启 `Allow all for this session` 后无法在保持当前沙箱模式下关闭
- **状态**：已修复（`7e23b79`）
- **关键点**：
  - `src/app/update/chat/permission_switch.rs:185-246`（`apply_permission_selection`）
  - `src/ui/text/sandbox.rs`
- **错误原因**：
  - `apply_permission_selection` 仅在 `mode_changed == true` 时清空 `target.lx.sandbox_allow_all`；全仓再无不切档即可关闭 `sandbox_allow_all` 的入口。
  - 用户在 `Workspace Write · Auto-approve` 下打开 `/permission` 重选 `Workspace Write` 时毫无效果，被迫先切到其他模式再切回（副作用：写入两条权限切换历史并清空已有 `ForSession` 规则缓存）。
- **修复方案**：
  - 在 `apply_permission_selection` 中：当 `!mode_changed` 且当前窗格（或同会话窗格）处于 `sandbox_allow_all == true` 时，关闭当前及同会话所有窗格的 `sandbox_allow_all = false`（不写权限切换时间线、不清空既有规则），并弹出窗格内提示 `Auto-approve disabled for this session`；同步覆盖 P3-3 的跨窗格即时清零。

### P2-2：Web 设置热更新沙箱配置（`apply_sandbox_changed`）未联动重置 `sandbox_allow_all`
- **状态**：已修复（`7e23b79`）
- **关键点**：
  - `src/app/update/chat/permission_switch.rs:90-104`（`apply_sandbox_changed`）
- **错误原因**：
  - 用户在浏览器设置页收紧全局默认模式（如 `WorkspaceWrite` → `ReadOnly`）或将全局 `escalation` 切换为 `EscalationPolicy::Never` 时，`apply_sandbox_changed` 仅更新 `state.sandbox` 与已打开的 `PermissionPicker`，未复位受影响窗格的 `sandbox_allow_all`。
  - 结果：跟随全局默认的窗格生效模式已收紧却仍保持 `Read Only · Auto-approve` 并自动放行；全局改为 `Never` 后顶边框仍误导显示 `Auto-approve`，且在途轮次（已冻结 `Ask` 策略）继续被自动放行。
- **修复方案**：
  - 在 `apply_sandbox_changed` 更新 `state.sandbox` 前记录 `prev_global = state.sandbox.mode`；当 `settings.escalation == EscalationPolicy::Never` 时清空所有窗格的 `sandbox_allow_all`，当 `prev_global != settings.mode` 时清空所有跟随全局默认（`target.lx.sandbox_mode.is_none()`）窗格的 `sandbox_allow_all`；补充单测。

### P2-3：`/addTodo` 单条 Todo 文本恰好占满 2 行宽度时被误截断并追加 `…`
- **状态**：已修复（`3aa6f05`）
- **关键点**：
  - `src/ui/right_panel/prompt/panels.rs:506-510`（`slash_row`）
  - `src/ui/widgets/input.rs:111-133, 354-366`（`wrap_clamped_lines_indented` / `wrapped_lines`）
  - `src/app/prompt/geometry.rs:140-181`（`wrap_clamped_indented`）
- **错误原因**：
  - `slash_row` 复用了编辑器折行函数 `input::wrap_clamped_lines_indented`。其底层 `wrapped_lines` 为支持编辑器光标停在满行后的下一行首，在 `limit > 1 && col == limit` 时会额外追加一个空行 `""`。
  - 当单条 Todo 文本宽度恰好等于 `2 * body_w`（如 `body_w == 20`、40 个 ASCII 字符）时，折行结果为 3 行 `[line1, line2, ""]`，触发 `lines.len() > 2` 截断分支，把第 2 行末字符强行替换成 `…`。
- **修复方案**：
  - 将纯只读折行函数 `app::prompt::geometry::wrap_clamped_indented`（不追加编辑器尾部空行）提升为 `pub(crate)`，在 `panels.rs::slash_row` 中调用它；补充满两行宽不误截断单测。

### P2-4：左侧栏 `Agents` 分割线在窄宽（`width == 11`）下标题紧贴 `[▼]` 按钮，缺 1 列 `─`
- **状态**：已修复（`3aa6f05`）
- **关键点**：`src/ui/left_panel/mod.rs:584-600`（`render_agents_header`）
- **错误原因**：
  - `limit_x` 取 `button.x.min(right_limit)`，漏了 `.saturating_sub(1)`。对比 `recent.rs:59`（`btn.x.saturating_sub(1)`）和 `todo_bar.rs:176`（`avail <= base_w`），当侧栏宽为 11 时 `button.x == 7`、`"Agents"` 占列 `1..7`，渲染为 `├Agents[▼]┤`（零横线分隔）。
- **修复方案**：
  - 将 `limit_x` 改为 `button.x.saturating_sub(1).min(right_limit)`，保证标题与 `[▼]` 之间至少留 1 格 `─`；补充窄宽单测。

### P2-5：规范文档与 feature `design.md` / `task.md` 存在多处过时与自相矛盾
- **状态**：已修复（本次文档提交）
- **关键点**：
  - `docs/standards/tui-design-requirements.md:21, 25`（与第 48 行及代码矛盾）
  - `docs/feature/prompt-todo-approval-and-border-spacing/design.md`（§1.3、§2.1、§3.2.6、§4 全章、§5）
  - `docs/feature/prompt-todo-approval-and-border-spacing/task.md`（阶段 1–3、S4、4.3 验收清单）
- **错误原因**：
  - `tui-design-requirements.md:21` 仍写 `无两端竖线的横线`，第 25 行仍写 `tab 之间由 ─ 分隔`，与第 48 行和最终代码（`├`/`┤` 衔接、`│` tab 分隔）冲突。
  - `design.md` 与 `task.md` 主体仍停留在首次实现时的旧版方案 A（`─ 文字 ─`、`EDGE_DASHES = 1, TEXT_PAD = 1`、`pad_style` 参数、底部 Todo 栏 1 行内底空行、6 处“无需改动”站点），未随实机精调（`82721fb7`..`7ce8adcc`）及本次审查修复同步更新。
- **修复方案**：
  - 修正 `tui-design-requirements.md:21, 25`，全面同步更新 `design.md` 与 `task.md` 为最终落盘架构与行为。

---

## P3（次要视觉一致性、注释漂移与非阻断观察）

### P3-1：右侧栏底边框在 `[pin]` 隐藏时回退边界漏减 1 列，短项目名可紧贴 `[▶]`
- **状态**：已修复（`3aa6f05`）
- **关键点**：`src/ui/right_panel/mod.rs:177-181`（`render_bottom`）
- **错误原因**：`prompt_pin_button` 为 `Some(pin)` 时用了 `pin.x.saturating_sub(1)`，但为 `None` 时 `map_or` 回退到 `area.right().saturating_sub(PANEL_BUTTON_WIDTH + PANEL_BUTTON_MARGIN)`，漏掉了 `.saturating_sub(1)`，在窄宽下可能渲染为 `└lx-tui[▶]┘`。
- **修复方案**：回退值补 `.saturating_sub(1)` 并补充回归测试。

### P3-2：`recent` 分割线关闭按钮 `[x]` 未 `cell.reset()`，继承分割线 `Modifier::DIM`
- **状态**：已修复（`3aa6f05`）
- **关键点**：`src/ui/right_panel/prompt/recent.rs:71-79`
- **错误原因**：`super::render_rule` 先以 `style::border(focused)`（带 `DIM`）绘制整行，随后 `[x]` 直接 `set_stringn(..., style::text_on_border())` 未先 `cell.reset()`，导致 `[x]` 残留 `DIM`（与 `todo_bar.rs:80-84` 对 `[▼]` 先 reset 不一致）。
- **修复方案**：绘制 `[x]` 前先对其单元执行 `cell.reset()`，并在 `recent/tests.rs` 断言无 `DIM`。

### P3-3：`apply_permission_selection` 切档跨窗格清零 `sandbox_allow_all` 依赖异步 DB 回调
- **状态**：已修复（`7e23b79`，随 P2-1 一并修复）
- **关键点**：`src/app/update/chat/permission_switch.rs:190-235`、`src/db/service/chat.rs:804`
- **错误原因**：切档时仅在当前窗格乐观置 `sandbox_allow_all = false`，同会话其他窗格依赖 `Effect::PersistSandboxMode` 回执清零；若无 `workspace` 未入队持久化，或 DB 写失败且回读失败进入 `commit_backup` 分支（`clear_rules = false`），同会话其他窗格会残留 `sandbox_allow_all = true`。
- **修复方案**：在 `apply_permission_selection` 切档分支内直接同步清零所有绑定同一 `session_id` 窗格的 `sandbox_allow_all`。

### P3-4：生产代码与测试注释漂移（仍引用旧版方案 A 与旧式分割线）
- **状态**：已修复（`3aa6f05`）
- **关键点**：
  - `src/app/prompt/geometry.rs:43, 51, 63`
  - `src/ui/left_panel/mod.rs:593`
  - `src/ui/main_content/panes.rs:80, 85, 106, 119`
  - `src/ui/right_panel/prompt/recent.rs:41`
  - `src/ui/right_panel/prompt/todo_bar.rs:60`
  - `src/ui/overlay/agent_title.rs:146`
  - `src/ui/right_panel/tests.rs:457-458`
- **错误原因**：在提交 `15adbfb8` / `af2e93df` / `7ce8adcc` 切换紧凑格式后，上述注释未同步更新。
- **修复方案**：统一修正为当前紧凑格式与实际行为描述。

### P3-5：非阻断观察项（记录备案，本次不扩大改动面）
- **状态**：记录备案
- **说明**：
  1. `src/ui/right_panel/prompt/panels.rs` 当前 988 行（上限 1000 行，余量 12 行）；本次 P2-3 修复仅替换折行调用不增加行数，后续新增面板逻辑时应拆出 `todo_chooser.rs` 子模块。
  2. `SlashPanel::scroll_viewport`（`src/app/markdown/slash.rs:867-873`）在视口到底后继续向下滚轮仍返回 `true` 触发重绘，属 `@`/`/`/`block` 面板既有共用行为，无功能异常，不扩大修改面。
  3. `slash_panel_data`（`src/ui/right_panel/prompt/panels.rs:392-394`）扣除 `marker_cols + 5` 较实际边框/滚动条占用多留 1–2 列安全余量，属于保守防溢出，无越界风险。
  4. `PromptTodoHover::Collapse`（`src/app/state/interaction.rs:19-22`）已有 tooltip 反馈，折叠按钮悬停视觉暂保持与左侧 `Agents` `[▼]` 一致。

---

## 合并与主仓库验证记录

- **合并提交**：`23881a87`（`--no-ff` 无冲突合入 `dev`）。
- **合并后补充修复**：更新 `tests/prompt_border_title.rs` 中旧式 `" paged "` 断言以匹配紧凑标题行 `├paged · Page 1───`。
- **主仓库验证**：
  - `cargo fmt --check`：通过；
  - `cargo clippy --all-targets -- -D warnings`：0 错误；
  - `cargo test --lib`：6220 passed（3 条 `event::tests::workspace_history::*` 因仓库中尚有另一并行 worktree `.worktrees/sandbox-dirty-lx-copy-and-settings-reload` 而列出额外 worktree 路径，与本次改动无关）；
  - `env -u LX_TUI_PANE cargo test --test '*'`：全部 15 套集成测试 65 passed, 0 failed（2 ignored）。
- **环境清理**：已移除 `.worktrees/prompt-todo-approval-and-border-spacing`、删除分支 `feature/prompt-todo-approval-and-border-spacing` 并删除隔离库 `~/.lx-t-dev/db/worktrees/prompt-todo-approval-and-border-spacing-d7da84df`。
