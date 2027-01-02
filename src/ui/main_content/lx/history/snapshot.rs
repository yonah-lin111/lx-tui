//! 历史几何快照：只依赖「内容宽度 + 列表状态」，产出内容行空间
//! （0 = 最早，不含屏幕坐标与滚动）的行区间与每块绘制数据。
//!
//! `layout` 把内容行映射成屏幕矩形；`render` 用 `entries` 跳过视口外的条目、
//! 用 `blocks` 复用每块已排好的行；命中入口用 `cards` 换算内容行。三处读同一份快照。
//!
//! 行数与绘制数据**同源**：每个 `SnapBlock` 的 `rows` 就是 `paint.rows()`。
//!
//! 快照**不含**高度/`y`/滚动偏移：这些随视口每帧变化，进了键就会每帧重建。

use std::sync::Arc;

use crate::app::state::{AssistantStepView, UserShellView};
use crate::ui::markdown_render;

use super::cache::{
    BlockKey, PaneCache, SHELL_SLOT_BLOCK, compact_block_signature, part_block_signature,
    report_block_signature, rewind_block_signature, shell_block_signature,
};
use super::paint::{BlockPaint, BlockSource, CardSpan, CardSpanKind, UserRefLine};
use super::source::HistorySource;
use super::text_cols;
use super::timeline::{TimelineEntry, timeline};
use super::{
    CardCols, CardKind, Folds, MessageRows, compact, folds_of, report_block, rewind, shell_folds,
    tool, tool_rows, user_shell,
};
mod steps;
mod switches;
mod tail;

/// 时间线条目类别（与 [`TimelineEntry`] 一一对应，但可跨帧独立持有）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapEntryKind {
    Message(usize),
    Notices {
        last: usize,
        count: usize,
    },
    Compact(usize),
    RunningCompact,
    ModelSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    PermissionSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    CwdSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    HookGroup {
        first: usize,
        last: usize,
    },
    LiveHooks,
    /// 重要状态提示词注入（Preview / Subagent / External）独立时间线条目。
    ContextInjection(usize),
    StandaloneContextInjection(usize),
}

/// 快照里的一个块：起止行 + 绘制数据。
#[derive(Clone)]
pub(crate) struct SnapBlock {
    /// 块首行的绝对内容行号。
    pub(crate) start: usize,
    /// 块占用的行数（= `paint.rows()`）。
    pub(crate) rows: usize,
    /// 绘制数据（二级缓存命中/构建的结果）。
    pub(crate) paint: Arc<BlockPaint>,
    /// 缓存键（绘制时刷新 LRU）。
    pub(crate) key: BlockKey,
    /// 块在 `Lx` 里的定位。
    pub(crate) source: BlockSource,
}

impl std::fmt::Debug for SnapBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapBlock")
            .field("start", &self.start)
            .field("rows", &self.rows)
            .field("source", &self.source)
            .finish()
    }
}

impl PartialEq for SnapBlock {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.rows == other.rows && self.source == other.source
    }
}

impl Eq for SnapBlock {}

/// 一条时间线条目的内容行区间（`end` 不含）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapEntry {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: SnapEntryKind,
    /// 条目稳定 ID（与构建时的数据源对齐）；锚点捕获不能用新数据源按旧下标取 ID。
    pub(crate) id: Option<String>,
    /// 条目内的块（顺序即绘制顺序）。
    pub(crate) blocks: Vec<SnapBlock>,
}

/// 一个可折叠块的内容行区间（点击面）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardRegion {
    pub(crate) kind: CardKind,
    pub(crate) card_start: usize,
    pub(crate) card_rows: usize,
    pub(crate) card_cols: CardCols,
    pub(crate) clickable: bool,
}

/// 一段已展开的工具折叠摘要组（大折叠）在快照中的完整行范围与渲染元数据。
///
/// 按 `body_start` 严格递增且互不重叠，供两处 O(log N) 查询共用：
/// 1. `render::tint_expanded_summary_rows` 对 `[body_start, body_end)` 铺 `Indexed 235` 底色；
/// 2. `history::view_source_inner` 判定顶行 `scroll` 是否落入展开体内部以派生置顶大折叠头。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpandedSummaryRange {
    /// 所属消息在 `messages` 中的索引。
    pub(crate) message_index: usize,
    /// 所属消息稳定 ID（用于构造 `CardTarget::ToolSummary`）。
    pub(crate) message_id: String,
    /// 组内首个步骤下标（`message.steps[first_step..first_step + count]`）。
    pub(crate) first_step: usize,
    /// 组内首个可折叠工具下标（稳定锚点身份）。
    pub(crate) anchor_step: usize,
    /// 组内步骤数。
    pub(crate) count: usize,
    /// 组稳定锚点键（非空 `call_id` 或 `pos:<position>`）。
    pub(crate) anchor_call_id: String,
    /// 流内 `« ...` 摘要头在快照中的起始行（用于收起时精准锚定视口）。
    pub(crate) header_start: usize,
    /// 展开内容体起始行（紧接摘要头之后）。
    pub(crate) body_start: usize,
    /// 展开内容体结束行（不含）。
    pub(crate) body_end: usize,
}

