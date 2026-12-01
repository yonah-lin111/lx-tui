# 验证报告：`fix-matcher-and-then-some-eager-panics`

> 关联设计文档：`docs/feature/fix-matcher-and-then-some-eager-panics/design.md`
> 关联任务清单：`docs/feature/fix-matcher-and-then-some-eager-panics/task.md`
> 关联审查报告：`docs/feature/fix-matcher-and-then-some-eager-panics/review.md`
> 验证基线：分支 `fix/matcher-and-then-some-eager-panics`（工作区 `/Users/yonah/projects/agent/lx-tui/.worktrees/fix-matcher-and-then-some-eager-panics`）
> 验证日期：2026-11-30
> 验证原则：全部验证项均为**重新编写的独立跨模块集成用例 + 真实 CLI 端到端会话实测**，与 `src/` 中已有单元测试完全分离、不重复断言。

---

## 验证总览

| 编号 | 覆盖改动 | 验证方式 | 结论 |
| --- | --- | --- | --- |
| **V1** | M1：`src/agent_session/matcher.rs` Level 3 `focused` 越界修复 | 新增集成测试 `tests/eager_panic_and_context_verify.rs::verify_v1_matcher_multi_round_mixed_four_panes_never_panics` | ✅ 通过 |
| **V2** | M2：`src/app/prompt/template.rs` `supple_body_at_start` 急求值切片修复 | 新增集成测试 `tests/eager_panic_and_context_verify.rs::verify_v2_prompt_supple_body_nested_fenced_and_multibyte_boundaries` | ✅ 通过 |
| **V3** | M3 & M4：`app/prompt/geometry.rs` 与 `ui/right_panel/prompt/geometry.rs` 滚动条下溢与饱和算术修复 | 新增集成测试 `tests/eager_panic_and_context_verify.rs::verify_v3_prompt_geometry_exhaustive_extreme_coordinate_sweep` | ✅ 通过 |
| **V4** | M5：`ui/main_content/lx/history/sticky.rs` `message_at` 加固 | 新增集成测试 `tests/eager_panic_and_context_verify.rs::verify_v4_ui_render_extreme_scroll_and_tiny_viewports_never_underflow` | ✅ 通过 |
| **V5** | Review P1-1：`src/tui/mod.rs` 后台线程 panic 隔离与行内恢复顺序 | 新增验证测试 `src/tui/tests.rs::verify_v5_inline_restore_order_and_active_tui_session_owner_guard` | ✅ 通过 |
| **V6** | Review P1-2：`src/event/agent_session.rs` `SyncCompletionGuard` 跨线程 unwind 复位 | 新增多线程异步测试 `src/event/agent_session/tests.rs::verify_v6_real_spawn_blocking_panic_resets_tracker_and_restores_next_deadline` | ✅ 通过 |
| **V7** | Phase 5 M6（Bug 1）：历史库残留非空 `Tool` `AutoBeforeWrite` 跨轮重放治愈 | 新增 DB+Context 集成测试 `tests/eager_panic_and_context_verify.rs::verify_v7_db_replay_heals_legacy_sess_18eccea8fc8da878_0_shape` | ✅ 通过 |
| **V8** | Phase 5 M7（Bug 2）：`close_idle_subagent` 子树级联关闭完结未投递报告 | 新增 DB 集成测试 `tests/eager_panic_and_context_verify.rs::verify_v8_db_close_idle_subagent_subtree_cascade_dismisses_all_pending_reports` | ✅ 通过 |
| **V9** | Phase 5 M6 + M7 真实 CLI 端到端验证（默认模型新建会话 Turn 1 + `exec resume` Turn 2） | 真实运行 `./target/debug/lx-tui exec` 与 `exec resume`（会话 `sess-18ecd21d6b4d2258-0`）+ 查隔离 SQLite 库与日志 | ✅ 通过 |
| **V10** | 全分支静态质量与规范门禁 | `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、新增套件全跑 | ✅ 通过 |

---

## 详细验证项

### V1：多窗格混合状态 4 轮连续会话匹配（覆盖 M1：`src/agent_session/matcher.rs`）

- **输入内容**：
  - 同工作区 4 个 `OpenCode` 窗格：`p_manual`（手动绑定 `s-manual`）、`p_osc`（Level 2 OSC 标题 `"OC | OSC Session"`）、`p_idle_1`、`p_idle_2`（均未绑定）；
  - 4 轮递进会话快照：冷启动 `ts=1000` → 新增 `s-new-1 (ts=2000)` 且两空闲窗格均 `is_focused=false, is_working=false` → 新增 `s-new-2 (ts=3000)` 且两空闲窗格同时 `is_working=true` → 仅 `p_idle_1` 保持 `is_working=true`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v1_matcher_multi_round_mixed_four_panes_never_panics`；
  2. 依次推进 4 轮 `match_workspace_sessions`，检查每轮返回的 `SessionBindingUpdate` 与 `last_seen_activity_ts`。
