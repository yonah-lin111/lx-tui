# Right Panel Preview (`grill-me`) — 代码评审记录

- **评审对象**：`feat/right-panel-preview-and-global-btw`
- **合并状态**：**已合并进 `dev`**（合并提交 `9bda12c1`），分支、worktree 与隔离库已清理
- **修复状态**：**全部 22 项（P0×1、P1×9、P2×9、P3×3）均已修复并在主工作区 `dev` 验证通过**
- **评审方式**：3 路只读 `explore` subagent 并行分域审查（后端 DB/工具/Agent Loop/Daemon、状态/事件/键鼠/OSC 777、UI 渲染/命中/选区/规范）+ 主评审逐项源码复核
- **验证结果**：`cargo fmt`、`rtk cargo clippy --lib --tests -- -D warnings`（0 errors）、`preview`（60 passed）、`history::report`（11 passed）、`tool_summary`（61 passed）、`terminal::tests`（27 passed）、`db::chat::rewind`（17 passed）；`src/ui/right_panel/preview.rs` 已拆分为 846 行 + `selection.rs` 216 行。
- **记录口径**：仅收录会导致错误行为、数据丢失、交互错乱、跨进程误触发、状态锁死或违背项目硬约束的已验证问题；纯风格偏好不收。

---

## 0. 结论速览

| 严重度 | 数量 | 代表性缺陷 |
| :--- | :--- | :--- |
| **P0** | 1 | Daemon 模式下 `preview` 发布误挂阻塞式 `AttentionPrompt`，运行中误报 `NeedsInput`，轮次结束后客户端提交/取消必 404 且取消未落库 |
| **P1** | 9 | 会话忙时提交先永久锁库后丢弃唤醒回合；Standalone 缺 `Preview report` / `submit_message_id` / 错用默认模型；DB 写事务缺 `IMMEDIATE`；粘贴泄漏到后台 PTY；选区拖拽被终端鼠标上报劫持；输入框 `Cmd/Ctrl+C` 误清空内容；切页签不清理选区且 `Esc` 无效；后台窗格 OSC 抢占焦点；连续 `preview` 调用误入同名工具合并组导致链接失效 |
| **P2** | 9 | Daemon 写库失败被 `.ok()` 吞掉降级为 `round_index = 1`；落库失败 `submitting` 未回滚导致永久锁死；折叠态按 `Enter` 仍向隐藏输入框插换行；非 Daemon 下终端窗格误驱 `lx.chat`；`on_session_deleted` 未清 `preview`；`open_round_target` 优先序错位；`parse_lx_open_preview` 非法 round 丢弃合法 `call_id`；满宽行尾硬件光标压回末字；`src/ui/right_panel/preview.rs` 超 1000 行红线 |
| **P3** | 3 | `preview_press_hit` 清理时机偏晚；`"Preview"` 动词硬编码未入 `ui::text::agent`；旧阻塞/Cancel 残留死代码 |

---

## P0（阻断性缺陷）

### P0-1 Daemon 模式下 Preview 发布误用阻塞式 `AttentionPrompt`，导致误报 `NeedsInput` 且提交/取消必 404

- **位置**：
  - `src/daemon/coordinator/engine.rs:748`
  - `src/daemon/coordinator.rs:548-590`
  - `src/daemon/live_state.rs:146-154`
  - `src/event/daemon.rs:524, 530-550`
- **关键点**：`preview` 工具已改为非阻塞（发布后立即返回让模型结束本轮，待用户作答后经 `<preview-result>` 唤醒），但 Daemon 协调层仍调用阻塞式的 `coordinator.raise_attention(...)` 并丢弃 `oneshot::Receiver`。
- **错误原因**：
  1. `raise_attention` 把 `AttentionPrompt::Preview` 写入 `run.live.pending_attentions`，导致 `live_state::effective_status()` 在模型收尾前误把会话状态标为 `NeedsInput`。
  2. 模型结束本轮后 `settle_run` 销毁 `ActiveRun`（连带销毁 `attention_senders`）。随后用户提交或取消 Preview 时，客户端调用 `POST /api/sessions/:id/preview/:req_id/reply`（`client.reply_attention`）必定命中 `SessionNotRunning`（HTTP 404）。
  3. Daemon 侧 `resolve_attention` 不写库，客户端 `Effect::CancelPreview` 也不更新本地 DB，导致取消后数据库仍停留在 `pending`。
