# lx Hybrid Agent — 详细执行任务拆解 (`task.md`)

- **关联设计**：[`design.md`](design.md) · [`review.md`](review.md) · [`verification.md`](verification.md)
- **执行状态**：**Phase 1–8 与评审修复（T8.6）全部完成，并已合并至 `dev`**（合并提交 `332bbb24`；临时工作区 `.worktrees/lx-hybrid-agent`、分支 `feat/lx-hybrid-agent` 及隔离开发库已清理）。
- **并行与委派策略**：按依赖分层推进，可并行子任务最多同时委派 **3** 个 subagent（按难度分配 `simple-task` / `medium-task` / `complex-task`），避免编辑同一文件冲突；每个阶段完成后执行局部精确验证，收尾执行全量 `cargo fmt` + `cargo clippy --all-targets -- -D warnings` + `cargo test`。

---

## Phase 1：基础原语、领域模型与数据库迁移（可 3 路并行）

> **阶段目标**：落地跨平台进程组清理原语、`src/chat/hybrid/` 完整领域/协议/适配器/工具契约、以及 SQLite `v38 → v39` 持久化层。三组任务文件完全不相交，可并行委派执行。

### T1.1 跨平台进程组隔离原语（`simple-task`）
- **改动文件**：
  - 新建 `src/platform/process_group.rs`
  - 修改 `src/platform/mod.rs`（导出 `configure_isolated_process_group`、`terminate_process_group`、`force_kill_process_group`）
- **关键验收点**：
  - Unix 路径通过 `#[cfg(unix)]` 使用 `libc::setpgid(0, 0)` 与 `libc::kill(-pgid, SIGTERM/SIGKILL)`，安全注释完备；
  - 非 Unix 路径有清晰兜底，不引入 `cfg(target_os)` 到非 `platform/` 模块；
  - 补充单元测试验证子进程及其孙进程能被整组回收（Unix）。

### T1.2 Hybrid 领域模型、适配器注册表、工具 Schema/解析与 ACP 双向客户端（`complex-task`）
- **新建文件**：
  - `src/chat/hybrid/mod.rs`（常量、`ExternalAgentStatus`、`HybridOp`、`HybridOutcome`、`ExternalTranscriptItem`、错误码）
  - `src/chat/hybrid/adapters.rs`（`ExternalAgentSpec`、`EXTERNAL_AGENT_SPECS` 首期内置 `opencode`、`ExternalAgentCatalogEntry`、`discover_catalog_with`）
  - `src/chat/hybrid/schema.rs`（`hybrid_agent_spec()` 严格 `additionalProperties: false`、全英文文档、`enrich_hybrid_tool_decl`）
  - `src/chat/hybrid/parse.rs`（`parse_hybrid_op(&Value)` 逐动作严格参数校验）
  - `src/chat/hybrid/acp/mod.rs`
  - `src/chat/hybrid/acp/protocol.rs`（JSON-RPC 2.0 NDJSON 帧、`initialize`/`session/new`/`session/load`/`session/set_config_option`/`session/prompt`/`session/cancel`/`session/close`、`session/update` 解析、`session/request_permission` 解析与响应编码）
  - `src/chat/hybrid/acp/client.rs`（`AcpClient`、`AcpChildGuard`、`AcpEvent`、读写双任务、5 步防孤儿 `shutdown()` + `Drop` 强杀兜底）
  - `src/chat/hybrid/tests.rs` & `src/chat/hybrid/acp/tests.rs`
- **改动文件**：
  - `src/chat/mod.rs`（声明 `pub mod hybrid;`）
- **关键验收点**：
  - 生产代码零 `unwrap()`/`expect()`；单文件均控制在 500 行左右、远低于 1000 行上限；
  - 用 mock stdio 脚本单测覆盖全生命周期：`initialize` → `session/new` → 流式 `session/update`（thought/text/tool_call）→ `session/request_permission` 回传 → `session/cancel` → `session/close` → `shutdown()` 强杀卡死进程。

### T1.3 SQLite `v38 → v39` 迁移与 `agent_external_run` DAO（`medium-task`）
- **新建文件**：
  - `src/db/migration/schema/v39_hybrid_external.rs`（`SCHEMA_V39_HYBRID_EXTERNAL` DDL + 索引）
  - `src/db/chat/hybrid.rs`（`ExternalRunRecord` 及 `upsert_external_run`、`update_external_run_state`、`list_external_runs`、`get_external_run`、`recover_stale_external_runs`）
  - `src/db/chat/hybrid/tests.rs`
- **改动文件**：
  - `src/db/mod.rs`（`SCHEMA_VERSION = 39`）
  - `src/db/migration/schema/mod.rs`（导出 `SCHEMA_V39_HYBRID_EXTERNAL`）
  - `src/db/migration.rs`（新增 `if version < 39 { self.migrate_v39_hybrid_external()?; }`）
  - `src/db/chat/mod.rs`（声明 `mod hybrid; pub use hybrid::ExternalRunRecord;`）
  - `src/db/tests.rs`（补充 v38→v39 迁移与幂等性断言）
