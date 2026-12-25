# Code Review: `feat/lx-ux-review-model-improvements`

> 评审范围：当前 worktree（`.worktrees/lx-ux-review-model-improvements`）中全部未提交改动，涵盖 Plan 模式与 Build Approval、`update_plan` 隔离、内置 `reviewer` 角色与 `/review` 卡片、写工具大折叠、`TaskTab::Agents` 列表排版、`ask` 面板以及 Plan/Todo 三态配色统一。
> 评审方式：3 路并行 `explore` 只读子代理静态代码审查（Plan/WorkMode、Reviewer/`/review`/Settings/CLI、WriteFold/Agents/Ask/Colors）。

## 总览

- **P0（阻塞/数据损坏/崩溃）**：0 项
- **P1（确定性功能缺陷 / 状态或契约破坏）**：8 项
- **P2（边界 Bug / 缓存失效 / 安全转义 / 体验退化）**：8 项
- **P3（文案、注释与测试清理）**：4 项

---

## P0

无。

---

## P1

### P1-1：Settings API 静默丢弃 `reviewer` 覆写且缺少单角色保存/重置路由
- **位置**：
  - `src/settings/service/subagents.rs:26-31, 187-194, 232-242`
  - `assets/settings_subagents.js:500-504, 624`
- **关键点**：前端已展示并提交 `builtins.reviewer` 配置及 `Reset to default`，但后端路由与批量保存结构缺失 `reviewer`。
- **错误原因**：
  1. `PartialBuiltinRoleOverrides` 未包含 `reviewer` 字段，`put_subagents_all` 未写回 `file.subagents.builtins.reviewer`，导致 `PUT /api/subagents` 静默丢弃 `reviewer` 配置；
  2. `route()` 未注册 `PUT /api/subagents/builtins/reviewer` 与 `DELETE /api/subagents/builtins/reviewer`，前端点击单角色保存/重置返回 404。
- **修复方案**：补齐 `route()` 的 `PUT`/`DELETE` 路由、扩展 `PartialBuiltinRoleOverrides` 并在 `put_subagents_all` 中写回 `reviewer`。

### P1-2：内置角色 `reviewer` 缺少配置校验且未加入保留名集合
- **位置**：
  - `src/config/subagents.rs:444-455`
  - `src/config/subagents/discover.rs:240`
- **关键点**：`reviewer` 成为第 4 个内置角色后，配置校验与保留名冲突检查仍只覆盖前 3 个角色。
- **错误原因**：
  1. `SubagentsSection::validate()` 遗漏 `validate_override("reviewer", &self.builtins.reviewer)?`，非法覆写可直接落盘；
  2. `validate()` 与 `validate_single_project_role()` 未将 `"reviewer"` 列为保留名，允许用户/项目创建同名自定义角色但运行时被内置 `reviewer` 静默屏蔽。
- **修复方案**：补齐 `validate_override("reviewer", ...)` 并将 `"reviewer"` 加入两处保留名集合，同步更新受影响的测试。

### P1-3：无头 CLI `exec` 模式未对 `reviewer` 强制执行只读子代理与深度/并发规则
- **位置**：
  - `src/chat/agent/exec/subagent/turn.rs:586-600`
- **关键点**：TUI `runner.rs` 与 CLI `exec/subagent/turn.rs` 行为分裂。
- **错误原因**：`ToolSurface::from_role_at_depth` 允许 `reviewer` 在深度 1 拥有 `spawn_agent`，但 `exec/subagent/turn.rs` 未检查 `caller_is_reviewer`，导致 `exec` 模式下 `reviewer` 可派发 `executor`（破坏只读约束），或在 `max_depth == 1` 时被误拒。
- **修复方案**：在 `exec/subagent/turn.rs` 对齐 `caller_is_reviewer` 规则（仅允许派发 `BaseRole::Explorer`、`effective_max_depth = max_depth.max(2)`）。