- **修复方案**：
  - 在 `DaemonCoordinator` 新增非阻塞广播方法 `publish_preview_event(session_id, request_id, prompt)`：仅通过 `self.inner.bus.publish(DaemonEvent::AttentionRaised { ... })` 通知客户端，不写入 `pending_attentions` 与 `attention_senders`。
  - 客户端 `Effect::SubmitPreview` 不再调用 404 的 `client.reply_attention`；`Effect::CancelPreview` 直接落库 `db.mark_preview_cancelled(&call_id)` 并同步本地状态。

---

## P1（严重功能与交互缺陷）

### P1-1 会话运行中（Busy/Streaming）提交 Preview 会先永久锁库再静默丢弃唤醒回合

- **位置**：
  - `src/event/chat/preview.rs:84, 117-144`
  - `src/event/daemon.rs:454-528`
  - `src/app/update/preview.rs:240-280`
- **关键点**：提交路径在未确认会话空闲前就先执行 `round.lock_submitted` 与 `db.lock_preview_submitted`。
- **错误原因**：若模型仍在流式输出（或正在执行其他回合），Daemon `client.start_turn` 会因 `CoordinatorError::Busy` 失败并仅记 warn 丢弃，Standalone 则会覆写 `RequestState::Committing` 后被 `guard_begin_turns` 拒绝。此时 Preview 已被永久锁定为 `submitted`，用户答案彻底丢失且无法重提。
- **修复方案**：在 `submit_current_round`（及 `event/chat/preview.rs` / `event/daemon.rs`）提交前先校验目标窗格/会话不处于运行忙态（`pane.lx.chat.is_busy()` 或 Daemon 会话活跃运行态），忙态时拒绝提交并弹出容器内 Toast 提示等待当前回合结束，绝不锁库。

### P1-2 Standalone 模式提交唤醒缺失 `Preview report` 卡片与 `submit_message_id` 绑定，且错用全局默认模型

- **位置**：`src/event/chat/preview.rs:108-145`
- **关键点**：Daemon 模式在 `engine.rs:429-446` 会写入 `subagent_report_json` 并绑定 `submit_message_id`；Standalone 模式完全缺失且硬编码 `state.models.default_selection()`。
- **错误原因**：
  1. Standalone 提交后聊天流只显示原始 `<preview-result>` XML，没有折叠式 `▲ Preview report` 卡片；
  2. 未调用 `db.bind_preview_submit_message`，导致 `/rewind` 退化为易出错的时间戳比较；
  3. 会话内切换过模型时，提交 Preview 会意外回退到全局默认模型。
- **修复方案**：Standalone 模式优先取 `pane.lx.chat.selection`（无则回退 `default_selection()`），并在 `BeginChatTurn` / 提交链路补齐 `subagent_report_json` 与 `bind_preview_submit_message` 绑定（或同步透传给 `stream_start` 落库）。

### P1-3 `src/db/preview.rs` 写事务未使用 `self.write_transaction()`（`IMMEDIATE`）

- **位置**：`src/db/preview.rs:83, 149, 166, 196`
- **关键点**：4 个写方法均直接调用 `self.conn.unchecked_transaction()?`（SQLite 默认 `DEFERRED` 事务）。
- **错误原因**：在多连接并发（外层 `lx-tui` + Daemon + 嵌套 `lxc` 共用同库）场景下，`DEFERRED` 事务从读升级为写锁时会直接触发 `SQLITE_BUSY_SNAPSHOT` 而绕过 `busy_timeout`，违背 `src/db/mod.rs:318-325` 的写事务规范。
- **修复方案**：4 处写方法统一改用 `self.write_transaction()?`。

### P1-4 粘贴事件未路由到 `FocusedContainer::Preview`，会泄漏到后台 `lx` 输入框或终端 PTY

