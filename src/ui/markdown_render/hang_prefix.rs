//! 行首树形分支与箭头前缀悬挂缩进解析与构造。
//!
//! 识别普通段落、列表续行与拆壳流图中的行首树形分支（`├─>`、`└─>`、`├─`、`└─` 及任意多 `─` 变体，
//! 允许前导空格与多层 `│  ` 竖干）和箭头前缀（`-> `、`→ `），生成等宽续行前缀：
//! `├` 与外层 `│` 映射为 `'│'`，其余符号与空白映射为空格；全空白时省略 `cont_prefix`，
//! 由软折行引擎直接用 `hang` 列宽做空白悬挂缩进。

use ratatui::style::Style;

use super::{MdLine, display_width, marker_spans_and_links};

/// 识别行首树形分支 / 箭头前缀的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TreeHangPrefix<'a> {
    /// 首行前缀原文切片（如 `"  ├─> "`、`"  │ └─ "`、`"-> "`）。
    pub(super) raw_prefix: &'a str,
    /// 前缀后的正文切片（非空；调用方按场景走 Markdown 行内渲染或纯文本）。
    pub(super) body: &'a str,
    /// 软折续行在 `line.indent` 之后绘制的等宽续干串（如 `"  │   "`、`"  │     "`）。
    /// 当全部为空格时为 `None`（直接由 `hang` 完成纯空白缩进，避免多余空白 span）。
    pub(super) cont_prefix: Option<String>,
    /// `raw_prefix` 的显示列宽（= 悬挂缩进 `hang`）。
    pub(super) hang_width: u16,
}

/// 判断一行（忽略前导空白）是否以树形分支或箭头前缀起头（用于列表内流图续行缩进识别）。
pub(super) fn starts_with_tree_or_arrow(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    trimmed.starts_with("-> ")
        || trimmed.starts_with("→ ")
        || parse_tree_hang_prefix(line).is_some()
}

/// 解析行首树形分支（`├─>` / `└─>` / `├─` / `└─` 及多 `─` 变体，可带前导空白与多层 `│ ` 竖干）
/// 或箭头前缀（`-> ` / `→ `）。
///
/// 保护规则：
/// - 剩余正文必须非空（排除孤立连接线如 `"  ├─>"`）；
/// - 排除横向多列并行分支（正文含 `'├'`/`'└'`/`'┌'`/`'┐'`/`'┘'`）；
/// - 续行前缀仅在包含 `'│'` 时返回 `Some(cont)`，纯空白返回 `None`。
pub(super) fn parse_tree_hang_prefix(line: &str) -> Option<TreeHangPrefix<'_>> {
    let mut cursor = 0usize;
    let mut cont = String::new();
    let mut has_bar = false;

    // 1. 消费前导空格与任意层 `│` + 至少 1 个空格的外层竖干。
    cursor = consume_spaces(line, cursor, &mut cont);
    loop {
        let rest = &line[cursor..];
        let Some(after_bar) = rest.strip_prefix('│') else {
            break;
        };
        let spaces = leading_spaces(after_bar);
        if spaces == 0 {
            break;
        }
        cont.push('│');
        push_spaces(&mut cont, spaces);
        has_bar = true;
        cursor += '│'.len_utf8() + spaces;
    }

    // 2. 匹配核心分支或箭头标记（必选其一），后跟至少 1 个空格。
    let rest = &line[cursor..];
    if let Some(after_branch) = rest.strip_prefix('├').or_else(|| rest.strip_prefix('└')) {
        let is_tee = rest.starts_with('├');
        let dashes = after_branch.chars().take_while(|&ch| ch == '─').count();
        if dashes == 0 {
            return None;
        }
        let dash_bytes = dashes * '─'.len_utf8();
        let after_dashes = &after_branch[dash_bytes..];
        let has_gt = after_dashes.starts_with('>');
        let after_marker = if has_gt {
            &after_dashes['>'.len_utf8()..]
        } else {
            after_dashes
        };
        let spaces = leading_spaces(after_marker);
        if spaces == 0 {
            return None;
        }
        let marker_bytes =
            (if is_tee { '├' } else { '└' }).len_utf8() + dash_bytes + usize::from(has_gt) + spaces;
        if is_tee {
            cont.push('│');
            has_bar = true;
        } else {
            cont.push(' ');
        }
        push_spaces(&mut cont, dashes + usize::from(has_gt) + spaces);
        cursor += marker_bytes;
    } else if let Some(after_arrow) = rest.strip_prefix("->") {
        let spaces = leading_spaces(after_arrow);
        if spaces == 0 {
            return None;
        }
        push_spaces(&mut cont, 2 + spaces);
        cursor += 2 + spaces;
    } else if let Some(after_arrow) = rest.strip_prefix('→') {
        let spaces = leading_spaces(after_arrow);
        if spaces == 0 {
            return None;
        }
        push_spaces(&mut cont, 1 + spaces);
        cursor += '→'.len_utf8() + spaces;
    } else {
        return None;
    }

    // 3. 校验正文非空，且排除横向多列并行分支。
    let raw_prefix = &line[..cursor];
    let body = &line[cursor..];
    if body.trim().is_empty() || contains_parallel_box_symbol(body) {
        return None;
    }

    let hang_width = u16::try_from(display_width(raw_prefix)).unwrap_or(u16::MAX);
    Some(TreeHangPrefix {
        raw_prefix,
        body,
        cont_prefix: has_bar.then_some(cont),
        hang_width,
    })
}

/// 渲染命中树形/箭头前缀的普通段落或列表续行：正文继续走 Markdown 行内折叠与链接追踪。
pub(super) fn render_markdown_line(
    indent: u16,
    prefix: &TreeHangPrefix<'_>,
    prefix_style: Style,
) -> MdLine {
    let (spans, links) = marker_spans_and_links(prefix.raw_prefix, prefix_style, prefix.body, None);
    let cont_prefix = prefix.cont_prefix.clone().map(|text| (text, prefix_style));
    MdLine::hanging_with_prefix(indent, prefix.hang_width, cont_prefix, spans, links)
}

/// 渲染拆壳纯文本流图中的单行：命中前缀时附加悬挂缩进与续干，不做 Markdown 行内折叠。
pub(super) fn build_plain_line(line: &str, text_style: Style) -> MdLine {
    if let Some(prefix) = parse_tree_hang_prefix(line) {
        let cont_prefix = prefix.cont_prefix.map(|text| (text, text_style));
        return MdLine::hanging_with_prefix(
            0,
            prefix.hang_width,
            cont_prefix,
            vec![(line.to_string(), text_style)],
            Vec::new(),
        );
    }
    MdLine::plain(0, line, text_style)
}

fn leading_spaces(s: &str) -> usize {
    s.bytes().take_while(|&b| b == b' ').count()
}

fn consume_spaces(line: &str, cursor: usize, cont: &mut String) -> usize {
    let spaces = leading_spaces(&line[cursor..]);
    push_spaces(cont, spaces);
    cursor + spaces
}

fn push_spaces(out: &mut String, count: usize) {
    for _ in 0..count {
        out.push(' ');
    }
}

fn contains_parallel_box_symbol(body: &str) -> bool {
    body.chars()
        .any(|ch| matches!(ch, '├' | '└' | '┌' | '┐' | '┘'))
}

#[cfg(test)]
mod tests;
