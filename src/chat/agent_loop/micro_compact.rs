//! 第 2 层上下文治理：缓存感知 Micro-Compaction（零 LLM 成本旧工具输出清理）。
//!
//! 仅在「Prompt Cache 大概率已过期（空闲 ≥ 传输层自适应 TTL）且可回收 ≥ 20K tokens」
//! 或「热缓存软压力（突破 `min(window * 65%, 200K)`，保护当前轮 `read` 且可回收 ≥ 30K tokens）」
//! 或「`auto_compact` 强压兜底（`force_pressure_check` 且可回收 ≥ 10K tokens）」时执行，
//! 避免高频改写消息前缀击穿高命中率的 Prompt Cache。
//!
//! 跨轮一致性不变量：
//! - 先通过 `AgentHost::mark_tools_context_cleared` 将 `context_cleared_at_ms` 写入 DB（非破坏性，
//!   不改动原 `result_json` / `model_output`）；
//! - 轮内替换与 `src/chat/context/replay.rs` 跨轮回放共用同一纯函数
//!   [`format_cleared_tool_placeholder`]，确保跨轮前缀字节级完全一致。

use std::collections::HashMap;

use crate::chat::events::ModelItem;

use super::context::ModelContext;
use super::{AgentHost, FALLBACK_CONTEXT_LIMIT_TOKENS};

/// 始终保护不动、不清理的最近工具调用数量。
pub const MICRO_COMPACT_KEEP_RECENT_TOOL_CALLS: usize = 10;
/// 空闲缓存过期路径触发所需的最小净回收 token 数。
pub const MICRO_COMPACT_MIN_IDLE_SAVINGS_TOKENS: u64 = 20_000;
/// 软上限热缓存压力路径触发所需的最小净回收 token 数（避免低收益频繁打碎热缓存前缀）。
pub const MICRO_COMPACT_MIN_PRESSURE_SAVINGS_TOKENS: u64 = 30_000;
/// `auto_compact` 强压兜底路径（`force_pressure_check`）的最小净回收 token 数。
pub const MICRO_COMPACT_MIN_FORCE_SAVINGS_TOKENS: u64 = 10_000;
/// 软上限比例（%）。
pub const MICRO_COMPACT_SOFT_PERCENT: u64 = 65;
/// 软上限封顶（针对 1M 等大窗口模型，避免拖到 650K 才开始清理）。
pub const MICRO_COMPACT_SOFT_CAP_TOKENS: u64 = 200_000;
/// 小于该字节数的工具输出不做清理（收益微弱且常为关键状态回执）。
pub const MICRO_COMPACT_MIN_ITEM_BYTES: usize = 1024;
/// 占位符前缀（用于识别已被清理的工具结果，避免重复处理）。
pub const CLEARED_PLACEHOLDER_PREFIX: &str = "[Old tool result cleared:";

/// 按真实传输协议标识（如 `"anthropic"` / `"openai"` / `"responses"` / `"gemini"`）返回空闲缓存过期判定阈值（毫秒）。
pub fn idle_cache_ttl_ms(transport: &str, prompt_cache_ttl_1h: bool) -> u64 {
    if transport.eq_ignore_ascii_case("anthropic") {
        if prompt_cache_ttl_1h {
            65 * 60 * 1_000
        } else {
            6 * 60 * 1_000
        }
    } else {
        10 * 60 * 1_000
    }
}

/// 按供应商名称回退返回合理的空闲缓存过期判定阈值（毫秒）。
///
/// - Anthropic（默认 5 分钟 ephemeral TTL）：6 分钟（360s）；若配置 1 小时 TTL 则 65 分钟（3900s）；
/// - OpenAI / Responses / Google Gemini / DeepSeek（无写缓存溢价，隐式/内存缓存常在 5–15m 驱逐）：10 分钟（600s）。
pub fn idle_cache_ttl_ms_for_provider(provider: &str, prompt_cache_ttl_1h: bool) -> u64 {
    let lower = provider.to_ascii_lowercase();
    if lower.contains("anthropic") || lower.contains("claude") {
        if prompt_cache_ttl_1h {
            65 * 60 * 1_000
        } else {
            6 * 60 * 1_000
        }
    } else {
        10 * 60 * 1_000
    }
}

