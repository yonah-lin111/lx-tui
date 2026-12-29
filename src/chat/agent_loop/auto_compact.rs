//! 主会话与子 agent 运行时自动压缩（T3.1 + T3.2 / design §6）：
//! - 使用「最近实测锚点 + 未计入尾部」或全请求估算预测下次占用；
//! - 达到窗口 90% 或 `predicted + reserve >= window` 时触发；
//! - 超出 `MAX_TRANSCRIPT_CHARS`（120,000 字符）的前缀按完整项边界分组累进摘要，绝不把未读旧轮标为已压缩；
//! - 主轮压缩在持久化边界成功后再替换内存，并保留初始用户意图与最新完整工具组（单段长轮不丢尾部结果）；
//! - 主轮失败不静默裁丢旧轮：软阈值下抑制原地重试，硬窗口不足时明确报错终止。

use std::future::Future;

use tokio::sync::watch;

use crate::chat::client::StreamOutcome;
use crate::chat::compact::{AutoCompactNotice, MAX_TRANSCRIPT_CHARS, validate_summary};
use crate::chat::events::{ChatDelta, ChatRequest, ModelItem, PartKind, StopReason};

use super::{
    AUTO_COMPACT_PERCENT, AgentHost, FALLBACK_CONTEXT_LIMIT_TOKENS, HostError, ModelContext,
    compact_summary_prompt,
};

/// 单段长轮自动压缩后在内存中保留的尾部完整条数（保护最新工具结果与未完成上下文）。
const IN_TURN_RETAIN_TAIL_ITEMS: usize = 4;
/// 自动压缩默认封顶阈值（360K tokens）：对齐 1M 模型长会话平衡点（~367K），
/// 避免 1M 大窗口拖到 900K 才压缩，同时让 200K 零成本 Micro-Compact 先吸收大部分压力。
pub const DEFAULT_AUTO_COMPACT_CAP_TOKENS: u64 = 360_000;
/// 连续净回收 <10% 触发防抖熔断的次数上限（参考 Claude Code 3 次防抖）。
const MAX_CONSECUTIVE_INEFFECTIVE_COMPACTS: u8 = 3;

/// 摘要请求协议固定余量（设计 B §6.1）。
pub(crate) const SUMMARY_PROTOCOL_OVERHEAD_TOKENS: u64 = 1_024;
/// 摘要安全余量下限（设计 B §6.1：`max(8,192, ceil(W / 10))`）。
const SUMMARY_SAFETY_MARGIN_MIN_TOKENS: u64 = 8_192;

/// 摘要装箱预算规划（设计 B §6.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SummaryBudgetPlan {
    /// 是否允许超过旧 120,000 字符限制按可用 token 预算装箱。
    pub enlarged: bool,
    /// 可用总输入 token 预算 `B`（`None` 表示未知窗口/输出仅按字符限制；`Some(0)` 表示已知无可用空间）。
    pub token_budget: Option<u64>,
    /// 字符上限（保守路径及缩块回退时生效，与 `token_budget` 分开校验）。
    pub max_chars: Option<usize>,
}

/// 计算摘要请求的总输入 token 预算 `B = min(W - R - S, floor(W / 2))`。
pub(crate) fn compute_summary_input_budget(
    context_limit: Option<u64>,
    raw_output_limit: Option<u64>,
    enlarge_enabled: bool,
) -> SummaryBudgetPlan {
    if !enlarge_enabled {
        return SummaryBudgetPlan {
            enlarged: false,
            token_budget: None,
            max_chars: Some(MAX_TRANSCRIPT_CHARS),
        };
    }
    let (Some(w), Some(r)) = (
        context_limit.filter(|&v| v > 0),
        raw_output_limit.filter(|&v| v > 0),
    ) else {
        // W 或 R 未知（含 0）时禁用放大，回落旧字符上限。
        return SummaryBudgetPlan {
            enlarged: false,
            token_budget: None,
            max_chars: Some(MAX_TRANSCRIPT_CHARS),
        };
    };
    let safety = SUMMARY_SAFETY_MARGIN_MIN_TOKENS.max(w.div_ceil(10));
    let available = w.saturating_sub(r).saturating_sub(safety);
    let b = available.min(w / 2);
    if available == 0 || b <= SUMMARY_PROTOCOL_OVERHEAD_TOKENS {
        // 已知 W <= R + S 或不足协议余量：返回已知零/极小预算，禁止用 120k 字符覆盖。
        return SummaryBudgetPlan {
            enlarged: false,
            token_budget: Some(b),
            max_chars: Some(MAX_TRANSCRIPT_CHARS),
        };
    }
    SummaryBudgetPlan {
        enlarged: true,
        token_budget: Some(b),
        max_chars: None,
    }
}

/// 按设计 B §6.1 估算待发送摘要文本的输入 token：`ceil(UTF-8 字节数 / 2) + 1,024`。
pub(crate) fn estimate_summary_text_tokens(total_utf8_bytes: usize) -> u64 {
    (total_utf8_bytes as u64)
        .div_ceil(2)
        .saturating_add(SUMMARY_PROTOCOL_OVERHEAD_TOKENS)
}

/// 统计摘要请求实际发送视图（`system_prompt` + `items`，绝不重复计入 `turns`）的 UTF-8 字节总数。
pub(crate) fn summary_request_utf8_bytes(request: &ChatRequest) -> usize {
    let mut bytes = request.system_prompt.as_deref().map_or(0usize, str::len);
    for item in &request.items {
        let len = match item {
            ModelItem::UserText(t)
            | ModelItem::AssistantText(t)
            | ModelItem::AssistantSignedText { text: t, .. }
            | ModelItem::AssistantReasoning { text: t, .. } => t.len(),
            ModelItem::UserContent { text, .. } => text.len(),
            ModelItem::AssistantToolCall {
                call_id,
                name,
                input,
                ..
            } => call_id.len() + name.len() + input.to_string().len(),
            ModelItem::ToolResult {
                call_id, content, ..
            } => call_id.len() + content.len(),
        };
        bytes = bytes.saturating_add(len);
    }
    bytes
}

/// 按实际发送视图估算摘要请求输入 token。
pub(crate) fn estimate_summary_request_tokens(request: &ChatRequest) -> u64 {
    estimate_summary_text_tokens(summary_request_utf8_bytes(request))
}

/// 摘要响应中是否已出现任何可见正文、思考或工具调用增量（有输出则禁止缩块重发）。
fn has_visible_or_tool_delta(deltas: &[ChatDelta]) -> bool {
    deltas.iter().any(|delta| match delta {
        ChatDelta::Part(part) => !part.text.is_empty(),
        ChatDelta::ToolInputStarted { .. }
        | ChatDelta::ToolInputDelta { .. }
        | ChatDelta::ToolInputEnded { .. } => true,
        _ => false,
    })
}

/// 装箱结果：显式区分正常块、纯空余项和单原子单元超预算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PackChunkResult {
    Chunk {
        body: String,
        item_count: usize,
        next_index: usize,
    },
    AllEmpty {
        next_index: usize,
    },
    UnitExceedsBudget,
}

/// 分级动态压缩阈值（设计 C §7.2）：统一供 Micro-Compact 与 Auto-Compact 共享。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AutoCompactThresholds {
    pub window: u64,
    /// M：轻量清理普通压力候选线。
    pub micro_soft: u64,
    /// T：普通自动摘要线。
    pub normal_compact: u64,
    /// D：高命中缓存延迟上限（`T <= D <= H`）。
    pub defer_until: u64,
    /// H：强制处理线（绕过软防抖与失败退避；与 `no_room` 分离）。
    pub force_at: u64,
    /// 是否启用了分级动态阈值策略（仅 Native 主会话且已知窗口启用）。
    pub dynamic_enabled: bool,
}

