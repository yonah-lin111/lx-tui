# `lx-shell-tool-unfold-and-test-organization` 代码与文档审查报告

> 审查范围：提交 `96323eea..1bf9248a`（含 `eae830a4`、`0d45e233`、`513267b2`、`6095e922`、`1bf9248a`）
> 审查方式：`codegraph` + `codebase-memory-mcp` + 3 路只读 `explore` subagent 并行核验
> 结论摘要：**P0 0 项 / P1 4 项 / P2 3 项 / P3 3 项**（均在本轮按序修复并回归验证）

---

## 审查总览

| 编号 | 级别 | 关键点 | 涉及位置 | 状态 |
|---|---|---|---|---|
| P1-1 | **P1** | 后台运行中 shell 工具在大折叠摘要头误显示 `"Ran ..."` 而非 `"Running ...…"` | `src/ui/main_content/lx/history/tool_summary.rs:157-191` | 已修复 |
| P1-2 | **P1** | `tool_summary_header_signature` 漏哈希进程运行态，后台 shell 退出时折叠头缓存不失效 | `src/ui/main_content/lx/history/cache/signature.rs:535-549` | 已修复 |
| P1-3 | **P1** | 测试迁移过程中静默删除 `wait_arguments_preserve_timeout_ms`（因 `HybridOp::Wait` 已移除而失效） | `src/app/state/lx/chat/hybrid_view/tests.rs` | 已修复 |
| P1-4 | **P1** | `src/chat/client/tests/tools.rs:425` 断言改为同源 `builtin_tools` 形成循环校验，未独立校验 `ToolSurface::Main` 集合 | `src/chat/client/tests/tools.rs:425-430` | 已修复 |
| P2-1 | **P2** | Shell 折叠回归测试存在失真用例（未覆盖真实后台运行态）及异常后缀/缓存失效用例缺口 | `src/event/tests/lx_tool_summary.rs`、`src/app/state/lx/chat/queries/tests.rs`、`src/ui/main_content/lx/history/tests/tool_summary/streaming.rs` | 已修复 |
| P2-2 | **P2** | 源码仍残留 12 处 `#[path = "..."]` 测试引入（5 处非标准 + 7 处冗余默认路径），与 `design.md:192` / `task.md:167` 声明不符 | 12 个 `.rs` 文件 | 已修复 |
| P2-3 | **P2** | `design.md` / `task.md` 状态与事实不一致（Phase 5 复选框全未勾选、漏记 `loading` 测试、过时的 1000 行与实施前行数字段、`effective_status` 误述） | `docs/feature/lx-shell-tool-unfold-and-test-organization/{design,task}.md` | 已修复 |
| P3-1 | **P3** | 本次迁入 `tests/` 的 `src/ui/text/chat/tests/activity_tests.rs` 未去掉冗余 `_tests` 后缀 | `src/ui/text/chat/tests/activity_tests.rs`、`src/ui/text/chat/tests.rs:113` | 已修复 |
| P3-2 | **P3** | 旧 feature 文档 `lx-bg-shell-flicker-report-and-move-expand/{task,review}.md` 仍有 Phase 7 相关条目未标注后续已移除 | `docs/feature/lx-bg-shell-flicker-report-and-move-expand/{task,review}.md` | 已修复 |
| P3-3 | **P3** | `docs/standards/code-writing-standards.md:55` 对 `test_hooks` 辅助模块的表述与实际内联形态存在微差 | `docs/standards/code-writing-standards.md:55` | 已修复 |

---

## P0（阻断级）

无阻断级问题：编译、`cargo clippy --all-targets -- -D warnings`、`cargo fmt` 均通过；`src/` 中已无任何残留内联测试块或孤立 `.rs` 文件；无数据损坏或崩溃路径。

---

## P1（高优先级）

### P1-1：后台运行中 shell 工具在大折叠摘要头误显示 `"Ran ..."` 而非 `"Running ...…"`

- **关键点**：`exec_command` / `write_stdin` 转入后台运行后，`call.status` 变为 `ToolStatus::Completed`，但 `ToolDetailView::Command(v).state` 或 `ToolDetailView::ProcessInteraction(v).state` 仍为 `ProcessStateView::Running`。当前大折叠摘要头提前渲染为 `» Ran N shell commands`，违背 `design.md` Q5「后台运行中 shell 留在折叠内，以 `» Running N shell commands…` 表示」。
- **错误原因**：`design.md:119` 误以为 `effective_status(call)` 覆盖了 `view.state.is_running()`，但 `src/ui/main_content/lx/history/tool/group.rs:461-463` 的 `effective_status` 严格遵循「已完成工具颜色冻结」不变量，只返回 `call.status`。`tool_summary.rs:157-161` 的 `collect_stats` 仅按 `effective_status(call)` 判断 `is_running`，因此后台 shell 结算后 `stats.shell_running` 恒为 `false`。
- **修复方案**：新增纯辅助函数 `pub(super) fn is_shell_process_running(call: &ToolCallView) -> bool`（检查 `ToolDetailView::Command(v)` / `ToolDetailView::ProcessInteraction(v)` 的 `v.state.is_running()`），在 `collect_stats` 的 `"exec_command" | "write_stdin"` 分支中改为 `stats.shell_running |= is_running || is_shell_process_running(call)`，保持 `effective_status` 颜色冻结不变量不受影响。

