# Code Review：Preview 子 Tab、Grill Me 补充说明、内置 System Skills 与联动修复

> **审查范围**：分支 `right-panel-preview-tabs-grill-notes-and-builtin-skills`（`d21df2b9^..HEAD`）  
> **审查方式**：3 路并行 `explore` subagent 只读对抗审查（Preview UI/状态/交互、内置 Skills/`@` 引用/Web 设置页、Preview 作废/`/rewind`/嵌套 `lx-native`/Daemon 同步）  
> **合规检查**：生产代码零 `unwrap()`/`expect()`、零中文 UI 文案泄漏、`ui/` 纯只读无 IO、Web 设置页无 `innerHTML` XSS 风险、零 DB Schema 版本迁移。

---

## 汇总统计

| 级别 | 数量 | 说明 |
|------|------|------|
| **P0** | 0 | 无崩溃、数据损坏、安全漏洞或阻塞性生产缺陷 |
| **P1** | 3 | 核心链路时序/竞态/状态一致性缺陷（必须立即修复） |
| **P2** | 7 | 功能体验、多窗格/重连一致性和 Web i18n 缺陷（应当修复） |
| **P3** | 7 | 边界交互、文案同步与文档一致性小问题（一并收敛修复） |

---

## P0（阻塞 / 数据损坏 / 崩溃）

无。

---

## P1（高优先级：核心逻辑与竞态缺陷）

### P1-1：Daemon 模式 `Preview` 唤醒轮次在 `start_stream` 执行时尚未挂载 `subagent_report_json`
- **关键点**：`src/daemon/coordinator/engine.rs:415-482`、`src/event/chat/stream_start.rs:125-147, 331-342`
- **错误原因**：`handle_start_turn` 先执行 `guard_begin_turns` → `persistence.pump` → `chat::pump_chat_streams`（其内部立刻调用 `start_stream`），之后才在 465–482 行调用 `attach_preview_report_to_message` 与写入内存 `msg.reports`。导致 `start_stream` 将 `<preview-result>` 唤醒轮误判为普通用户消息（`is_synthetic_report_turn == false`），一方面触发 `@` 引用/Skill 解析与 `UserPromptSubmit` hook，另一方面触发绕过作废 `cancel_pending_previews_by_message`。
- **修复方案**：在 `persistence.pump(state)` 之后、`chat::pump_chat_streams(...)` 之前，提前将 `req.subagent_report_json` 落库（`attach_preview_report_to_message` + `bind_preview_submit_message`）并写入内存 `msg.reports`。

### P1-2：`TurnSubmitted` 与 `SessionExecutionStarted` / `SessionExecutionSettled` 到达竞态可使窗格卡死在 `Streaming`
- **关键点**：`src/app/update/chat/daemon.rs:155-208`
- **错误原因**：Daemon 先向 SSE 总线广播 `SessionExecutionStarted`，再返回 HTTP `StartTurnResponse`（客户端转为 `TurnSubmitted`）。
  1. 若轮次极快结束/失败，SSE `SessionExecutionSettled` 先将 `request` 置回 `Idle`，随后迟到的 `TurnSubmitted` 仍满足 `same_gen && same_sid`，会把 `request` 重新覆写为 `RequestState::Streaming` 且 `status.streaming = true`，使窗格永久卡死在流式态；
  2. 若 `SessionExecutionStarted` 先于 `TurnSubmitted` 到达，已将 `request` 从 `Committing` 切到 `Streaming`，`TurnSubmitted` 会落入 `_ => (user_text, Default)` 丢失 `committing_spans`；
  3. 若用户在 `Committing` 期间执行 `/new`（`session_id` 清空为 `None`），旧 `TurnSubmitted` 的 `same_sid`（`is_none_or`）仍成立，会劫持新会话。
- **修复方案**：`TurnSubmitted` 严格检查当前 `request` 状态：仅当 `RequestState::Committing { generation, .. }` 匹配 `local_generation` 时执行状态迁移并派发 `RequestDaemonSessionSnapshot`；若已处于同 `(session_id, assistant_message_id)` 的 `RequestState::Streaming` 则仅补做草稿/历史清理与附件回填；若已 `Idle` 或切换了会话则直接忽略。

