//! markdown 表格渲染：列宽测量、按宽度收缩、方框网格与单元格内换行。
//!
//! 单元格先做行内渲染（折叠 `**` 等标记）再按列宽换行；`<br>` 变体换行成多物理行。
//! 表格总宽绝不超过给定宽度（列宽按比例收缩、每列不低于其最宽字符宽）。

use std::sync::Arc;

use ratatui::style::Style;

use super::inline::{InlineSpan, inline_spans_with_links};
use super::{MdLine, MdLinkSpan, char_width, display_width, style};

/// 表格单列的水平区间（列偏移均相对表格左边框 `x = 0`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableColumnSpan {
    /// 单元格内框起始列（左 `│` 右侧第 1 列，含左 1 格留白）。
    pub box_start: u16,
    /// 单元格内框结束列（开区间，右 `│` 所在列，含右 1 格留白）。
    pub box_end: u16,
    /// 单元格内容槽起始列（扣除左 1 格留白）。
    pub content_start: u16,
    /// 单元格内容槽结束列（开区间，扣除右 1 格留白）。
    pub content_end: u16,
}

/// 单个单元格在某条物理行上的真实文本切片（列偏移均相对表格左边框 `x = 0`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableCellSlice {
    /// 真实文本起始列（扣除居中/右对齐的前导填充空格）。
    pub text_start: u16,
    /// 真实文本结束列（开区间，扣除左对齐/居中的尾随填充空格）。
    pub text_end: u16,
    /// 当前物理行结束后是否为显式 `<br>` 硬换行（`false` 表示自动软折行或本单元格末行）。
    pub hard_break: bool,
    /// 当前物理行是否为同逻辑行其它列撑高产生的空白填充行。
    pub is_filler: bool,
}

/// 表格单个逻辑行（`0` 为表头，`1..` 为数据行）在表格内的物理行偏移区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLogicalRow {
    /// 该逻辑行首条物理行在表格内的行偏移（相对顶边框 `0`）。
    pub first_line: usize,
    /// 该逻辑行末条物理行在表格内的行偏移（闭区间）。
    pub last_line: usize,
}

/// 表格单条物理行的结构类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableLineKind {
    /// 水平边框行（`┌─┬─┐`、`├─┼─┤`、`└─┴─┘`）；`nearest_row` 为紧邻的逻辑行下标。
    Border { nearest_row: usize },
    /// 表头或数据单元格行。
    Cells {
        /// 逻辑行下标（`0` 为表头，`1..` 为数据行）。
        row_idx: usize,
        /// 该逻辑行内的物理行偏移（`0..height`）。
        line_in_row: usize,
        /// 本条物理行上各列的文本切片（与 `columns` 等长）。
        cells: Vec<TableCellSlice>,
    },
}

/// 整张 Markdown 表格的排版与几何元数据（同一张表的所有物理行共享同一个 `Arc`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableLayoutMeta {
    /// 表格总显示列宽（含首尾 `│`）。
    pub total_width: u16,
    /// 各列水平区间（长度等于列数）。
    pub columns: Vec<TableColumnSpan>,
    /// 各逻辑行的物理行起止偏移（下标即 `row_idx`）。
    pub logical_rows: Vec<TableLogicalRow>,
    /// 表格内每条物理行的类型与单元格切片（下标即 `line_offset`）。
    pub lines: Vec<TableLineKind>,
}

/// 附加在 [`MdLine`] 上的表格行引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableLineRef {
    /// 所属表格的完整几何元数据。
    pub table: Arc<TableLayoutMeta>,
    /// 当前物理行在表格内的行偏移（`0..table.lines.len()`）。
    pub line_offset: usize,
}

