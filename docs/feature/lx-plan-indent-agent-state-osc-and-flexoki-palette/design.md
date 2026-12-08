# `lx` Plan 工具悬挂缩进、后台面板左侧 Agent 状态同步（`OSC 777;lx-state`）与 Flexoki Dark 阅读色板设计文档

> 状态：**已完成 Phase 1–4 全部实现、回归测试、规范同步与校验（待用户确认是否合并至 `dev`）**
> 关联文档：[task.md](task.md) · 桌面配色预览：`/Users/yonah/Desktop/lx-body-palette-preview.html`
> 目标目录：`docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/`
> 涉及模块：`src/ui/main_content/lx/` · `src/ui/markdown_render/` · `src/ui/style/` · `src/event/` · `src/terminal/` · `src/app/` · `src/ui/left_panel/`

---

## 1. 背景与源码级根因分析

本次任务包含三个独立但同属 `lx-tui` 聊天交互体验的改进项，均已通过 `codegraph` 与 `codebase-memory-mcp` 完成完整调用链与源码核查：

### 1.1 问题一：`Plan`（`update_plan`）工具卡片长步骤折行缺少悬挂缩进与词边界折行

- **现象（见用户截图）**：
  ```text
  ■ Plan · 1/3 completed
    └─ [x] 更新 design.md 与 task.md 补充 Phase 8 统一有序待生效队列与 Esc 依次撤销设计
       [>] 实施 PendingTurnAction 有序队列（Model/Permission/Usage/Shell）、轮末 FIFO 执行、E
       sc LIFO 依次撤销、steer_strip 序号展示与流中 HookGroup 暂缓，并补齐单元测试提交
       [ ] 升级端到端 PTY 集成测试覆盖 Model+Permission+Usage+Shell 排队、序号、Esc 依次撤销
       与轮末 FIFO 落位，更新 verification.md 并全量校验提交
  ```
- **源码根因**：
  1. `src/ui/main_content/lx/history/tool/plan.rs:30-56` 的 `nodes(view)` 将所有步骤打包进单个 `Node::block(lines)`，每条步骤构造为单逻辑行 `[Segment("{marker} "), Segment(step)]`；
  2. `src/ui/main_content/lx/history/tool/tree.rs:305-316` 对 `node.lines` 的每条逻辑行直接调用 `wrap_spans(logical, body)`（`src/ui/main_content/lx/history/tool/header.rs:314-356`）；
  3. `wrap_spans` 按列硬切字符，既不提供首行/续行悬挂缩进，也不识别英文词边界，导致：
     - 续行直接顶到 `TREE_PAD`（第 5 列，`[` 下方）而不是对齐到步骤正文首列（第 9 列，即跳过 4 列 `[x] ` / `[>] ` / `[ ] `）；
     - 英文单词在行尾被硬劈成 `E` / `sc`。
- **目标**：
  - 保留 `[x] ` / `[>] ` / `[ ] ` 在树干 5 列之后的起始位置不变；
  - 单条步骤发生折行时，续行额外缩进 4 列与步骤正文首字对齐，并按词边界软折行（超宽单词仍安全按字符宽硬断，绝不劈断宽字符）；
  - 极端窄屏（内容可用宽 `< 8`，缩进 4 列后剩余正文 `< 4` 列）自动降级为无额外悬挂缩进；
  - 单卡 `plan::rows` / `plan::draw` 与连续合并快照 `GroupMode::Snapshot`（`plan::draw_body` / `group.rs`）行为与行数完全一致。

### 1.2 问题二：主 Agent 工作时打开后台管理面板，左侧 `Agents` 条目「工作中」状态消失

- **现象**：主 Agent 正在工作时，在嵌套 `lx` 中打开后台管理面板（`Processes / Agents / External / Btw`），左侧栏 `Agents` 列表中的该条目状态圆点从绿色 `●`（`Working`）掉回暗灰 `○`（`Idle`）；关闭面板回到主聊天界面后才重新亮绿。
- **源码根因（完整数据流核查）**：
  1. 工作区窗格恒为 PTY 终端（`PaneKind::Terminal`），外层 `lx-tui` 经 `poll_active_agents_with_tracker`（`src/event/session.rs:208-283`）读取子终端底部 24 行可见字符 `pane.terminal.tail_lines(24)`，交给 `pane_agent_snapshot` → `arbitrate_state(AgentKind::Lx, &lines)`（`src/detect/mod.rs:171-180, 359-389`）；
  2. `Tail::lx_working()` 仅靠匹配屏幕底部文字（`Working...` / `Thinking...` / `(Ns · ↓... tok)` / `· N subagents` / `· N process`）判断是否在工作；
  3. 嵌套 `lx` 虽已有 `OSC 777;lx-rc`、`OSC 777;lx-session`、`OSC 777;lx-cwd` 三条带外通道（`src/event/standalone.rs` ↔ `src/terminal/mod.rs`），却**没有状态上报通道**，且内部现成的权威状态函数 `Lx::agent_state(&self)`（`src/app/state/lx.rs:583-612`）未被 `standalone.rs` 上报；
  4. 打开后台管理面板（`lx.task = Some(_)`）时：
     - `src/ui/main_content/lx.rs:640, 690-701` 隐藏主对话历史；
     - `src/ui/main_content/lx/chat_bar.rs:57-60, 151-154` 主动抑制主聊天 `loading_visible`（`Working...` 等消失）；
     - `src/ui/main_content/lx.rs:296-301` 用 `task::draw_footer`（`[select ↑↓] [tabs ←→] [close esc]`）替换 `status::render_with_openclaw`（`· N process · M subagents` 消失）；
  5. 下一轮 300ms 轮询抓屏全部未命中，外层将 `pane.agent.state` 覆写为 `AgentState::Idle`。
- **连带副作用**：
  - 误触发 `GitRefreshMonitor` 的 `Working → Idle` 紧急 git 刷新（`src/event/git.rs:191-227`）；
  - 非当前标签页的 `lx` 窗格在打开后台面板时被误判为 `Idle`，导致 `poll_active_agents_with_tracker`（`src/event/session.rs:216-227`）停止继续轮询该后台窗格；
  - 同样问题也会在打开 `/resume`、`/model`、`/connect`、`/session` 等全屏/大浮层或极窄窗口遮挡底部行时发生。
- **目标**：
  - 新增 `OSC 777;lx-state;<working|blocked|idle|none>` 权威状态通道，由嵌套 `lx` 基于 `Lx::agent_state()` 实时上报；
  - 补全 `Lx::agent_state()` 口径（纳入 `background_tasks > 0`、运行/压缩中 BTW 线程、`detail_rewind.is_executing()` 与 `chat.status.blocked_subagents > 0`）；
  - 外层 `feed_pane` 即时更新（零延迟）且 `poll_active_agents_with_tracker` 对 `AgentKind::Lx` 优先采信 `terminal.lx_agent_state()`，未收到过该 OSC 时兼容回退抓屏；退出/切离/非备用屏自动清空。

### 1.3 问题三：`lx` 消息列表正文渲染文字刺眼