### P1-3：流中 `Steer` 绕过挂起的 `Preview` 轮次时未同步作废 DB 与内存态
- **关键点**：`src/event/chat/steer.rs:283-336`、`src/app/update/chat/daemon.rs:454-525`
- **错误原因**：`preview` 工具为非阻塞发布，流式执行期间就会写入 `Pending` 记录并投影到右侧面板。若用户此时发流中 `Steer` 绕过该 `Preview`，`steer::deliver` 成功 `begin_steer_turn` 后未调用 `cancel_pending_previews_by_message` 也没更新内存 `Pending` 轮次；Daemon SSE 的 `TurnSegmentStarted` 也未对 `panes_bound_to_lx_preview` 作废内存 `Pending` 轮次，导致 DB 与 UI 残留过期 `Pending` 且 `/rewind` 无法联动解锁。
- **修复方案**：`steer::deliver` 在 `begin_steer_turn` 成功后调用 `db.cancel_pending_previews_by_message(&key.session, &committed.user_message_id)` 并作废同会话窗格内存中的 `Pending` 轮次；`DaemonEvent::TurnSegmentStarted` 在 `is_steered && subagent_report_json.is_none()` 时对 `panes_bound_to_lx_preview` 同步作废内存 `Pending` 轮次。

---

## P2（中优先级：体验、一致性与 Web i18n 缺陷）

### P2-1：Web 设置页切换语言破坏只读 Skill 编辑器标题、只读横幅与路径文案
- **关键点**：`assets/settings_skills.js:556-580`、`assets/web.html:1205`
- **错误原因**：`onWebLangChange` 无条件将标题写回 `Edit {name}`，覆写只读 Skill 的 `View {name}`；`#skill-readonly-note` 带有 `data-i18n`，切语言时会被静态 DOM 翻译覆盖为 `system` 文案从而破坏 `.agents` 只读提示；`#skill-path` 的 `Built-in (embedded)` 也未随语言切换刷新。
- **修复方案**：在 `onWebLangChange` 中根据 `readOnly` 与 `skillsSelected.source` 同步刷新 `legend`、`#skill-readonly-note` 和 `#skill-path`。

### P2-2：`install_system_skills` 未清理改名遗留的 `.system/grill-me/` 目录
- **关键点**：`src/skills/system.rs:66-92`
- **错误原因**：旧版本曾安装 `~/.lx-t[-dev]/skills/.system/grill-me/SKILL.md`，改名为 `lx-grill` 后 `install_system_skills` 不清理旧目录，导致 `discover()` 同时列出 `grill-me` 与 `lx-grill`。
- **修复方案**：在 `install_system_skills` 同步文件时（指纹变化或每次校准），删除已退役的 `<dest_system>/grill-me` 目录。

### P2-3：已提交（`Submitted`）轮次的多行/超长自定义答案未折行与换行切分
- **关键点**：`src/ui/right_panel/preview/grill.rs:348-370`
- **错误原因**：`Submitted` 分支直接把 `ans_text` 塞入单个 `RenderLine`，导致 `\n` 换行丢失、超宽文本被硬截断（而同文件底部 `submitted_notes` 已按 `.lines()` + `wrap_plain_text` 逐行渲染）。
- **修复方案**：参照 `submitted_notes`，对 `ans_text` 按 `.lines()` + `wrap_plain_text` 逐行输出。

### P2-4：`attach_live_turn_snapshot` 重连/`/resume` 水合缺少开轮状态复位
- **关键点**：`src/app/update/chat/daemon/projection.rs:329-378`
- **错误原因**：`TurnSubmitted` 与 `SessionExecutionStarted` 均重置了 `pending_lazy_load`、`turn_elapsed_ms`、`main_stopped`、`reset_loading_display()`、`clear_retry()`，但 `attach_live_turn_snapshot` 遗漏了这些复位，重连接管新轮次时可能残留上一轮的中断/耗时/重试状态。
- **修复方案**：在 `attach_live_turn_snapshot` 切入 `Streaming` 时同步执行上述 5 项复位。

### P2-5：`reconcile_preview_on_rewind` 可能误解锁用户手动点击 Cancel 的 Preview 轮次
- **关键点**：`src/db/preview.rs:165-175, 274-292`
- **错误原因**：`mark_preview_cancelled`（用户主动点 Cancel）将 `submit_message_id` 留空为 `NULL` 并写入 `submitted_at_ms`。若后续又发新轮次再 `/rewind` 撤回该新轮次，`submit_message_id IS NULL AND submitted_at_ms > last_msg_ms` 兜底分支会把早先手动取消的 Preview 误解锁回 `pending`。
- **修复方案**：`mark_preview_cancelled` 写入哨兵值 `submit_message_id = '__manual_cancel__'`，仅在 `submit_message_id != '__manual_cancel__'` 时参与消息撤回解锁。

