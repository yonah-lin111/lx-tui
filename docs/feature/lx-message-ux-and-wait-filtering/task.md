# 任务执行清单：`lx` 消息列表流图悬挂缩进、回到底部窄宽保底、`wait` 过滤与卡片精简

> 状态：**Phase 1–9（含代码评审 P1–P3 修复）已全部完成（待用户验收并确认是否合并至 `dev`）**
> 关联设计文档：[design.md](design.md) · 评审报告：[review.md](review.md) · 验证报告：[verification.md](verification.md)
> 纪律：生产单文件严格 ≤ 1000 行；生产代码禁止 `unwrap()` / `expect()`；TUI 用户可见文案保持全英文；不改动数据库 `SCHEMA_VERSION`；**本次不修改 `src/ui/right_panel/todo/`**。

---

## Phase 1：需求一 —— 消息列表箭头与树形边框符号悬挂缩进

### 1.1 新增行首树形/箭头悬挂前缀解析模块
- [x] 新建 `src/ui/markdown_render/hang_prefix.rs`（并在 `src/ui/markdown_render.rs` 声明 `mod hang_prefix;`）：
  - 定义 `TreeHangPrefix<'a> { raw_prefix, body, cont_prefix, hang_width }`；
  - 实现 `pub(super) fn parse_tree_hang_prefix(line: &str) -> Option<TreeHangPrefix<'_>>`：
    - 消费前导空格与任意层 `"│ "` / `"│  "` 竖干；
    - 识别核心前缀：`├─` / `└─`（含多 `─` 及可选 `>`，后跟 ≥ 1 空格）或 `"->"` / `"→"`（后跟 ≥ 1 空格）；
    - 校验剩余正文非空，且排除横向多列并行分支（正文含 `'├'`/`'└'`/`'┌'`/`'┐'`/`'┘'`）；
    - 生成续行等宽前缀：`├` 与外层 `│` 保留为 `'│'`，`└`/`─`/`>`/`->`/`→` 转为空格；仅在包含 `'│'` 时返回 `Some(cont)`，纯空白返回 `None`；
  - 实现 `pub(super) fn starts_with_tree_or_arrow(line: &str) -> bool` 供列表内流图续行缩进识别复用。

### 1.2 扩展 `MdLine` 与软折行引擎 `wrap.rs`
- [x] 修改 `src/ui/markdown_render.rs`：
  - `MdLine` 增加 `pub cont_prefix: Option<(String, Style)>`，所有现有构造函数默认初始化为 `None`；新增 `MdLine::hanging_with_prefix(...)`；
  - 在 `render_blocks_stateful`（普通段落与列表内续行，约第 588-624 行）：
    - 列表内除 `diagram::is_diagram_line(trimmed)` 外，同样识别 `hang_prefix::starts_with_tree_or_arrow(trimmed)` 并保留相对 `extra` 缩进；
    - 跳过闭合框图（`is_box_frame_line`）与图片行后，对正文尝试 `hang_prefix::parse_tree_hang_prefix(body)`；命中时经 `marker_spans_and_links` 渲染正文（保持行内高亮与超链接列坐标精确），并写入 `hang` 与 `cont_prefix`（`style::text()`）。
- [x] 修改 `src/ui/markdown_render/diagram/mod.rs`（严控总行数 ≤ 1000）：
  - `render_unwrapped_diagram` 非框图普通行接入 `hang_prefix::parse_tree_hang_prefix(clean)`，命中时输出带 `hang` 与 `cont_prefix` 的纯文本 `MdLine`（不做 Markdown 行内折叠）。
- [x] 修改 `src/ui/markdown_render/wrap.rs`：
  - 引入 `MIN_HANG_BODY_WIDTH = 4` 窄宽保护：当 `first_indent + hang + MIN_HANG_BODY_WIDTH > width` 且非短标记时退避额外悬挂缩进与 `cont_prefix`，防止 1 列竖排；
  - 在 `!first` 续行渲染中，当 `effective_hang > 0` 且 `line.cont_prefix` 为 `Some((prefix, style))` 时：
    - 续行 `indent = first_indent`；
    - 续行 `spans` 前置 `(prefix.clone(), *style)`；
    - 续行 `links` 全部列区间加上 `effective_hang` 偏移；
    - 续行可用宽度保持 `width.saturating_sub(first_indent + effective_hang).max(1)`。

