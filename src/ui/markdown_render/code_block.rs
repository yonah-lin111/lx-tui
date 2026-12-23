//! 面向阅读的 Markdown 代码块边框装饰、头部复制按钮布局与源码提取。
//!
//! - 顶部独立一行铺满下 1/4 块 `▂`（[`text::CODE_BLOCK_TOP_BORDER`]），样式 [`style::md_read_rule`]；
//! - 下一行左侧由 `▎` 边栏闭合，右侧显示右对齐的 `<lang> [❐]`（语言紧邻复制按钮左侧，按钮贴右缘无尾随空白，无边框）；
//! - 代码正文每个视觉行（含软换行续行）首列绘制 `▎`（[`text::CODE_BLOCK_BAR`]）；制表符按 4 列展开、控制字符替换为空格。

use std::borrow::Cow;

use ratatui::style::Style;
use unicode_width::UnicodeWidthChar;

use crate::ui::{style, text};

use super::{MdLine, PrevBlock, display_width, highlight, is_indented_code, list_item};

/// 无语言标记或 4 空格缩进代码块的默认语言标签。
pub const DEFAULT_CODE_LANG: &str = "text";

/// 代码块单条渲染行的角色（仅在助手正文启用代码块边框装饰时附着于 [`MdLine`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLineKind {
    /// 顶部边框行（整行铺满 `▂`）。
    TopBorder,
    /// 顶部边框下一行的头部：左侧 `▎` 与顶边闭合，右侧右对齐 `<lang> [❐]`，无边框。
    Header {
        /// 当前 Markdown 文本块内的代码块序号（0-based，与 [`extract_code_block`] 一致）。
        block_index: usize,
        /// 复制按钮在代码块行内的列区间 `[start_col, end_col)`（相对 `MdLine` 起点）。
        button_cols: (u16, u16),
    },
    /// 代码块正文行（含软换行续行），首列固定为 `▎` 左栏。
    Body,
}

/// 构造代码块顶部边框行（铺满整行 `▂`）。
pub(super) fn top_border_line(width: Option<usize>) -> MdLine {
    let cols = width.unwrap_or(40).max(1);
    MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans: vec![(
            text::CODE_BLOCK_TOP_BORDER.repeat(cols),
            style::md_read_rule(),
        )],
        links: Vec::new(),
        table: None,
        code: Some(CodeLineKind::TopBorder),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    }
}

/// 构造代码块头部：`▎ ... <lang> [❐]`（无边框；语言右对齐紧贴复制按钮左侧，按钮贴右缘无尾随空白）。
///
/// 左栏 `▎` 与顶边闭合；语言与左栏之间至少保留 1 列空白，语言与复制按钮之间固定 1 列空白，
/// 复制按钮贴右缘（右侧无空白）；语言名超出可用宽度时以 `…` 截断；极窄宽度下优先保证左栏与按钮不越界。
pub(super) fn header_line(lang: &str, block_index: usize, width: Option<usize>) -> MdLine {
    let cols = width.unwrap_or(40).max(1);
    let label = normalize_lang_label(lang);
    let btn = text::TEMPLATE_BUTTON_COPY;
    let btn_w = display_width(btn);
    let bar_w = 1;
    let left_pad = 1;
    let lang_gap = 1;
    let rule = style::md_read_rule();

    // 极窄兜底：左栏 `▎` + 裁剪后的按钮片段，保证总宽不超过 `cols`。
    if cols < bar_w + btn_w {
        let btn_display = clip_width(btn, cols.saturating_sub(bar_w));
        let clipped_w = display_width(&btn_display);
        let btn_start = bar_w;
        let mut spans = vec![(text::CODE_BLOCK_BAR.to_string(), rule)];
        if !btn_display.is_empty() {
            spans.push((btn_display, style::template_button()));
        }
        return MdLine {
            indent: 0,
            hang: 0,
            cont_prefix: None,
            spans,
            links: Vec::new(),
            table: None,
            code: Some(CodeLineKind::Header {
                block_index,
                button_cols: (
                    u16::try_from(btn_start).unwrap_or(u16::MAX),
                    u16::try_from(btn_start + clipped_w).unwrap_or(u16::MAX),
                ),
            }),
            hang_pad: 0,
            soft_wrap: super::SoftWrapJoin::None,
        };
    }

    // 含语言时的固定开销：左栏 + 左栏后至少 1 列空白 + 语言与按钮间 1 列空白 + 按钮（贴右缘，无右空白）。
    let fixed_with_lang = bar_w + left_pad + lang_gap + btn_w;
    let lang_budget = cols.saturating_sub(fixed_with_lang);
    let lang_display = truncate_with_ellipsis(&label, lang_budget);
    let lang_w = display_width(&lang_display);
    let gap = if lang_display.is_empty() { 0 } else { lang_gap };
    let fill = cols.saturating_sub(bar_w + lang_w + gap + btn_w);
    let btn_start = cols.saturating_sub(btn_w);
    let btn_end = cols;

    let mut spans = Vec::with_capacity(5);
    spans.push((text::CODE_BLOCK_BAR.to_string(), rule));
    if fill > 0 {
        spans.push((" ".repeat(fill), style::md_read_body()));
    }
    if !lang_display.is_empty() {
        spans.push((lang_display, style::muted()));
        spans.push((" ".to_string(), style::md_read_body()));
    }
    spans.push((btn.to_string(), style::template_button()));

    let button_cols = (
        u16::try_from(btn_start).unwrap_or(u16::MAX),
        u16::try_from(btn_end).unwrap_or(u16::MAX),
    );
    MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans,
        links: Vec::new(),
        table: None,
        code: Some(CodeLineKind::Header {
            block_index,
            button_cols,
        }),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    }
}