### P2-6：本地模式 `stream_start` 绕过取消仅更新 `key.pane` 内存态，未同步同会话其他窗格
- **关键点**：`src/event/chat/stream_start.rs:331-342`
- **错误原因**：本地非 Daemon 模式下仅遍历了 `key.pane` 的 `preview.rounds`，同会话的其他分屏窗格仍残留 `Pending` 与 `Preview?` 徽标。
- **修复方案**：遍历所有 `effective_lx_session_id() == Some(key.session.as_str())` 的窗格同步取消内存 `Pending` 轮次。

### P2-7：Preview 多行输入框 `Cmd/Ctrl+X` 剪切未写入剪贴板，且缺少 `↑`/`↓` 跨行光标移动
- **关键点**：`src/event/input.rs:446-449`、`src/input/mod.rs:293-302`、`src/app/update/preview.rs`
- **错误原因**：`Routed::Preview` 对 `OverlayKey::Cut` 直接删除选区未调用 `copy_with_toast`；`preview_key` 复用单行 `overlay_text_edit_key`，未支持 `KeyCode::Up` / `KeyCode::Down` 在多行文本中上下移动光标。
- **修复方案**：`event/input.rs` 在 `OverlayKey::Cut` 前先将选区写入剪贴板；为 `PreviewKey` 新增 `CursorUp` / `CursorDown`，在 `update::preview` 中按 `\n` 逻辑行保持列偏移上下移动光标。

---

## P3（低优先级：边界交互与文案/文档同步）

### P3-1：TUI Preview 空态提示仍写 `grill-me` 而非 `lx-grill`
- **关键点**：`src/ui/text/preview.rs:6-7`
- **错误原因**：改名 `lx-grill` 后 `PREVIEW_EMPTY_NO_ROUNDS_HINT` 未同步更新。
- **修复方案**：改为 `(e.g. lx-grill)`。

### P3-2：内置 `lx-guide` 参考文档未同步 `lx-grill` 与内置 `@[refer-skill](<name>)` 格式
- **关键点**：`src/skills/assets/lx-guide/references/commands-and-mentions.md:13, 98, 100`
- **错误原因**：文档仍只提及 `lx-guide` 和绝对路径引用格式。
- **修复方案**：同步补充 `lx-grill` 与内置 skill 使用 `@[refer-skill](<name>)`。

### P3-3：空自定义输入框下按导航/退格键会误激活自定义光标
- **关键点**：`src/app/update/preview.rs:390-400`
- **错误原因**：`TextInput::apply_edit_key` 对空文本无变化按键仍返回 `true`，导致 `draft.selected_option = custom_slot` 与已选预设项 `chosen_option` 产生冲突态。
- **修复方案**：仅在文本实际发生变化或 `draft.chosen_option.is_none()` 时将 `selected_option` 置为 `custom_slot`。

### P3-4：`accept_all_recommended` 未清理仅含空白字符的自定义草稿
- **关键点**：`src/app/update/preview.rs:247-255`
- **错误原因**：与其他采纳路径不一致，遗漏 `draft.input.clear()`。
- **修复方案**：在采纳分支补充 `draft.input.clear()`。

### P3-5：极窄面板宽度（`content_w < 12`）下折行宽度与裁剪宽度不一致
- **关键点**：`src/ui/right_panel/preview/grill.rs:52, 174`
- **错误原因**：`build_lines` 强制 `width.max(12)`，与视口 `content_w` 不一致。
- **修复方案**：`build_lines` 直接使用 `usize::from(width)`（内部子宽度各自 `.max(1)`）。

### P3-6：点击 Preview 最右侧 1 列滚动条槽会误触该行点击命中
- **关键点**：`src/ui/right_panel/preview/grill.rs:157-169`
- **错误原因**：`grill::hit_at` 未排除右侧 1 列滚动条槽（`column >= body_rect.x + content_w`）。
- **修复方案**：在 `grill::hit_at` 中拦截滚动条列直接返回 `None`。

### P3-7：`/rewind` 删空整段会话（`session_deleted == true`）时未清理 `lx.preview` 内存态
- **关键点**：`src/event/chat/rewind.rs:526-549`
- **错误原因**：重置会话子状态时遗漏 `target.lx.preview.clear()`，多窗格绑定同一会话时会残留已删会话的 Preview 轮次。
- **修复方案**：在 `session_deleted` 分支补充 `target.lx.preview.clear()`。