### 1.3 Phase 1 单元测试
- [x] 新建/补充单元测试（`src/ui/markdown_render/hang_prefix/tests.rs` 或 `src/ui/markdown_render/tests/`）：
  - 覆盖 `├─>` / `└─>` / `├─` / `└─` / `├──>` / `-> ` / `→ ` 与嵌套 `│  ├─>` 在普通正文、列表内、拆壳流图中的折行对齐与 `│` 续干；
  - 覆盖行内 `A -> B`、闭合框图 `┌...┐` / `│...│`、围栏代码块不被误触发；
  - 覆盖行内代码/超链接折行后的 `MdLinkSpan` 列区间；
  - 覆盖极窄宽度下的最小正文宽度退避。

---

## Phase 2：需求二 —— lx 回到底部按钮在小宽度下永不隐藏

### 2.1 统一聊天栏布局求解与绘制/命中同源
- [x] 修改 `src/ui/main_content/lx/chat_bar.rs`（严控总行数 ≤ 1000）：
  - 新增 `BarLayout { loading_budget: u16, jump_rect: Option<Rect>, jump_show_hint: bool }`；
  - 实现纯函数 `resolve_bar_layout(bar: Rect, lx: &Lx) -> BarLayout`：
    - `!jump_visible(lx)`：维持现有 `loading_max_width(bar.width)`，不改动纯 loading 行为；
    - `jump_visible(lx)` 且无 loading：宽够显示完整 `↓ jump to bottom`，否则降级紧凑 `↓`（`bar.width >= 2` 留右 1 格，`bar.width == 1` 贴 `bar.x` 保底）；
    - `jump_visible(lx)` 且有 loading：评估实际 loading 所需宽度与完整按钮无冲突预算；若能共存则完整按钮 + 正常 loading，否则按钮降级紧凑 `↓` 并反向收紧 `loading_budget`（至少留 1 列间隔，绝不隐藏 `↓`）；
  - `draw_loading` / `draw_task_loading` 接收 `max_width: u16` 替代内部 `loading_max_width(bar.width)`；
  - `draw` 与 `jump_bottom_rect` 全部经 `resolve_bar_layout` 驱动，移除旧的 `loading_end < button.x` 事后隐藏分支。

### 2.2 Phase 2 单元测试
- [x] 更新并补充 `src/ui/main_content/lx/chat_bar/tests/`：
  - 覆盖空闲与 loading 状态下 `width = 80 / 48 / 30 / 17 / 16 / 8 / 2 / 1` 的渲染内容、`jump_bottom_rect` 坐标与点击命中一致性；
  - 更新 `wide_reconnecting_label_does_not_leave_jump_bottom_residue` 断言：长 loading 下无半截残余且右侧紧凑 `↓` 依然完整可见可点击。

---

## Phase 3：需求三（A）—— 内置 Subagent `wait_agent` 过滤已完成旧 agent

### 3.1 工具结算层过滤（TUI + Headless）
- [x] 修改 `src/event/chat/subagent/wait.rs`：
  - 在 `wait(...)` 的 `all && requested.is_empty()` 分支中，结合 `streams.subagents`、`streams.user_stopped`、`tree_queue_states` 与 `database.pending_reports(workspace, &key.session)`（仅限 `record.parent_session_id == key.session`），仅纳入满足 `is_running || has_queued || has_pending_report` 的严格后代；
  - 补充仅在内存运行尚未落库的严格后代；
  - 确认过滤后 `unique.is_empty()` 时在 `WaitMode::All` / `WaitMode::Any` 下均立即返回 `agents: vec![]`；
  - 显式传 `targets` 分支保持原样（支持点名已完成 agent）。
