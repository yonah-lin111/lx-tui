# Review：`lx-plan-build-explicit-approval`

> 审查范围：`d03b08d5..0e8ebb81`（含 T1–T6 主实现、`f3d656c3` 空窗格 epoch 修复与 `0e8ebb81` `bind_plan_docs` 工具拆分）。
> 审查方式：3 个只读 `explore` 子代理并行按「DB/Daemon/Event」「App/Agent Loop/子代理」「UI/Build 交接/文档」三切片对照 `design.md`、`task.md` 与 `AGENTS.md` 核验。
> 优先级定义：P0（阻断/崩溃/越权/规范红线）→ P1（核心正确性或审批安全边界失效）→ P2（状态一致性、fail-closed 边界与文档漂移）→ P3（边界打磨与防回归）。

---

## P0

未发现 P0 级问题：
- 新增生产代码未检出 `unwrap()` / `expect()`；
- TUI 与提示词未发现中文文案泄漏，lx 窗格反馈均走 `show_lx_toast`；
- v60 迁移版本号与 `SCHEMA_VERSION = 60` 一致，单写事务完成加列/回填/外键校验。

---

## P1

### P1-1：同 epoch 模式冲突触发 `NotifyDaemonWorkModeSync` ↔ `WorkModeUpdated` 无限回环
- **位置**：`src/app/update/chat/daemon.rs:1552-1556`、`src/app/update/chat/daemon/projection.rs:598-608`、`src/daemon/protocol.rs:599`、`src/daemon/coordinator.rs:813-838`
- **关键点**：客户端收到 `work_mode_epoch == prev_epoch && prev_mode != work_mode` 时拒绝应用并派发 `Effect::NotifyDaemonWorkModeSync`，Daemon 读库后再次广播普通 `WorkModeUpdated`。
- **错误原因**：`DaemonEvent::WorkModeUpdated` 缺少权威同步回执标记（如 `authoritative: bool`），客户端无法区分“普通乱序广播”与“自己请求的 DB 权威回执”，导致每次回执再次落入冲突分支并无限触发 HTTP 同步，模式永远不收敛。
- **修复计划**：为 `DaemonEvent::WorkModeUpdated` 增加 `#[serde(default)] pub authoritative: bool`；`sync_work_mode_from_db` 与 DB 对账分支发出 `authoritative: true`；客户端收到 `authoritative: true` 时按 DB 真值覆盖同 epoch 冲突，打破循环。

### P1-2：正式批准路径误把 `try_send_synthetic` 返回值当“已派发”，失败时输入框残留 `<build_approved>` XML 且吞附言
- **位置**：`src/event/chat/work_mode.rs:1066-1140`（对照 `finalize_direct_build_from_plan:764-793`）、`src/app/update/chat/mod.rs:415-461`
- **关键点**：`finalize_approve_and_build` 在 DB 批准后未做最终忙态复核、先弹成功 toast、用 `<build_approved>` 覆盖编辑器后仅凭 `try_send_synthetic()` 布尔返回值判断是否派发。
- **错误原因**：`try_send_internal` 在模型缺失/workspace 失效/附件失败时返回 `true` 却不产生 `BeginChatTurn`；在 busy 时返回 `false` 但编辑器仍留着非空的 `<build_approved>` XML，导致 `restore_frozen_custom_message_if_empty` 因 `input` 非空既不清理 XML 也不恢复附言，且对外显示成功 toast。
- **修复计划**：
  1. 在 `approve_build_review` 与 `switch_plan_context_to_build` 写库前先执行 `is_session_busy_for_build` 复核，忙则留在 Plan 并提示；
  2. 记录 `BeginChatTurn` / `StartDaemonTurn` 效应增量作为唯一“已派发”判据；
  3. 若未派发，先清空编辑器中的内部 XML，再按 `post_consume_revision` 恢复真实附言，并弹 Warning toast（已切换 Build 但未启动轮次），不弹成功 toast。

