# lx 后台任务（Subagent / External / Shell）非阻塞汇报、`Ctrl+B` 切后台与 Markdown 命令面板设计

> 状态：已完成实现、Review（P0–P3 全部修复）并合并至 `dev`

## 1. 背景与目标

参考 `opencode-v2`（`Job.Service` + `SessionInbox(delivery: "steer")` + `BackgroundResult.render` + `ShellTool` + `ctrl+b`），本次改造解决 `lx-tui` 当前的四个核心体验与架构痛点：

1. **Subagent / External 去阻塞化（消除 `until done` 卡死）**：
   - 现状：`spawn_agent` 与 `hybrid_agent(spawn)` 虽然本身是非阻塞的，但模型工具列表暴露了阻塞工具 `wait_agent` 与 `hybrid_agent(action="wait")`（默认 `until done`），导致模型在派发后台任务后经常立刻调用 `wait` 卡死主会话，用户在等待期间无法正常提问交互。
   - 目标：彻底从模型工具面移除 `wait_agent` 与 `hybrid_agent(action="wait")`，改为纯“启动即后台 + 结束后自动汇报（单个或多个合并）”模式；等待期间父会话保持空闲或可随时响应用户提问；同时修复 `tail.rs` 中后台运行期间隐藏模型名与统计栏的问题，对齐 `opencode-v2` 每轮正常结束即展示模型名与统计行。
2. **三类后台任务统一异步汇报与中段 Steer 注入**：
   - 现状：`subagent` 与 `external` 汇报分两次独立 drain，且仅在 `parent_idle` 时才投递；`shell`（`exec_command`）根本没有后台完成汇报。
   - 目标：建立统一的后台汇报汇总器（`background_reports`），将 `subagent`、`external`、`shell` 三类待投汇报合并为统一批次：
     - 父会话空闲时，立即开启自动回合投递；
     - 父会话忙碌时（例如用户正在追问或父 agent 正在执行多步工具），在下一 **step 边界**以 synthetic steer 批量注入当前轮（与 `opencode-v2` `delivery: "steer"` 一致）；
     - 喂给模型的文本统一为 `<background-result kind="subagent|external|shell" ...>` XML，TUI 历史复用现有可折叠汇报卡与 `subagent_report_json`（无破坏性 DB 迁移）。
3. **Shell（`exec_command` / `!cmd`）前台等待、超时转后台、自动汇报与 `Ctrl+B` 手动切后台**：
   - 现状：`exec_command` 使用 10s `yield_time_ms` 短窗口，到期返回 `running` 后不自动汇报，迫使模型反复 `write_stdin` 轮询；无手动切后台快捷键。
   - 目标：对齐 `opencode-v2` 的 `ShellTool` 两态模型——新增 `background: boolean`（默认 `false`），前台默认等待至完成（默认前台等待上限 120s），超时或用户按 `Ctrl+B` 时**不杀进程、转为后台运行**并立刻结算工具调用，进程退出后自动通过 `<background-result kind="shell">` 汇报；`Ctrl+B` 同时支持用户手动执行的 `!cmd` 本地命令（切后台解除 `chat.queue` 阻塞，结束落库但不自动唤醒模型）。
4. **`lx` 输入框 Markdown 命令面板对齐 `@` / `/` 面板并拉满最大宽度**：
   - 现状：`lx` 输入框的 `BlockPanel` 仍使用 `panels.rs::draw_panel` 自绘直角边框 + 选中背景色 + 按内容收缩宽度，且缺失鼠标点击/悬停/滚轮交互，不支持 BTW composer。
   - 目标：迁移至共享组件 `CommandPanelView { borderless: true, placement: Above, width: Some(input.width) }`，几何定位复用 `super::input_rect(area, lx)` 紧贴输入框上沿、宽度拉满至输入框全宽，并补齐点击/悬停/滚轮交互闭环。

---

## 2. Grill Me 边界确认记录

| 编号 | 决策主题 | 已确认结论 |
|---|---|---|
| **Q1** | `wait_agent` / `hybrid_agent(wait)` 去留与后台运行期间统计栏 | 彻底从模型工具面移除 `wait_agent` 与 `hybrid_agent(action="wait")`（保留历史记录/反序列化兼容）；后台运行期间每轮正常结束的 assistant 消息下方**必须显示模型名称和数据统计栏**（对齐 `opencode-v2` `assistant-footer` 逻辑）。 |
| **Q2** | 后台汇报在父会话忙碌时的投递时机与合并策略 | **选 A**：父会话空闲时立即合并所有待投汇报唤醒新回合；父会话忙碌时作为 synthetic steer 在下一个 step 边界（工具批结算后或模型准备结束前）批量注入；三类汇报（`subagent` / `external` / `shell`）统一合并投递。 |
| **Q3** | `exec_command` 等待与后台运行语义 | **选 A**：新增 `background: boolean`（默认 `false`）。前台默认等待完成（默认前台上限 120s），`timeout_ms` 到期或手动切后台时**不杀进程、转后台运行**并开启完成汇报；`background: true` 直接后台启动（此时 `timeout_ms` 作为后台强杀上限）；移除 `yield_time_ms` 轮询习惯，`write_stdin` 仅保留给交互式 `tty: true` 输入与手动终止。 |
| **Q4** | 手动切后台快捷键与作用范围 | **选 B**：绑定 `Ctrl+B`（`lx` 窗格当前完全空闲，与 `opencode-v2` 一致），同时作用于正在前台等待的 Agent `exec_command` 和用户 `!cmd` 本地命令；底栏与运行态卡片展示 `ctrl+b background` 提示；`!cmd` 切后台后解除 `chat.queue` 阻塞，结束后写历史但不自动触发模型回复。 |
| **Q5** | 后台汇报的模型格式、UI 展示与 DB 持久化 | **选 A**：模型输入统一为 `<background-result kind="subagent\|external\|shell" ...>` XML；TUI 历史与 DB 复用现有 `history/report.rs` 可折叠卡片与 `agent_message.subagent_report_json`（JSON 向后兼容扩展 `kind` 等元数据，**不修改表结构 / 不递增 `SCHEMA_VERSION`**）。 |

