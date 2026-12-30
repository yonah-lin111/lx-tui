//! 上下文压缩的纯状态：检查点展示视图、展开状态与执行中标记。
//!
//! 只保存 UI 需要的只读数据与一次执行的幂等键；所有 IO（摘要请求、DB 事务、重载）
//! 都经 `Effect` 交给事件层。`ui/` 只读本状态，渲染不修改它（design §6.1）。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::app::state::lx::chat::ChatMessageView;
use crate::db::chat::{ChatMessage, CompactCheckpoint, TrimAnchor};

/// 压缩/清理卡片类型：决定标题、折叠样式（多行预览 vs Style A 单行折叠）与 `/rewind` 资格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CompactNoticeKind {
    /// 手动 `/compact` 正式检查点（保留原有标题 + 元信息 + 2 行预览）。
    #[default]
    Manual,
    /// `/report` 面板总结（保留原有样式）。
    Report,
    /// 正式自动压缩（`CompletedPrefix`，Style A 默认 1 行 `◆ Auto-compacted · seq X–Y · HH:MM`）。
    AutoCompletedPrefix,
    /// 轮内自动压缩兜底 / 子代理自动压缩（Style A 默认 1 行 `◆ In-turn compacted · this turn · HH:MM`）。
    AutoInTurn,
    /// Micro-Compact 轻量工具输出清理（Style A 默认 1 行 `◆ Context trimmed · N tools · ~Xk tok · HH:MM`）。
    ContextTrimmed,
}

/// 一条 compact 检查点的展示视图（独立时间线条目，不进入模型上下文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactNoticeView {
    /// 检查点 ID（展开状态与撤销都以它定位）。
    pub id: String,
    /// 时间线序号（与消息、撤销提示共用）。
    pub sequence: i64,
    /// 实际摘要模型显示名。
    pub model_label: String,
    /// 创建时刻（UTC 毫秒）；渲染层按它格式化为 `HH:MM`。
    pub created_at_ms: i64,
    /// 覆盖范围（原始消息 sequence 闭区间）。
    pub start_sequence: i64,
    pub end_sequence: i64,
    /// 摘要正文或工具清理清单（展开后显示）。
    pub summary: String,
    /// 是否仍生效；撤销会物理删除记录，不再保留已撤销条目。
    pub active: bool,
    /// 是否由自动压缩 / 轻量清理产生（自动条目不可作为 `/rewind` 目标）。
    pub auto: bool,
    /// 是否为面板 `/report` 总结（不参与上下文装配，只作为可撤销时间线条目）。
    pub report: bool,
    /// 卡片样式类型：手动 `/compact` 与 `/report` 走预览卡，其余自动压缩/清理走 Style A 单行折叠卡。
    pub kind: CompactNoticeKind,
    /// Style A 单行折叠标题附加元信息（如 `14 tools · ~155k tok`）；`None` 时按 `kind` 自动推导。
    pub header_meta: Option<String>,
    /// 展开态 `├─` 元信息覆写行（如 `deepseek-v4.1-flash · in-turn only · ~810k / 1M tok`）；`None` 时按 `kind` 推导。
    pub detail_meta: Option<String>,
    /// `Context trimmed` 在助手消息步骤间的定位锚点；非 trim 或旧库记录为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_anchor: Option<TrimAnchor>,
}

impl CompactNoticeView {
    /// 从持久化记录构造。
    pub fn from_record(record: &CompactCheckpoint) -> Self {
        let is_auto = record.is_auto();
        let is_report = record.kind.is_report();
        let kind = if is_report {
            CompactNoticeKind::Report
        } else if is_auto && (record.start_sequence > 0 || record.end_sequence > 0) {
            CompactNoticeKind::AutoCompletedPrefix
        } else if is_auto {
            CompactNoticeKind::AutoInTurn
        } else {
            CompactNoticeKind::Manual
        };
        Self {
            id: record.id.clone(),
            sequence: record.sequence,
            model_label: record.model_label.clone(),
            created_at_ms: record.created_at_ms,
            start_sequence: record.start_sequence,
            end_sequence: record.end_sequence,
            summary: record.summary_text.clone(),
            active: record.is_active(),
            auto: is_auto,
            report: is_report,
            kind,
            header_meta: None,
            detail_meta: None,
            trim_anchor: None,
        }
    }

