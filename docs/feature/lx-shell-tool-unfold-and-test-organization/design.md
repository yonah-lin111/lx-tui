# lx-tui Rust 测试组织治理与 shell 工具大折叠修复设计

> 状态：**已实施完成并完成 Review 与全部 P1–P3 修复（见 [review.md](review.md)）**
> 关联任务清单：[task.md](task.md)
> 审查报告：[review.md](review.md)
> 目标目录：`docs/feature/lx-shell-tool-unfold-and-test-organization/`
> 取证基线：当前 `dev` 分支源码（`codegraph` + `codebase-memory-mcp` + 3 路只读 `explore` 核验）
> 数据库变更：**无**（不改 schema，不递增 `SCHEMA_VERSION`）

---

## 1. 背景与问题定义

本次任务包含两个独立问题，合并在同一 feature 目录下跟踪：

1. **Rust 测试位置不统一**：项目规范 `docs/standards/code-writing-standards.md:55` 明确要求“单元测试体与实现分离：主文件只保留 `#[cfg(test)] mod tests;` 声明，测试放同层 `tests.rs`（`mod.rs` 模块）或同名子目录 `tests.rs`（普通模块）”。当前仓库仍有内联 `#[cfg(test)] mod tests { ... }` 测试体，以及少量非 `tests` 命名的内联测试模块，造成主文件膨胀、实现与测试混杂。
2. **lx agent 回复后 shell 命令工具全部移出大折叠**：用户反馈回复结束后，所有 shell 命令工具都不再收敛在工具摘要大折叠中。当前存在一套“前台/后台长命令自动移出大折叠”逻辑（Phase 7 引入），在命令结算/回复完成/`/resume` 重载时把手动折叠、耗时 ≥ 5s、后台运行中的 shell 工具永久排除出摘要组，导致所有 shell 命令工具分散展示，破坏统一大折叠体验。

### 1.1 现状事实基线（代码核验）

**测试组织统计（按 `src/` 全量扫描）：**

| 类别 | 数量 | 说明 |
|---|---:|---|
| `#[cfg(test)] mod tests;` 外部声明 | 379（含本次复核口径 373 精确主流入口 + 其他命名） | 主流形态，占 ~86.9% |
| 内联 `#[cfg(test)] mod tests { ... }` | 57 | 违反规范第 55 条，需全量迁移 |
| 非 `tests` 命名的内联测试模块 | 8 处 | `insert_shift_tests`、`candidate_tests`、`prompt_cache_tests`、`wire_snapshot`、`line_bound_tests`、`stats_tests`、`web_search_label_tests`、`win_integration` 等 |
| `tests.rs` / `tests/` 测试文件本身 | 673 个含测试断言的文件 | 属于外部测试载体，不属于违反项 |
| 根 `tests/` 集成测试 | 29 个顶层测试 crate + `common/`、`fixtures/`、`web_assets/` | 保留为集成测试，不迁移进 `src` |

**测试组织典型样例：**

- 外部声明：`src/app/prompt.rs` → `src/app/prompt/tests.rs`；`src/detect/mod.rs` → `src/detect/tests.rs`；`src/files.rs` → `src/files/tests.rs`。
- 同名子目录：`src/chat/context/tests/mod.rs`、`src/chat/agent/exec/tests/mod.rs`、`src/cli/tests/mod.rs`、`src/event/chat/tests/mod.rs`。
- `tests.rs` + `tests/` 并存：`src/event/tests.rs` + `src/event/tests/`；`src/ui/main_content/lx/history/tests.rs` + 同目录子模块。

**shell 工具移出大折叠相关事实：**