/// 按设计 C §7.2 计算四条线（全整数向下取整，跨档单调不降）。
pub(crate) fn compute_auto_compact_thresholds(
    context_limit: Option<u64>,
    dynamic_enabled: bool,
) -> AutoCompactThresholds {
    let Some(raw_w) = context_limit.filter(|&w| w > 0) else {
        let window = FALLBACK_CONTEXT_LIMIT_TOKENS;
        let micro_soft = super::micro_compact::soft_threshold_tokens(None);
        let normal_compact = (window.saturating_mul(AUTO_COMPACT_PERCENT) / 100)
            .min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
        return AutoCompactThresholds {
            window,
            micro_soft,
            normal_compact,
            defer_until: normal_compact,
            force_at: window,
            dynamic_enabled: false,
        };
    };
    if !dynamic_enabled {
        let window = raw_w;
        let micro_soft = super::micro_compact::soft_threshold_tokens(Some(window));
        let normal_compact = (window.saturating_mul(AUTO_COMPACT_PERCENT) / 100)
            .min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
        return AutoCompactThresholds {
            window,
            micro_soft,
            normal_compact,
            defer_until: normal_compact,
            force_at: window,
            dynamic_enabled: false,
        };
    }
    let w = raw_w;
    let micro_soft = (w.saturating_mul(65) / 100).min(200_000_u64.max(w.saturating_mul(40) / 100));
    // 分档且跨档取上一档终点 T 的较大值，保证 W 增大时 T 单调不降。
    let normal_compact = if w <= 262_144 {
        w.saturating_mul(90) / 100
    } else if w <= 524_288 {
        (w.saturating_mul(80) / 100).max(235_929)
    } else if w <= 1_048_576 {
        (w.saturating_mul(70) / 100).max(419_430)
    } else {
        (w.saturating_mul(60) / 100).max(734_003)
    };
    let force_at = w.saturating_mul(90) / 100;
    let defer_until = normal_compact.saturating_add(w / 10).min(force_at);
    AutoCompactThresholds {
        window: w,
        micro_soft,
        normal_compact,
        defer_until,
        force_at,
        dynamic_enabled: true,
    }
}

impl ModelContext {
    /// 估算下一次请求的完整 token（与 `chat::context` 同一口径：4 字符 ≈ 1 token，含工具 schema）。
    pub(crate) fn estimated_tokens(&self) -> u64 {
        let mut chars = self.request.resolve_system_prompt().chars().count();
        if !self.tools_explicitly_disabled {
            chars = chars.saturating_add(estimate_tools_chars(&self.request.declared_tools()));
        }
        if let Some(summary) = &self.compact_summary {
            chars = chars.saturating_add(compact_summary_prompt(summary).chars().count());
        }
        for item in &self.items {
            chars = chars.saturating_add(item_chars(item));
        }
        u64::try_from(chars.div_ceil(4)).unwrap_or(u64::MAX)
    }

    /// 按发送给模型的最终 `ChatRequest` 计算七类结构化输入估算（仅用于状态栏 tooltip，
    /// 不修改请求体、不改变 `estimated_tokens()` 或任何压缩预算阈值）。
    pub(crate) fn estimate_input_breakdown(
        &self,
        request: &crate::chat::events::ChatRequest,
    ) -> crate::db::chat::ContextInputEstimate {
        let system_chars = request.resolve_system_prompt().chars().count();
        let tool_defs_chars = if !self.tools_explicitly_disabled {
            estimate_tools_chars(&request.declared_tools())
        } else {
            0
        };
        let mut summary_chars = 0usize;
        let mut user_context_chars = 0usize;
        let mut assistant_chars = 0usize;
        let mut tool_calls_chars = 0usize;
        let mut tool_results_chars = 0usize;
        let mut media_incomplete = false;

        // `compact_summary` 在 `next_request()` 中固定前插为 `request.items[0]`；
        // 否则仅按装配来源 `initial_summary_index` 认定，绝不扫描用户正文猜标签。
        let summary_item_index = if self.compact_summary.is_some() {
            (!request.items.is_empty()).then_some(0)
        } else {
            self.initial_summary_index
        };

        if !request.items.is_empty() {
            for (idx, item) in request.items.iter().enumerate() {
                if Some(idx) == summary_item_index {
                    summary_chars = summary_chars.saturating_add(item_chars(item));
                    continue;
                }
                match item {
                    ModelItem::UserText(_) | ModelItem::UserContent { .. } => {
                        user_context_chars = user_context_chars.saturating_add(item_chars(item));
                    }
                    ModelItem::AssistantText(_)
                    | ModelItem::AssistantSignedText { .. }
                    | ModelItem::AssistantReasoning { .. } => {
                        assistant_chars = assistant_chars.saturating_add(item_chars(item));
                    }
                    ModelItem::AssistantToolCall { .. } => {
                        tool_calls_chars = tool_calls_chars.saturating_add(item_chars(item));
                    }
                    ModelItem::ToolResult { images, .. } => {
                        tool_results_chars = tool_results_chars.saturating_add(item_chars(item));
                        if !images.is_empty() {
                            media_incomplete = true;
                        }
                    }
                }
            }
        } else {
            for turn in &request.turns {
                let chars = turn.text.chars().count();
                if turn.role == "assistant" {
                    assistant_chars = assistant_chars.saturating_add(chars);
                } else {
                    user_context_chars = user_context_chars.saturating_add(chars);
                }
            }
        }

        let to_tok = |chars: usize| u64::try_from(chars.div_ceil(4)).unwrap_or(u64::MAX);
        crate::db::chat::ContextInputEstimate::v1(
            to_tok(system_chars),
            to_tok(tool_defs_chars),
            to_tok(summary_chars),
            to_tok(user_context_chars),
            to_tok(assistant_chars),
            to_tok(tool_calls_chars),
            to_tok(tool_results_chars),
            media_incomplete,
        )
    }

    /// 预测下一次发包占用：优先「同模型实测锚点 + 尚未被实测覆盖的尾部增量」，
    /// 无有效锚点时回退完整请求估算（绝不重复累加实测已覆盖的 `AssistantText` 与工具参数）。
    pub(crate) fn predicted_next_tokens(&self) -> u64 {
        if let Some(anchor) = self.measured_anchor
            && anchor.covered_item_count <= self.items.len()
        {
            let tail_chars: usize = self.items[anchor.covered_item_count..]
                .iter()
                .map(item_chars)
                .sum();
            let tail_tokens = u64::try_from(tail_chars.div_ceil(4)).unwrap_or(u64::MAX);
            return anchor.total_tokens.saturating_add(tail_tokens);
        }
        self.estimated_tokens()
    }

    /// 获取本轮冻结的四档压缩阈值（未启用设计 C 或子 agent 时保持旧 200k/360k 封顶）。
    pub(crate) fn auto_compact_thresholds(&self) -> AutoCompactThresholds {
        let enable_dynamic = self.native_main_dynamic_thresholds && !self.is_subagent();
        compute_auto_compact_thresholds(self.context_limit, enable_dynamic)
    }

    /// 判断下一次普通请求是否已无安全输出预留空间（`P + output_reserve >= W`）。
    pub(crate) fn has_no_room_for_next_request(&self) -> bool {
        let thresholds = self.auto_compact_thresholds();
        let reserve = self.output_reserve_tokens.min(thresholds.window / 2);
        let predicted = self.predicted_next_tokens();
        predicted.saturating_add(reserve) >= thresholds.window
    }

    /// 计算是否达到自动压缩触发条件：返回 `(due, predicted, window)`。
    ///
    /// 触发规则：`predicted >= T || predicted + reserve >= W`。
    pub(crate) fn auto_compact_trigger_state(&self) -> (bool, u64, u64) {
        let thresholds = self.auto_compact_thresholds();
        let reserve = self.output_reserve_tokens.min(thresholds.window / 2);
        let predicted = self.predicted_next_tokens();
        let due = predicted >= thresholds.normal_compact
            || predicted.saturating_add(reserve) >= thresholds.window;
        (due, predicted, thresholds.window)
    }

