# 修复 lx 与右侧 Web `/report` 永久 Loading 及无法传递给 Native / Hybrid — 设计文档

## 1. 背景、问题现象与现场取证

### 1.1 问题现象

用户在 **主区 / 独立 `lx` 页的 AI Web 模式** 以及 **右侧面板 `Web` Tab** 中，执行 `/report [note]` 并在目标面板选择 `Native Agent` 或 `Hybrid Agent` 后：

1. 界面状态区持续显示 `Generating report... (47s)`（秒数不断递增，永远不会结束）。
2. 既不会返回错误 Toast，也不会切到 `Native` / `Hybrid` 并在输入框填入 `[Web Report]` 折叠芯片（右侧 `Web` 也不会新开目标 `lx chat` 标签页）。
3. 实际后台**从未发出任何本地模型总结 HTTP 请求**。

### 1.2 运行日志取证

核查 `~/.lx-t-dev/logs/lx-tui.log.2026-11-28`（与问题截图时间 2026-11-28 16:35:26 精确吻合）：

```text
# 右侧 Web Tab（role=tui）执行 /report 时：
role=tui pid=61386 2026-11-28T08:26:06.556258Z  WARN lx_tui::db::service: chat effect reached the non-chat persistence path

# 独立 lx 窗口（role=lx-chat）执行 /report 时（47s 后截图）：
role=lx-chat pid=71338 2026-11-28T08:34:35.881536Z  WARN lx_tui::db::service: chat effect reached the non-chat persistence path
```

同期日志中不存在任何 `kind="web_report"` 的 `lx::agent::request` 日志，证实后台总结请求在发往网络层之前就已经被吞掉。

---

## 2. 根因深度分析

### 2.1 主根因：双份白名单漂移，`persistence.pump` 提前吞掉 Web Report 效应

在完整 TUI 主循环（`src/event/mod.rs`）与独立 `lx chat` 主循环（`src/event/standalone.rs`）中，每一轮事件循环对 `state.effects` 的消费顺序严格固定为：

```text
web_report::apply_enter()
  ├── target.lx.web_report = Some(WebReportRunning { ... })   // UI 开始渲染 Generating report...
  └── state.effects.push(Effect::GenerateWebReport { ... })
        │
        ▼
[1] persistence.pump(state)                      // src/event/mod.rs:514 (via pump_with_layout_sync)
        │                                        // src/event/standalone.rs:246
        ├── is_network_effect(state, &effect) ?
        │     ├── true  ──► 放入 deferred，原样留给后续事件层
        │     └── false ──► self.execute(state, effect)  ◄── 命中此处！
        │                     ├── chat::handles(&effect)      == false
        │                     ├── workspace::handles(&effect) == false
        │                     └── _ => tracing::warn!("chat effect reached the non-chat persistence path"); false
        │                         （效应被永久丢弃！）
        ▼
[2] chat::pump_chat_streams(...)                 // src/event/mod.rs:535 / src/event/standalone.rs:268
        └── web::is_ai_web_effect(state, effect) // 永远收不到 GenerateWebReport
            └── web::report::start(...)          // 永远不会被调用！
```

造成该缺陷的结构性原因在于 **AI Web 效应分类存在两份独立维护的白名单**：

1. **`src/event/chat/web.rs:147-163`**（事件层消费判定）：
   已包含 `Effect::GenerateWebReport { .. }` 与 `Effect::LaunchWebReportTab { .. }`。
2. **`src/db/service.rs:705-776`**（持久化泵放行判定 `is_network_effect`）：
   手抄了一份 AI Web 匹配分支，**遗漏了**：
   - `Effect::GenerateWebReport { .. }`（导致主区 `lx` 与右侧 `Web` 都无法启动总结，永久停在 `Generating report...`）
   - `Effect::LaunchWebReportTab { .. }`（即使总结成功返回，右侧 `Web` 推送该效应后也会被 `persistence.pump` 再次吞掉，导致无法新开 `Native`/`Hybrid` 标签页）