- 大折叠分类唯一来源：`src/app/state/lx/chat/queries.rs:19-39` `is_summary_collapsible_tool_name`。`exec_command` / `write_stdin` 默认纳入折叠。
- 折叠扫描：`src/app/state/lx/chat/queries.rs:210-314` `LxChat::scan_summary_group_in`；按 `is_summary_collapsible_tool` 判断，将被排除的工具从组内剔除并截断组。
- 当前额外排除规则：`src/app/state/lx/chat/queries.rs:89-175`：
  - `LONG_COMMAND_UNFOLD_MS = 5_000`；
  - `promoted_long_commands: BTreeSet<String>`；
  - `running_command_started_at: BTreeMap<String, i64>`；
  - `is_unfolded_long_command(call)`：任一条件成立即永久移出折叠组：
    1. `call_id` 在 `promoted_long_commands` 中（粘性，不折回）；
    2. `CommandView.duration_ms >= 5_000`；
    3. `ended_at_ms - started_at_ms >= 5_000`；
    4. `view.state.is_running()` 且 `call.status` 已终态（后台运行中 `exec_command`）。
  - `promote_long_running_commands(now_ms)`：在 `src/app/update/chat/loading.rs:262` 流式 tick 每帧巡检，运行满 5s 即写入 `promoted_long_commands`。
- 结算路径：
  - `src/app/state/lx/chat/tool_view.rs:456-472`：`from_process` 把 `ProcessResult.wall_time_ms` 写进 `CommandView.duration_ms`。
  - `src/app/state/lx/chat/tool_view.rs:522-551`：历史重载从结果 JSON `wall_time_seconds` 还原 `duration_ms`。
  - `src/app/update/chat/process.rs:27-77`：`settle_tool_detail` 写入结算后的类型化详情；`apply_process_output` / `apply_process_exit` / `apply_process_snapshot` 更新运行态/终态。
  - `src/app/update/chat/mod.rs:834-963`：`on_stream_finished` 收尾消息并置 `complete`；`src/app/update/chat/view.rs:124-159`：`/resume` 历史视图重建，用同一 `from_result_json` 还原。
  - **关键放大机制**：`exec_command` 默认等待窗口 `DEFAULT_YIELD_MS = 10_000`（`src/chat/process/manager/types.rs:111`），而移出阈值只有 5s；因此任何跑满或超过 5s 的前台 shell 命令结算后 `duration_ms >= 5_000`，连回复完成后的历史重建都会触发 `is_unfolded_long_command == true`，导致“所有 shell 命令工具都移出大折叠”。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 问题 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | 测试组织治理范围 | **迁移范围** | **本次全量迁移全部 57 个内联测试文件 + 8 个非 `tests` 命名内联测试模块 + 混用点（`#[path]`、内联辅助模块等）** | 主文件只保留 `#[cfg(test)] mod tests;` 或必要的 `#[cfg(test)]` 辅助导出；测试体放同层 `tests.rs` 或同名子目录 `tests/`；不得移动根 `tests/` 集成测试；不改变测试语义、不减少覆盖 |
| Q2 | 测试组织治理范围 | **规范判定基准** | **以 `docs/standards/code-writing-standards.md:55` 为唯一口径**；外部 `mod tests;` 后仅允许声明与 `#[cfg(test)]` 测试 polyfill/helper；禁止主文件内联 `#[cfg(test)] mod tests { ... }` | 迁移后新增机械校验/清单，防止后续回退 |
| Q3 | shell 大折叠修复 | **折叠语义** | **方案 1：取消“耗时 ≥ 5s / 后台运行中永久移出大折叠”规则；所有 shell 命令工具（`exec_command` / `write_stdin`）始终留在大折叠内** | 运行中折叠态显示 `» Running N shell commands…`；详情通过展开卡片或 TaskPage 查看；不得因回复结束、命令结算或重载而移出 |
| Q4 | shell 大折叠修复 | **`/resume` 历史重载** | **按新规则折回大折叠** | `/resume` 重载的历史记录不得再按 `duration_ms >= 5s` / `ended-start >= 5s` 排除；`promoted_long_commands` 与 `running_command_started_at` 内存态不再参与折叠判定 |
| Q5 | shell 大折叠修复 | **后台运行中 `exec_command`** | **留在折叠内，以 `» Running N shell commands…` 表示；不单独外露** | `view.state.is_running()` 或 `call.status` 运行中均由摘要组 `summary_shell_label(..., running=true)` 驱动；卡片点击、TaskPage 入口保持不变 |
| Q6 | shell 大折叠修复 | **异常态与失败后缀** | **失败/中断/取消仍留在折叠组内，保留 `· N failed` / `· N interrupted` / `· N cancelled` 异常后缀** | 不隐藏异常计数；不得为异常态把 shell 工具踢出组 |
| Q7 | 实施与验证边界 | **改动性质** | **仅改 `lx` 折叠判定、缓存指纹与测试组织；不改 DB、不改协议/模型提示词、不改工具 schema** | `app/` 保持纯状态更新、`ui/` 只读渲染边界；不新增依赖 |