/// 豁免 Micro-Compact 的工具名单：计划、提问、子代理调度与 MCP schema 检索结果需保留。
pub fn is_micro_compact_exempt(tool_name: &str) -> bool {
    crate::chat::plan::is_todo_tool_name(tool_name)
        || matches!(
            tool_name,
            "enter_plan"
                | "bind_plan_docs"
                | "request_build"
                | "ask"
                | "ask_async"
                | "spawn_agent"
                | "wait_agent"
                | "mcp_search"
        )
}

/// 从第 1 层落盘预览或进程输出尾部提示中提取完整落盘文件路径（若存在）。
pub fn extract_spilled_path(content: &str) -> Option<&str> {
    crate::chat::tools::spill::extract_spilled_path(content)
}

/// 构造确定性英文紧凑占位符（轮内清理与跨轮 `replay.rs` 回放唯一真相源）。
pub fn format_cleared_tool_placeholder(
    tool_name: &str,
    original_bytes: usize,
    spilled_path: Option<&str>,
) -> String {
    match spilled_path {
        Some(path) => format!(
            "{CLEARED_PLACEHOLDER_PREFIX} `{tool_name}` ({original_bytes} bytes; full output saved at {path}). Re-read if needed.]"
        ),
        None => format!(
            "{CLEARED_PLACEHOLDER_PREFIX} `{tool_name}` ({original_bytes} bytes). Re-run or re-read if needed.]"
        ),
    }
}

/// Micro-Compact 候选替换项。
struct ClearCandidate {
    item_index: usize,
    call_id: String,
    placeholder: String,
    saved_bytes: usize,
}

/// 规划可清理的旧工具结果列表（纯函数，便于单测）。
/// 查找当前真实用户轮在 `items` 中的起始索引（跳过合成 `<system-update>` 等注入消息）。
fn last_real_user_index(context: &ModelContext) -> Option<usize> {
    context
        .items()
        .iter()
        .enumerate()
        .rev()
        .find_map(|(idx, item)| {
            if context.synthetic_user_indices.contains(&idx) {
                return None;
            }
            matches!(item, ModelItem::UserText(_) | ModelItem::UserContent { .. }).then_some(idx)
        })
}

/// 扫描并收集本轮待清理候选与估算可回收 token 数（纯函数，无副作用）。
///
/// 若 `protect_reads_from` 为 `Some(start)`（热缓存软压力路径），跳过 `idx >= start` 的 `read` 结果，
/// 避免把当前用户轮刚读完的源码清掉引发「失忆 → 重读」正反馈。
fn plan_candidates(
    items: &[ModelItem],
    protect_reads_from: Option<usize>,
) -> (Vec<ClearCandidate>, u64) {
    // 1. 建立 call_id -> tool_name 映射，并收集所有 ToolResult 索引。
    let mut call_names: HashMap<&str, &str> = HashMap::new();
    let mut result_indices: Vec<usize> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        match item {
            ModelItem::AssistantToolCall { call_id, name, .. } => {
                call_names.insert(call_id.as_str(), name.as_str());
            }
            ModelItem::ToolResult { .. } => {
                result_indices.push(idx);
            }
            _ => {}
        }
    }
    if result_indices.len() <= MICRO_COMPACT_KEEP_RECENT_TOOL_CALLS {
        return (Vec::new(), 0);
    }
    let clearable_count = result_indices.len() - MICRO_COMPACT_KEEP_RECENT_TOOL_CALLS;
    let mut candidates = Vec::new();
    let mut total_saved_bytes = 0usize;

    for &idx in &result_indices[..clearable_count] {
        let ModelItem::ToolResult {
            call_id,
            content,
            images,
            ..
        } = &items[idx]
        else {
            continue;
        };
        if content.starts_with(CLEARED_PLACEHOLDER_PREFIX) {
            continue;
        }
        if content.len() < MICRO_COMPACT_MIN_ITEM_BYTES && images.is_empty() {
            continue;
        }
        let tool_name = call_names.get(call_id.as_str()).copied().unwrap_or("tool");
        if is_micro_compact_exempt(tool_name) {
            continue;
        }
        if let Some(turn_start) = protect_reads_from
            && idx >= turn_start
            && tool_name == "read"
        {
            continue;
        }
        let spilled_path = extract_spilled_path(content);
        // 与 `replay.rs` 字节级对齐：剔除历史缺失图片回放追加的后缀再计算原文字节数。
        const MISSING_IMAGE_NOTE: &str = "\n[image no longer available]";
        let mut base_content = content.as_str();
        while let Some(stripped) = base_content.strip_suffix(MISSING_IMAGE_NOTE) {
            base_content = stripped;
        }
        let placeholder =
            format_cleared_tool_placeholder(tool_name, base_content.len(), spilled_path);
        let image_bytes_equiv = images.len() * 1600 * 4;
        let original_equiv = content.len().saturating_add(image_bytes_equiv);
        if original_equiv <= placeholder.len() {
            continue;
        }
        let saved = original_equiv - placeholder.len();
        total_saved_bytes = total_saved_bytes.saturating_add(saved);
        candidates.push(ClearCandidate {
            item_index: idx,
            call_id: call_id.clone(),
            placeholder,
            saved_bytes: saved,
        });
    }

    let saved_tokens = u64::try_from(total_saved_bytes.div_ceil(4)).unwrap_or(u64::MAX);
    (candidates, saved_tokens)
}