/// 历史快照中单个带边框代码块的行区间与元信息（供顶部吸附栏与点击跳转/复制使用）。
///
/// 按 `top_border_row` 单调递增且互不重叠：
/// - `top_border_row`：顶边框 `┌─┐` 所在行，点击吸附栏非按钮区域时跳回此处；
/// - `[body_start, block_end)`：触发顶部吸附的行区间（`body_start` 为分割线下一行，
///   `block_end` 为底边框 `└─┘` 所在行），确保原头部滚出视口后才显示吸附栏且绝不同屏重复。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodeBlockRange {
    pub(crate) message_index: usize,
    pub(crate) message_id: String,
    pub(crate) step_index: usize,
    pub(crate) block_index: usize,
    pub(crate) lang: String,
    pub(crate) top_border_row: usize,
    pub(crate) body_start: usize,
    pub(crate) block_end: usize,
}

/// 历史几何快照（内容行空间）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HistorySnapshot {
    /// 每条时间线条目的起止行。
    pub(crate) entries: Vec<SnapEntry>,
    /// 每条消息的行区间（置顶行归属判定用；下标即消息下标）。
    ///
    /// 用 `Arc` 是为了让每帧多次 `history_view` 共享同一份行区间，避免每次
    /// 克隆整表（1400 条消息时每帧 2~3 次分配）。
    pub(crate) messages: Arc<Vec<MessageRows>>,
    /// （消息索引, 步骤下标, (起始行, 行数)）：thinking 头部。
    pub(crate) thinking: Vec<(usize, usize, (usize, usize))>,
    /// 可折叠块的内容行区间。
    pub(crate) cards: Vec<CardRegion>,
    /// 展开态工具折叠摘要组的完整行区间与渲染元数据（按 `body_start` 严格递增且互不重叠）。
    pub(crate) summary_expanded_ranges: Vec<ExpandedSummaryRange>,
    /// 助手正文代码块的行区间与元信息（按 `body_start` 严格递增且互不重叠）。
    pub(crate) code_block_ranges: Vec<CodeBlockRange>,
    /// 内容总行数（滚动上限用）。
    pub(crate) total_rows: usize,
}

/// 构建快照。`width` 是历史内容列宽（已扣除滚动条预留列）。
pub(crate) fn build(
    width: u16,
    source: HistorySource<'_>,
    cache: &mut PaneCache,
) -> HistorySnapshot {
    if width == 0 {
        return HistorySnapshot::default();
    }
    let timeline = timeline(source);
    let mut builder = Builder {
        cache,
        width,
        snapshot: HistorySnapshot {
            // 消息索引必须与 `source.messages` 对齐（sticky/居中/命中都按原下标）；
            // 旧 wait 残留被 timeline 跳过，这里先补零行占位。
            messages: Arc::new(vec![
                MessageRows {
                    start: 0,
                    end: 0,
                    is_user: false,
                };
                source.messages.len()
            ]),
            ..HistorySnapshot::default()
        },
        rows: 0,
    };
    let mut entry_has_previous = false;
    let mut announced_events = std::collections::HashSet::new();
    for entry in &timeline {
        if entry_has_previous {
            builder.rows += 1;
        }
        entry_has_previous = true;
        match entry {
            TimelineEntry::Notices { last, count } => builder.notices(source, *last, *count),
            TimelineEntry::Compact(index) => builder.compact(source, *index),
            TimelineEntry::RunningCompact => builder.running_compact(source),
            TimelineEntry::ModelSwitch { first, last, count } => {
                builder.model_switch(source, *first, *last, *count)
            }
            TimelineEntry::PermissionSwitch { first, last, count } => {
                builder.permission_switch(source, *first, *last, *count)
            }
            TimelineEntry::CwdSwitch { first, last, count } => {
                builder.cwd_switch(source, *first, *last, *count)
            }
            TimelineEntry::HookGroup { first, last } => builder.hook_group(source, *first, *last),
            TimelineEntry::LiveHooks => builder.live_hooks(source),
            TimelineEntry::ContextInjection(message_index) => {
                builder.context_injection_entry(source, *message_index, &mut announced_events)
            }
            TimelineEntry::StandaloneContextInjection(index) => {
                builder.standalone_context_injection_entry(source, *index, &mut announced_events)
            }
            TimelineEntry::Message(message_index) => {
                builder.message(source, *message_index);
                if let Some(msg) = source.messages.get(*message_index) {
                    for step in &msg.steps {
                        if let AssistantStepView::ContextInjection { content, .. } = step {
                            super::context_injection::record_announced_event_keys(
                                content,
                                &mut announced_events,
                            );
                        }
                    }
                }
            }
        }
    }
    // 末尾留一行呼吸位（滚动到底部时不贴死）；归最后一条**实际渲染**的消息。
    if !timeline.is_empty() {
        builder.rows += 1;
        if let Some(TimelineEntry::Message(index)) = timeline.last()
            && let Some(last) = Arc::make_mut(&mut builder.snapshot.messages).get_mut(*index)
        {
            last.end = builder.rows;
        }
    }
    // 时间线跳过的旧 wait 残留行仍是 `(0,0)` 占位；规范化为前一条消息的 end，
    // 保证 `messages.start` 单调，置顶行的二分不会把占位当成「最后一条起始行 <= scroll」。
    let messages = Arc::make_mut(&mut builder.snapshot.messages);
    let mut last_end = 0;
    for rows in messages {
        if rows.start == 0 && rows.end == 0 {
            rows.start = last_end;
            rows.end = last_end;
        } else {
            last_end = rows.end;
        }
    }
    builder.snapshot.code_block_ranges =
        collect_code_block_ranges(&builder.snapshot.entries, source.messages);
    builder.snapshot.total_rows = builder.rows;
    builder.snapshot
}

