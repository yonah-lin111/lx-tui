# lx 会话工作目录切换（`change_directory` 工具与 `/cd` 命令）：实施任务清单

> 状态：**已合入 `dev`（`59ff6171`，完成 Phase 1–7、CLI/PTY 实机验证、Review 全量修复、`v43` 迁移顺延与 worktree 清理）**
> 对应设计：`docs/feature/lx-change-directory/design.md`
> 关联产出：`docs/feature/lx-change-directory/verification.md`、`docs/feature/lx-change-directory/review.md`
> 执行原则：按 Phase 顺序推进；同一 Phase 内互不耦合的子任务最多并行 3 个 subagent（`explore` / `simple-task` / `complex-task`）；每个 Phase 结束后先做精确校验，全部完成后执行全量 `cargo fmt` + `cargo clippy --all-targets -- -D warnings` + `cargo test`。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
| --- | --- | --- | --- |
| Phase 1 | 数据库 v42 迁移、`cwd_switch` CRUD、`/rewind` 回滚与 `/fork` 继承 | 无 | `complex-task`（DB 事务与测试） |
| Phase 2 | 工具契约、路径解析与 D3 分层授权、`ToolSurface`、`PROMPT_VERSION` 与沙箱提示 | 无 | 可与 Phase 1 并行 |
| Phase 3 | `agent_loop` 串行执行、`RwLock<SandboxPlan>` 同轮热更新与 `ExecHost` 适配 | Phase 2 | `complex-task` |
| Phase 4 | App 状态容器、`ApprovalState` 外部目录审批、`/cd` 命令与 `@` 提及根联动 | Phase 1, 2 | 可与 Phase 3 并行 |
| Phase 5 | 事件层全链路打通（Agent 工具审批闭环、手动 `/cd`、`/resume` 失效回退、子 Agent/BTW/shell cwd） | Phase 1, 3, 4 | `complex-task` |
| Phase 6 | `src/ui/main_content/lx/` UI 呈现（顶边路径、审批面板、工具卡、系统事件卡、英文文案） | Phase 4, 5 | 并行（UI + 文案） |
| Phase 7 | 端到端集成测试、规范文档同步与全量校验门禁 | Phase 6 | 主 Agent 校验与收尾 |

---

## Phase 1：数据库 Schema v42 与持久化层

### T1.1 Schema 迁移 v41 → v42
- **目标文件**：
  - `src/db/mod.rs`（`SCHEMA_VERSION = 42`，声明 `pub(crate) mod cwd_switch;`）
  - `src/db/migration/schema/recent.rs`（新增 `SCHEMA_V42_CWD_SWITCH`）
  - `src/db/migration.rs`（`migrate()` 挂接 `migrate_v42_cwd_switch()`，幂等加列 `agent_session.cwd` + 建表 `agent_cwd_switch` + `ensure_no_foreign_key_violation` + 推进 `user_version = 42`）
  - `src/db/chat/mod.rs`（`next_session_sequence` 的 `UNION ALL` 加入 `agent_cwd_switch`，再导出 `CwdSwitchCommit`、`CwdSwitchRecord`、`CwdSwitchSource`）
- **关键点**：
  - `agent_cwd_switch` 字段：`id, external_id UNIQUE, session_id FK ON DELETE CASCADE, sequence, from_cwd, to_cwd, source CHECK IN ('user','tool'), injected_prompt DEFAULT '', created_at_ms, UNIQUE(session_id, sequence)`。
  - 更新所有断言 `SCHEMA_VERSION` 的现有迁移测试。

### T1.2 新建 `src/db/cwd_switch.rs` 与 `src/db/cwd_switch/tests.rs`
- **目标文件**：
  - 新增 `src/db/cwd_switch.rs`
  - 新增 `src/db/cwd_switch/tests.rs`
- **核心接口**：
  1. `Database::session_cwd(&self, workspace: &Path, session_id: &str) -> Result<Option<PathBuf>>`
  2. `Database::set_session_cwd(&self, workspace: &Path, session_id: &str, cwd: Option<&Path>) -> Result<()>`
  3. `Database::cwd_switches(&self, workspace: &Path, session_id: &str) -> Result<Vec<CwdSwitchRecord>>`
  4. `Database::record_cwd_switch(&self, workspace: &Path, commit: &CwdSwitchCommit) -> Result<Option<CwdSwitchRecord>>`（使用 `write_transaction()`，`external_id` 前缀 `"csw"`）
  5. `pub(super) fn rollback_cwd_switch_in_tx(tx: &Connection, session_id: &str, target_sequence: i64, delete_conversation: bool) -> Result<()>`
  6. `pub(super) fn resolve_effective_cwd_for_fork(tx: &Connection, source_session: &str, source_cwd: Option<String>, boundary: i64) -> Result<Option<String>>`
  7. `pub(super) fn copy_cwd_switches_for_fork(tx: &Connection, source_session: &str, new_session_id: &str, start_seq: i64, boundary: i64) -> Result<()>`
