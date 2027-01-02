# 已下线功能与死代码全量清理设计（A–F）

> 2027-01-02 · 第一版 · **已完成实施（T1–T7）、Review 修复并合并至 `dev`（`005b2d02`）**  
> 配套：[task.md](./task.md) · [review.md](./review.md) · 行号为调研时的定位提示，实施时以符号为准。

## 1. 目标与清理原则

本特性用于一次性彻底清理仓库中**已从生产能力移除但仍残留实现、UI、协议、提示词与死表的代码**，降低维护噪音并消除误导模型的过时工具引用。

### 1.1 已确认的决策

| 编号 | 清理分组 | 结论与边界 |
| --- | --- | --- |
| **A** | `preview` 工具与 `<previews>` 注入 | **彻底移除，不做旧历史兼容**。保留 `ask` 工具选项的 `preview` 草图字段（现役功能，与已下线的 `preview` 工具无关） |
| **B** | `wait_agent` 与 `hybrid_agent(action="wait")` | **彻底移除 `wait_agent` 与模型侧 `hybrid_agent(action="wait")` 入口/UI**。同步清理模型提示词、运行时注入文案与工具输出中残留的 `wait_agent` 引用，并收口受影响单测与集成测试；内部 `WaitMode` / `HybridOp::Wait` / `hybrid/wait.rs` 暂留作 hybrid 异步测试夹具（外部解析已拒绝） |
| **C** | `agent_turn_compact_cursor` 死表 | 生产代码只写删不读（`load_turn_compact_cursor` 仅测试调用）。通过 `v62` 增量数据库迁移 `DROP TABLE IF EXISTS agent_turn_compact_cursor`，移除全部读写删代码 |
| **D** | `src/event/` 与 `src/app/` 零调用遗留函数 | 删除全部 7 处靠 `#[allow(dead_code)]` 压着的过时包装与零调用函数 |
| **E** | `src/ui/` 死常量与旧包装 | 删除 `src/ui/text/agent.rs` 中 14 个零生产调用常量及 `src/ui/` 中 6 处被新版替代的 `#[allow(dead_code)]` 包装 |
| **F** | `src/db/` 与 `src/daemon/` 重复/过时包装 | 删除 `db::service::chat` 重复/无调用 rewind 转发与 `daemon/coordinator.rs` 被 `_with_*` 替代的旧版 `begin_run` / `settle_run` 等 |

### 1.2 明确不动的现役能力（防止误删）

- `ask` 工具选项中的 `preview` 字段（`src/chat/tools/ask.rs`、`schema.rs:1186`、`lx-guide/references/tools.md`）——现役功能。
- `LEGACY_UPDATE_PLAN_TOOL`（`"update_plan"`，`src/chat/tools/mod.rs:212`）——Hook matcher 与历史计划兼容项，不在本次清理范围。
- 右侧 5 个 Tab、左侧 Agents/History、全部 23 个 Overlay、全部 26 个 SlashCommand、全部 14 个 `config` 子模块、`Context injected` 的 `Subagent` / `External` / `Code review`——均核验为生产在役。

---

## 2. 分组设计详述

### 2.1 分组 A：彻底移除 `preview` 工具与 `<previews>` 注入

1. **历史卡片与注入解析**
   - `src/ui/main_content/lx/history/context_injection.rs`：删除 `("previews", "Preview")` 分支、`is_user_visible_section` 与 `line_event_key` 中的 `"previews"` / `"Preview"` 逻辑及对应文档注释。
   - `src/ui/main_content/lx/history/system_event.rs`：从 `is_protocol_xml_tag_line` 白名单移除 `"previews"`。
   - `src/db/chat/context_injection.rs`：从独立注入合并逻辑移除 `"previews"` 标签检查与合并项（仅保留 `subagents`、`external_agents`、`reviews`）。
2. **`preview` 工具渲染器与分发**
   - 删除整文件 `src/ui/main_content/lx/history/tool/preview.rs`。
   - 从 `src/ui/main_content/lx/history/tool.rs`、`tool/group.rs`、`tool/header.rs`、`report.rs` 中移除 `call.name == "preview"` 与 `VERB_TOOL_PREVIEW` 分发。
   - 若 `VERB_TOOL_PREVIEW` 等文案常量在 `src/ui/text/` 中不再有生产引用，一并删除。