/// 渲染代码块中的单行代码正文（`code_chrome = true` 时标记为 [`CodeLineKind::Body`]，
/// 由 `wrap_md_line` 折行时在每个视觉行首列统一前置 `▎`）。
pub(super) fn render_code_line(
    line: &str,
    lang: Option<&str>,
    code_chrome: bool,
    lines: &mut Vec<MdLine>,
) {
    // 代码里常见制表符与 CRLF：先展开/净化，再交给高亮器。
    let sanitized = sanitize_code_line(line);
    let spans = highlight::highlight_line(lang, &sanitized);
    lines.push(MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans,
        links: Vec::new(),
        table: None,
        code: code_chrome.then_some(CodeLineKind::Body),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    });
}

/// 代码块制表符宽度（按列对齐）。
const TAB_WIDTH: usize = 4;

/// 把代码行中不能直接落格的字符转换为可见文本：`\t` 按 4 列制表位展开，
/// 其余控制字符（`\r`、`\x1b` 等）替换为空格，避免 ratatui 的 cell_width panic。
pub(super) fn sanitize_code_line(line: &str) -> Cow<'_, str> {
    if !line
        .chars()
        .any(|ch| ch == '\t' || ch.is_control() || ch.width().unwrap_or(0) == 0)
    {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len().saturating_add(TAB_WIDTH));
    let mut col = 0usize;
    for ch in line.chars() {
        match ch {
            '\t' => {
                let pad = TAB_WIDTH - col % TAB_WIDTH;
                for _ in 0..pad {
                    out.push(' ');
                }
                col = col.saturating_add(pad);
            }
            ch if ch.is_control() => {
                out.push(' ');
                col = col.saturating_add(1);
            }
            ch if ch.width().unwrap_or(0) == 0 => {}
            ch => {
                out.push(ch);
                col = col.saturating_add(ch.width().unwrap_or(0));
            }
        }
    }
    Cow::Owned(out)
}

/// 为折行后的单个代码块正文视觉行前置左侧栏 `▎`，并裁剪到 `width` 列内。
pub(super) fn prepend_body_bar(
    mut spans: Vec<(String, Style)>,
    width: usize,
) -> Vec<(String, Style)> {
    if width == 0 {
        return spans;
    }
    let max_body = width.saturating_sub(1);
    let mut out = Vec::with_capacity(spans.len() + 1);
    out.push((text::CODE_BLOCK_BAR.to_string(), style::md_read_rule()));
    let mut used = 0usize;
    'spans: for (value, span_style) in spans.drain(..) {
        let mut kept = String::new();
        for ch in value.chars() {
            let cell = ch.width().unwrap_or(0);
            if used.saturating_add(cell) > max_body {
                break 'spans;
            }
            kept.push(ch);
            used = used.saturating_add(cell);
        }
        if !kept.is_empty() {
            out.push((kept, span_style));
        }
        if used >= max_body {
            break;
        }
    }
    out
}

