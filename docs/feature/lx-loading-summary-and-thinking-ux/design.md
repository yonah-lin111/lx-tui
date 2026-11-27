# lx Loading 栏、大折叠摘要与思考块 Markdown 隔行优化：设计方案

> 状态：**已合并至 `dev`（T1～T6 全部实施并通过 P0–P3 代码评审修复与验证，worktree 与特性分支已清理）**
> 日期：2026-11-27
> 项目：`/Users/yonah/projects/agent/lx-tui`
> 作用域：
> - `src/app/state/lx/chat/loading.rs`（新增）、`src/app/state/lx/chat.rs`、`src/app/state/lx/ask.rs`
> - `src/app/update/chat/loading.rs`、`src/app/update/chat/mod.rs`、`src/app/update/chat/session.rs`、`src/app/update/chat/rewind.rs`、`src/app/update/chat/steer.rs`、`src/app/update/chat/subagent.rs`、`src/app/update/chat/btw/events.rs`、`src/app/update/chat/detail_rewind.rs`、`src/app/update/chat/web.rs`、`src/app/update/chat/openclaw/*`、`src/event/chat/approval.rs`、`src/event/chat/steer.rs`
> - `src/ui/main_content/lx/chat_bar.rs`、`src/ui/main_content/lx/chat_bar/tests/*`、`src/ui/main_content/lx/tests/chat_bar_and_history.rs`
> - `src/ui/main_content/lx/grid.rs`、`src/ui/main_content/lx/ask/render.rs`、`src/ui/main_content/lx/history/tool/header.rs`、`src/ui/main_content/lx/history/tool_summary.rs`、`src/ui/main_content/lx/history/snapshot/steps.rs`、`src/ui/main_content/lx/history/tool_summary/tests.rs`、`src/ui/main_content/lx/history/tests/tool_summary/*`、`src/event/tests/lx_tool_summary.rs`
> - `src/ui/markdown_render.rs`、`src/ui/markdown_render/wrap.rs`（新增）、`src/ui/markdown_render/incremental.rs`、`src/ui/main_content/lx/history/snapshot.rs`、`src/ui/markdown_render/code_block/tests.rs`、`src/ui/markdown_render/thinking_spacing_tests.rs`（新增）、`src/ui/main_content/lx/history/tests/text_hit.rs`
> - `docs/standards/tui-design-requirements.md`
> 配套文档：[task.md](./task.md)

---

## 1. 背景与现状根因分析

本次优化聚焦 `src/ui/main_content/lx/` 相关的三项高频视觉与阅读体验问题：

### 1.1 问题一：输入框左上角 loading 区域过宽、文案高频闪切、token 逐帧狂跳

通过 `codegraph` 与 `codebase-memory-mcp` 核查当前实现（`src/ui/main_content/lx/chat_bar.rs`、`src/app/update/chat/loading.rs`、`src/app/state/lx/chat/usage.rs`）：

1. **无 3/4 宽度约束**：
   - `chat_bar.rs:519-525`（`draw_loading`）与 `chat_bar.rs:605-610`（`draw_task_loading`）均直接取 `limit = bar.right().saturating_sub(1)`、`available = limit.saturating_sub(x)`，占满几乎 100% 容器宽度。
   - 当计划步骤（`Todo`）或联网搜索词（`Searching the web: "..."`）较长时，loading 会横穿整行并把右侧的 `↓ jump to bottom` 挤掉，视觉缺乏留白。
2. **阶段文案无防抖与驻留，高频闪烁**：
   - `chat_bar.rs:282-353`（`activity_label_from_chat`）每一帧都直接从 `LxChat` 瞬时状态派生文案。
   - 在多步快速工具调用期间，瞬时状态在几十毫秒内剧烈抖动：`Thinking...` → 工具完成瞬间无 running 工具且思考已闭合掉回 `Working...` → 几十毫秒后下一工具开始切到 `Running tools...` → 再次掉回 `Working...` → 进入新一轮 `Thinking...`。肉眼呈现明显跳字闪烁。
3. **token 统计每帧实时重算且高频跳动**：
   - `chat_bar.rs:461` 每次绘制直接调用 `lx.chat.stream_output_tokens()`（`src/app/state/lx/chat/usage.rs:144-162`）。
   - 该方法既在渲染热路径上重复遍历整条流式消息的全部字符，又导致 `↓318 tok` → `↓320 tok` → `↓321 tok` 在 60fps 下持续闪跳，干扰视线。

### 1.2 问题二：消息列表大折叠（ToolSummaryHeader）单行截断吞掉末尾 `n failed`

核查 `src/ui/main_content/lx/history/tool_summary.rs` 与 `snapshot/steps.rs`：

1. `tool_summary.rs:340-374` 的 `fit_single_line` 将整条摘要强行压在 **1 行** 内（`snapshot/steps.rs:110` 硬编码 `rows: 1`、`card_rows: 1`）。
2. 当一组探索/执行步骤包含多种工具（如思考 + 读文件 + 搜索 + 多个 MCP + Shell 命令）或窗格较窄时，单行尾部直接被截成 `…`，**排在最末尾的 `· N failed`（红色）、`· N interrupted`（黄色）、`· N cancelled`（灰）被彻底吞掉**，用户无法在折叠态察觉失败步骤。

### 1.3 问题三：思考块（Reasoning）缺少 Markdown 块间空行，长思考退化为文字墙

核查 `src/ui/markdown_render.rs` 与 `src/ui/main_content/lx/history/snapshot.rs`：

1. `snapshot.rs:633-646` 中，`PartKind::Reasoning` 展开时调用 `markdown_render::render_wrapped(&part.content, width)`。
2. `markdown_render.rs:281` 中，块间距状态机 `should_insert_blank_line` 与代码块边框开关 `code_chrome` 绑定在同一个 `bool` 上：
   ```rust
   if code_chrome && should_insert_blank_line(state.prev_block, state.saw_blank_line, curr) {
       lines.push(MdLine::spans(0, Vec::new()));
   }
   ```