- **源码根因**：
  1. `ui::markdown_render` 中普通正文、粗体、斜体、删除线、表格正文、字符框图文字、代码块默认代码字，以及 `paint.rs`/`sticky.rs` 用户消息纯文本、`chat_step_mark_*_body` 正文圆点、`plan.rs` 待办步骤正文，全部使用 `style::text()`（即 `Style::default()`，`fg: None`），在暗色/半透明终端下继承纯白 `#ffffff`，与暗底对比度达 18:1，长时间阅读眩光刺眼；
  2. `src/ui/style/markdown.rs` 的 `github_dark` 高亮色（`#d2a8ff` / `#79c0ff` / `#4493f8` / `#ff7b72` / `#a5d6ff`）及任务复选框 ANSI `Color::Green` / `Color::Yellow` 饱和度偏高。
- **目标**：
  - 桌面 HTML（`/Users/yonah/Desktop/lx-body-palette-preview.html`）6 版对照预览后，用户已选定 **V2 · Flexoki Dark（纸墨暖灰）**；
  - 仅调整 `lx` 消息列表阅读侧色板与消息正文相关 token，**严格保持**全局 `style::text()`、Prompt/输入框编辑器高亮色板（`markdown_*`）以及工具翡翠绿（`Indexed 42`）/运行橙（`Indexed 208`）/思考粉（`Indexed 218/182`）完全独立、互不污染。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属域 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | `Plan` 工具卡片 | 缩进与折行策略 | **选 A**：保留 `[x] ` / `[>] ` / `[ ] ` 在树干后第 5 列起始；单条步骤超宽折行时续行额外缩进 4 列与正文首字对齐（第 9 列），采用词边界软折行；极窄屏（`body_width < 8`）退回无额外缩进 | `rows()` 与 `draw()` 行数严格相等；单卡与 `GroupMode::Snapshot` 一致；不劈断中文/宽字符 |
| Q2 | 左侧 `Agents` 状态 | 修复架构 | **选 A**：新增 `OSC 777;lx-state;<working\|blocked\|idle\|none>` 带外权威通道（与 `lx-session` / `lx-cwd` 同源），优先采信，未收到过时回退抓屏 | 兼容旧版 `lx` 二进制；退出/切 Agent/退出备用屏自动清理；`feed_pane` 实时响应不卡 300ms 轮询 |
| Q3 | `Lx::agent_state()` | 状态真源口径 | **选 A**：在现有 `Lx::agent_state()` 基础上补齐 `background_tasks > 0`、活跃/压缩中 BTW 线程、`detail_rewind.is_executing()`（→ `Working`）以及 `chat.status.blocked_subagents > 0`（→ `Blocked`）；保留 `!main_stopped && agents.running_count() > 0` | 不倒退既有抓屏覆盖的后台进程与 BTW 运行感知；手动停止主会话后不误亮绿 |
| Q4 | `lx` 正文配色 | 作用范围与方案选择 | **选 A + V2 · Flexoki Dark（纸墨暖灰）**：仅改 `lx` 阅读色板，不动全局 `style::text()` 与编辑器色板 `markdown_*` | 保持与工具结构色 `Indexed(42)` 色域不相交；阅读/编辑双色板继续完全隔离 |
| Q5 | `lx` 消息列表一致性 | 同屏默认白文字同步范围 | **选 A**：助手正文 Markdown 全套 + 正文步骤圆点 `●`/`○` + 用户消息与置顶用户消息纯文本 + `Plan` 待办步骤正文统一同步为 Flexoki 暖灰 `#cecdc3` | 思考块与工具输出 `span_style.patch(style::muted())` 自动叠加 `DIM` 保持柔和压暗；引用块 `md_read_quote()` 正确覆盖正文前景不被反向冲掉 |

---

## 3. 总体架构、模块影响面与 1000 行红线预算

经 `wc -l` 实测，所有受影响生产文件行数与拆分策略如下（严格遵守单生产文件 ≤ 1000 行硬约束）：

| 文件路径 | 当前行数 | 预计变动 | 职责与 1000 行红线管控 |
|---|---:|---:|---|
| `src/ui/main_content/lx/history/tool/plan.rs` | 252 | +85 | 实现 4 列悬挂缩进 + 词边界软折行辅助（`wrap_step_lines`），按实际宽度排版并同时接入 `rows` / `draw` / `draw_body`；待办步骤改用 `style::md_read_body()`（约 337 行） |
| `src/event/standalone_osc.rs` *(新增)* | 0 | +230 | **从 `standalone.rs` 抽离全部 `OSC 777` 同步子系统**（`lx-rc` / `lx-session` / `lx-cwd` + 新增 `lx-state` 序列化、同步与退出重置），彻底释放 `standalone.rs` 行数压力 |
| `src/event/standalone.rs` | 969 | -175 | 移除原内联的 `OSC 777` 辅助并委托 `standalone_osc`；在主循环与退出清理处接入 `sync_state_osc` / `reset_state_osc`（净降至约 795 行，远低于 1000） |
| `src/app/state/lx/btw.rs` | 449 | +10 | 新增 `LxBtw::has_active_work(&self) -> bool`（任意线程 `is_loading() || compact.is_running()`，供 `Lx::agent_state()` 单行调用） |
| `src/app/state/lx.rs` | 998 | +2（精确控行 ≤ 1000） | 扩展 `Lx::agent_state()`：`Blocked` 并入 `chat.status.blocked_subagents > 0`；`Working` 并入 `background_tasks > 0 || btw.has_active_work() || detail_rewind.is_executing()`；收紧空行或将 `agent_state` 委托到已有子模块确保 `lx.rs` 严格 ≤ 998 行 |
| `src/terminal/mod.rs` | 678 | +48 | `ClearWatcher` 解析 `OSC 777;lx-state;<working\|blocked\|idle\|none>`；`Terminal` 新增 `lx_agent_state` / `lx_agent_state_update`、`lx_agent_state()`、`take_lx_agent_state_update()`、`clear_lx_agent_state()`；退出备用屏自动清空（约 726 行） |
| `src/app/update/pane/runtime.rs` | 429 | +28 | `feed_pane` 消费 `take_lx_agent_state_update()` 在 `is_running_lx` 时实时同步 `pane.agent.state` 与 `agent_last_working_at`；`update_pane_agent` 与 `mark_pane_exited` 在切离/退出时清理 `clear_lx_agent_state()`（约 457 行） |
| `src/event/session.rs` | 750 | +18 | `poll_active_agents_with_tracker` 构造 `AgentKind::Lx` 快照时优先采用 `pane.terminal.lx_agent_state()`，缺失时才回退 `arbitrate_state`；且后台未激活窗格的持续轮询条件保留对 `lx_agent_state() == Some(Working)` 的兜底（约 768 行） |
| `src/ui/style/markdown.rs` | 489 | +22 | 将阅读色板模块由 `github_dark` 升级为 `flexoki_dark`，新增 `md_read_body()`（`#cecdc3`），更新 `md_read_strong`/`strong_emphasis`/`emphasis`/`strikethrough`/`heading_level`/`inline_code`/`code_*`/`quote`/`link`/`bullet`/`ordered`/`task_*`/`rule`/`marker`/`image`（约 511 行） |
| `src/ui/style/lx.rs` | 579 | +14 | `chat_step_mark_running_body` / `chat_step_mark_done_body` / `chat_step_label_running_body` / `chat_step_label_done_body` 同步采用 `md_read_body()` 前景色 `#cecdc3`；新增 `chat_user_text_with(bg: Style) -> Style` 复用 `#cecdc3`（约 593 行） |
| `src/ui/style.rs` | 440 | +2 | `pub use markdown::md_read_body;` 与 `pub use lx::chat_user_text_with;` 导出（约 442 行） |
| `src/ui/markdown_render.rs` | 929 | +2 | 图片说明/纯文本回退与 `LITERAL_RULES` 默认正文由 `style::text()`/`Style::default()` 切换为 `style::md_read_body()`（约 931 行） |
| `src/ui/markdown_render/inline.rs` | 613 | +18 | `flush()` 改用 `style::md_read_body()`；升级 `push_nested_spans` 与 `build_spans_and_links` 的 `patch_base` 合并逻辑，防止 `#cecdc3` 正文前景覆盖引用色 `#9f9d96` 或反向压暗嵌套粗体 `#e6e4d9`（约 631 行） |
| `src/ui/markdown_render/table.rs` | 738 | ±0 | `style::text()` 替换为 `style::md_read_body()`（738 行） |
| `src/ui/markdown_render/code_block.rs` | 511 | ±0 | 空白补齐与默认代码文本采用 `style::md_read_body()` / `style::md_read_code_block()`（511 行） |
| `src/ui/markdown_render/diagram/mod.rs` | 988 | ±0 | 框内文本 3 处 `style::text()` 替换为 `style::md_read_body()`（988 行，零净增） |
| `src/ui/main_content/lx/history/paint.rs` | 960 | +2 | `draw_user_text` 中 `UserSpanKind::Plain` 由 `bg` 改为 `style::chat_user_text_with(bg)`（962 行） |
| `src/ui/main_content/lx/history/sticky.rs` | 437 | +2 | `render_sticky_prompt_with_style` 中置顶摘要文本由 `bg` 改为 `style::chat_user_text_with(bg)`（439 行） |
| `docs/standards/tui-design-requirements.md` & `lx-message-block-display.md` | — | 文档更新 | 同步更新阅读色板规范（Flexoki Dark）、Plan 悬挂缩进规则与 `OSC 777;lx-state` 协议描述 |