/// 规范化语言名：空白或未指定时回退为 `"text"`；控制字符（含 `\t`）替换为空格，
/// 零宽/组合字符直接丢弃，保证 `display_width` 与网格实际落格宽度一致。
pub(super) fn normalize_lang_label(lang: &str) -> Cow<'_, str> {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return Cow::Borrowed(DEFAULT_CODE_LANG);
    }
    let needs_sanitize = trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.width().unwrap_or(0) == 0);
    if !needs_sanitize {
        return Cow::Borrowed(trimmed);
    }
    let cleaned: String = trimmed
        .chars()
        .filter_map(|ch| {
            if ch.is_control() {
                Some(' ')
            } else if ch.width().unwrap_or(0) == 0 {
                None
            } else {
                Some(ch)
            }
        })
        .collect();
    let final_trimmed = cleaned.trim();
    if final_trimmed.is_empty() {
        Cow::Borrowed(DEFAULT_CODE_LANG)
    } else if final_trimmed.len() == cleaned.len() {
        Cow::Owned(cleaned)
    } else {
        Cow::Owned(final_trimmed.to_string())
    }
}

fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let budget = max_width - 1;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0).min(2);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn clip_width(text: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0).min(2);
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

/// CommonMark §4.4：缩进代码块不得在无空行间隔的情况下直接打断段落（`Paragraph`）。
pub(super) fn can_start_indented_code(prev_block: Option<PrevBlock>, saw_blank_line: bool) -> bool {
    saw_blank_line || !matches!(prev_block, Some(PrevBlock::Paragraph { .. }))
}

/// 收集复制用的原始代码行：去掉行尾 `\r`，避免 CRLF 源把 `\r` 带进剪贴板。
fn push_code_line<'a>(lines: &mut Vec<&'a str>, line: &'a str) {
    lines.push(line.strip_suffix('\r').unwrap_or(line));
}

/// 缩进代码块单行：去 4 空格缩进，再去行尾 `\r`。
fn strip_indent_and_cr(line: &str) -> &str {
    let body = line.strip_prefix("    ").unwrap_or(line);
    body.strip_suffix('\r').unwrap_or(body)
}

/// 缩进代码块：收集连续 4 空格缩进行。
pub(super) fn indented_code(
    source: &[&str],
    start: usize,
    width: Option<usize>,
    block_index: usize,
    code_chrome: bool,
    min_indent: usize,
    lines: &mut Vec<MdLine>,
) -> usize {
    let mut index = start;
    let mut body = Vec::new();
    while index < source.len()
        && (is_indented_code(source[index], min_indent) || source[index].trim().is_empty())
    {
        if source[index].trim().is_empty() {
            // 段内空行保留，但行尾空行不追加。
            if index + 1 < source.len() && is_indented_code(source[index + 1], min_indent) {
                body.push("");
                index += 1;
                continue;
            }
            break;
        }
        // 去掉 4 空格缩进。
        body.push(source[index].strip_prefix("    ").unwrap_or(source[index]));
        index += 1;
    }
    if code_chrome {
        lines.push(top_border_line(width));
        lines.push(header_line("", block_index, width));
    }
    for line in &body {
        render_code_line(line, None, code_chrome, lines);
    }
    index
}

