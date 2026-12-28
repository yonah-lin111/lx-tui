# 任务清单：修复 Prompt `/title` 生成失败链路、`lx` `ask` 面板滚轮与 Daemon 自动生成会话标题

- 状态：**已完成并合并至 `dev`（工作包 A、B、C 与 Review P2/P3 修复全部通过定向单测、fmt 与 clippy）**
- 对应设计文档：[`design.md`](./design.md)
- 基线：`dev` @ `40aebf80`
- 勾选口径：`[x]` 仅表示已实际完成并核验的事项；`[ ]` 表示待审批后实施的计划项。

---

## 0. 审核门槛（Approval Gate）

- [x] 通过 `codegraph` 与 `codebase-memory-mcp` 核查索引状态、覆盖度及核心调用图。
- [x] 并行派发 3 个只读 `explore` 子代理完成 `/title`、`lx` 滚轮路由与 `docs/feature/` 规范调研。
- [x] 只读核查 `~/.lx-t-dev/logs/lx-tui.log.2026-12-22..28` 与 `usage_log` 运行时证据（证实 `kind="title"` 为 0 与 `aishenji` HTTP 400 / `deepseek` 解析黑盒）。
- [x] 完成 Grill Me 四轮逐项边界确认（Q1 选 A `ask` 面板；Q2 锁定空块→同块填正文→`/title` 复现步骤；Q3 选 C 一次性闭环修复；Q4 确认合入 Daemon 自动生成会话标题修复）。
- [x] 编写详细 [`design.md`](./design.md) 与 [`task.md`](./task.md)。
- [x] **等待用户审核确认本方案（批准前不得改动任何 `src/` 或测试代码）**。

---

## 1. 执行规则

1. **先补复现/先红测试，再改生产代码**（遵循 `docs/standards/code-writing-standards.md`）。
2. **外部测试文件硬约束**：新增单元测试必须落在既有外部测试文件中，严禁在实现文件内联 `#[test]`：
   - `src/chat/title/tests.rs`
   - `src/app/update/chat/title/tests.rs`
   - `src/event/chat/title/tests.rs`
   - `src/event/tests/lx_ask_task.rs`
   - `src/daemon/coordinator/tests.rs`
   - `src/daemon/coordinator/engine/tests.rs`
3. **定向校验优先**：命令优先使用 `rtk` 封装，先跑受影响单测与 clippy/fmt，零命中测试不算通过。
4. **不修改 Git 状态**：未经用户明确授权不执行 `git commit` / `git checkout` / `git reset` 等写操作。

---

## 2. 工作包 A：Prompt `/title` 生成失败链路修复

### A1. 先补复现测试（Red）

- [x] **A1.1 (`src/chat/title/tests.rs`)**：补充以下单元测试：
  - `title_prompts_avoid_refuse_keywords_and_stay_ascii`：断言 `TITLE_SYSTEM_PROMPT` 与 `title_instructions_for` 全 6 个语言分支均不含 `refuse`（大小写不敏感）且保持纯 ASCII。
  - `parse_generated_title_keeps_bugfix_titles_mentioning_title_failure_after_punctuation`：断言 `"修复 /title：无法生成标题问题"`、`"修复空模板块，无法生成标题"`、`"Fix /title: cannot generate title"`、`"Title: Fix /title: cannot generate title"`、`"Prompt /title：无法生成标题与滚动修复"` 均不被 `is_refusal_title` 误杀；同时断言 `"抱歉，无法生成标题"`、`"Sorry, cannot generate a title"`、`"当前输入为空，无法生成标题"`、`"Title: 无法生成标题"`、`"无法生成任务标题：输入不是任务描述"` 仍被正确拒收。