### 2.2 同源漏网效应审计

逐一比对 `src/event/chat/mod.rs:423-442`（`pump_chat_streams` 消费集合）与 `src/db/service.rs:705-776`（`is_network_effect` 放行集合）后，发现同一处白名单还遗漏了两条 Hybrid 外部 Agent 效应：

| 效应 | `pump_chat_streams` 是否消费 | `db/service/chat.rs::handles` 是否处理 | `is_network_effect` 是否放行 | 现状后果 |
| --- | --- | --- | --- | --- |
| `Effect::GenerateWebReport` | 是（经 `web::is_ai_web_effect`） | 否 | **否（漏掉）** | 被 `persistence.pump` 吞掉，永久 loading |
| `Effect::LaunchWebReportTab` | 是（经 `web::is_ai_web_effect`） | 否 | **否（漏掉）** | 被 `persistence.pump` 吞掉，右侧无法新开 Tab |
| `Effect::SetExternalAgentModel` | 是（`src/event/chat/mod.rs:574`） | 否 | **否（漏掉）** | 被 `persistence.pump` 吞掉，切外部模型失效 |
| `Effect::SetExternalDefaultModel` | 是（`src/event/chat/mod.rs:590`） | 否 | **否（漏掉）** | 被 `persistence.pump` 吞掉，设外部默认模型失效 |

> 注：`connect::apply_effects`（L507）、`inventory::apply_mcp_effects`（L508）、`agent_session::apply_effects`（L509）与 `apply_pty_effects_with_host`（L512）均排在 `persistence.pump`（L514）之前执行，不受影响；但凡排在 `persistence.pump` 之后消费的效应都必须由 `is_network_effect` 显式放行。

### 2.3 状态机边界隐患（次生永久 Loading 风险）

核查 `src/app/update/chat/web.rs` 与 `src/app/update/chat/web_report.rs`，发现两处同样可能导致 `web_report` 永久卡在 loading 的状态机缺口：

1. **云端会话 ID 迟到绑定导致 `source_session_id` 失配**：
   - `on_ai_web_session_bound`（`src/app/update/chat/web.rs:576-605`）会把 `target.lx.chat.session_id` 从临时 ID（如 `ai-web-1-1`）改绑为云端真实 ID（如 `ai-web-ds-abc`），并同步迁移了 `image_originals` 的 `session_id`，但**未同步迁移在途 `target.lx.web_report.source_session_id`**。
   - 若 `SessionBound` 在 `/report` 启动之后到达，后续 `on_web_report_finished` 比对 `target.lx.chat.session_id == running.source_session_id` 将恒为 `false`。
2. **命中当前 `operation_id` 但上下文漂移时未清 `web_report`**：
   - 当前 `on_web_report_finished`（`src/app/update/chat/web_report.rs:178-190`）将 `running.operation_id == operation_id` 与其他上下文守卫（`entry`、`site`、`session_id`、`loading_session`、`request.is_busy()`）全部 `&&` 在一起：
     ```rust
     if !matches {
         return false;
     }
     target.lx.web_report.take()
     ```
   - 一旦 `running.operation_id == operation_id` 成立（说明当前唯一在途后台任务已终结，未来**绝不会再发第二次回投**），但任一上下文守卫为 `false`，直接 `return false` 会跳过 `take()`，把 `target.lx.web_report` 永远遗留在 `Some(...)`，UI 永久卡在 `Generating report...`。

### 2.4 为何原有测试未能拦截

- `src/event/chat/web/tests.rs` 仅单测了 `super::is_ai_web_effect(&state, &effect)` 和 `super::apply_effect(...)`，**没有模拟真实主循环中先 `persistence.pump(&mut state)` 再 `pump_chat_streams(...)` 的先后顺序**。
- 对比 `src/db/service/sandbox_tests.rs::persistence_pump_defers_answer_approval_to_chat_streams`，正是通过显式验证 `persistence.pump` 不会吞掉 `AnswerApproval` 才杜绝了此类回归。

---

## 3. 已确认的边界与设计决策

