# `ask` 去编号前缀 + 异步提问（`ask_async`）任务清单

> **状态**：已完成（含 Daemon / Compact / Rewind 增补及 P0–P3 Review 修复）
> **归属目录**：`docs/feature/lx-ask-async-and-unordered-items/`
> **关联文档**：`docs/feature/lx-ask-async-and-unordered-items/design.md`、`docs/feature/lx-ask-async-and-unordered-items/review.md`
> **项目规范**：遵守 `docs/standards/project-directory-structure.md`、`code-writing-standards.md`、`tui-design-requirements.md`；不设单文件行数上限，仅在职责清晰、利于维护时拆分模块。

---

## 任务一：移除 `ask` 面板 item 与顶部 tab 的显式编号前缀

- [x] **T1.1 常量与布局几何核对**
  - 核对 `src/tiling.rs` 的 `LX_ASK_EDITOR_INSET` 实际值；统一 `src/ui/main_content/lx/ask.rs` 的 `ROW_PREFIX_OPTION` 与 `ROW_PREFIX_OTHER`（目标均为游标 2 + 标记 3 + 空格 1 = 6 列），同步 `option_text_width` / `rows_model` / `other_text_width` / 命中矩形。
  - 校验 `AskLayout::compute`、`height`、`review_answer_lines` 与 `draw` 的缩进常量同源，不出现折行宽度与绘制错位。
- [x] **T1.2 顶部 tab 去编号**
  - `src/ui/main_content/lx/ask.rs:605-619` `tab_label` 由 `" {icon} {index + 1} {short} "` 改为 `" {icon} {short} "`；`Submit` 标签不变。
  - 确认 `place_tabs` 滑窗与 `draw_tabs` 按新宽度计算、点击命中不漂移。
- [x] **T1.3 选项行去编号**
  - `src/ui/main_content/lx/ask/render.rs:222-274` `draw_option_label` 删除 `"{n}. "` 绘制，标记直接位于游标后 2 列，正文 `body_x = rect.x + ROW_PREFIX_OPTION`。
  - 保留 `1..9` 数字快捷键与底栏 `1-N` 提示（仅视觉去编号，不改键位语义）。
  - 更新 `ask.rs` 模块头示意图与注释。
- [x] **T1.4 `Submit` 汇总页去编号**
  - `draw_review_header` 去掉 `format!(" {}. {}", index + 1, ...)` 数值前缀；`draw_review_question` / `draw_review_answer` / `review_answer_lines` 统一缩进常量（如 2 列），与 `rows_model` 折行同源。
- [x] **T1.5 更新受影响测试与文档**
  - `src/ui/main_content/lx/ask/tests.rs`：tab 期望字符串去编号；选项行首断言不再以 `1. ` 开头；`Submit` 汇总无编号与对齐断言；滑窗/命中/宽字符回归。
  - `docs/standards/tui-design-requirements.md` 如存在 ask 编号前缀描述则同步修正。

---

## 任务二：异步提问 `ask_async`（参考最新 Codex `request_user_input_async`）

### A. 工具契约与工具面

- [x] **T2.1 `ask` 工具模块新增异步契约**（`src/chat/tools/ask.rs`）
  - 新增 `ASK_ASYNC_TOOL = "ask_async"`。
  - 新增 `parse_async_arguments`（复用 `parse_arguments` 校验内核与 `MAX_ASK_*` 上限，含 `id` 自动补全、重复校验、控制字符/preview 限制）。
  - 新增 `async_accepted_result(&questions, &call_id)`：`format_for_model` 输出 `{"accepted":true}`；`to_result_json` 自包含待答题目与 `call_id`（不含 preview 或按设计）。
- [x] **T2.2 Schema 与输出**（`src/chat/tools/schema.rs`、`types.rs`、`output.rs`）
  - `TOOLS` 注册 `ask_async`；英文描述明确立即返回 `{"accepted":true}`、不阻塞、不轮询、不重复纯文本提问；与 `ask` 共用 questions schema builder。
  - `TOOL_NAMES` 加入 `ask_async`；`ToolExecutionResult::AskAsyncAccepted` 在 `format_for_model` / `to_result_json` / `to_summary` 三处补齐。
  - `src/chat/tools/mod.rs` 对 `ask_async` 返回须由 `agent_loop` 内联执行（与 `ask` 同路径，禁止通用执行器处理）。