### P1-3：粘贴与剪切草稿绕过 `BuildReviewPanel` 的“编辑后重置 `StayInPlan`”安全规则
- **位置**：`src/event/paste.rs:118-226`、`src/event/input.rs:763-766`、`src/app/update/pane.rs:775-781`
- **关键点**：用户选中 `Approve and build` 后，若通过终端粘贴或剪切修改草稿，高亮项不会重置回 `Stay in plan`。
- **错误原因**：`BuildReviewPanel::reset_to_stay()` 仅挂在 `after_editor_edit`，而 `handle_lx_paste_for`（直接 `insert_str` / `paste_path_like`）、`cut_lx_selected` 与粘贴确认分支未经过该钩子。
- **修复计划**：提取 `reset_build_review_to_stay_on_edit(state, pane)`，在所有粘贴、路径粘贴、剪切与粘贴确认改稿入口后统一调用，并补 K6 粘贴/剪切回归测试。

---

## P2

### P2-1：Plan 动态提示词残留 `enter_plan(bound_docs=[...])`，与 `bind_plan_docs` 拆分矛盾
- **位置**：`src/chat/work_mode.rs:725,731`、`src/chat/tools/schema.rs:591`
- **关键点**：`render_plan_mode_context_with_tools` 的 `Allowed actions` 和 Workflow 第 2 步仍提示在 Plan 下调用 `enter_plan(bound_docs=[...])`。
- **错误原因**：提交 `0e8ebb81` 拆分 `bind_plan_docs` 时只改了 `docs_block` 与系统提示，遗漏动态 `<plan_mode>` 后半段文案。
- **修复计划**：将 `:725`、`:731` 统一改为 `bind_plan_docs(files=[...])`，补充断言防止回退。

### P2-2：两处失败恢复路径忽略 `post_consume_revision`，可能复活用户主动清空的旧附言
- **位置**：`src/event/chat/compact.rs:715-721`、`src/event/chat/work_mode.rs:780-793`
- **关键点**：压缩提交回读失败分支与 `finalize_direct_build_from_plan` 派发失败分支只判断 `input.trim().is_empty()`，忽略 `post_consume_revision`。
- **错误原因**：未统一复用 `PendingBuildAfterCompact::restore_draft_if_unchanged` 及传入已持有的 `post_consume_revision`。
- **修复计划**：`compact.rs:715-721` 改用 `pending.restore_draft_if_unchanged(&mut target.lx)`；`finalize_direct_build_from_plan` 传入真实 `post_consume_revision`。

### P2-3：`plan_doc_review_started` (`D`) 与切 Build 清理未全链路同步
- **位置**：`src/event/chat/rewind.rs:523-542`、`src/event/chat/stream_start.rs:156-244`、`src/daemon/coordinator/engine.rs:651-655`、`src/app/update/chat/daemon.rs:1559-1586`、`src/app/update/chat/work_mode.rs:158-174`
- **关键点**：`/rewind` 删空会话、`start_stream`、`engine.rs`、`WorkModeUpdated` 切 Build 与本地 `/plan` 进入新 Plan 段未同步/清零 `plan_doc_review_started` 及相关待审字段。
- **错误原因**：新增 `plan_doc_review_started` 字段后部分同步路径仍沿用旧的 4 字段（mode/epoch/bound_docs/pending）拷贝。
- **修复计划**：在上述全部同步与重置入口补齐 `plan_doc_review_started` 及 Build 清理字段（含 `pending_build_after_compact`、`pending_build_panel_open_id`、`dismissed_build_review_id`、`superseded_build_review_title`）。

### P2-4：`handle_open_build_review_panel` 在无 DB 时静默保留乐观面板；`set_plan_bound_docs` / `handle_enter_plan` 未以 DB 模式为权威
- **位置**：`src/event/chat/work_mode.rs:127-132,1223-1266`、`src/db/work_mode.rs:280-322`、`src/chat/agent_loop/{mod,streaming_step}.rs`
- **关键点**：持久化 DB 不可用时 `/build` 保留带执行项的乐观面板；`set_plan_bound_docs` 不检查 `work_mode = 'plan'`，过期窗格可能污染 Build 会话并注入矛盾上下文。
- **错误原因**：`persistence.database()` 为 `None` 时提前 `return false` 未关闭面板；`handle_enter_plan` 仅看窗格缓存 `work_mode` 且 `set_plan_bound_docs` 缺 `WHERE work_mode = 'plan'` 保护。
- **修复计划**：无 DB 时关闭 BuildReview 面板并弹 Danger toast；`set_plan_bound_docs` 加 `WHERE work_mode = 'plan'` 条件；`handle_enter_plan` 优先读取 DB 权威模式；`agent_loop` 仅在 `snapshot.mode == WorkMode::Plan` 时注入 `<plan_mode>` 上下文。