以下三项决策已通过逐轮盘问与用户确认：

| 决策项 | 确认结论 |
| --- | --- |
| **修复范围与架构收敛** | 选 **B**：仿照 `Effect::is_openclaw()` 收敛 AI Web 效应判定为唯一来源（`Effect::is_ai_web(&self, state: &AppState)`），供 `db::service` 与 `event::chat::web` 共用；顺手在 `is_network_effect()` 补齐同源漏网的 `SetExternalAgentModel` / `SetExternalDefaultModel`；补充 `persistence.pump` → `pump_chat_streams` 顺序防回归测试。 |
| **状态机防御边界** | 选 **B**：两处一并加固——`on_ai_web_session_bound` 同步迁移在途 `web_report.source_session_id`；`on_web_report_finished` 只要命中当前 `operation_id` 先 `take()` 清掉 `web_report`，若上下文已漂移则仅丢弃结果（不切入口、不填芯片、不新开 Tab、不弹误导 Toast），杜绝死 loading。 |
| **传递行为与取消策略** | 选 **A**：保持现有传递语义不变（主区 / 独立 `lx` 原地切入口并填 `[Web Report]` 芯片；右侧 `Web` 保留原对话并在当前工作区新开聚焦终端 Tab 经 `--report-file` 交接），超时机制维持与 `/compact`、详情 `/report` 一致，不新增中途手动取消交互。 |

---

## 4. 详细技术方案与关键代码

### 4.1 文件行数与模块归属检查

严格遵守项目规范（生产代码单文件上限 1000 行；测试文件建议 ≤ 1000 行、上限 1500 行；`app/` 与 `ui/` 边界清晰）：

| 文件 | 改前行数 | 阶段 1-4 后行数 | Review 修复后预估 | 合规说明 |
| --- | --- | --- | --- | --- |
| `src/app/effects.rs` | 982 | 982 | ~984 | 仅在 `impl Effect` 补 2 行索引注释指向 `Effect::is_ai_web`，低于 1000 行上限 |
| `src/app/state/lx/web.rs` | 388 | 414 | ~416 | 同 crate 下为 `Effect` 实现 `is_ai_web`（移出 `RevealInFileManager`），`WebReportRunning` 增加 `source_workspace` |
| `src/event/chat/mod.rs` | 1010 | 1010 | ~995 | 提取 `is_chat_stream_effect` 消除双份 `matches!`，直接处理 `RevealInFileManager` |
| `src/event/chat/web.rs` | 977 | 963 | ~956 | `is_ai_web_effect` 委托 `effect.is_ai_web(state)`，移除通用 `RevealInFileManager` 分支 |
| `src/db/service.rs` | 804 | 787 | ~793 | 复用 `effect.is_ai_web(state)`、补外部模型与 `RevealInFileManager` 放行，并在 `execute()` 前置 `is_openclaw`/`is_ai_web` 防御 |
| `src/app/update/chat/web.rs` | 822 | 827 | ~837 | `try_send_ai_web` 在 `web_report` 在途时拦截普通消息；`on_ai_web_session_bound` 同步迁移并置 `changed` |
| `src/app/update/chat/web_report.rs` | 259 | 265 | ~285 | 冻结 `source_workspace`、前置不可插入校验、分离 `operation_id` 认领并清理残余 `LX_REPORT_GENERATING` Toast |
| `src/main.rs` | 211 | 211 | ~212 | `apply_standalone_chat_cli` 仅接受 `Native \| Hybrid` handoff 入口 |
| `src/db/service/effect_routing_tests.rs` | 新增 | 179 | ~210 | 避开已 1461 行的 `src/db/service/tests.rs`，镜像 `sandbox_tests.rs` 单独建场景测试文件 |
| `src/event/chat/web/tests.rs` | 357 | 552 | ~585 | 新增 `persistence.pump` → `pump_chat_streams` 顺序测试、右侧不变性断言与 RAII 清理守卫 |
| `src/app/update/chat/web_report/tests.rs` | 551 | 644 | ~760 | 新增状态机边界、竞态组合与防抢占单测 |