---

## 3. 详细技术设计

### 3.1 Bug 修复：shell 命令工具始终留在大折叠内

#### 3.1.1 根因拆解

1. **主根因：`is_summary_collapsible_tool` 对长耗时/后台命令额外排除**
   - `src/app/state/lx/chat/queries.rs:171-175`：
     ```rust
     fn is_summary_collapsible_tool(&self, message: &ChatMessageView, call: &ToolCallView) -> bool {
         is_summary_collapsible_tool_name(&call.name)
             && !message.has_anomalous_tool_hooks(&call.call_id)
             && !self.is_unfolded_long_command(call)
     }
     ```
   - `is_unfolded_long_command` 的 4 条分支会把 shell 从 `scan_summary_group_in` 的组内吸收逻辑中剔除；`scan_summary_group_in` 遇到被排除的工具会提前 `break`，导致前一摘要组截断、该工具独立成卡、后续工具再成新组。
2. **触发时机：回复后完成结算/视图重建**
   - 工具执行过程中，前台 `exec_command` 默认等待 `yield_time_ms = 10_000`；超过 5s 的命令在 `FinishTool` 结算后 `CommandView.duration_ms = wall_time_ms`（来自 `ProcessResult.wall_time_ms`）≥ 5_000。
   - `on_stream_finished` 把 assistant 消息置 `complete` 后，`view_message_of` / `settle_tool_detail` / 历史重载都会按同一 `is_summary_collapsible_tool` 重扫；`is_unfolded_long_command` 返回 `true`，所以用户看到“回复后所有 shell 命令工具都移出大折叠”。
   - `promote_long_running_commands` 还会在流式 tick 中把运行满 5s 的 `call_id` 粘性写入 `promoted_long_commands`，即使命令随后结束也不会折回。
3. **放大因素：`is_unfolded_long_command` 包含 `view.state.is_running() && call.status 已终态`**
   - 后台运行中的 `exec_command` 在工具结算后仍保持 `state = Running`（默认前台超时转后台或显式 `background: true`），会直接命中第 4 条分支，永久独立展示。
4. **缓存指纹联动**
   - `src/ui/main_content/lx/history/cache/signature.rs:446-459` 将 `is_unfolded_long_command(call)` 写入 step 指纹与展开位哈希条件。修复后需同步删除/简化，保证 shell 工具移出逻辑消失后缓存指纹与实际布局一致。

#### 3.1.2 核心改造设计

1. **移除“长命令移出大折叠”状态与函数**
   - `src/app/state/lx/chat.rs`：
     - 删除 `promoted_long_commands: BTreeSet<String>`、`running_command_started_at: BTreeMap<String, i64>` 字段、初始化、`reset_session_view` 清理；
     - 删除 `LONG_COMMAND_UNFOLD_MS` 的 `pub use` 导出（若仅用于该特性；保留前先全仓检索）。
   - `src/app/state/lx/chat/queries.rs`：
     - 删除 `LONG_COMMAND_UNFOLD_MS`、`is_unfolded_long_command`、`promote_long_running_commands`；
     - `is_summary_collapsible_tool` 退化为：
       ```rust
       fn is_summary_collapsible_tool(&self, message: &ChatMessageView, call: &ToolCallView) -> bool {
           is_summary_collapsible_tool_name(&call.name)
               && !message.has_anomalous_tool_hooks(&call.call_id)
       }
       ```
     - `exec_command` / `write_stdin` 继续由 `is_summary_collapsible_tool_name` 纳入；`scan_summary_group_in` / `toggle_summary_group` / `tool_hidden_by_collapsed_summary` 自动恢复统一折叠组。
   - `src/app/update/chat/loading.rs`：
     - 删除 `if target.lx.chat.promote_long_running_commands(now_ms) { advanced = true; }` 调用。