- [x] 修改 `src/chat/agent/exec/subagent/settle.rs`：
  - 在 headless `wait(...)` 的 `if all` 分支复用一致的活跃 / 排队 / 未投递报告过滤逻辑。

### 3.2 运行期 UI 卡片回填同步过滤
- [x] 检查 `src/app/state/lx/agent.rs` 与 `src/event/chat/subagent/mod.rs`（事件投影处）：
  - 若 `SubagentRunView` 尚无“是否存在未交付报告”的布尔投影字段，补充轻量内存字段（如 `has_undelivered_report: bool`，在报告落库时置 `true`，`mark_reports_delivered_in_batch` 后置 `false`，加载历史时依据 `pending_reports` 填充）；
- [x] 修改 `src/app/update/chat/subagent_cards.rs`：
  - `refresh_messages_with_runs` 的 `wait_agent` 全量分支中：
    - 已在 `view.agents` 中的目标继续原地刷新（保证本次等待期间刚结束的目标留在卡片上变绿）；
    - 新增补入 `view.agents` 时，仅纳入 `run.is_running() || run.queued_count > 0 || run.has_undelivered_report` 的严格后代，杜绝已完成且已交付的旧 run 闪现进新 `wait_agent` 卡片。

### 3.3 Phase 3 单元测试
- [x] 在 `src/event/chat/subagent/`、`src/chat/agent/exec/subagent/` 与 `src/app/update/chat/subagent_cards.rs` 补充测试：
  - 已完成且已交付的旧 agent 不再出现在空 `targets` `wait_agent` 的结果与运行期卡片中；
  - 仅 `resume_agent`（idle、无新输入）不被纳入；
  - `resume_agent` + `send_input`（running / queued / 新未交付报告）立即重新纳入并显示；
  - 显式 `targets` 仍可查询已完成 agent；
  - 祖辈全量等待不误将孙 agent 未被父级领取的报告当成自身待交付项。

---

## Phase 4：需求三（B）—— External ACP Agent `hybrid_agent(action="wait")` 同步过滤

### 4.1 交付状态追踪与 `wait` 过滤
- [x] 修改 `src/event/chat/hybrid/mod.rs`（严控总行数 ≤ 1000）：
  - `ExternalRunHandle` 增加 `pub(crate) wait_result_delivered: bool`；
  - `HybridRuntimeStore` 增加 `pub(crate) undelivered_terminal_runs: HashSet<String>`；
  - `ExternalRunHandle::to_run_view` 同步投影 `wait_pending_delivery: self.status == ExternalAgentStatus::Running || !self.wait_result_delivered`。
- [x] 修改 `src/event/chat/hybrid/spawn_resume.rs`（严控总行数 ≤ 1000）：
  - `spawn` 创建句柄置 `wait_result_delivered: false`；
  - `resume` 创建/刷新 `Idle` 句柄置 `wait_result_delivered: true` 并从 `undelivered_terminal_runs` 移除。
- [x] 修改 `src/event/chat/hybrid/lifecycle.rs`：
  - `send` 置 `handle.wait_result_delivered = false` 并从 `undelivered_terminal_runs` 移除；
  - `interrupt` 保留 `wait_result_delivered = false`；
  - `close` 从 `undelivered_terminal_runs` 移除。
- [x] 修改 `src/event/chat/hybrid/stream.rs`：
  - `TurnFinished(Ok)` 保持 `wait_result_delivered = false`；
  - `finalize_removed_handle` 对非 `Cancelled`（`Failed` / `Interrupted` / 未交付即被空闲回收的 `Completed`）写入 `undelivered_terminal_runs`；
  - `handle_load_external_agents` 构建 DB 回退视图时填充 `wait_pending_delivery = streams.hybrid.undelivered_terminal_runs.contains(&record.agent_id)`。