    /// 将当前 items 拆分为不超过 `MAX_TRANSCRIPT_CHARS` 的连续分块（保护 tool call/result 对），
    /// 供长上下文逐块累进摘要，确保较老内容不会被静默跳过却标为已覆盖。
    #[cfg(test)]
    pub(crate) fn compact_transcript_chunks(&self) -> Vec<(String, usize)> {
        let mut chunks = Vec::new();
        let mut cursor = 0usize;
        while let Some((body, count, next)) =
            pack_next_compact_chunk(&self.items, cursor, MAX_TRANSCRIPT_CHARS)
        {
            chunks.push((body, count));
            cursor = next;
        }
        chunks
    }

    /// 应用一次自动压缩：
    /// - 存在较新的真实人类用户轮次段时保留最后一段连续真实 User 项（跳过 `push_user_context` 合成注入）；
    /// - 主轮单段长对话（无更新用户段、仅有大量工具组）额外保留末尾最新完整工具组（支持 4 并发完整批次），
    ///   避免单轮内压缩后丢失最近工具结果；
    /// - 清空 `measured_anchor` 与退避状态，等待下一次供应商真实实报。
    pub(crate) fn apply_auto_compact(&mut self, summary: String) {
        let mut kept = match last_human_user_run_range(&self.items, &self.synthetic_user_indices) {
            Some((start, end)) => {
                let mut base = self.items[start..end].to_vec();
                // 主轮长单段：若在最后真实用户段之后还有多步工具调用/结果，保留末尾若干完整项，
                // 且确保不出现悬空的 `ToolResult`（孤立结果必须被跳过）。
                if !self.is_subagent() && end < self.items.len() {
                    let tail_raw = &self.items[end..];
                    let retain_start = compute_safe_tail_start(tail_raw, IN_TURN_RETAIN_TAIL_ITEMS);
                    if retain_start < tail_raw.len() {
                        base.extend_from_slice(&tail_raw[retain_start..]);
                    }
                }
                base
            }
            None => Vec::new(),
        };
        strip_orphaned_leading_tool_results(&mut kept);
        self.items = kept;
        self.synthetic_user_indices.clear();
        self.initial_summary_index = None;
        self.compact_summary = Some(summary);
        self.compact_summary_model_label = None;
        self.completed_prefix_plan = None;
        self.last_failed_compact_tokens = None;
        self.soft_compact_warned = false;
        self.measured_anchor = None;
        self.clear_cache_hit_evidence();
    }

    /// 子 agent 自动压缩失败时的降级收缩：严格保护当前轮用户任务段，优先从最旧的历史轮次/步骤成对裁剪至预算内。
    pub(crate) fn shrink_uncompressed_to_budget(&mut self, budget_tokens: u64) {
        while self.estimated_tokens() > budget_tokens {
            let Some((cur_start, cur_end)) =
                last_human_user_run_range(&self.items, &self.synthetic_user_indices)
            else {
                break;
            };
            let remove_at = if cur_start > 0 {
                0
            } else if cur_end < self.items.len() {
                cur_end
            } else {
                break;
            };
            remove_item_or_pair(&mut self.items, remove_at);
            self.synthetic_user_indices.clear();
            self.initial_summary_index = None;
            self.completed_prefix_plan = None;
        }
        self.measured_anchor = None;
        self.clear_cache_hit_evidence();
    }
}

/// 在单段工具尾部中选择最多 `max_tail` 条且从非 `ToolResult` 边界开始的安全切片起点。
///
/// 若落点在 `ToolResult` 上，优先向前对齐到同一并发批次的第一个 `AssistantToolCall`，
/// 避免 4 并发工具批次（`4 Call + 4 Result`）因向后越过所有结果而被清空。
fn compute_safe_tail_start(tail: &[ModelItem], max_tail: usize) -> usize {
    if tail.len() <= max_tail {
        return tail.len();
    }
    let mut start = tail.len().saturating_sub(max_tail);
    if matches!(tail[start], ModelItem::ToolResult { .. }) {
        let mut back = start;
        while back > 0 && matches!(tail[back], ModelItem::ToolResult { .. }) {
            back -= 1;
        }
        while back > 0 && matches!(tail[back - 1], ModelItem::AssistantToolCall { .. }) {
            back -= 1;
        }
        if matches!(tail[back], ModelItem::AssistantToolCall { .. }) {
            return back;
        }
        while start < tail.len() && matches!(tail[start], ModelItem::ToolResult { .. }) {
            start += 1;
        }
    }
    start
}

/// 移除前导孤立的 `ToolResult`（防止无匹配 `AssistantToolCall` 导致上游 API 拒收）。
fn strip_orphaned_leading_tool_results(items: &mut Vec<ModelItem>) {
    let mut seen_calls = std::collections::HashSet::new();
    items.retain(|item| match item {
        ModelItem::AssistantToolCall { call_id, .. } => {
            seen_calls.insert(call_id.clone());
            true
        }
        ModelItem::ToolResult { call_id, .. } => seen_calls.contains(call_id),
        _ => true,
    });
}

/// 判断是否为 User 消息项。
fn is_user_item(item: &ModelItem) -> bool {
    matches!(item, ModelItem::UserText(_) | ModelItem::UserContent { .. })
}

/// 定位 `items` 中最后一段连续**真实人类** User 项的半开区间 `(start, end)`，
/// 跳过 `push_user_context` 注入的合成系统/后台通知项；仅当全部 User 项均为合成项时回退 `last_user_run_range`。
fn last_human_user_run_range(
    items: &[ModelItem],
    synthetic: &std::collections::BTreeSet<usize>,
) -> Option<(usize, usize)> {
    let is_human_user = |idx: usize| is_user_item(&items[idx]) && !synthetic.contains(&idx);
    if let Some(last_idx) = (0..items.len()).rev().find(|&idx| is_human_user(idx)) {
        let mut start_idx = last_idx;
        while start_idx > 0 && is_human_user(start_idx - 1) {
            start_idx -= 1;
        }
        return Some((start_idx, last_idx + 1));
    }
    last_user_run_range(items)
}

/// 定位 `items` 中最后一段连续 User 项的半开区间 `(start, end)`（即当前轮用户输入）。
fn last_user_run_range(items: &[ModelItem]) -> Option<(usize, usize)> {
    let last_idx = items.iter().rposition(is_user_item)?;
    let mut start_idx = last_idx;
    while start_idx > 0 && is_user_item(&items[start_idx - 1]) {
        start_idx -= 1;
    }
    Some((start_idx, last_idx + 1))
}

/// 移除 `remove_at` 处的条目；若是 `AssistantToolCall` 则同步移除对应的 `ToolResult`，防止孤立结果。
fn remove_item_or_pair(items: &mut Vec<ModelItem>, remove_at: usize) {
    if remove_at >= items.len() {
        return;
    }
    if let ModelItem::AssistantToolCall { call_id, .. } = &items[remove_at] {
        let id = call_id.clone();
        items.remove(remove_at);
        if let Some(pos) = items[remove_at..].iter().position(
            |item| matches!(item, ModelItem::ToolResult { call_id: cid, .. } if cid == &id),
        ) {
            items.remove(remove_at + pos);
        }
    } else {
        items.remove(remove_at);
    }
}