- **关键验收点**：
  - 不重建旧表，保留全量旧库升级路径；外键 `ON DELETE CASCADE` 通过 `ensure_no_foreign_key_violation` 校验；
  - `cargo test db::` 全绿。

---

## Phase 2：工具面接入、Agent Loop 宿主握手与 Hybrid 入口状态（可 2 路并行）

> **阶段目标**：将 `hybrid_agent` 接入 `ToolSurface::HybridMain` 与 `AgentHost`；打通 `LxEntry::Hybrid` 入口、引用语法 `@[refer-external]`、`@` `External` Tab 纯状态机与 `ExternalAgentsState` / `TaskTab::External` / `StopAvailability` 纯状态模型。

### T2.1 工具面、`AgentLoop` 与 `ToolExecutionResult` 接线（`medium-task`）
- **改动文件**：
  - `src/chat/agent/mod.rs`（新增 `ToolSurface::HybridMain`、`HYBRID_MAIN_TOOLS: [&str; 19]`；保持 `MAIN_TOOLS` 18 项不变）
  - `src/chat/tools/schema.rs`（`TOOLS` 增至 19 项；新增 `turn_tools_with_hybrid`；确保 `tools_for(ToolSurface::Main)` 仍精确返回 18 项）
  - `src/chat/tools/schema/tests.rs`（补充 `ToolSurface::HybridMain` 与 `hybrid_agent` 严格 schema 断言）
  - `src/chat/tools/types.rs`（`ToolExecutionResult::Hybrid(Box<HybridOutcome>)`）
  - `src/chat/tools/output.rs`（`Hybrid` 变体的 `format_for_model` / `to_summary` / `to_result_json`）
  - `src/chat/events.rs`（`RequestPurpose::HybridChat` → `ToolSurface::HybridMain`）
  - `src/chat/agent_loop/mod.rs`（`AgentHostRequest::HybridAgent`、`AgentHost::hybrid_agent`、串行工具分派识别 `HYBRID_TOOL_NAME`）
- **关键验收点**：
  - `Native` 18 工具顺序、名称、`PROMPT_VERSION` 零变化；
  - `agent_loop` 单测验证 `HybridChat` 允许调 `hybrid_agent`，`Chat`（Native）拒绝调 `hybrid_agent`。

### T2.2 App 纯状态层：`LxEntry::Hybrid`、`ReferKind::External`、`MentionTab::External`、`ExternalAgentsState`、`TaskTab::External`、`StopAvailability`、`Effect`（`complex-task`）
- **新建文件**：
  - `src/app/state/lx/hybrid.rs`（`ExternalAgentRunView`、`ExternalAgentsState`、`ExternalAgentMentionEntry`）
  - `src/app/state/lx/chat/hybrid_view.rs`（`HybridToolDetailView`，含 `from_arguments` / `from_outcome_value`）
  - `src/app/state/lx/mention/external.rs`（`External` Tab 候选过滤、存活实例置顶排序、确认插入文本生成）
  - `src/app/update/chat/hybrid.rs`（Hybrid 外部实例投影、卡片回填、TaskPage External 导航/停止更新）
  - `src/app/update/chat/tests/hybrid.rs`
- **改动文件**：
  - `src/app/markdown/refer.rs` & `src/app/markdown/refer_shortcut.rs`（新增 `ReferKind::External` / `"refer-external"`）
  - `src/chat/prepare.rs` & `src/chat/prepare/web.rs`（`ReferKind::External` 放行文本语法糖 / AiWeb 拦截）
  - `src/app/prompt/mention.rs`（新增 `MentionTab::External`、`HYBRID_ALL: [Self; 6]`，右侧 `Prompt` 维持 4 项）
  - `src/app/state/lx.rs`（`LxEntry::uses_local_chat()`、`LxEntry::is_hybrid()`、`Lx.external_agents`、`clear_external_agents()`、`agent_state()` 计入外部运行数）
  - `src/app/state/lx/panels.rs`（`mention_tabs()` 对 `Hybrid` 返回 `HYBRID_ALL`；同步外部存活实例与目录快照）
  - `src/app/state/lx/mention.rs`（接入 `external_catalog` / `external_runs` 与 `mention/external.rs`）
  - `src/app/state/lx/chat/tool_view.rs`（`ToolDetailView::Hybrid(HybridToolDetailView)` 与 `hybrid_agent` 解码分支）
  - `src/app/state/lx/task.rs`（`TaskTab::External`、`TaskTab::tabs_for(entry)`、`external_window` / `external_focus` / `external_scroll`）
  - `src/app/state/lx/stop.rs` & `src/app/update/chat/stop.rs`（`StopAction::ExternalAgents`、`StopAvailability.external_agents`）
  - `src/app/effects.rs`（新增 `LoadExternalAgents`、`StopExternalAgents`、`CancelExternalAgents`）
  - `src/app/update/chat/{mod,steer,recap,thinking,rewind,session,slash_model}.rs`、`src/app/update/chat/btw/mod.rs`、`src/app/update/pane/{entry,task_page}.rs`、`src/app/update/chat/task_page.rs`、`src/app/update/workspace.rs`（升级 `uses_local_chat()` 放行 Hybrid；补充 `/new`、`close_pane`、`set_lx_entry` 清理效应与 Tab 复位）
  - 同步更新 `src/app/update/chat/tests.rs` 与 `src/app/update/chat/tests/thinking.rs` 中旧的“Hybrid 被拒绝”断言
