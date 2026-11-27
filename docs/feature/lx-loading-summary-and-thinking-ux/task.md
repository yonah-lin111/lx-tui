# lx Loading 栏、大折叠摘要与思考块 Markdown 隔行优化：任务清单

> 状态：**已合并至 `dev`（T1～T6 与 P0–P3 评审修复全部完成并验证）**
> 日期：2026-11-27
> 设计依据：[design.md](./design.md)

---

## 执行顺序与并行策略

三个功能域耦合度低，但需共享 `cargo test` 验收；实施阶段按如下依赖编排（待用户确认后启动）：
- **T1 → T2**：loading 状态机（`app/`）→ loading 渲染与 3/4 宽度上限（`ui/chat_bar.rs`）
- **T3**（独立）：大折叠 3 行折行排版、末尾状态保底与多行命中（`ui/history/tool_summary.rs` + `snapshot/steps.rs`）
- **T4**（独立）：思考块 Markdown 块间空行（`ui/markdown_render.rs` + `snapshot.rs`）
- **T5**：测试补全、既有测试适配与文档同步
- **T6**：全量格式化、Clippy 与测试验证

---

## T1：loading 阶段文案防抖与 token 定时采样状态机（`app/`）

- **目标文件**：
  - 新增 `src/app/state/lx/chat/loading.rs`
  - 修改 `src/app/state/lx/chat.rs`
  - 修改 `src/app/state/lx/ask.rs`（`compensate_turn_clock` 同步平移采样时间戳）
  - 修改 `src/app/update/chat/loading.rs`
  - 修改轮次/会话重置入口：`src/app/update/chat/mod.rs`、`src/app/update/chat/session.rs`、`src/app/update/chat/rewind.rs`、`src/app/update/chat/subagent.rs`、`src/app/update/chat/openclaw.rs`、`src/app/update/chat/openclaw/history.rs`、`src/app/update/chat/openclaw/rpc_results.rs`、`src/app/update/chat/openclaw/stream.rs`、`src/event/chat/steer.rs`
- **具体改动**：
  - [x] 在 `src/app/state/lx/chat/loading.rs` 定义：
    - 常量 `LOADING_LABEL_MIN_DWELL_MS = 1_500`、`LOADING_TOKEN_SAMPLE_INTERVAL_MS = 2_000`；
    - 枚举 `LoadingPhase`（`Thinking`、`SearchingWeb(Option<(String, usize)>)`、`RunningTools`、`WaitingAgents`、`RunningExternal(usize)`、`WaitingAgentsWithExternal(usize)`、`Working`）；
    - 结构体 `LoadingDisplayState`（`phase`、`phase_shown_at_ms`、`sampled_output_tokens`、`tokens_sampled_at_ms`、`tokens_anchor_ms`）及 `reset`、`update_phase`、`update_output_tokens`、`compensate_clock` 方法；
    - `LxChat::derive_loading_phase`、`LxChat::tick_loading_display`、`LxChat::reset_loading_display`。
  - [x] 在 `src/app/state/lx/chat.rs` 挂载 `mod loading; pub use loading::*;`，在 `LxChat` 新增 `pub loading_display: LoadingDisplayState`，并在 `LxChat::new` 与 `reset_session_view` 初始化/清空。
  - [x] 在 `src/app/state/lx/ask.rs` 的 `compensate_turn_clock` 同步平移 `loading_display` 的采样时间戳，确保 `ask` 暂停恢复后不触发异常采样。
  - [x] 在 `src/app/update/chat/loading.rs` 的 `advance_lx_loading` 中：
    - 活跃态且 `!paused` 时读取 `let now_ms = crate::db::now_ms();`，驱动主聊天 `tick_loading_display`（仅 `status.streaming` 时开启 token 采样）；
    - 同步驱动运行中子 agent（`run.chat`）与 BTW 线程（`thread.chat`）的 `tick_loading_display`（仅阶段防抖）；
    - 当窗格完全空闲时自动复位残留的 `loading_display`。
  - [x] 在所有轮次开始/结束/重载入口调用 `reset_loading_display()`。
