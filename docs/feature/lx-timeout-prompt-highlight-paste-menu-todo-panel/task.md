# LX 请求超时治理、模板字段高亮、右键 Fold 菜单、Todo `@` 面板与列表排版优化：执行任务清单

> 分支 / 工作区：`feat/lx-timeout-prompt-highlight-paste-menu-todo-panel`（`.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel`；已快进合入 `dev` `01e93376`，工作树与分支已移除）
> 状态：**已合入 `dev`（fast-forward `39365485..01e93376`，2026-11-23）；全部实现、Code Review 修复与验证完成**
>
> 关联文档：
> - 设计方案：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/design.md`
> - 审查报告：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/review.md`

---

## Track A：LLM 请求超时、重试与 Codex 风格重连 UI

### A1. 重试策略与响应头解析 `src/chat/client/retry.rs`
- [x] 新建 `src/chat/client/retry.rs`，对齐 Codex 预算与退避：`MAX_RETRIES = 5`、`MAX_TIMEOUT_RETRIES = 3`、`RETRY_BASE_DELAY = 200ms`、`RETRY_MAX_DELAY = 10s`、`CONNECTION_RETRY_BASE_DELAY = 2s`、`CONNECTION_RETRY_MAX_DELAY = 30s`、`RETRY_AFTER_MAX = 15min`。
- [x] 实现 `AttemptMeta { should_retry_header, retry_after, terminal_error }`、`parse_retry_after`（`retry-after-ms` / 秒数 / 纯标准库 IMF-fixdate）与 `parse_should_retry`（`x-should-retry`）。
- [x] 实现 `compute_retry_delay`：非零服务端 `Retry-After` 直接遵循（`0` 或过期回落本地退避），缺省按连接失败/常规分类执行指数退避 + SplitMix64 ±10% 抖动。
- [x] 实现 `is_transient_code`（`408 | 409 | 429 | 500 | 502..=599` 及零输出网络/超时故障，排除 `501`；同步从 `is_tools_unsupported_status` 移除 `409`）、`is_terminal_error`（配额/计费与 Codex 非可重试语义终态）、`has_produced_output`（忽略 `Usage`/`Retrying`/`Finished`）、`effective_max_attempts` 与 `needs_fresh_client`。

### A2. 连接池复用、断连自愈与分层超时 `src/chat/client/mod.rs` & `compact`
- [x] 实现 `build_http_client(pooled)` 与进程级共享 `shared_http_client()`（`connect_timeout 15s` / `tcp_keepalive 30s` / `pool_idle_timeout 90s`），断连重试自动切换无空闲池新客户端。
- [x] 解除首字节 60s 硬下限（`first_byte_timeout = idle_timeout`）；非 2xx 错误体使用 `ERROR_BODY_TIMEOUT (10s).min(idle_timeout)`；每次尝试隔离 `attempt_deltas`。
- [x] 为 `src/event/chat/compact.rs` 与 `src/cli/session/ops.rs` 增加可取消总超时守卫（`tokio::pin!` + `tokio::select!` 先发 `cancel` 再宽限等待收尾落盘）。

### A3. Codex 同款 `Reconnecting... k/N` UI 状态链路
- [x] `src/chat/events.rs` 新增 `ChatDelta::Retrying { attempt, max_attempts, code, delay_ms }`（仅推送 `on_delta`、不写入 `StreamOutcome.deltas`）。
- [x] `LxChat` 新增 `retry: Option<RetryStatus>`，主聊天、子 Agent 与 BTW 共用；在真实内容、`Usage`、响应结束、会话重置与流终态时自动清空；拆分 `src/app/update/chat/subagent_page.rs` 满足单文件 ≤ 1000 行。
- [x] `src/ui/text/chat.rs` 与 `src/ui/main_content/lx/chat_bar.rs` 渲染 `Reconnecting... k/N` / `Server is busy, reconnecting k/N`（≥ 2s 带 `({secs}s)`），并处理与 `↓ jump to bottom` 的宽度避让；`src/detect/mod.rs` 识别抗截断前缀。
- [x] 补全 `chat::client::tests::retry`、`chat::transport::tools::tests`、`app::update::chat::tests::retry`、`ui::text::chat::activity_tests`、`ui::main_content::lx::chat_bar::tests::label`、`detect::tests`。