- [x] **A1.2 (`src/app/update/chat/title/tests.rs`)**：补充以下单元测试：
  - `empty_builtin_template_then_filled_block_generates_title_cleanly`：端到端模拟「插入内置空模板块 → `/title` 弹 `Template block is empty` → 同块填入正文 → 再次 `/title` → 产生 `Effect::GeneratePromptBlockTitle` → 回调写入标题」。
  - `pending_prompt_title_pauses_autosave_until_completion`：对已保存条目（`PromptEditing::Item`）触发 `/title` 后，超过 `PROMPT_AUTOSAVE_DELAY`（800ms）调用 `update::tick` / `update::next_deadline` 断言不会发出 `Effect::SavePromptContent`（`Generating title...` 不落库）；回调完成后一次性提交最终标题；并覆盖生成中途用户手动改写标题导致 `applied == false` 后，通过 `update::tick` 重新起表并在静置 800ms 后自动保存。
  - `stale_generating_placeholder_rolls_back_to_empty_title_on_failure`：覆盖① 正文残留 `{title: Generating title...}` 且 `pending_prompt_titles` 为空时，再次 `/title` 在无模型早退 / 后台失败回调下均回滚为 `{title: }` 且弹对应 Warning Toast；② 已有在途请求（`original_title = Some("Old")`）时第二次 `/title` 触发无模型早退，断言移除旧请求并正确回滚为 `{title: Old}`（不误抹为空）。

### A2. 生产代码修复

- [x] **A2.1 (`src/chat/title.rs`)**：
  - 改写 `TITLE_SYSTEM_PROMPT` 与 `title_instructions_for` 全 6 个语言分支，移除 `Never refuse` / `NEVER refuse`，改用中性、低风控触发概率的英文指令。
  - 重构 `is_refusal_title`：拆出 `is_refusal_lead_in`、`segment_matches_cjk_refusal`、`segment_matches_en_refusal`，首句严格拦截拒答，后续分句仅在首句属于道歉/元提示/空输入引导语时拦截。
- [x] **A2.2 (`src/event/chat/title.rs`)**：
  - `execute_title_stream` 中将超时与 `outcome.stop != StopReason::Complete` 升级为 `tracing::warn!(target: "lx::agent::title", ...)`。
  - 统计 `PartKind::Reasoning` delta 数量；当 `parse_generated_title(&raw_text)` 返回 `None` 时输出单行脱换行截断的 `raw_preview`（最多 120 字符）与 `raw_bytes` / `reasoning_deltas` 的 `tracing::warn!` 日志。
- [x] **A2.3 (`src/app/update/chat/title.rs`, `src/app/update/chat/mod.rs`, `src/app/update/interaction.rs`)**：
  - 新增 `sanitize_rollback_title` 与 `has_pending_prompt_title_on_displayed_page`。
  - 在 `flush_prompt_title_action` 中先解析目标并作废/继承同块在途 `pending_prompt_titles` 的 `preserved_original`，再经 `sanitize_rollback_title` 归一化，随后处理无模型 / 空 prompt 早退回滚与正常入队（既保留在途原标题，又清除真正残留的 `Generating title...`）。
  - 在 `on_prompt_block_title_generated` 中应用同样归一化规则；当 `is_displayed_page && !applied` 时调用 `state.prompt.reset_autosave_watch()` 以便 `update::tick` 立即按新 `revision` 重新起表。
  - 在 `src/app/update/chat/mod.rs` 导出 `has_pending_prompt_title_on_displayed_page`。
  - 在 `src/app/update/interaction.rs` 的 `tick_prompt_autosave` 与 `next_deadline` 中接入 `!super::chat::has_pending_prompt_title_on_displayed_page(state)`。

---

## 3. 工作包 B：`lx` `ask` 面板打开后消息列表鼠标滚动修复

### B1. 先补复现测试（Red）

- [x] **B1.1 (`src/event/tests/lx_ask_task.rs`)**：补充以下单元测试：
  - `ask_panel_allows_mouse_wheel_scrolling_on_visible_history_above_panel`：构造带可滚动多行历史消息且打开 `ask` 面板的 `lx` 窗格，在 `history_wheel_region` 内发送 `ScrollUp` / `ScrollDown`，断言 `lx.chat.history_scroll` 正常增减且 `*dirty == true`，同时 `ask` 选中与预览滚动不受影响。
  - `ask_panel_wheel_inside_panel_scrolls_ask_and_margin_does_not_scroll_hidden_input`：同一场景下验证：① 鼠标在 `ask` 内部滚轮仅滚动 `ask`、不滚动历史；② 鼠标在左右边距（非 `history_wheel_region`、非 `ask` 内）滚轮时，被隐藏的主输入框 `lx.scroll()` 与历史均保持不变；③ `approval` 与 `ask` 同时打开时，鼠标落在被压制的 `ask` 区域不滚动 `ask` 也不滚动隐藏输入框，落在 `approval` 上方历史区仍可正常滚动历史。