- **期望结果**：
  - 第 1 轮仅绑定 `p_osc -> s-osc`，基线建为 `Some(1000)`；
  - 第 2 轮（原必崩路径：`focused.len() == 0`）不 panic，返回空更新，基线推进至 `Some(2000)`；
  - 第 3 轮（双路 working 并发歧义）返回空更新，基线冻结在 `Some(2000)`；
  - 第 4 轮（唯一 working `p_idle_1`）准确归属 `s-new-2`，基线推进至 `Some(3000)`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V2：嵌套模板、代码围栏与多字节 UTF-8 下的 `supple_body_at_start`（覆盖 M2：`src/app/prompt/template.rs`）

- **输入内容**：
  1. 嵌套在 `&&& addTemplate --start` 内部的空闭合补充块：`"&&& addTemplate --start\n{title: 模板}\n+++ supplement --start\n+++ supplement --end\n&&& addTemplate --end"`（起始行 `2`）；
  2. 含多字节中文/emoji 与代码围栏假结束标记的末行未闭合块：`"说明 🚀中文\n```\n+++ supplement --end\n```\n+++ supplement --start"`（起始行 `4`）；
  3. 含代码围栏内假 `+++ supplement --end` 的正常多字节闭合块（起始行 `0`）；
  4. 非 `+++` 起始行（起始行 `1`）。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v2_prompt_supple_body_nested_fenced_and_multibyte_boundaries`；
  2. 对 4 组输入分别调用 `Prompt::supple_body_at_start`。
- **期望结果**：
  - 输入 1、2、4 均不 panic 且返回 `None`；
  - 输入 3 忽略围栏内假标记，准确返回 `Some("```md\n+++ supplement --end\n```\n正文🚀")`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V3：极端坐标与零/窄尺寸笛卡尔穷举扫描（覆盖 M3 & M4：`geometry.rs` 与 P3-1 饱和算术）

- **输入内容**：
  - `x ∈ {0, 1, 7, u16::MAX - 2, u16::MAX}` × `y ∈ {0, 1, 7, u16::MAX - 2, u16::MAX}` × `w ∈ 0..=6` × `h ∈ 0..=8`（共 1,575 个极端 `Rect`）；
  - 叠加 `todo_collapsed ∈ {false, true}`、`PromptMode ∈ {Editor, Pages, Tree}`、`PromptToolbarButton` 全 7 个枚举值与 `counter ∈ {Some("1/3"), None}`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v3_prompt_geometry_exhaustive_extreme_coordinate_sweep`；
  2. 逐组合调用 `prompt_body_rect`、`prompt_body_split`、`prompt_body_split_with_todo`、`prompt_scrollbar_rect`、`prompt_tree_scrollbar_rect`、`prompt_toolbar_button_rect`。
- **期望结果**：
  - 全部组合零算术溢出/下溢 panic；
  - 任何 `w < 4`（内宽 `< 2`）面板上 `main_scrollbar`、`recent_scrollbar`、`todo_scrollbar`、`prompt_scrollbar_rect`、`prompt_tree_scrollbar_rect` 恒为 `None`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`，耗时 < 0.05s）。

---

### V4：极端滚动偏移与极小视口全链路 UI 渲染（覆盖 M5：`src/ui/main_content/lx/history/sticky.rs`）

- **输入内容**：
  - `AppState::demo()` 中将焦点窗格 `lx.chat.history_scroll` 设为 `usize::MAX`；
  - 视口尺寸遍历 `(1, 1)`、`(4, 3)`、`(16, 5)`、`(60, 12)`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v4_ui_render_extreme_scroll_and_tiny_viewports_never_underflow`；
  2. 通过 `ratatui::backend::TestBackend` 驱动顶层 `lx_tui::ui::render`。
- **期望结果**：
  - 全链路布局、置顶行计算（`sticky::message_at`）与缓冲区绘制无越界、无下溢 panic。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V5：行内模式恢复顺序与 `ACTIVE_TUI` 持有线程互斥保护（覆盖 Review P1-1：`src/tui/mod.rs`）

- **输入内容**：
  - 自定义内存 `SharedWriter` 记录 `restore_inline` 的字节写入与 `drain` / `restore_cooked` 回调顺序；
  - 在主线程登记 `ActiveTuiSession { owner: main_id, mode: ActiveTuiMode::Inline }`，再传入另一线程 `other_id` 与本线程 `main_id` 依次调用 `clear_active_tui_if_owner`。