- [x] 修改 `src/event/chat/hybrid/wait.rs`：
  - 重写 `collect_all_session_targets`：只收集 `Running`（含 `pending_spawns`）、`!wait_result_delivered` 的内存句柄，以及 `undelivered_terminal_runs` 中归属本会话的非 `Cancelled` 记录；不再捞取已交付的 `Idle` 或历史 DB 全量记录；
  - 新增 `mark_wait_delivered(state, streams, pane, parent_session, targets)`，在 `wait` 立即结算与 `handle_wait_ready` 异步结算时对非 `Running` 的返回目标标记已交付并同步刷新视图；
  - 确认显式 `targets` 仍可正常解析与返回历史记录。

### 4.2 External 运行期卡片回填更新
- [x] 修改 `src/app/state/lx/hybrid.rs`（`ExternalAgentRunView` 所在文件）：为 `ExternalAgentRunView` 增加 `pub wait_pending_delivery: bool`（默认 `false`）。
- [x] 修改 `src/app/update/chat/hybrid.rs`：
  - `refresh_external_cards` 的 `view.action == "wait"` 空 `targets` 初始化过滤由 `run.is_active()` 改为 `run.status == ExternalAgentStatus::Running || run.wait_pending_delivery`。

### 4.3 Phase 4 单元测试
- [x] 在 `src/event/chat/hybrid/tests/` 与 `src/app/update/chat/hybrid.rs` 补充测试：
  - `spawn` 运行中与首轮刚完成（未交付）纳入空 `targets` `wait`；
  - 交付一次后再次空 `targets` `wait` 返回空 `agents: []`；
  - 仅 `resume` 到 `Idle` 不纳入，随后 `send` 立刻纳入；
  - `Failed` / `Interrupted` 终态首次 `wait` 纳入、交付后二次 `wait` 过滤；
  - 显式 `targets` 仍返回历史记录；
  - 运行期卡片不把已交付的 `Idle` 外部实例填进新 `wait` 卡片。

---

## Phase 5：需求四 & 需求五 —— Plan 卡片精简与连续切换卡片收敛为 `a -> b`

### 5.1 Plan 卡片移除底部 `explanation`
- [x] 修改 `src/ui/main_content/lx/history/tool/plan.rs`：
  - 移除 `nodes` 尾部追加 `explanation_of(view)` 与私有函数 `explanation_of`；
  - 更新 `plan.rs` 单元测试与 `src/ui/main_content/lx/history/tool/tests/command_cards.rs` 断言（验证不再展示 `explanation` 行且点击行对齐正确）。

### 5.2 连续切换卡片收敛为单跳 `a -> b` 并去掉标题 `xN`
- [x] 修改 `src/ui/main_content/lx/history/model_switch.rs`：
  - `transition_line` 仅输出 `switched <首条 from> -> <末条 to>`（回环保留 `switched a -> a`）；
  - `title` 统一返回 `"Model switched"`（去掉 `xN`）。
- [x] 修改 `src/ui/main_content/lx/history/permission_switch.rs`：
  - `transition_line` 仅输出 `switched <首条 from> -> <末条 to>`；
  - `title` 统一返回 `"Permission switched"`（去掉 `xN`）。
- [x] 修改 `src/ui/main_content/lx/history/cwd_switch.rs`：
  - `transition_line` 仅输出 `switched <首条 from> -> <末条 to>`；
  - `title` 统一返回 `"Working directory"`（去掉 `xN`）。
- [x] 修改 `src/ui/text.rs` & `src/ui/text/sandbox.rs`：
  - `model_switch_notice_title`、`permission_switch_notice_title`、`cwd_switch_notice_title` 统一返回基础标题常量，不再拼接 `x{count}`。
- [x] 更新三类切换卡与 `ui::text` 的单元测试断言（覆盖多条合并只显示 `a -> b`、回环 `a -> a`、无 `xN`、折叠正文保留末条 `injected_prompt`）。

---