> 所有生产文件均严格控制在 1000 行以内，其中 `src/event/standalone.rs` 通过抽离 `standalone_osc.rs` 净减约 175 行，`src/app/state/lx.rs` 严格 ≤ 998 行。

---

## 4. 详细设计

### 4.1 域一：`Plan` 工具卡片 4 列悬挂缩进与词边界软折行

#### 4.1.1 布局目标与几何不变量

以 `width` 为卡片内容区宽度：
1. 树体可用内容宽由 `tree::content_width(width)` 计算（`src/ui/main_content/lx/history/tool/tree.rs:213-219`）：
   - `width > 5`（`TREE_COLS = 5`）时，`body_width = width - 5`，首行前缀 `  └─ `（5 列），后续全部物理行前缀 `     `（5 列）；
   - `width <= 5` 时，`keeps_tree(width) == false`，不画树前缀，`body_width = width.max(1)`。
2. 每条步骤的标记固定为 4 列 ASCII：`"[x] "` / `"[>] "` / `"[ ] "`（`MARKER_COLS = 4`）：
   - **正常宽度（`body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH` = `8`）**：
     - 第 1 物理行：`[Segment("{marker} ", marker_style), Segment(first_chunk, step_style)]`，可用文本宽 `text_width = body_width - 4`；
     - 第 2+ 物理行：`[Segment("    ", step_style), Segment(cont_chunk, step_style)]`（4 列空白悬挂缩进），可用文本宽同样为 `text_width = body_width - 4`；
     - 视觉上所有续行与步骤正文第 1 个字符严格垂直对齐（第 `5 + 4 = 9` 列）。
   - **极窄降级（`body_width < 8`）**：
     - 不再强行保留 4 列悬挂缩进（避免每行只剩 1–3 列正文造成极端碎行），退回将 `[Segment("{marker} ", marker_style), Segment(step_text, step_style)]` 直接交给 `tree::layout` 原有 `wrap_spans` 处理。
3. **关键不变量**：
   - `nodes(view, width)` 产出的每一行 `Vec<Segment>` 经预折行后总显示宽度严格 `<= body_width`，因此传入 `tree::layout(&[Section::fixed(nodes(view, width))], width)` 后，内部 `wrap_spans(logical, body_width)` 必然 1:1 原样通过、**不会二次拆行**；
   - `plan::rows(call, width, _)`、`plan::draw(..., rect, ...)` 与 `plan::draw_body(..., rect, ...)` **全部传入同一个 `width`** 构造 `nodes(view, width)`，确保几何行数与实际绘制推进行数在所有宽度（含 `0, 1, 2, 4, 5, 7, 8, 10, 20, 30, 40, 120`）下绝对一致！
   - 注意：`group.rs` 中 `GroupMode::Snapshot` 的行高计算经 `tool::rows_with_group` → `plan::rows(call, width, _) - title_rows()`（或直接由 `snapshot/steps.rs` 统计），共享同一个 `plan::rows` 和 `plan::draw_body`，天然保持一致。

#### 4.1.2 词边界软折行算法（`wrap_step_text`）

在 `src/ui/main_content/lx/history/tool/plan.rs` 内实现轻量纯函数 `wrap_step_text(text: &str, max_width: usize) -> Vec<String>`（对齐 `src/ui/markdown_render/wrap.rs` 的词边界软折行语义，无多余依赖）：
- 按字符逐一扫描并维护当前行累积宽 `col`、`last_break_byte`（最近一个合法断行位置）：
  - ASCII 空白字符（`' '`）作为首选词边界：断行时跳过紧随其后的连续前导空白，避免续行开头多出悬空空格导致肉眼错位 1 列；
  - 中文/全角标点与 CJK 字符（`ch.width() == Some(2)` 或常见中文标点 `、，。；：）】》` 之后）均可自然折行；
  - 英文/数字/标识符（如 `Esc`、`PendingTurnAction`、`design.md`）在行尾放不下且本行存在有效词边界 `last_break > 0` 时，整体顺移至下一行，不再把 `Esc` 劈成 `E` + `sc`；
  - 单个超宽 token（如长 URL / 长路径）本身宽 `> max_width` 时，按字符显示宽安全硬断，绝不切半个宽字符、绝不产生 `U+FFFD`。

#### 4.1.3 关键代码示例（`src/ui/main_content/lx/history/tool/plan.rs`）

