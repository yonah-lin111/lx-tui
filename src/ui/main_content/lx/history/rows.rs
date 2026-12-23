//! 历史行几何的共用小工具：宽度换算、可见行判定与软换行。
//!
//! 从 `history.rs` 拆出（单文件行数上限）。布局与绘制必须共用同一份口径，
//! 所以这些函数只在这里定义一次，两边都从这里取。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::paste::{ExpandedPastes, FoldedKind, Projection, SegmentKind};

use super::{SCROLLBAR_COLUMNS, tool};

/// 用户消息行内片段样式种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UserSpanKind {
    Plain,
    /// 命中编辑器词法 token（Markdown 标记/行内代码/链接/`@` 提及等）。
    Token(crate::ui::markdown::TokenKind),
    CollapsedChip(FoldedKind),
    ExpandedChip(FoldedKind),
}

/// 用户消息单行内的连续同样式文本段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserTextSpan {
    pub text: String,
    pub kind: UserSpanKind,
}

/// 用户消息软换行后的单条视觉行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserTextLine {
    pub spans: Vec<UserTextSpan>,
    pub soft_wrap: crate::ui::markdown_render::SoftWrapJoin,
}

impl UserTextLine {
    /// 近似字节数（供二级缓存预算统计）。
    pub(crate) fn byte_len(&self) -> usize {
        self.spans.iter().map(|s| s.text.len() + 16).sum::<usize>() + 16
    }
}

/// 用户消息内一个折叠粘贴芯片在视觉行序列中的行区间与起止列（相对消息首行与内容区左边缘）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UserPasteSpan {
    pub paste_id: u64,
    pub occurrence: usize,
    pub expanded: bool,
    pub offset: usize,
    pub rows: usize,
    /// `(首行起始列, 末行结束列)`，均已包含 `USER_INDENT` 偏移。
    pub cols: (u16, u16),
}

/// 行数 → 矩形高度（饱和转换：极端长历史不会回绕成 0）。
pub(crate) fn rows_to_u16(rows: usize) -> u16 {
    u16::try_from(rows).unwrap_or(u16::MAX)
}

/// 历史内容列（扣除右侧滚动条预留列）；宽度不足时退回整宽。
pub(crate) fn content_rect(area: Rect) -> Rect {
    if area.width > SCROLLBAR_COLUMNS {
        Rect {
            width: area.width - SCROLLBAR_COLUMNS,
            ..area
        }
    } else {
        area
    }
}

/// 工具步骤占用的渲染行数。
///
/// `layout` 与 `render` 共用本入口（内部即 `tool::rows`）：工具行一旦换行，滚动条、
/// 置顶用户行与 thinking 命中矩形都会漂移。`expanded` 影响带差异正文的文件卡片、
/// 进程卡片与计划卡片；没有差异正文的文件工具恒为 2 行。
pub(crate) fn tool_rows(
    call: &crate::app::state::ToolCallView,
    width: u16,
    folds: tool::Folds,
) -> usize {
    tool::rows(call, width, folds)
}

/// 行可见时返回其屏幕 Y。
pub(crate) fn visible_row(rect: Rect, scroll: usize, row: usize) -> Option<u16> {
    if row < scroll {
        return None;
    }
    let offset = u16::try_from(row - scroll).unwrap_or(u16::MAX);
    let screen_y = rect.y.saturating_add(offset);
    (screen_y < rect.bottom()).then_some(screen_y)
}

/// 按内容宽度换行（保留原换行；宽字符按两列计）。
pub(crate) fn wrap(content: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut out = Vec::new();
    for line in content.split('\n') {
        if line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut col = 0usize;
        for ch in line.chars() {
            let cell = ch.width().unwrap_or(1).max(1);
            if col + cell > width && col > 0 {
                out.push(std::mem::take(&mut current));
                col = 0;
            }
            current.push(ch);
            col += cell;
        }
        out.push(current);
    }
    out
}

/// 用户消息首行右端 `[c]` 复制按钮的列宽（3 列）与左侧间隔（1 列）。
pub(crate) const USER_COPY_BTN_W: u16 = 3;
pub(crate) const USER_COPY_BTN_GAP: u16 = 1;

/// 计算用户消息首行正文可用列宽与 `[c]` 按钮起始列（相对内容区左缘）。
/// 当 `content_width >= USER_INDENT + 2 + USER_COPY_BTN_GAP + USER_COPY_BTN_W`（即 `>= 8`，
/// 确保首行正文至少容纳一个双宽 CJK 字符）时在首行右端预留 `[c]` 按钮并返回 `Some(btn_col)`；
/// 窄屏自动隐藏按钮。
pub(crate) fn user_first_line_layout(content_width: u16) -> (u16, Option<u16>) {
    let avail = content_width.saturating_sub(super::USER_INDENT);
    let reserve = USER_COPY_BTN_GAP.saturating_add(USER_COPY_BTN_W);
    if avail >= reserve.saturating_add(2) {
        let first_avail = avail - reserve;
        let btn_col = content_width.saturating_sub(USER_COPY_BTN_W);
        (first_avail, Some(btn_col))
    } else {
        (avail, None)
    }
}