### B2. 生产代码修复

- [x] **B2.1 (`src/event/mouse/wheel.rs`)**：
  - 将 `handle_lx_pane_wheel` 第 `897-903` 行的 `target.lx.task.is_some() || target.lx.ask.is_some()` 守卫移动到 `history_wheel_region` 滚动分支之后、`update::scroll_lx_input` 之前，并补充清晰中文注释。
- [x] **B2.2 (`src/ui/main_content/lx/ask.rs`)**：
  - 同步更新 `wheel_zone`（第 `548-549` 行）文档注释，避免与实际路由语义矛盾。

---

## 4. 工作包 C：Daemon 模式 `lx` 自动生成会话标题断链与广播修复

### C1. 先补复现测试（Red）

- [x] **C1.1 (`src/event/chat/title/tests.rs`)**：补充以下单元测试：
  - `handle_session_title_generated_persisted_reports_db_update_and_skips_fallback_and_manual_rename`：验证① 正常生成落库时返回 `Some(new_title)`（即使本地无匹配窗格 `changed == false` 仍返回 `Some(new_title)`）；② `title == None` 走 `initial_title` fallback 时返回 `None`；③ DB 已被手动 `/rename` 时返回 `None` 且不覆盖 DB。
- [x] **C1.2 (`src/daemon/coordinator/tests.rs`)**：补充单元测试：
  - `notify_session_title_updated_updates_live_title_and_publishes_metadata_event`：验证活跃 run 的 `live.title` 更新为新标题，总线发布 `DaemonEvent::SessionMetadataChanged { title: Some(new_title), updated_at_ms: None, .. }`。
- [x] **C1.3 (`src/daemon/coordinator/engine/tests.rs`)**：补充单元测试：
  - `daemon_title_generated_event_persists_and_broadcasts_only_when_db_matches`：验证 `handle_engine_event` 处理 `AppEvent::TitleGenerated(TitleGeneratedEvent::Session { .. })` 时，匹配初始标题则落库并广播 `SessionMetadataChanged`；若用户期间已手动重命名或生成失败（`title: None`），则不广播覆盖。
  - `daemon_first_turn_commit_schedules_and_consumes_session_title_effect`：验证首轮提交落库产生 `Effect::GenerateSessionTitle` 后由 `chat::apply_title_effects` 消费清空。

### C2. 生产代码修复

- [x] **C2.1 (`src/event/chat/title.rs`, `src/event/chat/mod.rs`)**：
  - 新增并导出 `handle_session_title_generated_persisted(...) -> (bool, Option<String>)`，保留 `handle_session_title_generated` 为薄封装。
- [x] **C2.2 (`src/daemon/coordinator.rs`)**：
  - 在 `SessionCoordinator` 新增 `notify_session_title_updated(&self, workspace: &Path, session_id: &str, title: &str)`，同步活跃 `run.live.title` 并发布 `DaemonEvent::SessionMetadataChanged`。
- [x] **C2.3 (`src/daemon/coordinator/engine.rs`)**：
  - 在 `handle_start_turn`（`chat::pump_chat_streams` 之后）与主循环 `tick.tick()`（`chat::pump_chat_streams` 之后）调用 `chat::apply_title_effects(state, ev_tx)`。
  - 在 `AppEvent::TitleGenerated` 分支改用 `handle_session_title_generated_persisted`，仅当 `persisted_title` 为 `Some(new_title)` 时调用 `coordinator.notify_session_title_updated(&workspace, &session_id, &new_title)`。

---

## 5. 验收矩阵

