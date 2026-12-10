# 实施任务清单（Task Breakdown）

> 状态：Phase 1–7 全部完成并已合并至 `dev`
> 对应设计文档：`docs/feature/lx-background-tasks-shell-ctrl-b-and-md-panel/design.md`
> 执行原则：用户审核确认 `design.md` 与 `task.md` 后再开始编码；按 Phase 顺序实施，每个 Phase 完成后运行对应定向测试；严禁生产代码出现 `unwrap()` / `expect()`，严禁单文件超过 1000 行。

---

## Phase 1：后台汇报数据模型与统一 XML 格式化

- [x] **1.1 新增 `src/chat/background_result.rs`**
  - 定义 `BackgroundResultKind`（`Subagent` / `External` / `Shell`，`#[serde(rename_all = "snake_case")]`，`Default = Subagent`）、`BackgroundResultEntry`、`StillRunningItem`。
  - 实现 XML 属性转义与 `render_background_results(entries, still_running) -> String`，产出与 `opencode-v2` 一致的 `<background-result kind="..." id="..." state="..." ...>...</background-result>` 文本及可选 `Background work still running:` 尾部清单。
  - 在 `src/chat/mod.rs` 导出 `background_result`。
  - 编写单元测试：单条汇报、多条混合汇报（subagent + external + shell）、XML 特殊字符转义、含/不含 `still_running`。
- [x] **1.2 向后兼容扩展 `SubagentReportView` 与汇报卡渲染**
  - 在 `src/chat/agent/report.rs` 为 `SubagentReportView` 增加 `background_kind()` 与 `shell_report()` 构造，兼容既有 `subagent_report_json` 持久化（无 DB schema 迁移）。
  - 在 `src/ui/main_content/lx/history/report.rs` 增加 `BackgroundResultKind::Shell` 的标题与元信息渲染（保持压暗 markdown 展开规范），补充对应单测。

---

## Phase 2：Subagent / External 去阻塞化与统计栏恢复

- [x] **2.1 移除模型工具面上的 `wait_agent` 与 `hybrid_agent(action="wait")`**
  - `src/chat/tools/subagent.rs` & `src/chat/tools/schema.rs`：不再向模型注册 `wait_agent`；更新 `spawn_agent_spec()` 描述，明确后台异步运行与 `<background-result>` 通知机制，禁止轮询。
  - `src/chat/hybrid/schema.rs` & `src/chat/hybrid/parse.rs`：从 `hybrid_agent` schema 移除 `wait` 动作及相关参数；更新描述；对模型幻觉调用 `wait` 返回清晰的英文引导错误。
  - `src/chat/agent_loop/executor.rs`（或 subagent 分派入口）：对幻觉调用 `wait_agent` 返回同样的英文引导错误；保留历史卡片回放代码（`history/tool/subagent.rs`、`history/tool/hybrid.rs`）。
- [x] **2.2 Headless `exec` 模式异步收口**
  - `src/chat/agent/exec/`：当主模型返回 `Final` 且仍有运行中子 agent 或未投递汇报时，由 `exec` 宿主自动等待下一批完成并注入 `<background-result>` 继续主循环，直至全部任务完成且主模型给出最终答复。
- [x] **2.3 更新系统提示词与测试**
  - `src/chat/prompt.rs`：更新后台任务说明（英文），明确 `<background-result>` 为 harness 通知、禁止模型复述标签、支持单/多汇报处理、等待期间可结束回复响应用户输入。
  - 更新 `src/chat/prompt/tests.rs` 及工具 schema 单测。
- [x] **2.4 恢复后台运行期间消息下方的模型名与统计栏**
  - 修改 `src/ui/main_content/lx/history/snapshot/tail.rs`：移除 `!source.subagents_running && !followed_by_report` 限制，仅保留 `!followed_by_steer`，使每条已结束的 assistant 消息均显示模型名与统计行。
  - 更新 `src/ui/main_content/lx/history/tests/` 中相关断言，补充“后台 subagent/external/shell 运行中仍显示当前已完成消息统计栏”的回归测试。

---

## Phase 3：Shell（`exec_command` / `write_stdin` / `!cmd`）后台化、自动汇报与 `Ctrl+B`