/// 一条结构化历史项的字符数（估算上下文占用用）。
fn item_chars(item: &ModelItem) -> usize {
    match item {
        ModelItem::UserText(text)
        | ModelItem::AssistantText(text)
        | ModelItem::AssistantSignedText { text, .. }
        | ModelItem::AssistantReasoning { text, .. } => text.chars().count(),
        ModelItem::UserContent { text, images } => text.chars().count() + images.len() * 6400,
        ModelItem::AssistantToolCall { name, input, .. } => {
            name.chars().count()
                + serde_json::to_string(input)
                    .map(|text| text.chars().count())
                    .unwrap_or_default()
        }
        ModelItem::ToolResult { content, .. } => content.chars().count(),
    }
}

/// 一条结构化历史项的转写（自动压缩的输入）。
fn render_item_for_compact(item: &ModelItem) -> String {
    match item {
        ModelItem::UserText(text) => format!("### User\n{text}\n\n"),
        ModelItem::UserContent { text, .. } => format!("### User\n{text}\n\n"),
        ModelItem::AssistantReasoning { .. } => String::new(),
        ModelItem::AssistantText(text) | ModelItem::AssistantSignedText { text, .. } => {
            format!("### Assistant\n{text}\n\n")
        }
        ModelItem::AssistantToolCall {
            call_id,
            name,
            input,
            ..
        } => format!(
            "### Tool call `{name}` ({call_id})\nargs: {}\n\n",
            serde_json::to_string(input).unwrap_or_default()
        ),
        ModelItem::ToolResult {
            call_id,
            content,
            is_error,
            ..
        } => format!(
            "### Tool result ({call_id}, error={is_error})\n{}\n\n",
            crate::chat::context::truncate_result_for_replay(content)
        ),
    }
}

/// 判断 `items` 是否包含可被摘要替代的前缀（必须至少含一条非 User 项，
/// 避免只有初始用户消息或刚吸收完 steer 时重复触发无意义压缩）。
fn has_compactable_prefix(items: &[ModelItem]) -> bool {
    items.iter().any(|item| !is_user_item(item))
}

/// 采样步前的统一上下文治理入口（设计 C §7.4）：
///
/// 先基于本轮冻结阈值、高缓存命中证据、空闲 TTL 与输出预留计算决策，
/// 每次检查至多选择一种清理模式（强制 / 空闲 / 普通压力），禁止先普通清理破坏缓存再强制清理。
pub(crate) async fn govern_context_before_step<H, S, F>(
    context: &mut ModelContext,
    host: &mut H,
    stream_one: &S,
    cancel: &watch::Receiver<bool>,
    idle_elapsed_ms: Option<u64>,
) -> Result<(), HostError>
where
    H: AgentHost,
    S: Fn(ChatRequest, watch::Receiver<bool>) -> F,
    F: Future<Output = StreamOutcome>,
{
    let thresholds = context.auto_compact_thresholds();
    let reserve = context.output_reserve_tokens.min(thresholds.window / 2);
    let predicted = context.predicted_next_tokens();
    let idle_ttl_ms = context.idle_cache_ttl_ms();
    let idle_expired = idle_elapsed_ms.is_some_and(|elapsed| elapsed >= idle_ttl_ms);
    if idle_expired {
        // 空闲超出 TTL 后旧高命中资格立即失效：即使后续 idle micro-compact 未回收，
        // 下一步首个有效高命中样本也只能重新记为 1（design §7.3）。
        context.clear_cache_hit_evidence();
    }
    let no_room = predicted.saturating_add(reserve) >= thresholds.window;
    let forced = no_room
        || (thresholds.dynamic_enabled && predicted >= thresholds.force_at)
        || (!thresholds.dynamic_enabled && predicted >= thresholds.window);
    let hot_cache = context.has_hot_cache_protection(idle_elapsed_ms, idle_ttl_ms);
    let protect = hot_cache && !idle_expired && !forced && predicted < thresholds.defer_until;
    let due = forced || (predicted >= thresholds.normal_compact && !protect);

    if due {
        if context.cache_defer_active {
            tracing::info!(
                target: "lx::agent",
                predicted,
                window = thresholds.window,
                threshold = thresholds.normal_compact,
                defer_until = thresholds.defer_until,
                force_at = thresholds.force_at,
                cache_hit_pct = ?context.last_cache_hit_pct,
                decision = "compact_after_defer",
                reason = if forced {
                    "force_or_no_room"
                } else if idle_expired {
                    "idle_expired"
                } else if predicted >= thresholds.defer_until {
                    "defer_cap_reached"
                } else {
                    "cache_hit_dropped"
                },
                "cache defer ended; entering auto-compact"
            );
            context.cache_defer_active = false;
        }
        return maybe_auto_compact_with_idle(context, host, stream_one, cancel, idle_elapsed_ms)
            .await;
    }

    if idle_expired {
        if context.cache_defer_active {
            tracing::info!(
                target: "lx::agent",
                predicted,
                window = thresholds.window,
                threshold = thresholds.normal_compact,
                defer_until = thresholds.defer_until,
                force_at = thresholds.force_at,
                cache_hit_pct = ?context.last_cache_hit_pct,
                decision = "idle_micro_compact",
                reason = "idle_expired",
                "cache defer ended due to idle TTL"
            );
            context.cache_defer_active = false;
        }
        let _ = super::micro_compact::maybe_micro_compact(
            host,
            context,
            idle_elapsed_ms,
            idle_ttl_ms,
            false,
        )
        .await;
        return Ok(());
    }

    if !protect && predicted >= thresholds.micro_soft {
        if context.cache_defer_active {
            tracing::info!(
                target: "lx::agent",
                predicted,
                window = thresholds.window,
                threshold = thresholds.normal_compact,
                defer_until = thresholds.defer_until,
                force_at = thresholds.force_at,
                cache_hit_pct = ?context.last_cache_hit_pct,
                decision = "pressure_micro_compact",
                reason = "protection_lost",
                "cache defer ended; attempting pressure micro-compact"
            );
            context.cache_defer_active = false;
        }
        let _ = super::micro_compact::maybe_micro_compact(
            host,
            context,
            idle_elapsed_ms,
            idle_ttl_ms,
            false,
        )
        .await;
        return Ok(());
    }

    if protect && predicted >= thresholds.normal_compact && !context.cache_defer_active {
        context.cache_defer_active = true;
        tracing::info!(
            target: "lx::agent",
            predicted,
            window = thresholds.window,
            threshold = thresholds.normal_compact,
            defer_until = thresholds.defer_until,
            force_at = thresholds.force_at,
            cache_hit_pct = ?context.last_cache_hit_pct,
            decision = "defer",
            reason = "hot_cache",
            "deferring auto-compact and pressure micro-compact while cache hit remains high"
        );
    }
    Ok(())
}

/// 主会话或子 agent 上下文达到阈值时执行一次自动压缩（默认无空闲超时信息，供测试直接驱动）。
#[cfg(test)]
pub(super) async fn maybe_auto_compact<H, S, F>(
    context: &mut ModelContext,
    host: &mut H,
    stream_one: &S,
    cancel: &watch::Receiver<bool>,
) -> Result<(), HostError>
where
    H: AgentHost,
    S: Fn(ChatRequest, watch::Receiver<bool>) -> F,
    F: Future<Output = StreamOutcome>,
{
    maybe_auto_compact_with_idle(context, host, stream_one, cancel, None).await
}