| 编号 | 场景 | 预期结果 | 验证方式 |
|---|---|---|---|
| `T-01` | `TITLE_SYSTEM_PROMPT` 与 6 语言 `title_instructions_for` | 纯 ASCII 英文，不含 `refuse`（忽略大小写），长度与风格约束不变 | 单测 |
| `T-02` | `parse_generated_title` 合法 bug 标题 vs 真实拒答 | 保留 `"修复 /title：无法生成标题问题"` 等；拒收 `"抱歉，无法生成标题"` / `"无法生成任务标题：..."` | 单测 |
| `T-03` | 内置空模板块 → `/title` → 同块填正文 → 再 `/title` | 首次弹 `Template block is empty`；二次发出 `Effect::GeneratePromptBlockTitle` 并成功写回标题 | 单测 |
| `T-04` | `/title` 生成超过 800ms（自动保存窗口） | 期间不发送 `Effect::SavePromptContent`；完成后一次性提交最终标题 | 单测 |
| `T-05` | 残留 `{title: Generating title...}` 重试失败 / 无模型 | 干净回滚为 `{title: }` 并弹出对应 Warning Toast，不再卡死 | 单测 |
| `T-06` | `execute_title_stream` 失败/解析 `None` | 输出包含 `kind`/`provider`/`model`/`raw_bytes`/`reasoning_deltas`/`raw_preview` 的 `WARN` 日志 | 代码审查 + 实机日志 |
| `T-07` | `lx` 打开 `ask` 面板，鼠标在上方消息列表滚轮 | `history_scroll` 正常上下滚动，`dirty = true`，`ask` 状态不变 | 单测 |
| `T-08` | `lx` 打开 `ask` 面板，鼠标在 `ask` 内 / 左右边距 / `approval` 压制区 | 面板内只滚 `ask`；边距与压制区不滚隐藏主输入框；`task` 与 `external_ask` 既有行为无回退 | 单测 |
| `T-09` | Daemon 新会话首轮提交触发 `GenerateSessionTitle` | `apply_title_effects` 消费该效应不滞留，落库成功后同步 `live.title` 并广播 `SessionMetadataChanged` | 单测 |
| `T-10` | Daemon 自动标题返回前用户已手动 `/rename` 或生成失败 | 不覆盖 DB、不广播 `SessionMetadataChanged` | 单测 |

---

## 6. 审批后的精确验证命令

实施完成后按以下顺序执行（优先 `rtk` 封装，失效时退回原命令）：

```bash
# 1. Bug 1 & Bug 3 定向单测
rtk cargo test --lib chat::title::tests
rtk cargo test --lib app::update::chat::title::tests
rtk cargo test --lib event::chat::title::tests
rtk cargo test --lib app::update::agent_title::tests::sync
rtk cargo test --lib daemon::coordinator::tests
rtk cargo test --lib daemon::coordinator::engine::tests

# 2. Bug 2 定向单测
rtk cargo test --lib event::tests::lx_ask_task
rtk cargo test --lib event::tests::prompt_editor
rtk cargo test --lib event::mouse::tests

# 3. 格式化与静态检查
rtk cargo fmt --check
rtk cargo clippy --all-targets -- -D warnings
```

### 用户实机手工验收清单（`cargo run`，注意重启后台 daemon）

1. **Bug 1（Prompt `/title`）**：
   - 在 Prompt 面板插入内置模板块（如 `/commonTemplate`）→ 不填内容执行 `/title` → 确认弹出 `Template block is empty`；
   - 在同一模板块内填入正文（可包含「修复 `/title` 无法生成标题」等字样）→ 再次执行 `/title` → 确认正常生成标题（同时验证切换 `aishenji` 与 `opencode-go` 模型不再因风控词 400 或拒答误杀失败）；
   - 如仍发生异常，查看 `~/.lx-t-dev/logs/lx-tui.log.*` 中 `lx::agent::title` 的 `WARN` 行是否清晰给出原因。
2. **Bug 2（`lx` `ask` 面板滚轮）**：
   - 在有多屏历史消息的 `lx` 会话中触发 `ask` 问答面板；
   - 鼠标移到 `ask` 上方消息列表区滚动滚轮 → 确认历史消息流畅上下滚动；
   - 鼠标移回 `ask` 选项/预览区滚动滚轮 → 确认仅滚动 `ask` 面板；
   - 鼠标移到窗格左右边距滚动滚轮 → 确认无异常穿透。
3. **Bug 3（Daemon 模式 `lx` 自动生成会话标题）**：
   - 重启旧 `lx` daemon 进程后启动新版 `cargo run`；
   - 在 `lx` 新开会话发送首轮消息 → 观察日志出现 `role=daemon ... kind="title"` 请求且 `reason="complete"`；
   - 打开 `/resume` 列表与会话标题显示 → 确认自动替换为生成的简洁标题；
   - 另开新会话发送首轮消息后立即手动 `/rename` → 确认后台自动标题返回后不会覆盖手动名称。
