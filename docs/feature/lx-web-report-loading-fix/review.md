# `lx` 与右侧 `Web` `/report` 永久 Loading 修复 — 代码 Review

- **Review 日期**：2026-11-28
- **分支 / 范围**：`fix/lx-web-report-loading-fix` 相对 `dev` 的全部改动（`c28c0b8a..341d918b`，共 8 个提交、10 个文件），同步追踪 `/report` 全生命周期路径
- **方法**：`codegraph` 调用链与爆破半径分析 + `codebase-memory-mcp` 符号索引检索 + 全量 134 个 `Effect` 变体集合穷举审计 + 逐路径状态机推演
- **结论**：主根因（`persistence.pump` 吞掉 `GenerateWebReport` / `LaunchWebReportTab` 与同源 `SetExternalAgentModel` / `SetExternalDefaultModel`）已在前序提交中修复；本次 Review **未发现崩溃级 P0**，发现 **2 项 P1、5 项 P2、2 项 P3**，现已全部修复闭环并随 `fix/lx-web-report-loading-fix` 合并入 `dev`（merge `460a5e97`），worktree 与隔离开发库已清理。

---

## P0 — 合并前必须修复（阻塞级）

- 无（前序提交 `bc36ac86..b02e3ce5` 已消除主阻塞缺陷）。

---

## P1 — 高概率状态错误与交接丢失

### P1-1 `/report` 生成期间发送普通消息会静默抹掉 `web_report` 并丢弃结果

- **位置**：`src/app/update/chat/web.rs:134-210`、`src/app/update/chat/mod.rs:258-259`
- **关键点**：`chat::try_send` 的 `busy` 判据仅包含 `!request.can_send() || compact.is_running() || session_busy`，未包含 `web_report.is_some()`；`try_send_ai_web` 在构造用户消息时无条件执行 `target.lx.web_report = None;`（L207）。
- **错误原因**：在 `Generating report...` 进行中，`/report` 重入与 `/rewind` 都被拦截并提示 `LX_WEB_REPORT_RUNNING`，但用户直接输入普通消息并按 Enter 时会放行：第 207 行直接抹除 `web_report` 并开启网页对话流，后台一次性本地模型总结请求仍在运行（最长可持续 ≥ 10 分钟），待 `ReportFinished` 回投时因 `same_op == false` 被静默丢弃，用户既得不到报告也收不到任何提示。
- **修复**：在 `try_send_ai_web` 处理完 `/` 斜杠命令后、构造消息前检查 `target.lx.web_report.is_some()`，命中共用 `LX_WEB_REPORT_RUNNING` 黄色提示并保留草稿返回 `true`；移除 L207 无条件 `target.lx.web_report = None;`。
- **回归**：新增 `sending_message_while_web_report_running_is_blocked_and_preserves_report`。

### P1-2 右侧 `Web` 工作区滞后捕获，且主区先切入口后插芯片存在不可逆清空风险

- **位置**：`src/app/state/lx/web.rs:300-307`、`src/app/update/chat/web_report.rs:140-149, 220-242`
- **关键点**：
  1. `WebReportRunning` 未保存发起 `/report` 时的 `source_workspace`，右侧 `Web` 在 `on_web_report_finished` 时读取完成时刻的 `state.active_workspace`（L223）。
  2. 主区 / 独立 `lx` 在 `on_web_report_finished` 先调 `set_lx_entry(state, pane, pending.target_entry)` 触发 crossing 全量重置（`chat.reset_session_view()`），再调用 `insert_report_chip`（L230-236）。
- **错误原因**：
  1. 用户在右侧 `Web` 等待报告生成期间切到另一个工作区浏览时，报告完成后新终端标签页会错建在完成时刻的工作区，而不是发起报告时的工作区。
  2. 主区若遇到 `target.lx.plain == true` 导致 `insert_report_chip` 拒绝写入，原 AI Web 会话视图已被 `set_lx_entry` 不可逆清空。
- **修复**：
  1. 在 `WebReportRunning` 增加 `source_workspace: usize`（`apply_enter` 冻结为 `state.active_workspace`），右侧 `Web` 投递 `LaunchWebReportTab` 时使用 `pending.source_workspace`。
  2. 主区 / 独立 `lx` 在调用 `set_lx_entry` 前前置校验目标窗格仍存在且 `!target.lx.plain`；不可插入时留在原 Web 页并提示 `LX_REPORT_UNAVAILABLE`，不破坏原对话。
- **回归**：新增 `right_web_report_targets_source_workspace_even_after_workspace_switch` 与 `main_web_report_skips_entry_switch_when_pane_is_plain`。

---

## P2 — 语义错配、残余提示、测试盲区与文档失真

### P2-1 上下文漂移丢弃回执时未清理残留 `Generating report...` Toast

