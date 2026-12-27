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

    /// 计算是否达到自动压缩触发条件：返回 `(due, predicted, window)`。
    ///
    /// 触发规则：`predicted >= min(window * 90%, 360K) || predicted + reserve >= window`。
    pub(crate) fn auto_compact_trigger_state(&self) -> (bool, u64, u64) {
        let window = self
            .context_limit
            .unwrap_or(FALLBACK_CONTEXT_LIMIT_TOKENS)
            .max(1);
        let pct_threshold = window.saturating_mul(AUTO_COMPACT_PERCENT) / 100;
        let threshold = pct_threshold.min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
        let reserve = self.output_reserve_tokens.min(window / 2);
        let predicted = self.predicted_next_tokens();
        let due = predicted >= threshold || predicted.saturating_add(reserve) >= window;
        (due, predicted, window)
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
        self.compact_summary = Some(summary);
        self.compact_summary_model_label = None;
        self.completed_prefix_plan = None;
        self.last_failed_compact_tokens = None;
        self.soft_compact_warned = false;
        self.measured_anchor = None;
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
            self.completed_prefix_plan = None;
        }
        self.measured_anchor = None;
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

/// 主会话或子 agent 上下文达到阈值时执行一次自动压缩。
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
    if context.items.len() <= 1 || !has_compactable_prefix(&context.items) {
        return Ok(());
    }
    let (due, _, _) = context.auto_compact_trigger_state();
    if !due {
        return Ok(());
    }
    // 第 2 层优先：发起 LLM 摘要前（包括防抖熔断态）均先尝试零成本 Micro-Compact；
    // 若清理后已回落到触发线以下则直接跳过 LLM 摘要。
    let idle_ttl_ms = context.idle_cache_ttl_ms();
    if super::micro_compact::maybe_micro_compact(host, context, None, idle_ttl_ms, true).await {
        let (still_due, _, _) = context.auto_compact_trigger_state();
        if !still_due {
            return Ok(());
        }
    }
    let (_, predicted, window) = context.auto_compact_trigger_state();
    // 连续无效压缩防抖熔断：软阈值下暂停自动摘要，仅保留硬超限兜底。
    if context.auto_compact_thrashing && predicted < window {
        return Ok(());
    }
    // 软阈值压缩失败后实施实质退避：在未触达硬窗口且增量不足 5% 窗口前不原地反复请求摘要模型。
    if let Some(failed_at) = context.last_failed_compact_tokens
        && predicted < window
    {
        let retry_step = (window / 20).max(4_096);
        if predicted < failed_at.saturating_add(retry_step) {
            return Ok(());
        }
    }
    if context.items().is_empty() {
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
            "auto compact cancelled by PreCompact hook"
        );
        return Ok(());
    }

    let threshold =
        (window.saturating_mul(AUTO_COMPACT_PERCENT) / 100).min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
    let reserve = context.output_reserve_tokens.min(window / 2);
    let selected_plan = select_completed_prefix_plan(context, threshold, window, reserve);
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
    let slice = &context.items()[..total_items];
    let mut cursor = 0usize;
    let mut chunk_idx = 0usize;
    while cursor < total_items {
        let mut header = String::new();
        if let Some(prev) = rolling_summary.as_deref() {
            header.push_str(&format!("### Earlier compact summary\n{prev}\n\n"));
        }
        // 预先扣除前续 rolling_summary 与分段标题的真实字符数，再按完整历史单元装填，
        // 放不下的完整项顺延至下一块，绝不静默截断块尾却仍把游标推进为已覆盖。
        let chunk_header_reserve = 32usize;
        let remaining_budget = MAX_TRANSCRIPT_CHARS
            .saturating_sub(header.chars().count().saturating_add(chunk_header_reserve))
            .max(4_096);
        let Some((chunk_body, chunk_items, next_cursor)) =
            pack_next_compact_chunk(slice, cursor, remaining_budget)
        else {
            break;
        };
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
        cursor = next_cursor;
        chunk_idx += 1;
        let outcome = stream_one(request, cancel.clone()).await;
        if *cancel.borrow() {
            return Err(HostError::Cancelled);
        }
        if let StopReason::Failed { code } = &outcome.stop {
            tracing::warn!(
                target: "lx::agent",
                %code,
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
                        "auto compact returned tool calls; aborting summary"
                    );
                    return handle_compact_failure(context, predicted, window, threshold);
                }
                _ => {}
            }
        }
        match validate_summary(&text) {
            Ok(summary) => rolling_summary = Some(summary),
            Err(message) => {
                tracing::warn!(
                    target: "lx::agent",
                    %message,
                    "auto compact summary invalid"
                );
                return handle_compact_failure(context, predicted, window, threshold);
            }
        }
    }

    if cursor != total_items {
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
    // 正式路径提交前不允许有损截断：若前缀内存在单原子单元超出字符上限，降级到轮内临时路径。
    let safe_unit_budget = MAX_TRANSCRIPT_CHARS
        .saturating_sub(crate::chat::compact::MAX_SUMMARY_CHARS + 64)
        .max(4_096);
    if prefix_requires_lossy_truncation(&context.items[..plan.item_cut], safe_unit_budget) {
        return None;
    }
    Some(plan)
}