---

### 4.2 模块一：收敛 AI Web 效应分类唯一来源

#### 4.2.1 `src/app/state/lx/web.rs`

在 `is_ai_web_session` / `WebReportRunning` 所在模块中为 `crate::app::effects::Effect` 实现 `is_ai_web(&self, state: &crate::app::state::AppState) -> bool`（与 `Effect::is_openclaw(&self)` 对齐，零循环依赖，且不撑爆已 982 行的 `src/app/effects.rs`；通用附件/文件定位 `RevealInFileManager` 保留在通用效应放行集合中，不混入 AI Web）：

```rust
impl crate::app::effects::Effect {
    /// 是否属于 AI Web 效应（流、重置、`/report` 生成与跨容器交接、图片下载，
    /// 或 AI Web 窗格/会话下的历史读写）。
    ///
    /// 持久化泵（`db::service::is_network_effect`）与事件层（`event::chat::web::is_ai_web_effect`）
    /// 共用此唯一来源，避免新增 AI Web 效应时两边白名单漂移导致效应被持久化层静默丢弃。
    pub fn is_ai_web(&self, state: &crate::app::state::AppState) -> bool {
        use crate::app::effects::Effect;
        match self {
            Effect::StartAiWebStream { .. }
            | Effect::ResetAiWebSession { .. }
            | Effect::GenerateWebReport { .. }
            | Effect::LaunchWebReportTab { .. }
            | Effect::DownloadAiWebOriginalImage { .. } => true,
            Effect::ListChatSessions { pane } => state
                .pane_anywhere(*pane)
                .is_some_and(|p| p.lx.entry == super::LxEntry::AiWeb),
            Effect::LoadChatSession { session_id, .. }
            | Effect::RenameChatSession { session_id, .. }
            | Effect::DeleteChatSession { session_id, .. } => is_ai_web_session(session_id),
            _ => false,
        }
    }
}
```

#### 4.2.2 `src/event/chat/web.rs`

将 `is_ai_web_effect`（L147-163）精简为直接委托唯一来源：

```rust
/// 该效应是否属于 AI Web（流启动、重置、`/report`，或 AI Web 窗格下的会话列表/加载/改名/删除）。
pub fn is_ai_web_effect(state: &AppState, effect: &Effect) -> bool {
    effect.is_ai_web(state)
}
```

> 保留原函数签名 `pub fn is_ai_web_effect(state: &AppState, effect: &Effect) -> bool`，外部调用点（`src/event/chat/mod.rs`、测试文件）零破坏。

---

### 4.3 模块二：持久化泵放行规则统一与同源漏网修复（`src/db/service.rs`）

#### 4.3.1 `is_network_effect`（原 `L705-776`，收敛后 `L704-757`）

1. 在函数入口同时检查 `effect.is_openclaw() || effect.is_ai_web(state)`，移除手抄的 AI Web `match` 块以及 `matches!` 里的 AI Web 专有变体；保留通用 `Effect::RevealInFileManager { .. }` 在显式放行列表中。
2. 在 Hybrid 外部 Agent 放行段补齐遗漏的 `Effect::SetExternalAgentModel { .. }` 与 `Effect::SetExternalDefaultModel { .. }`。
3. 在 `execute()` 入口将 `is_openclaw()` 与 `is_ai_web(state)` 防御分支置于 `chat::handles(&effect)` 之前，防止 AI Web 会话操作经异常路径误落本地 DB 写。