```rust
/// 步骤状态标记宽度：`"[x] "` / `"[>] "` / `"[ ] "` 均为 4 列。
const MARKER_COLS: usize = 4;
/// 启用悬挂缩进时正文至少保留的列数（与 `markdown_render::wrap` 对齐）。
const MIN_HANG_BODY_WIDTH: usize = 4;

/// 计划卡片的全部节点（标题之外），按目标宽度预折行并应用 4 列悬挂缩进。
fn nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node> {
    if view.is_empty() {
        return vec![Node::text(
            text::agent::PLAN_EMPTY,
            style::agent_step_detail(),
        )];
    }
    let body_width = tree::content_width(width);
    let can_hang = body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH;
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let hang_pad = " ".repeat(MARKER_COLS);

    let mut lines: Vec<Vec<Segment>> = Vec::new();
    for (step, status) in &view.steps {
        let marker = text::agent::plan_marker(*status);
        // 进行中维持运行橙；完成维持 dim；待办同步 Flexoki 阅读正文色 `#cecdc3`。
        let step_style = match status {
            PlanStepView::Completed => style::agent_step_detail(),
            PlanStepView::InProgress => style::chat_tool_verb_running(),
            PlanStepView::Pending => style::md_read_body(),
        };
        let marker_style = match status {
            PlanStepView::InProgress => style::chat_step_label_alive(),
            _ => style::agent_step_detail(),
        };
        let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
        if !can_hang {
            lines.push(vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(cleaned, step_style),
            ]);
            continue;
        }
        let wrapped = wrap_step_text(&cleaned, text_width);
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            if idx == 0 {
                lines.push(vec![
                    Segment::new(format!("{marker} "), marker_style),
                    Segment::new(chunk, step_style),
                ]);
            } else {
                lines.push(vec![
                    Segment::new(hang_pad.clone(), step_style),
                    Segment::new(chunk, step_style),
                ]);
            }
        }
    }
    vec![Node::block(lines)]
}
```

#### 4.1.4 边界场景核对表

| 场景 | 宽度 / 输入 | 预期表现 |
|---|---|---|
| 正常宽屏 | `width = 80`，含 `、Esc LIFO` | 首行 `  └─ [>] ...、`，续行 `         Esc LIFO...`（9 列空白前缀，`Esc` 不被拆成 `E`/`sc`） |
| 紧邻前导空白 | 折行点恰好在空格处 | 续行自动 trim 掉断行处的单个/多个 ASCII 空格，正文首字精确落第 9 列 |
| 超宽无空格词 | `width = 24`，40 字符长路径 | 首行与续行按显示宽硬切，续行仍保留 4 列悬挂缩进，每行总宽 ≤ `body_width` |
| 极窄窗格 | `width = 1..=12`（`body_width < 8`） | `can_hang == false`，退回 `tree::layout` 原有折行，`rows == draw` 严格相等 |
| 空计划 / 空步骤文本 | `steps = []` 或 `step = ""` | 空计划显示 `Plan cleared`；空步骤输出 1 行 `[ ] `，不产生 0 行丢项 |
| 连续多次 `update_plan` | `GroupMode::Snapshot` | 仅渲染最新快照，经 `plan::draw_body` + `plan::rows` 同样具备 4 列悬挂缩进 |

---

### 4.2 域二：左侧 `Agents` 运行状态同步（`OSC 777;lx-state` + `Lx::agent_state()`）

#### 4.2.1 端到端数据流架构

```text
嵌套 lx 进程 (standalone)                      外层 lx-tui 宿主进程
─────────────────────────────                 ─────────────────────────────────────────
Lx::agent_state(&self)                        Terminal::feed(bytes)
  ├─ Blocked: ask / approvals /                 └─ ClearWatcher::osc_dispatch
  │    agents.blocked_count > 0 /                  解析 OSC 777;lx-state;<val>
  │    chat.status.blocked_subagents > 0           → self.lx_agent_state = Some(state) | None
  ├─ Working: streaming / request_busy /           → self.lx_agent_state_update = Some(...)
  │    loading_session / running_shell /           (退出 ALT_SCREEN 时自动清空)
  │    compact / recap / rewind /
  │    detail_rewind / background_tasks /     1) 即时路径：update::feed_pane(state, id, bytes)
  │    btw.has_active_work() /                   若 is_running_lx 且收到 state_update：
  │    (!main_stopped && subagents > 0) /          立刻更新 pane.agent.state + agent_last_working_at
  │    external_agents > 0                         （无需等待 300ms 轮询，零延迟！）
  └─ Idle: 其余情况
        │                                     2) 周期轮询：poll_active_agents_with_tracker
        ▼                                        若 snapshot.kind == AgentKind::Lx：
standalone_osc::sync_state_osc                     if let Some(osc_state) = pane.terminal.lx_agent_state() {
  (仅 state.nested_in_tui 下发送)                     snapshot.state = osc_state; // 权威覆盖
  状态变更时输出：                                 } else {
  \x1b]777;lx-state;working\x07                      // 兼容旧版 lx：保留 arbitrate_state 抓屏结果
  \x1b]777;lx-state;blocked\x07                   }
  \x1b]777;lx-state;idle\x07                      同时将 lx_agent_state() == Some(Working)
  退出时输出：                                     纳入后台非激活窗格持续轮询判定
  \x1b]777;lx-state;none\x07
                                              3) 清理路径：
                                                 - 离开 ALT_SCREEN → Terminal::feed 清空
                                                 - 切换非 Lx Agent / 回到 shell → update_pane_agent 清空
                                                 - 进程退出 → mark_pane_exited 清空
```

#### 4.2.2 协议定义：`OSC 777;lx-state`

与现有 `OSC 777;lx-session`、`OSC 777;lx-cwd`、`OSC 777;lx-rc` 完全同构：
- **格式**：`\x1b]777;lx-state;<payload>\x07`（同时被 VTE 兼容 BEL `\x07` 与 ST `\x1b\\` 终止符）
- **合法 `<payload>`**：
  - `working` → `Some(AgentState::Working)`
  - `blocked` → `Some(AgentState::Blocked)`
  - `idle` → `Some(AgentState::Idle)`
  - `none` → `None`（退出嵌套 `lx` 时清除缓存，防止残留给下一个进程）
  - 其它未知值：静默忽略（前向兼容，不覆盖既有值）
- **去重策略**：`next_state_osc_sequence(last: &mut Option<AgentState>, current: Option<AgentState>) -> Option<String>` 仅在状态真实变化时发射，正常空闲或流式帧刷新期间零额外 stdout IO。

#### 4.2.3 关键代码：补全 `Lx::agent_state()` 与 `LxBtw::has_active_work()`

1. `src/app/state/lx/btw.rs` 新增方法：
```rust
/// 是否存在任意正在生成、等待 ACK 或正在压缩的 BTW 线程。
pub fn has_active_work(&self) -> bool {
    self.threads
        .values()
        .any(|thread| thread.is_loading() || thread.compact.is_running())
}
```

2. `src/app/state/lx.rs` 更新 `Lx::agent_state(&self)`（注意严控 `src/app/state/lx.rs` ≤ 998 行）：
```rust
    /// 映射当前 lx 会话的运行状态（阻塞优先于运行，其余为空闲）。
    pub fn agent_state(&self) -> crate::detect::AgentState {
        use crate::detect::AgentState;
        let request_busy = self
            .chat
            .request
            .is_busy_for_session(self.chat.session_id.as_deref());
        let streaming = match &self.chat.request {
            crate::app::state::lx::chat::RequestState::Streaming { key, .. }
            | crate::app::state::lx::chat::RequestState::Finishing { key, .. } => {
                self.chat.session_id.as_deref() == Some(key.session.as_str())
            }
            _ => self.chat.status.streaming,
        };
        if self.has_pending_ask()
            || !self.approvals.is_empty()
            || self.agents.blocked_count() > 0
            || self.chat.status.blocked_subagents > 0
        {
            AgentState::Blocked
        } else if streaming
            || request_busy
            || self.chat.loading_session
            || self.chat.has_running_shell()
            || self.compact.is_running()
            || self.recap.pending.is_some()
            || self.rewind.is_executing()
            || self.detail_rewind.is_executing()
            || self.background_tasks > 0
            || self.btw.has_active_work()
            || (!self.chat.main_stopped && self.agents.running_count() > 0)
            || self.external_agents.running_count() > 0
        {
            AgentState::Working
        } else {
            AgentState::Idle
        }
    }