- **单元测试**：
  - [x] 在 `src/app/update/chat/loading/tests.rs` 新增单测：
    - `Working -> Thinking` 开局立即切入；
    - 具体阶段间切换与闪回 `Working` 在 1500ms 内保持稳定、满 1500ms 后平滑切换；
    - token 统计在 0~1.9s 保持 `None`，满 2s 首次采样，2~3.9s 不抖动，满 4s 更新；
    - `ask` 暂停期间冻结采样且恢复后按补偿时长继续；
    - 轮次结束 / 重置后清空缓存。
- **局部验证**：
  - `cargo test app::update::chat::loading`
  - `cargo test app::state::lx::ask`

---

## T2：loading 3/4 宽度上限与只读渲染接入（`ui/chat_bar.rs`）

- **目标文件**：
  - 修改 `src/ui/main_content/lx/chat_bar.rs`
  - 修改 `src/ui/main_content/lx/chat_bar/tests.rs`
  - 修改 `src/ui/main_content/lx/chat_bar/tests/layout.rs`
  - 修改 `src/ui/main_content/lx/chat_bar/tests/task_panel.rs`
  - 修改 `src/ui/main_content/lx/tests/chat_bar_and_history.rs`
- **具体改动**：
  - [x] 新增 `loading_max_width(bar_width: u16) -> u16`（`bar_width * 3 / 4`）。
  - [x] 在 `draw_loading` 与 `draw_task_loading` 中统一应用 3/4 上限：
    `available = bar_limit.saturating_sub(x).min(loading_max_width(bar.width))`，`limit = x.saturating_add(available)`；
    确保整块 loading（动画文字 + 括号统计）永不超过容器宽度的 3/4，`draw_task_loading` 同步复用 `title_budget` 保证统计优先占位与极窄降级一致。
  - [x] `activity_label_from_chat` 保持高优直出（`Reconnecting` / `Todo`）优先于驻留状态，普通阶段读取 `chat.loading_display.phase`（`None` 时回退 `chat.derive_loading_phase(...)`），删除 `chat_bar.rs` 内重复的阶段派生代码。
  - [x] `draw` 中将 `lx.chat.stream_output_tokens()` 替换为 `lx.chat.loading_display.sampled_output_tokens`。
  - [x] 确认 `Esc 待命`、`Compacting`、`Reconnecting`、`Todo` 均不受 1.5s 驻留限制，即时显示。
- **测试更新与新增**：
  - [x] 适配 `chat_bar/tests.rs::with_stats` 及 `chat_bar/tests/layout.rs`、`tests/chat_bar_and_history.rs` 中依赖旧整行宽度或未采样 token 的断言；
  - [x] 在 `chat_bar/tests/layout.rs` 新增 3/4 宽度上限回归测试（主对话长 todo / 长 web search + 统计总宽 ≤ 3/4，且右侧 `↓ jump to bottom` 可见）；
  - [x] 在 `chat_bar/tests/task_panel.rs` 新增 BTW / Agents 面板 `draw_task_loading` 的 3/4 宽度上限测试；
  - [x] 在 `chat_bar/tests/label.rs` 新增高优态（`Reconnecting` / `Todo` / `Compacting` / `Esc`）打破普通阶段驻留的测试。
- **局部验证**：
  - `cargo test ui::main_content::lx::chat_bar`
  - `cargo test ui::main_content::lx::tests::chat_bar_and_history`

---

## T3：大折叠最多 3 行排版、末尾异常状态保底与多行命中

- **目标文件**：
  - 修改 `src/ui/main_content/lx/history/tool_summary.rs`
  - 修改 `src/ui/main_content/lx/history/snapshot/steps.rs`
  - 修改 `src/ui/main_content/lx/history/tool_summary/tests.rs`
  - 检查并更新 `src/ui/main_content/lx/history/tests/tool_summary/`