/// 计算当前窗口对应的 Micro-Compact 软上限（`min(window * 65%, 200K)`）。
pub fn soft_threshold_tokens(context_limit: Option<u64>) -> u64 {
    let window = context_limit
        .unwrap_or(FALLBACK_CONTEXT_LIMIT_TOKENS)
        .max(1);
    let pct = window.saturating_mul(MICRO_COMPACT_SOFT_PERCENT) / 100;
    pct.min(MICRO_COMPACT_SOFT_CAP_TOKENS)
}

/// Micro-Compact 清理回本观测摘要（只读指标；不改变硬容量保护决策）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicroCompactPaybackEstimate {
    pub candidate_count: usize,
    pub earliest_mutated_index: usize,
    pub saved_tokens: u64,
    pub at_risk_cached_tokens: Option<u64>,
    pub break_even_requests: Option<f64>,
}

/// 计算一次清理的简单回本步数：`D * (pF - pR) / (S * pR)`。
///
/// 仅在 `S > 0`、`D` 已知、费率合法（`pR > 0`, `pF > pR`）且商为有限数时返回确定值；
/// 任何缺价、零除、非正溢价或上下溢均返回 `None`，绝不猜测或返回 `INFINITY`。
pub fn estimate_payback_requests(
    saved_tokens: u64,
    at_risk_cached_tokens: Option<u64>,
    fresh_price_per_m: Option<f64>,
    cache_read_price_per_m: Option<f64>,
) -> Option<f64> {
    if saved_tokens == 0 {
        return None;
    }
    let d = at_risk_cached_tokens?;
    let p_f = fresh_price_per_m?;
    let p_r = cache_read_price_per_m?;
    if !p_f.is_finite() || !p_r.is_finite() || p_r <= 0.0 || p_f <= p_r {
        return None;
    }
    let steps = (d as f64) * (p_f - p_r) / ((saved_tokens as f64) * p_r);
    steps.is_finite().then_some(steps)
}

