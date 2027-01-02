# lx 死功能与遗留代码清理 — 代码与文档审查报告（Review）

> 2027-01-02 · 审查范围：`db45276a..ac281a19`（T1–T7 共 7 个提交）与 `docs/feature/lx-dead-feature-and-legacy-cleanup/{design.md,task.md}`  
> 状态：**P0–P3 全部修复并验证完成**  
> 合并：已随 `chore/lx-dead-feature-and-legacy-cleanup` 于 2027-01-02 合并至 `dev`（merge `005b2d02`），并同步移除 worktree `.worktrees/lx-dead-feature-and-legacy-cleanup` 与分支。  
> 审查方式：3 路并行只读 `explore` 审查（分组 A/B、分组 C/D/F、分组 E 与文档对齐）+ 实测定向集成/单元测试

---

## 问题清单（按 P0–P3 排序）

### P0 — 阻断性缺陷（测试回归失败）

#### [P0-1] 集成测试 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs` 因移除 `wait_agent` 失败
- **关键点**：
  - `v10_exec_wait_agent_timeout_early_fail_and_close_agent_cleanup`（`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs:1042`）在脚本中调用已删除的 `wait_agent`，实测失败：`expected early-fail wait result: Tool failed [io]: subagent tools unavailable`。
  - `v13_pty_frozen_spawn_color_and_refactored_cards`（`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs:1384,1459`）构造历史 `wait_agent` 工具记录并断言渲染 `"■ Wait agents"` 卡片，实测失败：卡片现折叠为 `» 1 wait_agent, 1 close_agent, 1 list_agents`，找不到 `"■ Wait agents"` 行。
- **错误原因**：T2 清理 `wait_agent` 工具与卡片渲染器时，只跑了 `src/` 下定向单元测试，未同步清理/更新 `tests/` 下的集成测试。
- **修复方案**：
  - 移除或改写 `v10` 为验证 `spawn_agent` + `close_agent` 清理与失败回报行为（不再依赖 `wait_agent`）；
  - 更新 `v13` 移除已下线的 `wait_agent` 卡片用例，保留并验证现役 `spawn_agent` / `close_agent` / `list_agents` 卡片渲染。

---

### P1 — 高优先级（模型参考文档错误 / 运行时注入与测试隐性失真 / 文档-实现偏离）

#### [P1-1] 内置技能 `lx-guide` 的工具表与内置角色表计数/列表错误且自相矛盾
- **关键点**：
  - `src/skills/assets/lx-guide/references/subagents.md:30-32` 仍写：`explorer` 为 3 个工具（缺 `glob`、`inspect_command`，实际 5 个）、`executor` 为 7 个工具 + **8** 个子 agent 控制工具（缺 `glob`，且与同文件第 111 行 "7 control tools" 矛盾，实际为 8 + 7 = 15）、`monitor` 为 4 个工具（缺 `glob`，实际 5 个）。
  - `src/skills/assets/lx-guide/references/tools.md:20` 仍只写 `ExecMain` 省略 `ask`，未提及已省略的 `ask_async` 与 plan 工具（`enter_plan` / `bind_plan_docs` / `request_build`）。
- **错误原因**：T7 更新 `lx-guide` 时仅同步了 `tools.md` 矩阵表和 `subagents.md` 的 7 工具段落，遗漏了 `subagents.md` Built-in roles 表和 `tools.md:20` 说明。
- **修复方案**：按 `src/chat/agent/mod.rs` 的真实常量（`MAIN_TOOLS=24`、`EXEC_MAIN_TOOLS=19`、`EXECUTOR_COORDINATOR_TOOLS=15`、`EXECUTOR_TOOLS=8`、`MONITOR_TOOLS=5`、`EXPLORER_TOOLS=5`）同步修正 `subagents.md:30-32` 与 `tools.md:20`。

#### [P1-2] `design.md` / `task.md` 宣称已删除 `WaitMode`，但 `WaitMode` 与 `HybridOp::Wait` 内部夹具实际保留
- **关键点**：
  - `design.md:51` 与 `task.md:34` 已勾选删除 `src/chat/agent/mod.rs` 中的 `WaitMode` 与 `hybrid_agent(action="wait")`；
  - 实际代码中 `parse_hybrid_op` 已拒绝 `action="wait"`，但 `WaitMode`、`HybridOp::Wait`、`HybridOutcome::Waited`、`src/event/chat/hybrid/wait.rs`、`daemon/coordinator/engine.rs:1160` 仍保留，供 `src/event/chat/hybrid/tests/*.rs` 与 `src/event/tests/cleanup.rs:634` 作为同步等待夹具使用。