### P2-5：手动 `/cd` 仅对齐 mention root 误失效 Plan 审批；`cwd_switch` 回读失败静默 fail-open
- **位置**：`src/event/chat/cwd_switch.rs:465-503,601-626,663-686`、`src/db/cwd_switch.rs:189-203`
- **关键点**：活动 cwd 未变仅对齐 `@` 根时，`from_cwd != to_cwd` 误触发 Plan 待审失效与绑定清空；回读 `session_work_mode` 失败时仍返回 `Moved { work_mode_sync: None }`，轮内继续使用旧根权限。
- **错误原因**：`record_cwd_switch` 用记录字段而非会话实际 DB `cwd` 判断目录是否变化；回读失败用 `if let Some` 静默跳过。
- **修复计划**：`record_cwd_switch` 比对 DB 当前实际 `cwd` 与 `to_cwd` 决定是否触发 Plan 失效；回读失败时工具分支返回 `HostError::Failed`、手动 `/cd` 弹 Danger toast（fail-closed）。

### P2-6：子代理 Plan 拦截在 DB 读失败时 fail-open、`restore_steer_draft` 未校验会话与空编辑器、自定义 Explorer 引导与 admission 冲突、`steer.rs` 用窗格缓存模式
- **位置**：`src/event/chat/subagent/panel.rs:23-35,107`、`src/event/chat/subagent/settle.rs:233-239,939-959`、`src/event/chat/subagent/snapshot.rs:441-449`、`src/event/chat/steer.rs:721-730`
- **关键点**：读库失败被 `is_some_and` 当成非 Plan 放行；`restore_steer_draft` 不校父会话且把旧 steer 拼到新稿上；角色指导对自定义 Explorer 推荐 `spawn_agent(role=自定义名)` 但 `admission.rs` 只放行内置 `explorer`。
- **错误原因**：`with_db` 把无 DB 与读库错误混成 `None`；`snapshot.rs` 只判 `base_role == Explorer` 未判内置名；`steer.rs` 直接读 `pane.lx.work_mode`。
- **修复计划**：持久化会话读库失败按 Plan/拒绝处理（fail-closed）；`restore_steer_draft` 校验父会话绑定且仅回填空编辑器；`snapshot.rs` 仅对内置 `explorer` 推荐按该角色 spawn；`steer.rs` 优先取 DB 权威模式。

### P2-7：v60 迁移对已存在同名列未校验 `NOT NULL` / `DEFAULT 0` / `CHECK`；`plan_bound_docs_json` 损坏静默降级为空
- **位置**：`src/db/migration/v60_plan_doc_review.rs:9-52`、`src/db/work_mode.rs:110-113,516-519`
- **关键点**：可空或默认 1 的同名列能通过 v60 迁移校验；损坏的 `plan_bound_docs_json` 被当成空列表放行。
- **错误原因**：`validate_existing_plan_doc_review_column` 未读取 `notnull`、`dflt_value` 与表定义 `CHECK`；`session_work_mode` 使用 `.ok().unwrap_or_default()` 吞掉 JSON 错误。
- **修复计划**：校验 `notnull == 1`、`dflt_value == "0"` 且表 DDL 含 `plan_doc_review_started` 的 `CHECK (... IN (0, 1))`；非 `None` 的 `plan_bound_docs_json` 反序列化失败返回 `InvalidData`。

### P2-8：`BuildReviewPanel` 窄屏右标题先截掉 `Includes draft`，且 footer 使用 `Esc close`
- **位置**：`src/ui/main_content/lx/slash.rs:706-711`、`src/ui/text/work_mode.rs:45`
- **关键点**：40 列窄屏下 `2 docs · v:12345678 · Includes draft` 尾部截断先丢掉草稿提示；footer 违背全项目小写 `esc close` 约定。
- **错误原因**：`Includes draft` 拼在右标题末尾；常量大小写未对齐 `docs/standards/tui-design-requirements.md`。
- **修复计划**：右标题改为 `Includes draft · {meta}` 优先保草稿提示；footer 改为 `↑↓ select · ↵ confirm · esc close`。

