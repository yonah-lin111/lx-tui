//! 消息步骤时间线：合并组扫描、组头/调用体块拆分与 thinking 命中登记。

use crate::app::state::AssistantStepView;

use super::super::cache::{
    BlockKey, GROUP_HEADER_SLOT_BASE, SUMMARY_GROUP_SLOT_BASE, tool_body_block_signature,
    tool_group_header_signature, tool_summary_header_signature,
};
use super::super::paint::{self, BlockPaint, BlockSource, GroupSlot};
use super::super::source::HistorySource;
use super::super::{CardCols, CardKind, folds_of, tool, tool_summary};
use super::{CardRegion, SnapBlock, legacy};

impl super::Builder<'_> {
    /// assistant/用户消息的步骤时间线（含折叠摘要组、同名合并组、工具卡片、内联 Hook 合并组、
    /// 内联锚定 `Context trimmed` 卡片与 thinking 头部）。
    pub(super) fn steps(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let mut has_previous = false;
        let full_order: Vec<usize> = message
            .display_step_indices()
            .into_iter()
            .filter(|&idx| {
                !matches!(
                    message.steps.get(idx),
                    Some(AssistantStepView::Hook { event, .. })
                        if !event.visible || message.is_attached_tool_hook(event)
                )
            })
            .collect();
        let inline_trims = source.compact.inline_trims_for_message(&message.id);
        if inline_trims.is_empty() {
            self.emit_order_segment(
                source,
                message_index,
                message,
                &full_order,
                0,
                message.steps.len(),
                &mut has_previous,
                blocks,
            );
            return;
        }

        // 只在按 position 排序的原始 `message.steps` 上二分，绝不对重排后的 `full_order` 二分。
        let raw = &message.steps;
        let mut lo = 0usize;
        for (cp_index, notice) in inline_trims {
            let Some(anchor) = notice.trim_anchor.as_ref() else {
                continue;
            };
            let cut = crate::app::state::LxCompact::resolved_trim_cut(raw, anchor);
            let hi = raw.partition_point(|step| step.position() < cut).max(lo);
            if lo < hi {
                let seg_order: Vec<usize> = full_order
                    .iter()
                    .copied()
                    .filter(|&idx| idx >= lo && idx < hi)
                    .collect();
                self.emit_order_segment(
                    source,
                    message_index,
                    message,
                    &seg_order,
                    lo,
                    hi,
                    &mut has_previous,
                    blocks,
                );
            }
            if has_previous {
                self.spacer();
            }
            has_previous = true;
            self.emit_compact_block(source, cp_index, blocks);
            lo = hi;
        }
        if lo < raw.len() {
            let seg_order: Vec<usize> = full_order
                .iter()
                .copied()
                .filter(|&idx| idx >= lo && idx < raw.len())
                .collect();
            self.emit_order_segment(
                source,
                message_index,
                message,
                &seg_order,
                lo,
                raw.len(),
                &mut has_previous,
                blocks,
            );
        }
    }

    /// 按指定原始步骤区间 `[range_lo, range_hi)` 发射一段显示步骤（摘要/同类组/Hook 组均不越界）。
    #[allow(clippy::too_many_arguments)]
    fn emit_order_segment(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        order: &[usize],
        range_lo: usize,
        range_hi: usize,
        has_previous: &mut bool,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let mut cursor = 0usize;
        while cursor < order.len() {
            let step_index = order[cursor];
            if let Some(group) = tool_summary::scan_group_in_range(
                source,
                message_index,
                message,
                step_index,
                range_lo,
                range_hi,
            ) {
                if *has_previous {
                    self.spacer();
                }
                *has_previous = true;
                let count = group.end - group.start;
                let header_start = self.rows;
                self.emit_summary_header(
                    source,
                    message_index,
                    message,
                    group.start,
                    group.anchor_step,
                    count,
                    &group.anchor_call_id,
                    group.expanded,
                    blocks,
                );
                if group.expanded {
                    let body_start = self.rows;
                    self.emit_step_range(
                        source,
                        message_index,
                        message,
                        group.start,
                        group.end,
                        false,
                        blocks,
                    );
                    let body_end = self.rows;
                    if body_end > body_start {
                        self.snapshot
                            .summary_expanded_ranges
                            .push(super::ExpandedSummaryRange {
                                message_index,
                                message_id: message.id.clone(),
                                first_step: group.start,
                                anchor_step: group.anchor_step,
                                count,
                                anchor_call_id: group.anchor_call_id.clone(),
                                header_start,
                                body_start,
                                body_end,
                            });
                    }
                }
                while cursor < order.len() && order[cursor] < group.end {
                    cursor += 1;
                }
                continue;
            }
            if matches!(
                message.steps.get(step_index),
                Some(AssistantStepView::Hook { .. })
            ) {
                let mut end = cursor + 1;
                while end < order.len()
                    && matches!(
                        message.steps.get(order[end]),
                        Some(AssistantStepView::Hook { .. })
                    )
                {
                    end += 1;
                }
                if end - cursor >= 2 {
                    self.emit_hook_group(
                        source,
                        message_index,
                        message,
                        &order[cursor..end],
                        has_previous,
                        blocks,
                    );
                    cursor = end;
                    continue;
                }
            }
            let mut k = cursor + 1;
            while k < order.len()
                && order[k] == step_index + (k - cursor)
                && !matches!(
                    message.steps.get(order[k]),
                    Some(AssistantStepView::Hook { .. })
                )
            {
                k += 1;
            }
            let range_end = (step_index + (k - cursor)).min(range_hi);
            let next_raw = self.emit_one_or_same_tool_group(
                source,
                message_index,
                message,
                step_index,
                range_end,
                has_previous,
                blocks,
            );
            cursor += next_raw.saturating_sub(step_index).max(1);
        }
    }

    /// 发射连续多条内联 Hook 组成的合并组块（`◆ Hooks · N calls`）。
    fn emit_hook_group(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        group_indices: &[usize],
        has_previous: &mut bool,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let group_events: Vec<&crate::app::state::HookEventView> = group_indices
            .iter()
            .filter_map(|&idx| message.steps.get(idx).and_then(AssistantStepView::hook))
            .filter(|event| event.visible)
            .collect();
        if group_events.is_empty() {
            return;
        }
        if *has_previous {
            self.spacer();
        }
        *has_previous = true;
        let first_step = group_indices[0];
        let block_start = self.rows;
        let empty_expanded = std::collections::BTreeSet::new();
        let expanded_ids = source
            .hooks
            .map_or(&empty_expanded, |hooks| &hooks.expanded);
        let key = BlockKey {
            message_index,
            step_index: first_step,
            width: self.width,
            sig: super::super::cache::hook_group_block_signature(&group_events, expanded_ids),
        };
        let card = super::super::hook_event::build_group(&group_events, self.width, expanded_ids);
        let extra_clicks = card.extra_click_spans().to_vec();
        let block = self.block(
            key,
            BlockSource::Step {
                message_index,
                step_index: first_step,
            },
            block_start,
            || BlockPaint::SystemEvent {
                card: std::sync::Arc::new(card),
            },
        );
        for (event_id, expanded, span) in extra_clicks {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::HookEvent { event_id, expanded },
                card_start: block_start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.rows = block_start.saturating_add(block.rows);
        blocks.push(block);
    }

    /// 发射折叠摘要组的组头块（1..=3 行，与绘制同源）。
    #[allow(clippy::too_many_arguments)]
    fn emit_summary_header(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        first_step: usize,
        anchor_step: usize,
        count: usize,
        anchor_call_id: &str,
        expanded: bool,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let header_start = self.rows;
        let row_cols = tool_summary::header_row_cols(
            source,
            message_index,
            first_step,
            count,
            expanded,
            self.width,
        );
        let header_rows = row_cols.len();
        let header_key = BlockKey {
            message_index,
            step_index: SUMMARY_GROUP_SLOT_BASE.saturating_sub(first_step),
            width: self.width,
            sig: tool_summary_header_signature(
                source,
                message_index,
                message,
                first_step,
                count,
                expanded,
            ),
        };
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
    }

    /// 发射指定区间 `[start..end)` 内的步骤（展开摘要组或顶层非摘要步骤共用）。
    #[allow(clippy::too_many_arguments)]
    fn emit_step_range(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        start: usize,
        end: usize,
        spacer_before_first: bool,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let mut has_previous = spacer_before_first;
        let mut step_index = start;
        let range_end = end.min(message.steps.len());
        while step_index < range_end {
            if matches!(
                message.steps.get(step_index),
                Some(AssistantStepView::Hook { event, .. })
                    if !event.visible || message.is_attached_tool_hook(event)
            ) {
                step_index += 1;
                continue;
            }
            if matches!(
                message.steps.get(step_index),
                Some(AssistantStepView::Hook { event, .. })
                    if event.visible && !message.is_attached_tool_hook(event)
            ) {
                let mut hook_indices = vec![step_index];
                let mut probe = step_index + 1;
                while probe < range_end {
                    match message.steps.get(probe) {
                        Some(AssistantStepView::Hook { event, .. })
                            if !event.visible || message.is_attached_tool_hook(event) =>
                        {
                            probe += 1;
                        }
                        Some(AssistantStepView::Hook { .. }) => {
                            hook_indices.push(probe);
                            probe += 1;
                        }
                        _ => break,
                    }
                }
                if hook_indices.len() >= 2 {
                    self.emit_hook_group(
                        source,
                        message_index,
                        message,
                        &hook_indices,
                        &mut has_previous,
                        blocks,
                    );
                    step_index = probe;
                    continue;
                }
            }
            step_index = self.emit_one_or_same_tool_group(
                source,
                message_index,
                message,
                step_index,
                range_end,
                &mut has_previous,
                blocks,
            );
        }
    }

    /// 从 `step_index` 起发射一组连续同名工具或单个步骤，返回下一个未处理的步骤下标。
    #[allow(clippy::too_many_arguments)]
    fn emit_one_or_same_tool_group(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        step_index: usize,
        range_end: usize,
        has_previous: &mut bool,
        blocks: &mut Vec<SnapBlock>,
    ) -> usize {
        let Some(step) = message.steps.get(step_index) else {
            return step_index.saturating_add(1);
        };
        // 连续同名工具：组头一行 + 每个调用一个仅树体的块（挂有可见 Hook 的工具保持独立标题以承接徽标）。
        if let AssistantStepView::Tool { call, .. } = step
            && tool::is_groupable(call)
            && !message.has_visible_tool_hooks(&call.call_id)
        {
            let (end, mode) = tool_group_range(message, step_index, range_end);
            if end.saturating_sub(step_index) >= 2 {
                if *has_previous {
                    self.spacer();
                }
                *has_previous = true;
                let first_step = step_index;
                let count = end - first_step;
                let header_start = self.rows;
                let header_key = BlockKey {
                    message_index,
                    step_index: GROUP_HEADER_SLOT_BASE.saturating_sub(first_step),
                    width: self.width,
                    sig: tool_group_header_signature(source, message, first_step, count),
                };
                let header = self.block(
                    header_key,
                    BlockSource::ToolGroupHeader {
                        message_index,
                        first_step,
                        count,
                        snapshot: mode == tool::GroupMode::Snapshot,
                    },
                    header_start,
                    || BlockPaint::Legacy {
                        rows: 1,
                        spans: Vec::new(),
                    },
                );
                self.rows += header.rows;
                blocks.push(header);

                let display: Vec<usize> = match mode {
                    tool::GroupMode::List => (first_step..end).collect(),
                    tool::GroupMode::Snapshot => {
                        vec![latest_snapshot_step(message, first_step, end)]
                    }
                };
                let display_count = display.len();
                for (group_index, call_index) in display.into_iter().enumerate() {
                    let AssistantStepView::Tool { call, .. } = &message.steps[call_index] else {
                        continue;
                    };
                    let folds = folds_of(source, &message.id, call);
                    let group = GroupSlot {
                        index: group_index,
                        count: display_count,
                    };
                    let key = BlockKey {
                        message_index,
                        step_index: call_index,
                        width: self.width,
                        sig: tool_body_block_signature(
                            source,
                            message,
                            message_index,
                            call_index,
                            &message.steps[call_index],
                            group,
                        ),
                    };
                    let block_start = self.rows;
                    let width = self.width;
                    let block = self.block(
                        key,
                        BlockSource::ToolBody {
                            message_index,
                            step_index: call_index,
                            group,
                        },
                        block_start,
                        || {
                            let rows = tool::body_rows(call, width, folds, group);
                            // 分隔行是排版留白：点击面只覆盖实际树体行，绝不误减无分隔行的单行条目。
                            let click_rows = tool::body_tree_rows(call, width, folds);
                            let total_rows = click_rows.saturating_add(1);
                            let regions = tool::body_card_regions(
                                call,
                                width,
                                folds,
                                total_rows,
                                group.is_last(),
                            );
                            legacy(rows, regions, folds)
                        },
                    );
                    for (offset, agent_id) in tool::body_agent_links(call, self.width) {
                        self.snapshot.cards.push(CardRegion {
                            kind: CardKind::AgentLink { agent_id },
                            card_start: block_start.saturating_add(offset.saturating_sub(1)),
                            card_rows: 1,
                            card_cols: CardCols::Full,
                            clickable: true,
                        });
                    }
                    for (offset, agent_id) in
                        tool::external_agent_links_with_group(call, self.width, true)
                    {
                        self.snapshot.cards.push(CardRegion {
                            kind: CardKind::ExternalAgentLink { agent_id },
                            card_start: block_start.saturating_add(offset.saturating_sub(1)),
                            card_rows: 1,
                            card_cols: CardCols::Full,
                            clickable: true,
                        });
                    }
                    self.tool_cards(
                        message,
                        call,
                        block.paint.card_spans(),
                        block.rows,
                        block_start,
                    );
                    self.rows += block.rows;
                    blocks.push(block);
                }
                return end;
            }
        }

        // 先取块（命中二级缓存时不再重排正文），行数**只**从 paint 取。
        let mut block = self.build_step(source, message_index, step_index, message, step);
        if block.rows == 0 {
            return step_index + 1; // 空正文块不占行，也不引入块间空行。
        }
        if *has_previous {
            self.spacer();
        }
        *has_previous = true;
        block.start = self.rows;
        let block_start = self.rows;
        if let AssistantStepView::Tool { call, .. } = step {
            if let BlockPaint::SystemEvent { card } = block.paint.as_ref() {
                if let Some(span) = card.click_span() {
                    let expanded = source.chat.detail_is_expanded(&message.id, &call.call_id);
                    self.snapshot.cards.push(CardRegion {
                        kind: CardKind::Tool {
                            message_id: message.id.clone(),
                            call_id: call.call_id.clone(),
                            section: crate::app::state::CardSection::Body,
                            expanded,
                        },
                        card_start: block_start.saturating_add(span.offset),
                        card_rows: span.rows,
                        card_cols: CardCols::Text(span.cols),
                        clickable: true,
                    });
                }
            } else {
                // 链接行必须**先于**整卡折叠面登记：命中取第一条重叠区域，整卡面
                // 覆盖链接行会把打开 Agents 的点击永久吞掉。
                for (offset, agent_id) in tool::agent_links(call, self.width) {
                    self.snapshot.cards.push(CardRegion {
                        kind: CardKind::AgentLink { agent_id },
                        card_start: block_start.saturating_add(offset),
                        card_rows: 1,
                        card_cols: CardCols::Full,
                        clickable: true,
                    });
                }
                for (offset, agent_id) in
                    tool::external_agent_links_with_group(call, self.width, false)
                {
                    self.snapshot.cards.push(CardRegion {
                        kind: CardKind::ExternalAgentLink { agent_id },
                        card_start: block_start.saturating_add(offset),
                        card_rows: 1,
                        card_cols: CardCols::Full,
                        clickable: true,
                    });
                }
                self.tool_cards(
                    message,
                    call,
                    block.paint.card_spans(),
                    block.rows,
                    block_start,
                );
            }
        }
        if let AssistantStepView::Part { part, .. } = step
            && part.kind == crate::chat::events::PartKind::Reasoning
        {
            let expanded = source.chat.reasoning_expanded(message_index, step_index);
            let streaming = source.chat.reasoning_streaming(message_index, step_index);
            self.snapshot
                .thinking
                .push((message_index, step_index, (block_start, 1)));
            let mut cols = Vec::with_capacity(block.rows);
            cols.push(paint::thinking_header_cols(part, streaming, self.width));
            if let BlockPaint::Thinking { prefix, tail, .. } = block.paint.as_ref() {
                cols.extend(paint::thinking_body_cols(prefix, tail, self.width));
            }
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::Thinking {
                    message_index,
                    step_index,
                    expanded,
                },
                card_start: block_start,
                card_rows: block.rows,
                card_cols: CardCols::Text(cols),
                clickable: true,
            });
        }
        if let AssistantStepView::Hook { event, .. } = step
            && let BlockPaint::SystemEvent { card } = block.paint.as_ref()
            && let Some(span) = card.click_span()
        {
            let expanded = source
                .hooks
                .is_some_and(|hooks| hooks.expanded.contains(&event.id));
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::HookEvent {
                    event_id: event.id.clone(),
                    expanded,
                },
                card_start: block_start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        if let AssistantStepView::ContextInjection { id, .. } = step
            && let BlockPaint::SystemEvent { card } = block.paint.as_ref()
            && let Some(span) = card.click_span()
        {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::ContextInjection {
                    message_id: id.clone(),
                },
                card_start: block_start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.rows = block_start.saturating_add(block.rows);
        blocks.push(block);
        step_index + 1
    }
}

