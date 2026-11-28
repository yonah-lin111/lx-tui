# 修复 lx 与右侧 Web `/report` 永久 Loading 及无法传递给 Native / Hybrid — 任务拆解

> 对应设计文档：`docs/feature/lx-web-report-loading-fix/design.md`  
> 状态：**已完成并验证，等待用户确认是否合并**

## 任务总览

- [x] **阶段 1**：先补复现测试（锁定 `persistence.pump` 吞掉效应与状态机边界缺陷）
- [x] **阶段 2**：收敛 `Effect::is_ai_web` 唯一来源并修复 `db::service::is_network_effect` 放行清单
- [x] **阶段 3**：加固 `on_ai_web_session_bound` 与 `on_web_report_finished` 状态机防死 loading 边界
- [x] **阶段 4**：执行精确测试、格式与 Clippy 校验，输出收口报告

---

## 阶段 1：补充复现测试（先红后绿）

### [x] Task 1.1：新增持久化泵效应路由防回归测试文件
- **涉及文件**：
  - `src/db/service/effect_routing_tests.rs`（新增，~130 行，避开已 1461 行的 `src/db/service/tests.rs`）
  - `src/db/service.rs`（尾部 `#[cfg(test)]` 区块新增 `mod effect_routing_tests;`）
- **关键改动**：
  1. 复用 `tests::trusted_service` 构造真实 `Persistence` 与 `AppState`（不依赖终端/PTY）。
  2. 新增 `persistence_pump_defers_web_report_effects_for_main_and_right_web_panes`：
     - 分别构造主区 `lx` 窗格与 `state.right_web_id` 的 `Effect::GenerateWebReport`，以及 `Native`/`Hybrid` 的 `Effect::LaunchWebReportTab`。
     - 调用 `service.pump(&mut state)` 后，断言所有 4 条效应均完整保留在 `state.effects` 中。
  3. 新增 `persistence_pump_defers_external_agent_model_effects`：
     - 构造 `Effect::SetExternalAgentModel` 与 `Effect::SetExternalDefaultModel`。
     - 调用 `service.pump(&mut state)` 后，断言 2 条效应均完整保留在 `state.effects` 中。
  4. 新增 `effect_is_ai_web_matches_web_module_predicate`：
     - 构造覆盖全部 AI Web 变体与代表性本地聊天变体的样本集，断言 `effect.is_ai_web(&state) == crate::event::chat::web::is_ai_web_effect(&state, &effect)`。
- **验收标准**：
  - 修改生产代码前，前两个用例稳定复现失败（`state.effects` 被清空），精准复现线上故障。

### [x] Task 1.2：在事件层补充真实循环顺序回归测试
- **涉及文件**：
  - `src/event/chat/web/tests.rs`（当前 357 行，新增后 ~430 行）
- **关键改动**：
  1. 新增 `#[tokio::test] async fn web_report_effects_survive_persistence_pump_and_reach_chat_stream_pump()`：
     - 场景 A（主区 `lx` AI Web）：构造完整对话并确认 `/report` -> 产生 `Effect::GenerateWebReport` -> 先调 `persistence.pump(&mut state)` -> 再调 `crate::event::chat::pump_chat_streams(&mut state, &mut streams, &tx, &persistence)` -> 从 `rx.recv().await` 收到 `AppEvent::AiWeb(AiWebEvent::ReportFinished { .. })` -> 经 `super::handle_event` 回投后断言 `target.lx.web_report.is_none()`。
     - 场景 B（右侧 `Web` Tab）：向 `state.effects` 放入 `Effect::LaunchWebReportTab`（`pane = state.right_web_id`，`target_entry = LxEntry::Hybrid`）-> 先调 `persistence.pump(&mut state)` -> 再调 `pump_chat_streams(...)` -> 断言新终端标签页已创建、`pending_launch` 命令包含 `--entry hybrid --report-file `，并删除测试生成的临时 handoff 文件避免污染磁盘。
- **验收标准**：
  - 真实模拟 `src/event/mod.rs` / `src/event/standalone.rs` 的双泵顺序；修改前失败，修改后稳定通过。

### [x] Task 1.3：在状态更新层补充边界加固单测
- **涉及文件**：
  - `src/app/update/chat/web_report/tests.rs`（当前 551 行，新增后 ~630 行）
- **关键改动**：
  1. 新增 `web_report_migrates_source_session_id_on_late_session_bound`：
     - 在临时会话 ID 下发起 `/report`（目标 `Hybrid`）-> 触发 `on_ai_web_session_bound` 绑定云端真实 ID -> 触发 `on_web_report_finished(..., Ok("body"))` -> 断言成功切至 `LxEntry::Hybrid`、输入框写入芯片且 `source` 使用新云端 ID、`web_report` 清空。
  2. 新增 `web_report_finished_clears_loading_when_same_op_context_drifted`：
     - 发起 `/report` 后，人为制造 `loading_session = true`（或 `session_id` 漂移而 `web_report` 未清）-> 触发同一 `operation_id` 的 `on_web_report_finished(..., Ok("late"))` -> 断言返回 `true`、`target.lx.web_report.is_none()`，且未改 `entry`、未写入芯片、未推送 `LaunchWebReportTab`、未弹 Toast。