- **具体改动**：
  - [x] 在 `tool_summary.rs` 定义 `MAX_SUMMARY_LINES = 3`、`CONTINUATION_INDENT = 2` 与 `SummaryLine { indent, segments }`。
  - [x] 拆分 `build_parts` 返回 `(prefix: Segment, body: String, tail: Vec<Segment>)`（其中 `tail` 依次包含 `· N failed` / `· N interrupted` / `· N cancelled`）。
  - [x] 实现统一纯布局函数 `layout_header_lines(...) -> Vec<SummaryLine>`：
    - `width == 0` 返回空；`width <= 2` 走单行安全降级；
    - 常规宽度按词/逗号边界折行，第 1 行前缀占 2 列、第 2/3 行 2 列悬挂缩进对齐正文起点；
    - 总行数 ≤ 3 时完整显示、不省略；
    - 超过 3 行时：
      - 无 `tail`：前 2 行保留，第 3 行正文安全截断补 `…`（不与运行中自带的 `…` 叠加）；
      - 有 `tail`：第 3 行末尾优先完整保留全部 `tail` 段，前面的正文在剩余预算内安全截断补 `…`（去尾随空格/悬空逗号、宽字符 CJK 不半切）；极端超窄 `tail_width > body_width` 时优先保障 `tail` 跨行展示不越界。
  - [x] 暴露 `header_row_cols(...) -> Vec<Option<(u16, u16)>>`（如外部测试引用 `header_cols` 可按需保留或一并更新为多行口径），并让 `draw_header` 遍历 `layout_header_lines` 逐行绘制、逐行推进 `*row_index`。
  - [x] 在 `snapshot/steps.rs::emit_summary_header` 中：
    - 以 `row_cols.len()` 决定 `BlockPaint::Legacy { rows }`（`width == 0` 时为 0，与 `draw_header` 严格一致）；
    - `CardRegion` 写入 `card_rows: header.rows` 与 `card_cols: CardCols::Text(row_cols)`。
- **单元测试**：
  - [x] 在 `tool_summary/tests.rs` 覆盖：1 行短摘要、2～3 行自然折行与 2 列悬挂缩进、超 3 行无 tail 截断、超 3 行保底 `· N failed`、超 3 行保底 `failed + interrupted + cancelled` 组合、运行中 `…` 不重复叠加、折叠/展开态高度一致、CJK 宽字符与极窄宽度（0/1/2/8/16）边界；
  - [x] 在 `history/tests/tool_summary/` 覆盖：多行大折叠端到端渲染、点击第 1/2/3 行文字区命中、点击第 2/3 行前 2 列悬挂缩进空白或行尾空白不命中、滚动锚点在多行大折叠展开/收起时稳定。
- **局部验证**：
  - `cargo test ui::main_content::lx::history::tool_summary`
  - `cargo test ui::main_content::lx::history::tests::tool_summary`

---

## T4：思考块 Markdown 块间空行逻辑

- **目标文件**：
  - 修改 `src/ui/markdown_render.rs`
  - 修改 `src/ui/markdown_render/incremental.rs`
  - 修改 `src/ui/main_content/lx/history/snapshot.rs`
  - 修改 `src/ui/markdown_render/code_block/tests.rs`
  - 补充 `src/ui/main_content/lx/history/tests/` 思考块隔行与点击命中测试
- **具体改动**：
  - [x] 在 `src/ui/markdown_render.rs` 新增内部 `RenderOptions { expand_rules, code_chrome, block_spacing }`，解耦块间距与代码块装饰边框；
  - [x] 更新 `transition_block` 与 `should_insert_blank_line`，当 `block_spacing == true && !code_chrome` 时，`PrevBlock::CodeBlock` 上方也插入 1 行空行（其余块/列表规则与助手正文 100% 复用）；
  - [x] 新增公开函数 `pub fn render_wrapped_spaced(source: &str, width: u16) -> Vec<MdLine>`（`expand_rules: true, code_chrome: false, block_spacing: true`）；
  - [x] 同步更新 `incremental.rs` 对 `render_blocks_stateful` 的调用参数（保持 `code_chrome: true, block_spacing: true`）；
  - [x] 在 `src/ui/main_content/lx/history/snapshot.rs:639` 将 `PartKind::Reasoning` 从 `render_wrapped` 切换为 `render_wrapped_spaced`。
- **单元测试**：
  - [x] 在 `src/ui/markdown_render/code_block/tests.rs` 新增测试：
    - 验证 `render_wrapped_spaced` 对段落 `\n\n`、标题、紧凑/松散列表、嵌套退出、引用、表格、分割线产出与 `render_wrapped_code_blocks` 一致的块间空行；
    - 验证 `render_wrapped_spaced` 中代码块无 `▂`/`▎`/`[❐]` 且上下各隔 1 行空行；
    - 验证 `render_wrapped` 与 `render_wrapped_literal_rules` 仍保持紧凑无空行；
  - [x] 在 `src/ui/main_content/lx/history/tests/` 补充思考块展开后段间空行渲染、首行 `└─` 位置、`thinking_body_cols` 对空行返回 `None`（点击空行不折叠）的回归测试。