### P1-4：`◆ Code review` 卡片点击命中区在窄窗格折行时错位且误用 `CardCols::Full`
- **位置**：
  - `src/ui/main_content/lx/history/snapshot.rs:464-575`
  - `src/ui/main_content/lx/history/system_event.rs:31-38, 86-99`
- **关键点**：`◆ Code review` 点击跳转 `TaskTab::Agents` 依赖行号与列宽精确命中。
- **错误原因**：`snapshot.rs` 硬编码 `row_offset = 1 + idx`、`card_rows: 1`、`CardCols::Full`。当标题或评审行在窄窗格折成多行时，续行不可点且后续链接偏移错位；同时行尾空白也会误触发跳转；且 `context_injection_entry` 路径未注册 `AgentLink`。
- **修复方案**：由 `SystemCard` 暴露标题行数与各节点实际渲染行区间及列宽（`CardCols::Text`），在 `standalone_context_injection_entry` 与 `context_injection_entry` 两处按实际排版区间注册 `CardKind::AgentLink`。

### P1-5：Plan 模式自动作废 `pending_build_review` 过早执行于发送校验之前
- **位置**：
  - `src/app/update/chat/mod.rs:333-478`
- **关键点**：无效发送（未知斜杠命令、附件解析失败、缺模型、会话忙碌/压缩中）不应销毁待审计划提案。
- **错误原因**：自动作废逻辑写在 `user_shell`/`steer`/`busy`/`unknown_slash_command`/`FrozenModel::resolve`/`resolve_turn_attachments` 之前，导致发送失败时 `pending_build_review` 已被清空且 DB 已提交 `reject_build_review`。
- **修复方案**：将自动作废逻辑下移至全部发送前置校验通过、即将进入 `Effect::BeginChatTurn` 之前。

### P1-6：并发批准竞态下 `reject_build_review` 返回 `Ok(false)` 后仍发出 `Effect::BeginChatTurn`
- **位置**：
  - `src/app/update/chat/mod.rs:333-372, 505-519`
  - `src/event/chat/work_mode.rs:99-160`
- **关键点**：当另一端已并发批准并切入 Build 模式时，当前端在 Plan 模式下提交的跟进消息绝不能以 Build 模式发给模型。
- **错误原因**：同一 tick 同时入队 `Effect::ResolveBuildReview(RequestChanges)` 与 `Effect::BeginChatTurn`；`reject_build_review` 返回 `Ok(false)` 时仅重载状态并提示过期，未撤回同 tick 的 `Effect::BeginChatTurn` 与 `RequestState::Committing`。
- **修复方案**：在 `Ok(false)` 且权威模式已非 `Plan` 时，从 `state.effects` 移除对应 `(pane, session_id)` 的 `Effect::BeginChatTurn`，回退窗格请求态为 `Idle` 并清零 `superseded_build_review_title`。

### P1-7：Daemon 模式下 `<plan_review_superseded>` 丢失且客户端状态泄漏
- **位置**：
  - `src/daemon/protocol.rs:283-290`
  - `src/event/daemon.rs:334-383`
  - `src/daemon/coordinator/engine.rs:597-630`
  - `src/event/chat/stream_start.rs:234, 555-556`