3. 由于思考块保持压暗无边框风格（`code_chrome = false`），导致源码中的段落空行 `\n\n`、标题、列表、引用、表格、代码块全部被压成 0 空行粘连在一起，长思考内容阅读困难。

---

## 2. 已确认边界与决策（Grill Me 结论）

| 编号 | 决策项 | 已确认方案 |
| :--- | :--- | :--- |
| **Q1** | **loading 3/4 宽度上限作用范围** | 约束 **整块 loading（动画文字 + 括号统计）的总宽度** 不超过容器宽度 `bar.width` 的 **3/4**（`bar.width * 3 / 4`），内部继续沿用「括号统计优先占位、超长时截断左侧文字补 `…`」策略；**主对话（`draw_loading`）与 BTW / Agents 编辑态（`draw_task_loading`）统一生效**。 |
| **Q2** | **loading 文案防抖 / 稳定切换策略** | 采用 **「普通阶段最小停留 1.5s + 兜底 `Working...` 不抢切 + 高优状态立刻切」**：<br>1. 普通阶段文案（`Thinking...` / `Running tools...` / `Searching the web...` / `Waiting for agents...` / `Running N external...` / `Working...`）一旦展示，至少稳定停留 **1500ms** 才允许切换到下一个普通阶段；<br>2. 已有具体阶段时，瞬时掉回 `Working...` 不立刻闪回，需在冷却到期后仍处于 `Working...` 才切回；<br>3. 高优状态（`Esc` 待命停止、`Compacting context...`、`Reconnecting...`、`Todo` 计划步骤变更）打破冷却立即展示；<br>4. 轮次开始、流结束、会话重置时立即清空驻留缓存。 |
| **Q3** | **token 统计定时刷新与首显时机** | 1. 耗时 `(Ns)` 保持每秒自然跳动；<br>2. 输出 token `↓xxx tok` 改为在 `advance_lx_loading` 中每 **2000ms** 采样一次并缓存至状态，渲染层只读缓存；<br>3. **首次显示等满首个 2s 周期**再出现（避免刚吐字就出现 `↓1 tok` 卡 2 秒），轮次开始/结束清空缓存。 |
| **Q4** | **大折叠最多 3 行排版与末尾状态保底** | 1. 大折叠头（折叠态 `» ` 与展开态 `« ` 统一）最多显示 **3 行**，第 2、3 行采用 **2 列悬挂缩进**（对齐第 1 行正文起点），优先按词/逗号边界自然折行；<br>2. 3 行以内完整显示、不省略；超过 3 行时，将所有异常状态后缀（`· N failed` / `· N interrupted` / `· N cancelled`）完整保底在第 3 行最末尾，仅裁切前面的步骤正文并在后缀之前补 `…`；<br>3. 点击命中面覆盖 1～3 行各自的可见文字区间（严格遵守「仅文字区可点击」规范）。 |
| **Q5** | **思考块 Markdown 隔行细节与范围** | 1. 将 `block_spacing` 从 `code_chrome` 拆分为独立开关，仅思考块（`PartKind::Reasoning`，涵盖主对话及子 Agent / BTW / External 详情页）启用 `block_spacing = true, code_chrome = false`；<br>2. 思考块继续保持压暗字体与无代码块边框 `▂`/`▎`，工具/汇报/Compact 卡片保持紧凑不变；<br>3. 因思考块内代码块无 `▂` 顶部留白，当 `block_spacing = true && !code_chrome` 时，代码块上方与相邻块同样隔开 **1 行空行**（上下对称各 1 行）。 |

---

## 3. 详细设计

### 3.1 模块一：lx 输入框上方 loading 优化

#### 3.1.1 架构与依赖方向守卫

遵循 `docs/standards/project-directory-structure.md`：
- `app/` 不得依赖 `ui/`；`ui/` 保持纯只读渲染，不得在绘制中修改状态或读取系统时钟；
- `src/app/state/lx/chat.rs` 当前已 937 行（逼近 1000 行生产上限），因此将 loading 展示稳定化状态机拆入独立子模块 **`src/app/state/lx/chat/loading.rs`**，`chat.rs` 仅挂字段与 `pub use`。

#### 3.1.2 数据结构与防抖/采样状态机（`src/app/state/lx/chat/loading.rs`）