```rust
/// 是否为聊天网络/撤销效应（由事件层执行，非同步 DB 写）。
fn is_network_effect(state: &AppState, effect: &Effect) -> bool {
    if effect.is_openclaw() || effect.is_ai_web(state) {
        return true;
    }
    matches!(
        effect,
        Effect::StartChatStream { .. }
            | Effect::ReloadDiskConfig { .. }
            | Effect::CancelChatStream { .. }
            | Effect::AnswerAsk { .. }
            | Effect::AnswerApproval { .. }
            | Effect::AnswerExternalApproval { .. }
            | Effect::AnswerExternalUrl { .. }
            | Effect::CancelExternalAsk { .. }
            | Effect::Btw(_)
            // 进程效应与网络效应同一处置：持久化泵不碰，交给事件层。
            | Effect::ListSessionProcesses { .. }
            | Effect::StopSessionProcess { .. }
            | Effect::ListSubagents { .. }
            | Effect::LoadSubagentSession { .. }
            | Effect::CancelSubagents { .. }
            | Effect::StopSubagentsByUser { .. }
            | Effect::DrainSubagentReports { .. }
            | Effect::LoadExternalAgents { .. }
            | Effect::StopExternalAgents { .. }
            | Effect::CancelExternalAgents { .. }
            | Effect::SetExternalAgentModel { .. }
            | Effect::SetExternalDefaultModel { .. }
            // 面板追问/steer/报告要由 `apply_subagent_effects` 做 resume + 入队，持久化泵不能吞掉。
            | Effect::SendSubagentUserInput { .. }
            | Effect::SteerSubagent { .. }
            | Effect::SendSubagentReport { .. }
            // 停止面板的受管进程同样只有事件层持有句柄。
            | Effect::StopAllSessionProcesses { .. }
            | Effect::PrepareRewind { .. }
            | Effect::ExecuteRewind(_)
            | Effect::PrepareDetailRewind { .. }
            | Effect::ExecuteDetailRewind(_)
            | Effect::CompactDetail { .. }
            | Effect::ExecuteCompact(_)
            | Effect::RevertCompact(_)
            | Effect::RevertModelSwitch(_)
            | Effect::DeleteRecap(_)
            | Effect::GenerateSessionTitle { .. }
            | Effect::GenerateRecap { .. }
            | Effect::GeneratePromptBlockTitle { .. }
            | Effect::BeginUserShell { .. }
            | Effect::CancelUserShells { .. }
            | Effect::RefreshMcpCatalog { .. }
            | Effect::RestartMcpServer { .. }
            | Effect::RestartPanePty { .. }
    )
}
```

#### 4.3.2 `execute()` 兜底日志分支（L629-675）

与 `effect if effect.is_openclaw()` 对齐，将 AI Web 兜底统一收敛为 `effect if effect.is_ai_web(state)`，移除 L630-634 零散罗列的旧 AI Web 变体，确保日志语义清晰：

```rust
            Effect::StartChatStream { .. }
            | Effect::ReloadDiskConfig { .. }
            | Effect::CancelChatStream { .. }
            | Effect::AnswerAsk { .. }
            | Effect::AnswerApproval { .. } => {
                tracing::warn!("chat network effect reached persistence pump");
                false
            }
            // ...
            effect if effect.is_openclaw() => {
                tracing::warn!("openclaw effect reached persistence pump");
                false
            }
            effect if effect.is_ai_web(state) => {
                tracing::warn!("ai web effect reached persistence pump");
                false
            }
            // 聊天类效应已在入口由 `chat::handles` 分流到 `execute_chat_effect`。
            _ => {
                tracing::warn!("chat effect reached the non-chat persistence path");
                false
            }
```

---

### 4.4 模块三：Web `/report` 状态机边界加固

#### 4.4.1 `on_ai_web_session_bound` 同步迁移在途 `web_report.source_session_id`（`src/app/update/chat/web.rs:590-604`）

与同函数内已有的 `image_originals` 迁移保持完全一致：

```rust
    let mut changed = target.lx.chat.session_id.as_deref() != Some(session_id.as_str());
    target.lx.chat.session_id = Some(session_id.clone());
    if let Some(report) = target.lx.web_report.as_mut()
        && report.source_session_id.as_deref() == Some(from_session_id)
    {
        report.source_session_id = Some(session_id.clone());
    }
    for orig in target.lx.chat.image_originals.values_mut() {
        if orig.session_id == from_session_id {
            orig.session_id.clone_from(&session_id);
        }
    }
```