3. **Daemon 废弃 HTTP 路由**
   - `src/daemon/server/routes.rs`（约 L234）：移除返回 `410 Gone` 的废弃 `preview` 路由及其处理函数（确认 `src/daemon/client.rs` 无调用）。
4. **测试同步**
   - 删除/改写 `context_injection/tests.rs`、`db/chat/context_injection/tests.rs`、`chat/context/turn_env/tests.rs`、`tool_summary/tests.rs` 中仅用于测试 `<previews>` 或 `"preview"` 工具的夹具（保留 `turn_env` 对 `<runtime_context>` 增量/清空机制本身的测试，改用现役 `<subagents>` 夹具）。

### 2.2 分组 B：彻底移除 `wait_agent` 与 `hybrid_agent(action="wait")`

1. **执行与事件链路**
   - 删除整文件 `src/event/chat/subagent/wait.rs` 及其在 `subagent/mod.rs` 的模块声明与 `SubagentOp::Wait` 分发。
   - 删除 `AppEvent::SubagentWaitReady`（`src/event/app_event.rs`）及其主事件循环匹配分支。
   - `src/chat/agent/parse.rs` 与 `src/chat/agent/mod.rs`：移除 `SubagentOp::Wait` 与 `"wait_agent"` 解析分支（`WaitMode` 仍被 hybrid 内部测试夹具引用，暂留待后续 hybrid 测试重构一并移除）。
   - `src/chat/hybrid/parse.rs`：移除 `action == "wait"` 的执行解析分支，对误调 `"wait"` 返回明确英文引导错误（告知外部代理自动通过 `<background-result kind="external">` 回传，无需主动等待）。
   - `src/event/chat/subagent/tools.rs` 与 `src/event/chat/tool_calls.rs`：从 `is_mutating_tool` 移除 `"wait_agent"`。
2. **修正误导模型的提示词与工具输出**
   - `src/event/chat/subagent/snapshot.rs`（约 L359、L406）与 `src/chat/tools/output/subagent.rs`（约 L116、L122）：删除或改写对 `wait_agent` 的引用，确保模型看到的 `<subagent_reference>` 与工具返回只引导使用现役自动 `<background-result kind="subagent">` / `list_agents` / `send_input` / `close_agent`。
3. **状态视图与 UI 渲染**
   - `src/app/state/lx/agent.rs`、`src/app/state/lx/chat/tool_view.rs`、`src/app/state/lx/chat/subagent_view.rs`、`src/app/update/chat/subagent_cards.rs`：移除 `wait_agent` 专属字段（`targets`/`all`/`mode`/`timeout_ms`/`timed_out` 若不再被其他 op 使用）与卡片回填逻辑。
   - `src/ui/main_content/lx/history/tool/subagent.rs`、`tool/hybrid.rs`、`tool/header.rs`、`tool/group.rs`：移除 `"wait_agent"` 与 `hybrid_agent(action="wait")` 渲染、标题、分组分支。
   - `src/ui/text/agent.rs` 与 `src/ui/text/hybrid.rs`：删除 `VERB_TOOL_WAIT_AGENTS`、`WAIT_TIMED_OUT`、`WAIT_STOPPED`、`WAIT_SCOPE_ALL`、`WAIT_SCOPE_ANY`、`WAIT_TARGET_ONE`、`WAIT_TARGETS_SUFFIX`、`WAIT_UNTIL_DONE`、`VERB_TOOL_HYBRID_WAIT`。
4. **测试收口**
   - 清理 `src/chat/agent/exec/tests/subagent_tests.rs`、`events_tests.rs`、`tool/subagent/tests.rs`、`tool/hybrid/tests.rs` 中针对已删 `wait_agent` / `hybrid wait` 的过时用例；保留对现役 `spawn_agent` / `send_input` / `interrupt_agent` / `close_agent` / `list_agents` / 自动后台回传的覆盖。
   - 顺手同步 `src/chat/tools/tests.rs` 与 `src/chat/tools/schema/tests.rs` 中滞后的 `TOOLS` 列表断言（补齐 `bind_plan_docs`、`glob` 等现役工具）。

### 2.3 分组 C：移除 `agent_turn_compact_cursor` 死表