2. **统一后台运行中与异常的摘要语义**
   - `src/ui/main_content/lx/history/tool_summary.rs`：
     - `collect_stats` 继续把所有 `exec_command` / `write_stdin` 计入 `shell_count`；
     - `effective_status(call)` 严格遵守「已完成工具颜色冻结」不变量，只返回 `call.status`；因此新增纯函数 `is_shell_process_running(call)` 检查 `ToolDetailView::Command(v)` / `ToolDetailView::Interaction(v)` 的 `v.state.is_running()`，在 `collect_stats` 中以 `is_running || is_shell_process_running(call)` 驱动 `stats.shell_running`，确保后台已结算但仍在运行的 shell 工具摘要正文保持 `» Running N shell commands…`；
     - 异常计数继续统计 `Failed / Interrupted / Cancelled`，输出 `· N failed` / `· N interrupted` / `· N cancelled`。
   - **不修改** `effective_status` 的“非零退出不算失败 / 后台超时不回写已结算卡片”语义；仅确保它们留在折叠组内。
3. **缓存指纹对齐**
   - `src/ui/main_content/lx/history/cache/signature.rs`：
     - `step_signature` 删除 `is_unfolded_long_command(call)` 哈希写入与条件分支，仅保留 `is_collapsible_tool(call) && !message.has_anomalous_tool_hooks(&call.call_id)` 写入 `summary_is_expanded`；
     - `tool_summary_header_signature` 补写 `hash.write_u8(u8::from(tool_summary::is_shell_process_running(call)))`，确保后台 shell 从 `ProcessStateView::Running` 退出为终态时缓存立即失效，摘要头由 `Running ...…` 刷新为 `Ran ...`；
   - `src/ui/main_content/lx/history/cache/tool_signature.rs`：`CommandView` 指纹仍保留 `state/started_at_ms/ended_at_ms/duration_ms`（影响卡片显示），无需改动；确认没有其他 `is_unfolded_long_command` 引用。
4. **测试与文档同步**
   - 修改 `src/app/state/lx/chat/queries/tests.rs`：原来验证“满 5s 移出、后台运行独立、`/resume` 耗时长独立”用例改为断言这些命令仍留在同一大折叠组；新增回归覆盖：
     - `exec_command` 运行中/结算后耗时 ≥ 5s -> 摘要组仍包含；
     - 消费结果完成（`complete`）后组不打断；
     - 两个短 shell + 一个耗时 ≥ 5s shell 仍是一组，摘要为 `Ran 3 shell commands`；
     - 后台 `Running` 的 `exec_command` 与 `write_stdin` 显示 `Running N shell commands…` 且仍在组内；
     - `/resume` 结果 JSON 中 `wall_time_seconds >= 5` 仍折叠；
     - 失败/中断/取消保留后缀且不裂组。
   - 更新 `docs/feature/lx-bg-shell-flicker-report-and-move-expand/design.md` 5.4 / `task.md` Phase 7 状态说明：标记原“满 5s 自动移出大折叠”规则已被本任务取代（不再生效），避免文档与代码冲突。
   - 相关 `src/ui/main_content/lx/history/tests/tool_summary/*` 补充或调整断言，确保 UI 渲染层面验证摘要头与点击面。
5. **不变量清单**
   - 任意连续可折叠工具段（含 `exec_command` / `write_stdin`）内，只要没有被异常 Hook、`edit`/`write` 等不可折叠步骤打断，就属于同一摘要组；
   - `exec_command` / `write_stdin` 的 `duration_ms`、`wall_time_seconds`、`started_at_ms`、`ended_at_ms` 不影响 `is_summary_collapsible_tool`；
   - 摘要组稳定性、锚点 `call_id`、展开态 `detail_expanded` 槽位、点击命中区间保持不变。

### 3.2 测试组织统一：全量迁移外部单元测试

#### 3.2.1 判定规则

