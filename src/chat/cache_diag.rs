//! Prompt Cache 前缀诊断：只读哈希观察器，定位 tools/system/历史项意外变更。
//!
//! 不参与请求构造；每个会话记住上一次请求前的 4 段指纹（tools、system head、
//! 静态 tail、逐项历史），变化时打一条 `target: "lx::cache"` 告警并指明变更段。
//! 只保留有界内存态（最多 256 个会话），无 IO、无额外依赖。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};

/// 最多缓存的会话指纹数（防止长生命周期进程无限增长）。
const MAX_TRACKED_SESSIONS: usize = 256;

/// 主动受控重写原因（仅用于缓存诊断归因，不改变请求内容）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedRebuildReason {
    MicroCompact,
    AutoCompact,
    Rewind,
    McpSnapshotUpdate,
}

impl ExpectedRebuildReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MicroCompact => "micro_compact",
            Self::AutoCompact => "auto_compact",
            Self::Rewind => "rewind",
            Self::McpSnapshotUpdate => "mcp_snapshot_update",
        }
    }
}

/// 缓存观测互斥主类别（按设计文档 3.2 优先级判定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheObservationCategory {
    UnknownUsage,
    NewBaseline,
    ExpectedRebuild,
    PrefixChange,
    UnexplainedDrop,
    ReuseOrAppend,
}

impl CacheObservationCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnknownUsage => "unknown_usage",
            Self::NewBaseline => "new_baseline",
            Self::ExpectedRebuild => "expected_rebuild",
            Self::PrefixChange => "prefix_change",
            Self::UnexplainedDrop => "unexplained_drop",
            Self::ReuseOrAppend => "reuse_or_append",
        }
    }
}