- **位置**：`src/event/input.rs:531-598`
- **关键点**：`handle_paste_event` 处理了 `overlay`、`sidebar`、`todo`、`docs`、`prompt`，唯独漏了 `state.preview_focused()`。
- **错误原因**：在 `Preview` 面板聚焦时粘贴文本，会穿透到 `active_lx_pane_id()` 的草稿框，或在终端窗格（含嵌套 `lxc`）中直接原样写入 PTY。
- **修复方案**：在 `handle_paste_event` 增加 `if state.preview_focused()` 分支，将粘贴文本写入当前激活且未折叠 `Pending` 题目的自定义输入框，非编辑态直接吞掉粘贴、绝不穿透。

### P1-5 鼠标拖拽与释放的终端鼠标上报拦截缺少 `state.preview_selection` 守卫

- **位置**：`src/event/mouse/drag.rs:484-499, 912-925`
- **关键点**：两处 `forward_pane_mouse_event` 前置条件检查了所有其他选区与输入拖拽状态，唯独漏了 `state.preview_selection.is_none()`。
- **错误原因**：在 `Preview` 面板拖选文字时鼠标滑入启用鼠标上报的终端窗格（如嵌套 `lxc`），`Drag` 与 `MouseUp` 被提前转发给 PTY 并 `return`，导致 `preview_selection` 永久卡在 `dragging = true` 且 `preview_press_hit` 永不释放。
- **修复方案**：两处 `forward_pane_mouse_event` 守卫均补上 `&& state.preview_selection.is_none()`。

### P1-6 `Preview` 自定义输入框聚焦时按 `Cmd+C` / `Ctrl+C` 会误清空用户输入

- **位置**：`src/event/input.rs:426-444`
- **关键点**：`overlay_text_edit_key` 把 `Cmd/Ctrl+C` 映射为 `OverlayKey::Clear`；`Routed::Preview` 仅检查了内容区 `state.preview_selection`，未检查自定义输入框内部选区 `draft.input.selected_text()`，且无选区时落入 `apply_edit_key(OverlayKey::Clear)`。
- **错误原因**：用户在自定义回答框内选字复制或习惯性按 `Cmd/Ctrl+C` 时，会触发 `TextInput::clear()` 将整段回答清空。
- **修复方案**：`OverlayKey::Clear` 优先复制 `preview_selection`，其次复制当前聚焦输入框的 `selected_text()`；若两者均无选区则直接返回（No-op），严禁把复制快捷键变成清空回答。

### P1-7 切走 `Preview` 页签未清理选区，且 `Esc` 无法清除 `preview_selection`

- **位置**：
  - `src/app/update/right_panel.rs:30-46`
  - `src/app/update/selection/mod.rs:482, 545-559`
  - `src/event/mouse/drag.rs:570-594`
- **关键点**：`select_right_tab` 离开 `RightTab::Preview` 时未清理 `preview_selection` / `preview_press_hit`；`has_visible_selection` 对 `RightTab::Preview` 返回 `false`；`drag.rs:570` 未校验当前仍在 `Preview` Tab 且无浮层遮挡。
- **错误原因**：切走 Tab 后选区残留；在 `Preview` 内拖选后按 `Esc` 无法取消高亮选区。
- **修复方案**：
  - `select_right_tab` 离开 `RightTab::Preview` 时清理 `preview_selection` 与 `preview_press_hit`；
  - `has_visible_selection` 补上 `RightTab::Preview => state.preview_selection.is_some()`；
  - `drag.rs` 延伸 `preview_selection` 前校验 `state.right_tab == RightTab::Preview && !state.prompt_collapsed && state.overlay.is_none()`。

### P1-8 后台/非激活终端窗格收到 `OSC 777;lx-open-preview` 会抢占焦点并加载错误窗格

- **位置**：`src/app/update/pane/runtime.rs:153-160`、`src/app/update/preview.rs:359-380`
- **关键点**：`feed_pane` 对任意后台窗格 `id` 都直接调用 `open_round_in_panel(state, id, ...)`，而 `select_right_tab` 内部只按 `state.active_pane()` 触发加载。
- **错误原因**：非激活终端窗格的延迟/历史 OSC 输出会强行展开右栏并切到 `Preview` Tab，且加载的是当前激活窗格而非发送 OSC 的窗格。
- **修复方案**：在 `pane/runtime.rs` 仅当 `state.active_pane_id() == Some(id)` 时响应 `OSC 777;lx-open-preview`。