    /// 子 agent 运行时自动压缩的检查点视图。
    pub fn from_auto(
        id: String,
        sequence: i64,
        model_label: String,
        summary: String,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            sequence,
            model_label,
            created_at_ms,
            start_sequence: 0,
            end_sequence: 0,
            summary,
            active: true,
            auto: true,
            report: false,
            kind: CompactNoticeKind::AutoInTurn,
            header_meta: None,
            detail_meta: None,
            trim_anchor: None,
        }
    }

    /// 主会话单轮内自动压缩兜底（`InTurn`）的展示卡片：不参与跨轮上下文边界与 `/rewind`。
    pub fn from_in_turn(
        id: String,
        sequence: i64,
        model_label: String,
        summary: String,
        estimated_tokens: u64,
        context_limit: u64,
        created_at_ms: i64,
    ) -> Self {
        let mut meta_parts: Vec<String> = Vec::new();
        let model = model_label.trim();
        if !model.is_empty() {
            meta_parts.push(model.to_string());
        }
        meta_parts.push("in-turn only".to_string());
        if estimated_tokens > 0 && context_limit > 0 {
            meta_parts.push(format!(
                "~{} / {} tok",
                format_compact_tokens(estimated_tokens),
                format_compact_tokens(context_limit)
            ));
        }
        Self {
            id,
            sequence,
            model_label,
            created_at_ms,
            start_sequence: 0,
            end_sequence: 0,
            summary,
            active: false,
            auto: true,
            report: false,
            kind: CompactNoticeKind::AutoInTurn,
            header_meta: None,
            detail_meta: Some(meta_parts.join(" · ")),
            trim_anchor: None,
        }
    }

    /// Micro-Compact 轻量工具输出清理卡片：无 LLM 摘要正文，展开显示回收统计与被清理的工具清单。
    pub fn from_context_trimmed(
        cleared_at_ms: i64,
        sequence: i64,
        tool_count: usize,
        saved_tokens: u64,
        reason: Option<&str>,
        tool_lines: Vec<String>,
    ) -> Self {
        Self::build_context_trimmed(
            format!("trim-{cleared_at_ms}"),
            cleared_at_ms,
            sequence,
            tool_count,
            saved_tokens,
            reason,
            tool_lines,
            None,
        )
    }

    /// 带步骤间隙锚点的 `Context trimmed` 卡片（`id` 使用权威 `anchor.batch_id`）。
    pub fn from_context_trimmed_anchored(
        anchor: TrimAnchor,
        cleared_at_ms: i64,
        sequence: i64,
        tool_count: usize,
        saved_tokens: u64,
        reason: Option<&str>,
        tool_lines: Vec<String>,
    ) -> Self {
        let id = anchor.batch_id.clone();
        Self::build_context_trimmed(
            id,
            cleared_at_ms,
            sequence,
            tool_count,
            saved_tokens,
            reason,
            tool_lines,
            Some(anchor),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_context_trimmed(
        id: String,
        cleared_at_ms: i64,
        sequence: i64,
        tool_count: usize,
        saved_tokens: u64,
        reason: Option<&str>,
        tool_lines: Vec<String>,
        trim_anchor: Option<TrimAnchor>,
    ) -> Self {
        let tool_word = if tool_count == 1 { "tool" } else { "tools" };
        let output_word = if tool_count == 1 {
            "tool output"
        } else {
            "tool outputs"
        };
        let header_meta = if saved_tokens > 0 {
            format!(
                "{tool_count} {tool_word} · ~{} tok",
                format_compact_tokens(saved_tokens)
            )
        } else {
            format!("{tool_count} {tool_word}")
        };
        let mut detail_parts = Vec::new();
        if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
            detail_parts.push(format!("reason: {}", reason.trim()));
        }
        detail_parts.push(format!("{tool_count} {output_word} cleared"));
        if saved_tokens > 0 {
            detail_parts.push(format!(
                "~{} tok saved",
                format_compact_tokens(saved_tokens)
            ));
        }
        Self {
            id,
            sequence,
            model_label: String::new(),
            created_at_ms: cleared_at_ms,
            start_sequence: 0,
            end_sequence: 0,
            summary: tool_lines.join("\n"),
            active: false,
            auto: true,
            report: false,
            kind: CompactNoticeKind::ContextTrimmed,
            header_meta: Some(header_meta),
            detail_meta: Some(detail_parts.join(" · ")),
            trim_anchor,
        }
    }

    /// 覆盖范围文案（`sequence 0–7`）；两端相同只显示一个数字。
    pub fn range_label(&self) -> String {
        if self.start_sequence == self.end_sequence {
            format!("sequence {}", self.start_sequence)
        } else {
            format!("sequence {}–{}", self.start_sequence, self.end_sequence)
        }
    }

    /// 紧凑范围文案（`seq 0–7`）；供 Style A 单行标题使用。
    pub fn short_range_label(&self) -> String {
        if self.start_sequence == self.end_sequence {
            format!("seq {}", self.start_sequence)
        } else {
            format!("seq {}–{}", self.start_sequence, self.end_sequence)
        }
    }

    /// 是否由视图/运行态派生而非持久化检查点表（用于 `set_checkpoints` 刷新时保留）。
    pub fn is_derived_or_ephemeral(&self) -> bool {
        matches!(self.kind, CompactNoticeKind::ContextTrimmed)
            || (matches!(self.kind, CompactNoticeKind::AutoInTurn) && !self.active)
    }
}