- [x] **T2.3 仅主 agent 工具面**
  - `src/chat/agent/mod.rs` 工具面过滤：Main/ExecMain 可见，Explorer/Executor 子代理剔除；`agent_loop` 常规 Runner 保持。
  - 测试覆盖：Main 含 `ask_async`，Explorer/Executor 不含，同步 `ask` 工具面不变。
- [x] **T2.4 系统提示与版本**
  - `src/chat/prompt.rs`：工具清单加入 `ask_async`；新增英文规则（同步 `ask` 强决策 vs `ask_async` 异步不阻塞、继续独立工作、不轮询不重复）；递增 `PROMPT_VERSION`。
  - 跑提示预算测试（系统 ≤12 KiB、含快照 ≤16 KiB、单条 system ≤2000 UTF-16 单位）与 `PROMPT_VERSION` 锁定测试。

### B. 状态与并发（app 层，纯状态）

- [x] **T2.5 `PaneLx` 异步队列**（`src/app/state/lx.rs`、`src/app/state/lx/ask/queue.rs`）
  - 新增 `async_asks: VecDeque<AskState>`；上限 `MAX_PENDING_ASYNC_ASKS = 4`。
  - 新增 `push_async_ask`（超限返回 `TooMany`，不排队不丢旧题）、`pop_async_ask`、`promote_next_async_ask`；`clear_all_asks` 与窗格/会话销毁路径同步清空。
  - 与现有 `ask` / `ask_queue` 完全分离，异步题不占同步槽位。
- [x] **T2.6 `AskState` 异步标记**（`src/app/state/lx/ask.rs`）
  - 新增 `pub async_mode: bool`、`pub question_ref: Option<String>`；`AskState::new` 保持同步默认值；新增 `new_async` / `with_async`。
  - 价格/计时逻辑：`async_mode` 不调用 `compensate_turn_clock`（异步等待不计主轮耗时）。
  - 展开/收起：`ask` 槽位暂存待答异步题，收起放回队首；全程不触碰 `Lx.input` / `Lx.cursor`。
- [x] **T2.7 行为与 Effect**（`src/app/effects.rs`、`src/app/update/chat/ask.rs`）
  - 新增 `Effect::AnswerAsyncAsk { pane, key, call_id, answers }` / `Effect::DismissAsyncAsk { pane, call_id }`。
  - `submit_all` 按 `ask.async_mode` 分流：异步路径不唤醒同步 `ChatStreams.asks`、不补偿主轮计时、不触发双击 Esc 取消主轮。
  - 展开/收起/独立取消键位：通知条点击或空输入 Enter 展开；Esc 收起非编辑态面板回队列（编辑态仍退出编辑）；显式取消只移除该题并标记 dismissed，不打断主轮。
  - 异步题与同步题共存时同步面板优先显示，异步题排在 `async_asks`，不覆盖用户当前面板。

### C. 事件层登记、答案注入与消解

- [x] **T2.8 `agent_loop` 非阻塞分支**（`src/chat/agent_loop/mod.rs`、`src/event/chat/host.rs`）
  - `AgentHost` 新增 `ask_user_async`，`AgentHostRequest::AskUserAsync`，`AgentHostEvent::AskUserAsync`。
  - `run_agent_turn` 增加 `ASK_ASYNC_TOOL` 分支：解析 → `host.ask_user_async(...).await` 只等待登记结果 → `Ok` 立即 `finish_tool(Executed(AskAsyncAccepted))` 继续采样；`Failed` 作为工具级失败返回模型；`Cancelled` 走 interrupted。
- [x] **T2.9 事件层登记**（`src/event/chat/ask.rs` 或新 `ask_async.rs`）
  - `request_async`：校验归属与重复 `call_id`/上限，构造 `AskState::new_async` 并按当前输入宽度初始化编辑缓冲；成功 `push_async_ask` 后立即回 `Ok(())`；失败回 `Failed{"too many pending async asks"}` 等稳定码。
  - 不写入 `ChatStreams.asks`；主轮 `cancel`、`sweep_orphans` 不触碰 `async_asks`。