```rust
//! lx loading 栏的阶段文案防抖与输出 token 定时采样状态机（纯状态，无 IO/UI 依赖）。

use super::{AssistantStepView, ChatMessageView, LxChat, RequestState, ToolDetailView, ToolStatus};

/// 普通阶段文案的最小驻留时长（毫秒）：防止工具/思考快速切换时跳字闪烁。
pub const LOADING_LABEL_MIN_DWELL_MS: i64 = 1_500;
/// 输出 token 估算值的定时采样间隔（毫秒）：首满 2 秒首次展示，之后每 2 秒刷新一次。
pub const LOADING_TOKEN_SAMPLE_INTERVAL_MS: i64 = 2_000;

/// 纯领域层的普通阶段枚举（不含高优直出态 Compacting / Reconnecting / Todo / StopArmed）。
///
/// 展示文案拼装由 `ui/main_content/lx/chat_bar.rs` 从 `ui::text` 映射，保持 `app -> ui` 零依赖。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadingPhase {
    Thinking,
    /// `(first_query, extra_count)`；查询词尚未解析出时为 `None`。
    SearchingWeb(Option<(String, usize)>),
    RunningTools,
    WaitingAgents,
    RunningExternal(usize),
    WaitingAgentsWithExternal(usize),
    Working,
}

impl LoadingPhase {
    /// 是否为兜底态 `Working`。
    pub fn is_fallback(&self) -> bool {
        matches!(self, Self::Working)
    }
}

/// 挂在 `LxChat` 上的 loading 展示稳定化状态（由 `advance_lx_loading` 按时钟推进，渲染层只读）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadingDisplayState {
    /// 当前驻留中的普通阶段（`None` 表示尚未经过首次 tick，渲染层回退瞬时派生）。
    pub phase: Option<LoadingPhase>,
    /// 当前 `phase` 开始展示的时间戳（ms）。
    pub phase_shown_at_ms: Option<i64>,
    /// 最近一次定时采样的输出 token 估算值（首满 2s 前或无输出时为 `None`）。
    pub sampled_output_tokens: Option<u64>,
    /// 最近一次完成 token 采样的时间戳（ms）。
    pub tokens_sampled_at_ms: Option<i64>,
    /// 本轮进入流式采样窗口的起始锚点（ms），用于首满 2s 后才首次出现 token 计数。
    pub tokens_anchor_ms: Option<i64>,
}

impl LoadingDisplayState {
    /// 重置全部缓存（新轮开始、流结束、会话重置、重载时调用）。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// 按当前时间戳推进普通阶段驻留状态；返回展示阶段是否发生变化。
    ///
    /// 规则：
    /// 1. 首次进入（`phase == None`）：立即锁定 `observed`；
    /// 2. `observed == current`：保持不变；
    /// 3. `current` 为兜底 `Working` 而 `observed` 为具体阶段（如刚开始流即进入 `Thinking`/`RunningTools`）：
    ///    立即切入具体阶段（避免开局卡 1.5s `Working...`），并从此刻开始计 1.5s 驻留；
    /// 4. `current` 为具体阶段且尚未满 `LOADING_LABEL_MIN_DWELL_MS`：保持 `current` 不变；
    /// 5. 满 `LOADING_LABEL_MIN_DWELL_MS` 后：切换到当前瞬时 `observed`（若此刻仍为 `Working` 则平滑回落 `Working`）。
    pub fn update_phase(&mut self, observed: LoadingPhase, now_ms: i64) -> bool {
        match &self.phase {
            None => {
                self.phase = Some(observed);
                self.phase_shown_at_ms = Some(now_ms);
                true
            }
            Some(current) if *current == observed => false,
            Some(current) => {
                let elapsed = self
                    .phase_shown_at_ms
                    .map_or(LOADING_LABEL_MIN_DWELL_MS, |at| now_ms.saturating_sub(at));
                // 开局从兜底 `Working` 首次进入具体阶段允许立即切入，后续具体阶段间切换均遵守 1.5s 驻留。
                let can_switch =
                    (current.is_fallback() && !observed.is_fallback())
                        || elapsed >= LOADING_LABEL_MIN_DWELL_MS;
                if can_switch {
                    self.phase = Some(observed);
                    self.phase_shown_at_ms = Some(now_ms);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// 按固定周期刷新输出 token 采样值；返回采样值是否发生变化。
    ///
    /// - `streaming == false` 时清空采样槽，避免上一轮 token 泄漏到纯子 agent 等待态；
    /// - 首次采样以 `turn_started_at_ms.unwrap_or(now_ms)` 为锚点，需经过完整
    ///   `LOADING_TOKEN_SAMPLE_INTERVAL_MS`（2s）后才首次写入 `sampled_output_tokens`；
    /// - 此后每满 2s 重新采样一次。
    pub fn update_output_tokens(
        &mut self,
        streaming: bool,
        turn_started_at_ms: Option<i64>,
        now_ms: i64,
        sample: impl FnOnce() -> Option<u64>,
    ) -> bool {
        if !streaming {
            let had = self.sampled_output_tokens.is_some()
                || self.tokens_sampled_at_ms.is_some()
                || self.tokens_anchor_ms.is_some();
            self.sampled_output_tokens = None;
            self.tokens_sampled_at_ms = None;
            self.tokens_anchor_ms = None;
            return had;
        }
        let anchor = *self
            .tokens_anchor_ms
            .get_or_insert_with(|| turn_started_at_ms.unwrap_or(now_ms));
        let last_ref = self.tokens_sampled_at_ms.unwrap_or(anchor);
        if now_ms.saturating_sub(last_ref) < LOADING_TOKEN_SAMPLE_INTERVAL_MS {
            return false;
        }
        let next = sample();
        self.tokens_sampled_at_ms = Some(now_ms);
        if self.sampled_output_tokens != next {
            self.sampled_output_tokens = next;
            true
        } else {
            false
        }
    }
}
```

**关键边界说明**：
- **为什么 `Working -> 具体阶段` 允许开局立即切入？**
  刚发出消息的 0~100ms 处于 `RequestState::Committing` 或流式第一帧前，瞬时态为 `Working`。若此时锁死 1.5s，用户发送消息后看到 1.5s `Working...` 才看到 `Thinking...` 或 `Searching the web...`。允许 `Working -> 具体阶段` 立即切入，同时保证**具体阶段之间**以及**具体阶段 → `Working`** 严格遵守 1.5s 驻留，既响应灵敏又彻底消除闪烁。
- **高优状态切换与驻留交互**：
  当 `Compacting` / `Reconnecting` / `Todo` / `Esc 待命` 生效时，`chat_bar::draw` 直接渲染高优文案，不读 `loading_display.phase`；当高优状态消失后，回到 `loading_display.phase`（已由 `advance_lx_loading` 持续同步）。
- **`ask` 暂停期间**：
  `advance_lx_loading` 在 `paused == true` 时不更新 `turn_elapsed_ms` 也不采样 `output_tokens`；恢复作答时 `AskState::compensate_turn_clock` 会把 `turn_started_at_ms` 前移扣除等待时长。我们同时在 `AskState::compensate_turn_clock` 里将 `loading_display.tokens_anchor_ms` 与 `tokens_sampled_at_ms` 同步平移 `waited_ms`（若存在），确保暂停 10 秒恢复后不会因时钟差立即触发异常采样。

#### 3.1.3 阶段派生唯一真相（从 `chat_bar.rs` 下沉至 `app/state/lx/chat/loading.rs`）

将原本在 `chat_bar.rs:299-400` 的 `current_streaming_message` 与普通阶段判定下沉到 `LxChat::derive_loading_phase(&self, running_agents: bool, running_external: usize) -> LoadingPhase`，供 `advance_lx_loading`（写缓存）与 `chat_bar.rs`（缓存为空时兜底）共用同一份逻辑，消除双份代码漂移：