- **验证步骤**：
  1. 执行 `rtk cargo test --lib verify_v5_inline_restore_order_and_active_tui_session_owner_guard`。
- **期望结果**：
  - `restore_inline` 严格按 `disable_mouse_capture (\x1b[?1003l)` → `drain` → `restore_cooked` 顺序执行，且**不发送** `LeaveAlternateScreen (\x1b[?1049l)`；
  - 非持有线程调用 `clear_active_tui_if_owner(other_id)` 不影响主线程会话登记；仅持有线程 `main_id` 恢复时才清空 `ACTIVE_TUI`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V6：真实 Tokio 阻塞线程池 Panic 恢复 `inflight_sync` 与调度器（覆盖 Review P1-2：`src/event/agent_session.rs`）

- **输入内容**：
  - 含运行中 `OpenCode` 窗格的 `AppState`、`AgentSessionTracker { inflight_sync: true, sync_generation: 11, last_seen_ts: {("/repo/live", OpenCode): 5000} }`；
  - 持有 `SyncCompletionGuard` 的闭包提交至真实 `tokio::task::spawn_blocking` 后显式 `panic!`。
- **验证步骤**：
  1. 执行 `rtk cargo test --lib verify_v6_real_spawn_blocking_panic_resets_tracker_and_restores_next_deadline`；
  2. 确认初始 `tracker.next_deadline(&state)` 为 `None`；等待 `spawn_blocking` 返回 `Err`（unwind）后，从通道异步 `rx.recv().await` 读取兜底事件并交给 `record_sync_tracker`。
- **期望结果**：
  - `rx.recv().await` 收到 `AppEvent::AgentSessionSynced { generation: 11, updates: [], last_seen_ts: 5000 }`；
  - `tracker.inflight_sync` 复位为 `false`，原始基线保持 `5000`，且 `tracker.next_deadline(&state)` 恢复为 `Some(...)`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V7：真实 SQLite 落库与上下文重放治愈 `sess-18eccea8fc8da878-0` 历史结构（覆盖 Phase 5 M6 / Bug 1）

- **输入内容**：
  - 在内存 `Database` 中完整写入与 `sess-18eccea8fc8da878-0` 同构的多轮记录：
    - Turn 0（user + assistant）；
    - 轮间手动 `/cd`（`CwdSwitchSource::User`，非空 `injected_prompt`）；
    - Turn 1 包含 `write` + 合成 `auto-cd:call_write_1` 工具卡 + 刻意写入的历史遗留非空 `Tool` `AutoBeforeWrite` 切换行（指向 `/tmp/deleted-desktop`）+ 显式 `Tool` 切回空行。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v7_db_replay_heals_legacy_sess_18eccea8fc8da878_0_shape`；
  2. 通过 `db.load_chat_session` + `db.cwd_switches` 加载后交给 `chat::context::assemble` 构造下一轮请求。
- **期望结果**：
  - `request.items` 按序保留手动 `/cd`（`User`）的 `<system-update>`；
  - 历史库遗留的非空 `Tool` `AutoBeforeWrite` 提示词**完全不出现**在 `request.items` 中；
  - 合成 `auto-cd:` 工具卡不被伪造回放为 `AssistantToolCall`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V8：多子代理级联 `close_idle_subagent` 完结全部未投递报告并保留正文（覆盖 Phase 5 M7 / Bug 2）

- **输入内容**：
  - 在内存 `Database` 中由同一父会话启动两个 `explorer` 子代理 `child_a`、`child_b`，各自调用 `finish_subagent_turn` 产出独立完成报告（`"report A body"` / `"report B body"`），不调用 `wait_agent`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test eager_panic_and_context_verify verify_v8_db_close_idle_subagent_subtree_cascade_dismisses_all_pending_reports`；
  2. 断言关闭前 `pending_reports.len() == 2`，依次对两子代理调用 `close_idle_subagent`，随后查 `pending_reports` 与 `list_subagents`。
- **期望结果**：
  - 关闭后 `pending_reports` 归零；
  - `list_subagents` 中两子代理均为 `status == "cancelled"`、`report_delivered == true`，且各自 `report_json` 原文完整保留。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V9：使用 `lx-tui` CLI 在当前 worktree 新建真实会话端到端验证（默认模型，覆盖 Phase 5 M6 + M7）