- **关键验收点**：
  - 所有新建/修改生产文件均 ≤ 1000 行；
  - `cargo test app::` 覆盖 Hybrid 发送放行、6-Tab `@` 切换、`Native`/`Prompt`/`AiWeb` 隔离、`StopAvailability` 与清理效应。

---

## Phase 3：事件层运行时编排、权限桥接与全路径清理（核心闭环）

> **阶段目标**：将 `AgentHostEvent::HybridAgent`、ACP 异步流回推、权限审批桥接、DB 落库、`<external_agent_reference>` 提示注入与所有退出路径防孤儿清理串成完整生产闭环。

### T3.1 `src/event/chat/hybrid/` 完整运行时与事件层接线（`complex-task`）
- **新建文件**：
  - `src/event/chat/hybrid/mod.rs`（`HybridRuntimeStore`、`ExternalRunHandle`、`HybridAcpEvent`、`handle_hybrid_op_with_call`、`handle_acp_event`、`shutdown_all_for_exit`）
  - `src/event/chat/hybrid/lifecycle.rs`、`spawn_resume.rs`、`stream.rs`（`spawn` / `send` / `wait` / `interrupt` / `resume` / `close` / `list`、单会话并发上限 4、DB 持久化同步、防孤儿取消）
  - `src/event/chat/hybrid/wait.rs`（`wait` / `handle_hybrid_wait_ready`、`all`/`any`、超时续等与 `parent_cancel`）
  - `src/event/chat/hybrid/permission.rs`（`PendingExternalApproval`、按 `SandboxMode` 三档桥接、对接 `pane.lx.approvals` 与 `answer_external_approval`）
  - `src/event/chat/hybrid/snapshot.rs`（`@[refer-external](...)` 解析 → `<external_agent_reference>` 英文提示块 + `<external_agents>` 运行态摘要）
  - `src/event/chat/hybrid/tests.rs`
- **改动文件**：
  - `src/event/chat/host.rs`（`AgentHostEvent::HybridAgent` 与 `EventHost::send` 转发）
  - `src/event/chat/mod.rs`（`ChatStreams` 挂载 `hybrid: HybridRuntimeStore` 与 `external_approvals`；`handle_agent_host_event` 分派 `HybridAgent`；`reap_stale_streams` 清理）
  - `src/event/chat/stream_start.rs`（按 `pane.lx.entry.is_hybrid()` 选择 `HybridChat`、`turn_tools_with_hybrid`、注入外部引用与运行摘要）
  - `src/event/chat/approval.rs`（`answer` 优先匹配 `external_approvals`；`sweep_orphans` 同步清理）
  - `src/event/chat/tool_calls.rs`（`detail_of` / `db_result_of` 支持 `ToolExecutionResult::Hybrid`）
  - `src/event/mod.rs` & `src/event/standalone.rs`（新增 `AppEvent::HybridAcp` 路由、启动/聚焦同步 `discover_catalog()` 到各窗格 `LxMention`、处理 `LoadExternalAgents`/`StopExternalAgents`/`CancelExternalAgents`、应用退出处调用 `hybrid::shutdown_all_for_exit`）
  - `src/db/service.rs`、`src/db/service/chat.rs`、`src/db/service/workspace.rs`、`src/app/update/workspace_history/delete.rs`（效应分派与会话/工作区删除联动回收外部 Agent 进程）
- **关键验收点**：
  - `event::chat::hybrid::tests` 验证完整 7 动作闭环、权限三档桥接、并发上限、跨重启 `resume` 走 `session/load`、退出/关闭强制回收无残留。

---

## Phase 4：TUI 渲染层与交互接线（可 3 路并行）

> **阶段目标**：补齐英文文案、`@` `External` Tab 渲染、`hybrid_agent` 工具卡片渲染、`TaskTab::External` 监控页渲染、以及键盘/鼠标命中接线。

### T4.1 英文文案模块、`@` `External` Tab 渲染与编辑器高亮（`medium-task`）
- **新建文件**：
  - `src/ui/text/hybrid.rs`（全部 Hybrid / External 英文 UI 文案常量，保持 `src/ui/text.rs` 不超 1000 行）