/// 带空闲时间信息的自动压缩入口，共享设计 C 的高命中保护与强制线逻辑。
pub(super) async fn maybe_auto_compact_with_idle<H, S, F>(
    context: &mut ModelContext,
    host: &mut H,
    stream_one: &S,
    cancel: &watch::Receiver<bool>,
    idle_elapsed_ms: Option<u64>,
) -> Result<(), HostError>
where
    H: AgentHost,
    S: Fn(ChatRequest, watch::Receiver<bool>) -> F,
    F: Future<Output = StreamOutcome>,
{
    if context.items.len() <= 1 || !has_compactable_prefix(&context.items) {
        if !context.is_subagent() && context.has_no_room_for_next_request() {
            return Err(HostError::Failed {
                code: "context_limit_exceeded".to_string(),
            });
        }
        return Ok(());
    }
    let thresholds = context.auto_compact_thresholds();
    let idle_ttl_ms = context.idle_cache_ttl_ms();
    let idle_expired = idle_elapsed_ms.is_some_and(|elapsed| elapsed >= idle_ttl_ms);
    let reserve = context.output_reserve_tokens.min(thresholds.window / 2);
    let initial_predicted = context.predicted_next_tokens();
    let initial_no_room = initial_predicted.saturating_add(reserve) >= thresholds.window;
    let initial_forced = initial_no_room
        || (thresholds.dynamic_enabled && initial_predicted >= thresholds.force_at)
        || (!thresholds.dynamic_enabled && initial_predicted >= thresholds.window);
    let initial_protect = context.has_hot_cache_protection(idle_elapsed_ms, idle_ttl_ms)
        && !idle_expired
        && !initial_forced
        && initial_predicted < thresholds.defer_until;
    let due =
        initial_forced || (initial_predicted >= thresholds.normal_compact && !initial_protect);
    if !due {
        return Ok(());
    }
    // 连续无效压缩防抖熔断与软失败退避：未触达强制线 H 且仍有安全预留时直接返回，
    // 避免在退避态仍反复触发强制 micro-compact 打碎缓存或清掉当前轮 read 结果。
    if !initial_forced {
        if context.auto_compact_thrashing {
            return Ok(());
        }
        if let Some(failed_at) = context.last_failed_compact_tokens {
            let retry_step = (thresholds.window / 20).max(4_096);
            if initial_predicted < failed_at.saturating_add(retry_step) {
                return Ok(());
            }
        }
    }
    // 第 2 层优先：决定处理后仅执行一次强制 Micro-Compact（不递归）；
    // 清理成功后会自动清零高缓存命中证据并保守扣减锚点，若已回落到线以下则跳过 LLM 摘要。
    if super::micro_compact::maybe_micro_compact(host, context, idle_elapsed_ms, idle_ttl_ms, true)
        .await
    {
        let (still_due, _, _) = context.auto_compact_trigger_state();
        if !still_due {
            return Ok(());
        }
    }
    let thresholds = context.auto_compact_thresholds();
    let window = thresholds.window;
    let threshold = thresholds.normal_compact;
    let reserve = context.output_reserve_tokens.min(window / 2);
    let predicted = context.predicted_next_tokens();
    let no_room = predicted.saturating_add(reserve) >= window;
    let forced = no_room
        || (thresholds.dynamic_enabled && predicted >= thresholds.force_at)
        || (!thresholds.dynamic_enabled && predicted >= window);
    tracing::info!(
        target: "lx::agent",
        predicted,
        window,
        threshold,
        defer_until = thresholds.defer_until,
        force_at = thresholds.force_at,
        cache_hit_pct = ?context.last_cache_hit_pct,
        decision = if forced { "trigger_forced" } else { "trigger_normal" },
        reason = if no_room {
            "no_room"
        } else if forced {
            "force_at"
        } else {
            "threshold"
        },
        "auto-compact threshold triggered"
    );
    // 连续无效压缩防抖熔断：未触达强制线 H 且仍有安全预留时暂停自动摘要。
    if context.auto_compact_thrashing && !forced {
        return Ok(());
    }
    // 软阈值压缩失败后实施实质退避：未触达强制线 H 且仍有安全预留时，增量不足 5% 窗口不重试。
    if let Some(failed_at) = context.last_failed_compact_tokens
        && !forced
    {
        let retry_step = (window / 20).max(4_096);
        if predicted < failed_at.saturating_add(retry_step) {
            return Ok(());
        }
    }
    if context.items().is_empty() {
        if !context.is_subagent() && no_room {
            return Err(HostError::Failed {
                code: "context_limit_exceeded".to_string(),
            });
        }
        return Ok(());
    }
    let pre = host
        .run_hook(crate::chat::hooks::HookDispatchRequest::PreCompact {
            trigger: "auto".to_string(),
        })
        .await;
    if pre.should_stop {
        tracing::info!(
            target: "lx::hooks",
            reason = ?pre.stop_reason,
            no_room,
            "auto compact cancelled by PreCompact hook"
        );
        if !context.is_subagent() && no_room {
            return Err(HostError::Failed {
                code: "context_limit_exceeded".to_string(),
            });
        }
        return Ok(());
    }

    let initial_budget = compute_summary_input_budget(
        context.context_limit,
        context.raw_output_limit,
        context.native_main_summary_budget && !context.is_subagent(),
    );
    let selected_plan =
        select_completed_prefix_plan(context, threshold, window, reserve, initial_budget);
    let (total_items, mut rolling_summary, formal_operation_id) = match &selected_plan {
        Some(plan) => {
            let op_id = crate::db::new_external_id("autocompact");
            // 若旧正式摘要已作为 `items[0]` 注入前缀，则不再重复把 `compact_summary` 作为 header 拼入。
            let initial_rolling = if plan.had_prior_compact_item {
                None
            } else {
                context.compact_summary.clone()
            };
            (plan.item_cut, initial_rolling, Some(op_id))
        }
        None => (context.items().len(), context.compact_summary.clone(), None),
    };
    let scope_label = if selected_plan.is_some() {
        "completed_prefix"
    } else {
        "in_turn"
    };
    let trace_op_id = formal_operation_id
        .as_deref()
        .unwrap_or("in_turn")
        .to_string();
    let trace_base_cp = selected_plan
        .as_ref()
        .and_then(|plan| plan.base_checkpoint_id.as_deref())
        .unwrap_or("-")
        .to_string();
    let trace_end_seq = selected_plan.as_ref().map(|plan| plan.end_sequence);
    let slice = &context.items()[..total_items];
    let mut active_budget = initial_budget;
    let mut shrunk_once = false;
    let mut retry_prev_span: Option<(usize, usize)> = None;
    let mut cursor = 0usize;
    let mut chunk_idx = 0usize;
    let mut completed_chunks = 0usize;
    while cursor < total_items {
        let mut header = String::new();
        if let Some(prev) = rolling_summary.as_deref() {
            header.push_str(&format!("### Earlier compact summary\n{prev}\n\n"));
        }
        let chunk_header_reserve = 32usize;
        let remaining_chars = active_budget.max_chars.map(|cap| {
            let rem =
                cap.saturating_sub(header.chars().count().saturating_add(chunk_header_reserve));
            if shrunk_once { rem } else { rem.max(4_096) }
        });
        let remaining_bytes = active_budget.token_budget.map(|token_budget| {
            let max_total_bytes = token_budget
                .saturating_sub(SUMMARY_PROTOCOL_OVERHEAD_TOKENS)
                .saturating_mul(2);
            let probe = crate::chat::compact::summary_request_from_transcript(
                &header,
                i64::try_from(cursor).unwrap_or(i64::MAX),
                i64::try_from(total_items.saturating_sub(1)).unwrap_or(i64::MAX),
                total_items,
                0,
                &context.request.model,
                None,
            );
            // 预留分块标题（`### Chunk N\n`）及序号数字变动余量，避免最终实际发包超出预算。
            let fixed_bytes =
                summary_request_utf8_bytes(&probe).saturating_add(chunk_header_reserve);
            usize::try_from(max_total_bytes)
                .unwrap_or(usize::MAX)
                .saturating_sub(fixed_bytes)
        });
        if remaining_chars == Some(0) || remaining_bytes == Some(0) {
            tracing::warn!(
                target: "lx::agent",
                operation_id = %trace_op_id,
                scope = scope_label,
                chunk_index = chunk_idx,
                item_start = cursor,
                budget = ?active_budget.token_budget,
                fallback_reason = "budget_exhausted",
                "auto compact chunk budget exhausted before packing"
            );
            return handle_compact_failure(context, predicted, window, threshold);
        }
        // 正式前缀路径与缩块回退均不允许单原子单元有损截断。
        let allow_lossy = selected_plan.is_none() && !shrunk_once;
        let (chunk_body, chunk_items, next_cursor) = match pack_next_compact_chunk_with_budget(
            slice,
            cursor,
            remaining_chars,
            remaining_bytes,
            allow_lossy,
        ) {
            PackChunkResult::Chunk {
                body,
                item_count,
                next_index,
            } => (body, item_count, next_index),
            PackChunkResult::AllEmpty { next_index } => {
                cursor = next_index;
                break;
            }
            PackChunkResult::UnitExceedsBudget => {
                tracing::warn!(
                    target: "lx::agent",
                    operation_id = %trace_op_id,
                    scope = scope_label,
                    chunk_index = chunk_idx,
                    item_start = cursor,
                    budget = ?active_budget.token_budget,
                    fallback_reason = "unit_exceeds_budget",
                    "auto compact atomic unit exceeds available budget"
                );
                return handle_compact_failure(context, predicted, window, threshold);
            }
        };
        if let Some((prev_bytes, prev_chars)) = retry_prev_span.take() {
            let strictly_shorter =
                chunk_body.len() < prev_bytes || chunk_body.chars().count() < prev_chars;
            if !strictly_shorter || chunk_items == 0 {
                tracing::warn!(
                    target: "lx::agent",
                    operation_id = %trace_op_id,
                    scope = scope_label,
                    chunk_index = chunk_idx,
                    item_start = cursor,
                    fallback_reason = "shrink_no_progress",
                    "auto compact shrink fallback did not shorten failed chunk"
                );
                return handle_compact_failure(context, predicted, window, threshold);
            }
        }
        let is_multi_chunk = chunk_idx > 0 || next_cursor < total_items;
        let mut transcript = header;
        if is_multi_chunk {
            transcript.push_str(&format!("### Chunk {}\n", chunk_idx + 1));
        }
        transcript.push_str(&chunk_body);
        let start_seq = i64::try_from(cursor).unwrap_or(i64::MAX);
        let end_seq = i64::try_from(next_cursor.saturating_sub(1)).unwrap_or(i64::MAX);
        let request = crate::chat::compact::summary_request_from_transcript(
            &transcript,
            start_seq,
            end_seq,
            chunk_items,
            0,
            &context.request.model,
            context.request.variant_params.clone(),
        );
        let estimated_input = estimate_summary_request_tokens(&request);
        if let Some(token_budget) = active_budget.token_budget
            && estimated_input > token_budget
        {
            tracing::warn!(
                target: "lx::agent",
                operation_id = %trace_op_id,
                scope = scope_label,
                chunk_index = chunk_idx,
                item_start = cursor,
                item_end_exclusive = next_cursor,
                estimated_input,
                budget = token_budget,
                fallback_reason = "post_pack_budget_exceeded",
                "assembled summary request exceeded token budget"
            );
            return handle_compact_failure(context, predicted, window, threshold);
        }
        tracing::info!(
            target: "lx::agent",
            operation_id = %trace_op_id,
            scope = scope_label,
            base_checkpoint_id = %trace_base_cp,
            end_sequence = ?trace_end_seq,
            chunk_index = chunk_idx,
            item_start = cursor,
            item_end_exclusive = next_cursor,
            estimated_input,
            budget = ?active_budget.token_budget,
            enlarged = active_budget.enlarged,
            shrunk_once,
            "dispatching auto compact summary chunk"
        );
        let outcome = stream_one(request, cancel.clone()).await;
        if *cancel.borrow() {
            return Err(HostError::Cancelled);
        }
        if let StopReason::Failed { code } = &outcome.stop {
            if !shrunk_once
                && !has_visible_or_tool_delta(&outcome.deltas)
                && crate::chat::client::is_reliable_context_overflow_code(code)
            {
                let half_failed = estimated_input / 2;
                let b_retry = active_budget
                    .token_budget
                    .map_or(half_failed, |b| b.min(half_failed));
                tracing::warn!(
                    target: "lx::agent",
                    operation_id = %trace_op_id,
                    scope = scope_label,
                    chunk_index = chunk_idx,
                    item_start = cursor,
                    estimated_input,
                    retry_budget = b_retry,
                    fallback_reason = "context_overflow_shrink_retry",
                    "auto compact chunk hit reliable context overflow; retrying once with tighter budget"
                );
                active_budget = SummaryBudgetPlan {
                    enlarged: false,
                    token_budget: Some(b_retry),
                    max_chars: Some(MAX_TRANSCRIPT_CHARS),
                };
                shrunk_once = true;
                retry_prev_span = Some((chunk_body.len(), chunk_body.chars().count()));
                // 不推进 cursor，保留已确认滚动摘要从 cursor 重新装箱。
                continue;
            }
            tracing::warn!(
                target: "lx::agent",
                %code,
                operation_id = %trace_op_id,
                scope = scope_label,
                chunk_index = chunk_idx,
                item_start = cursor,
                is_subagent = context.is_subagent(),
                "auto compact request failed"
            );
            return handle_compact_failure(context, predicted, window, threshold);
        }
        if outcome.stop != StopReason::Complete {
            return Err(HostError::Cancelled);
        }
        let mut text = String::new();
        for delta in &outcome.deltas {
            match delta {
                ChatDelta::Part(part) if part.kind == PartKind::Text => text.push_str(&part.text),
                ChatDelta::Part(_) => {}
                ChatDelta::ToolInputStarted { .. }
                | ChatDelta::ToolInputDelta { .. }
                | ChatDelta::ToolInputEnded { .. } => {
                    tracing::warn!(
                        target: "lx::agent",
                        operation_id = %trace_op_id,
                        chunk_index = chunk_idx,
                        "auto compact returned tool calls; aborting summary"
                    );
                    return handle_compact_failure(context, predicted, window, threshold);
                }
                _ => {}
            }
        }
        match validate_summary(&text) {
            Ok(summary) => {
                rolling_summary = Some(summary);
                cursor = next_cursor;
                chunk_idx += 1;
                completed_chunks += 1;
            }
            Err(message) => {
                tracing::warn!(
                    target: "lx::agent",
                    %message,
                    operation_id = %trace_op_id,
                    chunk_index = chunk_idx,
                    "auto compact summary invalid"
                );
                return handle_compact_failure(context, predicted, window, threshold);
            }
        }
    }

    if cursor != total_items || completed_chunks == 0 {
        return handle_compact_failure(context, predicted, window, threshold);
    }
    let Some(summary) = rolling_summary else {
        return handle_compact_failure(context, predicted, window, threshold);
    };
    let scope = match (&selected_plan, formal_operation_id) {
        (Some(plan), Some(operation_id)) => {
            crate::chat::compact::AutoCompactScope::CompletedPrefix {
                assistant_id: plan.assistant_id.clone(),
                end_assistant_id: plan.end_assistant_id.clone(),
                base_checkpoint_id: plan.base_checkpoint_id.clone(),
                expected_revision: plan.expected_revision,
                start_sequence: plan.start_sequence,
                end_sequence: plan.end_sequence,
                operation_id,
            }
        }
        _ => crate::chat::compact::AutoCompactScope::InTurn,
    };
    let notice = AutoCompactNotice {
        model_label: context.request.model.model.clone(),
        summary: summary.clone(),
        estimated_tokens: predicted,
        context_limit: window,
        scope,
    };
    // 必须先持久化检查点/临时游标成功，再替换内存；持久化失败保留原未压缩历史。
    match host.notify_auto_compact(&notice).await {
        Ok(()) => {
            tracing::info!(
                target: "lx::agent",
                operation_id = %trace_op_id,
                scope = scope_label,
                base_checkpoint_id = %trace_base_cp,
                end_sequence = ?trace_end_seq,
                chunks = completed_chunks,
                persisted = true,
                "auto compact persisted and applied"
            );
            let summary_chars = notice.summary.chars().count();
            // 防抖前后统一使用 `estimated_tokens()` 同一口径，避免 `measured_anchor` 与 `chars/4` 混比误判。
            let before_est = context.estimated_tokens();
            if let Some(plan) = selected_plan {
                context.apply_completed_prefix_compact(
                    summary,
                    notice.model_label.clone(),
                    plan.item_cut,
                    plan.turn_cut,
                );
            } else {
                context.apply_auto_compact(summary);
            }
            if let Some(sid) = context.cache_session_id() {
                crate::chat::cache_diag::record_expected_rebuild(
                    sid,
                    crate::chat::cache_diag::ExpectedRebuildReason::AutoCompact,
                );
            }
            let after_est = context.estimated_tokens();
            if before_est > 0 && after_est.saturating_mul(10) >= before_est.saturating_mul(9) {
                context.consecutive_ineffective_compacts =
                    context.consecutive_ineffective_compacts.saturating_add(1);
                if context.consecutive_ineffective_compacts >= MAX_CONSECUTIVE_INEFFECTIVE_COMPACTS
                {
                    context.auto_compact_thrashing = true;
                    tracing::warn!(
                        target: "lx::agent",
                        before = before_est,
                        after = after_est,
                        "auto-compact paused after 3 consecutive ineffective compactions"
                    );
                }
            } else {
                context.consecutive_ineffective_compacts = 0;
                context.auto_compact_thrashing = false;
            }
            let _ = host
                .run_hook(crate::chat::hooks::HookDispatchRequest::PostCompact {
                    trigger: "auto".to_string(),
                    summary_chars,
                })
                .await;
            Ok(())
        }
        Err(HostError::Cancelled) => Err(HostError::Cancelled),
        Err(HostError::Failed { code }) => {
            if selected_plan.is_some() {
                // 正式提交被拒或范围过期时立即失效本计划，不静默转成二次付费临时压缩。
                context.invalidate_completed_prefix_plan();
            }
            tracing::warn!(
                target: "lx::agent",
                %code,
                operation_id = %trace_op_id,
                scope = scope_label,
                persisted = false,
                is_subagent = context.is_subagent(),
                "auto compact persistence failed"
            );
            handle_compact_failure(context, predicted, window, threshold)
        }
    }
}