- **输入内容**：
  - 在当前 worktree 创建临时嵌套 git 目录 `target/verify-nested-repo/.git`（受 `.gitignore` 忽略，不污染仓库）；
  - 使用默认模型（`provider-alq374/cbcn/deepseek-v4.1-flash#medium`，不传 `-m`）运行 `./target/debug/lx-tui exec --json` 新建会话：
    - Turn 1 指令：① `write` 写入 `target/verify-nested-repo/probe.txt`（触发真实 `AutoBeforeWrite`）→ `exec_command` 删除该目录 → `change_directory` 切回 worktree 根；② `spawn_agent` 启动 `/root/verify_close`（`explorer` 读 `Cargo.toml` 第 1 行），不调 `wait_agent`，`sleep 6` 等其后台完成后执行 `resume_agent` → `close_agent`；
    - Turn 2 指令（`./target/debug/lx-tui exec resume <SESSION_ID> --json`）：不调用工具，直接根据上下文回答当前 cwd、是否存在切回已删嵌套目录的 `<system-update>`、是否收到已关闭子代理 `Turing` 的迟到报告。
- **验证步骤**：
  1. 构建 `./target/debug/lx-tui` 并执行 Turn 1，记录新会话 ID `sess-18ecd21d6b4d2258-0`；
  2. 执行 Turn 2（`exec resume sess-18ecd21d6b4d2258-0`）；
  3. 只读查询隔离库 `~/.lx-t-dev/db/worktrees/fix-matcher-and-then-some-eager-panics-b9fd5534/lx.db` 的 `agent_session`、`agent_cwd_switch`、`agent_subagent`、`agent_subagent_report`；
  4. 检索日志 `~/.lx-t-dev/logs/lx-tui.log.2026-11-30` 中该会话的 `lx::panic` 与 `prompt cache prefix changed` 记录。
- **期望结果**：
  - Turn 1 真实触发 `AutoBeforeWrite`、`rm -rf`、`change_directory` 切回、`spawn_agent` → `resume_agent` → `close_agent` 全流程退出码 0；
  - `agent_cwd_switch` 两条记录（`sequence = 2, 3`）均为 `source = 'tool'` 且 **`injected_prompt = ''`**；
  - `agent_subagent`（`sub-18ecd21f5640c610-5d` / `Turing`）为 `status = 'cancelled'`、`report_delivered = 1`；`agent_subagent_report`（`rep-18ecd22010e31810-77`）已标结 `delivered_at_ms = 1796041394752` 且保留 335 字节完整正文（`[package]`）；未投递报告数为 **0**；
  - Turn 2 模型明确回答：当前 cwd 为 worktree 根、上下文**无**切回已删目录的 `<system-update>`、**未收到**已关闭子代理迟到报告；
  - 日志中该会话 **0 条 `lx::panic`**、**0 条 `prompt cache prefix changed`**，且 Turn 2 命中高比例前缀缓存。
- **实际结果**：✅ 全部符合预期：
  - 新建会话 ID：`sess-18ecd21d6b4d2258-0`（默认模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`）；
  - `agent_cwd_switch`：`sequence=2` 与 `sequence=3` 均确认 `source='tool'`、`injected_prompt=''`；
  - `agent_subagent` / `agent_subagent_report`：`Turing` 在 `1796041386577` 完成，于 `1796041394752` 关闭时同事务标结 `delivered_at_ms=1796041394752`、`report_delivered=1`，`PENDING REPORTS = 0`；
  - Turn 2 `exec resume`：`items` 从 Turn 1 尾部的 `19` 平滑增至 `21`（无额外 `<system-update>` 注入），`cached_input_tokens = 14592 / 17786`（**82.0% 前缀缓存命中**），日志零 `lx::panic`、零 `prompt cache prefix changed`。

---

### V10：静态质量与全目标构建门禁

- **输入内容**：当前工作区全部代码与新增验证测试文件。
- **验证步骤**：
  1. `cargo fmt && rtk cargo fmt --check`；
  2. `rtk cargo clippy --all-targets -- -D warnings`；
  3. `rtk cargo test --test eager_panic_and_context_verify` 与 `rtk cargo test --lib -- verify_v5_inline_restore_order_and_active_tui_session_owner_guard verify_v6_real_spawn_blocking_panic_resets_tracker_and_restores_next_deadline`。
- **期望结果**：
  - `cargo fmt --check` 零格式差异；
  - `cargo clippy --all-targets -- -D warnings` 零错误零 clippy 警告；
  - 全部新增验证用例 100% 通过。
- **实际结果**：✅ 通过（`cargo fmt --check` 退出码 0；`clippy --all-targets -- -D warnings` 0 errors；`eager_panic_and_context_verify` 6 passed；`verify_v5` + `verify_v6` 2 passed）。
