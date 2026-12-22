//! 置顶用户消息行：判定、矩形与绘制。
//!
//! 从 `history.rs` 拆出（单文件行数上限）：这里的函数都是纯计算或纯 `Buffer` 绘制，
//! 不读文件、不写状态。**表现层**：置顶行不进网格 → 不参与复制与聊天选区。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthChar;

use crate::app::state::Lx;
use crate::ui::style;

use super::snapshot::ExpandedSummaryRange;
use super::{HistorySource, HistoryView, MessageRows, USER_PREFIX, content_rect, tool_summary};

/// 置顶行的最小可用视口（高度 / 宽度，对齐 codex）。
pub(super) const MIN_HEIGHT: u16 = 4;
/// 双层置顶（用户消息 + 展开大折叠）的最小可用视口高度（至少留 3 行给正文）。
pub(super) const MIN_HEIGHT_DOUBLE: u16 = 5;
pub(super) const MIN_WIDTH: u16 = 16;
/// 置顶行摘要的最大取样字符数（限住超长粘贴的每帧成本，对齐 codex 的 512）。
pub(super) const SAMPLE_CHARS: usize = 512;

/// 置顶行绘制目标：矩形 + 被钉的消息索引。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickyRow {
    pub rect: Rect,
    pub message: usize,
}

/// 置顶大折叠摘要头绘制与命中描述符（固定单行，位于置顶用户消息正下方或第 0 行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickySummaryRow {
    /// 屏幕矩形（高度恒为 1，整区宽度，绘制时扣除右侧滚动条列）。
    pub rect: Rect,
    /// 所属消息索引。
    pub message_index: usize,
    /// 所属消息 ID（点击收起用）。
    pub message_id: String,
    /// 组起始步骤下标。
    pub first_step: usize,
    /// 组锚点步骤下标。
    pub anchor_step: usize,
    /// 组步骤数。
    pub count: usize,
    /// 组稳定锚点键（点击收起用）。
    pub anchor_call_id: String,
    /// 流内原摘要头起始行（收起前将视口定位到该行，借 `same_anchor_source` 精准落回折叠行）。
    pub header_start: usize,
}

impl StickySummaryRow {
    pub(super) fn from_range(rect: Rect, range: &ExpandedSummaryRange) -> Self {
        Self {
            rect,
            message_index: range.message_index,
            message_id: range.message_id.clone(),
            first_step: range.first_step,
            anchor_step: range.anchor_step,
            count: range.count,
            anchor_call_id: range.anchor_call_id.clone(),
            header_start: range.header_start,
        }
    }
}

/// 置顶覆盖层集合（表现层：不进 Grid，blit 之后直写 Buffer，不参与选区与复制）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StickyHeaders {
    pub(crate) prompt: Option<StickyRow>,
    pub(crate) summary: Option<StickySummaryRow>,
}

impl StickyHeaders {
    pub(crate) fn is_empty(&self) -> bool {
        self.prompt.is_none() && self.summary.is_none()
    }
}

/// 置顶覆盖层来源视图（供 `render_with_context` 从只读 `&Lx` 取出对应 `HistorySource` 绘制）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StickySurface {
    MainChat,
    TaskAgents,
    TaskBtw,
    TaskExternal,
}

/// 渲染帧冒泡到 `lx.rs` 的统一置顶覆盖层描述符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StickyOverlay {
    pub(crate) surface: StickySurface,
    pub(crate) headers: StickyHeaders,
}

/// 查找 `scroll` 是否严格落在某个已展开大折叠的正文体 `[body_start, body_end)` 内。
///
/// - `scroll < body_start`（原 `« ...` 摘要头仍在视口内可见）：返回 `None`，避免同时出现两个 `« ...` 标题；
/// - `scroll >= body_end`（已滚出展开体）：返回 `None`。
pub(super) fn summary_at(
    ranges: &[ExpandedSummaryRange],
    scroll: usize,
) -> Option<&ExpandedSummaryRange> {
    let idx = ranges
        .partition_point(|range| range.body_start <= scroll)
        .checked_sub(1)?;
    let range = ranges.get(idx)?;
    (scroll < range.body_end).then_some(range)
}