/// 格式化紧凑 token 数量（如 `155295` -> `"155k"`，`999500..=1000000` -> `"1M"`，`850` -> `"850"`）。
pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 999_500 {
        let rounded_tenths = tokens.saturating_add(50_000) / 100_000;
        if rounded_tenths.is_multiple_of(10) {
            format!("{}M", rounded_tenths / 10)
        } else {
            format!("{}.{}M", rounded_tenths / 10, rounded_tenths % 10)
        }
    } else if tokens >= 1_000 {
        format!("{}k", (tokens + 500) / 1_000)
    } else {
        tokens.to_string()
    }
}

/// 从已持久化的消息工具调用（`context_cleared_at_ms` / `context_trim_anchor`）推导 `Context trimmed` 卡片。
///
/// - 带 `context_trim_anchor` 的新行按 `anchor.batch_id` 分组，在本会话按 `anchor.assistant_id` 解析消息；
///   若锚消息已被 `/rewind` 删除，不改挂到幸存的旧工具上。
/// - `context_trim_anchor` 为 `None` 的旧行保持按 `cleared_at_ms` 合批与原时间规则推导。
pub fn derive_context_trimmed_views(messages: &[ChatMessage]) -> Vec<CompactNoticeView> {
    let mut legacy_batches: BTreeMap<i64, Vec<(i64, &crate::db::chat::ToolCallRecord)>> =
        BTreeMap::new();
    let mut anchored_batches: BTreeMap<
        String,
        (TrimAnchor, i64, Vec<&crate::db::chat::ToolCallRecord>, bool),
    > = BTreeMap::new();
    for msg in messages {
        for tool in &msg.tools {
            let Some(ts) = tool.context_cleared_at_ms else {
                continue;
            };
            if let Some(anchor) = &tool.context_trim_anchor {
                anchored_batches
                    .entry(anchor.batch_id.clone())
                    .and_modify(|(first_anchor, batch_ts, items, consistent)| {
                        if first_anchor != anchor {
                            *consistent = false;
                        }
                        *batch_ts = (*batch_ts).min(ts);
                        items.push(tool);
                    })
                    .or_insert_with(|| (anchor.clone(), ts, vec![tool], true));
            } else {
                legacy_batches
                    .entry(ts)
                    .or_default()
                    .push((msg.sequence, tool));
            }
        }
    }

    let mut out = Vec::with_capacity(anchored_batches.len() + legacy_batches.len());
    for (_, (anchor, cleared_at_ms, items, consistent)) in anchored_batches {
        if !consistent {
            continue;
        }
        // 锚消息已被 /rewind 删除时不改挂给旧工具或末条消息。
        let Some(target_msg) = messages
            .iter()
            .find(|m| m.external_id == anchor.assistant_id)
        else {
            continue;
        };
        let mut total_saved_tokens = 0u64;
        let mut tool_lines = Vec::with_capacity(items.len());
        for tool in &items {
            let saved_tok = estimate_tool_saved_tokens(
                tool.model_output.as_deref(),
                tool.result_json.as_deref(),
            );
            total_saved_tokens = total_saved_tokens.saturating_add(saved_tok);
            tool_lines.push(format_trimmed_tool_line(
                &tool.name,
                &tool.arguments_json,
                saved_tok,
            ));
        }
        out.push(CompactNoticeView::from_context_trimmed_anchored(
            anchor,
            cleared_at_ms,
            target_msg.sequence,
            items.len(),
            total_saved_tokens,
            None,
            tool_lines,
        ));
    }

    for (cleared_at_ms, items) in legacy_batches {
        let mut total_saved_tokens = 0u64;
        let mut tool_lines = Vec::with_capacity(items.len());
        let mut fallback_seq = 0i64;
        for (msg_seq, tool) in &items {
            fallback_seq = fallback_seq.max(*msg_seq);
            let saved_tok = estimate_tool_saved_tokens(
                tool.model_output.as_deref(),
                tool.result_json.as_deref(),
            );
            total_saved_tokens = total_saved_tokens.saturating_add(saved_tok);
            tool_lines.push(format_trimmed_tool_line(
                &tool.name,
                &tool.arguments_json,
                saved_tok,
            ));
        }
        // 时间线位置：落在清理发生时刻之前（含）的最后一条消息之后，还原真实清理时机。
        let sequence = messages
            .iter()
            .rev()
            .find(|m| m.created_at_ms <= cleared_at_ms)
            .map_or(fallback_seq, |m| m.sequence)
            .max(fallback_seq);
        out.push(CompactNoticeView::from_context_trimmed(
            cleared_at_ms,
            sequence,
            items.len(),
            total_saved_tokens,
            None,
            tool_lines,
        ));
    }
    sort_compact_notices(&mut out);
    out
}