## Phase 6：全量验证与收尾
- [x] 检查全部修改生产文件的行数（`wc -l` 确认每文件 ≤ 1000 行）与零 `unwrap()` / `expect()`；
- [x] 执行 `cargo fmt`；
- [x] 执行 `cargo clippy --all-targets -- -D warnings`；
- [x] 执行 `cargo test`（本任务关联全部 944 个单元测试 100% 通过；基线已有无关 `db::*` 迁移与 `flow` 失败项在汇总中如实说明）；
- [x] 同步更新本任务 `docs/feature/lx-message-ux-and-wait-filtering/design.md` 与 `task.md` 状态为已完成并汇总变更报告。

---

## Phase 7：需求六（增补，历史迭代 —— 已由 Phase 8 统一队列架构取代）

> 注：Phase 7 的独立 `LxModelSwitch.pending`、流中权限即时生效与 `Esc` 不撤规则已在 Phase 8 中统一升级为 `Lx.pending_actions: Vec<PendingTurnAction>`（四类动作延迟生效 + `Esc` LIFO 撤销）。以下保留历史完成记录。

### 7.1 待生效模型切换状态与延迟提交
- [x] 修改 `src/app/state/lx/model_switch.rs`：
  - 新增 `PendingModelSwitch { from_selection, from_label, to_selection, to_label }`；
  - `LxModelSwitch` 新增 `pub pending: Option<PendingModelSwitch>`，`EMPTY` 初始化为 `None`，`reset()` 清空 `pending`。
- [x] 修改 `src/ui/text/chat.rs`（并在 `src/ui/text.rs` re-export，严控 `text.rs` ≤ 1000 行）：
  - 新增全英文常量 `LX_PENDING_MODEL_LABEL`（`"Model"`）、`LX_PENDING_PERMISSION_LABEL`（`"Permission"`）与待生效/回退 Toast 格式化函数。
- [x] 修改 `src/app/update/chat/slash_model.rs`、`thinking.rs`、`slash.rs`：
  - `finish_model_selection` 在主会话 `request.is_busy_for_session(session_id.as_deref())` 且已有消息时：
    - 不修改 `chat.selection`、不推 `ModelSwitchNoticeView`、不发 `Effect::SetChatSessionModel`；
    - 若目标 == 当前冻结模型，清空 `pending` 并弹窗格内 Toast；否则更新 `pending`（连续切换保留初始 `from`、覆盖 `to`）并弹轻量窗格内 Toast；
    - 仍正常持久化 `default_model` 与工作区记忆；
  - `thinking::cycle_thinking_variant` 与 `slash::open_model_picker` 读取当前模型基准时优先读 `pending.to_selection`；
  - 新增 `flush_pending_model_switch(state, pane)`：轮次结束时一次性将 `pending` 提交至 `chat.selection`、`model_switch.switches` 与 `Effect::SetChatSessionModel` 并刷新状态行。
- [x] 修改 `src/app/update/chat/steer.rs` 与 `src/app/update/chat/mod.rs`：
  - 在 `on_finish_ack`（回 Idle 后、`promote_after_finish` 前）、`on_turn_failed` 与 AI Web 轮次结束点调用 `flush_pending_model_switch(state, pane)`；
  - 确认 `Esc` 回退逻辑仅操作 `pending_steers` 与停止流，不触碰 `model_switch.pending`。

### 7.2 流中 `PermissionSwitch` 暂缓挂底与 `steer_strip` 独立分区渲染
- [x] 修改 `src/ui/main_content/lx/history/timeline.rs`：
  - 流式进行中（`source.chat.request.is_busy()` 且存在 `streaming_message()`）时，跳过 `sequence > streaming_seq` 的 `perm_switches`，避免挂在流式正文底部；流结束后自动归位为时间线卡片。
- [x] 修改 `src/ui/main_content/lx/steer_strip.rs`：
  - 在 `Steering` 队列上方独立渲染最多 2 行配置切换提示：`Model       <from> -> <to>` 与 `Permission  <from> -> <to>`，不占用 `Steering` 的 `MAX_VISIBLE = 3` 额度；
  - 同步更新 `height(lx)` 与 `draw(grid, rect, lx)`（统一标签左对齐与窄宽省略保护）。