/// 表格：表头 + 对齐行 + 数据行，用方框网格。
///
/// `width` 为 Some 时按可用宽度收缩列宽（超出部分在单元格内软换行），
/// 保证方框网格不超宽、不被外层硬折断。
pub(super) fn table(
    source: &[&str],
    start: usize,
    lines: &mut Vec<MdLine>,
    width: Option<usize>,
) -> usize {
    let mut rows = Vec::new();
    let mut index = start;
    while index < source.len() && source[index].trim_start().starts_with('|') {
        rows.push(parse_row(source[index]));
        index += 1;
    }
    if rows.is_empty() {
        return index;
    }
    let header = rows.first().cloned().unwrap_or_default();
    // 第二行若为对齐行（全为 `:`/`-`），解析对齐后跳过。
    let align = rows
        .get(1)
        .map(|cells| cells.iter().map(|cell| column_align(cell)).collect())
        .unwrap_or_else(|| vec![Align::Left; header.len()]);
    let body: Vec<Vec<String>> = rows
        .iter()
        .skip(if rows.len() > 1 { 2 } else { 1 })
        .cloned()
        .collect();
    let columns = header.len();
    let mut widths = vec![1usize; columns];
    for row in std::iter::once(&header).chain(body.iter()) {
        for (column, cell) in row.iter().enumerate() {
            // 自然宽度按可见内容测（去掉 `**` 等标记、`<br>` 取最宽行）。
            let width = cell_measure(cell);
            if let Some(slot) = widths.get_mut(column) {
                *slot = (*slot).max(width);
            }
        }
    }
    // 行尾若有数据行但其列数不足，补齐到表头列数。
    let header = pad_row(header, columns);
    let body = body
        .into_iter()
        .map(|row| pad_row(row, columns))
        .collect::<Vec<_>>();
    if let Some(width) = width {
        let floors: Vec<usize> = (0..columns)
            .map(|column| {
                std::iter::once(&header)
                    .chain(body.iter())
                    .filter_map(|row| row.get(column))
                    .flat_map(|cell| render_cell_spans(cell, style::md_read_body()))
                    .flat_map(|span| span.text.chars().collect::<Vec<_>>())
                    .map(|ch| char_width(ch) as usize)
                    .max()
                    .unwrap_or(1)
                    .max(1)
            })
            .collect();
        shrink_widths(&mut widths, &floors, width);
    }
    grid_table(&header, &body, &widths, &align, lines);
    index
}

/// 按可用宽度收缩列宽：总占宽（各列内容 + 每列装饰）超出 `width` 时按比例削减，
/// 每列不低于其「最宽字符」宽度（保证至少放得下一个字符）；削减后由 `grid_table`
/// 在单元格内换行。
fn shrink_widths(widths: &mut [usize], floors: &[usize], width: usize) {
    let columns = widths.len();
    if columns == 0 {
        return;
    }
    // 每列装饰：左右各 1 空格 + 1 个竖线；另有 `columns + 1` 条竖线（首尾 + 列间）。
    let decorations = columns + 1 + columns * 2;
    let available = width.saturating_sub(decorations);
    let floor_total: usize = floors.iter().copied().sum();
    if floor_total > available {
        // 即使按最小列宽也放不下：收缩至各列的最小字符宽下限（避免保持自然宽度导致极度超宽）。
        for (slot, floor) in widths.iter_mut().zip(floors) {
            *slot = (*floor).min(*slot).max(1);
        }
        return;
    }
    let total: usize = widths.iter().sum();
    if total <= available {
        return;
    }
    // 按比例分配，再补齐/削减到 [floor, original] 区间。
    let mut scaled = vec![0usize; columns];
    for index in 0..columns {
        let floor = floors[index].min(widths[index]);
        let share = widths[index].saturating_mul(available) / total;
        scaled[index] = share.clamp(floor, widths[index]);
    }
    let mut used: usize = scaled.iter().sum();
    while used > available {
        let Some((index, _)) = scaled
            .iter()
            .enumerate()
            .filter(|(index, value)| **value > floors[*index])
            .max_by_key(|(_, value)| **value)
        else {
            break;
        };
        scaled[index] -= 1;
        used -= 1;
    }
    while used < available {
        let Some((index, _)) = scaled
            .iter()
            .enumerate()
            .filter(|(index, value)| **value < widths[*index])
            .max_by_key(|(index, value)| widths[*index] - **value)
        else {
            break;
        };
        scaled[index] += 1;
        used += 1;
    }
    for (slot, value) in widths.iter_mut().zip(scaled) {
        *slot = value;
    }
}

/// 把一行单元格补齐到 `columns` 列（不足补空串）。
fn pad_row(mut cells: Vec<String>, columns: usize) -> Vec<String> {
    while cells.len() < columns {
        cells.push(String::new());
    }
    cells
}

