# Right Panel Preview (`grill-me`) 与全局 BTW 实施任务清单

- **状态**：待审核（需用户确认 `design.md` 与 `task.md` 后开始实施）
- **关联设计**：[`design.md`](./design.md)
- **项目硬约束**：
  - 生产代码严禁 `unwrap()` / `expect()` / `println!` / `eprintln!`；
  - 单文件严格控制在 `< 1000` 行，单元测试分离到 `tests.rs`；
  - TUI 用户可见文案与工具 Schema/描述一律英文，集中收敛至 `src/ui/text/`；
  - `ui/` 层严禁修改状态或执行 IO；浮层清底统一用 `ui/widgets/clear.rs`。

---

## Phase 1：SQLite Schema v51 迁移与持久层

**目标**：建立 `agent_preview_item` 持久化表与外部 Agent BTW 持久化支撑，并完成启动恢复逻辑。

- **目标文件**：
  - 修改 `src/db/mod.rs`
  - 修改 `src/db/migration/schema/recent.rs`、`src/db/migration/mod.rs`
  - 新建 `src/db/preview.rs`（及 `src/db/preview/tests.rs`）
  - 修改 `src/db/external_agents.rs`
  - 修改 `src/db/chat/btw.rs`（或新建外部 BTW 持久化子模块）