/// 将用户消息文本按折叠/展开投影与内容区总列宽软换行为视觉行，并计算每个粘贴芯片的行区间。
///
/// 首行自动扣减 `[c]` 按钮预留宽（与 `paint::draw_user_text` 1:1 同源），后续行使用完整正文宽。
pub(crate) fn wrap_user_projection(
    display_text: &str,
    expanded: &ExpandedPastes,
    content_width: u16,
) -> (Vec<UserTextLine>, Vec<UserPasteSpan>) {
    if display_text.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (first_avail_u16, _) = user_first_line_layout(content_width);
    let body_avail_u16 = content_width.saturating_sub(super::USER_INDENT);
    let first_avail = usize::from(first_avail_u16.max(1));
    let body_avail = usize::from(body_avail_u16.max(1));
    // 原文行首字节偏移表：Projection 映射回 display_text 后定位 token 所在逻辑行。
    let mut raw_line_starts = Vec::new();
    let mut offset = 0usize;
    for line in display_text.split('\n') {
        raw_line_starts.push(offset);
        offset += line.len() + 1;
    }
    let masked = crate::app::paste::mask_pasted_text(display_text);
    let tokens = crate::ui::markdown::scan_plain(&masked);
    let proj = Projection::new(display_text, expanded);
    let proj_text = proj.text();
    let mut row_ranges: Vec<(usize, usize, crate::ui::markdown_render::SoftWrapJoin)> = Vec::new();
    let mut line_start = 0usize;

    for segment in proj_text.split('\n') {
        let line_end = line_start + segment.len();
        if segment.is_empty() {
            row_ranges.push((
                line_start,
                line_end,
                crate::ui::markdown_render::SoftWrapJoin::None,
            ));
        } else {
            let mut row_start = line_start;
            let mut col = 0usize;
            let mut next_join = crate::ui::markdown_render::SoftWrapJoin::None;
            for (offset, ch) in segment.char_indices() {
                let absolute = line_start + offset;
                let cell = ch.width().unwrap_or(1).max(1);
                let avail = if row_ranges.is_empty() {
                    first_avail
                } else {
                    body_avail
                };
                if col > 0 && col + cell > avail {
                    row_ranges.push((row_start, absolute, next_join));
                    let ended_with_ws = proj_text[row_start..absolute]
                        .chars()
                        .last()
                        .is_some_and(char::is_whitespace);
                    next_join = if ended_with_ws {
                        crate::ui::markdown_render::SoftWrapJoin::Space
                    } else {
                        crate::ui::markdown_render::SoftWrapJoin::Direct
                    };
                    row_start = absolute;
                    col = 0;
                }
                col += cell;
            }
            row_ranges.push((row_start, line_end, next_join));
        }
        line_start = line_end + 1;
    }

    let mut lines = Vec::with_capacity(row_ranges.len());
    for &(row_start, row_end, soft_wrap) in &row_ranges {
        let mut spans: Vec<UserTextSpan> = Vec::new();
        for (offset, ch) in proj_text[row_start..row_end].char_indices() {
            let disp_pos = row_start + offset;
            let kind = match proj.segment_at(disp_pos).map(|s| &s.kind) {
                Some(SegmentKind::Chip {
                    kind,
                    expanded: false,
                    ..
                }) => UserSpanKind::CollapsedChip(kind.clone()),
                Some(SegmentKind::Chip {
                    kind,
                    expanded: true,
                    ..
                }) => UserSpanKind::ExpandedChip(kind.clone()),
                _ => {
                    let raw_pos = proj.display_to_raw(disp_pos);
                    let raw_line = raw_line_starts
                        .partition_point(|&start| start <= raw_pos)
                        .saturating_sub(1);
                    let line_start = raw_line_starts.get(raw_line).copied().unwrap_or(0);
                    let rel_raw = raw_pos.saturating_sub(line_start);
                    let lex_token = tokens.get(raw_line).and_then(|line_tokens| {
                        line_tokens
                            .iter()
                            .find(|token| token.range.contains(&rel_raw))
                    });
                    lex_token.map_or(UserSpanKind::Plain, |token| UserSpanKind::Token(token.kind))
                }
            };
            if let Some(last) = spans.last_mut().filter(|s| s.kind == kind) {
                last.text.push(ch);
            } else {
                let mut text = String::new();
                text.push(ch);
                spans.push(UserTextSpan { text, kind });
            }
        }
        lines.push(UserTextLine { spans, soft_wrap });
    }

    let mut paste_spans = Vec::new();
    for seg in proj.segments() {
        let SegmentKind::Chip {
            token,
            expanded: chip_exp,
            occurrence,
            ..
        } = seg.kind
        else {
            continue;
        };
        let overlaps = |(rs, re, _): &(usize, usize, crate::ui::markdown_render::SoftWrapJoin)| {
            if *rs == *re {
                *rs >= seg.display.start && *rs < seg.display.end
            } else {
                seg.display.start < *re && seg.display.end > *rs
            }
        };
        if let (Some(first), Some(last)) = (
            row_ranges.iter().position(overlaps),
            row_ranges.iter().rposition(overlaps),
        ) {
            let (first_rs, first_re, _) = row_ranges[first];
            let seg_first_start = seg.display.start.clamp(first_rs, first_re);
            let prefix_w: usize = proj_text[first_rs..seg_first_start]
                .chars()
                .map(|ch| ch.width().unwrap_or(0))
                .sum();
            let first_col =
                super::USER_INDENT.saturating_add(u16::try_from(prefix_w).unwrap_or(u16::MAX));

            let (last_rs, last_re, _) = row_ranges[last];
            let seg_last_end = seg.display.end.clamp(last_rs, last_re);
            let end_w: usize = proj_text[last_rs..seg_last_end]
                .chars()
                .map(|ch| ch.width().unwrap_or(0))
                .sum();
            let last_col =
                super::USER_INDENT.saturating_add(u16::try_from(end_w).unwrap_or(u16::MAX));

            paste_spans.push(UserPasteSpan {
                paste_id: proj.tokens()[token].id,
                occurrence,
                expanded: chip_exp,
                offset: first,
                rows: last - first + 1,
                cols: (first_col, last_col),
            });
        }
    }

    (lines, paste_spans)
}