/// 扫描助手正文（`PartKind::Text`）中的 `BlockPaint::Markdown` 块，收集带正文行的代码块区间供顶部吸附使用。
///
/// 显式校验源步骤必须为 `AssistantStepView::Part { part }` 且 `part.kind == PartKind::Text`，
/// 确保思考块、工具卡片、汇报块等非正文区域绝不会触发代码块吸顶。
fn collect_code_block_ranges(
    entries: &[SnapEntry],
    messages: &[crate::app::state::ChatMessageView],
) -> Vec<CodeBlockRange> {
    let mut ranges = Vec::new();
    for entry in entries {
        let Some(message_id) = entry.id.as_deref() else {
            continue;
        };
        for block in &entry.blocks {
            let BlockSource::Step {
                message_index,
                step_index,
            } = block.source
            else {
                continue;
            };
            let is_text_step = messages
                .get(message_index)
                .filter(|msg| msg.id == message_id && msg.role == "assistant")
                .and_then(|msg| msg.steps.get(step_index))
                .is_some_and(|step| {
                    matches!(
                        step,
                        AssistantStepView::Part { part, .. }
                            if part.kind == crate::chat::events::PartKind::Text
                    )
                });
            if !is_text_step {
                continue;
            }
            let BlockPaint::Markdown { prefix, tail, .. } = block.paint.as_ref() else {
                continue;
            };
            let mut pending_top: Option<usize> = None;
            let mut pending_header: Option<(usize, String, usize)> = None;
            let mut pending_body_start: Option<usize> = None;
            for (offset, line) in prefix.iter().chain(tail.iter()).enumerate() {
                let global_row = block.start + offset;
                match &line.code {
                    Some(markdown_render::CodeLineKind::TopBorder) => {
                        pending_top = Some(global_row);
                        pending_header = None;
                        pending_body_start = None;
                    }
                    Some(markdown_render::CodeLineKind::Header {
                        block_index, lang, ..
                    }) => {
                        pending_header = Some((*block_index, lang.clone(), global_row));
                        pending_body_start = Some(global_row + 1);
                    }
                    Some(markdown_render::CodeLineKind::Divider) => {
                        if pending_header.is_some() {
                            pending_body_start = Some(global_row + 1);
                        }
                    }
                    Some(markdown_render::CodeLineKind::BottomBorder) => {
                        if let (Some((block_index, lang, header_row)), Some(body_start)) =
                            (pending_header.take(), pending_body_start.take())
                            && body_start < global_row
                        {
                            ranges.push(CodeBlockRange {
                                message_index,
                                message_id: message_id.to_string(),
                                step_index,
                                block_index,
                                lang,
                                top_border_row: pending_top.unwrap_or(header_row),
                                body_start,
                                block_end: global_row,
                            });
                        }
                        pending_top = None;
                    }
                    Some(markdown_render::CodeLineKind::Body { .. }) | None => {}
                }
            }
        }
    }
    ranges
}

/// 工具卡片的绘制数据：行数与点击面几何**在同一次构建里**算好，随块键缓存。
fn legacy(
    rows: usize,
    regions: impl IntoIterator<Item = tool::CardRegion>,
    folds: Folds,
) -> BlockPaint {
    BlockPaint::Legacy {
        rows,
        spans: regions
            .into_iter()
            .map(|region| CardSpan {
                call: 0,
                kind: match region.more_expected_shown {
                    Some(expected_shown) => CardSpanKind::ToolMore {
                        section: region.section,
                        expected_shown,
                    },
                    None => CardSpanKind::Tool(region.section),
                },
                expanded: folds.of(region.section),
                offset: region.card.offset,
                rows: region.card.rows,
                cols: region.cols,
                clickable: region.clickable,
            })
            .collect(),
    }
}

/// 快照构建中的可变累加器。
struct Builder<'a> {
    cache: &'a mut PaneCache,
    width: u16,
    snapshot: HistorySnapshot,
    rows: usize,
}

