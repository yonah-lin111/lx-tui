# 多终端共享会话实时进度（本地共享 Daemon）与 `/resume` 升级验证报告

- **分支**：`feat/lx-daemon-session-sync-and-resume-redesign`（工作区 `.worktrees/lx-daemon-session-sync-and-resume-redesign`）
- **验证日期**：2026-12-08
- **验证二进制**：`./target/debug/lx`（最新构建，含 `/clear` 非中断修复 `5bf840cf`）
- **新建临时验证工作区**：`/private/var/folders/8p/m6b108k50m7d4xgb37c5dxnh0000gn/T/opencode/lx-verify-ws-1796716288`
- **隔离数据库**：`/Users/yonah/.lx-t-dev/db/worktrees/lx-daemon-session-sync-and-resume-redesign-1a9270cb/lx.db`
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（经 `lx model default --json` 实测确认）
- **新增端到端集成测试**：`tests/lx_daemon_sync_and_resume_verify.rs`（3/3 PASS，与既有单元测试无重复）
- **总结论**：**12/12 全部通过（PASS）**

---

## 一、实机 CLI + Daemon + 默认模型端到端验证（V1–V9）

### V1. Daemon 生命周期、按 `db_path` 隔离发现与 Bearer Token 鉴权
- **输入内容**：
  - 命令：`./target/debug/lx daemon restart --json`、`./target/debug/lx daemon status --json`
  - 发现文件：`~/.lx-t-dev/daemon/db-8a38038907739eb8/service.json`
  - HTTP 请求：未携带鉴权头的 `GET /health` 与携带 `Authorization: Bearer <token>` 的 `GET /health`
- **验证步骤**：
  1. 执行 `lx daemon restart --json` 启动当前 worktree 隔离库的 Daemon，再用 `lx daemon status --json` 查询运行态；
  2. 检查 `service.json` 所在目录哈希与文件 POSIX 权限；
  3. 分别发送无 Token 与带有效 Token 的 `GET /health` 请求。
- **期望结果**：
  - Daemon 成功监听 `127.0.0.1:<ephemeral_port>`，`db_path` 指向当前 worktree 隔离库；
  - `service.json` 权限严格为 `0600`；
  - 无鉴权请求返回 `401 Unauthorized`，带 Token 请求返回 `200 OK` 且 `ok: true, protocol_version: 1`。
- **实测结果**：**PASS**
  - `service.json` 权限 `0o600`；无鉴权返回 `401`，带 Token 返回 `200`（`pid: 5265`, `port: 56865`, `protocol_version: 1`, `db_path: .../lx-daemon-session-sync-and-resume-redesign-1a9270cb/lx.db`）。

---

### V2. 新建工作区通过 CLI 使用默认模型创建真实会话
- **输入内容**：
  - 新建工作区：`/private/var/folders/8p/m6b108k50m7d4xgb37c5dxnh0000gn/T/opencode/lx-verify-ws-1796716288`
  - 命令：`./target/debug/lx model default --json`、`./target/debug/lx exec -C "$WS" --json "Reply with exactly: LX_VERIFY_OK"`、`./target/debug/lx session list -C "$WS" --json`
- **验证步骤**：
  1. 创建空白临时目录作为新工作区；
  2. 查询当前默认模型槽位 `defaultModel`；
  3. 不指定 `-m`，直接通过 `lx exec -C "$WS" --json` 发起一轮真实对话；
  4. 通过 `lx session list -C "$WS" --json` 校验会话已落盘。