/// 从内存消息视图按本次实际新标记的 `call_ids` 与权威锚点构造单张 `Context trimmed` 卡片。
pub fn build_anchored_context_trimmed_view(
    messages: &[ChatMessageView],
    call_ids: &[String],
    cleared_at_ms: i64,
    sequence: i64,
    anchor: TrimAnchor,
) -> Option<CompactNoticeView> {
    if call_ids.is_empty() {
        return None;
    }
    let (tool_count, total_saved_tokens, tool_lines, _) =
        summarize_live_trimmed_tools(messages, call_ids);
    Some(CompactNoticeView::from_context_trimmed_anchored(
        anchor,
        cleared_at_ms,
        sequence,
        tool_count,
        total_saved_tokens,
        None,
        tool_lines,
    ))
}

/// 从内存消息视图按本次清理的 `call_ids` 直接构造单张 `Context trimmed` 卡片（旧无锚点路径/子代理用）。
pub fn build_live_context_trimmed_view(
    messages: &[ChatMessageView],
    call_ids: &[String],
    cleared_at_ms: i64,
) -> Option<CompactNoticeView> {
    if call_ids.is_empty() {
        return None;
    }
    let (tool_count, total_saved_tokens, tool_lines, fallback_seq) =
        summarize_live_trimmed_tools(messages, call_ids);
    let sequence = messages
        .last()
        .map_or(fallback_seq, |m| m.sequence)
        .max(fallback_seq);
    Some(CompactNoticeView::from_context_trimmed(
        cleared_at_ms,
        sequence,
        tool_count,
        total_saved_tokens,
        None,
        tool_lines,
    ))
}

fn estimate_tool_saved_tokens(model_output: Option<&str>, result_json: Option<&str>) -> u64 {
    let raw_bytes = model_output
        .filter(|text| !text.is_empty())
        .or(result_json.filter(|text| !text.is_empty()))
        .map_or(0, str::len);
    u64::try_from(raw_bytes.div_ceil(4)).unwrap_or(u64::MAX)
}

fn summarize_live_trimmed_tools(
    messages: &[ChatMessageView],
    call_ids: &[String],
) -> (usize, u64, Vec<String>, i64) {
    let id_set: HashSet<&str> = call_ids.iter().map(String::as_str).collect();
    let mut total_saved_tokens = 0u64;
    let mut tool_lines = Vec::with_capacity(call_ids.len());
    let mut fallback_seq = 0i64;
    for msg in messages {
        for tool in msg.tools() {
            if !id_set.contains(tool.call_id.as_str()) {
                continue;
            }
            fallback_seq = fallback_seq.max(msg.sequence);
            let saved_tok = estimate_tool_saved_tokens(
                tool.model_output.as_deref(),
                tool.result_json.as_deref(),
            );
            total_saved_tokens = total_saved_tokens.saturating_add(saved_tok);
            tool_lines.push(format_trimmed_tool_line(
                &tool.name,
                &tool.arguments_json,
                saved_tok,
            ));
        }
    }
    let tool_count = if tool_lines.is_empty() {
        call_ids.len()
    } else {
        tool_lines.len()
    };
    (tool_count, total_saved_tokens, tool_lines, fallback_seq)
}