/// 选择本次是否执行 `CompletedPrefix` 正式跨轮摘要；任一前提不满足时保守降级为 `InTurn`。
fn select_completed_prefix_plan(
    context: &ModelContext,
    threshold: u64,
    window: u64,
    reserve: u64,
    budget: SummaryBudgetPlan,
) -> Option<crate::chat::context::CompletedPrefixPlan> {
    if context.is_subagent() {
        return None;
    }
    let plan = context.completed_prefix_plan.clone()?;
    if plan.item_cut == 0 || plan.item_cut > context.items.len() {
        return None;
    }
    // 校验后缀加上最坏情况摘要（MAX_SUMMARY_CHARS / 4）与系统/工具固定开销后是否已到线：
    // 若仅压旧前缀仍会立刻再次触发压缩，优先走轮内兜底。
    let suffix_est = estimate_suffix_plus_worst_summary_tokens(context, plan.item_cut);
    if suffix_est >= threshold || suffix_est.saturating_add(reserve) >= window {
        return None;
    }
    // 正式路径提交前不允许有损截断：检查前缀内是否存在单原子单元超出当前预算。
    let max_unit_chars = budget.max_chars.map(|cap| {
        cap.saturating_sub(crate::chat::compact::MAX_SUMMARY_CHARS + 64)
            .max(4_096)
    });
    let max_unit_bytes = budget.token_budget.map(|token_budget| {
        let max_total = token_budget
            .saturating_sub(SUMMARY_PROTOCOL_OVERHEAD_TOKENS)
            .saturating_mul(2);
        // 预留摘要提示包装与前块滚动摘要开销（按最坏 UTF-8 4 字节/字符上界预留，避免中文/emoji 摘要在首块计费后才超预算）。
        let reserve_bytes = (crate::chat::compact::MAX_SUMMARY_CHARS * 4) + 8_192;
        usize::try_from(max_total)
            .unwrap_or(usize::MAX)
            .saturating_sub(reserve_bytes)
    });
    if prefix_requires_lossy_truncation(
        &context.items[..plan.item_cut],
        max_unit_chars,
        max_unit_bytes,
    ) {
        return None;
    }
    Some(plan)
}