```rust
impl LxChat {
    /// 清空 loading 阶段驻留与 token 采样缓存。
    pub fn reset_loading_display(&mut self) {
        self.loading_display.reset();
    }

    /// 按当前聊天状态派生瞬时普通阶段（不含高优直出态 Compacting / Reconnecting / Todo）。
    pub fn derive_loading_phase(
        &self,
        running_agents: bool,
        running_external: usize,
    ) -> LoadingPhase {
        let Some(message) = self.current_streaming_message_for_loading() else {
            return match (running_agents, running_external) {
                (true, 0) => LoadingPhase::WaitingAgents,
                (true, ext) => LoadingPhase::WaitingAgentsWithExternal(ext),
                (false, ext) if ext > 0 => LoadingPhase::RunningExternal(ext),
                (false, _) => LoadingPhase::Working,
            };
        };
        if message.tools().any(|call| {
            matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
                && call.name == "wait_agent"
        }) {
            return LoadingPhase::WaitingAgents;
        }
        if running_external > 0
            && message.tools().any(|call| {
                matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
                    && matches!(
                        call.detail.as_deref(),
                        Some(ToolDetailView::Hybrid(view)) if view.action == "wait"
                    )
            })
        {
            return LoadingPhase::RunningExternal(running_external);
        }
        if let Some(call) = message.tools().find(|call| {
            matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
                && call.name == crate::chat::tools::web_search::WEB_SEARCH_TOOL
        }) {
            let query = match call.detail.as_deref() {
                Some(ToolDetailView::WebSearch(view)) => view
                    .queries
                    .first()
                    .map(|q| (q.clone(), view.queries.len().saturating_sub(1))),
                _ => None,
            };
            return LoadingPhase::SearchingWeb(query);
        }
        if message
            .tools()
            .any(|call| matches!(call.status, ToolStatus::Pending | ToolStatus::Running))
        {
            return LoadingPhase::RunningTools;
        }
        if running_agents && running_external > 0 {
            return LoadingPhase::WaitingAgentsWithExternal(running_external);
        }
        if running_agents {
            return LoadingPhase::WaitingAgents;
        }
        if running_external > 0 {
            return LoadingPhase::RunningExternal(running_external);
        }
        match message.steps.last() {
            Some(AssistantStepView::Part { part, .. }) if part.reasoning_open() => {
                LoadingPhase::Thinking
            }
            _ => LoadingPhase::Working,
        }
    }

    /// 定时推进阶段驻留与输出 token 采样（供 `advance_lx_loading` 在事件循环内调用）。
    pub fn tick_loading_display(
        &mut self,
        now_ms: i64,
        running_agents: bool,
        running_external: usize,
        sample_tokens: bool,
    ) -> bool {
        let observed = self.derive_loading_phase(running_agents, running_external);
        let phase_changed = self.loading_display.update_phase(observed, now_ms);
        let turn_started = self.turn_started_at_ms;
        let tokens_changed = self.loading_display.update_output_tokens(
            sample_tokens,
            turn_started,
            now_ms,
            || self.stream_output_tokens(),
        );
        phase_changed || tokens_changed
    }
}
```

#### 3.1.4 生命周期重置点清单

为确保绝不残留上一轮或旧会话的 loading 文案与 token 计数，在所有设置/清除 `turn_started_at_ms` 或 `turn_elapsed_ms` 的入口同步调用 `chat.reset_loading_display()`：
1. `LxChat::new` / `LxChat::reset_session_view`（`src/app/state/lx/chat.rs`）
2. `on_turn_committed` / `on_stream_finished`（`src/app/update/chat/mod.rs`）
3. `on_session_loaded_full`（`src/app/update/chat/session.rs`）
4. `on_session_reloaded`（`src/app/update/chat/rewind.rs`）
5. `on_report_batch_committed`（`src/app/update/chat/subagent.rs`）
6. `deliver` / `apply_steer_segment`（`src/event/chat/steer.rs`）
7. OpenClaw：`dispatch_openclaw_message`、`send_to_bound_session`、`on_openclaw_remote_attachment_rejected`、`on_openclaw_history_loaded`、`on_rpc_result`、`on_chat_terminal`（`src/app/update/chat/openclaw*.rs`）
8. `advance_lx_loading`（`src/app/update/chat/loading.rs`）：
   - 主聊天：当 `streaming || agents_running || external_running` 且 `!paused` 时调用 `target.lx.chat.tick_loading_display(now_ms, agents_running, external_running_count, target.lx.chat.status.streaming)`；
   - 当主聊天进入空闲且无运行中代理（`!streaming && !compacting && !agents_running && !external_running`）时，如 `loading_display.phase.is_some()` 或 `sampled_output_tokens.is_some()` 则自动复位；
   - 运行中的子 agent（`run.chat`）与 BTW 线程（`thread.chat`）同样调用 `tick_loading_display(now_ms, false, 0, false)`，让子面板编辑态 loading 同步获得 1.5s 防抖能力。

#### 3.1.5 3/4 宽度上限计算与渲染改造（`src/ui/main_content/lx/chat_bar.rs`）

1. **统一宽度上限公式**：
   ```rust
   /// loading 区域允许占用的最大显示列宽：不超过容器宽度的 3/4（向下取整）。
   fn loading_max_width(bar_width: u16) -> u16 {
       u16::try_from(usize::from(bar_width).saturating_mul(3) / 4).unwrap_or(u16::MAX)
   }
   ```
   - 起点 `x = bar.x.saturating_add(1)`（保留左侧 1 列呼吸空档）；
   - 右侧绝对边界 `bar_limit = bar.right().saturating_sub(1)`；
   - loading 可用宽度：
     ```rust
     let available = bar_limit
         .saturating_sub(x)
         .min(loading_max_width(bar.width));
     let limit = x.saturating_add(available);
     ```
   - **典型宽度验证**：
     - `bar.width = 80` → `bar_limit - x = 78`，`loading_max_width = 60` → `available = 60`，`limit = x + 60`（右侧至少留出 19 列空白，完整容纳 `↓ jump to bottom` 16 列 + 1 列右边距！）。
     - `bar.width = 40` → `bar_limit - x = 38`，`loading_max_width = 30` → `available = 30`。
     - `bar.width = 4` → `bar_limit - x = 2`，`loading_max_width = 3` → `available = 2`（不越界）。
     - `bar.width = 0..=2` → `x >= bar_limit`，直接返回 `x`，不绘制、不 panic。