- **验收测试**：空库升 v42、v41 旧库无损升级、同目录幂等不写重行、序列号与消息/权限切换严格递增、rewind 三种边界回滚、fork 边界推算与整会话复制。

### T1.3 接入 `rewind.rs`、`fork.rs` 与 `db/service`
- **目标文件**：
  - `src/db/chat/rewind.rs`（`commit_rewind` 事务中仅 2 行调用 `rollback_cwd_switch_in_tx`，严控 ≤ 1000 行）
  - `src/db/chat/fork.rs`（源会话查询加 `cwd` 列，调用 `resolve_effective_cwd_for_fork` 与 `copy_cwd_switches_for_fork`，严控 ≤ 1000 行）
  - `src/db/service.rs`（`RewindView` 新增 `cwd: Option<PathBuf>` 与 `cwd_switches: Vec<CwdSwitchRecord>`）
  - `src/db/service/chat.rs`（`load_rewind_view` 加载 `session_cwd` 与 `cwd_switches`；新增 `record_cwd_switch` / `set_session_cwd` 封装方法）
  - `src/db/service/chat_load.rs`（`load_chat_session_into_pane` 加载 `session_cwd` 与 `cwd_switches`，实现 **D8 失效目录自动回退启动目录 + 清理 DB 失效覆盖 + 弹 Warning Toast**）

---

## Phase 2：工具契约、路径解析与 D3 授权算法

### T2.1 新建 `src/chat/tools/cwd.rs` 与 `src/chat/tools/cwd/tests.rs`
- **目标文件**：
  - 新增 `src/chat/tools/cwd.rs`（并在 `src/chat/tools/mod.rs` 导出）
  - 新增 `src/chat/tools/cwd/tests.rs`
- **具体工作**：
  1. 定义 `ChangeDirectoryArgs { directory: String, reason: Option<String> }` 与严格校验的 `parse_change_directory_args`。
  2. 实现 `resolve_target_directory(current_cwd: &Path, raw: &str) -> Result<PathBuf, ToolFailure>`（`~` 展开、相对/绝对路径解析、存在性/目录校验、`fs::canonicalize`）。
  3. 实现 `CwdAuthorization`、`CwdAuthContext` 与 `classify_cwd_target(target, ctx)`（完整覆盖 D3 全部 7 条免批与外部判定，统一规范化防止软链/别名绕过）。
  4. 提供路径展示助手 `abbreviate_home(path: &Path) -> String` 与 `paths_same(a: &Path, b: &Path) -> bool`。

### T2.2 注册工具规格、`ToolSurface`、提示词与沙箱文案
- **目标文件**：
  - `src/chat/tools/schema.rs`（`TOOLS: [ToolSpec; 20]` 新增 `change_directory` 及 `change_directory_parameters()`；更新 `schema/tests.rs` 工具数量断言）
  - `src/chat/tools/types.rs`（`ToolExecutionResult::ChangeDirectory { from, to, changed, reason }`；确认 `PARALLEL_SAFE_TOOL_NAMES` 不含 `change_directory`）
  - `src/chat/tools/output.rs`（补齐 `format_for_model`、`to_summary`、`to_result_json` 对 `ChangeDirectory` 的处理）
  - `src/chat/tools/sandbox_gate.rs`（`outside()` 报错文案增加调用 `change_directory` 引导；检查并同步 `sandbox_gate/tests.rs`）
  - `src/chat/agent/mod.rs`（`MAIN_TOOLS` 19、`HYBRID_MAIN_TOOLS` 20、`EXEC_MAIN_TOOLS` 18；子 Agent 与 `BTW_TOOLS` 保持不变）
  - 新增 `src/chat/agent/cwd_switch.rs`（`render_cwd_switch_update` 生成英文 `<system-update>` 正文）
  - `src/chat/prompt.rs`（`PROMPT_VERSION = "lx-22"`，在 `# Tools` 段加入 `change_directory` 与搬家语义说明；同步 `prompt/tests.rs`）
  - `src/chat/context/mod.rs` & `src/chat/context/switches.rs`（`AssemblyInput` 增加 `cwd_switches`，`collect_retained_updates` 按 `order = 2` 合并非空 `injected_prompt`）

---