- **改动文件**：
  - `src/ui/text.rs`（仅新增 `pub mod hybrid; pub use hybrid::*;`）
  - `src/ui/markdown.rs`（`ReferKind::External => TokenKind::ReferFile`）
  - `src/ui/mention.rs`（新增 `external_agent_row` 双行渲染）
  - `src/ui/main_content/lx/mention.rs`（挂载 `MentionTab::External` 渲染与空态）
  - `src/ui/main_content/lx.rs`（Hybrid 入口底边渲染沙箱权限标签；渲染前同步 `external_agents.cards_dirty` 刷新卡片）
- **关键验收点**：
  - 零中文文案泄漏到 TUI；`@` 面板 6 Tab 鼠标点击/左右键循环/滚动/确认全部正常。

### T4.2 `hybrid_agent` 专有工具卡片渲染（`medium-task`）
- **新建文件**：
  - `src/ui/main_content/lx/history/tool/hybrid.rs`（`verb`、`rows_with_group`、`draw`、`draw_body`、`card_regions`；严格遵循压暗 markdown 与 `├─`/`└─` 续行规范）
  - `src/ui/main_content/lx/history/tool/hybrid/tests.rs`
- **改动文件**：
  - `src/ui/main_content/lx/history/tool.rs`（`mod hybrid;` + 5 处 `ToolDetailView::Hybrid` 分派）
  - `src/ui/main_content/lx/history/tool/header.rs`（`HYBRID_TOOL_NAME => hybrid::verb_for_call(call)`）
  - `src/ui/main_content/lx/history/tool/group.rs`（4 处 `ToolDetailView::Hybrid` 分派）
  - `src/ui/main_content/lx/slash.rs`（`StopAction::ExternalAgents` 渲染行）
  - `src/ui/main_content/lx/chat_bar.rs`（运行计数纳入 `external_agents.running_count()`）
- **关键验收点**：
  - 卡片使用 `StepMark::glyph` 方块 `■`/`□`；各折叠块独立展开/折叠；压暗 markdown 与视觉规范测试全绿。

### T4.3 `TaskTab::External` 监控页渲染与键鼠路由（`medium-task`）
- **新建文件**：
  - `src/ui/main_content/lx/task/external.rs`（`draw_detail` 流式执行记录 + `draw_list` 外部实例列表 + 几何命中）
  - `src/ui/main_content/lx/task/tests/external_list.rs`
- **改动文件**：
  - `src/ui/main_content/lx/task.rs`（按 `lx.entry` 展示 Tab 集合；路由 `TaskTab::External` 绘制与底部提示行，严控 `task.rs < 1000`）
  - `src/ui/main_content/lx/selection.rs`、`src/ui/main_content/lx/history_hit.rs`（兼容 `TaskTab::External` 选区与命中）
  - `src/event/input.rs`、`src/event/mouse/{drag,wheel,autoscroll,press/lx}.rs`、`src/event/paste.rs`（补全 `TaskTab::External` 穷尽分支与 `^d` 停止/滚动/点击路由）
- **关键验收点**：
  - 非 Hybrid 模式 `TaskPage` 仍只显示 3 Tab；Hybrid 模式显示 4 Tab，实时流展示、滚动、选区与 `^d` 停止均通过单测。

---

## Phase 5：端到端验收、代码规范检查与文档更新

### T5.1 真实 `opencode acp` 冒烟与全量门禁
1. 运行 `cargo fmt --check`；
2. 运行 `cargo clippy --all-targets -- -D warnings`；
3. 运行 `cargo test`（确保全量单元测试与集成测试全绿）；
4. 检查本次新增与修改的全部生产文件行数（全部 ≤ 1000 行）与测试文件行数（≤ 1500 行）；
5. 运行真实 `opencode acp` 端到端冒烟测试（验证 `spawn` → 流式 `session/update` → `wait` → `close` 后 `ps` 无 `opencode acp` 残留进程）；
6. 补充 `docs/feature/lx-hybrid-agent/verification.md` 记录验证结果，并交由用户运行 `cargo run` 做 TUI 交互与外观终验。

---

## Phase 6：External 详情对齐与运行时模型切换（增补）

> **背景**：用户验收发现 `TaskTab::External` 详情流与主历史/Agents 详情存在固定元信息头、正文列偏移、树体 3 列 vs 5 列、缺少 follow-bottom 等不一致；同时要求确认并落地外部 Agent 运行时模型切换。

### T6.1 External 详情流对齐、follow-bottom 与列表固定列（`medium-task`）
- **改动文件**：
  - `src/ui/main_content/lx/task/external.rs`（删除固定 header；正文 `●/○` + `STEP_GUTTER=2`；思考/工具输出统一 5 列 `  └─ `；`detail_top`；列表固定列）
  - `src/ui/main_content/lx/task/list.rs`（从 `task.rs` 拆出列表几何/滚动指标）
  - `src/app/state/lx/task.rs`（`external_follow`、`set_external_detail_scroll`、切换实例重置跟随）
  - `src/app/update/chat/hybrid.rs`、`src/app/update/chat/viewport.rs`、`src/event/mouse/{autoscroll,press/lx,wheel}.rs`、`src/ui/main_content/lx/selection.rs`
  - `src/ui/main_content/lx/task/tests/external_list.rs`