2. **`draw_loading` 与 `draw_task_loading` 共用同一套 `available` / `limit`**：
   - `draw_loading` 中 `budget = title_budget(available, stats_width, stop_armed)`，文字绘制上限为 `x + budget`，统计绘制上限为 `limit`（即 `x + available`）。整个 loading（文字 + 间距 + 统计）绝对不超过 `bar.width * 3 / 4`！
   - `draw_task_loading` 同样将 `limit` 夹取到 `x.saturating_add(bar_limit.saturating_sub(x).min(loading_max_width(bar.width)))`，并在有 `elapsed_ms` 统计时严格使用相同的 `title_budget(available, stats_width, false)`，让 BTW / Agents 面板与主对话视觉口径完全统一。
3. **文案与 token 读取（纯只读）**：
   - `activity_label_from_chat` 保持高优判定顺序：`Reconnecting` → `Todo` → 普通阶段优先读 `chat.loading_display.phase`（`Some` 时直接映射为 `ActivityLabel`；`None` 时回退 `chat.derive_loading_phase(...)`）。
   - `chat_bar.rs:460-462` 改为：
     ```rust
     } else if lx.chat.status.streaming {
         text::chat::stream_stats_label(
             lx.chat.turn_elapsed_ms,
             lx.chat.loading_display.sampled_output_tokens,
         )
     }
     ```
   - 渲染层零全量字符遍历、零状态修改。

---

### 3.2 模块二：lx 消息列表大折叠最多 3 行 + 末尾异常状态保底

#### 3.2.1 核心排版契约

大折叠头由三部分逻辑段构成（与当前 `build_segments` 同源）：
1. **前缀段（2 列）**：`» `（折叠）或 `« `（展开），样式按 `summary_prefix`（运行中呼吸脉冲 / 静止压暗）；
2. **正文段（`body`）**：`Thought for 4.0s, read 5 files, searched for 3 patterns, called codegraph 2 times, ran 2 shell commands`（运行中末尾带 `…`），样式 `style::muted()`；
3. **异常后缀段（`tail_segments`，可为空）**：按固定顺序拼装：
   - 若 `stats.failed > 0`：` · ` (`muted`) + `{n} failed` (`style::agent_fail()`)
   - 若 `stats.interrupted > 0`：` · ` (`muted`) + `{n} interrupted` (`style::agent_warn()`)
   - 若 `stats.cancelled > 0`：` · ` (`muted`) + `{n} cancelled` (`style::muted()`)

**排版约束常量**：
```rust
/// 大折叠摘要头最多展示行数。
const MAX_SUMMARY_LINES: usize = 3;
/// 第 2、3 行的悬挂缩进列数（与第 1 行 `» ` / `« ` 宽度对齐）。
const CONTINUATION_INDENT: u16 = 2;
```

#### 3.2.2 多行折行与第 3 行末尾保底算法（`src/ui/main_content/lx/history/tool_summary.rs`）

为保证 **行数计算（`header_rows`）、点击命中列区间（`header_row_cols`）、实际绘制（`draw_header`）** 100% 同源，统一收口到唯一纯布局函数 `layout_header_lines(...) -> Vec<SummaryLine>`：

```rust
/// 排版后的一行摘要：左缩进列数 + 该行带样式分段（总宽度 <= width）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SummaryLine {
    indent: u16,
    segments: Vec<Segment>,
}

impl SummaryLine {
    /// 该行实际文字覆盖的列区间 `(start_col, end_col)`（左闭右开）；空行返回 `None`。
    fn cols(&self, width: u16) -> Option<(u16, u16)> {
        let text_w = u16::try_from(segments_char_cols(&self.segments)).unwrap_or(u16::MAX);
        if text_w == 0 {
            return None;
        }
        let start = self.indent.min(width);
        let end = start.saturating_add(text_w).min(width);
        (end > start).then_some((start, end))
    }
}
```

**详细排版算法 `wrap_summary(prefix, body, tail_segments, width: u16) -> Vec<SummaryLine>`**：

1. **退化宽度处理**：
   - `width == 0` → 返回空 `Vec`；
   - `width <= CONTINUATION_INDENT`（极窄 1~2 列）→ 退化为单行 `fit_single_line(all_segments, width)`，绝不因 `width - indent == 0` 死循环。
2. **行宽预算**：
   - 第 1 行：绘制 `prefix`（2 列）+ 正文起于第 2 列，有效内容宽 `body_width = usize::from(width) - 2`；
   - 第 2、3 行：`indent = 2`，有效内容宽同样为 `body_width = usize::from(width) - 2`！
   - 注意：3 行的正文可用宽度完全一致（均为 `body_width`），逻辑极其干净对称！
3. **无截断试排（判断是否 ≤ 3 行）**：
   - 将所有非前缀内容按原子 token 流拆分为 `Vec<StyledToken>`（词、空格、逗号后空白；对于 `tail_segments`，每个状态后缀如 `· 2 failed` 视为不可拆散或尽量整段保留的后缀序列）；
   - 按贪心词边界折行（单词本身超过 `body_width` 时按字符显示列硬断，宽字符 CJK 绝不半写），得到自然行列表 `natural_lines`；
   - **若 `natural_lines.len() <= MAX_SUMMARY_LINES`**：
     - 直接输出这 `1..=3` 行（第 0 行前加 `prefix` 且 `indent = 0`，第 `1..` 行 `indent = 2`），**零省略、完整显示**！