/// 估算保留当前轮后缀 `items[item_cut..]` 加上最坏摘要和固定系统/工具开销的 token 数。
fn estimate_suffix_plus_worst_summary_tokens(context: &ModelContext, item_cut: usize) -> u64 {
    let mut chars = context
        .request
        .system_prompt
        .as_deref()
        .map_or(0, |s| s.chars().count());
    chars = chars.saturating_add(crate::chat::compact::MAX_SUMMARY_CHARS + 256);
    for decl in context.request.tools.iter() {
        chars = chars.saturating_add(decl.name.chars().count());
        chars = chars.saturating_add(decl.description.chars().count());
        chars = chars.saturating_add(decl.parameters.to_string().chars().count());
    }
    for item in &context.items[item_cut..] {
        chars = chars.saturating_add(item_chars(item));
    }
    u64::try_from(chars.div_ceil(4)).unwrap_or(u64::MAX)
}

/// 检查待正式覆盖前缀内是否存在单个原子单元超限（需要有损省略）。
fn prefix_requires_lossy_truncation(prefix: &[ModelItem], max_unit_chars: usize) -> bool {
    let mut cursor = 0usize;
    while cursor < prefix.len() {
        let unit_end = atomic_compact_unit_end(prefix, cursor);
        let mut unit_chars = 0usize;
        for item in &prefix[cursor..unit_end] {
            let rendered = render_item_for_compact(item);
            if rendered.is_empty() {
                continue;
            }
            if unit_chars > 0 {
                unit_chars = unit_chars.saturating_add(2);
            }
            unit_chars = unit_chars.saturating_add(rendered.chars().count());
        }
        if unit_chars > max_unit_chars {
            return true;
        }
        cursor = unit_end;
    }
    false
}

/// 压缩失败降级策略：
/// - 子 agent 保持既有预算收缩兼容行为；
/// - 主会话绝不静默删旧轮：软阈值下抑制同长度重试并继续，硬窗口不足时明确报错。
fn handle_compact_failure(
    context: &mut ModelContext,
    predicted: u64,
    window: u64,
    threshold: u64,
) -> Result<(), HostError> {
    if context.is_subagent() {
        context.shrink_uncompressed_to_budget(threshold.max(1));
        context.last_failed_compact_tokens = Some(predicted);
        return Ok(());
    }
    context.last_failed_compact_tokens = Some(predicted);
    if predicted >= window {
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
            "auto compact failed below hard context limit; backing off retry until further growth"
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

/// 按给定字符预算从 `start` 起装填完整历史单元，返回 `(body, item_count, next_index)`。
///
/// 保持 `AssistantToolCall` 与其匹配 `ToolResult` 原子成组不跨块；
/// 放不下的完整单元保留在 `next_index` 顺延给下一块，绝不静默截断块尾；
/// 仅单个原子单元本身超过 `max_chunk_chars` 时生成严格不超预算的头+尾有界投影并推进该单元。
pub(crate) fn pack_next_compact_chunk(
    items: &[ModelItem],
    start: usize,
    max_chunk_chars: usize,
) -> Option<(String, usize, usize)> {
    if start >= items.len() {
        return None;
    }
    let budget = max_chunk_chars.max(1);
    let mut cur = String::new();
    let mut cur_chars = 0usize;
    let mut idx = start;
    while idx < items.len() {
        let unit_end = atomic_compact_unit_end(items, idx);
        let mut rendered = String::new();
        for item in &items[idx..unit_end] {
            rendered.push_str(&render_item_for_compact(item));
        }
        let chars = rendered.chars().count();
        if idx > start && cur_chars.saturating_add(chars) > budget {
            break;
        }
        if chars > budget {
            cur.push_str(&truncate_oversized_unit(&rendered, budget));
            idx = unit_end;
            break;
        }
        cur.push_str(&rendered);
        cur_chars = cur_chars.saturating_add(chars);
        idx = unit_end;
    }
    Some((cur, idx.saturating_sub(start), idx))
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