- **验收点**：
  - 详情第一行直接是首条消息，无 `short_id [provider] · status · title · cwd` 固定头；
  - 正文标记/缩进与主历史一致；树体与历史同为 5 列；
  - 默认跟随底部，上翻停止、触底恢复，切换实例回到最新；列表列起点固定、age 右对齐。

### T6.2 ACP 模型配置解析、`set_model` 工具动作与 SQLite 持久化（`complex-task`）
- **改动文件**：
  - `src/chat/hybrid/acp/{mod,protocol,client}.rs`（`AcpModelOption`/`AcpModelConfig`、`configOptions` 与 `config_option_update` 解析、`session_new_with_config`/`session_load_with_config`）
  - `src/chat/hybrid/{mod,schema,parse,outcome}.rs`（`set_model` action、严格解析、`ModelChanged`、`ERR_UNKNOWN_MODEL`）
  - `src/event/chat/hybrid/model.rs`（后台 `session/set_config_option`、`SetModelReady`、未知模型拒绝、落库/UI 回投）
  - `src/event/chat/hybrid/{mod,lifecycle,stream,spawn_resume}.rs`
  - `src/db/chat/hybrid.rs`（`update_external_run_model`）
  - `src/app/effects.rs`、`src/event/chat/mod.rs`
  - 对应测试：`src/chat/hybrid/acp/tests.rs`、`src/chat/hybrid/tests.rs`、`src/chat/agent_loop/tests/hybrid.rs`、`src/db/chat/hybrid/tests.rs`、`src/event/chat/hybrid/tests/model.rs`
- **验收点**：
  - 真实 ACP `session/new` 的 `configOptions` 被解析为模型列表；`set_model` 在 `running`/`idle` 均可切换；
  - 未知模型在发 ACP 前以 `ERR_UNKNOWN_MODEL` 拒绝；成功后句柄、SQLite `model`、UI 三处一致；
  - `config_option_update` 通知能同步当前模型。

### T6.3（已被 T7.1 取代）External 模型选择器 UI 与键鼠路由（`medium-task`）
- **改动文件**：
  - `src/app/state/lx/task.rs`（`ExternalModelPicker`、`external_models`、过滤/高亮/滚动）
  - `src/ui/main_content/lx/task/external.rs`（模型列表渲染、当前模型圆点、过滤命中）
  - `src/ui/main_content/lx/task.rs`（搜索行、列表指标、`TaskHit::ExternalModel`、footer hints）
  - `src/app/update/chat/hybrid.rs`（`m` 打开、过滤、Enter 应用、Esc 关闭、effect 下发）
  - `src/app/update/pane/task_page.rs`、`src/app/update/chat/task_page.rs`、`src/event/{input,mouse}*`
  - `src/ui/text/hybrid.rs`（英文文案）
  - `src/app/update/chat/tests/hybrid.rs`、`src/ui/main_content/lx/task/tests/external_list.rs`
- **验收点**：
  - `TaskTab::External` 按 `m` 打开模型选择器；过滤、↑/↓、PgUp/PgDn、点击、Enter 应用、Esc 关闭全部工作；
  - 当前模型有圆点标记；无模型/非活跃实例给出 pane-local 英文 toast；
  - 模型列表打开时搜索行与滚动条几何正确，不穿透到实例列表。


---

## Phase 7：模型切换迁移到 `@`，External 列表/详情/工具卡片对齐（增补）

> **背景**：验收复核要求模型切换不再放在后台面板；External 列表与详情需完全对齐 Agents/主历史；主 agent 的 `hybrid_agent` 卡片需对齐 subagent 的链接与身份展示。

### T7.1 `@` External 二级模型面板（`medium-task`）
- **改动文件**：
  - `src/app/state/lx/mention.rs`、`src/app/state/lx/mention/model.rs`、`src/app/state/lx/mention/external.rs`
  - `src/ui/main_content/lx/mention.rs`（二级 command panel、过滤、圆点、标题/底部提示）
  - `src/app/state/lx/panels.rs`、`src/app/update/pane.rs`、`src/app/update/pane/popups.rs`
  - `src/app/state/lx/hybrid.rs`、`src/app/state/lx/panels.rs`（`@` 候选携带 model/available_models）
  - `src/event/chat/hybrid/snapshot.rs`（`provider:model` 引用解析）
  - 删除 `TaskPage.external_models`、后台 `m` 模型选择器及对应 UI/键鼠路由。
- **验收点**：
  - `@ External` 高亮存活实例按 `Enter` 打开二级模型面板（同 `/model` 交互）；过滤、↑/↓、点击、Enter、Esc 全部工作；
  - 活跃实例确认后立即切换并插入普通引用；目录条目确认后插入 `@[refer-external](provider:model)`；
  - 后台面板不再出现 `[m] model`。