#### 4.4.2 `on_web_report_finished` 认领与上下文校验解耦（`src/app/update/chat/web_report.rs:168-194`）

关键原则：
- **非当前 `operation_id`**（`web_report` 为 `None` 或 `operation_id` 不同）：属于已被新操作替代或已清理的迟到回执，原样返回 `false`，绝不干扰新状态。
- **命中当前 `operation_id`**：说明后台一次性任务已终结，**必须先 `take()` 清掉 `target.lx.web_report`**；随后校验上下文是否仍指向发起时的同一 Web 会话且空闲：
  - 若上下文已漂移（如 `entry`/`site`/`session_id` 变化、`loading_session` 或 `request.is_busy()`）：不切入口、不填芯片、不新开 Tab、不弹误导 Toast，直接返回 `true` 通知界面重绘并撤掉 `Generating report...`。
  - 若上下文仍一致：进入原有 `match result` 分支完成传递或错误提示。

```rust
pub fn on_web_report_finished(
    state: &mut AppState,
    pane: PaneId,
    operation_id: &str,
    result: Result<String, String>,
) -> bool {
    let (pending, context_valid) = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let same_op = target
            .lx
            .web_report
            .as_ref()
            .is_some_and(|running| running.operation_id == operation_id);
        if !same_op {
            return false;
        }
        // 命中当前在途任务：后台协程已经结束且不会再次回投，无论上下文是否漂移都必须先解除 loading。
        let Some(pending) = target.lx.web_report.take() else {
            return false;
        };
        let context_valid = target.lx.entry == LxEntry::AiWeb
            && target.lx.ai_web_site == pending.site
            && target.lx.chat.session_id == pending.source_session_id
            && !target.lx.chat.loading_session
            && !target.lx.chat.request.is_busy();
        (pending, context_valid)
    };
    if !context_valid {
        return true;
    }

    match result {
        // ... 保留现有 Err / Ok 传递逻辑不变 ...
    }
}
```

---

### 4.5 模块四：端到端与顺序防回归测试设计

严格按规范"修复 bug 必须先补复现测试，再改代码"，分三层覆盖：

#### 4.5.1 持久化泵放行测试（新增 `src/db/service/effect_routing_tests.rs`，在 `src/db/service.rs` 声明 `#[cfg(test)] mod effect_routing_tests;`）

1. `persistence_pump_defers_web_report_effects_for_main_and_right_web_panes`：
   - 向 `state.effects` 同时压入 `Effect::GenerateWebReport`（分别针对主区 `lx` 窗格与 `state.right_web_id`）及 `Effect::LaunchWebReportTab`（`Native` 与 `Hybrid`）。
   - 执行 `service.pump(&mut state)`。
   - 断言这些效应**全部完整留在 `state.effects` 中**，未被持久化泵吞掉。
2. `persistence_pump_defers_external_agent_model_effects`：
   - 压入 `Effect::SetExternalAgentModel` 与 `Effect::SetExternalDefaultModel`。
   - 执行 `service.pump(&mut state)`，断言原样留在 `state.effects`。
3. `effect_is_ai_web_matches_web_module_predicate`：
   - 验证 `Effect::is_ai_web` 与 `event::chat::web::is_ai_web_effect` 在全部 AI Web 变体（含 `StartAiWebStream`、`GenerateWebReport`、`LaunchWebReportTab`、`ResetAiWebSession`、`DownloadAiWebOriginalImage`、主区/右侧 AI Web 窗格 `ListChatSessions`、AI Web `LoadChatSession` / `RenameChatSession` / `DeleteChatSession`）以及本地聊天/通用变体（含 `RevealInFileManager`）上与预期布尔值严格一致。

#### 4.5.2 事件循环真实顺序端到端回归测试（`src/event/chat/web/tests.rs`）