/// 顶行所属消息与消息内行偏移；空历史返回 None。
///
/// `rows` 按 `start` 单调递增（含零行占位），二分找最后一条起始行不超过
/// `scroll` 的消息；若 `scroll` 已越过它的 `end`，说明落在条目间空行或末尾
/// 呼吸行，返回 None。零行占位不会被误判（`start == end`）。
pub(super) fn message_at(rows: &[MessageRows], scroll: usize) -> Option<(usize, usize)> {
    let index = rows
        .partition_point(|range| range.start <= scroll)
        .checked_sub(1)?;
    let range = rows.get(index)?;
    if scroll < range.end {
        scroll
            .checked_sub(range.start)
            .map(|offset| (index, offset))
    } else {
        None
    }
}

/// 置顶候选：顶行落在用户消息自己的行上 → None（自带上下文）；
/// 否则取它前面最近一条**有正文**的用户消息。
pub(super) fn sticky_candidate(
    messages: &[crate::app::state::ChatMessageView],
    rows: &[MessageRows],
    scroll: usize,
) -> Option<usize> {
    let (index, _) = message_at(rows, scroll)?;
    if rows.get(index)?.is_user {
        return None;
    }
    // ready 快照可能比当前消息列表长（/resume、rewind、切会话后尚未重绘）：
    // 两个数组必须同时用 get 访问，不能按下标交叉索引。
    (0..index.min(rows.len()).min(messages.len()))
        .rev()
        .find(|candidate| {
            rows.get(*candidate).is_some_and(|row| row.is_user)
                && messages.get(*candidate).and_then(sticky_text).is_some()
        })
}

/// 置顶行摘要：保留用户消息首个非空正文块的 `@` 引用原文，取前 512 字符 → 控制字符转空格 → 空白折叠为单行；
/// 若无正文文本但包含图片/文件引用，回退为图片占位文案、首个非空引用名或附件数量占位；全空白返回 None（该条不钉）。
pub(super) fn sticky_text(message: &crate::app::state::ChatMessageView) -> Option<String> {
    let mut has_text_part = false;
    let mut projected = String::new();
    for part in message.text_parts() {
        has_text_part = true;
        // 先截取样例再做 `Projection`：1 MiB 的 prompt 不该在每个滚轮帧被
        // 全量扫描/复制；`SAMPLE_CHARS` 是摘要上限，不是投影后的二次裁剪。
        let head: String = part.content.trim().chars().take(SAMPLE_CHARS).collect();
        let candidate = crate::app::paste::Projection::new(
            &head,
            &crate::app::paste::ExpandedPastes::default(),
        )
        .text()
        .to_string();
        if !candidate.trim().is_empty() {
            projected = candidate;
            break;
        }
    }
    if !has_text_part {
        return None;
    }
    let display = if projected.is_empty() && !message.attachments.is_empty() {
        let image_count = message
            .attachments
            .iter()
            .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image)
            .count();
        let folder_count = message
            .attachments
            .iter()
            .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Folder)
            .count();
        if image_count > 0 {
            crate::ui::text::chat::image_message_preview(image_count).to_string()
        } else if let Some(label) = message
            .attachments
            .iter()
            .map(|att| att.label.trim())
            .find(|label| !label.is_empty())
        {
            label.to_string()
        } else if folder_count == message.attachments.len() {
            crate::ui::text::chat::folder_message_preview(folder_count).to_string()
        } else {
            crate::ui::text::chat::file_message_preview(message.attachments.len()).to_string()
        }
    } else {
        projected
    };
    let sample: String = display.chars().take(SAMPLE_CHARS).collect();
    let single: String = sample
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let collapsed = single.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

/// 置顶行矩形（历史整区第 0 行整宽）；不显示时为 None。
pub(crate) fn sticky_rect(view: &HistoryView) -> Option<StickyRow> {
    view.sticky.map(|message| StickyRow {
        rect: Rect::new(view.area.x, view.area.y, view.area.width, 1),
        message,
    })
}