### P2-9：Feature 文档（`design.md` / `task.md`）与当前 HEAD 实现不同步
- **位置**：`docs/feature/lx-plan-build-explicit-approval/{design.md,task.md}`
- **关键点**：缺少 `bind_plan_docs` 工具与 `◆ Bind plan docs` 卡片、`PROMPT_VERSION = "lx-36"`、空窗格 `work_mode_epoch = 0` 归一化规则（`f3d656c3`），且 `task.md` 顶部“已完成”与正文大量未勾选 `[ ]` 矛盾。
- **修复计划**：完成本轮 P1–P3 修复与验证后，统一同步 `design.md` 与 `task.md` 并如实记录测试命令与通过数（仅保留 T6.2 人工手测项未勾选）。

---

## P3

### P3-1：重复 `WorkModeUpdated(open_review_panel=true)` 会重建已打开的同一审批面板并重置选择
- **位置**：`src/app/update/chat/daemon.rs:1579-1585`
- **修复计划**：若当前 `slash` 已是同一 `request_id` 的 `BuildReviewPanel`，保持现状不重建。

### P3-2：`CompactAndBuild` 缺少与 `ApproveAndBuild` 对称的 session/epoch 过期校验
- **位置**：`src/app/update/chat/work_mode.rs:490-521`
- **修复计划**：补齐 `session_id` 与 `epoch` 校验，过期提示 `LX_WORK_MODE_REVIEW_STALE` 且不发起无意义压缩。

### P3-3：`project_build_approved_display` 对 Documents 交接附言中含 `\nReviewed plan proposal:\n` 误判为内联 Proposal 歧义
- **位置**：`src/chat/work_mode.rs:918-944`
- **修复计划**：仅在首个 `\n\nAdditional user instructions:\n` 之前的交接正文内判定 `is_inline_proposal`。

### P3-4：流式 `bind_plan_docs` 参数未完成时短暂显示 `read-only`
- **位置**：`src/ui/main_content/lx/history/tool/work_mode.rs:287-326`
- **修复计划**：`bind_plan_docs` 在 `bound_docs` 为空且处于流式/无理由时不渲染 `read-only` 占位。

### P3-5：本地多窗格同会话下 `handle_request_build` 未同步其它同会话窗格的 `pending_build_review`
- **位置**：`src/event/chat/work_mode.rs:1441-1446`
- **修复计划**：创建/复用后同步更新同会话其它窗格的 `pending_build_review`（不抢占其当前面板）。

### P3-6：陈旧注释与 `build_approved` 轻量判断
- **位置**：`src/ui/main_content/lx/history/build_approved.rs:11-15`、`src/ui/main_content/lx/history/tool/work_mode.rs:1-18`、`src/chat/work_mode.rs:8,740`
- **修复计划**：同步修正陈旧注释，并在 `is_build_approved` / sticky 路径补齐轻量短路与回归断言。

---

## 修复执行与验证记录

- **P1-1 ~ P1-3**：全部已修复并验证（`authoritative: bool` 打破同 epoch 同步回环；`finalize_approve_and_build` 忙态复核 + `BeginChatTurn` 派发校验 + 清理 `<build_approved>` XML/恢复附言/准确 toast；粘贴与剪切重置 `BuildReviewPanel` 回 `StayInPlan`）。
- **P2-1 ~ P2-9**：全部已修复并验证（动态 `<plan_mode>` 统一 `bind_plan_docs`；两处失败恢复尊重 `post_consume_revision`；全链路补齐 `plan_doc_review_started` 与 Build 清理；`set_plan_bound_docs` / `handle_enter_plan` / 无 DB 面板 fail-closed；`cwd_switch` 仅真实活动目录变化才失效 Plan 且回读失败 fail-closed；子代理详情/settle/steer/角色引导 fail-closed 与内置 `explorer` 对齐；v60 同名列 `NOT NULL`/`DEFAULT 0`/`CHECK` 校验与损坏 `plan_bound_docs_json` 报错；窄屏优先保留 `Includes draft` 与小写 `esc close`；同步 `design.md` 与 `task.md`）。
- **P3-1 ~ P3-6**：已修复（重复广播不重建同单面板、`CompactAndBuild` 过期校验、Documents 附言不误判内联 Proposal、流式 `bind_plan_docs` 不闪现 `read-only`、本地多窗格同步 `pending_build_review`、修正陈旧注释）。
- **验证**：`rustfmt --edition 2024 --check` 通过；`cargo clippy --all-targets -- -D warnings` 0 errors；18 组定向测试共 131/131 通过。