- [x] **3.1 `exec_command` Schema 与 `ProcessHandle` / `ProcessManager` 改造**
  - `src/chat/tools/schema.rs` & `src/chat/process/mod.rs`：`ExecArgs` 增加 `background: bool`（默认 `false`），移除模型可见 `yield_time_ms`（解析层兼容忽略），更新 `timeout_ms` 与 `write_stdin` 描述。
  - `src/chat/process/manager/handle.rs`：增加 `backgrounded`、`report_emitted`、`background_reason`、`background_notify` 及原子切换方法 `try_mark_backgrounded(reason)`、`try_claim_background_report()`。
  - `src/chat/process/manager/mod.rs`：
    - `exec_observed` 按 `args.background` 分流：
      - `background == true`：立刻标记 `Explicit` 后台、按需挂后台 `timeout_ms` 强杀定时器、立即返回 `running` + 英文不轮询提示。
      - `background == false`：调用 `wait_foreground` 等待至完成或前台超时（默认 120s）或 `background_notify`（`Ctrl+B`）；超时或 `Ctrl+B` 时**不杀进程**、标记后台并返回部分输出与后台提示。
    - 新增 `background_foreground_processes(&self)`。
- [x] **3.2 后台 Shell 退出自动入队汇报**
  - `src/event/chat/mod.rs`（`ChatStreams`）：新增 `pending_shell_reports` 与 `PendingShellReport` 结构。
  - `src/event/chat/process_events.rs`：进程进入终态时，若为 Agent `exec_command` 且 `handle.is_backgrounded()` 且 `handle.try_claim_background_report()` 成功，入队 `pending_shell_reports` 并调用统一协调器尝试投递。
- [x] **3.3 `Ctrl+B` 快捷键与 `!cmd` 切后台支持**
  - `src/app/actions.rs`：`LxInput` 新增 `BackgroundShell`；`Effect` 新增 `BackgroundRunningShell { pane: PaneId }`。
  - `src/input/mod.rs`：`lx_input_key` 映射 `Ctrl+B` → `LxInput::BackgroundShell`；补充 `src/input/process_keys.rs` 单测。
  - `src/app/state/lx/chat/shell.rs`：`UserShellView` 新增 `backgrounded: bool`；区分前台运行中 `!cmd` 和已切后台 `!cmd`。
  - 新增 `src/app/update/chat/background.rs`：处理 `LxInput::BackgroundShell`，支持同时切后台 Agent `exec_command` 和用户 `!cmd`，在 lx 窗格内显示 toast。
  - `src/app/update/pane.rs` & `src/event/chat/mod.rs`：接入 `BackgroundShell` 与 `Effect::BackgroundRunningShell`。
  - `src/ui/text/agent.rs`、`src/ui/main_content/lx/chat_bar.rs`：前台运行中命令（含 `!cmd`）在底栏展示英文 `ctrl+b background` 提示。

---

## Phase 4：统一后台汇报协调器与忙碌期 Steer 注入

- [x] **4.1 新增 `src/event/chat/background_reports.rs`**
  - 统一实现 `has_pending_for_session`、`collect_pending`、`mark_non_db_delivered`、`collect_still_running_all`、`drain_if_idle`。
  - 合并 `subagent` + `external` + `shell` 为单次 `CollectedBackgroundBatch`（产出 `<background-result>` XML + `Vec<SubagentReportView>`）。
  - 重构 `src/event/chat/subagent/settle.rs`、`src/event/chat/hybrid/settle.rs`、`src/event/chat/subagent/mod.rs` 委托至 `background_reports::drain_if_idle`。
- [x] **4.2 忙碌期 Step 边界 Synthetic Steer 批量注入**
  - `src/event/chat/host.rs`（`HasPendingSteers`）：同时检测用户 `pending_steers` 与 `background_reports::has_pending_for_session`（`!main_stopped`）。
  - `src/db/chat/steer.rs`：新增 `begin_steer_report_turn`，单事务原子落库汇报消息并标记 delivered。
  - `src/event/chat/steer.rs::deliver`：支持忙碌期后台汇报 synthetic steer 注入与用户 steer 协同。
  - 编写端到端验证测试（`src/event/chat/tests/background_tasks_verification.rs`）与 `verification.md`。

---

## Phase 5：`lx` 输入框 Markdown 命令面板改造（对齐 `@` / `/` 与最大宽度）

- [x] **5.1 状态与更新层补齐**
  - `src/app/state/lx/panels.rs`：补充 `panel_set_active(&mut self, index: usize) -> bool` 与 `panel_scroll(&mut self, delta: isize, visible_rows: usize) -> bool`。
  - `src/app/update/pane/popups.rs`：补充 `hover_lx_panel`、`select_lx_panel`、`scroll_lx_panel`。