- **位置**：`src/app/update/chat/web_report.rs:150-155, 197-199`、`src/app/update/chat/web_report/tests.rs:609`
- **关键点**：`apply_enter` 启动报告时在 `target.lx.toast` 写入 `LX_REPORT_GENERATING`（2s TTL）；`on_web_report_finished` 在 `same_op && !context_valid` 时只清 `web_report`，未清理仍挂在窗格上的 `LX_REPORT_GENERATING` Toast。
- **错误原因**：状态区进度条已随 `web_report.take()` 消失，但 `Generating report...` Toast 仍停留直到 2 秒过期；且单测 `tests.rs:609` 通过手动写 `lx.toast = None` 掩盖了这一缺陷。
- **修复**：在 `!context_valid` 分支中，若 `target.lx.toast` 的消息等于 `text::detail::LX_REPORT_GENERATING` 则顺带置 `None`；移除单测中手动清零的 `lx.toast = None`。
- **回归**：更新 `web_report_finished_clears_loading_when_same_op_context_drifted` 直接断言残留 `LX_REPORT_GENERATING` Toast 被自动清除。

### P2-2 `Effect::RevealInFileManager` 语义误归入 `Effect::is_ai_web`

- **位置**：`src/app/state/lx/web.rs:403`、`src/db/service.rs:666-669, 706`、`src/event/chat/mod.rs:423-474, 610-612`、`src/event/chat/web.rs:209-216`、`src/app/update/chat/viewport.rs:797`
- **关键点**：`Effect::RevealInFileManager` 同时被原生聊天附件卡片（`viewport.rs:797`）和 AI Web 原图下载（`web.rs:484`）发出。
- **错误原因**：将其无条件归为 `Effect::is_ai_web` 属于语义混装，不仅会让持久化兜底日志误报 `"ai web effect reached persistence pump"`，也把通用系统文件定位能力错误耦合进 AI Web 分流谓词。
- **修复**：将 `Effect::RevealInFileManager { .. }` 从 `Effect::is_ai_web` 移出，显式纳入 `db::service::is_network_effect` 与 `event::chat::mod::pump_chat_streams`（提取 `is_chat_stream_effect` 辅助函数同时消除双份重复 `matches!` 并把 `src/event/chat/mod.rs` 压回 ≤ 1000 行），并在 `pump_chat_streams` 中直接调度 `RevealInFileManager`（与 `db::service::execute` 通用告警分支对齐）。
- **回归**：在 `effect_routing_tests` 中验证 `RevealInFileManager.is_ai_web(&state) == false` 且 `persistence.pump` 仍将其完整放行。

### P2-3 `effect_is_ai_web_matches_web_module_predicate` 遗漏 `StartAiWebStream` 且为同义反复断言

- **位置**：`src/db/service/effect_routing_tests.rs:96-179`
- **关键点**：样本集漏掉 `Effect::StartAiWebStream`、主区 `AiWeb` 窗格的 `ListChatSessions` 与无效 `PaneId`；断言只比较 `effect.is_ai_web(&state) == web::is_ai_web_effect(&state, &effect)`。
- **错误原因**：`web::is_ai_web_effect` 已改为一行委托 `effect.is_ai_web(state)`，等价于测 `f(x) == f(x)`，无法捕获判反或变体遗漏；同时与设计文档声称的“覆盖全部 AI Web 变体”不符。
- **修复**：补全 `StartAiWebStream`、主区 `AiWeb` 窗格与未知 `PaneId` 的 `ListChatSessions`，以 `[(effect, expected_bool)]` 显式校验预期结果与委托一致性。

### P2-4 事件层顺序测试缺少右侧会话不变性断言且清理未使用 RAII Guard

- **位置**：`src/event/chat/web/tests.rs:360-552`
- **关键点**：场景 B 在 `pump_chat_streams` 之后未断言 `state.right_web.lx` 保持原入口/会话/消息/空草稿不变，临时 handoff 文件清理直接写在测试尾部。
- **错误原因**：测试中途一旦断言失败会遗留 `<user_data_root>/tmp/web-report-*.json` 到磁盘；同时缺少与 `design.md` 一致的“原右侧 Web 会话保持不变”验证。
- **修复**：补充 `state.right_web.lx` 全量不变性断言，并用基于 `Drop` 的 `HandoffCleanupGuard` 确保临时文件在任何路径下都会清理。

### P2-5 `design.md` 与 `task.md` 多处行数、行号及测试描述失真

- **位置**：`docs/feature/lx-web-report-loading-fix/design.md:120-130, 185, 355-373`、`docs/feature/lx-web-report-loading-fix/task.md:17-53`
- **关键点**：测试文件行数估计（`~130` vs `179`、`~430` vs `552`、`~630` vs `644`）与实际偏差；`design.md:185` 仍引用旧行号 `L704-776`；`task.md` 将 `effect_is_ai_web_matches_web_module_predicate` 归入阶段 1（实际于阶段 2 新增），且夸大场景 A/B 测试覆盖表述。
- **修复**：同步更新 `design.md` 与 `task.md`，补充 Review 发现的 P1–P3 修复记录与精确行号/行数。

