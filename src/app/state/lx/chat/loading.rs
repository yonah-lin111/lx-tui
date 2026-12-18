//! lx loading 栏的阶段文案防抖与输出 token 定时采样状态机（纯状态，无 IO/UI 依赖）。

use super::{AssistantStepView, ChatMessageView, LxChat, RequestState, ToolDetailView, ToolStatus};
use crate::app::state::ToolCallView;

/// 普通阶段文案的最小驻留时长（毫秒）：防止工具/思考快速切换时跳字闪烁。
pub const LOADING_LABEL_MIN_DWELL_MS: i64 = 1_500;
/// 输出 token 估算值的定时采样间隔（毫秒）：首满 2 秒首次展示，之后每 2 秒刷新一次。
pub const LOADING_TOKEN_SAMPLE_INTERVAL_MS: i64 = 2_000;

/// 纯领域层的普通阶段枚举（不含高优直出态 Compacting / Reconnecting / Todo / StopArmed）。
///
/// 展示文案拼装由 `ui/main_content/lx/chat_bar.rs` 从 `ui::text` 映射，保持 `app -> ui` 零依赖。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadingPhase {
    /// 当前 assistant 最后一步是开放思考块。
    Thinking,
    /// 联网搜索进行中；`(first_query, extra_count)`，查询词未解析出时为 `None`。
    SearchingWeb(Option<(String, usize)>),
    /// 当前活跃工具均为读取类（`read` / `read_resource` / 代码片段读取）。
    Reading,
    /// 当前活跃工具均为检索/图查询/只读检查类。
    Searching,
    /// 当前活跃工具为可明确辨识的测试/检查命令（如 `cargo test` / `cargo clippy`）。
    RunningChecks,
    /// 当前 assistant 有其他或混合 Pending/Running 工具。
    RunningTools,
    /// 子 agent 仍在后台运行（或正在等待 `wait_agent`）。
    WaitingAgents,
    /// 外部 ACP agent 仍在后台运行（含运行数）。
    RunningExternal(usize),
    /// 子 agent 与外部 ACP agent 同时运行。
    WaitingAgentsWithExternal(usize),
    /// 普通生成或兜底阶段（阶段不明确或尚未开始）。
    Working,
}

impl LoadingPhase {
    /// 是否为兜底态 `Working`。
    pub fn is_fallback(&self) -> bool {
        matches!(self, Self::Working)
    }

    /// 是否为同一阶段的实时计数变更（如并发外部 ACP agent 数量变化）。
    ///
    /// 同类计数更新立即生效，同时保留原驻留起点，避免频繁计数变更无限延长驻留。
    fn is_same_phase_count_update(&self, next: &Self) -> bool {
        matches!(
            (self, next),
            (Self::RunningExternal(_), Self::RunningExternal(_))
                | (
                    Self::WaitingAgentsWithExternal(_),
                    Self::WaitingAgentsWithExternal(_)
                )
        )
    }