### T7.2 External 列表 / composer / 详情对齐 Agents 与主历史（`complex-task`）
- **改动文件**：
  - `src/app/state/lx/task.rs`（`external_search`、`external_filter`、`external_edit`、`external_total_rows`、过滤映射）
  - `src/app/state/lx/hybrid.rs`（transcript → `LxChat`、折叠状态迁移）
  - `src/app/state/lx.rs`（`external_composer`、`pending_external_model`、编辑态）
  - `src/ui/main_content/lx/task.rs`、`task/list.rs`、`task/external.rs`（搜索/筛选/固定列/composer/详情）
  - `src/ui/main_content/lx/history/tool/external.rs`（外部工具卡）、`history/source.rs`、`selection.rs`、`history_hit.rs`
  - `src/app/effects.rs`、`src/event/chat/hybrid/{lifecycle,mod}.rs`、`src/event/chat/mod.rs`（`SendExternalAgentPrompt`）
  - `src/event/mouse/{press/lx,autoscroll,wheel,drag}.rs`、`src/app/update/{pane/task_page,chat/task_page,chat/hybrid,chat/hybrid_page,chat/viewport}.rs`
- **验收点**：
  - External 列表显示搜索行、筛选胶囊、状态文字与固定列；`Tab`/`⇧↵`/`^d`/`Esc` 与 Agents 一致；
  - 详情流由主历史渲染器绘制，工具/思考可点击折叠；默认跟随底部；
  - `⇧↵` composer 提交产生 `SendExternalAgentPrompt` 并走 ACP `session/prompt`。

### T7.4 主卡片对齐 subagent、移除 External composer、详情摘要折叠（`medium-task`）
- **改动文件**：
  - `src/app/state/lx/chat/hybrid_view.rs`、`src/ui/main_content/lx/history/tool/hybrid.rs`、`src/ui/main_content/lx/history/cache/tool_signature.rs`（`wait` 条件、`spawn`/`wait`/`list` 卡片视觉与静态状态色完全对齐 `subagent.rs`，移除长 ID 与实时内部活动）
  - `src/app/state/lx.rs`、`src/app/state/lx/task.rs`、`src/app/effects.rs`、`src/app/update/chat/{hybrid,hybrid_page,viewport}.rs`、`src/app/update/pane/task_page.rs`、`src/event/chat/{mod,hybrid/mod,hybrid/lifecycle}.rs`、`src/event/mouse/press/lx.rs`、`src/ui/main_content/lx{,.rs,/panels.rs,/task.rs,/task/list.rs,/task/external.rs}`、`src/ui/text/hybrid.rs`（移除 `⇧↵`/双击编辑态、composer 与 `SendExternalAgentPrompt`，同步 footer 提示行）
  - `src/chat/hybrid/mod.rs`、`src/event/chat/hybrid/stream.rs`、`src/app/state/lx/hybrid.rs`、`src/app/state/lx/chat/queries.rs`（`Thought` 耗时时间戳、外部工具归类并纳入 `» Thought for 1.1s, ran 3 shell commands` 折叠摘要、`edit`/`write` 保持摘要外）
- **验收点**：
  - 主 agent `spawn`/`wait` 卡片与 `subagent` 视觉一致，无长 ID 与 `Thinking...`；
  - `TaskTab::External` 按 `⇧↵` 或双击不进入编辑态；
  - External 详情中思考与探索/命令工具折叠为单行摘要，`edit`/`write` 保持在摘要外。

### T7.5 lx 首页 `Tab` 切 4 模式、`/resume` 双标签与自动切模式（DB v40）及 External 列表视觉对齐（`medium-task`）
- **改动文件**：
  - `src/db/mod.rs`、`src/db/migration.rs`、`src/db/chat/{mod,fork,user_shell}.rs`、`src/db/service/{chat,chat_load,resume_tests}.rs`（`SCHEMA_VERSION = 40`，无损新增 `agent_session.entry_mode` 并回填 `agent_external_run` 关联旧会话为 `hybrid`，持久化/继承 `entry_mode` 与 `/resume` 自动切 `LxEntry`）
  - `src/app/state/lx.rs`、`src/app/update/pane.rs`（`LxEntry::next`、`Lx::is_home`、首页 `Tab` 循环 `Native → Hybrid → Automation → AiWeb → Native`，守卫排除 `!` Shell、`mention_visible()` 与 `chat.request.is_busy()`）
  - `src/app/state/lx/slash/history.rs`、`src/ui/widgets/command_panel.rs`、`src/ui/widgets/command_panel/items.rs`（`format_tag`/`tag_display_width` 渲染 `[Hybrid] [5m ago]` / `[Native] [5m ago]`、支持按 `hybrid`/`native` 过滤、窄窗格保底 4 列名称）
  - `src/ui/main_content/lx/task/external.rs`、`src/ui/main_content/lx/task/tests/external_list.rs`（列表去灰底、以 `❯` + 静态 `StepMark` 与 `Agents` 完全对齐）
