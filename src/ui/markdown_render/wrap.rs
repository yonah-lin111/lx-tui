//! Markdown 渲染行的软换行、显示宽度与缓存字节估算。

use super::{CodeLineKind, MdLine, SoftWrapJoin, code_block, inline};

/// 悬挂缩进续行要求保留的最少正文列宽；低于该值时放弃额外悬挂缩进以防 1 列竖排。
const MIN_HANG_BODY_WIDTH: usize = 4;

/// 字符串的显示宽度（按字符宽度求和）。
pub fn display_width(value: &str) -> usize {
    value.chars().map(|ch| char_width(ch) as usize).sum()
}

/// 渲染行的近似字节数（二级缓存 LRU 记账用）。
pub(crate) fn md_bytes(lines: &[MdLine]) -> usize {
    lines
        .iter()
        .map(|line| {
            std::mem::size_of::<MdLine>()
                + line.cont_prefix.as_ref().map_or(0, |(text, _)| text.len())
                + line
                    .spans
                    .iter()
                    .map(|(text, _)| text.len() + 24)
                    .sum::<usize>()
        })
        .sum()
}

/// 把一条渲染行按可用宽度软换行（保留缩进；续行缩进到内容起始列）。
///
/// 优先在空白/汉字边界断行（对齐 opencode/主流 agent 的 word wrap），
/// 单个超宽字符单独成行；供表格外的段落/列表/引用/代码使用。
pub(super) fn wrap_md_line(line: &MdLine, width: usize, out: &mut Vec<MdLine>) {
    if matches!(
        line.code,
        Some(
            CodeLineKind::TopBorder
                | CodeLineKind::Header { .. }
                | CodeLineKind::Divider
                | CodeLineKind::BottomBorder
        )
    ) {
        out.push(line.clone());
        return;
    }
    if matches!(line.code, Some(CodeLineKind::Body { .. })) {
        let (left_c, right_c) = code_block::body_chrome_widths(width);
        let body_width = width.saturating_sub(left_c + right_c);
        // 宽度过窄（无法容纳正文内容列）：每逻辑行仅画 1 行边框，禁止按字符拆成大量空框行。
        if body_width == 0 {
            let (spans, content_min_col, content_max_col) =
                code_block::frame_body_line(Vec::new(), width);
            out.push(MdLine {
                indent: 0,
                hang: 0,
                cont_prefix: None,
                spans,
                links: Vec::new(),
                table: None,
                code: Some(CodeLineKind::Body {
                    content_min_col,
                    content_max_col,
                }),
                hang_pad: 0,
                soft_wrap: SoftWrapJoin::None,
            });
            return;
        }
        let start_len = out.len();
        wrap_md_line_inner(line, body_width, out);
        for wrapped in &mut out[start_len..] {
            let spans = std::mem::take(&mut wrapped.spans);
            let (framed, content_min_col, content_max_col) =
                code_block::frame_body_line(spans, width);
            wrapped.spans = framed;
            wrapped.code = Some(CodeLineKind::Body {
                content_min_col,
                content_max_col,
            });
            // 代码块保留自身缩进与原始换行，不参与软换行合并。
            wrapped.hang_pad = 0;
            wrapped.soft_wrap = SoftWrapJoin::None;
        }
        return;
    }
    wrap_md_line_inner(line, width, out);
}

fn wrap_md_line_inner(line: &MdLine, width: usize, out: &mut Vec<MdLine>) {
    let first_indent = usize::from(line.indent);
    let hang = usize::from(line.hang);
    let can_hang = first_indent
        .saturating_add(hang)
        .saturating_add(MIN_HANG_BODY_WIDTH)
        <= width;
    let effective_hang = if can_hang { hang } else { 0 };
    let active_cont_prefix = if effective_hang > 0 {
        line.cont_prefix.as_ref()
    } else {
        None
    };
    let cont_indent = first_indent.saturating_add(effective_hang);
    let cells = inline::cell_links_for_line(&line.spans, &line.links);
    if cells.is_empty() {
        // 代码块里的空行也是内容：软换行不能把它吞掉（否则代码上下文断开）。
        out.push(MdLine::spans(line.indent, Vec::new()));
        return;
    }
    let mut index = 0usize;
    let mut first = true;
    let mut next_soft_wrap = SoftWrapJoin::None;
    while index < cells.len() {
        // 首行含标记（`• ` / `1. ` / `> ` / 树形分支），续行用悬挂缩进对齐正文起始列。
        let indent = if first { first_indent } else { cont_indent };
        let avail = width.saturating_sub(indent).max(1);
        // 适应 `avail` 列的最大结束下标。
        let mut col = 0usize;
        let mut end = index;
        while end < cells.len() {
            let cell = char_width(cells[end].0) as usize;
            if col + cell > avail {
                break;
            }
            col += cell;
            end += 1;
        }
        if end == index {
            end = index + 1; // 单字符超宽：单独成行。
        }
        // 未到行尾时，回退到最近一个空白之后断行（词优先）。
        let mut break_at = end;
        let mut broke_on_ws = false;
        if end < cells.len() {
            for probe in (index..end).rev() {
                if cells[probe].0.is_whitespace() {
                    break_at = probe + 1;
                    broke_on_ws = true;
                    break;
                }
            }
        }
        // 首行不能断在标记内部（否则出现 `•` 独占一行的孤儿标记）：
        // 断点没越过标记宽度时改为按列硬切。
        if first && hang > 0 && break_at <= index.saturating_add(hang) {
            break_at = end;
            broke_on_ws = false;
        }
        let (mut spans, mut links) = inline::slice_spans_and_links(&cells[index..break_at]);
        let out_indent = if !first && let Some((prefix_text, prefix_style)) = active_cont_prefix {
            let prefix_cols = u16::try_from(effective_hang).unwrap_or(u16::MAX);
            for link in &mut links {
                link.start_col = link.start_col.saturating_add(prefix_cols);
                link.end_col = link.end_col.saturating_add(prefix_cols);
            }
            if spans.first().is_some_and(|(_, s)| *s == *prefix_style) {
                spans[0].0.insert_str(0, prefix_text);
            } else {
                spans.insert(0, (prefix_text.clone(), *prefix_style));
            }
            u16::try_from(first_indent).unwrap_or(u16::MAX)
        } else {
            u16::try_from(indent).unwrap_or(u16::MAX)
        };
        let hang_pad = if first {
            0
        } else {
            u16::try_from(cont_indent).unwrap_or(u16::MAX)
        };
        let mut built = if first
            && break_at == cells.len()
            && let Some(ref table) = line.table
        {
            MdLine::with_table_and_links(out_indent, spans, links, table.clone())
        } else {
            MdLine::spans_with_links(out_indent, spans, links)
        };
        built.hang_pad = hang_pad;
        built.soft_wrap = next_soft_wrap;
        out.push(built);
        let ended_with_ws =
            broke_on_ws || (break_at > index && cells[break_at - 1].0.is_whitespace());
        index = break_at;
        first = false;
        // 跳过下一物理行的行首空白。
        let mut skipped_ws = false;
        while index < cells.len() && cells[index].0 == ' ' {
            index += 1;
            skipped_ws = true;
        }
        next_soft_wrap = if ended_with_ws || skipped_ws {
            SoftWrapJoin::Space
        } else {
            SoftWrapJoin::Direct
        };
    }
}

/// 单个字符的显示宽度。
pub(super) fn char_width(symbol: char) -> u16 {
    use unicode_width::UnicodeWidthChar;
    symbol.width().unwrap_or(1).min(2) as u16
}