- [x] **T2.10 答案回投与投递后再消解**（`src/event/chat/mod.rs`、新 `pending_async_answers` 模块）
  - `Effect::AnswerAsyncAsk` 效应泵：组装 `answered_result` JSON，构造合成注入（结构化问答卡片文本，如 `<user_answer call_id="...">...</user_answer>`，不写入 `prompt_history`）。
  - 忙（主会话 RequestState 非 Idle / 工具循环中）/ 闲（Idle）两路径：
    - 忙：入 `pending_async_answers`，在下一 step 边界经 `has_pending_steers` / `RuntimeStateUpdates` 注入，与 `pending_steers` 顺序不冲突；
    - 闲：触发合成 turn 注入（复用 background_reports 空闲唤醒路径），不覆盖 `Lx.input` 草稿。
  - 投递成功后才移除 `async_asks` 中该题并标记 `answered_ids`；投递失败保留 pending 并 toast，不静默丢弃。
  - 步边界若仍有未答异步题，注入英文 `Pending async questions: N ...` 提醒（不阻塞、不重复堆叠）。
- [x] **T2.11 卡片与历史呈现**（`src/app/state/lx/chat/tool_view.rs`、`src/ui/main_content/lx/history/tool/ask.rs`）
  - `ToolDetailView` 支持 `ask_async` 的 pending（`■ Ask · pending` / `waiting for your answer`）与 answered（复用 `Qn/An` 节点）状态；`from_result_json` 能重载；不展示 preview。
  - 异步答案作为结构化卡片展示，不进入输入历史。

### D. TUI 通知条、展开与标签标记

- [x] **T2.12 文案与样式**（`src/ui/text/agent.rs`）
  - 新增全英文常量与 helper：`ASK_ASYNC_NOTICE` / `ask_async_notice(count, header)` 等（如 `● 1 pending question · Enter to answer`）；不硬编码字符串。
- [x] **T2.13 通知条与展开/收起**（`src/ui/main_content/lx.rs`、`input.rs`、`app/update/chat/ask.rs`）
  - `async_asks` 非空且未展开时在窗格内容区底部（不覆盖输入框）绘制常驻通知条，不抢焦点、不闪烁、不修改草稿。
  - 点击通知条或在 lx 窗格空输入按 `Enter` 展开 `async_asks` 队首面板；有草稿文本时 `Enter` 仍发送，不误触。
  - 展开后复用现有 `AskLayout` / `draw` / 键鼠路由；`Esc` 收起回队首；显式取消走 `Effect::DismissAsyncAsk`。
  - 标签页 `?` 标记：`has_pending_ask()` 纳入 `async_asks` 非空（`src/ui/tab_bar.rs:32-40, 210-224`），宽度与命中不漂移。
- [x] **T2.14 异步面板指针/滚轮/尺寸同步**
  - `resize_panes` 对 `async_asks` 中题目同步 `resize_editor`（与现有 ask 同源宽度）；展开后继续由事件循环按帧同步 `list_window` / `preview_window`。
  - 鼠标点击通知条命中矩形与绘制同源，放在 `ui/main_content/lx` 导出几何，禁止事件层重算。

### E. 测试与验收

- [x] **T2.15 工具与提示词测试**（外部测试文件）
  - `src/chat/tools/ask/tests.rs`：`parse_async_arguments` 全拒绝规则、`async_accepted_result` 输出形状、`TOOL_NAMES` 包含新工具。
  - `src/chat/tools/schema` / `prompt` 测试：schema 字段严格、英文描述、提示预算、`PROMPT_VERSION`、工具面过滤（Explorer/Executor 无 `ask_async`）。
- [x] **T2.16 状态机与事件测试**（外部测试文件）
  - `src/app/state/lx/ask/tests.rs`：上限 4、队列 FIFO、清空、同步/异步隔离、`new_async` 标记、去编号后几何常量回归。
  - `src/app/update/chat/tests/ask.rs`：异步提交分流（不补偿时钟、不取消主轮、推 `Effect::AnswerAsyncAsk`）、展开/收起草稿不变量、独立取消。
  - `src/event/chat/tests/ask.rs`：`RecordingHost` / fake host 断言 `AskUserAsync` 立即返回、loop 不等待且继续下一 step；忙/闲注入路径；投递成功才移除、失败保留；主轮取消不清异步题；第 5 道拒绝；`Esc` 收起回队列。