pub(crate) fn sort_compact_notices(checkpoints: &mut [CompactNoticeView]) {
    checkpoints.sort_by(|a, b| {
        a.sequence
            .cmp(&b.sequence)
            .then_with(|| {
                let ka = a
                    .trim_anchor
                    .as_ref()
                    .map(|x| (x.before_position, x.ordinal));
                let kb = b
                    .trim_anchor
                    .as_ref()
                    .map(|x| (x.before_position, x.ordinal));
                ka.cmp(&kb)
            })
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn format_trimmed_tool_line(name: &str, arguments_json: &str, saved_tok: u64) -> String {
    let target = extract_tool_target_label(arguments_json);
    match (target, saved_tok > 0) {
        (Some(label), true) => {
            format!("{name} {label} (-{} tok)", format_compact_tokens(saved_tok))
        }
        (Some(label), false) => format!("{name} {label}"),
        (None, true) => format!("{name} (-{} tok)", format_compact_tokens(saved_tok)),
        (None, false) => name.to_string(),
    }
}

/// 从工具调用参数 JSON 中提取简短目标标识（路径 / 命令 / 搜索词），供清理清单展示。
fn extract_tool_target_label(arguments_json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    let obj = val.as_object()?;
    for key in [
        "path",
        "file_path",
        "pattern",
        "query",
        "command",
        "cmd",
        "url",
    ] {
        if let Some(raw) = obj.get(key).and_then(|v| v.as_str()) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let single_line = trimmed.lines().next().unwrap_or(trimmed).trim();
                let clipped: String = single_line.chars().take(64).collect();
                return Some(if single_line.chars().count() > 64 {
                    format!("{clipped}…")
                } else {
                    clipped
                });
            }
        }
    }
    None
}

/// 当前会话各类型上下文压缩/清理的累计次数（不含 `/report` 面板总结）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactionCounts {
    /// Micro-Compact 轻量工具输出清理（`ContextTrimmed`）。
    pub trimmed: usize,
    /// 正式自动压缩（`AutoCompletedPrefix`）。
    pub auto: usize,
    /// 轮内自动压缩兜底（`AutoInTurn`，未持久化）。
    pub in_turn: usize,
    /// 手动 `/compact`（`Manual`）。
    pub manual: usize,
}

impl CompactionCounts {
    /// 各类压缩总次数。
    pub fn total(self) -> usize {
        self.trimmed
            .saturating_add(self.auto)
            .saturating_add(self.in_turn)
            .saturating_add(self.manual)
    }
}

/// 每个窗格的 compact 状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxCompact {
    /// 检查点列表（按 sequence 升序；撤销会删除记录，不再保留已撤销条目）。
    pub checkpoints: Vec<CompactNoticeView>,
    /// 已展开的检查点 ID（默认折叠：只有用户显式展开才进这个集合）。
    pub expanded: Vec<String>,
    /// 正在执行的压缩（幂等键）：Some 时拒绝新的 `/compact`。
    pub running: Option<String>,
    /// 压缩开始时刻（UTC 毫秒；`running` 为 Some 时有效）。
    ///
    /// 摘要请求要跑几秒到几十秒，输入框上方那一行必须给出「正在压缩」的可见反馈：
    /// 开始时刻随 `running` 一起写入，结束后一起清除。
    pub started_at_ms: Option<i64>,
    /// 本次压缩已耗时（毫秒），由事件循环每帧刷新（渲染层不取时钟）；空闲为 None。
    pub elapsed_ms: Option<i64>,
    /// 当前执行的是 `/report` 总结（`running` 共用同一幂等键与计时）。
    pub running_report: bool,
}

impl LxCompact {
    /// 是否有条目（历史区据此决定是否画“已压缩”条目）。
    pub fn is_empty(&self) -> bool {
        self.checkpoints.is_empty()
    }

