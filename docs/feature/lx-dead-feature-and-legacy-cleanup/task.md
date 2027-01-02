# 已下线功能与死代码全量清理实施清单（A–F）

> 状态：**已合并至 `dev`（`005b2d02`），全部实施（T1–T7）、Review 修复与自动验证已完成** · 2027-01-02  
> 依据：[design.md](./design.md)（分组 A–F）· [review.md](./review.md)。勾选表示已有验证证据。

## 0. 审核与执行门槛

- [x] 完成 3 路全仓只读扫描（`src/ui/`、`src/chat/tools`+`app`+`event`、`src/db`+`daemon`+`config`），确认 A–F 全部目标在生产代码中均无有效调用/生产方。
- [x] 编写 `design.md` 与 `task.md`（位于 `dev` 主工作区）。
- [x] 用户审核两份文档，确认开始实施（新建独立 worktree 分支 `chore/lx-dead-feature-and-legacy-cleanup`）。
- [x] 实施 T3（分组 C 删表迁移）前核对 `src/db/mod.rs` 最新 `SCHEMA_VERSION`（`61` → 顺延为 `62`）。

建议执行顺序：**T1（A: preview） → T2（B: wait_agent） → T3（C: compact_cursor 删表） → T4（D: event/app） → T5（E: ui 死常量与包装） → T6（F: db/daemon 过时包装） → T7（收口验证与文档同步）**。每个任务单独提交一次。

---

## T1. 分组 A：彻底移除 `preview` 工具与 `<previews>` 注入

- [x] `src/ui/main_content/lx/history/context_injection.rs`：移除 `("previews", "Preview")`、`is_user_visible_section` 与 `line_event_key` 的 preview 分支及注释。
- [x] `src/ui/main_content/lx/history/system_event.rs`：从 `is_protocol_xml_tag_line` 移除 `"previews"`。
- [x] `src/db/chat/context_injection.rs`：移除合并逻辑中的 `"previews"` 检查与分支。
- [x] 删除 `src/ui/main_content/lx/history/tool/preview.rs`，并从 `tool.rs`、`tool/group.rs`、`tool/header.rs`、`report.rs` 移除 `"preview"` 分支及无用 `VERB_TOOL_PREVIEW` 常量。
- [x] `src/daemon/server/routes.rs`：移除已废弃的 410 `preview` HTTP 路由及对应 handler。
- [x] 更新/清理 `context_injection/tests.rs`、`db/chat/context_injection/tests.rs`、`chat/context/turn_env/tests.rs`、`tool_summary/tests.rs`（保留对现役 `<subagents>` / `<runtime_context>` 的覆盖）。
- [x] 验证：`cargo clippy --all-targets -- -D warnings` 与上述定向测试通过；确认 `ask` 工具选项 `preview` 字段完全不受影响。

---

## T2. 分组 B：彻底移除 `wait_agent` 与 `hybrid_agent(action="wait")`

### T2.1 执行、事件与解析层
- [x] 删除 `src/event/chat/subagent/wait.rs`，移除 `src/event/chat/subagent/mod.rs` 中的模块声明与 `SubagentOp::Wait` 分发。
- [x] 移除 `AppEvent::SubagentWaitReady`（`src/event/app_event.rs`）及其事件循环处理分支。
- [x] `src/chat/agent/parse.rs`、`src/chat/agent/mod.rs`：移除 `"wait_agent"` 解析与 `SubagentOp::Wait`（`WaitMode` 与内部 `HybridOp::Wait` 暂留作 hybrid 异步测试夹具，外部解析已拒绝）。
- [x] `src/chat/hybrid/parse.rs`：移除 `action == "wait"` 的执行解析分支，对误调 `"wait"` 返回明确英文引导错误。
- [x] `src/event/chat/subagent/tools.rs`、`src/event/chat/tool_calls.rs`：从 `is_mutating_tool` 移除 `"wait_agent"`。

### T2.2 提示词、工具输出与 UI
- [x] `src/event/chat/subagent/snapshot.rs`、`src/chat/tools/output/subagent.rs`：移除提示词与工具结果文本中对 `wait_agent` 的过时引导。
- [x] `src/app/state/lx/agent.rs`、`tool_view.rs`、`subagent_view.rs`、`src/app/update/chat/subagent_cards.rs`：移除 `wait_agent` 专属状态字段与卡片回填。
- [x] `src/ui/main_content/lx/history/tool/subagent.rs`、`tool/hybrid.rs`、`tool/header.rs`、`tool/group.rs`：移除 `"wait_agent"` 与 `hybrid_agent(action="wait")` 渲染与分组分支。
- [x] `src/ui/text/agent.rs`、`src/ui/text/hybrid.rs`：删除 8 个 `WAIT_*` 常量与 `VERB_TOOL_HYBRID_WAIT`。

### T2.3 测试收口
- [x] 清理 `src/chat/agent/exec/tests/subagent_tests.rs`、`events_tests.rs`、`tool/subagent/tests.rs`、`tool/hybrid/tests.rs` 中测试已删 `wait_agent` / `hybrid wait` 的用例。
- [x] 同步 `src/chat/tools/tests.rs` 与 `src/chat/tools/schema/tests.rs` 中的现役工具名列表。
- [x] 验证：`cargo clippy --all-targets -- -D warnings` 及 `chat::agent::exec::tests`、`tool::subagent`、`tool::hybrid`、`chat::tools::tests` 全部通过。