```

#### 4.2.4 关键代码：抽离 `src/event/standalone_osc.rs` 并接入 `lx-state`

将 `src/event/standalone.rs` 中原有的 `OSC 777` 逻辑（`desired_right_click_zone` / `sync_right_click_zone` / `reset_right_click_zone` / `next_session_osc_sequence` / `sync_session_osc` / `standalone_local_session_id` / `next_cwd_osc_sequence` / `sync_cwd_osc` / `reset_cwd_osc` / `standalone_local_cwd` / `is_nested_lx_pane`）整体迁入同层模块 `src/event/standalone_osc.rs`，并新增：

```rust
/// 计算需要发送的 `OSC 777;lx-state` 序列（仅状态真实变化时发射）。
pub(super) fn next_state_osc_sequence(
    last: &mut Option<crate::detect::AgentState>,
    current: Option<crate::detect::AgentState>,
) -> Option<String> {
    let next = current?;
    if *last == Some(next) {
        return None;
    }
    let token = match next {
        crate::detect::AgentState::Working => "working",
        crate::detect::AgentState::Blocked => "blocked",
        crate::detect::AgentState::Idle | crate::detect::AgentState::Unknown => "idle",
    };
    *last = Some(next);
    Some(format!("\x1b]777;lx-state;{token}\x07"))
}

/// 提取当前独立窗口 `lx` 窗格的权威运行状态（含主会话、后台进程、子代理、BTW、审批等）。
pub(super) fn standalone_agent_state(state: &AppState) -> Option<crate::detect::AgentState> {
    state
        .standalone_pane_id()
        .and_then(|pane| state.pane_anywhere(pane))
        .map(|pane| pane.lx.agent_state())
}

/// 同步当前 `lx` 运行状态给外层 `lx-tui` 窗格（仅在 `nested_in_tui` 下发送）。
pub(super) fn sync_state_osc(
    last: &mut Option<crate::detect::AgentState>,
    state: &AppState,
) {
    if !state.nested_in_tui {
        return;
    }
    let Some(seq) = next_state_osc_sequence(last, standalone_agent_state(state)) else {
        return;
    };
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
}

/// 退出嵌套 `lx` 时清除外层终端窗格上报的 `lx_agent_state`。
pub(super) fn reset_state_osc(nested_in_tui: bool) {
    if !nested_in_tui {
        return;
    }
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x1b]777;lx-state;none\x07");
    let _ = stdout.flush();
}
```

并在 `src/event/standalone.rs` 主循环（紧邻 `sync_cwd_osc`）调用 `standalone_osc::sync_state_osc(&mut last_state_osc, state);`，退出清理（紧邻 `reset_cwd_osc`）调用 `standalone_osc::reset_state_osc(state.nested_in_tui);`。

#### 4.2.5 关键代码：外层解析、即时更新与轮询兜底

1. **`src/terminal/mod.rs`**：
   - `ClearWatcher` 新增 `lx_agent_state_update: Option<Option<AgentState>>`；
   - `osc_dispatch` 新增分支：
     ```rust
     [b"777", b"lx-state", payload] => {
         if *payload == b"none" {
             self.lx_agent_state_update = Some(None);
         } else if let Some(state) = parse_lx_agent_state(payload) {
             self.lx_agent_state_update = Some(Some(state));
         }
     }
     ```
     其中 `parse_lx_agent_state` 映射 `b"working" => Working`、`b"blocked" => Blocked`、`b"idle" => Idle`；
   - `Terminal` 新增 `lx_agent_state: Option<AgentState>` 与 `lx_agent_state_update: Option<Option<AgentState>>`，在 `feed()` 中更新；当 `!self.term.mode().contains(TermMode::ALT_SCREEN)` 时同步清空 `self.lx_agent_state = None`（与 `lx_right_click_zone` / `lx_cwd` 严格一致，防止 `lx` 异常崩溃未发 `none` 导致回到主屏 shell 后状态残留）；
   - 提供 `lx_agent_state(&self) -> Option<AgentState>`、`take_lx_agent_state_update(&mut self) -> Option<Option<AgentState>>`、`clear_lx_agent_state(&mut self)`。

2. **`src/app/update/pane/runtime.rs`**：
   - `feed_pane` 中，在 `is_running_lx` 为真时消费 `pane.terminal.take_lx_agent_state_update()`：
     ```rust
     let mut agent_became_working = false;
     if let Some(state_update) = pane.terminal.take_lx_agent_state_update()
         && is_running_lx
         && let Some(next_state) = state_update
         && let Some(agent) = pane.agent.as_mut()
         && agent.state != next_state
     {
         agent.state = next_state;
         agent_became_working = next_state == AgentState::Working;
     }
     ```
     并在释放 `pane` 借用后，若 `agent_became_working`，更新 `state.agent_last_working_at.insert(id, Instant::now())`；
   - `update_pane_agent` 中：
     - `None`（回到 shell）：调用 `pane.terminal.clear_lx_agent_state()`；
     - `Some(next)` 且 `next.kind != AgentKind::Lx`：调用 `pane.terminal.clear_lx_agent_state()`；
   - `mark_pane_exited` 中：调用 `pane.terminal.clear_lx_agent_state()`。

3. **`src/event/session.rs`**：
   - `poll_active_agents_with_tracker` 中：
     ```rust
     let snapshot = proc_info.as_ref().and_then(|info| {
         let lines = pane.terminal.tail_lines(STATE_TAIL_LINES);
         let title = pane.terminal.title().map(str::to_string);
         let mut snap = pane_agent_snapshot(&info.name, &lines, title.as_deref())?;
         if snap.kind == crate::detect::AgentKind::Lx
             && let Some(osc_state) = pane.terminal.lx_agent_state()
         {
             snap.state = osc_state;
         }
         Some(snap)
     });
     ```
   - 非激活标签页后台轮询筛选条件补充 `pane.terminal.lx_agent_state() == Some(AgentState::Working)`，确保后台标签页只要 OSC 报工作就始终保活轮询。
   - **关键点**：`pane.agent.state` 绝不再在打开后台管理面板时跌落为 `Idle`，因此：
     - `left_panel/agents.rs` 绿色 `●` 全程稳定；
     - `GitRefreshMonitor` 不再产生虚假 `Working → Idle` 触发；
     - `AgentSessionTracker` 与后台标签轮询状态全程连续。

---

### 4.3 域三：`lx` 消息列表 Flexoki Dark（纸墨暖灰）阅读色板

#### 4.3.1 完整 Token 色值映射表（对齐桌面预览 V2）

所有颜色收敛于 `src/ui/style/markdown.rs` 的 `mod flexoki_dark`，均为 TrueColor `Color::Rgb`：

| 语义角色 | 语义函数（`ui::style`） | 旧值（GitHub Dark） | 新值（Flexoki Dark V2） | 修饰符 |
|---|---|---|---|---|
| 阅读正文（段落/列表正文/表格正文/代码默认字/字符框图正文/Plan 待办/用户正文/正文圆点） | `md_read_body()` *(新增)* | `Style::default()`（终端纯白） | `#cecdc3` (`0xce, 0xcd, 0xc3`) | 无 |
| 粗体强调（`**…**`） | `md_read_strong()` | `fg: None` | `#e6e4d9` (`0xe6, 0xe4, 0xd9`) | `BOLD` |
| 粗斜体强调（`***…***`） | `md_read_strong_emphasis()` | `fg: None` | `#e6e4d9` (`0xe6, 0xe4, 0xd9`) | `BOLD \| ITALIC` |
| 斜体强调（`*…*`） | `md_read_emphasis()` | `fg: None` | `#cecdc3` (`0xce, 0xcd, 0xc3`) | `ITALIC` |
| 删除线（`~~…~~`） | `md_read_strikethrough()` | `fg: None` | `#cecdc3` (`0xce, 0xcd, 0xc3`) | `CROSSED_OUT` |
| 六级标题（`#`–`######`） | `md_read_heading_level(_)` | `#d2a8ff` | `#a699d0` (`0xa6, 0x99, 0xd0`) | `BOLD \| UNDERLINED` |
| 行内代码（`` `…` ``） | `md_read_inline_code()` | `#79c0ff` | `#66a0c8` (`0x66, 0xa0, 0xc8`) | 无（透明底） |
| 围栏代码块默认文字 | `md_read_code_block()` | `text()` | `#cecdc3` (`0xce, 0xcd, 0xc3`) | 无 |
| 代码：关键字 | `code_keyword()` | `#ff7b72` | `#d87166` (`0xd8, 0x71, 0x66`) | 无 |
| 代码：字符串 | `code_string()` | `#a5d6ff` | `#7db8ae` (`0x7d, 0xb8, 0xae`) | 无 |
| 代码：数字 | `code_number()` | `#79c0ff` | `#66a0c8` (`0x66, 0xa0, 0xc8`) | 无 |
| 代码：类型名 | `code_type()` | `#d2a8ff` | `#a699d0` (`0xa6, 0x99, 0xd0`) | 无 |
| 代码：注释 | `code_comment()` | `#8b949e` | `#878580` (`0x87, 0x85, 0x80`) | 无 |
| 引用块（`> …`） | `md_read_quote()` | `chat_provider()` (`DIM`) | `#9f9d96` (`0x9f, 0x9d, 0x96`) | 无 |
| 链接文字 | `md_read_link_text()` | `#4493f8` | `#5e9ac9` (`0x5e, 0x9a, 0xc9`) | `UNDERLINED` |
| 裸 URL | `md_read_url()` | `#4493f8` | `#5e9ac9` (`0x5e, 0x9a, 0xc9`) | 无 |
| 无序/有序列表符号 | `md_read_bullet()` / `md_read_ordered()` | `#4493f8` | `#5e9ac9` (`0x5e, 0x9a, 0xc9`) | 无 |
| 任务复选框 `[x]` | `md_read_task_done()` | `Color::Green` | `#879a39` (`0x87, 0x9a, 0x39`) | 无 |
| 任务复选框 `[ ]` | `md_read_task_open()` | `Color::Yellow` | `#d0a215` (`0xd0, 0xa2, 0x15`) | 无 |
| 语法标记 / 分割线 / 表格框 / 代码块 `▂`/`▎` / 图片说明 | `md_read_marker()` / `md_read_rule()` / `md_read_image()` | `#7d8590` | `#6f6e69` (`0x6f, 0x6e, 0x69`) | 无 |
| 正文步骤圆点 `●`/`○` | `chat_step_mark_*_body()` / `chat_step_label_*_body()` | `Style::default()` (`fg: None`) | `md_read_body()`（运行中叠加 `BOLD`） | 运行中 `BOLD` |
| 用户消息纯文本 & 置顶用户行 | `chat_user_text_with(bg)` *(新增)* | `bg`（`fg: None`） | `md_read_body().patch(bg)` | 继承 `bg` |