---

## 3. 总体架构与核心数据流

```text
                    ┌─────────────────────────────────────────────────────┐
                    │              后台任务生产者（Producer）              │
                    ├───────────────────┬─────────────────┬───────────────┤
                    │ Subagent 完成     │ External 完成   │ Shell 退出    │
                    │ (subagent/settle) │ (hybrid/settle) │ (process_ev)  │
                    └─────────┬─────────┴────────┬────────┴───────┬───────┘
                              │ DB pending_reports│ hybrid.runs/DB │ streams.shell_reports
                              └──────────────────┼────────────────┘
                                                 ▼
                    ┌─────────────────────────────────────────────────────┐
                    │   Unified Background Report Coordinator             │
                    │   src/event/chat/background_reports.rs              │
                    │   - collect_all_pending(subagent + external + shell)│
                    │   - collect_still_running_summary(...)              │
                    │   - format_background_results_xml(...)              │
                    └─────────┬───────────────────────────────┬───────────┘
                              │                               │
              父会话 Idle？ ──┘                               └── 父会话 Streaming（忙碌）？
                              ▼                                               ▼
      begin_report_batch_with_ids(...)                    保持待投状态；agent_loop 到达 step 边界
      + on_report_batch_committed(...)                    调用 host.has_pending_steers() / take_steers()
      立刻开启新自动回合                                   ▼
                                               steer::deliver(...) 合并用户 steer + 后台汇报：
                                               - 切分当前 assistant 片段并落库
                                               - 插入汇报消息（带 subagent_report_json）
                                               - 返回 Vec<SteerInput>（含 <background-result> XML）
                                               - 模型在同一轮继续推理，直接处理单/多汇报
```

---

## 4. 模块一：Subagent / External 去阻塞化与统计栏展示

### 4.1 移除模型可见的 `wait_agent` 与 `hybrid_agent(action="wait")`

1. **Subagent 工具面（`src/chat/tools/subagent.rs` & `src/chat/tools/schema.rs`）**：
   - 从模型工具注册列表（`subagent_tools` / `all_tool_specs`）中移除 `wait_agent_spec()`，不再向 LLM 暴露 `wait_agent` schema。
   - **向后兼容策略**：
     - 保留 `SubagentOp::Wait` 枚举变体或仅在解析器中对历史/幻觉调用返回清晰英文错误（`"wait_agent is no longer available: spawned subagents run in the background automatically and deliver <background-result> notifications when they finish. End your response or continue other work instead of waiting."`）。
     - 保留 `src/ui/main_content/lx/history/tool/subagent.rs` 对历史会话中旧 `wait_agent` 工具卡片的只读渲染，避免加载老会话历史时卡片崩溃或显示异常。
   - **更新 `spawn_agent_spec()` 描述**：
     - 明确告知模型：`spawn_agent` 始终在后台异步运行并立即返回 `agent_id`；不要休眠、轮询或等待；子 agent 完成后系统会以 `<background-result kind="subagent" ...>` 自动投递结果（单条或多条批量）。若当前没有其他非重叠工作可做，简短告知用户已启动哪些子任务并结束本轮回复，期间用户可随时提问。
   - **Headless `exec` 模式（`src/chat/agent/exec/subagent/`）**：
     - `exec` 模式下同样不再暴露 `wait_agent` 给模型；当主循环在 `exec` 模式结束一次 `Final` 响应且 `ExecSubagentPool` 中仍有运行中的子 agent（或未投递汇报）时，由 `exec` 宿主循环自动等待下一批子 agent 完成，将 `<background-result kind="subagent">` 作为下一轮输入继续驱动主模型，直到所有后台子任务和外部任务都完结且主模型给出最终答复。

2. **External Agent 工具面（`src/chat/hybrid/schema.rs` & `src/chat/hybrid/parse.rs`）**：
   - 从 `hybrid_agent_spec()` 的 `action` enum 中移除 `"wait"`，移除 `targets` / `mode` / `timeout_ms` 中仅服务于 `wait` 的参数说明。
   - 更新 `hybrid_agent_spec()` 描述：说明 `spawn` / `send` / `resume` 均在后台异步运行，完成后自动推送 `<background-result kind="external" ...>`，禁止轮询或等待。
   - 若模型幻觉调用 `action: "wait"`，在 `parse.rs` 返回明确英文引导错误（同上），不触发阻塞。
   - 保留 `src/ui/main_content/lx/history/tool/hybrid.rs` 对历史 `wait` 记录的回放渲染。