### P1-9 连续 `preview` 工具调用会被错误合并进同名工具组，导致渲染退化且跳转链接失效

- **位置**：`src/ui/main_content/lx/history/tool/group.rs:58-67`
- **关键点**：`tool::group::is_groupable` 仅排除了 `"ask" | "wait_agent" | "change_directory"`，漏排 `"preview"`。
- **错误原因**：同一助手消息中若连续出现多次 `preview` 调用（如第 1 次参数失败、第 2 次重试成功），会被合并进 `ToolGroupHeader` + `ToolBody`；合并分支中 `draw_body_animated` 缺 `PREVIEW_TOOL` 回退到文件摘要，`steps.rs` 也不登记 `CardKind::PreviewLink`，导致卡片渲染错乱且无法点击跳转。
- **修复方案**：在 `is_groupable` 中排除 `crate::chat::tools::preview::PREVIEW_TOOL`。

---

## P2（中优先级缺陷与规范问题）

### P2-1 Daemon 侧 `insert_preview_pending` 失败被 `.ok()` 吞掉并静默降级为 `round_index = 1`

- **位置**：`src/daemon/coordinator/engine.rs:724-737`
- **关键点**：DB 落库失败后仍向模型返回发布成功并假造 `round_index = 1`。
- **错误原因**：数据库无对应记录，UI 显示假轮次，后续用户提交时必因找不到记录而失败。
- **修复方案**：`insert_preview_pending` 返回 `Err` 时直接经 `reply.send(Err(HostError::Failed(...)))` 返回工具错误，不伪造成功也不广播。

### P2-2 提交落库失败时 `round.submitting = true` 未回滚，导致轮次永久锁死

- **位置**：`src/app/update/preview.rs:273`、`src/event/chat/preview.rs:83-90`、`src/event/daemon.rs:466-468`
- **关键点**：`submit_current_round` 提前置 `round.submitting = true`，但 DB 报错早退分支未将其复位。
- **错误原因**：`PreviewRoundState::is_pending()` 要求 `!self.submitting`，一旦落库失败该轮次将永久卡在不可编辑、不可重提的死态。
- **修复方案**：DB / Daemon 拒绝提交时显式复位 `round.submitting = false` 并弹出错误 Toast。

### P2-3 已折叠的 `Pending` 轮次按 `Enter` 仍可向隐藏输入框插入换行

- **位置**：`src/app/update/preview.rs:174-203`
- **关键点**：`apply_edit_key` 校验了 `round.collapsed`，但 `insert_char`（被 `insert_newline` 调用）未校验。
- **错误原因**：折叠态聚焦 `Preview` 按 `Enter` 会在看不见的输入框里静默插入换行并清除 `chosen_option`。
- **修复方案**：`insert_char` 首行补充 `if !round.is_pending() || round.collapsed { return false; }`。

### P2-4 非 Daemon 模式下终端嵌套 `lxc` 触发 `SubmitPreview` 会错误驱动终端窗格的 `lx.chat`

- **位置**：`src/event/chat/preview.rs:110-144`
- **关键点**：`preview::submit` 未检查 `pane.view == PaneView::Lx` 即写入 `p.lx.chat.request = RequestState::Committing`。
- **错误原因**：若 Daemon 断连时在嵌套 `lxc` 终端窗格点提交，会错误地在 `PaneView::Terminal` 窗格上发起本地 `lx` 聊天流。
- **修复方案**：本地 `preview::submit` 仅对 `PaneView::Lx` 窗格发起本地 `BeginChatTurn`；终端窗格在 Daemon 不可用时拒绝提交、复位 `submitting` 并提示错误 Toast。

### P2-5 `on_session_deleted` 遗漏清理 `target.lx.preview`

- **位置**：`src/app/update/chat/session.rs:696-720`
- **关键点**：删除当前会话时重置了 chat/task/btw 状态，漏调 `target.lx.preview.clear()`。
- **错误原因**：删除会话后右侧 Preview 面板仍残留旧会话轮次数据。
- **修复方案**：在 `on_session_deleted` 补上 `target.lx.preview.clear()`。