- **关键点**：Daemon 模式执行轮次时，`superseded_build_review_title` 未跨进程透传。
- **错误原因**：`StartTurnRequest` 未携带 `superseded_build_review_title`，daemon 虚拟窗格读到 `None` 导致模型收不到 `<plan_review_superseded>`，且客户端本地字段永不清零。
- **修复方案**：在 `StartTurnRequest` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] pub superseded_build_review_title: Option<String>`，由 `event/daemon.rs` 透传并消费客户端本地字段，daemon `engine.rs` 写入虚拟窗格。

### P1-8：`toggle_summary_group` 未适配 `SummaryGroupKind::Write`，收起写工具组会漏清内部状态
- **位置**：
  - `src/app/state/lx/chat/queries.rs:400-492`（关键行 439、472）
- **关键点**：展开/收起写工具大折叠组时，需要完整扫描整个写工具组并清理组内残留槽位与 `thinking_toggled`。
- **错误原因**：前向扫描（439 行）和 `stale_slots` 收集（472 行）仍只判定 `is_summary_collapsible_tool`，对 `SummaryGroupKind::Write` 会在第 2 个写工具处立即中断，导致后续思考块 `thinking_toggled` 与其他写工具槽位未清理。
- **修复方案**：从 `anchor_step` 取得 `group_kind = self.summary_tool_kind(message, call)`，两处统一改用 `self.summary_tool_kind(message, call) == Some(group_kind)`，并补充单元测试。

---

## P2

### P2-1：自定义评审指令含换行或 `title` 含伪造 token 会破坏 `<reviews>` 解析
- **位置**：
  - `src/chat/agent/review_prompt.rs:44-52`
  - `src/event/chat/subagent/mod.rs:1133-1136`
  - `src/ui/main_content/lx/history/context_injection.rs:280-321`
- **错误原因**：`review_title()` 未折叠 `\n`/`\r`；`build_review_nodes` 在整行上做 `extract_token`，会误匹配 `title="..."` 内部字样或截断含空格的昵称。
- **修复方案**：在 `review_title()` 折叠空白为单空格；`launch_review_subagent` 规范化 `reviewer_name` 空白；`build_review_nodes` 先剥离 `title="..."` 再提取其余 `key=value` token。

### P2-2：`<reviews>` 与其他独立注入块合并后退化为 `◆ Context injected` 并暴露原始 XML
- **位置**：
  - `src/db/chat/context_injection.rs:143-158`
  - `src/ui/main_content/lx/history/context_injection.rs:215-224`
- **错误原因**：无新消息间隔时 `upsert_standalone_context_injection` 会把 `<reviews>` 与 `<previews>` / `<subagents>` 合并进同一记录，导致 `sections.len() > 1` 无法匹配单块 `Code review` 分支，展开显示原始 XML 且丢失点击跳转。
- **修复方案**：在 `upsert_standalone_context_injection` 中隔离 `<reviews>` 块，仅与同为纯 `<reviews>` 的上一条独立注入合并，其余情况新建独立记录。

### P2-3：`superseded_build_review_title` 在会话切换/重置/删除/切 Build/重开面板路径未清零
- **位置**：
  - `src/app/update/chat/session.rs`、`src/app/update/chat/work_mode.rs`、`src/event/chat/rewind.rs`、`src/db/service/chat_load.rs`
- **错误原因**：仅 `stream_start.rs:556` 一处清零，其余生命周期路径未重置，存在跨会话/陈旧注入风险。
- **修复方案**：在全部会话新建、切换、删除、加载、rewind 清空、切回 Build 与打开新审批面板路径统一清零。

### P2-4：`render_plan_review_superseded_context` 未对模型可控 `title` 做 XML/控制字符转义
- **位置**：
  - `src/chat/work_mode.rs:616-630`
- **错误原因**：`title` 直接拼接进 `<plan_review_superseded>`，含 `<`/`>`/控制字符可破坏 XML 结构。
- **修复方案**：插入前做 XML 实体转义并剔除控制字符。

### P2-5：`LX_SYSTEM_PROMPT` 语义变更未递增 `PROMPT_VERSION`
- **位置**：
  - `src/chat/prompt.rs:27-28`、`src/chat/prompt/tests.rs:25`、`src/chat/tools/schema.rs:213`
- **错误原因**：系统提示词改动了 Plan 模式与 `update_plan` 语义说明但仍停留在 `lx-30`；`schema.rs:213` 注释仍写“二十三项”（实际 24 项）。
- **修复方案**：将 `PROMPT_VERSION` 递增为 `lx-31`，同步更新测试与数量注释。

### P2-6：写工具大折叠缓存指纹缺失 diff 行数，且统计忽略 `counts_known == false`
- **位置**：
  - `src/ui/main_content/lx/history/cache/signature.rs:537-554`
  - `src/ui/main_content/lx/history/tool_summary.rs:218-231, 396-407`
- **错误原因**：`tool_summary_header_signature` 未哈希写工具 `summary` 的 `counts_known`/`added`/`removed`，且 `collect_stats` 使用非饱和加法且未对 `counts_known == false` 渲染 `(?)`。
- **修复方案**：缓存指纹补齐写工具 diff 计数哈希；统计改用 `saturating_add` 并支持 `(?)` 标记。

### P2-7：`find_summary_anchor_step` 使用 `.position(...).unwrap_or(0)` 隐式回退第 0 条消息
- **位置**：
  - `src/app/state/lx/chat/queries.rs:226-243`
- **错误原因**：未由调用方传入 `message_index`，若找不到消息会静默读第 0 条消息的 `thinking_toggled`。
- **修复方案**：检查全部调用方，改为显式接收 `message_index: usize`（或仅在 `Some(idx)` 时扫描）。

### P2-8：`/review` 落卡时 `let _ = persist_standalone_context_injection(...)` 静默吞错
- **位置**：
  - `src/event/chat/subagent/mod.rs:1137-1143`
- **错误原因**：若落卡失败完全无日志可追踪。
- **修复方案**：失败时记录 `tracing::warn!`。

---

## P3

### P3-1：CLI `exec` 角色报错文案遗漏 `'reviewer'`
- **位置**：`src/cli/subagent/exec.rs:345`
- **修复方案**：将报错文案更新为 `'explorer', 'executor', 'monitor', or 'reviewer'`。

### P3-2：多处过时注释与常量命名清理
- **位置**：`src/ui/main_content/lx/ask/render.rs:221`、`src/ui/main_content/lx/history/tool_summary.rs:257`、`src/event/chat/subagent/mod.rs:986`、`src/config/subagents.rs:327,494`、`src/chat/agent/mod.rs:70`、`src/ui/text/agent.rs:552`、`src/ui/main_content/lx/history/tool/plan.rs:6,12,29`。
- **修复方案**：同步修正过时注释与 `PLAN_IN_PROGRESS` 常量。

### P3-3：补充写工具大折叠与 `reviewer` 保留名相关单元测试
- **位置**：`src/app/state/lx/chat/queries/tests.rs`、`src/ui/main_content/lx/history/tool_summary/tests.rs`、`src/settings/service/tests/subagents.rs`、`src/event/inventory/tests.rs`、`src/app/state/lx/mention/tests.rs`、`src/app/update/chat/openclaw/tests.rs`、`src/config/subagents/tests.rs`。

### P3-4：清理不再由生产路径构造的旧 `BuildReviewDecision` 死变体 / 既有 `schema/tests.rs` 计数
- **说明**：`src/chat/tools/schema/tests.rs` 遗漏 `glob` 为分支既有测试问题；`BuildReviewDecision` 历史兼容变体可在确认无外部调用后精简。

---

## 修复执行与验证记录

- **已全部修复**：P1-1 ~ P1-8、P2-1 ~ P2-8、P3-1、P3-2（关键注释）、P3-3（受影响测试与新增回归测试）。
- **验证通过**：
  - `cargo fmt`
  - `rtk cargo clippy --all-targets -- -D warnings`（0 errors）
  - `config::subagents`（13/13）、`settings::service::tests::subagents`（5/5）、`event::inventory`（9/9）、`app::state::lx::mention`（48/48）、`app::state::lx::chat::queries`（18/18）、`history::tool_summary`（16/16）、`history::context_injection`（7/7）、`chat::prompt`（26/26）、`chat::work_mode`（8/8）、`daemon::coordinator::engine`（8/8）、`ui::right_panel::todo`（77/77）、`ui::right_panel::prompt::todo_bar`（30/30）、`ui::right_panel::prompt::panels`（15/15）、`ui::main_content::lx::history::tool::plan`（11/11）、`ui::widgets::command_panel`（37/37）、`ui::main_content::lx::task::tests::agent_list`（29/29）。