> **色域隔离核查**：工具步骤结构色为 `Color::Indexed(42)`（翡翠绿）与 `Color::Indexed(208)`（运行橙），思考步骤为 `Color::Indexed(218/182)`；Flexoki 阅读色板全部为 `Color::Rgb(...)`，且绿色系（字符串 `#7db8ae`、任务完成 `#879a39`）在色相与明度上均与高饱和翡翠绿 `#00d787` 显著分离；编辑器色板（`markdown_*`）一字不动，继续保持 ANSI/256 完全独立。

#### 4.3.2 关键边界：避免 `md_read_body()` 前景破坏引用块与嵌套强调

在 `src/ui/markdown_render/inline.rs` 中，原逻辑假设普通文本 `span.style` 没有 `fg`（`fg == None`），因此直接写 `base.patch(span.style)` 和 `child.style.patch(outer_style)`。引入 `md_read_body()`（带有显式 `fg: Some(#cecdc3)`）后，必须精细处理两处样式合成，否则会出现两个隐藏 bug：

1. **Bug 防护 1（引用块 `build_spans_and_links`）**：
   - `blockquote_line` 传入 `patch_base = Some(style::md_read_quote())`（`fg: #9f9d96`）。
   - 若直接 `base.patch(span.style)`，普通正文 span 携带的 `fg: #cecdc3` 会覆写 `#9f9d96`，导致引用块文字变回正文色！
   - **正确合成规则**：
     ```rust
     let final_style = match patch_base {
         Some(base) => {
             let body_fg = style::md_read_body().fg;
             let strong_fg = style::md_read_strong().fg;
             if span.style.fg == body_fg || span.style.fg == strong_fg {
                 // 普通正文/强调保留引用基色 `#9f9d96`，仅叠加粗体/斜体/删除线修饰符
                 base.add_modifier(span.style.add_modifier)
             } else {
                 // 行内代码、超链接等语义色保留自身前景，再叠加引用基修饰符
                 base.patch(span.style)
             }
         }
         None => span.style,
     };
     ```
2. **Bug 防护 2（嵌套强调 `push_nested_spans`）**：
   - 例如 `*italic **bold***`：`outer_style = md_read_emphasis()`（`fg: #cecdc3, ITALIC`），`child.style = md_read_strong()`（`fg: #e6e4d9, BOLD`）。若直接 `child.style.patch(outer_style)`，外层的 `#cecdc3` 会把内层粗体提亮色 `#e6e4d9` 覆盖掉！
   - **正确合成规则**：
     ```rust
     fn push_nested_spans(inner: &str, outer_style: Style, out: &mut Vec<InlineSpan>) {
         let body = style::md_read_body();
         for child in inline_spans_with_links(inner) {
             let merged = if child.style == body {
                 outer_style
             } else if child.style == style::md_read_inline_code() {
                 child.style
             } else if outer_style.fg == body.fg {
                 // 外层为斜体/删除线（正文同色）时仅叠加修饰符，不覆写内层粗体/链接等前景色
                 child.style.add_modifier(outer_style.add_modifier)
             } else {
                 child.style.patch(outer_style)
             };
             ...
         }
     }
     ```