4. **超过 3 行时的末尾状态保底（核心算法）**：
   - 若 `tail_segments` 为空（无 failed / interrupted / cancelled）：
     - 取前 2 行自然折行结果，第 3 行将剩余正文按 `body_width - 1` 列安全截断（保留完整宽字符、去除尾随多余空格与悬空逗号）并补 `…`（若正文末尾原本已是运行中 `…` 则不重复叠加 `……`）。
   - 若 `tail_segments` 非空（存在 `· N failed` / `· N interrupted` / `· N cancelled`）：
     - 计算 `tail_width = segments_char_cols(&tail_segments)`；
     - **情况 A：`tail_width <= body_width`**（绝大多数正常/中等宽度窗格）：
       - 保留自然折行的第 1、2 行（只从 `body` 折行，不含 `tail_segments`）；
       - 第 3 行预留尾部 `tail_width` 列给完整 `tail_segments`，剩余给第 3 行正文的预算为 `line3_body_budget = body_width - tail_width`：
         - 若 `line3_body_budget >= 2`：从第 3 行起始位置截取至多 `line3_body_budget - 1` 列正文（去掉末尾空格/悬空逗号）+ 补 `…`（`style::muted()`）+ 拼接完整 `tail_segments`；
         - 若 `line3_body_budget == 1`：放 `…` + 完整 `tail_segments`；
         - 若 `line3_body_budget == 0`：在第 2 行末尾把最后 1 列腾出给 `…`（如第 2 行正文被截断），第 3 行直接顶齐 `indent = 2` 放置完整 `tail_segments`（去掉最前导的 `" · "` 改用紧接或保留 `"· "`，保证不出现孤立前导空格）。
       - **视觉效果检查**：
         - `» Thought for 4.0s, read 5 files, searched`
         - `  for 3 patterns, called codegraph 2 times,`
         - `  called codebase-memory… · 2 failed`
         - `· 2 failed` 始终以醒目的红色完整固定在最后一行最末尾，绝不省略！
     - **情况 B：`tail_width > body_width`**（极端窄窗格，例如宽 18 列但同时有 `· 1 failed · 1 interrupted · 1 cancelled` 共 35 列）：
       - 先保留第 1 行正文前缀（带 `…`），把剩余的第 2、3 行预算全部优先分配给 `tail_segments` 做折行（优先保证 `failed` 在前且完整），绝不越界、绝不 panic！

#### 3.2.3 快照、缓存、点击命中与滚动锚点联动

1. **`src/ui/main_content/lx/history/tool_summary.rs` 公开接口升级**：
   - 新增 `pub(crate) fn header_row_cols(source, message_index, first_step, count, expanded, width) -> Vec<Option<(u16, u16)>>`：调用 `layout_header_lines`，返回每一行的 `(start_col, end_col)` 列表（长度 `0..=3`）；
   - `draw_header` 遍历 `layout_header_lines` 逐行绘制（`x = rect.x.saturating_add(line.indent)`，`avail = rect.width.saturating_sub(line.indent)`），每行推进 `*row_index += 1`（与快照 `rows` 严格 1:1 一致！）。
2. **`src/ui/main_content/lx/history/snapshot/steps.rs`（`emit_summary_header`）**：
   ```rust
   let row_cols = tool_summary::header_row_cols(
       source,
       message_index,
       first_step,
       count,
       expanded,
       self.width,
   );
   let header_rows = row_cols.len().max(1);
   let header = self.block(
       header_key,
       BlockSource::ToolSummaryHeader {
           message_index,
           first_step,
           anchor_step,
           count,
           expanded,
       },
       header_start,
       || BlockPaint::Legacy {
           rows: header_rows,
           spans: Vec::new(),
       },
   );
   if row_cols.iter().any(Option::is_some) {
       self.snapshot.cards.push(CardRegion {
           kind: CardKind::ToolSummary {
               message_id: message.id.clone(),
               anchor_call_id: anchor_call_id.to_string(),
               expanded,
           },
           card_start: header_start,
           card_rows: header.rows,
           card_cols: CardCols::Text(row_cols),
           clickable: true,
       });
   }
   self.rows += header.rows;
   blocks.push(header);
   ```
   - **关键不变量核查**：
     - `BlockKey` 已包含 `width: self.width` 与 `tool_summary_header_signature(...)`：窗口宽度改变或组内步骤/状态变化时缓存自动重建，`header.rows` 永远与 `draw_header` 推进的行数严格相等；
     - 当 `self.width == 0` 时，`draw_header` 不推进 `*row_index`，需保证 `header_rows` 与 `draw_header` 在 `width == 0` 时口径一致（若 `row_cols.is_empty()` 且 `self.width == 0`，`rows = 0`；常规宽度至少 1 行）；
     - `CardCols::Text(row_cols)` 天然支持多行按行独立命中：第 1 行可点 `0..end0`，第 2 行可点 `2..end1`（前 2 列悬挂缩进空白不可点，行尾空白不可点），第 3 行可点 `2..end2`；
     - `anchor.rs:109` 已有 `let offset = anchor.offset.min(block.rows.saturating_sub(1));`，当大折叠在流式过程中从 1 行长到 2 行或 3 行时，阅读锚点自动保持稳定不跳屏！

---

### 3.3 模块三：lx 思考内容添加与正文一致的 Markdown 隔行逻辑

#### 3.3.1 解耦 `block_spacing` 与 `code_chrome`（`src/ui/markdown_render.rs`）

当前 `markdown_render.rs` 的渲染选项只有 `(expand_rules: bool, code_chrome: bool)`，将其升级为清晰的纯值结构（或显式三布尔参数）：

```rust
/// Markdown 块级渲染选项：将代码块装饰边框与块级垂直间距解耦。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderOptions {
    /// 是否将 `---`/`***`/`___` 拉满为整行 `─` 横线（工具卡片/汇报为 false）。
    expand_rules: bool,
    /// 是否为代码块绘制 `▂` 顶边、`▎ <lang> [❐]` 头部与 `▎` 左栏（仅助手正文为 true）。
    code_chrome: bool,
    /// 是否启用顶层块与列表的垂直空行规则（助手正文与思考块为 true；工具/汇报/Compact 为 false）。
    block_spacing: bool,
}
```

对外 API 保持完全向后兼容，并新增 `render_wrapped_spaced` 专供思考块使用：