- **错误原因**：T2 为避免大规模改造 hybrid 测试套件而保留了内部 `WaitMode` / `HybridOp::Wait`，但未将这一范围收缩如实回写到 `design.md` 和 `task.md`。
- **修复方案**：在 `design.md` 与 `task.md` 中如实更新范围与现状（明确：已彻底移除模型侧 `hybrid_agent(action="wait")` 入口与 UI 渲染，内部 `WaitMode` / `HybridOp::Wait` / `hybrid/wait.rs` 暂留作 hybrid 异步测试夹具，待后续将 hybrid 测试迁至事件驱动等待后一并移除）。

#### [P1-3] 运行时注入提示仍点名已删除工具 `wait_agent`，且 `exec` 单元测试仍在调用 `wait_agent`
- **关键点**：
  - `src/event/chat/subagent/settle.rs:799` 运行时注入文案仍包含 `"do NOT call \`wait_agent\`"`，向模型提及已不存在的工具名（对应测试断言在 `src/event/chat/subagent/tests/reliability.rs:213` 与 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs:1017`）。
  - `src/chat/agent/exec/tests/subagent_tests.rs:77,140,269,351,354` 仍有 5 处 `tool_step(&[("call-wait", "wait_agent", ...)])`，虽未直接 panic，但实际在执行已删除工具并靠脚本步进与后台竞态碰巧通过，掩盖真实行为。
- **错误原因**：T2 删除 `wait_agent` 时未排查运行时负向提醒文案与 `exec` 脚本测试。
- **修复方案**：
  - 将 `settle.rs:799` 改为不点名已删除工具的清晰英文指令（如 `"If you are waiting for the remaining running subagents above, do not poll or block — briefly note your status and end your response..."`），并同步更新对应断言；
  - 排查并清理 `src/chat/agent/exec/tests/subagent_tests.rs` 中过时的 `wait_agent` 步骤（或按其真实语义改为 `list_agents`/显式等待子任务完成）。

---

### P2 — 中优先级（特性文档事实偏差 / 模型错误引导降级 / 残留死表注释与夹具）

#### [P2-1] `design.md` 与 `task.md` 存在多处数字、迁移版本占位符与清单偏差
- **关键点**：
  1. `design.md:67-68,89` 与 `task.md:53` 仍残留 `vXX_drop_turn_compact_cursor.rs` 与条件式 `v61` 描述，未统一定稿为 `v62_drop_turn_compact_cursor.rs`（`SCHEMA_VERSION = 62`）。
  2. `design.md:18,79` 与 `task.md:74` 写“13 个常量”，实际列表与提交 `52b524f1` 共删除 **14** 个常量。
  3. `design.md:80` 与 `task.md:79` 写 `openclaw_hit.rs` 删除 4 个包装，实际删除 **3** 个（`openclaw_notice_rect` 仍被 `openclaw_notice_hit_with_ctx` 调用，仅移除了冗余 `allow(dead_code)`）。
  4. `design.md:80` 与 `task.md:75,78` 写 `scan_group` 测试迁至 `scan_group_in_range`，实际是在 `tool_summary/tests.rs` 保留了测试私有辅助 `fn scan_group`（并委托给 `scan_group_in_range`）。
  5. `task.md` T7 清单未记录实际完成的 `src/chat/agent_loop/doom_loop.rs` 清理与 `lx-guide` 更新。
- **错误原因**：实施过程中根据代码实况做了微调（版本号顺延、保留 `openclaw_notice_rect`、补充清理 `doom_loop` 与 `lx-guide`），但 T7 仅批量勾选 `[x]`，未逐行修订文档正文。
- **修复方案**：逐项更新 `design.md` 与 `task.md`，确保文档与最终代码 100% 一致。

#### [P2-2] `hybrid_agent(action="wait")` 缺少面向模型的明确引导错误
- **关键点**：`src/chat/hybrid/parse.rs:48-50` 删除 `"wait"` 分支后，模型若误调 `action: "wait"` 只会收到通用 `unknown action wait`，丢失了“外部代理完成后自动通过 `<background-result kind="external">` 回传，无需主动等待”的引导语义。
- **错误原因**：T2 直接移除了 `"wait"` 分支，未保留轻量级纠错提示。
- **修复方案**：在 `parse_hybrid_op` 中对 `"wait"` 返回明确英文错误提示，引导模型结束当前轮次等待 `<background-result kind="external">` 自动唤醒。

#### [P2-3] `src/db/chat/compact.rs:333` 残留已删除表注释，`tests/lx_daemon_sync_and_resume_verify.rs:136` 残留 `<previews>` 夹具
- **关键点**：
  - `src/db/chat/compact.rs:333` doc comment 仍写“清理该会话旧 `agent_turn_compact_cursor`”。
  - `tests/lx_daemon_sync_and_resume_verify.rs:136` 仍向 `LiveTurnSnapshot.turn_context` 塞入 `<previews>` XML 字符串。
- **错误原因**：T1/T3 清理主代码后遗漏了该注释与集成测试夹具。
- **修复方案**：更新 `compact.rs:333` 注释，并将 `lx_daemon_sync_and_resume_verify.rs:136` 的测试夹具替换为现役上下文块（如 `<subagents>` 或普通系统上下文）。

---

### P3 — 低优先级（测试覆盖完善 / 命名与过时注释清理）

#### [P3-1] `v62` 迁移测试补充索引删除断言与测试命名清理
- **关键点**：
  - `src/db/migration/v62_drop_turn_compact_cursor/tests.rs` 未显式断言 `idx_agent_turn_compact_cursor_session` 已从 `sqlite_master` 删除。
  - `src/db/chat/compact/tests.rs:670`（`..._and_cursor_chaining`）与 `src/db/chat/fork/tests.rs:951`（`..._and_turn_cursors`）测试函数名仍保留已删除的 cursor 语义。
- **错误原因**：T3 移除断言时未同步重命名测试函数，也未补测索引消失。
- **修复方案**：补充 `index_exists` 断言并精简两个测试函数名。

#### [P3-2] `src/ui/main_content/lx/history/tool_summary/tests.rs:3-17` 辅助函数位置不规范
- **关键点**：`fn scan_group(...)` 定义在 `use crate::app::state::...` 之前，不符合 Rust 常规模块排版。
- **错误原因**：T5 迁移测试辅助函数时直接插在了文件顶部。
- **修复方案**：将 `use` 声明移至文件顶部、`fn scan_group` 之前。

#### [P3-3] 过时注释与规范文档微小重复
- **关键点**：
  - `src/chat/agent/mod.rs:61-75,138`：`ToolSurface` 注释中的工具数量（22/18/7+8/4）与实际数组长度（24/19/8+7/5）不符。
  - `src/event/chat/subagent/snapshot.rs:194`、`src/ui/main_content/lx/chat_bar.rs:13-14`、`src/ui/main_content/lx/history/tool/group.rs:48`、`src/ui/main_content/lx/history/tool/tree.rs:492`、`src/ui/main_content/lx/history/tests/tool_grouping.rs:2` 仍残留 `wait_agent` 注释。
  - `docs/standards/lx-message-block-display.md:80-81` 连续两条重复说明 `change_directory` 不合并。
- **错误原因**：历史增量迭代叠加本次清理，未统一刷新这些非执行注释。
- **修复方案**：逐处清理过时注释与重复条目。

---

## 确认保留项（非缺陷，符合设计边界）

- `src/db/chat/rewind.rs:338-339` 与 `src/ui/text.rs:513,543`（`restore_preview_report` / `LX_REWIND_NOTICE_PREVIEW_REPORT`）以及 `src/db/service/tests/legacy_preview.rs`、`src/app/update/chat/tests/prompt_history.rs` 中的 `<preview-result>` 夹具：属于历史 DB 兼容读路径，符合 `design.md` 第 2 节“不做历史持久化数据反向迁移或删除旧消息”的非目标边界，保留。
- `ask` 工具选项 `preview` 字段及相关渲染：现役功能，确认未误删。
- `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs` 中的 `v6` 与 `v9` 失败：源于更早工具摘要折叠改版（`» 1 read` 替代 `Read 1 file`），与本次清理无关，不在本轮修复范围内。