---

## T3. 分组 C：移除 `agent_turn_compact_cursor` 死表

- [x] 核对当前 `SCHEMA_VERSION`（`61` → `62`），新增增量迁移 `src/db/migration/v62_drop_turn_compact_cursor.rs`（`DROP INDEX IF EXISTS` + `DROP TABLE IF EXISTS agent_turn_compact_cursor;`）并挂载到 `src/db/migration.rs`。
- [x] 从 `src/db/migration/schema/recent.rs` 移除 `agent_turn_compact_cursor` 建表 DDL。
- [x] `src/db/chat/compact.rs`、`finish.rs`、`mod.rs`、`rewind.rs`：删除 `upsert_turn_compact_cursor`、`load_turn_compact_cursor`、`delete_turn_compact_cursors`、`find_active_compact_by_operation` 及所有对该表的写/删 SQL。
- [x] 更新 `src/db/chat/compact/tests.rs`、`src/chat/agent/exec/tests/runner_tests.rs` 并新增迁移单测（验证旧库升级后表已删除且 `PRAGMA integrity_check` 通过）。

---

## T4. 分组 D：清理 `src/event/` 与 `src/app/` 零调用遗留函数

- [x] 删除 `src/event/chat/hybrid/settle.rs::_legacy_drain_external_reports_unused`。
- [x] 删除 `src/event/chat/hybrid/elicitation.rs::try_cancel_external_ask_by_key`。
- [x] 删除 `src/event/chat/subagent/snapshot.rs::running_subagent_lines` 及其 `subagent/mod.rs` re-export。
- [x] 删除 `src/event/chat/hooks.rs::persist_hook_summary` 与 `report_needs_review`。
- [x] 删除 `src/app/update/workspace_list.rs::set_agent_scroll`。
- [x] 删除 `src/app/update/chat/usage.rs::entry_supports_usage`。
- [x] 若对应单测直接调用上述函数，迁移至现役入口（如 `persist_hook_summary_at`、`set_agent_scroll_by_row`）或删除纯死代码测试。

---

## T5. 分组 E：清理 `src/ui/` 死常量与旧包装

- [x] 删除 `src/ui/text/agent.rs` 中 14 个零生产调用常量：`ICON_READ..ICON_WEB`、`EDIT_DIFF_ADD`、`EDIT_DIFF_DEL`、`WRITE_ADD`、`SEARCH_TRUNCATED`、`FILE_DIFF_OMITTED`、`FILE_DIFF_SHOW_ALL`、`WAIT_ALL`、`WAIT_REPORT`、`PREVIOUS_STATUS_LABEL`（同步清理仅断言这些常量的旧测试）。
- [x] 删除 6 处被新版替代的 `#[allow(dead_code)]` 包装并将相关单测迁至现役入口：
  - `src/ui/main_content/lx/panels.rs::render_slash_panel` → `render_slash_panel_with_openclaw`
  - `src/ui/main_content/lx/slash.rs::render` → `render_with_openclaw`
  - `src/ui/main_content/lx/history/tool_summary.rs::scan_group` → `scan_group_in_range`（测试模块内保留私有委托辅助）
  - `src/ui/main_content/lx/openclaw_hit.rs` 3 个非 `_with_ctx` 包装 → `*_with_ctx`（`openclaw_notice_rect` 仍被现役调用，仅移除冗余 `allow(dead_code)`）
  - `src/ui/main_content/lx.rs::entry_hit` → `entry_hit_with_openclaw`
  - `src/ui/left_panel/agents.rs::agent_content_rect`

---

## T6. 分组 F：清理 `src/db/` 与 `src/daemon/` 重复与过时包装

- [x] `src/db/service/chat.rs`：删除重复/零调用的 `begin_rewind_operation`、`set_rewind_phase`、`set_rewind_operation_phase`、`rewind_operation`、`prune_rewind_images`。
- [x] `src/daemon/coordinator.rs`：删除已被替代的 `begin_run`、`settle_run` 及零调用的 `sync_live_work_mode`、`active_turn_count`（测试迁移至 `begin_run_with_reports` / `settle_run_with_stats`）。

---

## T7. 收口验证、审查修复与规范同步

- [x] 移除 `src/chat/agent_loop/doom_loop.rs` 残留 `wait_agent` 豁免及对应测试。
- [x] 同步内置技能 `src/skills/assets/lx-guide/references/{tools.md,subagents.md}` 工具矩阵与内置角色表，消除计数与工具列表偏差。
- [x] 全仓搜索确认不再残留 `wait_agent`（除测试显式黑名单断言）、`<previews>`、`agent_turn_compact_cursor`、`_legacy_drain_external_reports_unused`。
- [x] 同步检查 `docs/standards/lx-message-block-display.md` 与 `docs/standards/tui-design-requirements.md`，移除已下线卡片说明。
- [x] 完成 3 路 `explore` 审查并沉淀 [review.md](./review.md)，按 P0–P3 完成全部审查项修复（含 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`、`settle.rs` 运行时注入文案、`exec/tests/subagent_tests.rs`、`hybrid/parse.rs` 引导报错、`v62` 索引断言与过时注释）。
- [x] 运行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及全套受影响测试，确保 0 警告、全部通过。