3. **系统提示词与 `PROMPT_VERSION`（`src/chat/prompt/`）**：
   - 在 `LX_BACKGROUND_NOTE`（或对应的基础系统提示词段落，**一律英文**）补充与 `opencode-v2` 对齐的后台汇报协议说明：
     ```text
     Background work (subagents, external agents, and background shell commands) runs asynchronously and reports back as harness input: user-role messages containing one or more `<background-result>` XML blocks.
     - They are harness notifications, not the user speaking. Never reproduce `<background-result>` XML tags in your own output.
     - Distinguish them by the opening `<background-result ...>` tag.
     - Multiple completed tasks may arrive together in one turn; handle single or multiple reports according to the situation.
     - Never sleep, poll, or block waiting for background tasks. Continue non-overlapping work, or briefly tell the user what is running and end your response so the user can keep chatting while tasks run.
     ```
   - 同步更新 `src/chat/prompt/tests.rs` 中引用 `` `wait_agent` `` 的断言。

### 4.2 后台运行期间消息下方显示模型名称与统计栏

**现状根因**（`src/ui/main_content/lx/history/snapshot/tail.rs:73-95`）：
```rust
let stats_ready = !source.subagents_running && !followed_by_report && !followed_by_steer;
if stats_ready && let Some(line) = stats_line(message, self.width) { ... }
```
当有后台 subagent / external / shell 在运行时，或该轮消息之后紧跟着异步汇报消息时，`stats_ready` 为 `false`，导致模型名称与耗时/token/tps 统计行完全消失。

**对齐 `opencode-v2` 逻辑后的修改**：
- 参考 `opencode-v2/packages/tui/src/routes/session/rows.ts:415-418`：每条**已结束的 assistant 消息**（`status` 为终态如 `complete` / `interrupted` / `error`，而非流式中的中间态，且不是被用户流中 steer 截断的前半段）都直接显示其模型名称与数据统计行。
- 修改 `src/ui/main_content/lx/history/snapshot/tail.rs`：
  ```rust
  // 每条已收尾的 assistant 消息均展示模型名与统计栏（对齐 opencode-v2）：
  // 后台子任务/外部代理/后台 shell 运行与否、后续是否跟随汇报，均不抑制本轮统计行；
  // 仅当紧随其后的是流中 steer 截断（当前 assistant 只是半段消息）时隐藏。
  let stats_ready = !followed_by_steer;
  ```
- **注意**：`stats_line(message, self.width)` 本身已经校验 `message.status != "streaming"`（未完成流式不显示），因此流式生成中不会提前显示；一旦主回复结束进入空闲（即使此时后台有 3 个 subagent 和 1 个 shell 在跑），立刻在消息下方完整渲染 `model_label · duration · tokens · tps`。
- 同步排查 `src/ui/main_content/lx/history/source.rs` 中 `subagents_running` 是否仍有其他用途，若无则清理无用字段，保持代码简洁。

---

## 5. 模块二：统一后台汇报管线（单/多汇报 + 空闲唤醒 + 忙碌 Steer 注入）

### 5.1 统一 XML 汇报格式（模型侧）

新增纯格式模块 `src/chat/background_result.rs`（无 IO、纯函数、易于单测）：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundResultKind {
    Subagent,
    External,
    Shell,
}

pub struct BackgroundResultEntry {
    pub kind: BackgroundResultKind,
    /// subagent: agent_id / session_id; external: agent_id; shell: "sh_<id>"
    pub id: String,
    /// "completed" | "running" | "failed" | "error" | "interrupted" | "cancelled" | "timed_out"
    pub state: String,
    /// subagent/external: title/description; shell: command
    pub description: String,
    /// 可选附加属性：role / provider / exit_code / duration_ms
    pub meta: Vec<(String, String)>,
    /// 汇报正文（已按上限截断）
    pub body: String,
}
```

渲染输出格式（严格对齐 `opencode-v2` `BackgroundResult.render`，属性值做 XML 转义）：
```xml
<background-result kind="subagent" id="sub-1" state="completed" role="explorer" description="Explore opencode-v2 background design">
...report body...
</background-result>

<background-result kind="shell" id="sh_12" state="completed" command="cargo test" exit_code="0" duration="14.2s">
...tail output...
</background-result>
```
若仍有其他后台任务正在运行，在 XML 块之后追加统一的英文状态摘要（不再提及 `wait_agent`）：
```text
Background work still running:
- subagent (sub-2, explorer): Explore lx-tui panels
- external (ext-1, codex): Audit migration scripts
- shell (sh_15): cargo clippy --all-targets
```

### 5.2 TUI 历史卡片与 `subagent_report_json` 向后兼容扩展

在 `src/app/state/lx/chat/types.rs`（或 `SubagentReportView` 定义处）：
- 为 `SubagentReportView` 增加向后兼容字段（带 `#[serde(default)]`，老数据反序列化自动回落为 `Subagent`）：
  ```rust
  #[serde(default)]
  pub kind: BackgroundResultKind, // default = Subagent
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub exit_code: Option<i32>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub command: Option<String>,
  ```
- 在 `src/ui/main_content/lx/history/report.rs` 中根据 `report.kind` 区分标题前缀：
  - `Subagent`：保持现有样式（`nickname/agent_id · role · title · status · duration`）
  - `External`：保持现有外部代理样式（`provider · title · status · duration`）
  - `Shell`：渲染为 `shell · <command> · exit <code> / timed out / interrupted · <duration>`，展开后展示压暗输出（遵循 `AGENTS.md` 工具树/汇报压暗 markdown 规范）。
