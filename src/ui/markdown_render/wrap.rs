//! Markdown 渲染行的软换行、显示宽度与缓存字节估算。

use super::{CodeLineKind, MdLine, code_block, inline};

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
        Some(CodeLineKind::TopBorder | CodeLineKind::Header { .. })
    ) {
        out.push(line.clone());
        return;
    }
    if line.code == Some(CodeLineKind::Body) {
        // 宽度 1：只能显示左栏，禁止按字符拆成大量 `▎` 行。
        if width <= 1 {
            out.push(MdLine {
                indent: 0,
                hang: 0,
                spans: code_block::prepend_body_bar(Vec::new(), width),
                links: Vec::new(),
                table: None,
                code: Some(CodeLineKind::Body),
            });
            return;
        }
        // 扣掉左侧 `▎` 的 1 列。
        let body_width = width.saturating_sub(1).max(1);
        let start_len = out.len();
        wrap_md_line_inner(line, body_width, out);
        for wrapped in &mut out[start_len..] {
            let spans = std::mem::take(&mut wrapped.spans);
            wrapped.spans = code_block::prepend_body_bar(spans, width);
            wrapped.code = Some(CodeLineKind::Body);
        }
        return;
    }
    wrap_md_line_inner(line, width, out);
}

fn wrap_md_line_inner(line: &MdLine, width: usize, out: &mut Vec<MdLine>) {
    let first_indent = usize::from(line.indent);
    let hang = usize::from(line.hang);
    let cont_indent = first_indent.saturating_add(hang);
    let cells = inline::cell_links_for_line(&line.spans, &line.links);
    if cells.is_empty() {
        // 代码块里的空行也是内容：软换行不能把它吞掉（否则代码上下文断开）。
        out.push(MdLine::spans(line.indent, Vec::new()));
        return;
    }
    let mut index = 0usize;
    let mut first = true;
    while index < cells.len() {
        // 首行含标记（`• ` / `1. ` / `> `），续行用悬挂缩进对齐正文起始列。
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
        if end < cells.len() {
            for probe in (index..end).rev() {
                if cells[probe].0.is_whitespace() {
                    break_at = probe + 1;
                    break;
                }
            }
        }
        // 首行不能断在标记内部（否则出现 `•` 独占一行的孤儿标记）：
        // 断点没越过标记宽度时改为按列硬切。
        if first && break_at <= index.saturating_add(hang) {
            break_at = end;
        }
        let (spans, links) = inline::slice_spans_and_links(&cells[index..break_at]);
        let indent_u16 = u16::try_from(indent).unwrap_or(u16::MAX);
        if first
            && break_at == cells.len()
            && let Some(ref table) = line.table
        {
            out.push(MdLine::with_table_and_links(
                indent_u16,
                spans,
                links,
                table.clone(),
            ));
        } else {
            out.push(MdLine::spans_with_links(indent_u16, spans, links));
        }
        index = break_at;
        first = false;
        // 跳过下一物理行的行首空白。
        while index < cells.len() && cells[index].0 == ' ' {
            index += 1;
        }
    }
}

/// 单个字符的显示宽度。
pub(super) fn char_width(symbol: char) -> u16 {
    use unicode_width::UnicodeWidthChar;
    symbol.width().unwrap_or(1).min(2) as u16
}