/// 估算保留当前轮后缀 `items[item_cut..]` 加上最坏摘要和固定系统/工具开销的 token 数。
fn estimate_suffix_plus_worst_summary_tokens(context: &ModelContext, item_cut: usize) -> u64 {
    let mut chars = context.request.resolve_system_prompt().chars().count();
    chars = chars.saturating_add(crate::chat::compact::MAX_SUMMARY_CHARS + 256);
    if !context.tools_explicitly_disabled {
        chars = chars.saturating_add(estimate_tools_chars(&context.request.declared_tools()));
    }
    for item in &context.items[item_cut..] {
        chars = chars.saturating_add(item_chars(item));
    }
    u64::try_from(chars.div_ceil(4)).unwrap_or(u64::MAX)
}

/// 检查待正式覆盖前缀内是否存在单个原子单元超限（需要有损省略）。
fn prefix_requires_lossy_truncation(
    prefix: &[ModelItem],
    max_unit_chars: Option<usize>,
    max_unit_bytes: Option<usize>,
) -> bool {
    let mut cursor = 0usize;
    while cursor < prefix.len() {
        let unit_end = atomic_compact_unit_end(prefix, cursor);
        let mut unit_chars = 0usize;
        let mut unit_bytes = 0usize;
        for item in &prefix[cursor..unit_end] {
            let rendered = render_item_for_compact(item);
            if rendered.is_empty() {
                continue;
            }
            unit_chars = unit_chars.saturating_add(rendered.chars().count());
            unit_bytes = unit_bytes.saturating_add(rendered.len());
        }
        if max_unit_chars.is_some_and(|cap| unit_chars > cap)
            || max_unit_bytes.is_some_and(|cap| unit_bytes > cap)
        {
            return true;
        }
        cursor = unit_end;
    }
    false
}

/// 压缩失败降级策略：
/// - 子 agent 保持既有旧 360k 封顶预算收缩兼容行为；
/// - 主会话绝不静默删旧轮：只要仍有安全输出预留空间（`!no_room`）则抑制同长度重试并继续，
///   不把强制线 H 误判为硬上限；若 `predicted + output_reserve >= window`（无安全发送空间）则明确报错。
fn handle_compact_failure(
    context: &mut ModelContext,
    predicted: u64,
    window: u64,
    _threshold: u64,
) -> Result<(), HostError> {
    if context.is_subagent() {
        let legacy_threshold = (window.saturating_mul(AUTO_COMPACT_PERCENT) / 100)
            .min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
        context.shrink_uncompressed_to_budget(legacy_threshold.max(1));
        context.last_failed_compact_tokens = Some(predicted);
        return Ok(());
    }
    context.last_failed_compact_tokens = Some(predicted);
    let reserve = context.output_reserve_tokens.min(window / 2);
    if predicted.saturating_add(reserve) >= window {
        return Err(HostError::Failed {
            code: "context_limit_exceeded".to_string(),
        });
    }
    if !context.soft_compact_warned {
        context.soft_compact_warned = true;
        tracing::warn!(
            target: "lx::agent",
            predicted,
            window,
            reserve,
            "auto compact failed with remaining output headroom; backing off retry until further growth"
        );
    }
    Ok(())
}