---

## Track B：Prompt 模板块（`&&&` / `+++`）预设 `- <Field>:` 字段高亮

- [x] `src/ui/markdown.rs`：新增 `TemplateFieldKind`（8 个预设字段）与 `TokenKind::TemplateField(TemplateFieldKind)`；`ScanState` 复用 `markdown::fence_delimiter` 兼容 ```` ``` ```` 与 `~~~` 围栏；在 `BlockRole::Middle` 任意缩进 `- <Field>:`（含半角 `:` / 全角 `：`）高亮前缀 `- ` 与字段名，冒号后继续 `scan_inline`。
- [x] `src/ui/style.rs` & `src/ui/right_panel/prompt/mod.rs`：`style::template_field(kind)` 分配 8 个高对比非加粗 `Color::Indexed` 色相，统一经 `token_style` 映射。
- [x] 补全 `src/ui/markdown/tests.rs`、`src/ui/style/tests.rs`（含 9 项保留语义色防撞色守卫）与 `src/ui/right_panel/prompt/tests.rs`。

---

## Track C：Prompt 与 `lx` 输入框 `Fold`/`Folded` 右键菜单与嵌套 `lx` 透传

- [x] `src/app/overlay.rs`、`src/ui/text/workspace.rs`、`src/ui/overlay/menu.rs`：新增 4 个 `OverlayTarget` 与 4 个 `MenuCommand`（`Fold` → `Fold as text`/`code`/`log`、`Folded` → `Remove tag`，单步可撤销）。
- [x] `src/app/paste/folded.rs`、`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs`：实现 `can_wrap_range` / `wrap_range_as_pasted` / `unwrap_paste_at`，使用 `trimmed_subrange` 保留外侧空格与换行、`range_touches_fence` 检查全区间围栏、`ExpandedPastes::insert_and_shift` / `remove_and_shift` 维护展开序号，修正软折行尾空白与左侧留白选区命中。
- [x] `src/app/update/menu.rs`、`src/app/update/menu/paste.rs`、`src/event/overlay.rs`：完成 Prompt 与 `lx`（含 `standalone_lx` 与 BTW/Agents 追问框）右键语境分流与菜单激活。
- [x] `src/event/standalone.rs`、`src/terminal/mod.rs`、`src/event/mouse/press/lx.rs`、`src/app/update/pane/runtime.rs`：实现 `OSC 777;lx-rc` 嵌套 `lx` 右键区域上报、外层透传与进程退出清理。
- [x] 补全 `app::prompt::tests::paste_folded`、`app::state::lx::tests::paste_folded`、`event::tests::paste_menu`、`event::standalone::tests`、`terminal::tests`、`ui::overlay::tests`。

---

## Track D：Todo `@` 命令面板样式与交互对齐 Prompt `@` 面板

- [x] `src/ui/widgets/command_panel.rs` & `items.rs`：为 `CommandItem::Stacked` 增加右对齐 `tag` 与 `placeholder` 置灰支持。
- [x] `src/app/state/todo/{mod,type_panel}.rs` & `src/app/update/todo/{mod,key}.rs`：新增 `TodoTypeTab::{All, BuiltIn, Custom}`、分离 `anchor`/`viewport`、`←`/`→` 切 Tab 与非 `Esc` 操作自动 `scroll_to_edit()`。
- [x] `src/ui/right_panel/todo/type_panel.rs` & `src/event/mouse/{press,wheel}.rs`：全量迁至 `command_panel`、双侧最大可用空间判定 `roomy` 翻转、安全钳制 `max_height` 与 Tab/行点击及滚轮接线。
- [x] 补全 `ui::widgets::command_panel::tests`、`ui::right_panel::todo::tests::type_panel`、`app::update::todo::tests::type_panel`、`event::mouse::tests::type_panel`。

---

## Track E：Prompt 与 `lx` 输入框列表排版可读性优化

- [x] 新建共享引擎 `src/app/prompt/wrap.rs` 与独立测试 `src/app/prompt/wrap/tests.rs`：实现列表悬挂缩进（`MIN_CONT_WIDTH = 4` 窄窗降级）、ASCII 词边界软折（零字节丢失）、`fence_lines`、`range_touches_fence` 与 `trimmed_subrange`；根据用户实测移除虚拟项间空行。
- [x] Prompt（`prompt.rs`/`viewport.rs`/`navigation.rs`/`folded.rs`/`ui/right_panel/prompt/mod.rs`）与 `lx`（`lx.rs`/`edit.rs`/`selection.rs`/`folded.rs`/`ui/main_content/lx/input.rs`）全链路接入 `hang` 与软折行导航边界回退。
- [x] 补全 `app::prompt::tests::list_wrap`、`app::state::lx::tests`、`ui::right_panel::prompt::tests`、`ui::main_content::lx::input::tests`。

---

## Track R：Code Review 审查与 P0–P3 修复验收

- [x] 完成 Track A–E 全量对抗性代码审查并编写 `docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/review.md`（按 P0–P3 归档 20 项，含关键点与错误原因）。
- [x] 修复 **P0（2/2）**：软折短行上下移动/选区越界回退（P0-1）；`wrap_range_as_pasted` 裁剪子区间保留外侧空白与换行（P0-2）。
- [x] 修复 **P1（8/8）**：`409`/`501` 分类与重试冲突（P1-1）；混合失败重试计数单调与有效上限（P1-2）；TUI/CLI `compact` 优雅取消总超时（P1-3）；`Usage` 与 `has_produced_output` / `clear_retry` 一致性（P1-4）；`ExpandedPastes::insert_and_shift`（P1-5）；全区间围栏检查（P1-6）；软折行尾空白与左留白选区命中（P1-7）；Todo 面板 `below_chrome` 翻转修复（P1-8）。
- [x] 处理 **P2（5/6 修复 + 1 项契约复核）**：`Retry-After: 0` 回退本地退避（P2-1）；收窄 `is_terminal_error`（P2-2）；窄屏 `detect` 前缀与 `chat_bar` 避让 `↓ jump to bottom`（P2-3）；`standalone` 同步时机与退出清理（P2-4）；Todo `max_height` 上限钳制（P2-5）；`Prompt` 跨块导航保持既有正文列契约（P2-6）。
- [x] 修复 **P3（4/4）**：统一 `fence_delimiter`（P3-1）；补全色板保留色守卫（P3-2）；Todo 隐藏态滚回与 `Stacked` `placeholder` 置灰（P3-3）；拆出 `wrap/tests.rs`、补全 BTW/`task_loading` 测试并同步 `design.md`/`task.md`/`review.md`（P3-4）。

---

## 最终统一验收

- [x] 生产代码零 `unwrap()` / `expect()` / `println!` / 中文 UI 文案泄漏；全部生产文件 `<= 996` 行，测试文件 `<= 1068` 行。
- [x] `cargo fmt --check` 通过。
- [x] `cargo clippy --all-targets -- -D warnings` 通过（0 errors）。
- [x] 全部受影响模块单元测试通过（**1943 passed, 0 failed**）。
- [x] CLI 新建 Session 实测通过（`sess-18ea8dd85004ace0-0`，多轮续跑与落库核验通过）。
- [x] 用户确认后已快进合入 `dev`（`39365485..01e93376`，2026-11-23），合并后 `cargo fmt` / `cargo clippy` / 1943 条受影响单测复验通过。
- [x] `.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel` 工作树、`feat/lx-timeout-prompt-highlight-paste-menu-todo-panel` 分支与隔离开发库已清理。