- `docs/standards/code-writing-standards.md:55` 为唯一来源：
  - 单元测试体与实现分离；
  - 主文件只保留 `#[cfg(test)] mod tests;`；
  - 测试放同层 `tests.rs`（`mod.rs` 模块）或同名子目录 `tests.rs`（普通模块，如 `src/app/state.rs` → `src/app/state/tests.rs`）；
  - 集成测试放根 `tests/`。
- 迁移目标形态：
  - 普通模块 `foo.rs` → `src/path/foo.rs` 仅 `#[cfg(test)] mod tests;`，测试体迁到 `src/path/foo/tests.rs`；或当 `foo/` 目录已存在时放 `src/path/foo/tests.rs`（与现有 `src/ui/main_content/lx/history.rs` → `history/tests.rs` 一致）。
  - `mod.rs` 模块 → 主文件保留 `#[cfg(test)] mod tests;`，测试体迁到同层 `tests.rs` 或 `tests/mod.rs`（优先与同目录现有约定一致：已有 `tests/` 目录则放 `tests/mod.rs` + 子文件；否则同层 `tests.rs`）。
  - 非 `tests` 命名内联测试模块：统一改名为 `#[cfg(test)] mod tests;` 并迁入外部 `tests.rs`；若同一主文件存在多个内联测试模块（如 `ui/text/chat.rs` 的 `tests` + `stats_tests` + `web_search_label_tests` + `activity_tests`），合并到同层/子目录 `tests/` 的多子模块中，并保留原有测试名/section 语义。
  - `#[path = "..."]` 引入的非标准测试文件：可保留 `#[path]` 仅当其文件位于外部测试目录且符合“外部测试体”约定；若属于主文件旁的自定义命名测试文件，迁入同层 `tests.rs` 或 `tests/` 子模块并去掉 `#[path]`（具体以最小迁移、减少重命名为原则，避免引入行为变化）。
- **允许保留在主文件的 `#[cfg(test)]` 项**（不属于内联测试体）：
  - `#[cfg(test)] mod tests;`
  - `#[cfg(test)]` 测试辅助导出/常量/函数（如 `ui/mod.rs` 的 `test_support`、`chat/tools/mod.rs` 的 `test_support` 声明、`app/update/chat/mod.rs` 的 `test_hooks` 工厂、`#[cfg(test)] pub(crate)` 纯函数入口等）。
  - 但这些辅助项应保持最小化，不把断言型 `#[test]`/`#[tokio::test]` 放回主文件。

#### 3.2.2 迁移范围清单（来自只读扫描）

**A. 57 个完全内联测试文件（需迁出）：**

- `src/app/state/lx/shell.rs`、`src/app/state/lx/chat/{hybrid_view.rs, shell.rs, subagent_view.rs}`；
- `src/app/update/{interaction.rs, chat/subagent_cards.rs}`；
- `src/chat/{background_result.rs, cache_diag.rs, events.rs}`、`src/chat/context/turn_env.rs`；
- `src/cli/daemon.rs`；
- `src/config/{files_favorites.rs, paste.rs}`；
- `src/daemon/{bus.rs, client.rs, coordinator.rs, discovery.rs, live_state.rs, sse.rs}`；
- `src/db/chat/{context_injection.rs, favorite.rs, user_shell.rs}`、`src/db/migration/v49*.rs` 至 `v53*.rs`（逐个文件核验迁移模块测试体）；
- `src/event/agent_worktree.rs`、`src/event/chat/{background_reports.rs, mcp.rs, preview.rs, preview_snapshot.rs}`、`src/event/files/mod.rs`、`src/event/mouse/files.rs`；
- `src/input/files.rs`；
- `src/platform/{lock.rs, sandbox/mod.rs}`；
- `src/remote/files.rs`；
- `src/ui/main_content/lx/{history/{cards.rs, context_injection.rs, recap.rs, report.rs, user_shell.rs}, history/tool/{ask.rs, command.rs, external.rs, group.rs, plan.rs, search.rs, tree.rs}, refer.rs, slash_history.rs}`、`src/ui/main_content/panes.rs`；
- `src/ui/overlay/{bind_worktree.rs, menu.rs}`；
- `src/ui/text/chat.rs`；
- `src/ui/widgets/border_text.rs`。