### P1-2：`tool_summary_header_signature` 漏哈希进程运行态，后台 shell 退出时折叠头缓存不失效

- **关键点**：当后台 shell 从 `ProcessStateView::Running` 转为 `Exited` / `Failed` / `Killed` 时，`call.status` 保持 `ToolStatus::Completed` 不变；若摘要头缓存指纹未纳入进程运行态，折叠头不会触发重建，界面将永久卡在 `» Running N shell commands…`。
- **错误原因**：`src/ui/main_content/lx/history/cache/signature.rs:535-549` 仅将 `effective_status(call).as_str()` 写入指纹，遗漏了影响摘要文案的 `is_shell_process_running(call)`。
- **修复方案**：在 `tool_summary_header_signature` 的 `AssistantStepView::Tool { call, .. }` 分支中写入 `hash.write_u8(u8::from(super::super::tool_summary::is_shell_process_running(call)))`，确保后台进程退出瞬间缓存失效并切换为 `"Ran ..."`。

### P1-3：测试迁移过程中静默删除 `wait_arguments_preserve_timeout_ms`

- **关键点**：`src/app/state/lx/chat/hybrid_view.rs` 迁移到 `src/app/state/lx/chat/hybrid_view/tests.rs` 时静默删掉了 `wait_arguments_preserve_timeout_ms`，未保留回归断言也未记录变更原因。
- **错误原因**：`HybridOp::Wait` 在此前版本已被移除，`HybridToolDetailView::from_arguments` 对 `action: "wait"` 返回 `None`；迁移时直接删除了该失效用例而未转为显式否定回归断言，且总量被新增的 1 个 shell 折叠测试 `+1 - 1 = 0` 抵消掩盖。
- **修复方案**：在 `src/app/state/lx/chat/hybrid_view/tests.rs` 补回显式回归用例 `wait_action_is_no_longer_parsed_from_arguments`，断言 `from_arguments` 对已移除的 `wait` 动作返回 `None`。

### P1-4：`src/chat/client/tests/tools.rs:425` 基线断言被弱化为同源循环校验

- **关键点**：`request_body_carries_tools_and_system_prompt` 原断言校验请求体中的工具列表等于 `ToolSurface::Main.names()`；提交 `0d45e233` 因 `TOOLS` 中 `"preview"` 位于末尾而 `MAIN_TOOLS` 中 `"preview"` 位于 `"ask"` 之后，直接将预期改成了 `builtin_tools(ToolSurface::Main)`。
- **错误原因**：被测请求体本身就是通过 `builtin_tools(ToolSurface::Main)` 生成的，预期再取 `builtin_tools(ToolSurface::Main)` 退化为自己和自己比，不再独立校验 `ToolSurface::Main` 集合完整性与 `TOOLS` 声明顺序。
- **修复方案**：在不改变 `TOOLS` 在线顺序（避免破坏 prompt cache）的前提下，将断言改为独立验证：① 请求体工具名集合（`BTreeSet`）与 `ToolSurface::Main.names()` 完全一致且长度相等；② 顺序与 `available_tools()` 过滤结果一致。

---

## P2（中优先级）

### P2-1：Shell 折叠回归测试失真与覆盖缺口

- **关键点**：
  1. `src/event/tests/lx_tool_summary.rs:1482-1517` 中 `v11_long_and_background_shell_commands_stay_in_summary_after_reply` 将后台命令设为 `ToolStatus::Running`，未模拟真实后台结算态（`ToolStatus::Completed` + `ProcessStateView::Running`），导致未捕获 P1-1；
  2. 缺少 `Failed` / `Interrupted` / `Cancelled` shell 工具留在摘要组且保留 `· N failed` / `· N interrupted` / `· N cancelled` 后缀的回归测试（`design.md:68,134`）；
  3. `src/ui/main_content/lx/history/tests/tool_summary/streaming.rs` 未覆盖 `ToolStatus::Completed` 下 `ProcessStateView::Running -> Exited` 对 `tool_summary_header_signature` 的缓存失效校验。
- **错误原因**：编写回归测试时构造的后台态与生产状态机脱节，且遗漏了异常态与缓存指纹分支。
- **修复方案**：修正 `lx_tool_summary.rs` 为真实后台运行态，并在 `queries/tests.rs`、`lx_tool_summary.rs`、`streaming.rs` 补全异常后缀与进程状态切换缓存失效测试。

### P2-2：源码仍残留 12 处 `#[path = "..."]` 测试引入，与文档宣称不符