```rust
/// 与 [`render_wrapped`] 相同，但启用与助手正文一致的块级/列表垂直空行规则
/// （不绘制代码块 `▂`/`▎` 边框与 `[❐]` 复制按钮）。
///
/// 供 `lx` 聊天历史的思考块（`PartKind::Reasoning`，含主对话与子 Agent / BTW 详情页）使用；
/// 工具/汇报/Compact 卡片继续使用 [`render_wrapped_literal_rules`] 保持紧凑。
pub fn render_wrapped_spaced(source: &str, width: u16) -> Vec<MdLine> {
    render_wrapped_with_options(
        source,
        width,
        RenderOptions {
            expand_rules: true,
            code_chrome: false,
            block_spacing: true,
        },
    )
}
```

各入口映射矩阵：

| 公开函数 | `expand_rules` | `code_chrome` | `block_spacing` | 调用方 |
| :--- | :---: | :---: | :---: | :--- |
| `render_wrapped_code_blocks` | `true` | `true` | `true` | 助手正文（`PartKind::Text`） |
| `IncrementalMarkdownState` | `true` | `true` | `true` | 助手流式正文 |
| `render_wrapped_spaced`（新增） | `true` | `false` | `true` | **思考块（`PartKind::Reasoning`）** |
| `render_wrapped` | `true` | `false` | `false` | External 空态摘要 / 紧凑回归测试 |
| `render_wrapped_literal_rules` | `false` | `false` | `false` | 工具卡片 / 子 Agent 汇报 / Compact 摘要 |
| `render` | `true` | `false` | `false` | 不折行静态渲染与单测 |

#### 3.3.2 无 `▂` 顶边时的代码块间距修正

检查 `should_insert_blank_line`（`src/ui/markdown_render.rs:289-347`）：

```rust
fn transition_block(
    state: &mut ParserState,
    curr: PrevBlock,
    opts: RenderOptions,
    lines: &mut Vec<MdLine>,
) {
    if opts.block_spacing
        && should_insert_blank_line(state.prev_block, state.saw_blank_line, curr, opts.code_chrome)
    {
        lines.push(MdLine::spans(0, Vec::new()));
    }
    state.prev_block = Some(curr);
    state.saw_blank_line = false;
}

fn should_insert_blank_line(
    prev: Option<PrevBlock>,
    saw_blank_line: bool,
    curr: PrevBlock,
    code_chrome: bool,
) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    match curr {
        // 助手正文代码块自带 `▂` 顶边（上半截 7/8 留白），仅相邻双代码块补空行；
        // 思考块无 `▂` 顶边，代码块上方与任意前驱块统一隔 1 行，避免代码行与上文粘连。
        PrevBlock::CodeBlock => !code_chrome || prev == PrevBlock::CodeBlock,
        // 其余全部规则（Heading / Table / Diagram / Rule / Quote / ListItem / Paragraph）与正文 100% 一致！
        ...
    }
}
```

#### 3.3.3 思考块接入点（`src/ui/main_content/lx/history/snapshot.rs`）

仅需修改 `snapshot.rs:633-646` 一处：
```rust
crate::chat::events::PartKind::Reasoning => BlockPaint::Thinking {
    body: if super::cache::reasoning_body_visible(
        history,
        message_index,
        step_index,
    ) {
        markdown_render::render_wrapped_spaced(
            &part.content,
            width.saturating_sub(super::thinking_body_indent(width)),
        )
    } else {
        Vec::new()
    },
},
```

**全链路安全性校验**：
1. **首行 `└─` 连接符**：`should_insert_blank_line` 在 `prev == None` 时恒返回 `false`，保证思考正文第 0 行永远是非空内容行，`draw_thinking`（`thinking.rs:100`）在 `offset == 0` 绘制的 `└─` 绝不会落到空行上；
2. **末尾无多余空行**：空行仅在下一个非空块产出前推入，末尾不产生尾部空行，不会与 `Builder::spacer()` 的步骤间空行叠加成双空行；
3. **点击命中**：`paint.rs:509-526` 的 `thinking_body_cols` 对空行 `MdLine::spans(0, Vec::new())` 返回 `None`，点击空行不会误触折叠，完全遵守「仅文字区可点击」原则；
4. **选区复制**：空行在 `Grid` 中自然为空白行，拖拽选区复制时保留段落间空行，复制后的思考文本可读性同步提升；
5. **覆盖全部思考视图**：主对话历史、Agents 子 Agent 详情页、BTW 线程详情页、External 详情页均通过同一个 `history::snapshot::Builder::build_step` 渲染 `PartKind::Reasoning`，一处修改全站生效。

---

## 4. 单文件行数与代码规范核查

| 文件 | 变更前行数 | 预计变更后行数 | 上限检查（生产 ≤ 1000） |
| :--- | :---: | :---: | :---: |
| `src/app/state/lx/chat/loading.rs`（新增） | 0 | ~160 | 通过 |
| `src/app/state/lx/chat.rs` | 937 | ~945 | 通过 |
| `src/app/update/chat/loading.rs` | 263 | ~300 | 通过 |
| `src/ui/main_content/lx/chat_bar.rs` | 923 | ~895（下沉阶段派生后净减） | 通过 |
| `src/ui/main_content/lx/history/tool_summary.rs` | 418 | ~580 | 通过 |
| `src/ui/main_content/lx/history/snapshot/steps.rs` | 428 | ~440 | 通过 |
| `src/ui/markdown_render.rs` | 973 | ~990 | 通过 |

全部生产文件严格 ≤ 1000 行，无 `unwrap()` / `expect()`，用户可见文案继续统一来自 `ui::text`，保持纯状态 / 纯渲染边界。

---

## 5. 受影响的既有测试与新增测试方案

### 5.1 既有测试适配点

1. **`src/ui/main_content/lx/chat_bar/tests/layout.rs`** & **`chat_bar/tests.rs`**：
   - `with_stats` 需同步填充 `lx.chat.loading_display.sampled_output_tokens = Some(320)`（与定时采样口径一致）；
   - `long_todo_keeps_the_full_stats` / `width_for_stats_only_hides_the_text` / `width_equal_to_stats_shows_full_stats_only` / `single_column_budget_draws_only_the_ellipsis`：原先按 `bar.width - 2` 计算预算，需适配 3/4 上限公式 `(bar.width - 2).min(bar.width * 3 / 4)`。