---

## P3 — 边界加固与代码细节

### P3-1 独立 `lx` 消费 `--report-file` 缺目标入口白名单，且状态机测试未覆盖抢占/错误漂移/右侧改绑组合

- **位置**：`src/main.rs:158-162`、`src/app/update/chat/web_report/tests.rs`
- **关键点**：`apply_standalone_chat_cli` 接受 `LxEntry::from_cli_name(&handoff.entry)` 解析出的任意入口（包括 `AiWeb` / `Automation`），但 `/report` 交接仅允许目标为 `Native` / `Hybrid`；同时单测缺少以下组合：旧 `op_1` 回投不能误清在途新 `op_2`、上下文漂移下收到 `Err(...)` 同样只清 loading 不弹错误 Toast、`right_web` 经历 `SessionBound` 改绑后的 `LaunchWebReportTab.source`。
- **修复**：在 `src/main.rs` 限制 `handoff.entry` 仅接受 `LxEntry::Native | LxEntry::Hybrid`；在 `src/app/update/chat/web_report/tests.rs` 补齐上述 3 个组合回归用例。

### P3-2 `db::service::execute` 兜底遮蔽、`on_ai_web_session_bound` 遗漏 `changed` 标记与 `effects.rs` 索引注释

- **位置**：`src/db/service.rs:277-284`、`src/app/update/chat/web.rs:590-596`、`src/app/effects.rs:780-814`
- **关键点**：
  1. `db::service::execute` 先判断 `chat::handles(&effect)`，导致经异常路径进入 `execute` 的 AI Web 会话操作（`ListChatSessions` / `LoadChatSession` / `RenameChatSession` / `DeleteChatSession`）被当成本地聊天 DB 写而非进入 `effect.is_ai_web(state)` 警告兜底。
  2. `on_ai_web_session_bound` 若仅迁移 `web_report.source_session_id`（`chat.session_id` 已相等），`changed` 未同步置 `true`。
  3. `src/app/effects.rs` 仅定义 `Effect::is_openclaw`，未注记 `Effect::is_ai_web` 位于 `src/app/state/lx/web.rs`。
- **修复**：在 `db::service::execute` 先校验 `effect.is_openclaw()` 与 `effect.is_ai_web(state)` 再分流 `chat::handles`；`on_ai_web_session_bound` 更新 `web_report.source_session_id` 时同步置 `changed = true`；在 `src/app/effects.rs` 补充 2 行索引注释（保持 984/1000 行内）。

---

## 非本次范围观察项（不修改）

- `src/event/standalone.rs` 未调用 `agent_session::apply_effects`（`ListAgentSessions`）与 `session::apply_pty_effects_with_host`（`RestartPanePty`）：因独立单窗口 `lx` 无终端窗格不会发射这两类效应，属独立架构背景，不在本次修复范围。
- 报告在途时不支持 Esc 手动中断、右栏折叠后心跳空转：沿用已确认边界决策 A（保持与 `/compact`、详情 `/report` 一致的一次性超时机制，不新增手动取消）。

---

## 修复与验证记录（完成 P1–P3 修复后回填）

- **状态**：**全部 P1–P3 已修复并完成复验（`c28c0b8a` 至本次收口提交）**。
- **格式与静态检查**：
  - `cargo fmt --check`：通过（0 diff）
  - `cargo clippy --all-targets -- -D warnings`：通过（0 lint 错误）
  - 文件行数与禁用项核查：全部生产文件 ≤ 1000 行（`src/event/chat/mod.rs` 1000、`src/app/effects.rs` 983、`src/event/chat/web.rs` 955、`src/app/update/chat/web.rs` 839、`src/db/service.rs` 789、`src/app/state/lx/web.rs` 415、`src/app/update/chat/web_report.rs` 288、`src/main.rs` 215），全部测试文件 ≤ 1000 行（`src/db/service/effect_routing_tests.rs` 258、`src/event/chat/web/tests.rs` 568、`src/app/update/chat/web_report/tests.rs` 1000），改动生产代码无 `unwrap()`/`expect()`。
- **定向回归测试**：
  - `db::service::effect_routing_tests`：3/3 passed
  - `event::chat::web::tests`：9/9 passed
  - `app::update::chat::web_report::tests`：15/15 passed
  - `db::service::sandbox_tests`：4/4 passed
  - `app::update::chat::web::tests`：25/25 passed
  - `ui::main_content::lx::tests::chat_bar_and_history`：24/24 passed
  - `event::tests::right_web`：6/6 passed
  - `event::chat::tests::ack`：10/10 passed