- **验收标准**：
  - 修改前两用例失败，修改后稳定通过；且原有全部 `web_report::tests` 用例继续保持通过。

---

## 阶段 2：收敛 AI Web 效应唯一来源并修复持久化泵放行

### [x] Task 2.1：在 `src/app/state/lx/web.rs` 定义 `Effect::is_ai_web` 唯一来源
- **涉及文件**：
  - `src/app/state/lx/web.rs`（当前 388 行，改后 ~412 行；不修改已 982 行的 `src/app/effects.rs`）
  - `src/event/chat/web.rs`（当前 977 行，改后 ~965 行）
- **关键改动**：
  1. 在 `src/app/state/lx/web.rs` 新增 `impl crate::app::effects::Effect { pub fn is_ai_web(&self, state: &crate::app::state::AppState) -> bool { ... } }`，完整覆盖：
     - `StartAiWebStream` / `ResetAiWebSession` / `GenerateWebReport` / `LaunchWebReportTab` / `RevealInFileManager` / `DownloadAiWebOriginalImage`
     - AI Web 窗格的 `ListChatSessions`
     - AI Web 会话前缀的 `LoadChatSession` / `RenameChatSession` / `DeleteChatSession`
  2. 将 `src/event/chat/web.rs::is_ai_web_effect` 改为一行委托：`effect.is_ai_web(state)`。
- **验收标准**：
  - 全仓 AI Web 效应分类只有 `Effect::is_ai_web` 一份实现；所有触及文件行数均低于 1000 行。

### [x] Task 2.2：更新 `src/db/service.rs::is_network_effect` 与兜底日志分支
- **涉及文件**：
  - `src/db/service.rs`（当前 804 行，改后 ~790 行）
- **关键改动**：
  1. `is_network_effect(state: &AppState, effect: &Effect) -> bool`：
     - 入口统一判定 `if effect.is_openclaw() || effect.is_ai_web(state) { return true; }`；
     - 删除原先手抄的 AI Web `match` 块与 `matches!` 内旧 AI Web 变体；
     - 补齐 `Effect::SetExternalAgentModel { .. } | Effect::SetExternalDefaultModel { .. }`。
  2. `execute()` 兜底日志分支：
     - 删除 L630-634 零散 AI Web 变体；
     - 紧邻 `effect if effect.is_openclaw()` 新增 `effect if effect.is_ai_web(state)` 告警分支。
- **验收标准**：
  - `persistence.pump` 不再吞掉 `GenerateWebReport`、`LaunchWebReportTab`、`SetExternalAgentModel`、`SetExternalDefaultModel`。
  - Task 1.1 与 Task 1.2 全部转绿。

---

## 阶段 3：Web `/report` 状态机边界加固

### [x] Task 3.1：`on_ai_web_session_bound` 同步迁移在途 `web_report.source_session_id`
- **涉及文件**：
  - `src/app/update/chat/web.rs`（L590 附近）
- **关键改动**：
  - 当 `target.lx.chat.session_id` 从 `from_session_id` 改绑为新 `session_id` 时，若 `target.lx.web_report` 存在且 `source_session_id.as_deref() == Some(from_session_id)`，同步更新为 `Some(session_id.clone())`。
- **验收标准**：
  - 云端 `SessionBound` 晚于 `/report` 启动到达时，报告仍能正常完成并携带最新云端会话 ID 作为 chip `source`。

### [x] Task 3.2：`on_web_report_finished` 分离任务认领与上下文校验
- **涉及文件**：
  - `src/app/update/chat/web_report.rs`（L168-194）
- **关键改动**：
  - 先检查 `target.lx.web_report.as_ref().is_some_and(|r| r.operation_id == operation_id)`；不匹配直接 `return false`。
  - 匹配时立即 `let Some(pending) = target.lx.web_report.take() else { return false; };` 解除 loading。
  - 再计算 `context_valid`（`entry == AiWeb`、`ai_web_site == pending.site`、`session_id == pending.source_session_id`、`!loading_session`、`!request.is_busy()`）；为 `false` 时返回 `true`（触发重绘清掉 loading）并丢弃结果，不执行任何切换/填芯片/新开 Tab/Toast。
- **验收标准**：
  - Task 1.3 与全部原有 `web_report::tests` 用例通过。

---

## 阶段 4：精确校验与收口

### [x] Task 4.1：运行精确测试与静态检查
- **执行命令**（优先经 `rtk` 封装，失效时退回原命令）：
  1. `cargo fmt --check`
  2. `cargo test db::service::effect_routing_tests`
  3. `cargo test event::chat::web::tests`
  4. `cargo test app::update::chat::web_report::tests`
  5. `cargo test db::service::sandbox_tests`
  6. `cargo clippy --all-targets -- -D warnings`
- **验收标准**：
  - 全部测试通过、格式无 diff、clippy 零警告。
  - 修改的所有生产文件 ≤ 1000 行、测试文件 ≤ 1500 行，无 `unwrap()`/`expect()` 泄漏到生产代码。