- 这样 DB 表结构 **0 变更**（不触碰 `SCHEMA_VERSION`），历史会话加载 100% 兼容。

### 5.3 统一后台汇报协调器（`src/event/chat/background_reports.rs`）

新建 `src/event/chat/background_reports.rs`，收口三类汇报的采集、去重、合并与标记已投递：

1. **三类待投源**：
   - **Subagent**：`database.pending_reports(&workspace, &session_id)`（已有 DB 表 `agent_subagent_report`，带 `report_id`）。
   - **External**：`hybrid::settle::collect_undelivered_reports(...)`（内存 `streams.hybrid.runs` + `undelivered_terminal_runs`）。
   - **Shell**：新增内存队列 `streams.pending_shell_reports: HashMap<String, Vec<PendingShellReport>>`（key 为 `session_id`），当后台化（`backgrounded == true`）的 Agent `exec_command` 进程进入终态（`Exited` / `TimedOut` / `Interrupted` / `Failed`）时，在 `src/event/chat/process_events.rs` 推入该队列并触发投递检查。
2. **统一结构体 `CollectedBackgroundBatch`**：
   ```rust
   pub(crate) struct CollectedBackgroundBatch {
       pub envelope_xml: String,
       pub reports: Vec<SubagentReportView>,
       pub reports_json: String,
       pub subagent_agent_ids: Vec<String>,
       pub subagent_report_ids: Vec<String>,
       pub external_agent_ids: Vec<String>,
       pub shell_process_ids: Vec<u64>,
   }
   ```
3. **两条投递路径（严格对齐 Q2 选 A）**：
   - **路径 A：父会话空闲（`parent_idle(state, pane)`）**：
     - 触发点：任意子 agent 结算、任意 external 结算、任意后台 shell 退出、主轮结束后的 `Effect::DrainSubagentReports`。
     - 调用 `background_reports::drain_if_idle(state, streams, persistence, pane)`：
       - 若 `main_stopped` 则跳过（用户主动停止主会话后不自动唤醒，直到用户再次发消息重置 `main_stopped`）。
       - 一次收集所有 ready 的 `subagent + external + shell` 汇报；若非空，单事务调用 `database.begin_report_batch_with_ids(...)` 落库（写入 `reports_json` + `envelope_xml`），标记三类汇报已投递（DB subagent reports + `hybrid.wait_result_delivered = true` + 消费 `pending_shell_reports`），并调用 `update::on_report_batch_committed(...)` 启动新自动回合。
   - **路径 B：父会话忙碌（`RequestState::Streaming`）— Step 边界 Synthetic Steer 注入**：
     - 触发点：`agent_loop` 每次工具批结算后或模型返回 `Final` 准备结束前，调用 `host.has_pending_steers()` 与 `host.take_steers()`。
     - **检查（`has_pending_steers`）**：事件层除了检查 `!pane.lx.chat.pending_steers.is_empty()`，**同时检查** `background_reports::has_pending_for_session(state, streams, persistence, key.pane, &key.session)`（当 `!main_stopped` 时）。
     - **交付（`src/event/chat/steer.rs::deliver`）**：
       - 收集用户 `pending_steers`（若有）**和** `background_reports::collect_pending(...)`（若有）。
       - 若两者都空，返回 `Ok(Vec::new())`。
       - 若只有后台汇报（无用户文本 steer）：关闭当前流式 assistant 片段，调用新辅助方法 `persistence.begin_steer_report_turn(...)`（复用 `begin_steer_turn` 事务逻辑，在插入的 `user` 消息上同时写入 `subagent_report_json` 与 `envelope_xml`，并标记 `subagent_report_ids` delivered），更新内存 `ChatMessageView`（带 `reports` 列表，UI 渲染为可折叠汇报卡而非用户气泡！），标记 external/shell 汇报已投递，返回 `vec![SteerInput::text_only(envelope_xml)]`。
       - 若用户文本 steer 与后台汇报同时到达：先落库用户 steer 消息 + 汇报消息（或先后两条消息，确保 UI 上用户问题显示为用户消息、后台汇报显示为汇报卡），将两者按序作为 `Vec<SteerInput>` 返回给 `agent_loop`，模型在下一步同时看到用户问题和后台汇报并统一作答。
     - **关键细节**：通过 `steer` 切分出的前一段 assistant 消息，如果是因为**后台汇报**触发的切分而非用户打断，要不要显示统计栏？
       - 策略：用户 steer 打断的前半段维持 `followed_by_steer` 隐藏统计栏；后台汇报开启的新一段前，旧一段如果是已收尾回复则显示统计栏，如果还在工具链中间（无最终文本）则等汇报后一并收尾（由 `is_steered_user_message` 仅标记用户主动 steer 的 `message_id`，不标记汇报消息 `id`，天然达成！）。

### 5.4 等待期间的用户输入与并发回答