- **验收点**：
  - 首页空态 `Tab` 循环切 4 模式，进入对话/弹出 `@`/提交中不误切；
  - `/resume` 右端展示 `[Hybrid] [xx ago]` / `[Native] [xx ago]`，打开即自动切换对应 `LxEntry` 并同步加载/清理外部实例。

---

## Phase 8：外部 Agent 提问（ACP Elicitation Form + URL）与原生权限审批增强

> **关联设计**：[`design.md §4.12`](design.md) · **评审跟踪**：[`review.md`](review.md)
> **并行与委派策略**：Wave 1（T8.1 + T8.2，2 路并行）→ Wave 2（T8.3 + T8.4，2 路并行）→ Wave 3（T8.5 验收 + T8.6 代码评审与 P0–P3 修复），严守单次并行 ≤ 3 个 subagent、生产文件 ≤ 1000 行、测试文件 ≤ 1500 行。

### T8.1 ACP 协议层：`elicitation/create`（Form + URL）、`elicitation/complete` 与原生权限增强（`complex-task`）
- **改动文件**：
  - 新建 `src/chat/hybrid/acp/elicitation.rs`（`elicitation/create` 解析、`http/https` 安全校验、JSON Schema ↔ `AskQuestion` 双向编解码含 `<key>_custom`、`type` 数组、重名标签去重、`required` 标记、`elicitation/complete` 解析）
  - 修改 `src/chat/hybrid/acp/mod.rs`、`src/chat/hybrid/acp/protocol.rs`、`src/chat/hybrid/acp/client/io.rs`（`initialize_params` 声明 `elicitation: { form, url }`、`io.rs` 分发 `elicitation/create` 反向请求与 `elicitation/complete` 通知、v1/v2 权限请求 `description`/`diff` 提取）
  - 新建子测试文件 `src/chat/hybrid/acp/tests/elicitation.rs`（`tests.rs` 已近 1000 行，测试拆子文件避免超限）
- **验收点**：
  - `initialize` 正确声明 `elicitation.form` 与 `elicitation.url`；
  - 单选/多选/布尔/自由文本/OpenCode `<key>_custom`/可空 `type` 数组/重名选项/可选字段双向编解码全绿；
  - 非 `http`/`https`、含 `@` userinfo、非法 IPv6、非法端口的 `url` 请求及未知 mode 统一返回 `-32602`；`shutdown` 时挂起请求自动回 `cancel`。

### T8.2 状态层：Ask FIFO 队列 + 来源头、Approval 原生 ACP 选项与 URL 确认模型（`medium-task`）
- **改动文件**：
  - `src/app/state/lx/ask.rs`、新建 `src/app/state/lx/ask/queue.rs`、`src/app/state/lx.rs`（`AskState.source`、`AskState.required`、`Lx.ask_queue: VecDeque<AskState>`、入队/弹队/按前缀清理）
  - `src/app/state/lx/approval.rs`、`src/app/effects.rs`（`ApprovalState` 支持原生外部选项与 `ExternalUrl` 确认、`ApprovalAction` 扩展、新增 `Effect::AnswerExternalApproval` / `Effect::AnswerExternalUrl` / `Effect::CancelExternalAsk`）
  - `src/app/state/lx/hybrid.rs`（`ExternalAgentRunView` 新增等待人工交互状态字段 `ExternalWaitingKind`）
  - 对应状态单测（拆分至各自模块测试）
- **验收点**：
  - 主 Agent 与多外部 Agent 并发提问按 FIFO 顺序消费、不互相覆盖；
  - 外部原生权限选项完整保留 `optionId`/`name`/`kind`；`ExternalUrl` 清晰携带 `host`/`url`/`message`。

### T8.3 事件层：外部 Ask/URL 桥接、原生权限选项回传与 `wait` 超时暂停（`complex-task`）
- **改动文件**：
  - 新建 `src/event/chat/hybrid/elicitation.rs`（处理 `ElicitationAsked`、`ElicitationCompleted`、`AnswerAsk`/`CancelExternalAsk` 拦截 `extask:`、URL 确认触发 `Effect::OpenBrowser` + `Accept`/`Decline`/`Cancel`、非运行态拦截、孤儿清理）
  - 修改 `src/event/chat/hybrid/permission.rs`（沙箱总闸门 + 非运行态拦截 + 原生 `options` 构建与回传 + `provider · title` 来源 + 非 External 后台页 toast 提醒）
  - 修改 `src/event/chat/hybrid/wait.rs`、`mod.rs`、`stream.rs`、`lifecycle.rs`、`spawn_resume.rs`（`interaction_paused` 信号暂停 `wait` 超时倒计时、`pending_spawns`/`pending_resumes` 按窗格隔离、外部实例等待态同步、停止/切会话/关窗格清理全部挂起审批与提问）
  - 修改 `src/event/chat/mod.rs`、`src/event/chat/approval.rs`、`src/event/chat/ask.rs`（路由接线）
  - 新建测试 `src/event/chat/hybrid/tests/elicitation.rs` 并补充 `permission` / `wait` / `lifecycle` 用例