/// 按与 [`super::render_blocks_stateful`] 相同的块扫描顺序，提取第 `target_index` 个
/// 代码块（围栏或 4 空格缩进代码块）的原始未折行代码正文；与当前解析器口径一致，
/// 反引号围栏按 opener 长度闭合，不额外支持 `~~~` 围栏。
///
/// 未闭合的流式围栏代码块返回当前已生成的全部代码行。
pub fn extract_code_block(source: &str, target_index: usize) -> Option<String> {
    let source_lines = super::split_source_lines(source);
    let mut index = 0;
    let mut open_fence = false;
    let mut open_ticks = 0usize;
    let mut current_block = 0usize;
    let mut fence_lines: Vec<&str> = Vec::new();
    let mut list_state = super::ParserState::default();

    while index < source_lines.len() {
        let line = source_lines[index];
        if open_fence {
            if super::fence_ticks(line).is_some_and(|ticks| ticks >= open_ticks) {
                if current_block == target_index {
                    return Some(fence_lines.join("\n"));
                }
                fence_lines.clear();
                open_fence = false;
                open_ticks = 0;
                list_state.prev_block = Some(super::PrevBlock::CodeBlock);
                list_state.saw_blank_line = false;
                current_block += 1;
                index += 1;
                continue;
            }
            if current_block == target_index {
                push_code_line(&mut fence_lines, line);
            }
            index += 1;
            continue;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            if list_state.prev_block.is_some() {
                list_state.saw_blank_line = true;
            }
            index += 1;
            continue;
        }
        let item = list_item(line);
        super::update_list_context(&mut list_state, item.as_ref(), line);
        let min_indent = super::list_code_min_indent(&list_state);
        if let Some(ticks) = super::fence_ticks(line) {
            let lang = line.trim().trim_start_matches('`').trim();
            if let Some(unwrapped) =
                super::diagram::try_unwrap_fenced_diagram(&source_lines, index, ticks, lang)
            {
                super::clear_list_context(&mut list_state);
                list_state.prev_block = Some(super::PrevBlock::Diagram);
                list_state.saw_blank_line = false;
                index = unwrapped.next_index;
                continue;
            }
            list_state.prev_block = Some(super::PrevBlock::CodeBlock);
            list_state.saw_blank_line = false;
            open_fence = true;
            open_ticks = ticks;
            fence_lines.clear();
            index += 1;
            continue;
        }
        if let Some(item) = item {
            let depth = super::list_depth(&mut list_state.list_indents, item.indent());
            list_state.prev_block = Some(super::PrevBlock::ListItem {
                depth,
                kind: item.kind(),
            });
            list_state.saw_blank_line = false;
            index += 1;
            continue;
        }
        if can_start_indented_code(list_state.prev_block, list_state.saw_blank_line)
            && is_indented_code(line, min_indent)
        {
            list_state.prev_block = Some(super::PrevBlock::CodeBlock);
            list_state.saw_blank_line = false;
            let mut body = Vec::new();
            while index < source_lines.len()
                && (is_indented_code(source_lines[index], min_indent)
                    || source_lines[index].trim().is_empty())
            {
                if source_lines[index].trim().is_empty() {
                    if index + 1 < source_lines.len()
                        && is_indented_code(source_lines[index + 1], min_indent)
                    {
                        body.push("");
                        index += 1;
                        continue;
                    }
                    break;
                }
                body.push(strip_indent_and_cr(source_lines[index]));
                index += 1;
            }
            if current_block == target_index {
                return Some(body.join("\n"));
            }
            current_block += 1;
            continue;
        }
        if super::heading(trimmed).is_some() {
            super::clear_list_context(&mut list_state);
            list_state.prev_block = Some(super::PrevBlock::Heading);
            list_state.saw_blank_line = false;
            index += 1;
            continue;
        }
        if super::is_rule(trimmed) {
            super::clear_list_context(&mut list_state);
            list_state.prev_block = Some(super::PrevBlock::Rule);
            list_state.saw_blank_line = false;
            index += 1;
            continue;
        }
        if trimmed.trim_start().starts_with('|') {
            super::clear_list_context(&mut list_state);
            list_state.prev_block = Some(super::PrevBlock::Table);
            list_state.saw_blank_line = false;
            while index < source_lines.len() && source_lines[index].trim_start().starts_with('|') {
                index += 1;
            }
            continue;
        }
        if trimmed.trim_start().starts_with('>') {
            super::clear_list_context(&mut list_state);
            list_state.prev_block = Some(super::PrevBlock::Quote);
            list_state.saw_blank_line = false;
            index += 1;
            continue;
        }
        if super::diagram::starts_box_frame_block(&source_lines, index) {
            let box_end = super::diagram::collect_box_frame_block(&source_lines, index);
            if box_end.saturating_sub(index) >= 2 {
                super::clear_list_context(&mut list_state);
                list_state.prev_block = Some(super::PrevBlock::Diagram);
                list_state.saw_blank_line = false;
                index = box_end;
                continue;
            }
        }
        list_state.prev_block = Some(super::PrevBlock::Paragraph {
            in_list: !list_state.list_indents.is_empty(),
            depth: list_state.list_indents.len().saturating_sub(1),
            loose: false,
        });
        list_state.saw_blank_line = false;
        index += 1;
    }

    if open_fence && current_block == target_index {
        return Some(fence_lines.join("\n"));
    }
    None
}

#[cfg(test)]
mod tests;