- **期望结果**：
  - 自动使用默认模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`；
  - 输出 `thread.started` / `turn.started` / `item.completed`（`LX_VERIFY_OK`）/ `turn.completed`；
  - `lx session list` 可查到新会话且状态为 `active`。
- **实测结果**：**PASS**
  - 创建会话 `sess-18ef37f5f1788580-1`，回复精确为 `LX_VERIFY_OK`（`input_tokens: 23353, output_tokens: 6`），`lx session list` 显示 `model: "provider-alq374/cbcn/deepseek-v4.1-flash#medium"`、`status: "active"`。

---

### V3. SQLite v49 Schema 与收藏索引实库核验
- **输入内容**：
  - 目标数据库：`/Users/yonah/.lx-t-dev/db/worktrees/lx-daemon-session-sync-and-resume-redesign-1a9270cb/lx.db`
  - SQL：`PRAGMA user_version;`、`PRAGMA table_info(agent_session);`、`SELECT name FROM sqlite_master WHERE type='index' AND name='idx_agent_session_workspace_fav_recent';`
- **验证步骤**：
  1. 直接查询 worktree 隔离库 `user_version`；
  2. 检查 `agent_session` 表新增字段定义；
  3. 检查收藏排序索引是否存在。
- **期望结果**：
  - `user_version == 49`；
  - 存在 `is_favorite INTEGER NOT NULL DEFAULT 0` 与 `favorited_at_ms INTEGER`；
  - 存在索引 `idx_agent_session_workspace_fav_recent`。
- **实测结果**：**PASS**
  - 实库返回 `49`、`23|is_favorite|INTEGER|1|0|0`、`24|favorited_at_ms|INTEGER|0||0`、`idx_agent_session_workspace_fav_recent`。

---

### V4. 多终端实时会话进度同步（双 SSE 客户端 + 默认模型流式对话 + 快照还原 + 消息顺序）
- **输入内容**：
  - 两个独立 SSE 订阅者 `TerminalA` 与 `TerminalB` 同时连接 `GET /api/events`；
  - `TerminalA` 在新建工作区调用 `POST /api/sessions/new/turns`（`model: null`，使用默认模型），提示词：`"List 3 very short bullet points about Rust ownership. Be concise."`
- **验证步骤**：
  1. 双端建立 SSE 连接，核对 `/health` 中 `connected_clients >= 2`；
  2. `TerminalA` 发起新轮次，校验 `StartTurnResponse` 包含 `user_message_id` / `user_text` / `title` / `assistant_sequence >= 1`；
  3. 在运行中途调用 `GET /api/sessions/active` 与 `GET /api/sessions/<sid>/snapshot`（模拟第三终端中途接入）；
  4. 等待双端均收到 `session_execution_settled`，对比两端的 `part_delta` 数量；
  5. 调用 `lx session show -C "$WS" <sid> --json` 检查落库消息顺序。
- **期望结果**：
  - 两端同步收到 `session_execution_started`、一致数量的 `part_delta` 与 `session_execution_settled`；
  - 运行中 `/api/sessions/active` 标为 `running`，中途 `snapshot` 返回非空 `live` 且携带 `user_message_id`；
  - 落库消息顺序严格为 `(0, "user")` 在 `(1, "assistant")` 之前。
- **实测结果**：**PASS**
  - 会话 `sess-18ef388ebb647258-1a`：`TerminalA` 与 `TerminalB` 均收到 `35` 个 `part_delta` 并同步结算；中途 `active` 为 `running`、`snapshot.live` 非空且含 `user_message_id`；落库顺序 `[[0, "user"], [1, "assistant"]]`。

---

### V5. `/resume` 与 `/clear` 不中断进行中对话 + 运行中删除保护 + 仅 `Esc`（`POST /cancel`）停止
- **输入内容**：
  - 在新建工作区通过 `POST /api/sessions/new/turns`（默认模型）发起较长输出任务：`"Write a detailed 20-step numbered guide to designing a distributed consensus protocol in Rust. Include code snippets for every step."`
- **验证步骤**：
  1. 确认收到首个 `part_delta` 后，模拟 `/resume` 切换读取另一会话 `GET /api/sessions/<sid_sync>/snapshot`（模拟不发 cancel 的视图解绑/切换）；
  2. 查询 `GET /api/sessions/active`，确认原长任务仍在运行；
  3. 运行中尝试 `DELETE /api/sessions/<sid_long>?workspace=<WS>`；
  4. 模拟用户显式按 `Esc` 发送 `POST /api/sessions/<sid_long>/cancel`，等待 `session_execution_settled` 并复查 `/api/sessions/active`。
- **期望结果**：
  - 切换读取其他会话后长任务保持 `running` 不被中断；
  - 运行中删除返回 `409 Conflict`；
  - 仅调用 `/cancel` 后返回 `200 {"cancelled": true}`，SSE 推送 `stop_reason: "cancelled"` 并从活跃列表移除。
- **实测结果**：**PASS**
  - 会话 `sess-18ef388f4bd3d978-21`：`still_running_after_switch: true`，运行中删除返回 `409`，调用 `/cancel` 返回 `200 {"cancelled": true}`、`settled_event_reason: "cancelled"`、`removed_from_active_after_cancel: true`。

---

### V6. 跨终端对等协同控制：`steer` 注入与跨终端重命名实时广播
- **输入内容**：
  - 对运行中会话 `sess-18ef388f4bd3d978-21` 发送 `POST /api/sessions/<sid>/steer`：`{"text": "Keep remaining steps super short."}`；
  - 对会话 `sess-18ef388ebb647258-1a` 发送 `POST /api/sessions/<sid>/rename`：`{"workspace": "$WS", "title": "Verified Daemon Sync Session"}`。
- **验证步骤**：
  1. `TerminalB` 向运行中会话注入 `steer`，观察 `TerminalA` 的 SSE 流；
  2. `TerminalB` 重命名会话，观察 `TerminalA` 的 SSE 流。
- **期望结果**：
  - `steer` 返回 `200 {"accepted": true}`，且 `TerminalA` 实时收到 `steer_accepted`；
  - `rename` 返回 `200 {"renamed": true}`，且 `TerminalA` 实时收到 `session_metadata_changed`（含新标题）。
- **实测结果**：**PASS**
  - `steer_status: 200, steer_accepted: true, term_a_got_steer_sse: true`；`rename_status: 200, term_a_got_rename_sse: true`。

---

### V7. 会话收藏功能（不改 `updated_at_ms` + 置顶排序 + SSE 跨终端同步 + 取消收藏）
- **输入内容**：
  - 选取新建工作区中最早的一条会话 `sess-18ef37f5f1788580-1`；
  - 依次调用 `POST /api/sessions/<sid>/favorite`（`is_favorite: true`）与 `POST /api/sessions/<sid>/favorite`（`is_favorite: null` 切换取消）。
- **验证步骤**：
  1. 收藏前从 SQLite 记录该会话的 `updated_at_ms`；
  2. 发起收藏请求，验证 `TerminalA` 收到 `session_metadata_changed`（`is_favorite: true`）；
  3. 按 `ORDER BY is_favorite DESC, updated_at_ms DESC, id DESC` 查询数据库，核对是否置顶且 `updated_at_ms` 保持不变；
  4. 再次调用接口切换取消收藏，核对 `is_favorite == 0, favorited_at_ms IS NULL` 且 `updated_at_ms` 仍不变。
- **期望结果**：
  - 收藏后立即置顶，跨终端收到 SSE 广播，`updated_at_ms` 丝毫未变；取消收藏后复位且 `updated_at_ms` 仍不变。
- **实测结果**：**PASS**
  - `fav_on_status: 200, sse_broadcast_received: true, pinned_first_in_db: true, updated_at_ms_unchanged_on: true, fav_off_status: 200, updated_at_ms_unchanged_off: true`。

---

### V8. 空闲会话删除与 SSE 跨终端同步
- **输入内容**：
  - 对已取消结算的会话 `sess-18ef388f4bd3d978-21` 发送 `DELETE /api/sessions/sess-18ef388f4bd3d978-21?workspace=<WS>`。
- **验证步骤**：
  1. 发送删除请求；
  2. 验证 `TerminalA` 收到 `session_deleted` SSE 事件；
  3. 调用 `lx session list -C "$WS" --json` 核对该会话已从列表消失。
- **期望结果**：
  - 返回 `200 {"deleted": true}`，SSE 推送 `session_deleted`，CLI 列表不再包含该会话。
- **实测结果**：**PASS**
  - `delete_idle_status: 200, sse_deleted_received: true, removed_from_cli_list: true`。

---

### V9. Daemon CLI 停机保护（`--if-idle`、`status`、`restart` 及 120s 空闲退出）
- **输入内容**：
  - 命令：`./target/debug/lx daemon stop --if-idle --json`、`./target/debug/lx daemon status --json`、`./target/debug/lx daemon restart --json`
- **验证步骤**：
  1. 在 0 活跃轮次、0 SSE 客户端状态下执行 `lx daemon stop --if-idle --json`；
  2. 执行 `lx daemon status --json` 确认已停止；
  3. 执行 `lx daemon restart --json` 并再次 `status` 确认新 PID/端口拉起；
  4. 同时记录实测中无客户端超过 120s 后旧 Daemon 自动清理 `service.json` 并退出。
- **期望结果**：
  - `--if-idle` 在空闲时安全退出，`status` 报告 `running: false`，`restart` 分配新 PID/端口并恢复 `running: true`。
- **实测结果**：**PASS**
  - `stop --if-idle` 返回 `{"stopped": true}`，`status` 返回 `{"running": false}`，`restart` 拉起新实例 `pid: 8245, port: 57106`，`status` 返回 `running: true`。

---

## 二、TUI 状态机与渲染层全新端到端集成验证（V10–V12）

执行命令：`cargo test --test lx_daemon_sync_and_resume_verify`（测试文件：`tests/lx_daemon_sync_and_resume_verify.rs`）

### V10. 双终端事件扇出、消息保序、思考块自动封闭、`/resume` & `/clear` 零取消与 `Esc` 停止
- **输入内容**：
  - 两个独立 `AppState::standalone_lx()` 实例（`term_a`、`term_b`）；
  - `TurnSubmitted` + `PartDelta(reasoning)` + `PartDelta(text)` + 迟到 `SessionSnapshot`；
  - 依次在运行态执行 `update::resume_session`、`update::new_session`（`/clear`）与 `update::stop_stream`（`Esc`）。
- **验证步骤**：
  1. 向两终端投递增量与迟到快照，校验 `term_b` 的消息顺序（`user` 在 `assistant` 之前）、标题回填及正文开始后开放思考块自动封闭；
  2. `term_a` 执行 `/resume` 切到另一会话，断言不产生 `CancelChatStream` / `CancelChatCommit`；
  3. `term_b` 执行 `/clear`（`/new`），断言不产生取消效应且窗格归位 `session_id = None, RequestState::Idle`；
  4. 仅显式调用 `stop_stream`（`Esc`）时断言发出 `CancelChatStream`。
- **期望结果**：
  - 双终端消息顺序、标题与思考块状态一致；`/resume` 与 `/clear` 均不中断后台会话；仅 `Esc` 发出取消效应。
- **实测结果**：**PASS**（`v10_dual_terminal_sync_and_non_stopping_resume_and_clear` 通过）。

---

### V11. 后台会话审批提醒（`AttentionRaised` / `AttentionResolved`）与窗格内英文 Toast 去重
- **输入内容**：
  - 前台窗格位于 `sess-fg`，后台会话 `sess-bg`（标题 `"Background build"`）发出 `DaemonEvent::AttentionRaised`（`SandboxApproval`, `request_id: "req-42"`），重复投递一次相同 `request_id`，再投递 `AttentionResolved`。
- **验证步骤**：
  1. 首次投递 `AttentionRaised`，检查 `state.daemon.active_sessions["sess-bg"].status`、`state.toast`（全局）与 `pane.lx.toast`（窗格内）；
  2. 清空窗格 toast 后重复投递同 `request_id` 事件，验证去重；
  3. 投递 `AttentionResolved`，验证状态恢复 `Running`。
- **期望结果**：
  - 活跃状态切为 `NeedsApproval`；反馈仅写入 `pane.lx.toast`（含 `"Background build"`），全局 `state.toast` 恒为 `None`；同 `request_id` 不重复弹出；解决后状态回到 `Running`。
- **实测结果**：**PASS**（`v11_background_attention_updates_status_and_emits_pane_toast` 通过）。

---

### V12. `/resume` 布局、Braille 动画、收藏分组、右侧仅显示收藏与时间及窄屏降级
- **输入内容**：
  - 两条历史条目：收藏且运行中的 Native 会话 `"Favorite Running Task"`（已注册到 `daemon.active_sessions`）与未收藏空闲 Hybrid 会话 `"Recent Second Task"`；
  - 分别在 `100×24`（`loading_frame = 0` 与 `1`）与 `42×20` 窄屏下通过 `ratatui::backend::TestBackend` 整帧渲染，并发送 `LxInput::ToggleFavorite`（`^f`）。
- **验证步骤**：
  1. 宽屏 `frame=0` 渲染：检查 `Favorites` / `Recent` 分组标题、`⠋` spinner、Native 与 Hybrid 行均不显示 `Native` / `Hybrid` 标签、右侧仅显示对齐的 `★` 与时间；
  2. 推进 `loading_frame = 1` 重新渲染：检查 spinner 推进为 `⠙`；
  3. 发送 `ToggleFavorite`：检查 `/resume` 面板保持打开；
  4. 窄屏 `42×20` 渲染：检查无 panic 且保留标题。
- **期望结果**：
  - 视觉元素、动画帧推进、右侧仅收藏+时间、原地收藏与窄屏降级全部符合设计规范。
- **实测结果**：**PASS**（`v12_resume_option1_layout_spinner_favorites_and_narrow_degradation` 通过，实测渲染行示例：`❯ ⠋ Favorite Running Task ... ★ 1970-01-01`）。
