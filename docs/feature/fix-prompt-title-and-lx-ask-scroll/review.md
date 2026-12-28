# Code Review 报告：Prompt `/title`、`lx` `ask` 滚轮与 Daemon 自动生成会话标题

- 评审日期：2026-12-28
- 评审范围：工作区 `.worktrees/fix-prompt-title-and-lx-ask-scroll` 分支 `fix/prompt-title-and-lx-ask-scroll` 相对基线 `dev` @ `40aebf80` 的全部改动（commit `d8348e21`、`af9b521e`、`793d433d`）及 `design.md` / `task.md`
- 评审方式：3 个并行只读 `explore` 子代理分别深度审查工作包 A、工作包 B、工作包 C 与文档一致性（结合 `codegraph` 与 `codebase-memory-mcp`）
- 总体结论：**无 P0 / P1 阻断性缺陷**；共发现 **7 项 P2** 与 **6 项 P3** 缺陷/改进点，按优先级排序如下并全部纳入本轮修复。

---

## P0（阻断级：崩溃 / 数据损坏 / 安全漏洞）

- 无。

---

## P1（高危级：核心功能失效或回归）

- 无。

---

## P2（中危级：竞态条件、边界误杀/漏拦、持久化隐患与测试/文档缺口）

### P2-1：同页多块并发 `/title` 时，先完成的一块会提前落库另一块的 `Generating title...` 占位符
- **位置**：`src/app/update/chat/title.rs:311-315`
- **关键点**：`on_prompt_block_title_generated` 在当前显示页完成单块回填后，无条件调用 `commit_prompt_buffer(state, resolved_ws)`。
- **错误原因**：
  1. 当同一 Prompt 页存在块 A、块 B 同时在生成标题时，块 A 先返回并仅移除了自己的 `request_id`，此时 `commit_prompt_buffer` 会把整页缓冲（包含块 B 仍处于 `{title: Generating title...}` 的占位符）提前写入 SQLite，违背「生成期间不将瞬态占位符落库」的设计目标。
  2. 若 `set_block_title` 返回 `false` 或当前存在未收束的 `paste_proposal_open()`，无条件调用 `commit_prompt_buffer` 会误提交或取消粘贴提案。
- **修复方案**：仅在 `applied && !has_pending_prompt_title_on_displayed_page(state) && !state.prompt.paste_proposal_open()` 时调用 `commit_prompt_buffer(state, resolved_ws)`；否则调用 `state.prompt.reset_autosave_watch()` 交由后续自动保存或最后一个块完成时统一落库。

### P2-2：`execute_title_stream` 未真正将 `raw_text` 限制在 `TITLE_MAX_OUTPUT_BYTES` (8 KiB) 以内
- **位置**：`src/event/chat/title.rs:326-328`
- **关键点**：累加 `PartKind::Text` delta 时的长度检查位于 `push_str` 之前，未对单次大块 delta 做字节截断。
- **错误原因**：当单个大文本 delta 到达（例如 `raw_text.len() == 0` 或 `8191` 时到达数 KB 以上文本），`if raw_text.len() < TITLE_MAX_OUTPUT_BYTES` 为真并整段追加，导致 `raw_text` 实际大小超过 8 KiB 上限。
- **修复方案**：将 `src/chat/title.rs` 的 `truncate_utf8_bytes` 暴露为 `pub(crate)`，按 `TITLE_MAX_OUTPUT_BYTES.saturating_sub(raw_text.len())` 在 UTF-8 边界截断后再追加，同时继续遍历统计 `reasoning_deltas`。

### P2-3：`is_refusal_lead_in` 的 `EN_LEAD_INS` 缺少词边界/整段约束，会误杀合法英文技术标题
- **位置**：`src/chat/title.rs:386-403`
- **关键点**：`EN_LEAD_INS` 直接使用 `lower.starts_with(prefix)`。
- **错误原因**：
  - 缺少词边界导致 `"Notes: cannot summarize"`、`"Notebook: cannot generate title"`、`"InputBox: cannot generate title"`、`"Invalidator: unable to generate title"` 命中 `note`/`input`/`invalid`；
  - 即使加词边界，`"Input validation: cannot generate title"`、`"Error handling: cannot generate title"` 这类合法技术任务标题也会因首词命中 `input`/`error` 被误删。
- **修复方案**：将 `EN_LEAD_INS` 拆分为两类：
  - 元标签名词（`note`、`notice`、`warning`、`error`、`invalid`、`input`）仅当**首段整段精确匹配**时才视为引导语；
  - 道歉/明确空输入短语（`sorry`、`i'm sorry`、`i am sorry`、`apologies`、`the input`、`this input`、`no valid`、`empty input`）要求整段匹配或其后紧跟非字母数字字符（词边界）。