impl Builder<'_> {
    /// 块间空行：**一律留**（正文/思考/单个工具卡/合并组/通知之间）。
    ///
    /// 合并组内部由 `steps()` 直接串联组头与调用体，不调用本函数；组与前后块
    /// 仍由这里累加一行。空行只在这里累加（AGENTS：绘制路径不得另算）。
    fn spacer(&mut self) {
        self.rows += 1;
    }

    /// 按块键取/建绘制数据，并把行数作为唯一行数来源写进块。
    fn block(
        &mut self,
        key: BlockKey,
        source: BlockSource,
        start: usize,
        build: impl FnOnce() -> BlockPaint,
    ) -> SnapBlock {
        let paint = self.cache.block(key, || Arc::new(build()));
        let rows = paint.rows();
        SnapBlock {
            start,
            rows,
            paint,
            key,
            source,
        }
    }

    /// 撤销提示条目（连续提示合并为一条）。
    fn notices(&mut self, source: HistorySource<'_>, last: usize, count: usize) {
        let start = self.rows;
        let key = BlockKey {
            message_index: last,
            step_index: super::cache::REWIND_SLOT_BLOCK,
            width: self.width,
            sig: rewind_block_signature(&source.notices[last], count),
        };
        let card = rewind::build(&source.notices[last], count, self.width);
        let block = self.block(key, BlockSource::Rewind { last, count }, start, || {
            BlockPaint::SystemEvent {
                card: Arc::new(card),
            }
        });
        self.rows += block.rows;
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::Notices { last, count },
            id: source.notices.get(last).map(|notice| notice.id.clone()),
            blocks: vec![block],
        });
    }

    /// 产出单条 compact/trim 卡片块并登记点击面（复用于独立条目与消息内联步骤间隙，不另推 `SnapEntry`）。
    pub(super) fn emit_compact_block(
        &mut self,
        source: HistorySource<'_>,
        index: usize,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let start = self.rows;
        let notice = &source.checkpoints[index];
        let expanded = source.compact.is_expanded(&notice.id);
        let key = BlockKey {
            message_index: index,
            step_index: super::cache::COMPACT_SLOT_BLOCK,
            width: self.width,
            sig: compact_block_signature(notice, expanded),
        };
        let card = compact::build(notice, 1, self.width, expanded);
        let click = card.click_span();
        let block = self.block(key, BlockSource::Compact { index, expanded }, start, || {
            BlockPaint::SystemEvent {
                card: Arc::new(card),
            }
        });
        self.rows += block.rows;
        // 点击面只覆盖可折叠正文（标题与元信息不响应）；正文未超预算时不登记。
        if let Some(span) = click {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::Compact {
                    checkpoint_id: notice.id.clone(),
                    expanded,
                },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        blocks.push(block);
    }

    /// compact 检查点条目。
    fn compact(&mut self, source: HistorySource<'_>, index: usize) {
        let start = self.rows;
        let mut blocks = Vec::with_capacity(1);
        self.emit_compact_block(source, index, &mut blocks);
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::Compact(index),
            id: source.checkpoints.get(index).map(|item| item.id.clone()),
            blocks,
        });
    }

    /// 正在压缩中的 loading 条目。
    fn running_compact(&mut self, source: HistorySource<'_>) {
        let start = self.rows;
        let key = BlockKey {
            message_index: super::cache::RUNNING_COMPACT_SLOT_MESSAGE,
            step_index: super::cache::RUNNING_COMPACT_SLOT_BLOCK,
            width: self.width,
            sig: super::cache::running_compact_block_signature(source.compact),
        };
        let rows = compact::running_rows(source.compact, self.width);
        let block = self.block(key, BlockSource::RunningCompact, start, || {
            BlockPaint::Legacy {
                rows,
                spans: Vec::new(),
            }
        });
        self.rows += block.rows;
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::RunningCompact,
            id: None,
            blocks: vec![block],
        });
    }

    /// 一条消息（含本地命令卡片分支）。
    fn message(&mut self, source: HistorySource<'_>, message_index: usize) {
        let message = &source.messages[message_index];
        let start = self.rows;
        let mut blocks = Vec::new();
        if !message.reports.is_empty() {
            // 汇报行：不画用户气泡，逐条画汇报块（块间空行只在这里累加）。
            self.reports(source, message_index, message, &mut blocks);
            self.usage_card_tail(source, message_index, message, &mut blocks);
        } else if let Some(shell) = &message.shell {
            self.shell(source, message_index, message, shell, start, &mut blocks);
            self.usage_card_tail(source, message_index, message, &mut blocks);
        } else if message.is_build_approved() {
            // Plan 批准切 Build 实施轮：同一条消息，上方独立用户正文块（真实附言或英文默认短句），
            // 空一行，下方独立可折叠 `◆ Build approved` 系统卡片（design §6.1–6.5）。
            self.build_approved_handoff(source, message_index, message, &mut blocks);
            self.usage_card_tail(source, message_index, message, &mut blocks);
        } else if message.is_async_answer() {
            // 异步提问答案回注：画 `◆ Async answer` 系统事件卡，不画普通用户气泡。
            self.async_answer(source, message_index, message, &mut blocks);
            self.usage_card_tail(source, message_index, message, &mut blocks);
        } else {
            self.steps(source, message_index, message, &mut blocks);
            self.tail(source, message_index, message, &mut blocks);
        }
        // 汇报行与 `◆ Async answer` 不是用户气泡；Build 批准交接轮包含上方用户正文块，允许作为置顶锚点。
        let is_user = message.role == "user"
            && message.shell.is_none()
            && message.reports.is_empty()
            && !message.is_async_answer();
        Arc::make_mut(&mut self.snapshot.messages)[message_index] = MessageRows {
            start,
            end: self.rows,
            is_user,
        };
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::Message(message_index),
            id: source
                .messages
                .get(message_index)
                .map(|message| message.id.clone()),
            blocks,
        });
    }

    /// 重要状态提示词注入（Preview / Subagent / External）独立时间线条目（与 `/compact` 同级）。
    fn context_injection_entry(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        announced: &mut std::collections::HashSet<String>,
    ) {
        let Some(message) = source.messages.get(message_index) else {
            return;
        };
        let Some(raw) = message.turn_context.as_deref() else {
            return;
        };
        let sections =
            super::context_injection::collect_unannounced_sections_from_text(raw, announced);
        if sections.is_empty() {
            return;
        }
        super::context_injection::record_announced_event_keys(raw, announced);
        let expanded = source
            .chat
            .detail_is_expanded(&message.id, "context_injection");
        let start = self.rows;
        let width = self.width;
        let key = BlockKey {
            message_index,
            step_index: super::cache::CONTEXT_INJECTION_SLOT_BLOCK,
            width,
            sig: super::context_injection::block_signature(&sections, expanded),
        };
        let block = self.block(
            key,
            BlockSource::ContextInjection { message_index },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(super::context_injection::build(&sections, width, expanded)),
            },
        );
        self.rows += block.rows;
        self.push_context_injection_cards(&block.paint, start, &sections, &message.id);
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::ContextInjection(message_index),
            id: Some(message.id.clone()),
            blocks: vec![block],
        });
    }

    /// 空闲/轮末独立持久化上下文注入条目（与 `/compact` 同级，按 `sequence` 落位）。
    fn standalone_context_injection_entry(
        &mut self,
        source: HistorySource<'_>,
        index: usize,
        announced: &mut std::collections::HashSet<String>,
    ) {
        let Some(item) = source.standalone_context_injections.get(index) else {
            return;
        };
        let sections = super::context_injection::collect_unannounced_sections_from_text(
            &item.content,
            announced,
        );
        if sections.is_empty() {
            return;
        }
        super::context_injection::record_announced_event_keys(&item.content, announced);
        let expanded = source
            .chat
            .detail_is_expanded(&item.id, "context_injection");
        let start = self.rows;
        let width = self.width;
        let key = BlockKey {
            message_index: index,
            step_index: super::cache::STANDALONE_CONTEXT_INJECTION_SLOT_BLOCK,
            width,
            sig: super::context_injection::block_signature(&sections, expanded),
        };
        let block = self.block(
            key,
            BlockSource::StandaloneContextInjection { index },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(super::context_injection::build(&sections, width, expanded)),
            },
        );
        self.rows += block.rows;
        self.push_context_injection_cards(&block.paint, start, &sections, &item.id);
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::StandaloneContextInjection(index),
            id: Some(item.id.clone()),
            blocks: vec![block],
        });
    }

    fn push_context_injection_cards(
        &mut self,
        paint: &BlockPaint,
        start: usize,
        sections: &[super::context_injection::InjectedSection],
        message_id: &str,
    ) {
        let BlockPaint::SystemEvent { card } = paint else {
            return;
        };
        let review_links = super::context_injection::review_agent_links(sections);
        if !review_links.is_empty() {
            for (idx, agent_id) in review_links.into_iter().enumerate() {
                if let Some(span) = card.node_click_span(idx) {
                    self.snapshot.cards.push(CardRegion {
                        kind: CardKind::AgentLink { agent_id },
                        card_start: start.saturating_add(span.offset),
                        card_rows: span.rows,
                        card_cols: CardCols::Text(span.cols),
                        clickable: true,
                    });
                }
            }
        } else if let Some(span) = card.click_span() {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::ContextInjection {
                    message_id: message_id.to_string(),
                },
                card_start: start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
    }

    /// 汇报块：一条消息可有多份，逐条一个块。
    fn reports(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let width = self.width;
        for (index, report) in message.reports.iter().enumerate() {
            if index > 0 {
                self.spacer();
            }
            let slot = format!("report:{}", report.agent_id);
            let expanded = source.chat.detail_is_expanded(&message.id, &slot);
            let more_steps = source.chat.report_expand_steps(&message.id, &slot);
            let metrics = report_block::measure(report, width, expanded, more_steps);
            let rows = metrics.rows;
            let key = BlockKey {
                message_index,
                step_index: super::cache::REPORT_SLOT_BLOCK.saturating_sub(index),
                width,
                sig: report_block_signature(report, expanded, more_steps),
            };
            let start = self.rows;
            let block = self.block(
                key,
                BlockSource::Report {
                    message_index,
                    index,
                },
                start,
                || BlockPaint::Legacy {
                    rows,
                    spans: Vec::new(),
                },
            );
            let block_rows = block.rows;
            let mut report_cols = metrics.cols;
            // 提示行单独登记在整块之前：命中查找取第一条，先命中「再展开一批」。
            if let Some(offset) = metrics.hint_row {
                self.snapshot.cards.push(CardRegion {
                    kind: CardKind::Report {
                        message_id: message.id.clone(),
                        agent_id: report.agent_id.clone(),
                        expanded,
                        more: true,
                    },
                    card_start: start.saturating_add(offset),
                    card_rows: 1,
                    card_cols: CardCols::Text(vec![report_cols.get(offset).copied().flatten()]),
                    clickable: true,
                });
            }
            if metrics.has_more {
                self.snapshot.cards.push(CardRegion {
                    kind: CardKind::Report {
                        message_id: message.id.clone(),
                        agent_id: report.agent_id.clone(),
                        expanded,
                        more: false,
                    },
                    card_start: start,
                    card_rows: block_rows,
                    card_cols: CardCols::Text(std::mem::take(&mut report_cols)),
                    clickable: true,
                });
            }
            blocks.push(block);
            self.rows += block_rows;
        }
    }

    /// Build 批准交接单消息双块快照：上方用户正文块（借用首个真实文本 `BlockSource::Step`），
    /// 累加一次空行，下方 `◆ Build approved` 系统卡片（`BUILD_APPROVED_SLOT_BLOCK`）。
    fn build_approved_handoff(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let start = self.rows;
        if let Some(display) = message.build_approved_display()
            && let Some((step_index, step)) = message.steps.iter().enumerate().find(|(_, step)| {
                matches!(
                    step,
                    AssistantStepView::Part { part, .. }
                        if part.kind == crate::chat::events::PartKind::Text
                )
            })
        {
            let width = self.width;
            let user_expanded = source.chat.user_message_expanded(&message.id);
            let display_text = display
                .display_note_or_default(
                    crate::ui::text::work_mode::LX_BUILD_DEFAULT_IMPLEMENT_NOTE,
                )
                .trim_matches(['\r', '\n'])
                .trim_end()
                .to_string();
            let key = BlockKey {
                message_index,
                step_index,
                width,
                sig: part_block_signature(source, message, message_index, step_index, step),
            };
            let block_source = BlockSource::Step {
                message_index,
                step_index,
            };
            let user_start = self.rows;
            let user_block = self.block(key, block_source, user_start, || {
                build_user_text_paint(&display_text, message, source, width, user_expanded)
            });
            self.register_user_text_cards(
                message,
                user_start,
                user_expanded,
                user_block.paint.as_ref(),
            );
            self.rows += user_block.rows;
            blocks.push(user_block);
        }
        if self.rows > start {
            self.spacer();
        }
        self.build_approved(source, message_index, message, blocks);
    }

    /// Plan 批准切 Build 的系统注入卡片（`◆ Build approved`）。
    fn build_approved(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let expanded = source
            .chat
            .detail_is_expanded(&message.id, "build_approved");
        let created_at_ms = source.chat.message_time(&message.id);
        let start = self.rows;
        let width = self.width;
        let key = BlockKey {
            message_index,
            step_index: super::cache::BUILD_APPROVED_SLOT_BLOCK,
            width,
            sig: super::build_approved::block_signature(message, created_at_ms, expanded),
        };
        let block = self.block(
            key,
            BlockSource::BuildApproved { message_index },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(super::build_approved::build(
                    message,
                    created_at_ms,
                    width,
                    expanded,
                )),
            },
        );
        self.rows += block.rows;
        if let BlockPaint::SystemEvent { card } = &*block.paint
            && let Some(span) = card.click_span()
        {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::BuildApproved {
                    message_id: message.id.clone(),
                },
                card_start: start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        blocks.push(block);
    }

    /// 异步提问答案回注的系统事件卡片（`◆ Async answer`）。
    fn async_answer(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let created_at_ms = source.chat.message_time(&message.id);
        let start = self.rows;
        let width = self.width;
        let key = BlockKey {
            message_index,
            step_index: super::cache::ASYNC_ANSWER_SLOT_BLOCK,
            width,
            sig: super::async_answer::block_signature(message, created_at_ms),
        };
        let block = self.block(
            key,
            BlockSource::AsyncAnswer { message_index },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(super::async_answer::build(message, created_at_ms, width)),
            },
        );
        self.rows += block.rows;
        blocks.push(block);
    }

    /// 本地命令卡片（独立条目，不进入步骤时间线）。
    fn shell(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        shell: &UserShellView,
        entry_start: usize,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let folds = shell_folds(source, &message.id);
        let key = BlockKey {
            message_index,
            step_index: SHELL_SLOT_BLOCK,
            width: self.width,
            sig: shell_block_signature(source, message, shell),
        };
        let start = self.rows;
        let width = self.width;
        let rows = user_shell::rows(
            shell,
            width,
            source.chat.loading_frame,
            source.animating || shell.is_running(),
            folds,
        );
        let block = self.block(key, BlockSource::Shell { message_index }, start, || {
            BlockPaint::Legacy {
                rows,
                spans: user_shell::regions(shell, width, folds)
                    .into_iter()
                    .map(|region| CardSpan {
                        call: 0,
                        kind: CardSpanKind::Tool(region.section),
                        expanded: folds.of(region.section),
                        offset: region.offset,
                        rows: region.rows,
                        cols: region.cols,
                        clickable: region.clickable,
                    })
                    .collect(),
            }
        });
        self.rows += block.rows;
        for span in block.paint.card_spans() {
            let CardSpanKind::Tool(section) = span.kind else {
                continue;
            };
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::Shell {
                    message_id: message.id.clone(),
                    section,
                    expanded: span.expanded,
                },
                card_start: entry_start + span.offset,
                card_rows: span.rows,
                card_cols: span.cols.clone(),
                clickable: span.clickable,
            });
        }
        blocks.push(block);
    }

    /// 单个步骤块：用户正文 / markdown 正文 / thinking / 单个工具。
    ///
    /// `start` 先给 0；调用方决定空行后再回填真实行号。
    fn build_step(
        &mut self,
        history: HistorySource<'_>,
        message_index: usize,
        step_index: usize,
        message: &crate::app::state::ChatMessageView,
        step: &AssistantStepView,
    ) -> SnapBlock {
        let key = BlockKey {
            message_index,
            step_index,
            width: self.width,
            sig: part_block_signature(history, message, message_index, step_index, step),
        };
        let block_source = BlockSource::Step {
            message_index,
            step_index,
        };
        let width = self.width;
        let is_user = message.role == "user";
        let content_width = width.saturating_sub(super::STEP_GUTTER);
        let user_expanded = history.chat.user_message_expanded(&message.id);
        let start = self.rows;
        let snap_block = match step {
            // 助手正文走增量 Markdown：稳定前缀跨帧复用，流式只重排尾部。
            AssistantStepView::Part { part, .. }
                if !is_user && part.kind == crate::chat::events::PartKind::Text =>
            {
                let paint = self.cache.markdown_block(key, &part.content, content_width);
                let rows = paint.rows();
                SnapBlock {
                    start: 0,
                    rows,
                    paint,
                    key,
                    source: block_source,
                }
            }
            // 展开态思考块（含流式生成中）同样走增量 Markdown 前缀复用，折叠态或正文宽为 0 时保持零排版。
            AssistantStepView::Part { part, .. }
                if !is_user
                    && part.kind == crate::chat::events::PartKind::Reasoning
                    && super::cache::reasoning_body_visible(history, message_index, step_index)
                    && width.saturating_sub(super::thinking_body_indent(width)) > 0 =>
            {
                let body_width = width.saturating_sub(super::thinking_body_indent(width));
                let paint = self.cache.thinking_block(key, &part.content, body_width);
                let rows = paint.rows();
                SnapBlock {
                    start: 0,
                    rows,
                    paint,
                    key,
                    source: block_source,
                }
            }
            _ => self.block(key, block_source, 0, || match step {
                AssistantStepView::Part { part, .. } => match part.kind {
                    crate::chat::events::PartKind::Text if is_user => {
                        let is_blank = part.content.trim().is_empty();
                        let display_text = if is_blank && !message.attachments.is_empty() {
                            let image_count = message
                                .attachments
                                .iter()
                                .filter(|att| {
                                    att.kind == crate::db::chat::MessageAttachmentKind::Image
                                })
                                .count();
                            let folder_count = message
                                .attachments
                                .iter()
                                .filter(|att| {
                                    att.kind == crate::db::chat::MessageAttachmentKind::Folder
                                })
                                .count();
                            if image_count > 0 {
                                crate::ui::text::chat::image_message_preview(image_count)
                                    .to_string()
                            } else if folder_count == message.attachments.len() {
                                crate::ui::text::chat::folder_message_preview(folder_count)
                                    .to_string()
                            } else {
                                crate::ui::text::chat::file_message_preview(
                                    message.attachments.len(),
                                )
                                .to_string()
                            }
                        } else if is_blank {
                            String::new()
                        } else {
                            part.content
                                .trim_matches(['\r', '\n'])
                                .trim_end()
                                .to_string()
                        };
                        build_user_text_paint(&display_text, message, history, width, user_expanded)
                    }
                    crate::chat::events::PartKind::Text => BlockPaint::Markdown {
                        prefix: Arc::new(Vec::new()),
                        prefix_bytes: 0,
                        tail: markdown_render::render_wrapped_code_blocks(
                            &part.content,
                            content_width,
                        ),
                    },
                    crate::chat::events::PartKind::Reasoning => BlockPaint::Thinking {
                        prefix: std::sync::Arc::new(Vec::new()),
                        prefix_bytes: 0,
                        tail: Vec::new(),
                    },
                },
                AssistantStepView::Tool { call, .. } => {
                    if tool::cwd::is_context_update_card(call) {
                        let expanded = history.chat.detail_is_expanded(&message.id, &call.call_id);
                        let card =
                            tool::cwd::build_context_update_card(message, call, width, expanded);
                        return BlockPaint::SystemEvent {
                            card: Arc::new(card),
                        };
                    }
                    let folds = folds_of(history, &message.id, call);
                    let tool_hooks = message.visible_tool_hooks(&call.call_id);
                    let hooks_expanded = history
                        .hooks
                        .is_some_and(|hooks| hooks.tool_hooks_expanded(&call.call_id));
                    let base_rows = tool_rows(call, width, folds);
                    let (extra_rows, hook_regions) = tool::hooks_rows_and_regions(
                        call,
                        &tool_hooks,
                        width,
                        base_rows,
                        hooks_expanded,
                    );
                    let mut spans: Vec<CardSpan> = hook_regions
                        .into_iter()
                        .map(|region| CardSpan {
                            call: 0,
                            kind: CardSpanKind::ToolHooks,
                            expanded: hooks_expanded,
                            offset: region.offset,
                            rows: region.rows,
                            cols: region.cols,
                            clickable: true,
                        })
                        .collect();
                    spans.extend(
                        tool::card_regions(call, width, folds, base_rows)
                            .into_iter()
                            .map(|region| CardSpan {
                                call: 0,
                                kind: match region.more_expected_shown {
                                    Some(expected_shown) => CardSpanKind::ToolMore {
                                        section: region.section,
                                        expected_shown,
                                    },
                                    None => CardSpanKind::Tool(region.section),
                                },
                                expanded: folds.of(region.section),
                                offset: region.card.offset,
                                rows: region.card.rows,
                                cols: region.cols,
                                clickable: region.clickable,
                            }),
                    );
                    BlockPaint::Legacy {
                        rows: base_rows.saturating_add(extra_rows),
                        spans,
                    }
                }
                AssistantStepView::Hook { event, .. } => {
                    if !event.visible || message.is_attached_tool_hook(event) {
                        BlockPaint::Static {
                            lines: Vec::new(),
                            style: ratatui::style::Style::default(),
                        }
                    } else {
                        let expanded = history
                            .hooks
                            .is_some_and(|hooks| hooks.expanded.contains(&event.id));
                        BlockPaint::SystemEvent {
                            card: Arc::new(super::hook_event::build(event, width, expanded)),
                        }
                    }
                }
                AssistantStepView::ContextInjection { id, content, .. } => {
                    let sections = super::context_injection::collect_sections_from_text(content);
                    if sections.is_empty() {
                        BlockPaint::Static {
                            lines: Vec::new(),
                            style: ratatui::style::Style::default(),
                        }
                    } else {
                        let expanded = history.chat.detail_is_expanded(id, "context_injection");
                        BlockPaint::SystemEvent {
                            card: Arc::new(super::context_injection::build(
                                &sections, width, expanded,
                            )),
                        }
                    }
                }
            }),
        };

        if is_user {
            self.register_user_text_cards(message, start, user_expanded, snap_block.paint.as_ref());
        }

        snap_block
    }

    /// 登记用户正文块的粘贴芯片、5 行折叠提示与右键/操作热区（普通用户轮与 Build 交接轮共用）。
    fn register_user_text_cards(
        &mut self,
        message: &crate::app::state::ChatMessageView,
        start: usize,
        user_expanded: bool,
        paint: &BlockPaint,
    ) {
        let BlockPaint::UserText {
            text_lines,
            paste_spans,
            fold_hint,
            ..
        } = paint
        else {
            return;
        };
        for span in paste_spans {
            if span.offset < text_lines.len() {
                let visible_rows = span.rows.min(text_lines.len() - span.offset);
                if visible_rows > 0 {
                    let last_col = if visible_rows < span.rows {
                        self.width
                    } else {
                        span.cols.1
                    };
                    self.snapshot.cards.push(CardRegion {
                        kind: CardKind::UserPaste {
                            message_id: message.id.clone(),
                            paste_id: span.paste_id,
                            occurrence: span.occurrence,
                            expanded: span.expanded,
                        },
                        card_start: start.saturating_add(span.offset),
                        card_rows: visible_rows,
                        card_cols: CardCols::Chip {
                            first: span.cols.0,
                            last: last_col,
                        },
                        clickable: true,
                    });
                }
            }
        }
        if fold_hint.is_some() {
            let hint_offset = text_lines.len();
            let hint_cols =
                fold_hint
                    .as_deref()
                    .and_then(text_cols::line_cols)
                    .map(|(start_col, end_col)| {
                        (
                            super::USER_INDENT.saturating_add(start_col).min(self.width),
                            super::USER_INDENT.saturating_add(end_col).min(self.width),
                        )
                    });
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::UserMessage {
                    message_id: message.id.clone(),
                    expanded: user_expanded,
                },
                card_start: start.saturating_add(hint_offset),
                card_rows: 1,
                card_cols: CardCols::Text(vec![hint_cols]),
                clickable: true,
            });
        }
        if !text_lines.is_empty() {
            let (_, btn_col) = super::rows::user_first_line_layout(self.width);
            let first_end = btn_col.unwrap_or(self.width);
            let mut cols = Vec::with_capacity(text_lines.len());
            cols.push(Some((0, first_end)));
            for _ in 1..text_lines.len() {
                cols.push(Some((0, self.width)));
            }
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::UserAction {
                    message_id: message.id.clone(),
                },
                card_start: start,
                card_rows: text_lines.len(),
                card_cols: CardCols::Text(cols),
                clickable: true,
            });
        }
    }

    /// 命令卡片的点击面（参数区 / 输出区各自独立）。
    ///
    /// 几何来自**块的绘制数据**（`card_spans`），不在这里重算：`card_regions` 是
    /// `(调用, 宽度, 折叠态)` 的纯函数，与块同键缓存；每帧重算在 1400 张工具卡片的
    /// 会话里要 4.7ms（实测）。
    fn tool_cards(
        &mut self,
        message: &crate::app::state::ChatMessageView,
        call: &crate::app::state::ToolCallView,
        spans: &[CardSpan],
        step_rows: usize,
        block_start: usize,
    ) {
        for span in spans {
            // 区域不能越出块本身（几何与行数同源，这里只是防御性收敛）。
            let card_rows = span.rows.min(step_rows.saturating_sub(span.offset));
            if card_rows == 0 {
                continue;
            }
            let kind = match span.kind {
                CardSpanKind::Tool(section) => CardKind::Tool {
                    message_id: message.id.clone(),
                    call_id: call.call_id.clone(),
                    section,
                    expanded: span.expanded,
                },
                CardSpanKind::ToolMore {
                    section,
                    expected_shown,
                } => CardKind::ToolMore {
                    message_id: message.id.clone(),
                    call_id: call.call_id.clone(),
                    section,
                    expected_shown,
                },
                CardSpanKind::ToolHooks => CardKind::ToolHooks {
                    call_id: call.call_id.clone(),
                    expanded: span.expanded,
                },
            };
            self.snapshot.cards.push(CardRegion {
                kind,
                card_start: block_start + span.offset,
                card_rows,
                card_cols: span.cols.clone(),
                clickable: span.clickable,
            });
        }
    }
}

/// 构造用户文本块绘制内容（普通用户消息与 Build 交接上方用户正文块共用）。
fn build_user_text_paint(
    display_text: &str,
    message: &crate::app::state::ChatMessageView,
    history: HistorySource<'_>,
    width: u16,
    user_expanded: bool,
) -> BlockPaint {
    let expanded_pastes = history.chat.user_expanded_pastes(&message.id);
    let has_expanded_paste = !expanded_pastes.is_empty();
    let (wrapped, paste_spans) =
        super::rows::wrap_user_projection(display_text, &expanded_pastes, width);
    let (text_lines, fold_hint) = if wrapped.len() > 5 && !has_expanded_paste {
        if user_expanded {
            (wrapped, Some("less lines".to_string()))
        } else {
            let remaining = wrapped.len() - 5;
            (
                wrapped[..5].to_vec(),
                Some(format!("… {remaining} more lines")),
            )
        }
    } else {
        (wrapped, None)
    };
    let ref_lines = UserRefLine::from_attachments(&message.attachments);
    BlockPaint::UserText {
        text_lines,
        paste_spans,
        fold_hint,
        ref_lines,
    }
}