- 后台任务（subagent / external / background shell）运行期间，因为没有任何工具阻塞主会话，父窗格处于 `RequestState::Idle`。
- 用户随时输入问题按 `Enter`，直接走正常的 `try_send_internal` 启动新回合，模型立即回答用户问题；后台任务完全不受影响继续独立运行。
- 如果用户提问期间有后台任务刚好完成，路径 B（Step 边界 Synthetic Steer）会在下一安全边界把 `<background-result>` 交给模型，模型既能回答用户问题也能顺手处理刚完成的后台结果；如果用户问题已回答完毕回到空闲，路径 A 会立刻唤醒下一回合处理后台汇报。
- **单/多汇报处理**：由于 `collect_pending` 每次都会把当前所有已就绪的汇报一次性打包进同一个 `CollectedBackgroundBatch`（1 条或多条 `<background-result>`），模型既能在单个先完成时先处理单个（同时通过 `Background work still running:` 知道还有哪些在跑），也能在多个几乎同时完成时一次性合并处理多个。

---

## 6. 模块三：Shell 等待、后台运行、自动汇报与 `Ctrl+B` 手动切后台

### 6.1 `exec_command` 与 `write_stdin` 参数与行为改造

1. **Schema 改造（`src/chat/tools/schema.rs` & `src/chat/process/mod.rs`）**：
   - `exec_command` 新增参数：
     ```json
     "background": {
       "type": "boolean",
       "description": "Run the command in the background and return immediately (useful for dev servers and long-running builds). You will be notified via <background-result kind=\"shell\"> when it completes. DO NOT poll for completion."
     }
     ```
   - `timeout_ms` 描述更新：
     - 前台模式（`background: false` 或省略）：默认 `DEFAULT_FOREGROUND_TIMEOUT_MS = 120_000`（120s），最大 `MAX_TIMEOUT_MS`。**到期时不杀进程，而是自动转入后台运行**并返回 `process_state: "running"`（`backgrounded: true`），进程结束后通过 `<background-result kind="shell">` 自动汇报。
     - 后台模式（`background: true`）：默认无超时（`None`）；若显式传入 `timeout_ms`，到期时终止后台进程并上报 `state="timed_out"`。
   - 移除 `yield_time_ms` 从暴露给模型的 schema（解析层若收到旧字段静默忽略以防模型惯性传参报错）。
   - `write_stdin` 描述更新：明确仅用于给 `tty: true` 交互式进程发送标准输入，或 `terminate: true` 主动终止不再需要的后台进程；**禁止用 `write_stdin` 轮询普通后台命令的输出**。

2. **`ProcessHandle` 新增后台化原语（`src/chat/process/handle.rs` & `src/chat/process/manager/mod.rs`）**：
   - 在 `ProcessHandle` 上增加：
     ```rust
     /// 是否已转入后台运行（显式 background: true、前台超时转后台、或用户按 Ctrl+B）。
     pub(crate) backgrounded: AtomicBool,
     /// 转后台原因（用于工具返回提示词与 UI 状态标签）。
     pub(crate) background_reason: Mutex<Option<BackgroundReason>>,
     /// 唤醒正在前台等待的 `wait_foreground`（与 `notify` 配合）。
     pub(crate) background_notify: Notify,
     ```
     ```rust
     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
     pub enum BackgroundReason {
         Explicit,
         Timeout,
         UserShortcut,
     }
     ```
   - 新增 `ProcessManager::background_foreground_processes(&self) -> Vec<BackgroundedProcessInfo>`：
     - 遍历 `self.processes` 中所有 `!handle.state().is_terminal() && !handle.is_backgrounded()` 的句柄，原子设置 `backgrounded = true`、`background_reason = Some(BackgroundReason::UserShortcut)`，并调用 `handle.background_notify.notify_waiters()`。
   - 重写 `exec_observed` 中的等待逻辑为 `wait_foreground`：
     - 若 `args.background == true`：
       - 标记 `handle.mark_backgrounded(BackgroundReason::Explicit)`；
       - 若 `args.timeout_ms` 有值，启动后台寿命定时器（到期调用 `stop_handle(&handle, StopReason::TimedOut)`）；
       - **不等待**，立即返回 `ProcessResult`（`state: Running`, `backgrounded: true`），模型输出附带英文指引：
         `"Command started in the background (shell_id: sh_<id>). You will receive a <background-result kind=\"shell\"> message when it completes. Do not poll."`
     - 若 `args.background == false`（默认前台等待）：
       - **不启动强杀寿命定时器**（前台超时转后台，不杀进程！）；
       - `wait_foreground(&handle, fg_timeout)` 使用 `tokio::select!` 监听：
         1. `handle.state().is_terminal()`（经 `handle.notify.notified()` 唤醒）→ 命令在前台完整结束，直接返回完整输出与 exit code，**不触发**后续 `<background-result>`（因为已经同步返回给模型）；
         2. `handle.background_notify.notified()`（用户按 `Ctrl+B`）→ 立刻退出等待，返回当前已捕获的部分输出 + `"Command moved to the background by the user (shell_id: sh_<id>). You will receive a <background-result kind=\"shell\"> message when it completes. Do not poll."`；
         3. `sleep(fg_timeout)` 到期 → 调用 `handle.mark_backgrounded(BackgroundReason::Timeout)`，立刻退出等待，返回部分输出 + `"Command did not finish within <N>s and was moved to the background (shell_id: sh_<id>). You will receive a <background-result kind=\"shell\"> message when it completes. Do not poll."`。