/// 解析一行表格为单元格（去掉首尾非转义 `|` 与空白，并还原单元格内 `\|` 转义）。
fn parse_row(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if trimmed.ends_with('|') && !has_odd_trailing_backslashes(&trimmed[..trimmed.len() - 1]) {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            current.push('|');
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn has_odd_trailing_backslashes(text: &str) -> bool {
    text.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// 列对齐。
#[derive(Debug, Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

/// 由对齐行单元格解析列对齐（`:--` 左、`:-:` 中、`--:` 右）。
fn column_align(cell: &str) -> Align {
    let left = cell.starts_with(':');
    let right = cell.ends_with(':');
    match (left, right) {
        (true, true) => Align::Center,
        (false, true) => Align::Right,
        _ => Align::Left,
    }
}

/// 单个单元格折行后的单条物理行及真实文本几何。
struct WrappedCellLine {
    spans: Vec<(String, Style)>,
    links: Vec<MdLinkSpan>,
    pad_before: u16,
    text_width: u16,
    hard_break: bool,
}

/// 表格单条物理行的分段与超链接区间。
struct RawTableLine {
    spans: Vec<(String, Style)>,
    links: Vec<MdLinkSpan>,
}

impl RawTableLine {
    fn border(text: String) -> Self {
        Self {
            spans: vec![(text, style::md_read_rule())],
            links: Vec::new(),
        }
    }
}

/// 方框网格表格：`┌─┬─┐` / `│ x │` / `├─┼─┤` / `└─┴─┘`。
///
/// 单元格先做行内渲染（折叠 `**` 等标记，网页链接显示带下划线的 `文字`），按列宽换行；
/// 单个逻辑行拆成多条物理行（同一行内各列的对应物理行并排）。表头与数据行同色，
/// 仅在单元格显式加粗处加粗（避免表头整行变黄）。
fn grid_table(
    header: &[String],
    body: &[Vec<String>],
    widths: &[usize],
    align: &[Align],
    lines: &mut Vec<MdLine>,
) {
    let mut columns = Vec::with_capacity(widths.len());
    let mut cursor = 1u16;
    for &w in widths {
        let w_u16 = u16::try_from(w).unwrap_or(u16::MAX);
        let box_start = cursor;
        let content_start = cursor.saturating_add(1);
        let content_end = content_start.saturating_add(w_u16);
        let box_end = content_end.saturating_add(1);
        columns.push(TableColumnSpan {
            box_start,
            box_end,
            content_start,
            content_end,
        });
        cursor = box_end.saturating_add(1);
    }
    let total_width = cursor;

    // 单元格行：两端与列间用 `│`，内容左右各留 1 空格；内容超出列宽时换行成多物理行。
    let border = |left: &str, fill: &str, mid: &str, right: &str| -> String {
        let segments: Vec<String> = widths.iter().map(|width| fill.repeat(width + 2)).collect();
        format!("{left}{}{right}", segments.join(mid))
    };
    let row_lines =
        |row_idx: usize, cells: &[String], fallback: Style| -> Vec<(RawTableLine, TableLineKind)> {
            let rule = style::md_read_rule();
            // 每列：行内渲染 → 拆 `<br>` → 按列宽换行（保留分段样式、对齐与真实文本区间）。
            let wrapped: Vec<Vec<WrappedCellLine>> = widths
                .iter()
                .enumerate()
                .map(|(column, width)| {
                    let empty = String::new();
                    let cell = cells.get(column).unwrap_or(&empty);
                    let col_align = align.get(column).copied().unwrap_or(Align::Left);
                    let rendered = render_cell_spans(cell, fallback);
                    let logical = split_br(&rendered);
                    let mut cell_lines: Vec<WrappedCellLine> = Vec::new();
                    for (seg_idx, seg) in logical.iter().enumerate() {
                        let mut seg_wrapped = wrap_cell_spans(seg, *width, col_align);
                        if seg_idx + 1 < logical.len()
                            && let Some(last) = seg_wrapped.last_mut()
                        {
                            last.hard_break = true;
                        }
                        cell_lines.extend(seg_wrapped);
                    }
                    if cell_lines.is_empty() {
                        vec![WrappedCellLine {
                            spans: vec![(" ".repeat(*width), fallback)],
                            links: Vec::new(),
                            pad_before: 0,
                            text_width: 0,
                            hard_break: false,
                        }]
                    } else {
                        cell_lines
                    }
                })
                .collect();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let mut out = Vec::with_capacity(height);
            for line_in_row in 0..height {
                let mut spans = vec![("│".to_string(), rule)];
                let mut links = Vec::new();
                let mut slices = Vec::with_capacity(columns.len());
                for (column, cell_lines) in wrapped.iter().enumerate() {
                    let col_span = columns.get(column).copied().unwrap_or(TableColumnSpan {
                        box_start: 0,
                        box_end: 0,
                        content_start: 0,
                        content_end: 0,
                    });
                    if let Some(wline) = cell_lines.get(line_in_row) {
                        spans.push((" ".to_string(), rule));
                        spans.extend(wline.spans.iter().cloned());
                        spans.push((" ".to_string(), rule));
                        spans.push(("│".to_string(), rule));
                        for link in &wline.links {
                            let start_col = col_span
                                .content_start
                                .saturating_add(link.start_col)
                                .min(col_span.content_end);
                            let end_col = col_span
                                .content_start
                                .saturating_add(link.end_col)
                                .min(col_span.content_end);
                            if start_col < end_col {
                                links.push(MdLinkSpan {
                                    start_col,
                                    end_col,
                                    url: link.url.clone(),
                                });
                            }
                        }
                        let text_start = col_span.content_start.saturating_add(wline.pad_before);
                        let text_end = text_start
                            .saturating_add(wline.text_width)
                            .min(col_span.content_end);
                        slices.push(TableCellSlice {
                            text_start,
                            text_end,
                            hard_break: wline.hard_break,
                            is_filler: false,
                        });
                    } else {
                        spans.push((" ".to_string(), rule));
                        spans.push((" ".repeat(widths[column]), fallback));
                        spans.push((" ".to_string(), rule));
                        spans.push(("│".to_string(), rule));
                        slices.push(TableCellSlice {
                            text_start: col_span.content_start,
                            text_end: col_span.content_start,
                            hard_break: false,
                            is_filler: true,
                        });
                    }
                }
                out.push((
                    RawTableLine { spans, links },
                    TableLineKind::Cells {
                        row_idx,
                        line_in_row,
                        cells: slices,
                    },
                ));
            }
            out
        };

    let mut raw_lines: Vec<RawTableLine> = Vec::new();
    let mut line_kinds: Vec<TableLineKind> = Vec::new();
    let mut logical_rows: Vec<TableLogicalRow> = Vec::with_capacity(1 + body.len());

    raw_lines.push(RawTableLine::border(border("┌", "─", "┬", "┐")));
    line_kinds.push(TableLineKind::Border { nearest_row: 0 });

    let header_first = raw_lines.len();
    for (raw, kind) in row_lines(0, header, style::md_read_body()) {
        raw_lines.push(raw);
        line_kinds.push(kind);
    }
    let header_last = raw_lines.len().saturating_sub(1);
    logical_rows.push(TableLogicalRow {
        first_line: header_first,
        last_line: header_last,
    });

    // 表头之后、以及每一条数据行之后都补一条水平分割线（末尾与下边框合并）。
    // 第一列为空的行视为上一条目的**续行**（对齐 markdown 里「同组多行、首列留空」的写法）：
    // 其上方不画分割线，使同组内容视觉合并为一块。
    raw_lines.push(RawTableLine::border(border("├", "─", "┼", "┤")));
    line_kinds.push(TableLineKind::Border { nearest_row: 0 });

    for index in 0..body.len() {
        let row_idx = index + 1;
        let first_line = raw_lines.len();
        for (raw, kind) in row_lines(row_idx, &body[index], style::md_read_body()) {
            raw_lines.push(raw);
            line_kinds.push(kind);
        }
        let last_line = raw_lines.len().saturating_sub(1);
        logical_rows.push(TableLogicalRow {
            first_line,
            last_line,
        });
        let next_is_continuation = body
            .get(index + 1)
            .is_none_or(|next| is_continuation_row(next));
        if index + 1 < body.len() && !next_is_continuation {
            raw_lines.push(RawTableLine::border(border("├", "─", "┼", "┤")));
            line_kinds.push(TableLineKind::Border {
                nearest_row: row_idx,
            });
        }
    }
    raw_lines.push(RawTableLine::border(border("└", "─", "┴", "┘")));
    line_kinds.push(TableLineKind::Border {
        nearest_row: body.len(),
    });

    let table_meta = Arc::new(TableLayoutMeta {
        total_width,
        columns,
        logical_rows,
        lines: line_kinds,
    });
    for (line_offset, raw) in raw_lines.into_iter().enumerate() {
        lines.push(MdLine::with_table_and_links(
            0,
            raw.spans,
            raw.links,
            TableLineRef {
                table: Arc::clone(&table_meta),
                line_offset,
            },
        ));
    }
}

/// 续行判定：逻辑行第一列为空（首列留空即视为上一条目的续行，不单独画分割线）。
fn is_continuation_row(row: &[String]) -> bool {
    row.first().is_none_or(|cell| cell.trim().is_empty())
}

/// 单元格自然宽度：折叠行内标记后取最宽行（`<br>` 分行）。
fn cell_measure(cell: &str) -> usize {
    let rendered = render_cell_spans(cell, style::md_read_body());
    split_br(&rendered)
        .iter()
        .map(|line| display_width(&spans_text(line)))
        .max()
        .unwrap_or(0)
}

/// 单元格渲染为带样式分段：先折叠行内标记（`**`/`` ` ``/链接等），未显式指定样式处
/// 用 `fallback`（表头与数据行同为正文色）。
fn render_cell_spans(cell: &str, fallback: Style) -> Vec<InlineSpan> {
    if cell.is_empty() {
        return Vec::new();
    }
    inline_spans_with_links(cell)
        .into_iter()
        .map(|mut span| {
            if span.style == style::md_read_body() {
                span.style = fallback;
            }
            span
        })
        .collect()
}

/// 把分段按 `<br>` / `<br/>` / `<br />` 拆成多行（保留各段样式与超链接）。
fn split_br(spans: &[InlineSpan]) -> Vec<Vec<InlineSpan>> {
    let mut lines: Vec<Vec<InlineSpan>> = vec![Vec::new()];
    for span in spans {
        let mut rest = span.text.as_str();
        while let Some(index) = find_br(rest) {
            let head = &rest[..index];
            if !head.is_empty()
                && let Some(last) = lines.last_mut()
            {
                push_inline_span(last, head, span.style, span.link.as_deref());
            }
            lines.push(Vec::new());
            rest = &rest[index + br_len(&rest[index..])..];
        }
        if !rest.is_empty()
            && let Some(last) = lines.last_mut()
        {
            push_inline_span(last, rest, span.style, span.link.as_deref());
        }
    }
    lines
}

/// 找到下一个 `<br>` 变体的起始位置。
fn find_br(value: &str) -> Option<usize> {
    let mut search = 0usize;
    while let Some(offset) = value[search..].find('<') {
        let index = search + offset;
        if br_len(&value[index..]) > 0 {
            return Some(index);
        }
        search = index + 1;
    }
    None
}

/// `<br>` 变体在串首时的字节长度；非 `<br>` 返回 0。
fn br_len(value: &str) -> usize {
    for candidate in ["<br />", "<br/>", "<br>"] {
        if value.starts_with(candidate) {
            return candidate.len();
        }
    }
    0
}

/// 追加分段（与末段同色且同链接则合并）。
fn push_inline_span(line: &mut Vec<InlineSpan>, value: &str, style: Style, link: Option<&str>) {
    if value.is_empty() {
        return;
    }
    if let Some(last) = line.last_mut()
        && last.style == style
        && last.link.as_deref() == link
    {
        last.text.push_str(value);
        return;
    }
    line.push(InlineSpan {
        text: value.to_string(),
        style,
        link: link.map(str::to_string),
    });
}

/// 分段纯文本。
fn spans_text(spans: &[InlineSpan]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

/// 单元格按列宽换行（优先在空白处断行，超长不可断内容按显示列硬切），保留分段样式与超链接，
/// 每物理行按对齐补空格到列宽，并记录每条物理行的前导填充与真实文本宽度。
fn wrap_cell_spans(line: &[InlineSpan], width: usize, align: Align) -> Vec<WrappedCellLine> {
    let width = width.max(1);
    let cells: Vec<(char, Style, Option<&str>)> = line
        .iter()
        .flat_map(|span| {
            let link = span.link.as_deref();
            span.text.chars().map(move |ch| (ch, span.style, link))
        })
        .collect();
    if cells.is_empty() {
        return vec![WrappedCellLine {
            spans: vec![(" ".repeat(width), style::md_read_body())],
            links: Vec::new(),
            pad_before: 0,
            text_width: 0,
            hard_break: false,
        }];
    }
    let mut out: Vec<WrappedCellLine> = Vec::new();
    let mut current: Vec<InlineSpan> = Vec::new();
    let mut col = 0usize;
    // 以「词 + 尾随空白」为切分单位，中英文混排时中文逐字成词。
    let mut segment: Vec<(char, Style, Option<&str>)> = Vec::new();
    let flush_segment = |segment: &mut Vec<(char, Style, Option<&str>)>,
                         current: &mut Vec<InlineSpan>,
                         col: &mut usize,
                         out: &mut Vec<WrappedCellLine>| {
        for (ch, style, link) in segment.drain(..) {
            let cell_w = char_width(ch) as usize;
            if *col + cell_w > width {
                out.push(pad_line(current, width, align));
                current.clear();
                *col = 0;
            }
            push_inline_span(current, &ch.to_string(), style, link);
            *col += cell_w;
        }
    };
    for (ch, style, link) in &cells {
        segment.push((*ch, *style, *link));
        if ch.is_whitespace() {
            flush_segment(&mut segment, &mut current, &mut col, &mut out);
        }
    }
    flush_segment(&mut segment, &mut current, &mut col, &mut out);
    if !current.is_empty() {
        out.push(pad_line(&current, width, align));
    }
    if out.is_empty() {
        out.push(WrappedCellLine {
            spans: vec![(" ".repeat(width), style::md_read_body())],
            links: Vec::new(),
            pad_before: 0,
            text_width: 0,
            hard_break: false,
        });
    }
    out
}

/// 把一条物理行按对齐把剩余空列补成空格分段，并返回真实文本宽度、前导填充列数与链接区间。
fn pad_line(line: &[InlineSpan], width: usize, align: Align) -> WrappedCellLine {
    let len = display_width(&spans_text(line));
    let pad = width.saturating_sub(len);
    let (before, after) = match align {
        Align::Left => (0, pad),
        Align::Right => (pad, 0),
        Align::Center => (pad / 2, pad - pad / 2),
    };
    let mut out = Vec::new();
    let mut links: Vec<MdLinkSpan> = Vec::new();
    let pad_style = style::md_read_body();
    let mut prev_link: Option<&str> = None;
    if before > 0 {
        out.push((" ".repeat(before), pad_style));
    }
    let mut cursor_col = u16::try_from(before).unwrap_or(u16::MAX);
    for span in line {
        let span_cols = u16::try_from(display_width(&span.text)).unwrap_or(u16::MAX);
        let next_col = cursor_col.saturating_add(span_cols);
        if let Some(ref url) = span.link
            && cursor_col < next_col
        {
            if let Some(last) = links.last_mut()
                && last.end_col == cursor_col
                && last.url == *url
            {
                last.end_col = next_col;
            } else {
                links.push(MdLinkSpan {
                    start_col: cursor_col,
                    end_col: next_col,
                    url: url.clone(),
                });
            }
        }
        cursor_col = next_col;
        if let Some(last) = out.last_mut()
            && last.1 == span.style
            && prev_link == span.link.as_deref()
        {
            last.0.push_str(&span.text);
        } else {
            out.push((span.text.clone(), span.style));
        }
        prev_link = span.link.as_deref();
    }
    if after > 0 {
        if let Some(last) = out.last_mut()
            && last.1 == pad_style
            && prev_link.is_none()
        {
            last.0.push_str(&" ".repeat(after));
        } else {
            out.push((" ".repeat(after), pad_style));
        }
    }
    if out.is_empty() {
        out.push((" ".repeat(width), pad_style));
    }
    WrappedCellLine {
        spans: out,
        links,
        pad_before: u16::try_from(before).unwrap_or(u16::MAX),
        text_width: u16::try_from(len).unwrap_or(u16::MAX),
        hard_break: false,
    }
}