- **验收点**：
  - 沙箱三档拦截与放行仍严格生效，弹窗选择原生 `optionId` 原样回传；
  - 外部 `form` 提问可完整走通 `elicitation/create` → `AskState` → 回传 `accept`；
  - 外部 `url` 确认选 Accept 触发 `Effect::OpenBrowser` 并回传 `accept`，Decline/Esc 回传 `decline`/`cancel`；
  - 等待用户审批/回答期间 `wait` 不触发超时，停止实例时挂起请求立即取消无孤儿弹窗。

### T8.4 UI 渲染与交互：External 页就地弹出、Ask 来源头与纯文本题、URL 安全确认渲染（`medium-task`）
- **改动文件**：
  - `src/ui/main_content/lx/ask.rs`、`src/ui/main_content/lx/ask/render.rs`（来源头 `provider · title`、预留右侧宽度的 `1/N` 队列计数、极矮窗格降级保选项可见、0 选项纯文本题自动进入编辑态）
  - `src/ui/main_content/lx/approval.rs`、`src/ui/widgets/command_panel/context.rs`（支持 `TaskTab::External` 页就地展示、`ExternalUrl` 的 Host/URL/Message 上下文、控制字符单行净化、尾部渐进裁剪、原生 ACP 选项渲染）
  - `src/ui/main_content/lx.rs`、`page_layout.rs`、`task.rs`、`task/external.rs`、`history_hit.rs`、`chat_bar.rs`、`src/ui/text/hybrid.rs`（External 页底部就地接管、并存时屏蔽 ask 光标、代码块 `[❐]` 复制命中、列表 `waiting` 状态展示与配色）
  - `src/app/update/pane.rs`、`src/app/update/pane/task_page.rs`、`src/app/update/chat/ask.rs`、`src/app/update/chat/approval.rs`、`src/app/update/selection/mod.rs`、`src/event/input.rs`、`src/event/mouse/{press/lx,wheel}.rs`（External 页就地弹出的键盘/鼠标/粘贴/剪贴板/翻页/滚轮优先级与路由）
  - 新建测试 `src/ui/main_content/lx/tests/external_popup.rs` 及对应模块回归单测
- **验收点**：
  - 主对话页与 `TaskTab::External` 页均可在底部就地弹出并操作审批/提问面板，上方详情上下文保持可见可滚动；
  - 停留在 `Processes`/`Agents`/`Btw` 页时不抢焦点，仅弹出窗格内 toast 提醒；
  - 所有可见文案为英文，无中文泄漏。

### T8.5 联调验证与真实 `opencode acp` 冒烟验证
- **验证项**：
  - 针对性单测 + `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`；
  - 真实 `opencode acp` 集成测试 `real_opencode_acp_smoke` 验证 `initialize` 声明 `elicitation: { form, url }` 后正常握手与回收；
  - 核查所有改动生产文件 ≤ 1000 行、测试文件 ≤ 1500 行，更新 `docs/feature/lx-hybrid-agent/verification.md`。

### T8.6 代码对抗性评审与 P0–P3 缺陷修复（3 路并行）
- **产物**：[`review.md`](review.md)（按 P0–P3 记录全部 21 项评审缺陷、根因、影响范围与修复状态）
- **修复闭环**：
  - **P0-1**：外部权限/URL 审批卡片屏蔽原生单字母快捷键 `y`/`r`/`a`，收紧 `A` 与 `commit_allow_all` 过滤，杜绝 URL 卡片按 `y` 永久挂起外部 Agent；
  - **P1-1 ~ P1-8**：修复 `TaskTab::External` 弹窗粘贴/剪贴板/翻页/`Esc` 优先级、URL 严格安全校验（拒 `@` userinfo + 校验 IPv6/`u16` 端口）、Schema `type` 数组/`required` 可选字段/空 `properties`、`interrupt` 在途请求拦截、`TaskPage::is_at_bottom` 过滤下标、External 代码块 `[❐]` 命中、极矮 `ask` 布局保底、`CommandItem::Inline` 窄窗格名称保底；
  - **P2-1 ~ P2-8**：修复 0 选项自由文本交互、`ask_queue` resize 同步、首页 `Tab` 守卫、会话重置/切换/删除清 `ask_queue` + 去重 `LoadExternalAgents`、双弹窗光标屏蔽、长来源头 `1/N` 宽度预留、审批上下文净化与尾部裁剪、重名选项去重、窗格作用域取消与 `elicitation/complete` 残余清理；
  - **P3-1 ~ P3-4**：External `approval` 滚轮屏蔽、`wait_any_pause_change` 发送端丢弃重算、`chat_bar.rs` 文案抽离与 `effects.rs` 注释修正、同步更新 `design.md`/`task.md`/`review.md`/`verification.md`。