### 7.3 Phase 7 单元测试与端到端 PTY 验证
- [x] 补充单元测试（`slash_model`、`steer_strip/tests.rs`、`timeline` / `permission_switch` 测试）：覆盖流中切换模型/思考等级暂存、多次连切单跳收敛、切回原模型无痕取消、`Esc` 不撤销待生效切换、轮末（Complete / Interrupted / Failed）自动落地、`PermissionSwitch` 流中不挂底改走 `steer_strip`、与 `Steering` 独立排队共存。
- [x] 在 `tests/lx_message_ux_and_wait_filtering_verify.rs` 新增全新端到端 PTY 验证用例 `v7_pty_streaming_model_and_permission_switch_show_in_strip_then_settle`（验证流式输出中切模型与权限在 `steer_strip` 显示、不在流式正文底部挂卡片，轮次结束后卡片正式落地）。
- [x] 更新 `docs/feature/lx-message-ux-and-wait-filtering/verification.md` 补充 V12 实测结果并执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与测试提交。

---

## Phase 8：需求七（升级）—— 统一有序待生效队列（Model / Permission / Usage / `!cmd`）与 `Esc` 依次撤销

### 8.1 `PendingTurnAction` 状态与文案常量
- [x] 新建 `src/app/state/lx/pending_action.rs`（挂载于 `src/app/state/lx.rs` 与 `Lx.pending_actions: Vec<PendingTurnAction>`，并在 `new_session` / `on_session_loaded_full` / `on_session_deleted` / 切离本地聊天 / 加载失败复位中清空），移除独立的 `LxModelSwitch.pending` 字段；
- [x] 在 `src/ui/text/chat.rs`（由 `src/ui/text.rs` re-export）补充全英文常量：`LX_PENDING_USAGE_LABEL = "Usage"`、`LX_PENDING_USAGE_HINT = "Show after turn"`、`LX_PENDING_SHELL_LABEL = "Shell"`、队列折叠文案 `lx_pending_actions_more(n)` 及各入队/撤销 Toast 文案。

### 8.2 四类动作入队、原位合并、FIFO 轮末执行与 `Esc` LIFO 撤销
- [x] 新建 `src/app/update/chat/pending_actions.rs`：实现统一入队助手（`queue_model` / `queue_permission` / `queue_usage` / `queue_shell`）、`pending_actions::recall_last`（LIFO 撤销，撤 `Shell` 时回显输入框，全部弹对应窗格内 Toast）与 `flush_pending_actions`（FIFO 轮末按序执行，遇 `Shell` 暂停等 `on_user_shell_terminal` 续推）；
- [x] 改造 `slash_model.rs`、`thinking.rs`、`slash.rs`、`permission_switch.rs`、`usage.rs`、`user_shell.rs`：流式期间四类动作统一走 `pending_actions` 入队（`Permission` 改为延迟生效；`/permission` 面板高亮优先读待生效权限）；
- [x] 改造 `stop.rs::escape_stop`：按「`Steering` LIFO → `pending_actions` LIFO → 双击停止待命」依次撤销；
- [x] 改造 `steer.rs::on_finish_ack`、`mod.rs::on_turn_failed`、`mod.rs::on_stream_finished`（AI Web）与 `user_shell.rs::on_user_shell_terminal`：在回 `Idle` / Shell 终态后推进 `flush_pending_actions`；
- [x] 改造 `timeline.rs`：同步跳过流式期间无 `message_id` 的 `HookGroup`（`sequence > streaming_seq`），避免挂底。

### 8.3 `steer_strip` 有序编号展示
- [x] 改造 `src/ui/main_content/lx/steer_strip.rs`：直接遍历 `lx.pending_actions` 渲染最多 `MAX_PENDING_ACTIONS = 4` 行（≥ 2 项时加 `1. ` / `2. ` 序号，单条省略序号，超 4 项末行 `+N more queued`），独立位于 `Steering` 队列上方且标签列宽统一对齐。