2. **`src/ui/main_content/lx/tests/chat_bar_and_history.rs`**：
   - `loading_stats_follow_the_label_with_seconds_and_output_tokens`：原测试未调用 `advance_lx_loading`，需补充采样触发（或填充 `sampled_output_tokens`）以验证定时采样后的展示格式。
3. **`src/ui/main_content/lx/history/tool_summary/tests.rs`**：
   - 原 `fit_single_line_and_header_cols_handle_narrow_widths_and_cjk` 断言单行截断，需按 3 行排版与 `header_row_cols` 更新，并保留极窄宽度与宽字符边界测试。
4. **`src/ui/main_content/lx/history/tests/tool_summary/`**：
   - 核对断言 `header_cols` / 单行截断的用例，确保多行与宽屏单行（不超宽时仍为 1 行）全部通过。

### 5.2 新增测试覆盖矩阵

1. **loading 3/4 宽度上限（`src/ui/main_content/lx/chat_bar/tests/layout.rs` & `task_panel.rs`）**：
   - 80 列宽窗格下长 todo / 长 web search 文案 + 统计总占宽严格 `<= 60` 列（3/4），且右侧 `↓ jump to bottom` 不被挤掉；
   - BTW / Agents 面板 `draw_task_loading` 长文案（含 compact 耗时统计）同样严格 `<= bar.width * 3 / 4`；
   - 极窄宽度（0..=16 列）不越界、不拆半宽字符、不 panic。
2. **loading 文案防抖与高优直切（`src/app/state/lx/chat/loading/tests.rs` 或 `src/app/update/chat/loading/tests.rs`）**：
   - `Working -> Thinking` 开局立即切入；
   - `Thinking` 进入后 300ms 切 `RunningTools`、500ms 掉回 `Working`、900ms 再切 `RunningTools` → 全程稳定保持 `Thinking`，无跳字；
   - 满 1500ms 后平滑切到当前瞬时阶段 `RunningTools`，随后再驻留 1500ms；
   - 满 1500ms 后若瞬时态仍为 `Working` 则平滑回落 `Working`；
   - 高优态 `Esc 待命` / `Compacting` / `Reconnecting` / `Todo` 变更在 1500ms 冷却内立即展示，不受阻塞；
   - 轮次结束 / `reset_session_view` 后驻留状态彻底清空。
3. **token 统计每 2 秒采样（`src/app/update/chat/loading/tests.rs`）**：
   - 0s~1.9s 有流式字符产出时，`sampled_output_tokens` 仍为 `None`（不出现 `↓1 tok`）；
   - 满 2.0s 时首次采样写入当前估算值；
   - 2.1s~3.9s 继续产出字符，缓存值保持不变；
   - 满 4.0s 时刷新为新估算值；
   - `ask` 暂停期间不推进采样，恢复作答并补偿时钟后按实际流式耗时正常采样；
   - 流结束后清空采样值。
4. **大折叠 3 行排版与末尾状态保底（`src/ui/main_content/lx/history/tool_summary/tests.rs` & `history/tests/tool_summary/`）**：
   - 短摘要仍为 1 行，与既有行为一致；
   - 中等摘要折成 2~3 行，第 2/3 行带 2 列悬挂缩进对齐正文起点，无省略号；
   - 超长摘要 + `· 2 failed` 超过 3 行时：严格 3 行，正文尾部截断补 `…`，`· 2 failed` 红色完整保留在第 3 行末尾；
   - 同时存在 `· 1 failed · 2 interrupted · 1 cancelled` 超出 3 行时，三者全部完整保留在末尾；
   - 折叠态 `» ` 与展开态 `« ` 高度与折行完全一致；
   - 多行点击命中测试：点击第 1/2/3 行文字区间均命中 `CardTarget::ToolSummary`，点击第 2/3 行左侧 2 列悬挂空白或行尾空白不命中；
   - CJK 中文 MCP 服务名在 3 行截断边界与折行处不切半个宽字符，极窄宽度（width = 0/1/2/8）不 panic。
5. **思考块 Markdown 隔行（`src/ui/markdown_render/code_block/tests.rs` & `src/ui/main_content/lx/history/tests/`）**：
   - `render_wrapped_spaced` 对段落 `\n\n`、标题、紧凑/松散列表、子列表退出、引用、表格、分割线产出与 `render_wrapped_code_blocks` 一致的块间空行；
   - `render_wrapped_spaced` 对代码块不绘制 `▂`/`▎`/`[❐]`，且代码块上下两侧均与相邻块隔开 1 行空行；
   - 块首不产出前导空行、块尾不产出尾随空行；
   - 思考块展开渲染端到端测试：首行 `└─` 落在正文首行、段间空行不触发 `thinking_body_cols` 误命中（点空行不折叠），且保持压暗样式；
   - 工具卡片 / 汇报卡（`render_wrapped_literal_rules`）与 `render_wrapped` 依然保持紧凑无空行（非回归守卫）。

---

## 6. 风险与注意事项

1. **既有测试对单行 / 全宽的隐式依赖**：`chat_bar/tests/layout.rs` 与 `tool_summary/tests.rs` 中多处测试按旧口径断言了精确列号或行数，改动前需逐条核对是“旧设计断言”还是“不变量断言”，不能误删真正的回归保护（如宽字符安全、Esc 待命优先）。
2. **`width == 0` 行数一致不变量**：`emit_summary_header` 的 `header.rows` 与 `draw_header` 推进的 `*row_index` 必须在任意宽度（含 `0`、`1`、`2`）下严格相等，否则会破坏 `history` 视图行号与滚动条高度。
3. **跨线程与纯渲染边界**：`loading_display` 的所有写入必须严格发生在事件循环的 `app::update` 中，`chat_bar::draw` 只读 `&Lx`，绝不调用 `Instant::now()` / `db::now_ms()`。
4. **文档同步**：改动完成后需同步更新 `docs/standards/tui-design-requirements.md` 中对 lx loading 栏、大折叠摘要行及思考块 Markdown 排版的描述，保持规范文档与实现一致。