## Phase 3：`agent_loop` 同轮热更新与 `ExecHost` 适配

### T3.1 `ModelContext` 与 `AgentTools` 支持同轮热替换 `cwd` / `SandboxPlan`
- **目标文件**：
  - `src/chat/agent_loop/context.rs`（新增 `pub(super) fn set_cwd(&mut self, cwd: PathBuf)`）
  - `src/chat/agent_loop/tool_executor.rs`（`sandbox_plan(&self) -> Option<SandboxPlan>`，新增默认空实现 `fn update_sandbox_plan(&self, _plan: SandboxPlan) {}`）
  - `src/chat/agent_loop/executor.rs`（`AgentTools.sandbox` 改为 `Arc<std::sync::RwLock<SandboxPlan>>`，实现 `sandbox_plan()` 短读锁克隆与 `update_sandbox_plan()` 短写锁替换）
  - `src/chat/agent_loop/sandbox_decision.rs`（适配 `Option<SandboxPlan>` 返回值）

### T3.2 `AgentHostRequest::ChangeDirectory` 与串行工具分派
- **目标文件**：
  - 新增 `src/chat/agent_loop/cwd_switch.rs`（定义 `ChangeDirectoryHostOutcome` 与 `execute_change_directory` 串行处理器）
  - `src/chat/agent_loop/mod.rs`（`AgentHostRequest` 新增 `ChangeDirectory`，`AgentHost` 新增默认异步方法 `change_directory(...)`，串行分派中对 `call.name == "change_directory"` 委托给 `cwd_switch::execute_change_directory`）
  - `src/chat/sandbox.rs`（`SandboxApprovalKind::ChangeDirectory` 与 `SandboxApprovalRequest.from_cwd: Option<String>`）

### T3.3 `ExecHost`（`lx exec` 无头 CLI）接入
- **目标文件**：
  - `src/chat/agent/exec/runner.rs`（`ExecRunner::handle_host` 处理 `AgentHostRequest::ChangeDirectory`：解析目标目录 + D3 判定，内部免批则写 DB + 重建 `exec_sandbox_plan` + 回执 `Moved`，外部目录回执 `Rejected(SandboxDenied)`）
  - 补充 `agent_loop` 单元测试：验证同轮 `[change_directory, write]` 立刻生效、旧目录写立刻被拒、`read` 仍可跨目录读、`read-only` 下切后仍不可写、外部拒绝后原目录不变。

---

## Phase 4：App 状态、审批模型与 `/cd` 斜杠命令

### T4.1 会话目录状态容器与 `AppState` 统一查询
- **目标文件**：
  - 新增 `src/app/state/lx/cwd_switch.rs`（`CwdSwitchNoticeView`、`LxCwdSwitch { active_cwd, approved_external_dirs, switches, expanded }`、折叠切换与 reset 方法）
  - `src/app/state/lx.rs`（新增字段 `pub cwd_switch: LxCwdSwitch`；`reset_session_sandbox_state` 或新会话重置路径一并清理 `cwd_switch`）
  - `src/app/state.rs`（新增 `pub fn session_cwd_for_pane(&self, id: PaneId) -> Option<PathBuf>`）
  - `src/app/state/lx/chat/tool_view.rs`（新增 `CwdToolDetailView` 与 `ToolDetailView::Cwd`）
  - `src/app/state/lx/chat/queries.rs`（`is_summary_collapsible_tool_name` 排除 `"change_directory"`）
  - `src/app/state/lx/chat/cards.rs`（`CardTarget` 新增 `CwdSwitch { switch_id: String }`，供点击展开/收起 `/cd` 系统提示卡）

### T4.2 审批状态与 `/cd` 命令（严格对齐 `/rename`）
- **目标文件**：
  - `src/app/state/lx/approval.rs`（`sandbox_options` 为 `SandboxApprovalKind::ChangeDirectory` 生成 `Approve & move` / `Allow all for this session` / `Deny`）
  - `src/app/state/lx/slash.rs`（`SlashCommand::Cd`，`ALL` 加入 `Cd`，`aliases = &["dir", "cwd"]`，`echo_prefix = Some("/cd ")`，`argument_hint = Some(text::LX_CD_ARG_HINT)`）
  - `src/app/state/lx/slash/parse.rs`（`active_argument_hint_for` 加入 `SlashCommand::Cd`；新增 `parse_cd_command`）
  - `src/app/effects.rs`（新增 `Effect::ChangeSessionCwd`）
  - 新增 `src/app/update/chat/cwd_switch.rs`（`apply_session_cwd_switched`、`set_cwd_switches`、`toggle_cwd_switch`、`sync_session_cwd_after_rewind`）
  - `src/app/update/chat/slash.rs` & `src/app/update/chat/mod.rs`（`try_submit_cd_command`、standalone 检查提示、忙碌态拦截、空参数重置/提示；`try_send` 接入）
  - `src/app/update/pane/popups.rs`（`lx_mention_root_for_pane` 对 `PaneView::Lx` 优先返回 `pane.lx.cwd_switch.active_cwd`）