/// 请求发出前的缓存指纹观察快照，供响应结束后结合真实 usage 归类。
#[derive(Debug, Clone)]
pub(crate) struct RequestCacheContext {
    session: String,
    kind: &'static str,
    has_prev_baseline: bool,
    diff: Option<PrefixDiff>,
    expected_rebuild: Option<ExpectedRebuildReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheFingerprint {
    model_config_hash: u64,
    tools_hash: u64,
    system_head_hash: u64,
    static_tail_hash: u64,
    item_hashes: Vec<u64>,
    tools_len: usize,
    system_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrefixDiff {
    model_changed: bool,
    tools_changed: bool,
    head_changed: bool,
    tail_changed: bool,
    diff_item_index: Option<usize>,
    history_shortened: bool,
}

impl PrefixDiff {
    fn any_changed(&self) -> bool {
        self.model_changed
            || self.tools_changed
            || self.head_changed
            || self.tail_changed
            || self.diff_item_index.is_some()
            || self.history_shortened
    }

    fn prefix_mutated(&self) -> bool {
        self.tools_changed
            || self.head_changed
            || self.tail_changed
            || self.diff_item_index.is_some()
            || self.history_shortened
    }
}

#[derive(Default)]
struct Tracker {
    seq: u64,
    sessions: HashMap<String, (u64, CacheFingerprint)>,
    pending_rebuilds: HashMap<String, ExpectedRebuildReason>,
    last_cache_read: HashMap<String, u64>,
}

/// 单会话最近一次前缀指纹（有界 LRU）。
static PREFIXES: OnceLock<Mutex<Tracker>> = OnceLock::new();

fn hash_value<T: Hash>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn hash_item(item: &ModelItem) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match item {
        ModelItem::UserText(text) => {
            0u8.hash(&mut hasher);
            text.hash(&mut hasher);
        }
        ModelItem::UserContent { text, images } => {
            1u8.hash(&mut hasher);
            text.hash(&mut hasher);
            images.len().hash(&mut hasher);
            for image in images {
                image.mime.hash(&mut hasher);
                image.bytes.as_slice().hash(&mut hasher);
            }
        }
        ModelItem::AssistantReasoning {
            text,
            provider_metadata_json,
        } => {
            5u8.hash(&mut hasher);
            text.hash(&mut hasher);
            provider_metadata_json.hash(&mut hasher);
        }
        ModelItem::AssistantText(text) => {
            2u8.hash(&mut hasher);
            text.hash(&mut hasher);
        }
        ModelItem::AssistantSignedText {
            text,
            provider_metadata_json,
        } => {
            6u8.hash(&mut hasher);
            text.hash(&mut hasher);
            provider_metadata_json.hash(&mut hasher);
        }
        ModelItem::AssistantToolCall {
            call_id,
            name,
            input,
            provider_metadata_json,
        } => {
            3u8.hash(&mut hasher);
            call_id.hash(&mut hasher);
            name.hash(&mut hasher);
            input.to_string().hash(&mut hasher);
            provider_metadata_json.hash(&mut hasher);
        }
        ModelItem::ToolResult {
            call_id,
            content,
            is_error,
            images,
        } => {
            4u8.hash(&mut hasher);
            call_id.hash(&mut hasher);
            content.hash(&mut hasher);
            is_error.hash(&mut hasher);
            images.len().hash(&mut hasher);
            for image in images {
                image.mime.hash(&mut hasher);
                image.bytes.as_slice().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

fn compute_fingerprint(request: &ChatRequest) -> CacheFingerprint {
    let mut model_hasher = std::collections::hash_map::DefaultHasher::new();
    request.model.provider.hash(&mut model_hasher);
    request.model.model.hash(&mut model_hasher);
    request.model.variant.hash(&mut model_hasher);
    if let Some(params) = &request.variant_params {
        params.to_string().hash(&mut model_hasher);
    }
    let model_config_hash = model_hasher.finish();

    let decls = request.declared_tools();
    let mut tools_hasher = std::collections::hash_map::DefaultHasher::new();
    decls.len().hash(&mut tools_hasher);
    for decl in decls.iter() {
        decl.name.hash(&mut tools_hasher);
        decl.description.hash(&mut tools_hasher);
        decl.parameters.to_string().hash(&mut tools_hasher);
    }
    let tools_hash = tools_hasher.finish();

    let resolved;
    let system_text = match request.system_prompt.as_deref() {
        Some(prompt) => prompt,
        None => {
            resolved = crate::chat::prompt::system_prompt();
            &resolved
        }
    };
    let parts = crate::chat::transport::SystemPromptParts::split(system_text);
    let system_head_hash = hash_value(&parts.head);
    let static_tail_hash = hash_value(&parts.tail);

    let item_hashes = if !request.items.is_empty() {
        request.items.iter().map(hash_item).collect()
    } else {
        request
            .turns
            .iter()
            .map(|turn| {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                7u8.hash(&mut hasher);
                turn.role.hash(&mut hasher);
                turn.text.hash(&mut hasher);
                turn.reasoning_metadata.hash(&mut hasher);
                hasher.finish()
            })
            .collect()
    };

    CacheFingerprint {
        model_config_hash,
        tools_hash,
        system_head_hash,
        static_tail_hash,
        item_hashes,
        tools_len: decls.len(),
        system_bytes: system_text.len(),
    }
}

fn diff_fingerprints(prev: &CacheFingerprint, cur: &CacheFingerprint) -> PrefixDiff {
    let shared = prev.item_hashes.len().min(cur.item_hashes.len());
    let diff_item_index = (0..shared).find(|&idx| prev.item_hashes[idx] != cur.item_hashes[idx]);
    PrefixDiff {
        model_changed: prev.model_config_hash != cur.model_config_hash,
        tools_changed: prev.tools_hash != cur.tools_hash,
        head_changed: prev.system_head_hash != cur.system_head_hash,
        tail_changed: prev.static_tail_hash != cur.static_tail_hash,
        diff_item_index,
        history_shortened: cur.item_hashes.len() < prev.item_hashes.len(),
    }
}

/// 按互斥优先级归类一次缓存观测（用于生产观测与离线评测）。
pub(crate) fn classify_observation(
    has_prev_baseline: bool,
    diff: Option<&PrefixDiff>,
    expected_rebuild: Option<ExpectedRebuildReason>,
    prev_cache_read: Option<u64>,
    cur_cache_read: Option<u64>,
    has_usage: bool,
) -> CacheObservationCategory {
    if !has_usage {
        return CacheObservationCategory::UnknownUsage;
    }
    if !has_prev_baseline || diff.is_some_and(|d| d.model_changed) {
        return CacheObservationCategory::NewBaseline;
    }
    if diff.is_some_and(PrefixDiff::prefix_mutated) {
        return if expected_rebuild.is_some() {
            CacheObservationCategory::ExpectedRebuild
        } else {
            CacheObservationCategory::PrefixChange
        };
    }
    let (Some(prev_r), Some(cur_r)) = (prev_cache_read, cur_cache_read) else {
        return CacheObservationCategory::UnknownUsage;
    };
    if cur_r < prev_r {
        return CacheObservationCategory::UnexplainedDrop;
    }
    CacheObservationCategory::ReuseOrAppend
}

/// 登记一次受控前缀改写原因，供下一次 `observe_request` 区分预期重建与意外变异。
pub fn record_expected_rebuild(session: &str, reason: ExpectedRebuildReason) {
    let tracker = PREFIXES.get_or_init(|| Mutex::new(Tracker::default()));
    let Ok(mut guard) = tracker.lock() else {
        return;
    };
    guard.pending_rebuilds.insert(session.to_string(), reason);
}

fn note_fingerprint(
    tracker: &mut Tracker,
    session: &str,
    fingerprint: CacheFingerprint,
) -> Option<(PrefixDiff, Option<ExpectedRebuildReason>)> {
    tracker.seq = tracker.seq.saturating_add(1);
    let seq = tracker.seq;
    let expected_rebuild = tracker.pending_rebuilds.remove(session);
    if !tracker.sessions.contains_key(session)
        && tracker.sessions.len() >= MAX_TRACKED_SESSIONS
        && let Some(oldest_key) = tracker
            .sessions
            .iter()
            .min_by_key(|(_, (last_seq, _))| *last_seq)
            .map(|(key, _)| key.clone())
    {
        tracker.sessions.remove(&oldest_key);
        tracker.pending_rebuilds.remove(&oldest_key);
        tracker.last_cache_read.remove(&oldest_key);
    }
    tracker
        .sessions
        .insert(session.to_string(), (seq, fingerprint.clone()))
        .map(|(_, prev)| (diff_fingerprints(&prev, &fingerprint), expected_rebuild))
        .filter(|(diff, _)| diff.any_changed())
}

/// 查询当前会话上一次观测到的缓存读取 token 数（供 Micro-Compact 诊断估算）。
pub(crate) fn last_cache_read_tokens(session: &str) -> Option<u64> {
    let tracker = PREFIXES.get_or_init(|| Mutex::new(Tracker::default()));
    let guard = tracker.lock().ok()?;
    guard.last_cache_read.get(session).copied()
}

/// 请求发送前的只读诊断：静态前缀或历史项变化时记录告警（日志不含提示正文），
/// 并返回供响应结束阶段结合真实 usage 归类的只读快照。
pub(crate) fn observe_request(
    log: &crate::chat::client::StreamLog,
    request: &ChatRequest,
) -> Option<RequestCacheContext> {
    if matches!(
        request.purpose,
        RequestPurpose::CompactSummary
            | RequestPurpose::Report
            | RequestPurpose::SubagentFinalSummary
    ) {
        return None;
    }
    let session = log.session_id.as_deref()?;
    let fingerprint = compute_fingerprint(request);
    let tracker = PREFIXES.get_or_init(|| Mutex::new(Tracker::default()));
    let Ok(mut guard) = tracker.lock() else {
        return None;
    };
    let had_prev_baseline = guard.sessions.contains_key(session);
    let tools_len = fingerprint.tools_len;
    let system_bytes = fingerprint.system_bytes;
    let diff_and_reason = note_fingerprint(&mut guard, session, fingerprint);
    if let Some((diff, expected_rebuild)) = &diff_and_reason {
        if diff.model_changed {
            tracing::info!(
                target: "lx::cache",
                session = %session,
                kind = log.kind,
                category = "new_baseline",
                tools = tools_len,
                system_bytes,
                "prompt cache baseline reset on model config change"
            );
        } else if let Some(reason) = expected_rebuild {
            tracing::info!(
                target: "lx::cache",
                session = %session,
                kind = log.kind,
                category = "expected_rebuild",
                reason = reason.as_str(),
                tools_changed = diff.tools_changed,
                head_changed = diff.head_changed,
                tail_changed = diff.tail_changed,
                diff_item_index = ?diff.diff_item_index,
                history_shortened = diff.history_shortened,
                tools = tools_len,
                system_bytes,
                "prompt cache expected rebuild"
            );
        } else {
            tracing::warn!(
                target: "lx::cache",
                session = %session,
                kind = log.kind,
                category = "prefix_change",
                tools_changed = diff.tools_changed,
                head_changed = diff.head_changed,
                tail_changed = diff.tail_changed,
                diff_item_index = ?diff.diff_item_index,
                history_shortened = diff.history_shortened,
                tools = tools_len,
                system_bytes,
                "prompt cache prefix changed"
            );
        }
    }
    let (diff, expected_rebuild) = match diff_and_reason {
        Some((diff, expected)) => (Some(diff), expected),
        None => (None, None),
    };
    Some(RequestCacheContext {
        session: session.to_string(),
        kind: log.kind,
        has_prev_baseline: had_prev_baseline,
        diff,
        expected_rebuild,
    })
}

/// 响应结束后结合真实 usage 与请求前指纹差异归类并记录结构化缓存观测指标。
pub(crate) fn observe_response_usage(
    ctx: Option<RequestCacheContext>,
    deltas: &[crate::chat::events::ChatDelta],
    step_cost_usd: Option<f64>,
) {
    let Some(ctx) = ctx else {
        return;
    };
    let usage = crate::chat::usage_recorder::extract_step_usage(deltas);
    let has_usage = usage.input.is_some()
        || usage.output.is_some()
        || usage.cache_read.is_some()
        || usage.cache_write.is_some();
    let cur_cache_read = usage.cache_read.and_then(|v| u64::try_from(v).ok());
    let fresh_input = usage.input.map(|i| {
        i.saturating_sub(usage.cache_read.unwrap_or(0))
            .saturating_sub(usage.cache_write.unwrap_or(0))
            .max(0)
    });

    let tracker = PREFIXES.get_or_init(|| Mutex::new(Tracker::default()));
    let Ok(mut guard) = tracker.lock() else {
        return;
    };
    let prev_cache_read = guard.last_cache_read.get(&ctx.session).copied();
    let category = classify_observation(
        ctx.has_prev_baseline,
        ctx.diff.as_ref(),
        ctx.expected_rebuild,
        prev_cache_read,
        cur_cache_read,
        has_usage,
    );
    if let Some(cur_r) = cur_cache_read {
        guard.last_cache_read.insert(ctx.session.clone(), cur_r);
    } else if matches!(category, CacheObservationCategory::NewBaseline) {
        guard.last_cache_read.remove(&ctx.session);
    }
    let delta_cache_read = match (prev_cache_read, cur_cache_read) {
        (Some(prev), Some(cur)) => Some(cur as i64 - prev as i64),
        _ => None,
    };
    if matches!(
        category,
        CacheObservationCategory::UnexplainedDrop | CacheObservationCategory::PrefixChange
    ) {
        tracing::warn!(
            target: "lx::cache",
            session = %ctx.session,
            kind = ctx.kind,
            category = category.as_str(),
            reason = ctx.expected_rebuild.map(ExpectedRebuildReason::as_str),
            prev_cache_read = ?prev_cache_read,
            cur_cache_read = ?cur_cache_read,
            delta_cache_read = ?delta_cache_read,
            fresh_input = ?fresh_input,
            step_cost_usd = ?step_cost_usd,
            "prompt cache response observation"
        );
    } else {
        tracing::debug!(
            target: "lx::cache",
            session = %ctx.session,
            kind = ctx.kind,
            category = category.as_str(),
            reason = ctx.expected_rebuild.map(ExpectedRebuildReason::as_str),
            prev_cache_read = ?prev_cache_read,
            cur_cache_read = ?cur_cache_read,
            delta_cache_read = ?delta_cache_read,
            fresh_input = ?fresh_input,
            step_cost_usd = ?step_cost_usd,
            "prompt cache response observation"
        );
    }
}

#[cfg(test)]
mod tests;