- **局部验证**：
  - `cargo test ui::markdown_render`
  - `cargo test ui::main_content::lx::history::tests`

---

## T5：项目规范文档与设计文档同步

- **目标文件**：
  - `docs/standards/tui-design-requirements.md`
  - `docs/feature/lx-loading-summary-and-thinking-ux/design.md` & `task.md`（更新状态为已完成）
- **具体改动**：
  - [x] 在 `docs/standards/tui-design-requirements.md` 同步更新：
    - lx loading 栏 3/4 宽度上限、普通阶段 1.5s 防抖驻留 + 高优直切、输出 token 每 2s 定时采样；
    - lx 消息列表大折叠最多 3 行、2 列悬挂缩进、末尾异常状态（`failed`/`interrupted`/`cancelled`）保底不被省略；
    - lx 思考块启用与正文一致的 Markdown 块间空行（同时保持压暗无代码块边框，代码块上下各空 1 行）。

---

## T6：全量验证与人工 TUI 验收清单

- **自动验证命令**：
  - [x] `cargo fmt --check`
  - [x] `cargo clippy --all-targets -- -D warnings`
  - [x] `cargo test`
  - [x] 核查所有修改的生产文件行数 ≤ 1000 行
- **用户运行 `cargo run` 人工确认项**：
  1. 触发长计划步骤或联网搜索时，输入框左上角 loading 整块（文字 + 括号统计）宽度不超过容器 3/4，右侧 `↓ jump to bottom` 不被挤出；
  2. 多步工具快速调用时，loading 文案稳定不闪跳，按 `Esc` 或触发重连/压缩时立即响应；
  3. 流式输出时秒数每秒递增，token 数首满 2 秒出现并每 2 秒更新一次；
  4. 含大量工具调用且有失败项的大折叠能自然折至最多 3 行，2 列缩进对齐，红色 `· N failed` 始终完整留在末尾不被省略，点击任意一行文字均可展开/收起；
  5. 展开多段带列表与代码的思考块，段间/标题/列表/代码上下均有清晰 1 行空行，压暗无边框风格保持不变。

---

## T7：代码评审（P0–P3）修复与合并收尾

- **已修复项**：
  - [x] **P0-1**：`advance_lx_loading` 仅对主会话 `ask` / 主会话沙箱审批冻结，与 `compensate_turn_clock` 保持严格对称，避免外部 ACP `ask` 误冻主轮或审批补偿把时间戳推至未来（`d8f32322`）。
  - [x] **P0-2**：`Grid::put_clipped` 返回实际写入列宽并由 `put_segments` 精确推进 `cx`，修复 ZWJ / VS16 emoji + 失败状态后缀的覆写与点击区错位（`95a3e2bc`）。
  - [x] **P1-1**：`refresh_lx_status` 增加单窗格空闲兜底清理，`advance_lx_loading` 跳过 `Finishing` 态复活，补全 Native / Steer / BTW / Subagent / DetailRewind / OpenClaw / AI Web 的 `loading_display` 与计时重置（`d8f32322`）。
  - [x] **P1-2**：统一 `wrap_summary` 窄宽多状态保底逻辑，保留首行正文前缀 + `…` 并支持紧凑流保底三态后缀（`95a3e2bc`）。
  - [x] **P1-3 / P2-3**：拆出 `src/ui/markdown_render/wrap.rs`（`markdown_render.rs` 降至 901 行）；无边框围栏代码块延迟 `transition_block` 至首个非空代码行并剥离首尾空行，消除空/未闭合空围栏伪空行与 `└─` 首行错位（`6b660838`）。
  - [x] **P2-1 / P3-1**：支持外部 agent 并发数实时更新、`SearchingWeb(None -> Some)` 即时细化与慢 TTFT 首字即显（`d8f32322`）。
  - [x] **P2-2 / P3-2**：`width <= 3` 安全单行降级、加固 `push_oversized_segments` 与 `truncate_text_with_ellipsis`（防吞双宽字符、防悬空 ZWJ 与防误加 `…`）（`95a3e2bc`）。
  - [x] **P3-3**：同步注释并补齐三域回归测试，文档更新并合并至 `dev`。