    /// 统计当前会话各类型上下文压缩/清理次数（排除不参与上下文装配的 `/report`）。
    pub fn compaction_counts(&self) -> CompactionCounts {
        let mut counts = CompactionCounts::default();
        for item in &self.checkpoints {
            match item.kind {
                CompactNoticeKind::ContextTrimmed => counts.trimmed += 1,
                CompactNoticeKind::AutoCompletedPrefix => counts.auto += 1,
                CompactNoticeKind::AutoInTurn => counts.in_turn += 1,
                CompactNoticeKind::Manual => counts.manual += 1,
                CompactNoticeKind::Report => {}
            }
        }
        counts
    }

    /// 是否正在压缩。
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// 可作为 `/rewind` 目标的检查点：必须是**最新** active，且不能是自动压缩。
    ///
    /// 更早的手动检查点即使存在也不能恢复：撤销只删一条检查点，晚于它的
    /// active 检查点仍会接管上下文，恢复不会生效。
    pub fn rewindable(&self) -> Option<&CompactNoticeView> {
        let latest = self.checkpoints.iter().rev().find(|item| item.active)?;
        (!latest.auto).then_some(latest)
    }

    /// 开始一次压缩：记下幂等键与开始时刻（耗时由 tick 刷新，这里先清空）。
    ///
    /// 已有压缩在跑时拒绝覆盖（`running` 是唯一幂等键，覆盖会让旧回执永远
    /// 对不上并留下一个假的 `compacting` 状态）。
    pub fn start(&mut self, operation_id: String, started_at_ms: i64) -> bool {
        if self.running.is_some() {
            return false;
        }
        self.running = Some(operation_id);
        self.started_at_ms = Some(started_at_ms);
        self.elapsed_ms = None;
        self.running_report = false;
        true
    }

    /// 开始一次 `/report` 总结；执行态与 compact 共用。
    pub fn start_report(&mut self, operation_id: String, started_at_ms: i64) -> bool {
        if !self.start(operation_id, started_at_ms) {
            return false;
        }
        self.running_report = true;
        true
    }

    /// 结束一次压缩（成功/空增量/失败共用）：执行态与计时一起清除。
    pub fn finish(&mut self) {
        self.running = None;
        self.started_at_ms = None;
        self.elapsed_ms = None;
        self.running_report = false;
    }