- **关键点**：`task.md:167` 宣称已清理 `#[path]` 非标准测试引入，但 `src/` 仍有 12 处残留：
  - **7 处冗余默认路径 `#[path]`**（指向标准 `<module>/tests.rs`，删除属性即可）：
    - `src/app/overlay/new_workspace.rs:308`
    - `src/app/update/agent_worktree.rs:709`
    - `src/app/update/new_workspace.rs:279`
    - `src/app/update/worktree.rs:623`
    - `src/db/workspace.rs:756`
    - `src/db/workspace_active.rs:189`
    - `src/ui/overlay/new_workspace.rs:535`
  - **5 处跨目录/非标准 `#[path]`**：
    - `src/config/ai/catalog_refresh.rs:744`（`#[path = "tests/catalog_refresh.rs"]`）
    - `src/config/ai/verify.rs:637`（`#[path = "tests/verify.rs"]`）
    - `src/settings/service/models/tests.rs:1350`（`#[path = "tests/connect.rs"]`）
    - `src/ui/left_panel/history.rs:470`（`#[path = "tests/history.rs"]`）
    - `src/ui/right_panel/prompt/mod.rs:806`（`#[path = "blocks/tests.rs"] mod block_tests;`）
- **错误原因**：分批迁移时聚焦于内联 `mod tests { ... }`，未回溯清理 `design.md:192` 列出的 `#[path]` 项。
- **修复方案**：移除全部 7 处冗余 `#[path]`；将 5 处非标准 `#[path]` 分别归一到标准模块路径（`catalog_refresh/tests.rs`、`verify/tests.rs`、`left_panel/history/tests.rs`、`right_panel/prompt/blocks.rs` 下挂 `mod tests;` 或并入 `prompt/tests/`、`settings/service/models/tests/mod.rs` + `connect.rs`），使 `src/` 内测试用 `#[path = "..."]` 归零。

### P2-3：`design.md` 与 `task.md` 状态和细节与代码现状不一致

- **关键点**：
  1. `task.md:3` 写“已实施完成”，但 `task.md:145-150` Phase 5 的 6 个勾选框全为 `[ ]`，且未记录 `app::update::chat::loading` 定向测试结果；
  2. `design.md:119` 误写 `effective_status(call)` 覆盖 `view.state.is_running()`；
  3. `design.md:214-224` 仍为实施前行数字段，且包含已取消的“单文件 ≤ 1000 行”过时约束。
- **错误原因**：实施完毕后未回填 Phase 5 勾选与实际验证项，且沿用了实施前预算和已移除规范。
- **修复方案**：在所有 P1–P3 修复与校验完成后，同步修订 `design.md` 与 `task.md`（含链接本 `review.md`、更新实际结论与 Phase 5 勾选）。

---

## P3（低优先级）

### P3-1：`src/ui/text/chat/tests/activity_tests.rs` 保留冗余 `_tests` 后缀

- **关键点**：本次提交 `6095e922` 将 `activity_tests.rs` 移入 `src/ui/text/chat/tests/` 时未去掉 `_tests` 后缀，与同次迁移的其他 `tests/<topic>.rs` 命名不一致。
- **错误原因**：重命名迁移时直接保留了原文件名。
- **修复方案**：重命名为 `src/ui/text/chat/tests/activity.rs`，并在 `src/ui/text/chat/tests.rs:113` 改为 `mod activity;`（存量 `chat/agent/exec/tests/*_tests.rs` 与 `cli/tests/*_tests.rs` 属历史文件，不在本次无关扩散范围内）。

### P3-2：旧 feature 文档残余 Phase 7 引用未标注已移除

- **关键点**：`docs/feature/lx-bg-shell-flicker-report-and-move-expand/review.md:83-91` 与 `task.md:161-162`（Phase 8 `P2-1` / `P2-2`）提及 `running_command_started_at`、`promote_long_running_commands`、`is_unfolded_long_command`，未附注后续已被本 feature 移除。
- **错误原因**：`eae830a4` 仅在旧文档的 5.4 / Phase 7 处加了取代说明，未同步标注文末 Phase 8 / `review.md` 引用。
- **修复方案**：补充简短“后续已随 Phase 7 规则一并移除”说明，保留历史审查记录完整性。

### P3-3：`docs/standards/code-writing-standards.md:55` 对测试辅助模块表述微差

- **关键点**：`code-writing-standards.md:55` 写作外部声明 `#[cfg(test)] mod test_hooks;`，而实际 `src/app/update/chat/mod.rs:1005` 为内联纯 helper 模块 `#[cfg(test)] pub(crate) mod test_hooks { ... }`（含 0 个 `#[test]`）。
- **错误原因**：规范行文与 `AGENTS.md:33` 的“测试辅助模块如 `test_hooks` / `test_support` 除外且不得包含 `#[test]`”略有出入。
- **修复方案**：统一 `code-writing-standards.md:55` 表述，与 `AGENTS.md:33` 保持完全一致。