---

## Phase 5：事件层全链路闭环

### T5.1 新建 `src/event/chat/cwd_switch.rs`（工具切换 + 异步审批 + 手动 `/cd`）
- **目标文件**：
  - 新增 `src/event/chat/cwd_switch.rs`
  - `src/event/chat/host.rs`（`AgentHostEvent` 新增 `ChangeDirectory` 与内部完成回执事件 `FinishChangeDirectory`）
  - `src/event/chat/mod.rs`（`handle_agent_host_event` 新增分发；`btw` 分支拒绝 `ChangeDirectory`；顺手保持文件不超 1000 行）
  - `src/event/chat/approval.rs`（支持 `SandboxApprovalKind::ChangeDirectory` 通过独立内部审批回调路由，不误写 `sandbox_exact_rules` / `sandbox_prefix_rules`）
- **具体工作**：
  1. `handle_tool_change_directory`：在 `spawn_blocking` 中解析目录 + 获取同仓库 `git worktree` 列表 → 回到事件循环判定 D3 → 若需审批则挂入 `ApprovalState` 等待回执，审批通过后把目标加入 `approved_external_dirs` → 写 DB（`source = Tool`）→ 更新 `AppState`（`active_cwd`、`@` 提及根、`project_root`）→ 按 `effective_sandbox_for_pane` + `exact/prefix rules` 重建 `SandboxPlan::for_turn(&effective, &to)` → 回执 `Moved`。
  2. `handle_manual_cd`：响应 `Effect::ChangeSessionCwd`，后台解析目标目录 → 失败弹 Danger Toast 且保留用户输入 → 成功清空输入、更新 `active_cwd` 并加入 `approved_external_dirs`、更新 `@` 提及根与 `project_root` → 若已有 `session_id` 则写 DB（`source = User` + `render_cwd_switch_update`）并广播同步同会话全部窗格的 `cwd_switches` → 弹 Default Toast。

### T5.2 接入 turn 启动、工具详情、回滚、子 Agent、BTW 与用户 Shell
- **目标文件**：
  - `src/event/chat/stream_start.rs`：
    - 使用 `state.session_cwd_for_pane(key.pane)` 作为 `prepare_turn(request, session_cwd)`、`SandboxPlan::for_turn` 与 `<environment_context>` 的 `<cwd>`，保留 `workspace_cwd_for_pane` 作为 `<workspace_root>`；
    - 把 `pane.lx.cwd_switch.switches` 传入 `AssemblyInput.cwd_switches`；
    - 若草稿态预设了 `active_cwd` 且刚创建新会话，在 `begin_turn` 后持久化 `agent_session.cwd`。
  - `src/event/chat/tool_calls.rs`（`detail_of` 解码 `ChangeDirectory` 的 `result_json` 为 `ToolDetailView::Cwd`）
  - `src/event/chat/rewind.rs`（应用 `RewindView.cwd` 与 `cwd_switches`，清空 `approved_external_dirs`，刷新 `@` 提及根与 `project_root`）
  - `src/event/chat/subagent/runner.rs`（`spawn` 与 `schedule_next_queued_input_with_done` 改用 `state.session_cwd_for_pane(key.pane)`，落实 D5）
  - `src/event/chat/btw/run.rs` & `src/event/chat/user_shell.rs`（统一改用 `state.session_cwd_for_pane(pane)`）

---

## Phase 6：`src/ui/main_content/lx/` 界面呈现与英文文案

### T6.1 英文文案与样式集中定义
- **目标文件**：
  - `src/ui/text.rs`（`LX_CD_COMMAND_DESC`、`LX_CD_ARG_HINT = "[path]"`、`LX_CD_STANDALONE_FAILED`、`LX_CD_BUSY`、`LX_CD_EMPTY_AT_STARTUP`）
  - `src/ui/text/agent.rs`（`VERB_CHANGE_DIR = "Change directory"`、`CWD_TOOL_FROM_LABEL = "from:"`、`CWD_TOOL_TO_LABEL = "to:"`、`CWD_TOOL_REASON_LABEL = "reason:"`、`CWD_TOOL_UNCHANGED = "already in directory"`）
  - `src/ui/text/sandbox.rs`（`LX_APPROVAL_CHANGE_DIR`、`LX_APPROVAL_FROM_LABEL`、`LX_APPROVAL_TO_LABEL`、`LX_APPROVAL_APPROVE_MOVE`、`LX_CWD_SWITCH_NOTICE_TITLE`、`cwd_switch_notice_title/head/transition`、`cwd_switched_toast`、`cwd_missing_reverted_toast`）
  - `src/ui/style/lx.rs`（`lx_cwd_switched()` 语义样式函数）