3. **思考块与工具输出压暗 Markdown 验证**：
   - `paint/thinking.rs:129` 与 `history/tool.rs:281` 均执行 `span_style.patch(style::muted())`，而 `style::muted()` 仅含 `Modifier::DIM`（`fg: None`），不会抹除 `span_style.fg`，因此思考块与工具输出自动呈现「Flexoki 柔暖灰 + DIM 压暗」的一致层次；
   - `table.rs` 所有 `style::text()` 改为 `style::md_read_body()`（含 `if span.style == style::md_read_body() { fallback }`）；
   - `diagram/mod.rs`、`code_block.rs`、`markdown_render.rs` 中全部阅读侧 `style::text()` / `Style::default()` 统一切换为 `style::md_read_body()`。
   - **不改动的区域**：`style::text()` 本体保持 `Style::default()`，因此侧栏、标签栏、右栏 Prompt/Docs/Todo、弹窗、终端仿真网格与输入框编辑高亮 100% 不受影响。

#### 4.3.3 关键代码（`src/ui/style/markdown.rs` 与 `src/ui/style/lx.rs`）

```rust
// src/ui/style/markdown.rs
mod flexoki_dark {
    use ratatui::style::Color;

    /// 阅读正文暖灰（Flexoki `base-200`）。
    pub(super) const BODY: Color = Color::Rgb(0xce, 0xcd, 0xc3);
    /// 粗体微亮象牙白（Flexoki `base-100`）。
    pub(super) const STRONG: Color = Color::Rgb(0xe6, 0xe4, 0xd9);
    /// 引用次要暖灰（Flexoki `base-400`）。
    pub(super) const QUOTE: Color = Color::Rgb(0x9f, 0x9d, 0x96);
    /// 注释灰（Flexoki `base-500`）。
    pub(super) const COMMENT: Color = Color::Rgb(0x87, 0x85, 0x80);
    /// 边框/表格线/水平线/语法标记暗灰（Flexoki `base-600`）。
    pub(super) const RULE: Color = Color::Rgb(0x6f, 0x6e, 0x69);
    /// 链接与列表结构蓝（柔化 Flexoki blue）。
    pub(super) const LINK: Color = Color::Rgb(0x5e, 0x9a, 0xc9);
    /// 行内代码与数字（Flexoki `blue-300`）。
    pub(super) const CONSTANT: Color = Color::Rgb(0x66, 0xa0, 0xc8);
    /// 标题与类型名柔紫（Flexoki `purple-300`）。
    pub(super) const ENTITY: Color = Color::Rgb(0xa6, 0x99, 0xd0);
    /// 代码关键字柔红（Flexoki red）。
    pub(super) const KEYWORD: Color = Color::Rgb(0xd8, 0x71, 0x66);
    /// 代码字符串柔青（Flexoki cyan）。
    pub(super) const STRING: Color = Color::Rgb(0x7d, 0xb8, 0xae);
    /// 任务复选框完成绿（Flexoki `green-400`）。
    pub(super) const TASK_DONE: Color = Color::Rgb(0x87, 0x9a, 0x39);
    /// 任务复选框未完成金（Flexoki `yellow-400`）。
    pub(super) const TASK_OPEN: Color = Color::Rgb(0xd0, 0xa2, 0x15);
}

/// markdown 阅读渲染正文默认前景色：Flexoki Dark 纸墨暖灰 `#cecdc3`（消除暗底纯白眩光）。
pub fn md_read_body() -> Style {
    Style::default().fg(flexoki_dark::BODY)
}
```

```rust
// src/ui/style/lx.rs
pub fn chat_step_mark_running_body() -> Style {
    super::md_read_body().add_modifier(Modifier::BOLD)
}

pub fn chat_step_mark_done_body() -> Style {
    super::md_read_body()
}

pub fn chat_step_label_running_body() -> Style {
    super::md_read_body()
}

pub fn chat_step_label_done_body() -> Style {
    super::md_read_body()
}

/// 用户消息（含普通、steer、私聊、BTW、置顶行）纯文本样式：Flexoki 正文暖灰叠加消息底色。
pub fn chat_user_text_with(bg: Style) -> Style {
    super::md_read_body().patch(bg)
}
```

### 4.3.4 补充迭代：S1 · Flexoki Ink Unified 步骤与系统事件色板（用户目视验收后追加）

用户在实机确认 Flexoki Dark V2 正文后反馈：原 256 色霓虹步骤色（翡翠绿 `#00d787`、霓虹橙 `#ff8700`、亮粉 `#ffafd7`、亮黄参数 `#ffd787`）与 ANSI 亮青 `◆` 系统事件 / 亮红失败 / 亮黄中断过于刺眼。经桌面交互预览 `/Users/yonah/Desktop/lx-step-palette-preview.html` 6 版对照，选定 **S1 · Flexoki Ink Unified**（`◆` 不加粗）：

| 语义角色 | 语义函数 | 旧值 | 新值（S1） | 修饰符 |
|---|---|---|---|---|
| 思考展开 `●`/`○` | `chat_step_*_thinking(true)` | `Indexed(218)` `#ffafd7` | `#cf7fa4` | 运行标记 `BOLD` |
| 思考折叠 `●`/`○` | `chat_step_*_thinking(false)` | `Indexed(182)` `#d7afd7` | `#a36b86` | 运行标记 `BOLD` |
| 工具完成 `■` / 动词 / `▲` 汇报 | `chat_step_mark_done` / `chat_tool_verb` | `Indexed(42)` `#00d787` | `#6ea680` | 无 |
| 运行中 `□` / `Plan [>]` / `◇` | `chat_step_mark_alive` / `chat_tool_verb_running` | `Indexed(208)` `#ff8700` | `#d48248` | 标记 `BOLD` |
| 工具可变参数 | `chat_tool_param()` | `Indexed(222)` `#ffd787` | `#d1b36b` | 无 |
| `◆` 系统事件完成与 `→` | `chat_system_event()` *(新增)* | `style::accent()` (`Cyan + BOLD`) | `#52a199` | 无（不加粗） |
| 用户消息 / 置顶行 `> ` 前缀 | `chat_user_prefix_with(bg)` *(新增)* | `style::accent().patch(bg)` | `#52a199` | `BOLD` + `bg` |
| 成功 / 失败 / 中断 | `agent_ok` / `agent_fail` / `agent_warn` | ANSI `Green`/`Red`/`Yellow + BOLD` | `#6ea680` / `#c95b50` / `#cca13d` | `BOLD` |

> 全局 `style::accent()`（侧栏/标签栏/边框焦点/按钮）与品牌渐变（`LX_PINK` / `LX_SKY_BLUE`）完全不受影响；12 枚 Flexoki 阅读色板与 8 枚 S1 步骤/状态色在 `ui::style::tests::markdown_palette_is_disjoint_from_chat_steps` 中做全量两两不相交锁定。

### 4.3.5 最终色板升级：H1 · Crisp Slate & Emerald（`sysBold = true`，三层视觉主次）

实机验收全工具与 Hook 演示会话（`sess-18ef30ff2d520d18-0`）后，用户指出 Flexoki V2 + S1 整体偏暗发闷、缺少视觉主次（「感觉全部内容都不重要」）。经一体化层级预览 `/Users/yonah/Desktop/lx-holistic-palette-preview.html` 6 版对照，最终定版为 **H1 · Crisp Slate & Emerald（`sysBold = true`）**：