### P2-6 `open_round_target` 同时传入 `round_index` 与 `call_id` 时可能误匹配更早轮次

- **位置**：`src/app/state/lx/preview.rs:268-273`
- **关键点**：单次 `iter().position(|r| call_id... || round_index...)` 导致前面匹配 `round_index` 的旧轮次抢先命中。
- **错误原因**：当存在多条同轮次号记录或 `call_id` 更精确时，应优先精确匹配 `call_id`，再回退 `round_index`。
- **修复方案**：拆为两次查找：先按非空 `call_id` 精确查找，未命中再按 `round_index` 查找。

### P2-7 `parse_lx_open_preview` 在 `round_part` 为 `"0"` 或非法数字时会连带丢弃有效的 `call_id`

- **位置**：`src/terminal/mod.rs:312-317`
- **关键点**：`Some(round_part.parse::<u32>().ok().filter(|&r| r >= 1)?)` 的 `?` 在非法轮次号时直接返回 `None`。
- **错误原因**：如收到 `0|call_123` 时会连带丢弃合法的 `call_id`。
- **修复方案**：去掉提前 `?`，宽松解析 `round_index = round_part.parse::<u32>().ok().filter(|&r| r >= 1)`，只要 `round_index` 或 `call_id` 至少一个有效即可。

### P2-8 自定义多行输入框恰好写满行宽且光标在行尾时，硬件光标压回最后一个字符上

- **位置**：`src/ui/right_panel/preview.rs:780-811, 394-403`
- **关键点**：当视觉行宽恰好 `cur_w == input_w` 且光标在末尾时，未换行生成新空行，被 `cx.min(limit - 1)` 钳回最后一格。
- **错误原因**：写满一整行时视觉光标覆盖了最后一个字而不是停在下一行行首。
- **修复方案**：当 `cur_w == input_w` 且光标位于该逻辑行末尾（或即将溢出）时，额外推进一行输入背景行并将光标置于 `(next_row, 0)`。

### P2-9 新增文件 `src/ui/right_panel/preview.rs` 超过 1000 行红线（1045 行）

- **位置**：`src/ui/right_panel/preview.rs`（1045 行）
- **关键点**：违背项目单文件 `< 1000` 行规范。
- **错误原因**：渲染、折行构建、命中几何与文本选区/复制逻辑全部堆在一个文件中。
- **修复方案**：将文本选区与折行辅助拆入 `src/ui/right_panel/preview/selection.rs`，使 `preview.rs` 回落至 `< 800` 行。（注：`engine.rs`、`agent_loop/mod.rs`、`rewind.rs`、`migration.rs`、`tool.rs` 为既有超大文件，超出本次 Preview 修复范围，后续另行拆分。）

---

## P3（低优先级清理项）

### P3-1 `preview_press_hit` 清理时机过晚

- **位置**：`src/event/mouse/press.rs:63-97`、`src/event/mouse/drag.rs:967`
- **关键点**：未在 `handle_mouse_down_left` 顶部清零，且在 `handle_mouse_up_left` 尾部才 `take()`，早退分支可能残留。
- **修复方案**：在 `handle_mouse_down_left` 顶部清理 `state.preview_press_hit = None`，并在 `handle_mouse_up_left` 顶部与 `lx_card_press` 同步 `take()`。

### P3-2 `preview` 工具标题动词硬编码字面量，未收敛至 `ui::text::agent`

- **位置**：`src/ui/main_content/lx/history/tool/header.rs:88`
- **关键点**：`"preview" => "Preview".to_string()` 未复用 `ui::text::agent` 常量。
- **修复方案**：在 `src/ui/text/agent.rs` 新增 `pub const VERB_TOOL_PREVIEW: &str = "Preview";` 并在 `header.rs` 引用。

### P3-3 旧阻塞/Cancel 设计残留死代码

- **位置**：
  - `src/app/update/preview.rs:15-19, 125-145, 206-231, 283-299, 302-310`（5 个未调用 `pub fn`，含已废弃的 `cancel_current_round`）
  - `src/chat/tools/preview.rs:331-345`（`format_for_model` 仅单测调用）
- **修复方案**：移除未使用的死代码及冗余测试，保持模块精简。