- [x] **5.2 渲染层迁移至 `CommandPanelView`**
  - 新增 `src/ui/main_content/lx/block_panel.rs`：复用 `super::input_rect(area, lx)` 与 `CommandPanelView { borderless: true, placement: PanelPlacement::Above, width: Some(input.width), max_height: Some(cap) }`，导出 `layout`、`item_at`、`render`（`PanelLayout { rect, start, visible_rows }`）。
  - 删除 `src/ui/main_content/lx/panels.rs` 中的 `panel_width`、`draw_panel`、`draw_box`；更新 `command_panel_contains`。
  - 删除 `src/ui/main_content/lx/page_layout.rs` 中的 `out.panel` 与 `src/ui/main_content/lx.rs` 的 `Grid` 绘制；在 `lx.rs` `Buffer` 阶段接入 `block_panel::render`。
- [x] **5.3 鼠标交互接入**
  - `src/event/mouse/press/lx.rs`、`hover.rs`、`wheel.rs`：接入点击、悬停、滚轮交互。
- [x] **5.4 面板测试更新与补充**
  - 更新 `src/ui/main_content/lx/tests/slash_panels.rs` 并补充鼠标点击、悬停、滚轮与 BTW composer 测试。

---

## Phase 6：补充需求（统一 Steer、Daemon 实时投影、后台控制与状态行）

- [x] **6.1 统一 `delivery: "steer" | "queue" | "interrupt"` 与 ACP 两阶段串行切换**
- [x] **6.2 Daemon 流中 steer 转发、可撤回 `steer_id` 与 `Esc` 409 处理**
- [x] **6.3 `DaemonEvent::TurnSegmentStarted`、`subagent_report_json`、`is_steered` 与实时投影修复**
- [x] **6.4 状态行 `1 external` / `N externals` 计数与 `ExternalAgentRunView::elapsed_ms` `Idle` 冻结 + Daemon 空闲 TTL 回收**
- [x] **6.5 Daemon 后台任务控制转发（`POST /api/sessions/:sid/background/control`）**

---

## Phase 7：Code Review（`review.md` P0–P3）问题修复

- [x] **7.1 P0 修复**：`TurnSubmitted` 消费 `promoting_steers`；消除 `SteerAccepted` 竞态丢消息；补齐 Daemon 进程列表查询与 `background_tasks` 同步。
- [x] **7.2 P1 修复**：`BlockPanel` BTW 兼容；前台 `!cmd` `ctrl+b background` 提示；Subagent steer `notify_parent` 透传；Subagent 后台 shell 汇报去空转；`daemon_steer_ids` 同步清理；重连分段状态恢复；Daemon 重启 `last_seq` 重置。
- [x] **7.3 P2 修复**：忙碌态汇报同步 `report_delivered`/`has_undelivered_report` 与取消 `MAX_MESSAGE_BYTES` 拦截；`TurnSegmentStarted.is_steered` 显式标记；`BackgroundControl` 窗格隔离；5 个超 1000 行生产文件拆分。
- [x] **7.4 P3 修复**：`exec_command` 终态占坑防双重汇报；清理 `hybrid_agent` / `list_agents` `wait` 残留；ACP 连续 steer 拼接位置；删除 `HistorySource::subagents_running` 死字段。

---

## 验证矩阵

### 自动化校验（按影响范围执行）
1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. 定向单元测试与集成测试：
   - `cargo test background_result`
   - `cargo test subagent`
   - `cargo test hybrid`
   - `cargo test process`
   - `cargo test steer`
   - `cargo test history::tests`
   - `cargo test slash_panels`
   - `cargo test input::`
4. 全量测试确认无回归：`cargo test`

### 用户手工 TUI 验证（`cargo run`）
1. 派发 1 个或多个 subagent / external agent：确认模型不再卡在 `until done`，主回复结束后消息下方立刻显示模型名与统计栏；等待期间可随时输入新问题并立即得到回答；后台完成后自动以折叠汇报卡呈现并由模型继续处理（单汇报 / 多汇报合并）。
2. 让模型执行耗时 shell（如 `sleep 20 && echo ok`）：
   - 按 `Ctrl+B` 确认立刻切入后台、不杀进程、工具卡片变为后台态、底栏提示消失、20s 后自动汇报给模型；
   - 测试显式 `background: true` 立即返回并在完成后自动汇报；
   - 测试用户 `!sleep 15 && echo hi` 按 `Ctrl+B` 切后台后可立即发送普通聊天，结束后写入历史但不自动触发模型回复。
3. 在 `lx` 主输入框（及 BTW 输入框）输入 `#` / `-` / ```` ``` ```` 触发 Markdown 命令面板：确认样式与 `@` / `/` 一致（无边框、顶部蓝线、`❯` 标记、宽度与输入框等宽），且键盘上下/回车/Tab/Esc 与鼠标悬停/点击/滚轮全部正常。