### P2-4：`is_refusal_title` 对无标点单句拒答、常见主谓拒答与破折号分隔拒答存在漏拦截
- **位置**：`src/chat/title.rs:346-353, 450-503`
- **关键点**：模型有时输出不带逗号/冒号的道歉拒答或 `—`/`–` 分隔拒答。
- **错误原因**：
  1. 无标点单句如 `"抱歉无法生成标题"`、`"对不起无法生成标题"`、`"Sorry I cannot generate a title"`、`"Sorry cannot generate a title"` 拆分后 `segments` 仅 1 项，`skip(1)` 为空，且 `whole` 以引导语开头未命中 `DIRECT_REFUSALS`/`EN_REFUSALS`。
  2. 常见主谓拒答如 `"输入不是任务描述"`、`"当前输入不是任务描述"`、`"This input is not a task"`、`"The input is not a task description"`、`"No valid task description"` 未收录。
  3. `refusal_sentences` 未拆分 `'—'` / `'–'`，导致 `"Sorry — cannot generate a title"` 漏拦。
- **修复方案**：
  1. `refusal_sentences` 增加 `'—' | '–'`（不拆 ASCII `'-'` 以保护连字符词）；
  2. 补齐常见主谓拒答短语；
  3. 对单段以道歉引导语（`抱歉`、`很抱歉`、`对不起`、`不好意思`、`對不起`、`すみません`、`申し訳`、`sorry`、`i'm sorry`、`i am sorry`、`apologies`）开头的文本，剥离引导语后对余下部分再执行一次 CJK/EN 拒答匹配。

### P2-5：Daemon 自动标题 DB 落库与 `notify_session_title_updated` 非原子，存在并发 `/rename` 被反向覆盖的 TOCTOU 竞态
- **位置**：`src/daemon/coordinator.rs:671-689, 1198-1231`、`src/daemon/coordinator/engine.rs:1516-1530`
- **关键点**：`handle_session_title_generated_persisted` 写库完成后，引擎再调用 `coordinator.notify_session_title_updated` 更新 `run.live.title` 并发布 SSE。
- **错误原因**：若 HTTP `POST /api/sessions/:id/rename`（`coordinator.rename_session`）恰好在两步之间执行，会出现：自动标题写 DB `Auto` → 手动改名写 DB `Manual` 并更新 `live.title = Manual`、发布 `SessionMetadataChanged(Manual)` → 自动标题再把 `live.title` 覆写回 `Auto` 并后发 `SessionMetadataChanged(Auto)`，导致内存与全部已连接 TUI 滞留旧标题 `Auto`。
- **修复方案**：
  1. `rename_session` 与 `notify_session_title_updated` 均持有 `self.inner.state` 互斥锁（使用 `.unwrap_or_else(|p| p.into_inner())`）串行执行 `run.live.title` 更新与 `self.inner.bus.publish(SessionMetadataChanged)`；
  2. `notify_session_title_updated` 在持锁期间经 `Database::open(&self.inner.db_path)` + `chat_session_title(workspace, session_id)` 复核 DB 当前标题：若 DB 中存在该会话且当前标题已不等于待广播的 `trimmed`（说明已被并发 `/rename` 覆写），直接放弃更新 `live.title` 与广播。

### P2-6：Daemon 侧缺少覆盖 `chat::apply_title_effects` 消费 `Effect::GenerateSessionTitle` 的单元测试
- **位置**：`src/daemon/coordinator/engine/tests.rs:776-915`、`docs/feature/fix-prompt-title-and-lx-ask-scroll/task.md:117`
- **关键点**：现有单测仅直接调用 `handle_engine_event` 注入 `AppEvent::TitleGenerated`，未覆盖 `Effect::GenerateSessionTitle` 在 Daemon 引擎中被 `apply_title_effects` 消费清空的链路。
- **错误原因**：若未来有人误删 `engine.rs` 中的 `chat::apply_title_effects` 调用，现有单测无法在 `T-09` 中第一时间捕获该回退。
- **修复方案**：在 `src/daemon/coordinator/engine/tests.rs` 补充 `daemon_first_turn_commit_schedules_and_consumes_session_title_effect` 单测，验证首轮提交后 `Effect::GenerateSessionTitle` 入队并被 `chat::apply_title_effects` 消费清空、不再滞留 `state.effects`。

### P2-7：特性文档存在函数名错误与状态自相矛盾
- **位置**：
  - `docs/feature/fix-prompt-title-and-lx-ask-scroll/task.md:91`（写成了 `handle_app_event`，实际为 `handle_engine_event`）
  - `docs/feature/fix-prompt-title-and-lx-ask-scroll/design.md:768-769`（仍写「尚未执行（等待用户审核确认）」，与顶部状态「已完成」矛盾）
  - `docs/feature/fix-prompt-title-and-lx-ask-scroll/design.md:335`（示例仍含已移除的不可达分支 `_ => {}`）