- **12 枚阅读色板（`src/ui/style/markdown.rs` `mod crisp_slate`）**：
  - `BODY #dce2ec`、`STRONG #f5f8fc`、`ENTITY(标题/类型) #c4b5fd`、`CONSTANT(行内码/数字) #7cc4fa`、`LINK(链接/列表) #60a5fa`、`KEYWORD #f4727c`、`STRING #7dd3c0`、`COMMENT #78849a`、`QUOTE #9aa6ba`、`RULE #5c667a`、`TASK_DONE #4ade80`、`TASK_OPEN #f5c542`。
- **8 枚步骤与系统事件色（`src/ui/style/lx.rs` & `src/ui/style.rs`）**：
  - `CHAT_STEP_GREEN #34d399`、`CHAT_STEP_AMBER #fb923c`、`CHAT_TOOL_PARAM_YELLOW #f3d078`、`CHAT_STEP_MAGENTA #f094bc`、`CHAT_STEP_PINK_SOFT #b57492`、`CHAT_STEP_SYSTEM #38bdf8`（`chat_system_event()` 启用 `Modifier::BOLD` 作为清晰时间线锚点；`chat_user_prefix_with(bg)` 为 `#38bdf8 + BOLD + bg`）、`agent_ok #34d399 + BOLD`、`agent_fail #f87171 + BOLD`、`agent_warn #fbbf24 + BOLD`。
- **隔离不变性**：`style::text()`、`style::accent()`、`chat_notice_connector()` 及编辑器 `markdown_*` ANSI 色板保持不变；12 枚阅读 RGB 与 8 枚步骤/状态 RGB 100% 不相交。

---

## 5. 测试策略与验收标准

### 5.1 新增与更新的单元测试 / 回归测试

1. **Plan 工具卡片（`src/ui/main_content/lx/history/tool/plan.rs` & `tests/command_cards.rs`）**：
   - `wrapped_step_indents_continuations_to_text_column_and_avoids_word_split`：验证超宽中英文混合步骤（含截图原句 `、Esc LIFO`）折行后：
     - 首行以 `  └─ [x] ` / `     [>] ` 开头；
     - 续行以 `         `（`TREE_PAD` 5 列 + 4 列悬挂缩进 = 9 列空白）开头，与正文首列严格对齐；
     - `Esc` 完整落到下一行，不被劈成 `E` / `sc`；
   - `narrow_width_falls_back_cleanly_and_rows_equal_draw`：宽度 `[0, 1, 2, 4, 5, 7, 8, 9, 10, 12, 20, 30, 80]` 下 `rows() == draw` 行数、无 `U+FFFD`；
   - `snapshot_group_also_applies_hanging_indent`：验证 `GroupMode::Snapshot`（`plan::draw_body`）同样应用 4 列悬挂缩进且总行数匹配；
   - `pending_step_uses_flexoki_body_color`：验证待办步骤使用 `style::md_read_body()`，进行中维持橙色，已完成维持 `DIM`。

2. **`OSC 777;lx-state` 与左侧 `Agents` 状态（`src/terminal/tests.rs`、`src/event/standalone_osc/tests.rs`、`src/app/update/pane/runtime_tests.rs`、`src/app/state/lx/tests.rs`、`src/event/session/tests.rs`、`src/ui/left_panel/tests/mod.rs`）**：
   - **复现回归测试**：模拟主 Agent 运行中（`lx.chat.status.streaming = true`）并打开后台管理面板（`lx.task = Some(TaskPage::default())`）：
     1. 验证 `lx.agent_state() == AgentState::Working`；
     2. 验证 `next_state_osc_sequence` 发射 `\x1b]777;lx-state;working\x07`；
     3. 验证终端屏幕仅含后台面板底栏（不含 `Working...`）但经 `feed_pane` 喂入 `OSC 777;lx-state;working` 后，`pane.agent.state` 仍保持 `AgentState::Working`，且 `left_panel::agent_items` 渲染绿实心 `●`；
   - **状态口径完备性测试**：逐项验证 `Lx::agent_state()` 对 `background_tasks > 0`、`btw` loading/compacting、`detail_rewind.is_executing()` 返回 `Working`，对 `chat.status.blocked_subagents > 0` 返回 `Blocked`，对 `main_stopped && agents.running_count() > 0` 仍返回 `Idle`；
   - **协议与清理边界测试**：
     - `OSC 777;lx-state;working|blocked|idle|none` 及非法值忽略；
     - 退出备用屏（`CSI ?1049l`）、切为非 `Lx` Agent、`update_pane_agent(..., None)`、`mark_pane_exited` 均清空 `terminal.lx_agent_state()`；
     - 未收到 `OSC 777;lx-state` 时，`poll_active_agents_with_tracker` 正确回退到终端尾行探测（兼容旧版 `lx`）。

3. **Flexoki Dark 阅读色板（`src/ui/style/tests.rs`、`src/ui/markdown_render/tests.rs`、`src/ui/markdown_render/code_block/tests.rs`、`src/ui/markdown_render/diagram/tests.rs`、`src/ui/markdown_render/table/tests.rs`）**：
   - 更新 `markdown_palette_is_flexoki_dark_truecolor` 锁定 V2 全部 12 个 Flexoki RGB 色值；
   - 更新 `step_roles_use_distinct_colors` 验证正文圆点使用 `md_read_body()`（`#cecdc3`）且与思考粉（`Indexed 218`）、工具绿（`Indexed 42`）两两互异；
   - 保持 `markdown_palette_is_disjoint_from_chat_steps` 与 `editor_palette_stays_ansi_and_independent_from_reading` 全绿；
   - 新增 `blockquote_keeps_quote_fg_over_flexoki_body` 与 `nested_emphasis_preserves_strong_fg_inside_italic` 回归测试；
   - 验证 `paint::draw_user_text` 与 `sticky::render_sticky_prompt_with_style` 普通文本前景为 `style::md_read_body().fg`。

### 5.2 全量校验命令

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

---

## 6. 风险与回滚措施

- **风险 1（既有断言依赖 `style::text()` / GitHub Dark Hex）**：`markdown_render` 各子模块测试（`code_block/tests.rs`、`diagram/tests.rs`、`hang_prefix/tests.rs`、`table.rs`、`style/tests.rs`）中存在若干断言期待 `style::text()` 或旧 GitHub Dark RGB，需在 Phase 3 逐一核对更新（只更新阅读渲染侧预期，绝不放宽结构隔离断言）。
- **风险 2（`src/app/state/lx.rs` 逼近 1000 行）**：当前已 998 行，改动期间若触及 1000 行上限，须将 `agent_state` 辅助或相关小段代码迁入已有子模块，严格守住 `<= 1000` 红线。
- **风险 3（旧版 `lx` 二进制兼容）**：若用户在已打开的终端里运行旧编译的 `lx`（不发 `OSC 777;lx-state`），`terminal.lx_agent_state()` 为 `None`，外层自动无缝回退到原有 `arbitrate_state` 尾行探测，零破坏性。
- **风险 4（浅色终端兼容性）**：Flexoki Dark 面向暗色/半透明暗底终端（符合用户当前环境）；`docs/standards/tui-design-requirements.md` 同步注明阅读色板为固定 Flexoki Dark TrueColor（延续既有 GitHub Dark 固定 TrueColor 规则）。
- **回滚**：三项改动完全模块化、无数据库迁移、无外部配置破坏，可按域独立回退。