1. **数据库增量迁移**
   - 实施前核对 `src/db/mod.rs` 最新 `SCHEMA_VERSION` 为 `61`（`feat/lx-cd-and-context-update` 已占用 `v61`），本迁移顺延为 `v62`。
   - 新增增量迁移文件 `src/db/migration/v62_drop_turn_compact_cursor.rs`：执行 `DROP INDEX IF EXISTS idx_agent_turn_compact_cursor_session;` 与 `DROP TABLE IF EXISTS agent_turn_compact_cursor;`（不涉及外键重建，幂等安全）。
   - 从 `src/db/migration/schema/recent.rs`（新库建表 DDL）移除 `agent_turn_compact_cursor` 建表语句，保证新库与旧库升级后 schema 一致。
2. **DB 读写代码清理**
   - `src/db/chat/compact.rs`：移除 `upsert_turn_compact_cursor`、`load_turn_compact_cursor`、`delete_turn_compact_cursors`、`find_active_compact_by_operation` 以及 `persist_auto_compact_boundary` 中写 cursor 表的语句。
   - `src/db/chat/finish.rs`、`src/db/chat/mod.rs`、`src/db/chat/rewind.rs`：移除对 `agent_turn_compact_cursor` 的 `DELETE` 语句。
   - 同步清理 `src/db/chat/compact/tests.rs` 与 `src/chat/agent/exec/tests/runner_tests.rs` 中对 cursor 表的断言。

### 2.4 分组 D–F：清理零调用遗留函数与死常量

- **D（`src/event/` & `src/app/`）**：删除 `_legacy_drain_external_reports_unused`、`try_cancel_external_ask_by_key`、`running_subagent_lines`、`persist_hook_summary`、`report_needs_review`、`set_agent_scroll`、`entry_supports_usage`（及其无用 `#[allow(dead_code)]`）。
- **E（`src/ui/`）**：
  - 删除 `src/ui/text/agent.rs` 中 14 个零生产调用常量：`ICON_READ`、`ICON_WRITE`、`ICON_EDIT`、`ICON_SEARCH`、`ICON_WEB`、`EDIT_DIFF_ADD`、`EDIT_DIFF_DEL`、`WRITE_ADD`、`SEARCH_TRUNCATED`、`FILE_DIFF_OMITTED`、`FILE_DIFF_SHOW_ALL`、`WAIT_ALL`、`WAIT_REPORT`、`PREVIOUS_STATUS_LABEL`（同步清理仅测这些常量的过时测试）。
  - 删除 6 处被新版替代的 `#[allow(dead_code)]` 包装：`panels.rs::render_slash_panel`、`slash.rs::render`、`tool_summary.rs::scan_group`（测试侧在 `tool_summary/tests.rs` 内保留私有委托辅助调用 `scan_group_in_range`）、`openclaw_hit.rs` 3 个非 `_with_ctx` 包装（`openclaw_notice_rect` 仍被 `openclaw_notice_hit_with_ctx` 调用，仅移除冗余 `allow(dead_code)`）、`lx.rs::entry_hit`、`left_panel/agents.rs::agent_content_rect`。
- **F（`src/db/` & `src/daemon/`）**：
  - `src/db/service/chat.rs`：移除重复的 `set_rewind_phase` / `set_rewind_operation_phase` 及零调用的 `begin_rewind_operation` / `rewind_operation` / `prune_rewind_images`。
  - `src/daemon/coordinator.rs`：移除已被替代的 `begin_run`、`settle_run` 及零调用的 `sync_live_work_mode`、`active_turn_count`（测试改用现役 `begin_run_with_reports` / `settle_run_with_stats`）。

---

## 3. 风险与回滚

- **Schema 版本号冲突风险**：已核对 `dev` 当前 `SCHEMA_VERSION` 为 `61` 并顺延本特性至 `v62`，已通过 `v62_drop_turn_compact_cursor::tests` 验证新库、v61→v62 升级、索引删除、幂等重开与 `PRAGMA integrity_check`。
- **测试替身迁移风险**：分组 E/F 中部分死包装函数可能仍被单元测试直接调用；删除包装前须先将对应单元测试迁移到现役入口，不得通过删业务测试来凑通过率。
- **提示词回归风险**：分组 B 清理 `snapshot.rs` 与 `output/subagent.rs` 中的 `wait_agent` 引用后，须确认现役自动回传提示词测试全部通过。