/// 定位从 `start` 起的一个原子历史单元结束下标：
/// 若 `items[start]` 是 `AssistantToolCall`，则把连续的 `AssistantToolCall` 及其紧随对应的 `ToolResult`
/// 打包为一个原子单元，避免把工具调用和回执拆到不同摘要块。
fn atomic_compact_unit_end(items: &[ModelItem], start: usize) -> usize {
    if !matches!(items.get(start), Some(ModelItem::AssistantToolCall { .. })) {
        return (start + 1).min(items.len());
    }
    let mut end = start;
    let mut call_ids = std::collections::HashSet::new();
    while let Some(ModelItem::AssistantToolCall { call_id, .. }) = items.get(end) {
        call_ids.insert(call_id.as_str());
        end += 1;
    }
    while let Some(ModelItem::ToolResult { call_id, .. }) = items.get(end) {
        if !call_ids.contains(call_id.as_str()) {
            break;
        }
        end += 1;
    }
    end
}

/// 在严格不超 `budget` 字符的前提下对超限原子单元做头+尾有界投影，保留省略字符数与落盘路径提示。
fn truncate_oversized_unit(rendered: &str, budget: usize) -> String {
    let total_chars = rendered.chars().count();
    if total_chars <= budget {
        return rendered.to_string();
    }
    let spilled_note = crate::chat::agent_loop::micro_compact::extract_spilled_path(rendered)
        .map(|path| format!("; full output on disk: {path}"))
        .unwrap_or_default();
    let placeholder_overhead = 72 + spilled_note.chars().count();
    if budget <= placeholder_overhead + 8 {
        return rendered.chars().take(budget).collect();
    }
    let keep = budget.saturating_sub(placeholder_overhead);
    let head_keep = (keep * 2) / 3;
    let tail_keep = keep.saturating_sub(head_keep);
    let omitted = total_chars.saturating_sub(head_keep + tail_keep);
    let head: String = rendered.chars().take(head_keep).collect();
    let tail: String = rendered
        .chars()
        .skip(total_chars.saturating_sub(tail_keep))
        .collect();
    let marker =
        format!("\n... [{omitted} chars omitted to fit summary chunk budget{spilled_note}] ...\n");
    let combined = format!("{head}{marker}{tail}");
    if combined.chars().count() <= budget {
        combined
    } else {
        combined.chars().take(budget).collect()
    }
}

/// 按字符与 UTF-8 字节双重预算截断超限原子单元（头 2/3 + 尾 1/3，严格落在 UTF-8 字符边界）。
fn truncate_oversized_unit_bounded(
    rendered: &str,
    max_chars: Option<usize>,
    max_bytes: Option<usize>,
) -> String {
    let mut out = if let Some(cap) = max_chars {
        truncate_oversized_unit(rendered, cap)
    } else {
        rendered.to_string()
    };
    if let Some(byte_cap) = max_bytes
        && out.len() > byte_cap
    {
        // 按实际 UTF-8 字节占比迭代收紧字符预算，保证中文/emoji 仍保留「头 2/3 + 省略标记 + 尾 1/3」结构。
        let mut char_cap = (byte_cap / 2).max(1);
        for _ in 0..4 {
            let candidate = truncate_oversized_unit(&out, char_cap);
            if candidate.len() <= byte_cap {
                out = candidate;
                break;
            }
            let next_cap = char_cap.saturating_mul(byte_cap) / candidate.len().max(1);
            if next_cap == 0 || next_cap >= char_cap {
                char_cap /= 2;
            } else {
                char_cap = next_cap;
            }
            if char_cap == 0 {
                break;
            }
        }
        if out.len() > byte_cap {
            let mut end = byte_cap;
            while end > 0 && !out.is_char_boundary(end) {
                end -= 1;
            }
            out.truncate(end);
        }
    }
    out
}

/// 按给定字符预算与字节预算（分开校验，不混单位）从 `start` 起装填完整历史单元。
pub(crate) fn pack_next_compact_chunk_with_budget(
    items: &[ModelItem],
    start: usize,
    max_chars: Option<usize>,
    max_bytes: Option<usize>,
    allow_lossy_single_unit: bool,
) -> PackChunkResult {
    if start >= items.len() {
        return PackChunkResult::AllEmpty {
            next_index: items.len(),
        };
    }
    let mut cur = String::new();
    let mut cur_chars = 0usize;
    let mut cur_bytes = 0usize;
    let mut has_non_empty = false;
    let mut idx = start;
    while idx < items.len() {
        let unit_end = atomic_compact_unit_end(items, idx);
        let mut rendered = String::new();
        for item in &items[idx..unit_end] {
            rendered.push_str(&render_item_for_compact(item));
        }
        if rendered.is_empty() {
            // 空推理等不可转写项推进游标，绝不单独产生空摘要请求。
            idx = unit_end;
            continue;
        }
        let chars = rendered.chars().count();
        let bytes = rendered.len();
        let exceeds_chars = max_chars.is_some_and(|cap| cur_chars.saturating_add(chars) > cap);
        let exceeds_bytes = max_bytes.is_some_and(|cap| cur_bytes.saturating_add(bytes) > cap);
        if has_non_empty && (exceeds_chars || exceeds_bytes) {
            break;
        }
        let unit_exceeds =
            max_chars.is_some_and(|cap| chars > cap) || max_bytes.is_some_and(|cap| bytes > cap);
        if unit_exceeds {
            if !allow_lossy_single_unit {
                return PackChunkResult::UnitExceedsBudget;
            }
            let bounded = truncate_oversized_unit_bounded(&rendered, max_chars, max_bytes);
            if bounded.is_empty() {
                return PackChunkResult::UnitExceedsBudget;
            }
            cur.push_str(&bounded);
            has_non_empty = true;
            idx = unit_end;
            break;
        }
        cur.push_str(&rendered);
        cur_chars = cur_chars.saturating_add(chars);
        cur_bytes = cur_bytes.saturating_add(bytes);
        has_non_empty = true;
        idx = unit_end;
    }
    if !has_non_empty {
        return PackChunkResult::AllEmpty { next_index: idx };
    }
    PackChunkResult::Chunk {
        body: cur,
        item_count: idx.saturating_sub(start),
        next_index: idx,
    }
}

/// 按给定字符预算从 `start` 起装填完整历史单元，返回 `(body, item_count, next_index)`。
///
/// 保持 `AssistantToolCall` 与其匹配 `ToolResult` 原子成组不跨块；
/// 放不下的完整单元保留在 `next_index` 顺延给下一块，绝不静默截断块尾；
/// 仅单个原子单元本身超过 `max_chunk_chars` 时生成严格不超预算的头+尾有界投影并推进该单元。
#[cfg(test)]
pub(crate) fn pack_next_compact_chunk(
    items: &[ModelItem],
    start: usize,
    max_chunk_chars: usize,
) -> Option<(String, usize, usize)> {
    match pack_next_compact_chunk_with_budget(
        items,
        start,
        Some(max_chunk_chars.max(1)),
        None,
        true,
    ) {
        PackChunkResult::Chunk {
            body,
            item_count,
            next_index,
        } => Some((body, item_count, next_index)),
        PackChunkResult::AllEmpty { .. } | PackChunkResult::UnitExceedsBudget => None,
    }
}

/// 估算已声明工具列表的序列化字符数（用于无实测锚点时的上下文占用回退估算）。
pub(crate) fn estimate_tools_chars(tools: &[crate::chat::tools::ToolDecl]) -> usize {
    tools
        .iter()
        .map(|tool| {
            let params_len = serde_json::to_string(&tool.parameters)
                .map(|s| s.len())
                .unwrap_or(0);
            tool.name.len() + tool.description.len() + params_len + 32
        })
        .sum()
}