新增 `web_report_effects_survive_persistence_pump_and_reach_chat_stream_pump`：
- 复现真实事件循环（`src/event/mod.rs` / `src/event/standalone.rs`）先后顺序：
  1. 主区 `lx` Web 模式执行 `/report` -> 确认选 `Native` -> 入队 `Effect::GenerateWebReport`。
  2. 先执行 `persistence.pump(&mut state)`，再执行 `pump_chat_streams(&mut state, &mut streams, &tx, &persistence)`。
  3. 验证 `GenerateWebReport` 未被持久化泵吞掉，并成功触发 `report::start` 产出 `AppEvent::AiWeb(AiWebEvent::ReportFinished { .. })`（测试清空本地模型，验证无模型配置下立刻回投 `LX_CHAT_NO_MODEL`，并经 `handle_event` 清除 `web_report` loading 且弹出告警 Toast）。
  4. 右侧 `Web` 场景：经 `try_send` -> `Enter` 产出 `operation_id` 后通过 `on_web_report_finished(..., Ok(...))` 入队 `Effect::LaunchWebReportTab` -> 先执行 `persistence.pump(&mut state)`，再执行 `pump_chat_streams(...)` -> 断言成功创建目标 `Hybrid` 新终端标签页且 `pending_launch` 带 `--entry hybrid` 与 `--report-file`，`state.right_web.lx` 保持原入口/会话/消息/空草稿不变，并通过 RAII `Drop` guard 清理测试临时 handoff 文件。

#### 4.5.3 状态机边界加固单测（`src/app/update/chat/web_report/tests.rs`）

1. `web_report_migrates_source_session_id_on_late_session_bound`：
   - 临时会话 ID `ai-web-1-1` 下启动 `/report`（选 `Hybrid`）。
   - 在回投前触发 `on_ai_web_session_bound(..., "ai-web-1-1", "ai-web-ds-cloud-9", Some("News"))`。
   - 随后触发 `on_web_report_finished(..., Ok("body"))`。
   - 断言成功切换为 `LxEntry::Hybrid`、填入 `[Web Report]` 芯片，且芯片 `source` 为 `deepseek:ai-web-ds-cloud-9`、`web_report` 为 `None`。
2. `web_report_finished_clears_loading_when_same_op_context_drifted`：
   - 启动 `/report` 后（含 `LX_REPORT_GENERATING` Toast），模拟异常上下文漂移（如 `loading_session = true` 而 `web_report` 仍在位）。
   - 触发匹配同一 `operation_id` 的 `on_web_report_finished(..., Ok("late body"))`。
   - 断言返回 `true`、**`web_report` 被清为 `None`**（不死 loading）、残留的 `LX_REPORT_GENERATING` Toast 被清除，且未切换 `entry`、未写入芯片、未入队 `LaunchWebReportTab`。
3. Review P1–P3 新增回归用例：
   - `sending_message_while_web_report_running_is_blocked_and_preserves_report`
   - `right_web_report_targets_source_workspace_even_after_workspace_switch`
   - `main_web_report_skips_entry_switch_when_pane_is_plain`
   - `stale_operation_id_does_not_clear_active_web_report`
   - `drifted_error_clears_loading_without_error_toast`
   - `right_web_report_migrates_source_session_id_on_late_session_bound`

---

## 5. 完整数据流端到端核对

### 5.1 主区 / 独立 `lx` 页（`LxEntry::AiWeb` -> `Native` / `Hybrid`）