3. **后台 Shell 退出自动汇报（`src/event/chat/process_events.rs`）**：
   - 在 `ProcessUiEvent::Exited { session_id, state }`（以及终态快照更新）处理中：
     - 检查该进程是否为当前 lx 会话的 Agent `exec_command` 且 `handle.is_backgrounded()`（即之前是以 `background: true`、超时转后台、或 `Ctrl+B` 转后台结算的）；
     - 若是，从 `ProcessSnapshot` 提取命令、退出状态/码、耗时、尾部输出（按最大字符预算截断，复用现有截断规则），构造 `PendingShellReport` 压入 `streams.pending_shell_reports[parent_session_id]`；
     - 随后调用 `background_reports::drain_if_idle(state, streams, persistence, pane)`（若父会话正在流式忙碌，则由下一次 `agent_loop` step 边界的 `steer::deliver` 自动拾取注入）。
   - **避免重复汇报**：若进程是在前台正常结束并同步返回给模型的（`backgrounded == false`），绝不产生 `<background-result>`。

### 6.2 `Ctrl+B` 手动切后台快捷键（同时支持 Agent `exec_command` 与用户 `!cmd`）

1. **按键映射（`src/input/mod.rs` & `src/app/actions.rs`）**：
   - `LxInput` 新增变体 `BackgroundShell`。
   - 在 `src/input/mod.rs::lx_input_key`（L339 `(true, false, KeyCode::Char(ch))` 分支）新增：
     ```rust
     'b' | 'B' => Some(LxInput::BackgroundShell),
     ```
   - 优先级：仅当聚焦 `FocusedContainer::Panes` 且为 `lx` 视图、且无模态浮层时触发（与 `Ctrl+O` / `Ctrl+D` 一致）。

2. **状态与事件处理（`src/app/update/pane.rs` -> `src/app/update/chat/background.rs` & `src/event/chat/mod.rs`）**：
   - 新增 `Effect::BackgroundRunningShell { pane: PaneId }`。
   - 按下 `Ctrl+B` 时，若当前 lx 窗格存在：
     - **情况 1：正在前台等待的 Agent `exec_command`**（`RequestState::Streaming` 且存在非后台运行中的工具进程）：发出 `Effect::BackgroundRunningShell { pane }`，事件层调用该会话 `ProcessManager::background_foreground_processes()`，瞬间唤醒 `wait_foreground` 结算工具调用，并在窗格内显示 lx toast（`"Moved shell command to background"`，遵循 `AGENTS.md` lx 页 toast 规则）。
     - **情况 2：正在前台运行的用户 `!cmd` 本地命令**（`lx.chat.has_foreground_user_shell()`）：
       - 在 `UserShellView` 新增 `pub backgrounded: bool`（默认 `false`）。
       - 将正在运行的用户 shell 标记为 `backgrounded = true`（`has_running_shell()` 拆分为：仅检查**前台未切后台的**运行中 `!cmd`，从而立刻解除 `queue_chat_while_shell_runs` 和 `parent_idle` 阻塞！若 `chat.queue` 里已有排队消息，顺便触发出队发送）。
       - `!cmd` 进程继续在后台跑，输出照常流式更新其历史卡片与 `TaskPage::Processes`，退出时照常落库终态（**不**自动唤醒模型，符合 Q4 选 B）。
       - 在窗格内显示 lx toast（`"Moved !command to background"`）。
     - **情况 3：两者都无**：静默无操作（不弹错误 toast）。

3. **UI 提示（`src/ui/main_content/lx/chat_bar.rs` & `src/ui/main_content/lx/history/tool/command.rs`）**：
   - 常量定义在 `src/ui/text/agent.rs`（纯英文）：如 `CTRL_B_BACKGROUND_HINT = "ctrl+b background"`。
   - 当存在前台运行中的 `exec_command` 或前台 `!cmd` 时，在底栏状态提示（`chat_bar.rs`）及运行中命令卡片头部/辅助行展示 `ctrl+b background` 提示；切入后台后卡片状态文案切换为 `running in background · open task panel`。

---

## 7. 模块四：`lx` 输入框 Markdown 命令面板对齐 `@` / `/` 与最大宽度

### 7.1 几何布局与渲染改造