- **错误原因**：实施过程中未同步回刷文档正文细节与行号。
- **修复方案**：同步修正 `design.md` 与 `task.md` 中的符号名、状态节与代码片段。

---

## P3（低危级：一致性、防御性细节与测试增强）

### P3-1：`notify_session_title_updated` 锁处理与 `coordinator.rs` 主流风格不一致
- **位置**：`src/daemon/coordinator.rs:676`
- **关键点**：使用 `if let Ok(mut st) = self.inner.state.lock()`，若锁 poisoned 会跳过 `live.title` 更新却继续广播事件。
- **修复方案**：随 P2-5 一起改为 `let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());`（同时统一 `rename_session`）。

### P3-2：`prompt_title_request_counter` 回绕到 `0` 会命中哨兵值
- **位置**：`src/app/update/chat/title.rs:237-240`
- **关键点**：`on_prompt_block_title_generated` 将 `request_id == 0` 视作哨兵值跳过 `pending_prompt_titles.remove`。
- **修复方案**：自增时跳过 `0`（`wrapping_add(1)` 为 `0` 时置为 `1`）。

### P3-3：`execute_title_stream` 日志 `raw_preview` 未过滤非 `\n`/`\r` 的控制字符
- **位置**：`src/event/chat/title.rs:338-342`
- **关键点**：`\x1b`、`\0`、`\t` 等控制字符可能原样进入单行 `WARN` 日志。
- **修复方案**：将 `matches!(ch, '\n' | '\r')` 放宽为 `ch.is_control()`。

### P3-4：繁体拒答动词与 `preserved_original` 比较口径微调
- **位置**：`src/chat/title.rs:434-441`、`src/app/update/chat/title.rs:193`
- **关键点**：`has_cjk_cannot` 缺少繁体 `"無法提煉"`/`"無法總結"`/`"無法概括"`；`flush_prompt_title_action` 比较 `PROMPT_TITLE_GENERATING` 未 `.trim()`。
- **修复方案**：补齐繁体动词并对 `preserved_original` 做 `.trim()` 比较。

### P3-5：`src/ui/main_content/lx.rs:384` 中 `ask_wheel_zone` 文档注释过期
- **位置**：`src/ui/main_content/lx.rs:384`
- **关键点**：外层转发函数仍写「事件层据此决定是否吞掉」，与 `ask.rs:548-549` 已更新的注释不一致。
- **修复方案**：同步更新 `ask_wheel_zone` 注释。

### P3-6：Work Package B 单测断言与边界覆盖可进一步加固
- **位置**：`src/event/tests/lx_ask_task.rs:1495-1780`
- **关键点**：
  1. 测试 1 断言的是 `ask.list_scroll`（仅布局同步时更新）而非滚轮直接修改的 `ask.viewport()`，且未显式断言 `ScrollUp` 后 `!lx.chat.follow_bottom`；
  2. 测试 2 仅测了左边距，可顺带补充右边距、空历史 `ask` 打开（`history_wheel_region == None`）不穿透隐藏输入框，以及鼠标直接落在 `approval_lay.rect` 内被吞掉的断言。
- **修复方案**：在 `src/event/tests/lx_ask_task.rs` 中补强上述断言。

---

## 修复跟踪清单

- [x] P2-1：同页多块并发 `/title` 避免提前落库占位符（`src/app/update/chat/title.rs` + 单测）
- [x] P2-2：`execute_title_stream` 严格按 8 KiB UTF-8 边界截断 `raw_text`（`src/chat/title.rs`, `src/event/chat/title.rs`）
- [x] P2-3：`EN_LEAD_INS` 词边界/整段匹配防误杀（`src/chat/title.rs` + 单测）
- [x] P2-4：无标点拒答、常见主谓拒答与 `—`/`–` 分隔拒答拦截（`src/chat/title.rs` + 单测）
- [x] P2-5 + P3-1：Daemon `notify_session_title_updated` 与 `rename_session` 持锁防 TOCTOU + 统一毒锁恢复（`src/daemon/coordinator.rs` + 单测）
- [x] P2-6：补充 Daemon `apply_title_effects` 消费 `Effect::GenerateSessionTitle` 单元测试（`src/daemon/coordinator/engine/tests.rs`）
- [x] P2-7：更新 `design.md` 与 `task.md` 消除符号名/状态矛盾
- [x] P3-2：`prompt_title_request_counter` 跳过哨兵 `0`（`src/app/update/chat/title.rs`）
- [x] P3-3：`raw_preview` 过滤全部 `ch.is_control()`（`src/event/chat/title.rs`）
- [x] P3-4：补齐繁体 `has_cjk_cannot` 与 `preserved_original` `.trim()`（`src/chat/title.rs`, `src/app/update/chat/title.rs`）
- [x] P3-5：同步更新 `src/ui/main_content/lx.rs:384` 注释
- [x] P3-6：加固 `src/event/tests/lx_ask_task.rs` 断言与边界覆盖