- [x] **T2.17 渲染与几何测试**
  - `src/ui/main_content/lx/ask/tests.rs`：去编号后的 `tab_label` / 选项首行 / `Submit` 汇总对齐 / 滑窗命中。
  - `src/ui/main_content/lx/tests/`：通知条显隐与文案、点击/Enter 展开、标签页 `?` 覆盖异步题、草稿不变量。
- [x] **T2.18 文档与规范同步**
  - `docs/standards/tui-design-requirements.md`：更新 ask 面板无编号前缀与 `ask_async` 通知/展开/标签 `?` 语义（如现有章节涉及时）。
  - 若有 `review.md` 模板需求，可在实施后按项目既有 feature 习惯补充（当前任务先交付 design/task）。
- [x] **T2.19 验收命令**
  ```bash
  cargo fmt
  cargo clippy --all-targets -- -D warnings
  cargo test
  ```
  至少覆盖：`cargo test ask`、`cargo test tools`、`cargo test event::chat`、`cargo test ui::main_content::lx`、`cargo test prompt`。TUI 交互由用户 `cargo run` 实机确认。

---

## 依赖关系与实施顺序

1. T1.1 → T1.2 / T1.3 / T1.4 → T1.5（任务一可独立先合入验证）。
2. T2.1 → T2.2 → T2.3 / T2.4（工具契约与提示词）。
3. T2.5 / T2.6 → T2.7（状态与 Effect）。
4. T2.8 → T2.9 → T2.10（loop 非阻塞 → 事件登记 → 答案注入消解）。
5. T2.11 / T2.12 / T2.13 / T2.14（卡片与 TUI 通知展开）。
6. T2.15 → T2.16 → T2.17 → T2.18 → T2.19（测试、文档、验收）。

## 明确不做（与 design §7.1 同步）

- 不引入排序库 / `indexmap` / `serde_json preserve_order`，不改外部 MCP elicitation 顺序；
- 不改变同步 `ask` 的阻塞语义与 `ChatStreams.asks` 单挂起契约；
- 不新增数据库表/列或迁移；
- 不做异步题自动倒计时 / 自动默认答案；
- 不把异步答案写入 `prompt_history` 输入历史。

---

## 任务三：实施期增补与 Review 修复（已完成）

- [x] **T3.1 Daemon 同步与虚拟窗格保活**：补齐 `answer`/`dismiss`/`requeue` REST 路由、SSE 广播、`/snapshot` 全量对账、虚拟窗格保活与惰性重载、幂等去重与 `work_mode` 镜像同步。
- [x] **T3.2 `◆ Async answer` 系统注入卡片与忙期独立段落库**：`<user_answer ...>` 渲染为 `◆ Async answer` 系统事件卡并纳入 `/rewind` 选中高亮；忙期连答经 `deliver_async_answer_steer` 落库并切段。
- [x] **T3.3 UI 交互打磨**：`pending` 替换为 `async`；单行通知条 `? n question(s) · shift + →`；多异步题顶栏可点击 `‹ cur/total ›` 与 `Shift+←/→` 双向切换；同步提问优先防饥饿；`tool_signature` 纳入 `view.pending`。
- [x] **T3.4 `/compact` 与 `/rewind` 协同**：压缩启动即清空并暂存（失败/空增量/撤销压缩自动恢复）；`auto_compact` 落库成功后清空；`/rewind` 支持撤销异步回答注入（重建原题、不污染草稿、专属面板与 `◆ Rewind` 描述）与撤销异步等待（删对话/删空会话清队列、`RevertOnly` 保留）。
- [x] **T3.5 代码审查与 P0–P3 修复**：完成 3 路 `explore` 审查并沉淀 `review.md`，修复全部 P1（9 项）、P2（9 项）及 P3（6 项）问题并补齐回归测试。