/// 从 `HistoryView` 派生双层置顶覆盖层集合（用户消息 + 展开大折叠）。
pub(crate) fn sticky_headers(view: &HistoryView) -> StickyHeaders {
    StickyHeaders {
        prompt: sticky_rect(view),
        summary: view.sticky_summary.clone(),
    }
}

/// 绘制置顶大折叠头（透明底、强制单行、`« ` 起头、优先保留末尾异常后缀）。
pub(crate) fn render_sticky_summary(
    buf: &mut Buffer,
    row: &StickySummaryRow,
    source: HistorySource<'_>,
) {
    let content = content_rect(row.rect);
    if content.width == 0 || row.rect.height == 0 {
        return;
    }
    // 透明底：逐格清空底层网格字符，不铺底色（分隔上方用户消息底色与下方展开体底色）。
    for x in content.x..content.right() {
        if let Some(cell) = buf.cell_mut((x, row.rect.y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(Style::default());
        }
    }
    let segments = tool_summary::sticky_single_line_segments(
        source,
        row.message_index,
        row.first_step,
        row.count,
        content.width,
        true,
    );
    let mut x = content.x;
    for seg in segments {
        if x >= content.right() {
            break;
        }
        x = put_buffer_line(buf, x, row.rect.y, &seg.text, seg.style, content.right());
    }
}

/// 按来源视图从只读 `&Lx` 取出对应 `HistorySource` 并统一绘制双层置顶覆盖层。
pub(crate) fn render_sticky_overlay(buf: &mut Buffer, lx: &Lx, overlay: &StickyOverlay) {
    if overlay.headers.is_empty() {
        return;
    }
    let source = match overlay.surface {
        StickySurface::MainChat => Some(HistorySource::from(lx)),
        StickySurface::TaskAgents => lx.task.as_ref().and_then(|page| {
            page.detail_agent_index(&lx.agents)
                .and_then(|idx| lx.agents.runs.get(idx))
                .map(HistorySource::from_run)
        }),
        StickySurface::TaskBtw => lx.btw.active_thread().map(|thread| {
            HistorySource::from_chat(&thread.chat, &thread.compact)
                .with_surface(super::HistorySurface::Btw)
        }),
        StickySurface::TaskExternal => lx.task.as_ref().and_then(|page| {
            page.detail_external_index(&lx.external_agents)
                .and_then(|idx| lx.external_agents.runs.get(idx))
                .map(HistorySource::from_external)
        }),
    };
    let Some(source) = source else {
        return;
    };
    if let Some(prompt) = overlay.headers.prompt
        && let Some(message) = source.messages.get(prompt.message)
    {
        let steered = source.chat.is_steered_user_message(&message.id);
        let private = source.chat.is_private_user_message(&message.id);
        render_sticky_prompt_with_style(buf, prompt, message, source.surface, steered, private);
    }
    if let Some(summary) = overlay.headers.summary.as_ref() {
        render_sticky_summary(buf, summary, source);
    }
}

/// 绘制置顶行（**表现层**：直接写 `Buffer`、不进网格 → 不参与复制与选区）；
/// 整宽 `style::chat_user_bg`（steer / BTW / Subagent 私聊各自对齐真实气泡底色）+ `> ` 前缀（柔青蓝 `#5ca8cc` + 加粗）+ 摘要（Crisp Slate 阅读正文冷岩板灰，按列截断加 `…`）。
#[cfg(test)]
pub(crate) fn render_sticky_prompt(
    buf: &mut Buffer,
    row: StickyRow,
    message: &crate::app::state::ChatMessageView,
) {
    render_sticky_prompt_with_style(buf, row, message, super::HistorySurface::Main, false, false);
}

/// 绘制置顶行（按是否为 steer 插入的用户消息切换底色；供兼容单测调用）。
#[cfg(test)]
pub(crate) fn render_sticky_prompt_with_steer(
    buf: &mut Buffer,
    row: StickyRow,
    message: &crate::app::state::ChatMessageView,
    steered: bool,
) {
    render_sticky_prompt_with_style(
        buf,
        row,
        message,
        super::HistorySurface::Main,
        steered,
        false,
    );
}

/// 绘制置顶行（按视图表面与是否为 steer / 私聊用户消息切换底色，对齐 `paint::user_message_bg`）。
pub(crate) fn render_sticky_prompt_with_style(
    buf: &mut Buffer,
    row: StickyRow,
    message: &crate::app::state::ChatMessageView,
    surface: super::HistorySurface,
    steered: bool,
    private: bool,
) {
    let Some(text) = sticky_text(message) else {
        return;
    };
    let bg = match surface {
        super::HistorySurface::Btw => style::chat_user_btw_bg(),
        super::HistorySurface::Subagent if steered => style::chat_user_steer_bg(),
        super::HistorySurface::Subagent if private => style::chat_user_private_bg(),
        _ if steered => style::chat_user_steer_bg(),
        _ => style::chat_user_bg(),
    };
    let content = content_rect(row.rect);
    for x in content.x..content.right() {
        if let Some(cell) = buf.cell_mut((x, row.rect.y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(bg);
        }
    }
    let mut x = put_buffer_line(
        buf,
        content.x,
        row.rect.y,
        USER_PREFIX,
        style::chat_user_prefix_with(bg),
        content.right(),
    );
    let remaining = usize::from(content.right().saturating_sub(x));
    if remaining > 0 {
        let text = truncate_with_ellipsis(&text, remaining);
        x = draw_sticky_highlighted(buf, x, row.rect.y, &text, bg, content.right());
    }
    // 尾部留白仍铺底（整宽一致）。
    for tail in x..content.right() {
        if let Some(cell) = buf.cell_mut((tail, row.rect.y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(bg);
        }
    }
}

/// 绘制置顶摘要单行文本：复用编辑器同款 token 着色并叠回整行底色 `bg`，
/// 未命中 token 的间隙保持普通正文样式。
fn draw_sticky_highlighted(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    text: &str,
    bg: Style,
    limit: u16,
) -> u16 {
    let tokens = crate::ui::markdown::scan_plain(text)
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut cursor = 0usize;
    for token in tokens {
        let start = token.range.start.min(text.len());
        let end = token.range.end.min(text.len());
        if start < cursor
            || start > end
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
        {
            continue;
        }
        if cursor < start {
            x = put_buffer_line(
                buf,
                x,
                y,
                &text[cursor..start],
                style::chat_user_text_with(bg),
                limit,
            );
        }
        x = put_buffer_line(
            buf,
            x,
            y,
            &text[start..end],
            crate::ui::right_panel::prompt::token_style(token.kind).patch(bg),
            limit,
        );
        cursor = end;
    }
    if cursor < text.len() {
        x = put_buffer_line(
            buf,
            x,
            y,
            &text[cursor..],
            style::chat_user_text_with(bg),
            limit,
        );
    }
    x
}

/// 逐字符写 `Buffer`（宽字符占两列、不跨 `limit` 半写）；返回写入后的列。
fn put_buffer_line(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    style: Style,
    limit: u16,
) -> u16 {
    for ch in content.chars() {
        let width = ch.width().unwrap_or(0) as u16;
        if width == 0 {
            continue;
        }
        if x.saturating_add(width) > limit {
            break;
        }
        for offset in 0..width.max(1) {
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                if offset == 0 {
                    cell.set_char(ch);
                    cell.set_style(style);
                } else {
                    // 宽字符右半格标记 skip，防止 ratatui diff 发送空格擦除宽字符右半边。
                    cell.set_char(' ');
                    cell.set_style(style);
                    cell.set_diff_option(CellDiffOption::Skip);
                }
            }
        }
        x = x.saturating_add(width);
    }
    x
}

/// 按显示列截断，溢出以 `…` 收尾（与 `put_buffer_line` 同口径按逐字符 `ch.width()` 计宽）。
pub(crate) fn truncate_with_ellipsis(value: &str, max: usize) -> String {
    let total_width: usize = value.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    if total_width <= max {
        return value.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0;
    for ch in value.chars() {
        let cell = ch.width().unwrap_or(0);
        if width + cell > max.saturating_sub(1) {
            break;
        }
        out.push(ch);
        width += cell;
    }
    out.push('…');
    out
}