/// 从 `first` 开始在 `[first..range_end)` 内扫描连续同名工具；返回组尾（不含）与合并形态。
fn tool_group_range(
    message: &crate::app::state::ChatMessageView,
    first: usize,
    range_end: usize,
) -> (usize, tool::GroupMode) {
    let limit = range_end.min(message.steps.len());
    let Some(AssistantStepView::Tool { call, .. }) = message.steps.get(first) else {
        return (first.saturating_add(1).min(limit), tool::GroupMode::List);
    };
    if !tool::is_groupable(call) || message.has_visible_tool_hooks(&call.call_id) {
        return (first.saturating_add(1).min(limit), tool::GroupMode::List);
    }
    let key = tool::group_key(call);
    let mode = tool::group_mode(call);
    let mut end = first.saturating_add(1);
    while end < limit {
        let Some(AssistantStepView::Tool { call, .. }) = message.steps.get(end) else {
            break;
        };
        if message.has_visible_tool_hooks(&call.call_id)
            || tool::group_key(call) != key
            || tool::group_mode(call) != mode
        {
            break;
        }
        end += 1;
    }
    (end, mode)
}

/// 快照合并组（`update_todo` / `list_agents`）优先选取最后一个已具备有效快照详情的步骤；
/// 若组尾调用尚在流式/待执行且无详情，则保持展示前一次已生效快照。
fn latest_snapshot_step(
    message: &crate::app::state::ChatMessageView,
    first: usize,
    end: usize,
) -> usize {
    for index in (first..end).rev() {
        let Some(AssistantStepView::Tool { call, .. }) = message.steps.get(index) else {
            continue;
        };
        let has_snapshot = match call.detail.as_deref() {
            Some(crate::app::state::ToolDetailView::Plan(_)) => true,
            Some(crate::app::state::ToolDetailView::Subagent(view)) => {
                call.status == crate::app::state::ToolStatus::Completed || !view.agents.is_empty()
            }
            _ => false,
        };
        if has_snapshot {
            return index;
        }
    }
    end.saturating_sub(1)
}