1. 用户在 AI Web 模式输入 `/report [note]` 并按 Enter -> 打开 `SlashPanel::WebReport`。
2. 选择 `Native Agent` 或 `Hybrid Agent` 并按 Enter -> `web_report::apply_enter` 设置 `target.lx.web_report = Some(...)`，入队 `Effect::GenerateWebReport`。
3. 事件循环先执行 `persistence.pump(state)` -> `is_network_effect` 经 `effect.is_ai_web(state)` 返回 `true` -> **放行留给事件层**。
4. `chat::pump_chat_streams` 经 `web::is_ai_web_effect` 取出效应 -> 调用 `event::chat::web::report::start` -> 解析本地可用 API 模型（`effective_selection` -> `default_selection`）-> `tokio::spawn` 调 `run_one_shot_text_stream` 生成总结并 `finalize_report_body`。
5. 后台任务发送 `AppEvent::AiWeb(AiWebEvent::ReportFinished { pane, operation_id, result })`。
6. 主循环 `dispatch` -> `chat::web::handle_event` -> `web_report::on_web_report_finished`：
   - `take()` 清除 `target.lx.web_report`（loading 结束）；
   - 成功时调用 `set_lx_entry(state, pane, pending.target_entry)` 切到 `Native`/`Hybrid`，调用 `exit_shell_mode()` + `insert_report_chip(FoldedKind::WebReport, &source, &body)` 填入 `[Web Report]` 芯片，弹出 `LX_REPORT_FILLED` Toast。

### 5.2 右侧面板 `Web` Tab（`state.right_web` -> 新开 `Native` / `Hybrid` 标签页）

1. 步骤 1~5 与 5.1 完全一致（`pane == state.right_web_id`）。
2. `on_web_report_finished` 识别 `state.is_right_web_pane(pane)` 为 `true`：
   - `take()` 清除 `state.right_web.lx.web_report`；
   - 原右侧 `Web` 对话与输入框原样保留；
   - 入队 `Effect::LaunchWebReportTab { pane, workspace: state.active_workspace, target_entry, source, body }`。
3. 下一轮事件循环先执行 `persistence.pump(state)` -> `effect.is_ai_web(state)` 返回 `true` -> **放行留给事件层**。
4. `chat::pump_chat_streams` 取出 `Effect::LaunchWebReportTab` -> 调用 `report::launch_report_tab`：
   - 原子写入 0600 权限一次性 handoff JSON 至 `<user_data_root>/tmp/web-report-*.json`；
   - 调用 `create_agent_tab_with_launch_command` 在当前工作区新建聚焦终端标签页，登记一次性启动命令 `{exe} chat --entry <native|hybrid> --report-file <path>` 与持久重拉命令 `{exe} chat`；
   - 在右侧 `Web` 窗格弹出 `LX_REPORT_OPENED_TAB` Toast。
5. 事件循环顶部 `reconcile_sessions_with_host` 启动新 Tab 的 PTY，`flush_pending_agent_launches` 在 150ms 后写入启动命令；新进程在 `src/main.rs::apply_standalone_chat_cli` 中消费并删除 `--report-file`，切换到目标入口并填入 `[Web Report]` 芯片。

---

## 6. 风险、未覆盖点与验证计划

### 6.1 潜在风险
- **无本地 API 模型配置场景**：Web 聊天本身不依赖本地 API Key，但 `/report` 总结依赖本地配置的 API 模型；当未配置任何本地模型时，现在不再永久 loading，而是立刻正常返回 `No model configured` 警告 Toast（属于预期行为）。
- **右侧 Web 新开 Tab 依赖 `current_exe()`**：开发态通过 `cargo run` 启动时 `current_exe()` 指向 `target/debug/lx-tui`，与 `lx` 共用 `src/main.rs`，均支持 `chat --entry ... --report-file ...`，已核对无歧义。

### 6.2 精确验证计划
1. 先行运行新增复现测试（确认修改前稳定复现失败）。
2. 完成实现后执行定向与相关测试套件：
   - `cargo test db::service::effect_routing_tests`
   - `cargo test event::chat::web::tests`
   - `cargo test app::update::chat::web_report::tests`
   - `cargo test db::service::sandbox_tests`
3. 代码质量与格式校验：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
4. 交互确认（由用户本机运行 `cargo run` 验证）：
   - 主区 / 独立 `lx` 页 AI Web 执行 `/report`，分别选 `Native` 与 `Hybrid`，确认正常退出 loading、切换入口并预填 `[Web Report]` 芯片。
   - 右侧 `Web` Tab 执行 `/report`，分别选 `Native` 与 `Hybrid`，确认保留原 Web 对话并在当前工作区新开对应入口标签页且预填 `[Web Report]` 芯片。
