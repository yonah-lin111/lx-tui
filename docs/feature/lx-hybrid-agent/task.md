# lx Hybrid Agent — 详细执行任务拆解 (`task.md`)

- **关联设计**：[`design.md`](design.md)
- **前置门禁**：**必须经用户审核确认 `design.md` 与 `task.md` 后方可执行**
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
  - `src/event/chat/hybrid/lifecycle.rs`（`spawn` / `send` / `interrupt` / `resume` / `close` / `list`、单会话并发上限 4、DB 持久化同步、防孤儿取消）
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
  - `src/event/input.rs`、`src/event/mouse/{drag,wheel,autoscroll,press/lx}.rs`、`src/event/paste.rs`（补全 `TaskTab::External` 穷尽分支与 `x` 停止/滚动/点击路由）
- **关键验收点**：
  - 非 Hybrid 模式 `TaskPage` 仍只显示 3 Tab；Hybrid 模式显示 4 Tab，实时流展示、滚动、选区与 `x` 停止均通过单测。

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

### T7.3 `hybrid_agent` 工具卡片对齐 subagent（`medium-task`）
- **改动文件**：
  - `src/ui/main_content/lx/history/tool/hybrid.rs`（身份行、model/status、agent links）
  - `src/ui/main_content/lx/history/tool.rs`、`history/snapshot/steps.rs`、`history/cards.rs`、`history_hit.rs`
  - `src/app/state/lx/chat/cards.rs`（`OpenExternalAgent`）
  - `src/app/update/chat/{viewport,subagent_page,hybrid_page}.rs`
- **验收点**：
  - `spawn`/`send`/`resume`/`interrupt`/`close`/`set_model` 卡片显示 `agent_id [provider] · model · status`；
  - 点击身份行打开 `TaskTab::External` 并定位；`wait`/`list` 的 agent 行同样可点；
  - 汇报折叠/展开规则保持与 subagent 一致。