- **关键改动**：
  - [x] 在 `src/db/mod.rs` 将 `SCHEMA_VERSION` 从 `50` 推进至 `51`，注册 `pub mod preview;` 并新增 `DbError::PreviewAlreadyLocked`。
  - [x] 在 `MIGRATION_V51` 创建 `agent_preview_item` 表及索引 `idx_agent_preview_session_order`。
  - [x] 核实 `agent_btw_thread` 外键约束：无外键阻塞则新增 `target_kind` / `target_session_id` / `workspace_key` / `context_origin` 列及索引；若存在 `chat_session` 外键则新建 `external_btw_thread` 表，避免整表重建。
  - [x] 实现 `db::preview::{insert_pending, lock_submitted, mark_cancelled, list_by_session, recover_stale_pending}`，其中 `lock_submitted` 必须带 `WHERE call_id = ? AND status = 'pending'` 防重入锁死。
  - [x] 在 `src/db/external_agents.rs` 新增 `read_opencode_messages_at` 与 `read_antigravity_summary_at` 只读查询（强制 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` + `200ms` 超时）。
- **单测与验收**：
  - [x] 覆盖 v50 → v51 升级、`lock_submitted` 二次调用拒绝、`recover_stale_pending` 批量转 `cancelled`。
  - 验收命令：`rtk cargo test db::preview`、`rtk cargo test db::migration`

---

## Phase 2：`preview` 工具协议与 `agent_loop` 挂起机制

**目标**：新增可扩展格式的 `preview` 内置工具（首期 `grill_me`），实现 `agent_loop` 的 `oneshot` 挂起与回执。

- **目标文件**：
  - 新建 `src/chat/tools/preview.rs`（及 `src/chat/tools/preview/tests.rs`）
  - 修改 `src/chat/tools/mod.rs`、`src/chat/tools/schema.rs`
  - 修改 `src/chat/agent/mod.rs`
  - 修改 `src/chat/agent_loop/mod.rs`
- **关键改动**：
  - [x] 实现 `PreviewPayload::GrillMe(GrillMeRoundPayload)`、`GrillMeQuestion`、`GrillMeAnswer`、`PreviewSubmission` 及所有上限常量。
  - [x] 实现 `parse_preview_input()`（校验 `format`、`questions` 数量 `1..=12`、题号唯一性、各字段长度上限）与 `format_submission_result()`。
  - [x] 在 `src/chat/tools/schema.rs` 将 `TOOLS` 扩展为 20 项，注册 `preview` 英文描述与严格 `additionalProperties: false` JSON Schema。
  - [x] 在 `src/chat/agent/mod.rs` 将 `"preview"` 加入 `MAIN_TOOLS` 与 `HYBRID_MAIN_TOOLS`（确认 `EXEC_MAIN_TOOLS` / `BTW_TOOLS` / subagent 均不包含）。
  - [x] 在 `src/chat/agent_loop/mod.rs` 新增 `AgentHostRequest::PreviewPrompt`、`AgentHost::preview_prompt()`，在 `run_agent_turn` 拦截 `"preview"` 并经 `recv_or_cancel` 挂起等待结果。
- **单测与验收**：
  - [x] 覆盖 `parse_preview_input` 合法与非法边界、Schema 常量一致性、`ToolSurface::names()` 白名单回归。
  - 验收命令：`rtk cargo test chat::tools::preview`、`rtk cargo test chat::agent`

---

## Phase 3：全局 `Btw` 外部 Agent 原生会话只读解析与上下文构建

**目标**：实现 `Claude` / `Codex` / `OpenCode` / `Antigravity` 的原生会话读取、终端缓冲降级与 `<external-agent-context>` 动态预算裁剪。

- **目标文件**：
  - 新建 `src/chat/btw/external_reader.rs`（及 `src/chat/btw/external_reader/tests.rs`）
  - 修改 `src/chat/btw/mod.rs`、`src/chat/btw/reference.rs`
- **关键改动**：
  - [x] 实现 `ContextOrigin`（`Native | Terminal | Workspace`）、`ExternalMessageEntry`、`ExternalAgentContext`。
  - [x] 实现 Claude `~/.claude/projects/<enc>/<sid>.jsonl` 尾部 `2 MiB` 只读解析器（提取 user/assistant 文本与 tool_use 摘要）。
  - [x] 实现 Codex `~/.codex/sessions/**/rollout-*.jsonl` 尾部只读解析器。
  - [x] 接入 OpenCode（`db::external_agents::read_opencode_messages_at`）与 Antigravity（SQLite + `history.jsonl`）只读解析器。
  - [x] 实现降级链：原生为空/不可读 → 截取 `Pane.terminal` 去 ANSI 尾部 200 行（`ContextOrigin::Terminal`）→ 工作区降级（`ContextOrigin::Workspace`）。
  - [x] 在 `src/chat/btw/reference.rs` 实现 `build_external_reference()`，复用动态预算与两级降级算法及 `neutralize_btw_wrapper_tags()` 防注入转义。
- **单测与验收**：
  - [x] 使用临时目录 fixture 覆盖 4 种外部 Agent 原生读取、超预算两级裁剪、文件缺失降级到 `Terminal`/`Workspace`。
  - 验收命令：`rtk cargo test chat::btw`

---

## Phase 4：状态层、Effect 与纯状态机（`app/`）

**目标**：扩展 `RightTab` / `FocusedContainer`，建立 `LxPreviewState` 与 `RightBtwState` 及全部纯更新逻辑。

- **目标文件**：
  - 修改 `src/app/state/interaction.rs`、`src/app/state.rs`、`src/app/state/lx.rs`、`src/app/effects.rs`
  - 新建 `src/app/state/lx/preview.rs`
  - 新建 `src/app/state/right_btw.rs`
  - 修改 `src/app/update/right_panel.rs`
  - 新建 `src/app/update/preview.rs`（及 `src/app/update/preview/tests.rs`）
  - 新建 `src/app/update/right_btw.rs`（及 `src/app/update/right_btw/tests.rs`）
- **关键改动**：
  - [x] `RightTab` 新增 `Preview`、`Btw`；`FocusedContainer` 新增 `Preview`、`Btw`；同步补齐全仓 exhaustive `match`。
  - [x] 实现 `LxPreviewState`：支持多轮时间线（历史默认折叠、当前 Pending 展开）、聚焦题切换、`Accept Rec`、`Accept All`、输入编辑、`Submit` 校验与 `lock_submitted()` 永久只读锁定。
  - [x] 强制不变量：对 `Submitted` / `Cancelled` 轮次的任何修改调用必须直接返回 `false`。
  - [x] 实现 `RightBtwState` 与目标解析 `resolve_target(state)`（自动跟随 `active_pane()` 或 `[Pin]` 锁定，`Lx` 窗格与 `pane.lx.btw` 共享线程，`Chat`/`List` 模式切换）。
  - [x] 在 `app/effects.rs` 新增 `Effect::SubmitPreview`、`CancelPreview`、`LoadPreview`、`SendGlobalBtw`、`LoadGlobalBtw`。
- **单测与验收**：
  - [x] 覆盖 `Preview` 全状态流转与锁定只读不变量、`RightBtw` 切窗格跟随与 `[Pin]` 行为、`select_right_tab` 焦点同步。
  - 验收命令：`rtk cargo test app::update::preview`、`rtk cargo test app::update::right_btw`

---

## Phase 5：Event Loop 接线、后台调度与 Daemon 兼容

**目标**：把 `Preview` 挂起/唤醒与全局 `Btw` 异步执行接入主事件循环、启动恢复及 Daemon 协调器。

- **目标文件**：
  - 新建 `src/event/chat/preview.rs`
  - 新建 `src/event/chat/right_btw.rs`
  - 修改 `src/event/chat/host.rs`、`src/event/app_event.rs`、`src/event/dispatch.rs`
  - 修改 `src/event/mod.rs`、`src/event/standalone.rs`、`src/event/cleanup.rs`
  - 修改 `src/daemon/coordinator/engine.rs`
- **关键改动**：
  - [x] `event/chat/preview.rs` 维护 `streams.previews: HashMap<String, PendingPreview>`，处理 `request`（落库 + 推入 `pane.lx.preview`）、`submit`（原子锁库 + 锁定状态 + 唤醒 `oneshot`）、`cancel`（标取消 + 唤醒 `HostError::Cancelled`）。
  - [x] 在 `event/cleanup.rs` 及会话切换/关闭窗格路径清理未提交的 `PendingPreview`，防止悬空挂起。
  - [x] 在启动恢复路径调用 `db::preview::recover_stale_pending()`。
  - [x] `event/chat/right_btw.rs` 在 `spawn_blocking` 中调用 `external_reader` 构造上下文，并复用 `ToolSurface::Btw` 执行流式问答，增量回投 `AppEvent::RightBtw`。
  - [x] Daemon `engine.rs` 桥接 `AgentHostRequest::PreviewPrompt` 与回复通道。
- **单测与验收**：
  - [x] 覆盖 `Preview` 请求→提交→唤醒闭环、窗格关闭自动取消、全局 `Btw` 对外部 Agent 的异步上下文组装。
  - 验收命令：`rtk cargo test event::chat`

---

## Phase 6：UI 渲染与全英文文案（`TopBar-1` + `Preview-A` + `Btw-1`）

**目标**：实现右栏 6-Tab 顶边框、`Preview-A` 折叠时间线 + 当前轮次卡片流、`Btw-1` 目标胶囊 + Chat-First 界面及主窗格工具卡片状态展示。

- **目标文件**：
  - 修改 `src/ui/text/workspace.rs`、`src/ui/text/mod.rs`
  - 新建 `src/ui/text/preview.rs`；修改 `src/ui/text/btw.rs`
  - 修改 `src/ui/right_panel/mod.rs`（及 `src/ui/right_panel/tests.rs`）
  - 新建 `src/ui/right_panel/preview.rs`、`src/ui/right_panel/preview/layout.rs`（及 `tests.rs`）
  - 新建 `src/ui/right_panel/btw.rs`（及 `tests.rs`）
  - 修改 `src/ui/main_content/lx/history/tool/`（`preview` 工具卡片渲染）
- **关键改动**：
  - [x] `TopBar-1`：更新 `tab_rects` / `paint_tabs` 为 `[Prompt, Docs, Todo, Preview, Btw, Web]`，尾部按序丢弃；待作答时为 `Preview` 绘制琥珀 `?`（`Indexed 166`）并精确计入宽度。
  - [x] `Preview-A`：绘制会话头、历史轮次折叠/展开只读视图（`markdown_render` H1 Crisp Slate）、当前轮次 `Q1..Qn` 卡片流、当前题内联暗底输入框 + 硬件光标、底栏 `[Accept All] [Submit Round] [Cancel]` 与无轨道 `▐` 滚动条；非 `lx` 窗格与空会话渲染全英文空态。
  - [x] `Btw-1`：绘制顶部目标胶囊（`Target: <agent> · <sid> [Native/Term/Workspace] [Pin] [List]`）、Chat-First 对话流（复用 lx 步骤标记）、底部上下文同步状态行与输入框 + 硬件光标；实现 `[List]` 历史线程列表视图。
  - [x] 主窗格 `preview` 工具卡片展示 `Waiting in Preview` / `Submitted (N/N)` / `Cancelled`，暴露点击命中矩形。
- **单测与验收**：
  - [x] 覆盖 6-Tab 排布与窄宽降级、琥珀 `?` 宽度与绘制、`Preview-A` 折叠/展开/只读无光标、`Btw-1` 来源徽标与未聚焦无光标。
  - 验收命令：`rtk cargo test ui::right_panel`

---

## Phase 7：键盘与鼠标全链路路由（`input/` & `event/mouse/`）

**目标**：打通 `Preview` 与 `Btw` 的键盘快捷键、鼠标点击、滚轮滚动、拖拽复制与主窗格工具卡片一键跳转。

- **目标文件**：
  - 修改 `src/input/mod.rs`
  - 修改 `src/event/input.rs`
  - 修改 `src/event/mouse/press.rs`、`src/event/mouse/wheel.rs`、`src/event/mouse/hit.rs`、`src/event/mouse/motion.rs`
- **关键改动**：
  - [ ] `input/mod.rs` 新增 `Routed::Preview(PreviewKey)` 与 `Routed::RightBtw(RightBtwKey)`，未映射键在聚焦时吞掉、严禁泄漏到后台 PTY。
  - [ ] `Preview` 鼠标点击：折叠/展开历史轮次、点击题卡切聚焦题、点击 `[Y] Accept Rec` / `[Accept All]` / `[Submit Round]` / `[Cancel]`、点选可选方案胶囊。
  - [ ] `Btw` 鼠标点击：点击 `[Pin]`、`[List]`/`[Back]`、历史列表项选中、输入框定位。
  - [ ] 滚轮滚动路由支持 `RightTab::Preview` 与 `RightTab::Btw`。
  - [ ] 主窗格点击 `preview` 工具卡片：若右栏折叠则展开，切换到 `RightTab::Preview` 并聚焦该轮次。
- **单测与验收**：
  - [ ] 覆盖键鼠命中与焦点切换回归用例。
  - 验收命令：`rtk cargo test input`、`rtk cargo test event::tests`

---

## Phase 8：全量验证、规范核对与收尾

**目标**：确认无编译告警、无规范违背、无既有测试回归。

- **关键改动**：
  - [ ] 检查全部新增/修改文件行数 `< 1000` 行，生产代码零 `unwrap()`/`expect()`/`println!`，TUI 零中文文案泄漏。
  - [ ] 视需要同步更新 `docs/standards/tui-design-requirements.md` 中关于右栏 6-Tab 顺序与降级说明。
- **验收命令**：
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo test`