/// 在采样前按缓存感知策略尝试执行零 LLM 成本 Micro-Compact。
///
/// 返回 `true` 表示已成功落库并原地替换旧工具结果，调用方可据此跳过 LLM Auto-Compact。
pub(crate) async fn maybe_micro_compact<H: AgentHost>(
    host: &mut H,
    context: &mut ModelContext,
    idle_elapsed_ms: Option<u64>,
    idle_ttl_ms: u64,
    force_pressure_check: bool,
) -> bool {
    if context.items().len() <= 1
        || (context.tools_explicitly_disabled && !force_pressure_check)
        || matches!(
            context.request.purpose,
            crate::chat::events::RequestPurpose::CompactSummary
                | crate::chat::events::RequestPurpose::Report
                | crate::chat::events::RequestPurpose::Btw
                | crate::chat::events::RequestPurpose::SubagentFinalSummary
        )
    {
        return false;
    }
    let predicted = context.predicted_next_tokens();
    let thresholds = context.auto_compact_thresholds();
    let soft_limit = thresholds.micro_soft;
    let idle_expired = idle_elapsed_ms.is_some_and(|elapsed| elapsed >= idle_ttl_ms);
    let under_pressure = force_pressure_check || predicted >= soft_limit;
    if !idle_expired && !under_pressure {
        return false;
    }
    // 热缓存高命中保护（设计 C §7.4）：有效连续高命中、未空闲过期、非强制且低于延迟上限 D 时，
    // 暂缓普通压力清理，避免在 `[M, D)` 内提前改写前缀破坏缓存。
    let reserve = context.output_reserve_tokens.min(thresholds.window / 2);
    let forced = force_pressure_check
        || predicted.saturating_add(reserve) >= thresholds.window
        || (thresholds.dynamic_enabled && predicted >= thresholds.force_at);
    if !forced
        && !idle_expired
        && predicted < thresholds.defer_until
        && context.has_hot_cache_protection(idle_elapsed_ms, idle_ttl_ms)
    {
        return false;
    }

    let hot_soft_pressure = under_pressure && !idle_expired && !force_pressure_check;
    let protect_reads_from = if hot_soft_pressure {
        last_real_user_index(context)
    } else {
        None
    };
    let (candidates, saved_tokens) = plan_candidates(context.items(), protect_reads_from);
    if candidates.is_empty() {
        return false;
    }
    let min_savings = if force_pressure_check {
        MICRO_COMPACT_MIN_FORCE_SAVINGS_TOKENS
    } else if hot_soft_pressure {
        MICRO_COMPACT_MIN_PRESSURE_SAVINGS_TOKENS
    } else {
        MICRO_COMPACT_MIN_IDLE_SAVINGS_TOKENS
    };
    if saved_tokens < min_savings {
        return false;
    }

    let call_ids: Vec<String> = candidates.iter().map(|c| c.call_id.clone()).collect();
    let cleared_at_ms = crate::db::now_ms();
    if let Err(err) = host
        .mark_tools_context_cleared(&call_ids, cleared_at_ms)
        .await
    {
        tracing::warn!(
            target: "lx::agent",
            error = ?err,
            cleared_count = call_ids.len(),
            "micro-compact DB persistence failed; skipping in-memory clear to preserve replay parity"
        );
        return false;
    }

    let earliest_mutated_index = candidates.first().map(|c| c.item_index);
    let covered_count = context
        .measured_anchor()
        .map_or(0, |anchor| anchor.covered_item_count);
    let mut total_saved_bytes = 0usize;
    let mut anchor_deduct_tokens = 0u64;
    for candidate in candidates {
        if let Some(ModelItem::ToolResult {
            content, images, ..
        }) = context.items_mut().get_mut(candidate.item_index)
        {
            if candidate.item_index < covered_count {
                // 只从实测锚点扣减已覆盖项的保守文本字符回收（向下除以 4），
                // 避免中文 UTF-8 字节口径多扣、不对图片额外推测扣减、也不对未覆盖尾部重复扣减。
                let old_chars = content.chars().count();
                let new_chars = candidate.placeholder.chars().count();
                let char_saved = old_chars.saturating_sub(new_chars);
                anchor_deduct_tokens = anchor_deduct_tokens.saturating_add((char_saved / 4) as u64);
            }
            *content = candidate.placeholder;
            images.clear();
            total_saved_bytes = total_saved_bytes.saturating_add(candidate.saved_bytes);
        }
    }
    context.deduct_measured_anchor_tokens(anchor_deduct_tokens);
    // 轻量清理已实际改写历史前缀，立即清零本轮高缓存命中证据。
    context.clear_cache_hit_evidence();
    let session_id = context.cache_session_id().map(str::to_string);
    if let Some(sid) = session_id.as_deref() {
        crate::chat::cache_diag::record_expected_rebuild(
            sid,
            crate::chat::cache_diag::ExpectedRebuildReason::MicroCompact,
        );
    }
    let at_risk_cached_tokens = session_id
        .as_deref()
        .and_then(crate::chat::cache_diag::last_cache_read_tokens);
    let catalog_pricing = crate::config::ai::presets::catalog_model_pricing(
        &context.request.model.provider,
        &context.request.model.model,
    );
    let estimate = MicroCompactPaybackEstimate {
        candidate_count: call_ids.len(),
        earliest_mutated_index: earliest_mutated_index.unwrap_or(0),
        saved_tokens,
        at_risk_cached_tokens,
        break_even_requests: estimate_payback_requests(
            saved_tokens,
            at_risk_cached_tokens,
            catalog_pricing.as_ref().and_then(|p| p.input),
            catalog_pricing.as_ref().and_then(|p| p.cache_read),
        ),
    };
    tracing::info!(
        target: "lx::agent",
        cleared_tools = estimate.candidate_count,
        earliest_mutated_index = estimate.earliest_mutated_index,
        saved_tokens = estimate.saved_tokens,
        saved_bytes = total_saved_bytes,
        at_risk_cached_tokens = ?estimate.at_risk_cached_tokens,
        break_even_requests = ?estimate.break_even_requests,
        idle_expired,
        under_pressure,
        force_pressure_check,
        "micro-compact cleared stale tool results"
    );
    true
}

#[cfg(test)]
mod tests;