    /// 是否为同类阶段的参数细化（无查询词的联网搜索补全出具体查询词）。
    fn is_query_refinement(&self, next: &Self) -> bool {
        matches!(
            (self, next),
            (Self::SearchingWeb(None), Self::SearchingWeb(Some(_)))
        )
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

    /// 是否持有任意非空展示缓存。
    pub fn is_active(&self) -> bool {
        self.phase.is_some()
            || self.phase_shown_at_ms.is_some()
            || self.sampled_output_tokens.is_some()
            || self.tokens_sampled_at_ms.is_some()
            || self.tokens_anchor_ms.is_some()
    }

    /// 补偿 `ask` / 审批等待时长：同步平移阶段驻留与 token 采样锚点，避免恢复瞬间触发跳变。
    pub fn compensate_clock(&mut self, paused_ms: i64) {
        if paused_ms <= 0 {
            return;
        }
        if let Some(shown_at) = self.phase_shown_at_ms.as_mut() {
            *shown_at = shown_at.saturating_add(paused_ms);
        }
        if let Some(sampled_at) = self.tokens_sampled_at_ms.as_mut() {
            *sampled_at = sampled_at.saturating_add(paused_ms);
        }
        if let Some(anchor) = self.tokens_anchor_ms.as_mut() {
            *anchor = anchor.saturating_add(paused_ms);
        }
    }

    /// 按当前时间戳推进普通阶段驻留状态；返回展示阶段是否发生变化。
    ///
    /// 规则：
    /// 1. 首次进入（`phase == None`）：立即锁定 `observed`；
    /// 2. `observed == current`：保持不变；
    /// 3. `current` 为兜底 `Working` 而 `observed` 为具体阶段（或 `SearchingWeb(None)` 细化为具体查询词）：
    ///    立即切入具体阶段并从此刻重新计 1.5s 驻留；
    /// 4. 同一阶段内的外部 agent 实时计数更新（`RunningExternal(n)` / `WaitingAgentsWithExternal(n)`）：
    ///    立即更新数量并保留原驻留起点；
    /// 5. 其余阶段切换需满 `LOADING_LABEL_MIN_DWELL_MS` 后才切换到当前瞬时 `observed`。
    pub fn update_phase(&mut self, observed: LoadingPhase, now_ms: i64) -> bool {
        match &self.phase {
            None => {
                self.phase = Some(observed);
                self.phase_shown_at_ms = Some(now_ms);
                true
            }
            Some(current) if *current == observed => false,
            Some(current) if current.is_same_phase_count_update(&observed) => {
                self.phase = Some(observed);
                true
            }
            Some(current) => {
                let elapsed = self
                    .phase_shown_at_ms
                    .map_or(LOADING_LABEL_MIN_DWELL_MS, |at| now_ms.saturating_sub(at));
                let can_switch = (current.is_fallback() && !observed.is_fallback())
                    || current.is_query_refinement(&observed)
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

    /// 判断当前时刻是否到达输出 token 采样周期（只读，供调用方按需延迟计算 token 数）。
    pub fn should_sample_output_tokens(
        &self,
        streaming: bool,
        turn_started_at_ms: Option<i64>,
        now_ms: i64,
    ) -> bool {
        if !streaming {
            return false;
        }
        let anchor = self
            .tokens_anchor_ms
            .unwrap_or_else(|| turn_started_at_ms.unwrap_or(now_ms));
        let last_ref = self.tokens_sampled_at_ms.unwrap_or(anchor);
        now_ms.saturating_sub(last_ref) >= LOADING_TOKEN_SAMPLE_INTERVAL_MS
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
        // 慢首字（TTFT > 2s）在首个 2s 仍无任何输出时，不提前锁死采样时刻，
        // 以便首个输出落地后立即展示，再进入每 2s 定时刷新节奏。
        if next.is_some() || self.sampled_output_tokens.is_some() {
            self.tokens_sampled_at_ms = Some(now_ms);
        }
        if self.sampled_output_tokens != next {
            self.sampled_output_tokens = next;
            true
        } else {
            false
        }
    }
}

/// 按同类可证明工具动作归类当前 `Pending`/`Running` 工具集（异类混合回退 `RunningTools`）。
fn classify_active_tools(calls: &[&ToolCallView]) -> LoadingPhase {
    if calls.iter().all(|c| is_read_tool(&c.name)) {
        return LoadingPhase::Reading;
    }
    if calls.iter().all(|c| is_search_tool(&c.name)) {
        return LoadingPhase::Searching;
    }
    if calls.iter().all(is_check_command_tool) {
        return LoadingPhase::RunningChecks;
    }
    LoadingPhase::RunningTools
}

fn is_read_tool(name: &str) -> bool {
    matches!(name, "read" | "read_resource")
        || (name.starts_with("mcp__") && name.ends_with("__get_code_snippet"))
}

fn is_search_tool(name: &str) -> bool {
    matches!(
        name,
        "search" | "inspect_command" | "list_resources" | "list_resource_templates"
    ) || (name.starts_with("mcp__")
        && (name.ends_with("__codegraph_explore")
            || name.ends_with("__search_graph")
            || name.ends_with("__trace_path")
            || name.ends_with("__query_graph")
            || name.ends_with("__search_code")
            || name.ends_with("__get_architecture")
            || name.ends_with("__check_index_coverage")))
}

fn is_check_command_tool(call: &&ToolCallView) -> bool {
    if call.name != "exec_command" {
        return false;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
        return false;
    };
    let Some(raw) = val
        .get("cmd")
        .or_else(|| val.get("command"))
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    let trimmed = raw.trim().strip_prefix("rtk ").unwrap_or(raw.trim()).trim();
    const CHECK_PREFIXES: &[&str] = &[
        "cargo test",
        "cargo clippy",
        "cargo check",
        "cargo fmt --check",
        "pytest",
        "npm test",
        "pnpm test",
        "yarn test",
        "go test",
        "vitest",
        "jest",
    ];
    CHECK_PREFIXES.iter().any(|p| {
        trimmed == *p
            || trimmed
                .strip_prefix(p)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

impl LxChat {
    /// 清空 loading 阶段驻留与 token 采样缓存。
    pub fn reset_loading_display(&mut self) {
        self.loading_display.reset();
    }

    /// 清空本轮计时与 loading 展示缓存（轮次起止、失败回退或会话重置时调用）。
    pub fn clear_turn_loading_state(&mut self) {
        self.turn_started_at_ms = None;
        self.turn_elapsed_ms = None;
        self.loading_display.reset();
    }

    /// 将 `ask` / 审批等待时长补偿进本轮起点与 loading 采样锚点。
    pub fn compensate_turn_clock(&mut self, paused_ms: i64) {
        if paused_ms <= 0 {
            return;
        }
        if let Some(started) = self.turn_started_at_ms.as_mut() {
            *started = started.saturating_add(paused_ms);
        }
        self.loading_display.compensate_clock(paused_ms);
    }

    /// 当前仍在流转的 assistant 消息。
    ///
    /// 主聊天用 `request` 定位；BTW 线程与部分子 agent 只维护 `stream_assistant` /
    /// 消息状态，没有 `RequestState::Streaming`，因此必须回退到这两处。
    pub fn current_streaming_message_for_loading(&self) -> Option<&ChatMessageView> {
        let assistant_id = match &self.request {
            RequestState::Streaming { assistant_id, .. } => Some(assistant_id.as_str()),
            RequestState::Idle => self.stream_assistant.as_deref(),
            // Committing / Finishing 是本地收尾，不得回放上一轮 assistant 的阶段。
            RequestState::Committing { .. } | RequestState::Finishing { .. } => return None,
        };
        if let Some(assistant_id) = assistant_id
            && let Some(message) = self
                .messages
                .iter()
                .find(|message| message.id == assistant_id && message.role == "assistant")
        {
            return Some(message);
        }
        if matches!(self.request, RequestState::Idle) {
            return self
                .messages
                .iter()
                .rev()
                .find(|message| message.role == "assistant" && message.status == "streaming");
        }
        None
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
        let active_tools: Vec<&ToolCallView> = message
            .tools()
            .filter(|call| matches!(call.status, ToolStatus::Pending | ToolStatus::Running))
            .collect();
        if !active_tools.is_empty() {
            return classify_active_tools(&active_tools);
        }
        // 主代理正在思考或正在流式输出正文时优先展示自身真实动作，不被后台活跃代理抢占。
        match message.steps.last() {
            Some(AssistantStepView::Part { part, .. }) if part.reasoning_open() => {
                return LoadingPhase::Thinking;
            }
            Some(AssistantStepView::Part { part, .. })
                if part.kind == crate::chat::events::PartKind::Text
                    && !part.content.trim().is_empty() =>
            {
                return LoadingPhase::Working;
            }
            _ => {}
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
        LoadingPhase::Working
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
        let sampled = self
            .loading_display
            .should_sample_output_tokens(sample_tokens, turn_started, now_ms)
            .then(|| self.stream_output_tokens())
            .flatten();
        let tokens_changed =
            self.loading_display
                .update_output_tokens(sample_tokens, turn_started, now_ms, || sampled);
        phase_changed || tokens_changed
    }
}