### T6.2 输入框顶边路径与外部审批上下文
- **目标文件**：
  - `src/ui/main_content/lx/input.rs`（新增 `draw_cwd_label` / 联合布局 `draw_top_rule_labels`：右侧先排权限标签，左侧保留 1 格 `─` 绘制 `~` 缩写与中间省略后的当前路径，与右侧至少隔 2 列 `─`，窄屏自动退让；未切离 `muted`，切离 `lx_cwd_switched()`）
  - `src/ui/main_content/lx.rs`（在 `build_with_paste_items` 与 `build_chat` 传入当前会话 `cwd` 与 `is_switched` 标志；禁止在渲染层做 IO）
  - `src/ui/main_content/lx/approval.rs`（新增 `change_directory_context` 渲染 `From:` / `To:`（emphasized）/ `Reason:` 与 `LX_APPROVAL_CHANGE_DIR` 标题）

### T6.3 工具卡片与 `/cd` 系统切换卡片（已完成）
- **目标文件**：
  - 新增 `src/ui/main_content/lx/history/tool/cwd.rs`（渲染 `ToolDetailView::Cwd`：`■ Change directory` 标题 + 直接展开树体，首行浅黄显示 `├─ reason:`，其后压暗显示 `├─ from:` / `└─ to:`，无折叠点击面且 `^o` 为 no-op）
  - `src/ui/main_content/lx/history/tool.rs`、`tool/header.rs`、`tool/group.rs`、`app/update/chat/process.rs`（分派 `ToolDetailView::Cwd`、`verb_label`、`is_groupable` 排除 `"change_directory"`、`^o` / `Alt+↑/↓` 排除）
  - 新增 `src/ui/main_content/lx/history/cwd_switch.rs`（复用 `SystemCard` 渲染 `◆ Working directory`）
  - `src/ui/main_content/lx/history/source.rs`、`timeline.rs`、`snapshot.rs`、`snapshot/switches.rs`、`paint.rs`、`cards.rs`、`cache/signature.rs`、鼠标点击路由 `history_hit.rs`（接入 `CwdSwitch`，仅渲染 `source == User` 的时间线项，支持点击展开/收起）

---

## Phase 7：专项测试、文档同步、实机验证与 Review 修复（已完成）

### T7.1 专项测试与新增真实 PTY E2E 测试补齐
- `src/ui/main_content/lx/input/tests.rs`：顶边路径 muted/accent 切换、窄屏中间省略与隐藏让位、`/cd ` 幽灵提示 `[path]` 渲染。
- `src/ui/main_content/lx/tests/` & `src/ui/main_content/lx/history/`：`Directory switch approval` 审批面板、`■ Change directory` 直接展示与颜色、`◆ Working directory` 系统卡片点击展开与连续合并 `xN`。
- `src/event/chat/tests/`：`cwd_switch.rs`、`cwd_switch_lifecycle.rs`、`user_shell.rs`（含草稿态 `/cd` 首轮落库、同轮热替换、`/resume` 缺失目录回退、`/rewind` 与 `/fork`、`runtime_for` DB 工作区键、子 Agent `cwd` 冻结、活跃态失效目录自动回退、`draft_revision` 并发保护）。
- 新增隔离 PTY 真实二进制 E2E 套件 `tests/lx_cwd_switch_e2e.rs`（V10–V15，6 passed）及真实 CLI + 默认模型实机验证（V01–V09，见 `verification.md`）。

### T7.2 规范文档同步、Review 闭环与全量校验
- 更新 `docs/standards/tui-design-requirements.md` 与 `docs/standards/lx-message-block-display.md`。
- 完成代码评审与 P1–P3 全部修复并产出 `docs/feature/lx-change-directory/review.md` 与 `docs/feature/lx-change-directory/verification.md`。
- 执行完整验证门禁（`rtk` 封装）：
  1. `cargo fmt --check` → 通过
  2. `cargo clippy --all-targets -- -D warnings` → 0 errors
  3. `cargo test --lib`（7363 passed）+ `cargo test --test lx_cwd_switch_e2e`（6 passed）