    /// 该检查点是否展开（默认折叠）。
    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded.iter().any(|item| item == id)
    }

    /// 切换展开状态，返回新状态。
    pub fn toggle(&mut self, id: &str) -> bool {
        if let Some(position) = self.expanded.iter().position(|item| item == id) {
            self.expanded.remove(position);
            false
        } else {
            self.expanded.push(id.to_string());
            true
        }
    }

    /// 替换检查点列表（会话重载/压缩成功后回填）；保留仍存在的展开状态。
    pub fn replace(&mut self, mut checkpoints: Vec<CompactNoticeView>) {
        sort_compact_notices(&mut checkpoints);
        let ids: Vec<&str> = checkpoints.iter().map(|item| item.id.as_str()).collect();
        self.expanded.retain(|id| ids.contains(&id.as_str()));
        self.checkpoints = checkpoints;
    }

    /// 按 id 幂等写入或更新单条检查点/清理卡片，并保持确定性升序。
    pub fn upsert_in_order(&mut self, view: CompactNoticeView) {
        if let Some(existing) = self.checkpoints.iter_mut().find(|c| c.id == view.id) {
            *existing = view;
        } else {
            self.checkpoints.push(view);
        }
        sort_compact_notices(&mut self.checkpoints);
    }

    /// 返回该助手消息片段下一批次清理的权威递增序号（`max(ordinal) + 1`，首批为 0）。
    pub fn next_trim_ordinal(&self, assistant_id: &str) -> u64 {
        self.checkpoints
            .iter()
            .filter_map(|c| c.trim_anchor.as_ref())
            .filter(|a| a.assistant_id == assistant_id)
            .map(|a| a.ordinal)
            .max()
            .map_or(0, |max_ord| max_ord.saturating_add(1))
    }

    /// 返回锚定在指定助手消息内的全部 `Context trimmed` 卡片（含在 `checkpoints` 中的原始下标），
    /// 按 `(before_position, ordinal, batch_id)` 升序排列。
    pub fn inline_trims_for_message(&self, assistant_id: &str) -> Vec<(usize, &CompactNoticeView)> {
        let mut items: Vec<(usize, &CompactNoticeView)> = self
            .checkpoints
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                matches!(c.kind, CompactNoticeKind::ContextTrimmed)
                    && c.trim_anchor
                        .as_ref()
                        .is_some_and(|a| a.assistant_id == assistant_id)
            })
            .collect();
        items.sort_by(|(_, a), (_, b)| {
            let aa = a.trim_anchor.as_ref();
            let bb = b.trim_anchor.as_ref();
            let ka = aa.map(|x| (x.before_position, x.ordinal, x.batch_id.as_str()));
            let kb = bb.map(|x| (x.before_position, x.ordinal, x.batch_id.as_str()));
            ka.cmp(&kb)
        });
        items
    }

    /// 返回指定助手消息中最新一次锚定清理的 `before_position`（用于流增量防跨界合并）。
    pub fn latest_trim_boundary(&self, assistant_id: &str) -> Option<i64> {
        self.checkpoints
            .iter()
            .filter(|c| matches!(c.kind, CompactNoticeKind::ContextTrimmed))
            .filter_map(|c| c.trim_anchor.as_ref())
            .filter(|a| a.assistant_id == assistant_id)
            .map(|a| a.before_position)
            .max()
    }

    /// 按原始步骤解析单条锚定清理卡片的切分位置 `cut`（`< cut` 在左，`>= cut` 在右）。
    ///
    /// 若锚点记录了紧邻左侧的父工具 `left_call_id` 且该工具在 `raw` 中已就位，
    /// 优先以该工具当前已确认位置 `+ 1` 为界，避免 `push_tool_at`/`sync_tool_position`
    /// 顺延后卡片漂移；否则退回保存的 `before_position`。
    pub fn resolved_trim_cut(
        raw: &[crate::app::state::AssistantStepView],
        anchor: &TrimAnchor,
    ) -> i64 {
        if let Some(left_id) = anchor.left_call_id.as_deref()
            && let Some(pos) = raw.iter().find_map(|step| match step {
                crate::app::state::AssistantStepView::Tool { position, call }
                    if call.call_id == left_id =>
                {
                    Some(*position)
                }
                _ => None,
            })
        {
            return pos.saturating_add(1);
        }
        anchor.before_position
    }

    /// 计算原始 `message.steps` 上包含 `step_index` 的清理分段 `[lo, hi)`（半开区间）。
    ///
    /// 无锚定清理时返回 `(0, message.steps.len())`；有锚定清理时只在按 `position`
    /// 排序的原始 `message.steps` 上二分，与快照分段使用完全相同的边界规则。
    pub fn trim_segment_bounds(
        &self,
        message: &ChatMessageView,
        step_index: usize,
    ) -> (usize, usize) {
        let raw = &message.steps;
        let trims = self.inline_trims_for_message(&message.id);
        if trims.is_empty() {
            return (0, raw.len());
        }
        let mut lo = 0usize;
        for (_, notice) in trims {
            let Some(anchor) = notice.trim_anchor.as_ref() else {
                continue;
            };
            let cut = Self::resolved_trim_cut(raw, anchor);
            let hi = raw.partition_point(|step| step.position() < cut).max(lo);
            if step_index < hi {
                return (lo, hi);
            }
            lo = hi;
        }
        (lo, raw.len())
    }

    /// 会话解绑/切换：清空全部状态。
    pub fn reset(&mut self) {
        self.checkpoints.clear();
        self.expanded.clear();
        self.finish();
    }

    /// 最新仍生效的上下文压缩检查点（报告条目不参与上下文装配）。
    pub fn active(&self) -> Option<&CompactNoticeView> {
        self.checkpoints
            .iter()
            .rev()
            .find(|item| item.active && !item.report)
    }

    /// 生效压缩边界覆盖的最后一条原始消息 sequence（无生效检查点时为 None）。
    ///
    /// 计算上下文占用时只考虑该边界之后的消息：摘要已取代边界内的原始轮次。
    pub fn active_upto_sequence(&self) -> Option<i64> {
        self.active().map(|checkpoint| checkpoint.end_sequence)
    }

    /// 回执读库失败时的本地兜底：移除目标检查点。
    ///
    /// 撤销事务已经提交，上下文指针与时间线条目必须立刻回退；下一次会话重载会以 DB 为准补齐。
    pub fn mark_reverted(&mut self, checkpoint_id: &str) {
        self.checkpoints.retain(|item| item.id != checkpoint_id);
        self.expanded.retain(|id| id != checkpoint_id);
    }
}

#[cfg(test)]
mod tests;