> 注：上述列表来自对全仓 `#[cfg(test)] mod ... {` 的扫描；实施时先执行脚本式清单核对（包括每个文件的 `wc -l`、模块路径、是否已有 `tests.rs`/`tests/` 冲突），以实际扫描为准，不遗漏不多改。

**B. 8 类非 `tests` 命名内联测试模块 / 混用点：**

- `src/app/paste/folded.rs`：`insert_shift_tests`；
- `src/app/update/worktree.rs`：`candidate_tests`；
- `src/config/ai/mod.rs`：`prompt_cache_tests`；
- `src/chat/transport/tools/mod.rs`：`wire_snapshot`；
- `src/app/update/chat/mod.rs`：`test_hooks`（`#[cfg(test)] mod test_hooks` 为供外部测试使用的 helper，不承载 `#[test]` 时应保留并注释说明用途）；
- `src/ui/text/chat.rs`：`tests` / `stats_tests` / `web_search_label_tests` / `activity_tests`；
- `src/ui/main_content/lx/history/tool/command.rs`：两处内联测试模块（文件内 `mod tests` 重复/内联辅助）；
- `src/ui/overlay.rs`、`src/app/update/agent_worktree.rs`、`src/app/overlay/new_workspace.rs`、`src/db/workspace.rs`、`src/ui/left_panel/history.rs`、`src/ui/right_panel/prompt/mod.rs`、`src/config/ai/{catalog_refresh.rs, verify.rs}`、`src/app/update/pane/runtime.rs`、`src/settings/service/models/tests.rs` 中的 `#[path = "..."]` 非标准测试引入，逐个核验后归一为 `tests.rs` / `tests/` 子模块。

**C. 迁移后的目录约定：**

- 单文件模块（`foo.rs`）：
  - 若已存在 `foo/` 目录：新增 `foo/tests.rs`（或按现有子目录结构放 `foo/tests/`）；
  - 否则：新增 `foo/` 目录与 `foo/tests.rs`，主文件保留 `#[cfg(test)] mod tests;`。
- `mod.rs` 模块：同层已有 `tests.rs` 或 `tests/` 时沿用；否则在 `mod.rs` 旁新增 `tests.rs` / `tests/`，不放回 `mod.rs`。
- 迁移时不改变任何 `#[test]` 函数名、断言、测试组合；仅移动代码位置、把 `use super::*;`/测试本地 `use` 与所需 helper 一起带走；如迁移导致私有字段访问变化，优先通过同模块子树可见性（子模块 `tests` 可访问父模块私有项）解决，不扩大生产 API 可见性。
- 严禁在 `kernel`/基础模块产生循环依赖或引入测试专用生产分支。

#### 3.2.3 机械校验与防回归

新增一个小型校验脚本/测试（二选一，优先最小改动方案）：
- 方案 A：在 `src/` 的测试规范门禁测试中（或现有开发脚本 `scripts/`）扫描 `#[cfg(test)] mod tests {` 与内联 `#[test]`；若存在则失败并输出路径：行号；
- 方案 B：纯文档规则 + 本次全量迁移后手动 `rg` 门禁（`rg -n '#\[cfg\(test\)\]\s*mod\s+\w+\s*\{' src` 必须为空，排除明确允许的 `test_hooks` 等 helper 模块）。
推荐采用**方案 B 为主、如需长期门禁再加方案 A**，避免为一次迁移引入额外测试框架/构建步骤；实施验证命令必须包含 `rg` 校验且输出为 0 命中（或仅白名单 helper）。

---

## 4. 模块影响面与实施结果

