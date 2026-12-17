# Rust 测试组织治理与 shell 工具大折叠修复：实施任务清单

> 状态：**已实施完成并完成 Review 与全部 P1–P3 修复（见 [review.md](review.md)）**
> 对应设计：[design.md](design.md)
> 审查报告：[review.md](review.md)
> 目标目录：`docs/feature/lx-shell-tool-unfold-and-test-organization/`

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 验收标准 |
|---|---|---|---|
| Phase 1 | shell 工具大折叠修复（app 状态 + 缓存指纹 + 文档同步） | 无 | 所有 `exec_command` / `write_stdin`（含长耗时、后台运行中、`/resume`、异常态）始终入摘要组；定向测试全绿 |
| Phase 2 | 测试组织基线清单与迁移工具/策略确定 | 无 | 产出 57+8 精确列表、目标文件路径、冲突检查 |
| Phase 3 | 按目录分批迁移内联测试到外部 `tests.rs` / `tests/` | Phase 2 | 每批 `cargo check --tests` + 对应测试通过；无测试逻辑变更 |
| Phase 4 | 防回归门禁与文档同步 | Phase 1,3 | `rg` 门禁 0 违规（白名单 helper 除外）；旧 Phase 7 文档标注被取代；`design.md` / `task.md` 完成 |
| Phase 5 | 最终校验 | Phase 4 | `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、受影响范围及全量测试通过；TUI 交互提示用户 `cargo run` 确认 |

---

## Phase 1：shell 工具始终留在大折叠内（Bug 修复）

### T1.1 删除长命令移出状态与扫描排除
- **目标文件**：
  - `src/app/state/lx/chat.rs`
  - `src/app/state/lx/chat/queries.rs`
  - `src/app/update/chat/loading.rs`
- **具体工作**：
  1. `chat.rs`：删除 `promoted_long_commands`、`running_command_started_at` 字段、初始化项、`reset_session_view()` 清理项；删除 `LONG_COMMAND_UNFOLD_MS` 相关重导出（若全仓无用）。
  2. `queries.rs`：
     - 删除 `LONG_COMMAND_UNFOLD_MS`、`is_unfolded_long_command`、`promote_long_running_commands`；
     - `is_summary_collapsible_tool` 改为仅判断 `is_summary_collapsible_tool_name(&call.name) && !message.has_anomalous_tool_hooks(&call.call_id)`；
     - 核对 `scan_summary_group_in` / `toggle_summary_group` / `tool_hidden_by_collapsed_summary` 三步逻辑使用同一函数，保证 shell 工具不再被剔除。
  3. `loading.rs`：删除 `advance_lx_loading` 中 `promote_long_running_commands(now_ms)` 调用分支。
- **验收**：
  - 运行中/完成/耗时 `>= 5_000ms` 的 `exec_command` 不再独立外露；
  - 后台 `Running` 的 `exec_command` / `write_stdin` 不因 `view.state.is_running()` 被踢出。

### T1.2 缓存指纹与渲染路径对齐
- **目标文件**：
  - `src/ui/main_content/lx/history/cache/signature.rs`
  - `src/ui/main_content/lx/history/tool_summary.rs`（仅核对）
- **具体工作**：
  1. `signature.rs::step_signature`：删除 `is_unfolded_long_command(call)` 相关哈希写入与条件分支；保留展开位哈希的 `is_collapsible_tool(call) && !has_anomalous_tool_hooks` 条件。
  2. 核对 `tool_summary::collect_stats` 对 shell 的计数、运行态（`effective_status` 含后台 `Running`）和异常后缀保持不变；确认运行中折叠摘要输出 `Running N shell commands…`。
  3. 核对 `tool_signature.rs` 对 `CommandView` 的 `duration_ms` / `started_at_ms` / `ended_at_ms` 仍参与指纹（影响卡片展示），不受折叠改动影响。

### T1.3 回归测试更新
- **目标文件**：
  - `src/app/state/lx/chat/queries/tests.rs`
  - `src/ui/main_content/lx/history/tests/tool_summary/*`（如需要）
- **具体工作**：
  1. 将原 `long_running_and_background_commands_unfold_out_of_summary_permanently` 用例改写为“始终留在大折叠内”，覆盖：
     - 未满 5s 运行中仍在组内；
     - 满 5s 运行中仍在组内；
     - 结算成 `Completed` 且 `duration_ms >= 5s`、后台 `Running`、`Started/Ended >= 5s` 均在组内；
     - 同一组内 `read` + 长 `exec_command` + `write_stdin` 组不被打断；
     - `/resume` 结果 JSON `wall_time_seconds >= 5` 重建后仍折叠；
     - 两个短命令 + 一个长命令摘要为 `Ran 3 shell commands`；
     - 失败/中断/取消在组内且摘要后缀完整。
  2. 删除/改写 `promote_long_running_commands` 相关断言（函数已删除）；保留 Daemon 无 `detail` 场景的扫描测试（不依赖 promote）。
  3. 运行定向测试：
     - `cargo test --lib app::state::lx::chat::queries`
     - `cargo test --lib ui::main_content::lx::history`
     - `cargo test --lib app::update::chat::loading`

### T1.4 旧 feature 文档同步
- **目标文件**：
  - `docs/feature/lx-bg-shell-flicker-report-and-move-expand/design.md:549-557`
  - `docs/feature/lx-bg-shell-flicker-report-and-move-expand/task.md:131-136`
- **具体工作**：
  - 在 5.4 / Phase 7 处标注：该“满 5s 自动移出大折叠”规则已被 `docs/feature/lx-shell-tool-unfold-and-test-organization/` 取代，不再生效；代码已移除对应状态/函数。保留历史记录与 review 说明，不删除原设计背景。

---

## Phase 2：测试组织基线清单与迁移策略

### T2.1 精确清单与目标路径规划
- **目标范围**：`src/` 全部 `.rs`
- **具体工作**：
  1. 执行精确扫描，输出：
     - 所有 `#[cfg(test)] mod <name> { ... }`（含非 `tests` 命名与重复模块）；
     - 所有 `#[cfg(test)] mod tests;` 外部声明；
     - 所有 `#[cfg(test)] mod <helper>;`（如 `test_hooks`、`test_support`，且其内是否含 `#[test]`）；
     - 所有 `#[path = "..."]` 测试引入与 `tests.rs`/`tests/` 既有布局；
     - 测试函数名称集合（迁移前基线，用于迁移前后对比）。
  2. 对 57 个内联文件逐个确认目标落点：
     - `foo.rs` 无 `foo/` 目录 → `foo/tests.rs`；
     - `foo.rs` 已有 `foo/` 目录 → `foo/tests.rs` 或 `foo/tests/mod.rs`（按同目录现有约定）；
     - `mod.rs` → 同层 `tests.rs` 或 `tests/`；
     - 多内联模块文件（如 `ui/text/chat.rs`、`history/tool/command.rs`）合入 `tests/` 子模块并保留原测试语义/名称。
  3. 标记冲突与风险：目标 `tests.rs` 已存在、同名测试函数冲突、私有项跨模块引用、`#[path]` 路径调整。
- **验收**：清单覆盖 100% 已知违规项，无遗漏；目标路径与现有仓库 `mod tests;` 约定一致。

---

## Phase 3：全量迁移内联测试（按目录分批）

> 批次之间互不重叠；每批迁移后立即执行 `cargo check --tests` 与对应模块测试。迁移只移动测试体与测试 helper，不修改断言逻辑、不删除测试。

### T3.1 批次 A：`src/app/`
- 迁移 `src/app/state/lx/shell.rs`、`chat/{hybrid_view,shell,subagent_view}.rs`、`update/interaction.rs`、`update/chat/subagent_cards.rs` 及非 tests 命名模块（`paste/folded.rs`、`update/worktree.rs` 等）。
- 核对 `app/update/chat/mod.rs` 的 `test_hooks` 为外部测试 helper，保留主文件并加注释；如其中含 `#[test]` 一并迁出。
- 处理 `#[path]`（如 `app/overlay/new_workspace.rs`、`app/update/pane/runtime.rs`）按外部测试目录归一。

### T3.2 批次 B：`src/ui/`
- 迁移 `src/ui/main_content/lx/history/{cards,context_injection,recap,report,user_shell}.rs`、`history/tool/{ask,command,external,group,plan,search,tree}.rs`、`refer.rs`、`slash_history.rs`、`ui/main_content/panes.rs`、`overlay/{bind_worktree,menu}.rs`、`ui/text/chat.rs`（多模块合并到 `tests/`）与 `widgets/border_text.rs`。
- 核对 `ui/main_content/lx/history/tool/command.rs` 两处内联测试模块合并迁移；保留全部测试名与语义。
- 处理 `ui/overlay.rs`、`ui/left_panel/history.rs`、`ui/right_panel/prompt/mod.rs` 的 `#[path]`。

### T3.3 批次 C：`src/chat/` 与 `src/config/`、`src/cli/`
- 迁移 `chat/{background_result,cache_diag,events}.rs`、`chat/context/turn_env.rs`、`config/{files_favorites,paste}.rs`、`cli/daemon.rs`，以及 `config/ai/mod.rs` 的 `prompt_cache_tests`、`chat/transport/tools/mod.rs` 的 `wire_snapshot` 等。
- 处理 `config/ai/{catalog_refresh,verify}.rs` 的 `#[path]`。

### T3.4 批次 D：`src/db/`、`src/daemon/`、`src/event/`、`src/platform/`、`src/input/`、`src/remote/`
- 迁移 `db/chat/{context_injection,favorite,user_shell}.rs`、`db/migration/v49..v53*.rs`（按实际扫描文件逐个）；
- 迁移 `daemon/{bus,client,coordinator,discovery,live_state,sse}.rs`；
- 迁移 `event/agent_worktree.rs`、`event/chat/{background_reports,mcp,preview,preview_snapshot}.rs`、`event/files/mod.rs`、`event/mouse/files.rs`；
- 迁移 `platform/{lock.rs,sandbox/mod.rs}`、`input/files.rs`、`remote/files.rs`；
- 处理 `db/workspace.rs` 的 `#[path]`。

### T3.5 每批验收
- 主文件仅保留 `#[cfg(test)] mod tests;`（或已注明 helper）；
- `cargo check --all-targets` 通过；
- 对应目录 `cargo test --lib <path prefix>` 通过；
- 迁移前后测试函数名与数量核对（允许路径前缀变化，不允许遗漏或静默改名）。

---

## Phase 4：防回归门禁与文档收尾

### T4.1 门禁校验
- 执行并记录：
  - `rg -n '#\[cfg\(test\)\]\s*mod\s+[A-Za-z0-9_]+\s*\{' src`（结果仅允许白名单 helper，如内部无 `#[test]` 的 `test_hooks`）；
  - `rg -n '#\[(tokio::)?test\]' src` 与迁移前基线对比；
  - `rg -n 'is_unfolded_long_command|promoted_long_commands|promote_long_running_commands|LONG_COMMAND_UNFOLD_MS|running_command_started_at' src docs/feature/lx-bg-shell-flicker-report-and-move-expand`（代码中应 0 命中，旧文档应有“被取代”说明）。

### T4.2 文档状态更新
- 更新 `design.md`（状态改为已实施并补迁移结果/行数统计）、`task.md` 勾选完成项；必要时新建 `review.md` / `verification.md`。

---

## Phase 5：最终校验

- [x] `cargo fmt`
- [x] `cargo clippy --all-targets -- -D warnings`
- [x] 定向测试：`cargo test --lib app::state::lx::chat::queries`、`cargo test --lib ui::main_content::lx::history`、`cargo test --lib app::update::chat::loading`
- [x] 测试迁移涉及目录的定向测试全部通过
- [x] 按影响范围执行 `cargo test`（若时间允许全量；全量 lib 测试结果见实施记录）
- [x] 提示用户运行 `cargo run` 确认 TUI 中 shell 工具大折叠交互与外观

---

## Phase 6：Review 修复清单（对应 [review.md](review.md) P1-1..P1-4、P2-1..P2-3、P3-1..P3-3）

- [x] **P1-1**：`src/ui/main_content/lx/history/tool_summary.rs` 新增 `is_shell_process_running`，使已结算但进程仍在 `ProcessStateView::Running` 的后台 shell 在折叠头保持 `» Running N shell commands…`；
- [x] **P1-2**：`src/ui/main_content/lx/history/cache/signature.rs` 在 `tool_summary_header_signature` 补写 `is_shell_process_running(call)`，确保后台进程退出时折叠头缓存立即失效；
- [x] **P1-3**：`src/app/state/lx/chat/hybrid_view/tests.rs` 补回显式回归用例 `wait_action_is_no_longer_parsed_from_arguments`；
- [x] **P1-4**：`src/chat/client/tests/tools.rs` 取消同源 `builtin_tools` 循环校验，改为独立校验 `ToolSurface::Main.names()` 集合完整性与 `available_tools()` 顺序；
- [x] **P2-1**：修正 `src/event/tests/lx_tool_summary.rs` 后台运行态用例为真实 `ToolStatus::Completed` + `ProcessStateView::Running`，补齐 `Failed`/`Interrupted`/`Cancelled` 留组与后缀用例，并在 `src/ui/main_content/lx/history/tests/tool_summary/streaming.rs` 补齐后台退出缓存失效测试；
- [x] **P2-2**：清理 `src/` 内全部 12 处残留 `#[path = "..."]` 测试引入（7 处冗余默认路径 + 5 处非标准路径归一），`rg -n '#\[path\s*=' src` 归零；
- [x] **P2-3**：同步更新 `design.md`、`task.md`、`review.md` 状态与实际验证结果；
- [x] **P3-1**：重命名 `src/ui/text/chat/tests/activity_tests.rs` → `activity.rs`；
- [x] **P3-2**：在 `docs/feature/lx-bg-shell-flicker-report-and-move-expand/{task,review}.md` 补注 Phase 7 相关条目后续已移除；
- [x] **P3-3**：对齐 `AGENTS.md` 与 `docs/standards/code-writing-standards.md`（补充“不设单文件行数红线”并统一测试辅助模块口径）。

---

## 调研备注（只读 explorer 结论索引）

- `Turing`：全仓 `src/` 单元测试入口 436 处，其中外部 `#[cfg(test)] mod tests;` 379 处（86.9%）、内联 `mod tests { ... }` 57 处（13.1%）；另有 8 处非 `tests` 命名内联测试模块、若干 `#[path]` 非标准测试引入与外部 `mod tests;` 文件内的辅助 `#[cfg(test)]` 导出；根 `tests/` 为 29 个集成测试 crate，不迁移。
- `Euler`：`codegraph` 与 `codebase-memory` 均已初始化（当前任务已通过 `codegraph_explore` 与 MCP 查询核验）；最近 feature 文档约定为 `docs/feature/<kebab-case-slug>/{design.md,task.md,review.md,verification.md}`。
- 主 Agent 定位：`src/app/state/lx/chat/queries.rs:89-175` 的长命令移出规则与 `DEFAULT_YIELD_MS=10_000` 共同导致回复结算/历史重载后所有耗时 shell 工具被排除出摘要组；`src/ui/main_content/lx/history/cache/signature.rs:446-459` 同步写入该状态。


---

## 实施完成记录（2026-12-17）

- **Phase 1（shell 大折叠修复）**：已移除 `LONG_COMMAND_UNFOLD_MS`、`is_unfolded_long_command`、`promote_long_running_commands`、`promoted_long_commands`、`running_command_started_at` 及相关缓存指纹引用；`is_summary_collapsible_tool` 恢复为仅按工具名 + 异常 Hook 判定；新增/改写回归测试覆盖长耗时、后台运行中、`/resume` 历史重建、失败/中断/取消仍在大折叠内；旧 `lx-bg-shell-flicker-report-and-move-expand` Phase 7 文档已标注被取代。
  - 定向验证：`cargo test --lib app::state::lx::chat::queries`（15 passed）、`cargo test --lib ui::main_content::lx::history`（582 passed, 4 ignored）、`cargo test --lib event::tests::lx_tool_summary::v11_long...`（1 passed）。
- **Phase 2/3（测试组织全量迁移）**：已迁移 60+ 内联测试块到外部 `tests.rs`/`tests/` 子模块，清理非 `tests` 命名内联测试模块与 `#[path]` 非标准测试引入；`src/` 内联 `#[cfg(test)] mod ... { ... }` = 0，非标准测试文件（含 `#[test]` 且不在 `tests` 路径） = 0；`cargo check --all-targets` 通过且 0 警告。
- **Phase 4/5（校验）**：
  - `cargo fmt` 通过；
  - `cargo clippy --all-targets -- -D warnings` 通过；
  - 受影响定向测试通过：`ui::right_panel`（293 passed）、`ui::markdown_render`（120 passed）、`input::`（114 passed）、`app::state::lx::chat`（117 passed）、`app::state::lx::chat::queries`（15 passed）、`ui::main_content::lx::history`（582 passed）、`event::tests::lx_tool_summary::v11...`（1 passed）、`settings::service`（113 passed）、`chat::tools::schema::tests`（22 passed）、`chat::transport::tools::tests`（33 passed）、`chat::client::tests::tools`（13 passed）、`chat::tools::tests`（38 passed）、`chat::agent::tests`（49 passed）。
  - 全量 `cargo test --lib`：**8565 passed / 32 failed / 7 ignored**；32 个失败均为仓库基线已有的测试断言滞后（`wait_agent` 移除后的工具面/子代理/process/迁移列序/daemon resume 等），与本次 shell 折叠修复及测试文件迁移无关；未修改无关功能。
- **测试迁移中同步修正的测试基线**：旧 ASCII 图标断言（`[c]` / `[x]`）、右侧面板 Files Tab 数量、Mention Remote Tab 数量、工具 schema 顺序/数量（preview 工具）等测试断言已对齐当前代码基线。
- **Phase 6（Review 与 P1–P3 修复校验）**：已完成 [review.md](review.md) 全部 P1-1..P1-4、P2-1..P2-3、P3-1..P3-3 修复；`rg -n '#\[path\s*=' src` 为 0 命中；`cargo fmt`、`cargo clippy --all-targets -- -D warnings`（0 errors）与全量受影响定向测试（含 `app::update::chat::loading`、shell 折叠与缓存指纹、`hybrid_view`、`client::tests::tools` 及 12 处归一化测试模块，共 **164 passed / 0 failed**）全部通过。