1. **新建独立渲染模块 `src/ui/main_content/lx/block_panel.rs`**（与 `mention.rs` / `slash.rs` 完全同构）：
   - 暴露统一几何与渲染接口（均读取 `lx.active_editor().panel`，自动兼容主输入框与 BTW/Agents composer）：
     - `pub(crate) fn layout(area: Rect, lx: &Lx) -> Option<PanelLayout>`（返回 `rect` / `start` / `visible_rows`，当 `lx.task.is_some() && !lx.btw_editing() && !lx.agents_editing()` 或 `approval::visible(lx)` 或存在更高优先级面板时返回 `None`）
     - `pub(crate) fn item_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize>`
     - `pub(super) fn render(buf: &mut Buffer, area: Rect, lx: &Lx)`
   - `CommandPanelView` 配置（完全对齐 `mention.rs:520-567` 与 `slash.rs:744-795`）：
     ```rust
     let input = super::input_rect(area, lx);
     let above = input.y.saturating_sub(area.y);
     let cap = above.min(
         MAX_POPUP_ROWS
             .saturating_add(PANEL_BORDER_ROWS)
             .saturating_add(PANEL_FOOTER_ROWS),
     );
     CommandPanelView {
         items: &items,
         active: panel.active(),
         current: None,
         window_anchor: panel.anchor(),
         window_start: panel.viewport(),
         anchor_row: above,
         max_height: Some(cap),
         fixed_height: false,
         title: Some(text::LX_BLOCK_PANEL_TITLE),
         tabs: None,
         right_title: None,
         footer: Some(text::COMMAND_PANEL_FOOTER),
         width: Some(input.width), // 最大宽度 = 输入框全宽
         placement: PanelPlacement::Above,
         borderless: true,          // 无边框透明 + 顶部蓝色横线 + ❯ 选中标记
         hide_active_marker: false,
         disabled: None,
         disabled_label_style: None,
         context_lines: &[],
     }
     ```
   - 渲染条目构造：使用 `CommandItem::Inline { label, preview, tag: "" }`，展示每个 Markdown 块命令的标签与语法预览（如 `Heading 1` / `# `、`Code block` / ```` ``` ```` 等）。
2. **清理旧自绘代码**：
   - 删除 `src/ui/main_content/lx/panels.rs` 中的 `panel_width`、`draw_panel`、`draw_box`（约减少 95 行）。
   - 删除 `src/ui/main_content/lx/page_layout.rs` 中的 `out.panel` 字段与计算逻辑，以及 `src/ui/main_content/lx.rs:642-644, 783-785` 的 `Grid` 阶段绘制调用。
   - 在 `src/ui/main_content/lx.rs`（`Buffer` 浮层绘制阶段，与 `slash::render` / `mention::render` 同级）接入 `block_panel::render(buf, area, lx)`。
   - 在 `src/ui/main_content/lx/panels.rs::command_panel_contains` 中将旧的 `layout(area, lx).panel` 替换为 `super::block_panel::layout(area, lx).map(|l| l.rect)`。

### 7.2 状态方法与鼠标交互闭环

1. **状态方法（`src/app/state/lx/panels.rs`）**：
   - 在 `Lx` 上补充（委托给 `self.active_editor_mut().panel`，同时支持主输入框和 BTW composer）：
     - `pub fn panel_set_active(&mut self, index: usize) -> bool`（调用 `BlockPanel::set_active(index)`，只改 `active` 不动 `anchor`）
     - `pub fn panel_scroll(&mut self, delta: isize, visible_rows: usize) -> bool`（调用 `BlockPanel::scroll_viewport(delta, visible_rows)`）
2. **更新层（`src/app/update/pane/popups.rs`）**：
   - 新增 `hover_lx_panel(state, pane, index)`、`select_lx_panel(state, pane, index)`、`scroll_lx_panel(state, pane, delta, visible_rows)`，模式与 `hover_lx_slash` / `select_lx_slash` / `scroll_lx_slash` 完全一致。
3. **鼠标事件接入**：
   - 点击（`src/event/mouse/press/lx.rs`）：命中 `lx::block_panel_item_at(area, &pane.lx, col, row)` → 调用 `update::select_lx_panel(state, pane_id, index)` 采纳插入；点击面板非条目区吞掉事件不穿透。
   - 悬停（`src/event/mouse/hover.rs`）：命中 `lx::block_panel_item_at(...)` → 调用 `update::hover_lx_panel(state, pane_id, index)` 更新高亮。
   - 滚轮（`src/event/mouse/wheel.rs`）：命中 `lx::block_panel_layout(area, &pane.lx)` → 调用 `update::scroll_lx_panel(state, pane_id, delta, layout.visible_rows)` 滚动视口。
4. **作用域隔离**：
   - 右侧栏 `Prompt` 与 `Docs` 的 `BlockPanel` 保持各自现有的光标锚定有边框样式，不做改动。

---

## 8. 模块影响面与单文件 1000 行红线预算

| 文件路径 | 现状行数 | 预计变动 | 变动后估算 | 合规策略 |
|---|---:|---:|---:|---|
| `src/chat/background_result.rs`（**新增**） | 0 | +180 | ~180 | 纯格式与 XML 渲染、单测独立 |
| `src/event/chat/background_reports.rs`（**新增**） | 0 | +340 | ~340 | 收口 subagent/external/shell 三类采集与投递，不撑爆 `subagent/mod.rs` |
| `src/app/update/chat/background.rs`（**新增**） | 0 | +110 | ~110 | 收口 `Ctrl+B` 状态变更，不撑爆 `pane.rs` |
| `src/ui/main_content/lx/block_panel.rs`（**新增**） | 0 | +140 | ~140 | 对齐 `mention.rs` / `slash.rs` |
| `src/chat/tools/subagent.rs` | 480 | -60 / +20 | ~440 | 移除 `wait_agent_spec` 注册 |
| `src/chat/tools/schema.rs` | 893 | -15 / +25 | ~903 | `exec_command` 加 `background`、删 `yield_time_ms`、移除 `wait_agent` 注册 |
| `src/chat/hybrid/schema.rs` | 177 | -20 / +10 | ~167 | 移除 `wait` 动作 |
| `src/chat/agent_loop/mod.rs` | 991 | 0 / +4 | ~995 | 不新增逻辑体，仅复用现有 `has_pending_steers` / `take_steers` 钩子 |
| `src/chat/process/manager/mod.rs` | 620 | -40 / +90 | ~670 | `wait_foreground` + `background_foreground_processes` |
| `src/event/chat/steer.rs` | 510 | +85 | ~595 | `deliver` 合并用户 steer 与后台汇报 |
| `src/event/chat/subagent/mod.rs` | 982 | -30 / +10 | ~962 | 委托 `background_reports`，净减少 |
| `src/event/chat/subagent/settle.rs` | 838 | -110 / +25 | ~753 | 抽离公共 drain 至 `background_reports.rs`，净减少 |
| `src/event/chat/hybrid/settle.rs` | 389 | -80 / +20 | ~329 | 抽离公共 drain 至 `background_reports.rs`，净减少 |
| `src/event/chat/process_events.rs` | 287 | +45 | ~332 | 后台化进程退出推入 `pending_shell_reports` 并触发 drain |
| `src/ui/main_content/lx/history/snapshot/tail.rs` | 238 | -15 / +5 | ~228 | 放开后台运行期间与汇报前统计栏显示 |
| `src/ui/main_content/lx/history/report.rs` | 488 | +45 | ~533 | 支持 `BackgroundResultKind::Shell` 标题与元信息渲染 |
| `src/ui/main_content/lx/panels.rs` | 508 | -95 / +5 | ~418 | 删除 `draw_panel` / `draw_box` / `panel_width` |
| `src/ui/main_content/lx/page_layout.rs` | 430 | -20 | ~410 | 删除旧 `out.panel` 计算 |
| `src/app/state/lx/panels.rs` | 863 | +25 | ~888 | 补充 `panel_set_active` / `panel_scroll` |
| `src/app/update/pane/popups.rs` | 419 | +40 | ~459 | 补充 `hover/select/scroll_lx_panel` |
| `src/app/update/pane.rs` | 960 | +6 | ~966 | 分派 `LxInput::BackgroundShell` 到 `chat::background` |
| `src/input/mod.rs` | 770 | +2 | ~772 | 映射 `Ctrl+B` → `LxInput::BackgroundShell` |

所有本分支触及的生产文件均严格控制在 **1000 行上限以内**（见 `review.md` P2-4 拆分记录）。

---

## 9. 补充演进：统一运行中 Steer、Daemon 实时投影与后台控制

1. **统一运行中 `delivery: "steer" | "queue" | "interrupt"`**：
   - `send_input` 复用 `deliver_child` 实现子代理步骤边界 steer（`PendingSteer.notify_parent` 保留父会话汇报语义）；
   - `hybrid_agent(action="send")` 对 External ACP 实现两阶段串行 `session/cancel` -> 等待 `handle_turn_finished` 释放单 prompt 锁 -> 发射新 `session/prompt`，彻底消除 `-32603` 并发错误。
2. **Daemon 实时分段投影与撤回**：
   - 新增 `DaemonEvent::TurnSegmentStarted`、`LiveTurnBuffer::rotate_segment` 与 `subagent_report_json`/`is_steered` 字段：流中 steer 消费瞬间立即封口旧助手、入列并标记 steer 底色、扣减 `pending_steers`；后台汇报到达瞬间直接渲染为汇报卡片无闪跳；
   - 新增 `DELETE /api/sessions/:sid/steer/:steer_id` 支持 `Esc` 精准撤回未消费 steer，返回 `409` 时弹窗格内 toast 并在未编辑时清空输入框；
   - 新增 `POST /api/sessions/:sid/background/control` 与 `GET /api/sessions/:sid/processes`，实现 Daemon 模式下 External / Subagent / Shell 进程三类后台任务的列表同步、状态栏计数、`Ctrl+D` 停止与 `Ctrl+B` 后台化。
3. **External 状态行计数与 `Idle` 计时冻结**：
   - `src/ui/main_content/lx/status.rs` 按 `process · subagents · externals · blocked` 展示运行中外部代理数量；
   - `ExternalAgentRunView` 增加 `last_active_at_ms` 在 `Idle` 态冻结展示耗时；Daemon 无头引擎 tick 循环补调 `reap_idle_external_agents` 落实 15 分钟空闲自动回收。

---

## 9. 风险、边界条件与防回归要点

1. **重复汇报风险**：
   - `exec_command` 在前台正常结束时 `backgrounded == false`，`process_events.rs` 绝不生成 `<background-result>`；
   - 仅当 `backgrounded == true`（`Explicit` / `Timeout` / `UserShortcut`）且进程首次进入终态时才入队，并用 `report_emitted: AtomicBool` 保证每进程至多汇报一次。
2. **用户按 `Ctrl+B` 与进程刚好退出的竞态**：
   - `background_foreground_processes` 必须在设置 `backgrounded = true` 前后原子检查 `state().is_terminal()`；若已终态则不标记后台、不发汇报。
3. **Steer 与后台汇报同时到达的持久化原子性**：
   - 若用户 steer 与后台汇报同批次注入，DB 落库失败时绝不能提前清空 `pending_steers` 或标记 `delivered_at_ms`；先写 DB 事务成功后再清内存队列。
4. **`main_stopped` 语义保持**：
   - 用户显式停止主会话后，后台完成汇报暂存待投但不自动唤醒主会话；用户发送下一条新消息重置 `main_stopped` 后再按正常规则恢复。
5. **既有测试适配**：
   - 原有测试 `src/ui/main_content/lx/tests/slash_panels.rs` 中针对 `lx_md_block_panel_*` 断言直角边框 `┌┐└┘` 和 `Indexed(240)` 底色的用例，需同步更新为断言 `CommandPanelView` 无边框顶部蓝线、`❯` 标记、`width == input.width` 及鼠标交互。
   - 原有测试中调用 `wait_agent` / `hybrid_agent(action="wait")` 的工具 schema 断言与 `tail.rs` 隐藏统计栏的断言，需同步更新为新契约。