### 8.4 Phase 8 单元测试、PTY 端到端验证与文档更新
- [x] 补充全面单元测试覆盖四类动作按序排队、原位覆盖、反悔出队、`Esc` 依次 LIFO 撤销（先 `Steering` 再队列 3→2→1，撤 `Shell` 回显输入框）、轮末 FIFO 执行（含 `Shell` 串行阻塞后续动作）与 `steer_strip` 单条/多条序号排版；
- [x] 升级 `tests/lx_message_ux_and_wait_filtering_verify.rs`（V12/V13 覆盖流中 `Model + Permission + Usage + !cmd + Steering` 全量排队、序号显示、连续按 `Esc` 依次撤销与释放流后按序落地）；
- [x] 更新 `docs/feature/lx-message-ux-and-wait-filtering/verification.md` 并执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、测试与逐任务提交。

---

## Phase 9：代码评审与 P1–P3 问题修复（`review.md`）

- [x] P1-1：`slash_model.rs` 将 `persist_default_model` / `remember_workspace_model` 延后至 `commit_pending_model_switch`，`Esc` 撤回待生效模型切换零磁盘/偏好污染；
- [x] P1-2：`user_shell.rs::on_user_shell_rejected` 补调 `on_user_shell_terminal`，防止 DB 预登记失败卡死 `pending_actions`；
- [x] P1-3：`request_report_drain_if_idle` 与 `parent_idle` 补全 `!has_running_shell() && pending_actions.is_empty() && pending_steers.is_empty()` 守卫，并消除 `on_finish_ack` 重复调用；
- [x] P1-4：`diagram/mod.rs` 的 `is_box_frame_line` / `is_box_frame_line_relaxed` 优先排除 `hang_prefix::parse_tree_hang_prefix` 命中行，修复多层竖干与含 `|` 流图行悬挂缩进；
- [x] P1-5：`timeline.rs` 遇到 `streaming_seq` 暂缓的无 `message_id` Hook 时截断 `HookGroup`，避免从切片漏回渲染；
- [x] P1-6：`history/cache/signature.rs` 哈希完整 `streaming_seq`，修复 `Streaming -> Finishing` 缓存不失效；
- [x] P1-7：`HybridRuntimeStore.undelivered_terminal_runs` 升级为 `HashMap<String, String>`（`agent_id -> parent_session`）并在 `handle_cancel_external_agents` 按会话清理；
- [x] P2-1：`flush_pending_actions` 同批 `Model -> Usage` 保留切换前本轮上下文快照传入 `execute_usage_command_with_context`；
- [x] P2-2：`should_defer_session_action` 覆盖首轮 `RequestState::Committing`；
- [x] P2-3：`compact_command`、`db/service/chat_load.rs` 与 `on_finish_ack(..., false)` 补齐 `pending_actions` 防护与清理；
- [x] P2-4：`history/model_switch.rs` 多条合并且首条缺失 `from_label` 时输出 `switched -> <target>` 不回退中间模型；
- [x] P2-5：`history/cache.rs` 将 `HOOK_EVENT_SLOT_BLOCK` 改为独立哨兵值 `usize::MAX - 11`；
- [x] P2-6：`subagent/mod.rs` 对全部 `stopped` 后代统一抑制 `has_undelivered_report`，`subagent_cards.rs` 排除 `status == "stopped"`；
- [x] P2-7：`hybrid/spawn_resume.rs` 已存活 `Idle` 句柄幂等快速路径保持 `wait_result_delivered` 不变；
- [x] P2-8：从 `src/app/update/chat/mod.rs` 拆出 `tool_ack.rs` 使主文件 ≤ 1000 行，并同步修订 `design.md` / `task.md`；
- [x] P3-1 – P3-4：修复 `steer_strip` 高度裁剪 `+N more`、`hang_prefix::starts_with_tree_or_arrow` 口径、Subagent `!handle.closed_without_report` 守卫、`render_preview_diagram` 悬挂缩进与 `RunningHook` 单行净化。