| 文件路径 | 实施后状态 | 职责 |
|---|---|---|
| `src/app/state/lx/chat/queries.rs` | 466 行（-86） | 删除长命令移出逻辑，恢复统一折叠判定 |
| `src/app/state/lx/chat/queries/tests.rs` | 981 行 | 原 5s/后台/`/resume` 用例改为“始终入组”，补齐回归覆盖 |
| `src/app/state/lx/chat.rs` | 797 行（-9） | 删除 `promoted_long_commands` / `running_command_started_at` 字段与导出 |
| `src/app/update/chat/loading.rs` | 333 行（-3） | 删除 `promote_long_running_commands` tick 调用 |
| `src/ui/main_content/lx/history/tool_summary.rs` | 新增 `is_shell_process_running` | 后台运行中 shell 保持 `Running N shell commands…` 摘要 |
| `src/ui/main_content/lx/history/cache/signature.rs` | 703 行 | 移除 `is_unfolded_long_command`，补齐 `tool_summary_header_signature` 进程运行态哈希 |
| `docs/feature/lx-bg-shell-flicker-report-and-move-expand/{design,task,review}.md` | 已同步 | 标记 Phase 7 规则已被本任务取代 |
| 60+ 内联测试主文件与 12 处 `#[path]` 引入 | 全部归一 | 主文件只保留 `#[cfg(test)] mod tests;`（白名单 `test_hooks` 除外），`#[path = "..."]` 归零 |

> 注：项目已取消单文件 1000 行红线约束（见 `AGENTS.md` 与 `docs/standards/code-writing-standards.md`），模块仅按职责边界组织，不再以单文件行数作为拆分依据。

---

## 5. 验证与测试计划

### 5.1 shell 折叠定向验证

1. `cargo test --lib app::state::lx::chat::queries`：
   - 运行中/完成/耗时 ≥ 5s 的 `exec_command` 均在摘要组内；
   - 后台 `Running` 的 `exec_command` / `write_stdin` 留在组内，摘要含 `Running N shell commands…`；
   - 回复完成（消息 `complete`）后组不裂开；
   - `/resume` 历史重建中 `wall_time_seconds >= 5` 命令仍折叠；
   - 失败/中断/取消后缀保留且组不打断。
2. `cargo test --lib ui::main_content::lx::history`：
   - 大折叠头渲染文案、展开/收起、点击宽度命中、缓存指纹重建无回归；
   - 多视图（主历史/子 agent/BTW）一致。
3. `cargo test --lib app::update::chat::loading`：确认删除 tick 调用后流式 loading 与缓存无回归。

### 5.2 测试组织迁移验证

1. 迁移前全量清单核对：记录 57 + 8 的精确路径与行号；
2. 迁移后门禁：
   - `rg -n '#\[cfg\(test\)\]\s*mod\s+[A-Za-z0-9_]+\s*\{' src`：除明确保留的 helper 模块（如 `test_hooks`，且内部无 `#[test]`）外应 0 命中；
   - 全仓 `rg -n '#\[(tokio::)?test\]' src`：按迁移后的模块路径确认无遗失；
   - 对照迁移前测试函数名集合，确认迁移前后测试函数数量与名称一致（允许对有重复命名的模块做路径前缀区分）；
3. 定向编译/测试分布：
   - 每个迁移批次执行对应 crate 的 `cargo test --lib <module path>` 或 `cargo check --all-targets`；
   - 最终执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（按影响范围优先；若全量耗时允许则执行全量）。

### 5.3 风险与回滚

- **测试迁移风险**：私有项可见性、`#[cfg(test)]` helper 引用路径、`#[path]` 相对路径、同名测试模块冲突；
  - 处置：分批迁移（按 `app` / `ui` / `chat` / `db` / `event` / `daemon` / 其他目录），每批立即 `cargo check --tests` + 对应模块测试；只移动不改测试逻辑，迁移前后对比测试名称集合。
- **折叠语义风险**：取消 5s 自动移出后，长时间命令运行中只显示单行摘要，用户可能看不到实时输出；
  - 处置：折叠态保留 `» Running N shell commands…`，点击展开可见命令卡片与 `open task panel · live output` 入口，TUI 交互由用户 `cargo run` 确认。
- **缓存指纹风险**：移除 `is_unfolded_long_command` 后若遗漏其他引用会导致编译失败；由 `cargo clippy --all-targets -- -D warnings` 与全仓 `rg` 兜底。
- **文档不同步风险**：旧 feature 文档仍描述“满 5s 自动移出”；需在旧 `design.md` / `task.md` 标注被本次取代，避免后续误实现。
