//! 面向阅读的 Markdown 代码块完整细边框装饰、头部布局与源码提取。
//!
//! - 顶边框：`┌───...───┐`（样式 [`style::md_read_rule`]）；
//! - 头部行：`│ <lang> ... [c] │`（语言最左、复制按钮最右、左右 1 列内边距）；
//! - 分割线：`├───...───┤`（头部与正文之间细边框）；
//! - 正文行：`│ <code...> │`（每个视觉行左右边框 + 1 列内边距，右对齐补齐空格）；
//! - 底边框：`└───...───┘`（闭合围栏、缩进块末尾及流式未闭合尾部均闭合）。

use std::borrow::Cow;

use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthChar;

use crate::ui::{style, text};

use super::{MdLine, PrevBlock, display_width, highlight, is_indented_code, list_item};

/// 无语言标记或 4 空格缩进代码块的默认语言标签。
pub const DEFAULT_CODE_LANG: &str = "text";

/// 代码块单条渲染行的角色（仅在助手正文启用代码块边框装饰时附着于 [`MdLine`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeLineKind {
    /// 顶部边框行（`┌───...───┐`）。
    TopBorder,
    /// 代码块头部行（`│ <lang> ... [c] │`）。
    Header {
        /// 当前 Markdown 文本块内的代码块序号（0-based，与 [`extract_code_block`] 一致）。
        block_index: usize,
        /// 规范化后的语言标签（缺省 `"text"`），供快照与顶部吸附栏复用。
        lang: String,
        /// 复制按钮在代码块行内的列区间 `[start_col, end_col)`（相对 `MdLine` 起点）。
        button_cols: (u16, u16),
    },
    /// 头部下方的细分割线（`├───...───┤`）。
    Divider,
    /// 代码块正文行（含软换行续行），左右由 `│` 包裹。
    Body {
        /// 可选正文相对 `MdLine` 起点的起始列（跳过左框及左内边距）。
        content_min_col: u16,
        /// 可选正文相对 `MdLine` 起点的结束列（不含右内边距及右框）。
        content_max_col: u16,
    },
    /// 底部边框行（`└───...───┘`）。
    BottomBorder,
}

/// 单行代码块头部布局结果（正文头部行与顶部吸附栏共用单一真源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodeHeaderLayout {
    pub(crate) spans: Vec<(String, Style)>,
    /// 复制按钮相对代码块起点的列区间 `[start, end)`。
    pub(crate) button_cols: (u16, u16),
}

/// 根据内容总宽 `cols` 计算正文行左右装饰列宽 `(left_chrome, right_chrome)`：
/// - `cols >= 6`: `│ ` (2) + ` │` (2)
/// - `4..=5`:     `│` (1) + `│` (1)
/// - `2..=3`:     `│` (1) + 0
/// - `<= 1`:      `1` + `0`
pub(crate) fn body_chrome_widths(cols: usize) -> (usize, usize) {
    if cols >= 6 {
        (2, 2)
    } else if cols >= 4 {
        (1, 1)
    } else {
        (cols.min(1), 0)
    }
}

/// 构造水平边框行文本（外框 `┏━┓`/`┗━┛` 或细内分割线 `┠─┨`）。
fn box_horizontal_text(cols: usize, left: &str, fill: &str, right: &str) -> String {
    let cols = cols.max(1);
    if cols == 1 {
        return text::CODE_BLOCK_VERTICAL.to_string();
    }
    let mut s = String::with_capacity(cols * 3);
    s.push_str(left);
    for _ in 0..(cols - 2) {
        s.push_str(fill);
    }
    s.push_str(right);
    s
}

/// 构造代码块顶部粗边框文本（`┏━━━...━━━┓`），供正文与 3 行顶部吸附栏共用。
pub(crate) fn top_border_text(cols: usize) -> String {
    box_horizontal_text(
        cols,
        text::CODE_BLOCK_TOP_LEFT,
        text::CODE_BLOCK_HORIZONTAL,
        text::CODE_BLOCK_TOP_RIGHT,
    )
}

/// 构造代码块头部下方细分割线文本（`┠───...───┨`），供正文与 3 行顶部吸附栏共用。
pub(crate) fn divider_text(cols: usize) -> String {
    box_horizontal_text(
        cols,
        text::CODE_BLOCK_DIVIDER_LEFT,
        text::CODE_BLOCK_DIVIDER_HORIZONTAL,
        text::CODE_BLOCK_DIVIDER_RIGHT,
    )
}

/// 构造水平边框行（顶边 `┏━┓` / 分割 `┠─┨` / 底边 `┗━┛`）。
fn box_horizontal_line(
    width: Option<usize>,
    left: &str,
    fill: &str,
    right: &str,
    kind: CodeLineKind,
) -> MdLine {
    let cols = width.unwrap_or(40).max(1);
    let text_line = box_horizontal_text(cols, left, fill, right);
    MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans: vec![(text_line, style::md_read_rule())],
        links: Vec::new(),
        table: None,
        code: Some(kind),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    }
}

/// 构造代码块顶部粗边框行（`┏━━━...━━━┓`）。
pub(super) fn top_border_line(width: Option<usize>) -> MdLine {
    box_horizontal_line(
        width,
        text::CODE_BLOCK_TOP_LEFT,
        text::CODE_BLOCK_HORIZONTAL,
        text::CODE_BLOCK_TOP_RIGHT,
        CodeLineKind::TopBorder,
    )
}

/// 构造代码块头部下方细分割线（`┠───...───┨`）。
pub(super) fn divider_line(width: Option<usize>) -> MdLine {
    box_horizontal_line(
        width,
        text::CODE_BLOCK_DIVIDER_LEFT,
        text::CODE_BLOCK_DIVIDER_HORIZONTAL,
        text::CODE_BLOCK_DIVIDER_RIGHT,
        CodeLineKind::Divider,
    )
}

/// 构造代码块底部粗边框行（`┗━━━...━━━┛`）。
pub(super) fn bottom_border_line(width: Option<usize>) -> MdLine {
    box_horizontal_line(
        width,
        text::CODE_BLOCK_BOTTOM_LEFT,
        text::CODE_BLOCK_HORIZONTAL,
        text::CODE_BLOCK_BOTTOM_RIGHT,
        CodeLineKind::BottomBorder,
    )
}

/// 构造 `│ <lang> ... [c] │` 头部 Spans 与精确按钮列区间。
/// `bg` 在正文流中为 `None`（透明底），在顶部吸附栏中传 `Some(style::chat_sticky_bg())`。
pub(crate) fn build_header_layout(lang: &str, cols: usize, bg: Option<Color>) -> CodeHeaderLayout {
    let cols = cols.max(1);
    let label = normalize_lang_label(lang);
    let btn = text::TEMPLATE_BUTTON_COPY;
    let btn_w = display_width(btn);
    let patch_bg = |s: Style| match bg {
        Some(color) => s.bg(color),
        None => s,
    };
    let rule = patch_bg(style::md_read_rule());
    let lang_style = patch_bg(style::muted());
    let btn_style = patch_bg(style::template_button());
    let fill_style = patch_bg(style::md_read_body());

    // 极窄兜底（cols <= 3）：仅左框 + 裁剪按钮，不越界。
    if cols <= 3 {
        let clipped = clip_width(btn, cols.saturating_sub(1));
        let clipped_w = display_width(&clipped);
        let mut spans = vec![(text::CODE_BLOCK_VERTICAL.to_string(), rule)];
        if !clipped.is_empty() {
            spans.push((clipped, btn_style));
        }
        let used = 1 + clipped_w;
        if cols > used {
            spans.push((" ".repeat(cols - used), fill_style));
        }
        return CodeHeaderLayout {
            spans,
            button_cols: (1, u16::try_from(1 + clipped_w).unwrap_or(u16::MAX)),
        };
    }

    // 窄屏降级（cols in 4..=5）：左右有框但无内边距，省略语言名，按钮右对齐紧贴右框。
    if cols < 6 {
        let inner = cols - 2;
        let clipped = clip_width(btn, inner);
        let clipped_w = display_width(&clipped);
        let pad = inner.saturating_sub(clipped_w);
        let btn_start = 1 + pad;
        let mut spans = Vec::with_capacity(4);
        spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
        if pad > 0 {
            spans.push((" ".repeat(pad), fill_style));
        }
        spans.push((clipped, btn_style));
        spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
        return CodeHeaderLayout {
            spans,
            button_cols: (
                u16::try_from(btn_start).unwrap_or(u16::MAX),
                u16::try_from(btn_start + clipped_w).unwrap_or(u16::MAX),
            ),
        };
    }

    // 标准宽度（cols >= 6）：完整框 + 左右内边距；语言最左、复制按钮最右。
    let right_pad = usize::from(cols >= 7);
    let left_pad = 1;
    let fixed_with_lang = 1 + left_pad + 1 + btn_w + right_pad + 1;
    let lang_budget = cols.saturating_sub(fixed_with_lang);
    let lang_display = truncate_with_ellipsis(&label, lang_budget);
    let lang_w = display_width(&lang_display);

    let btn_end = cols - 1 - right_pad;
    let btn_start = btn_end.saturating_sub(btn_w);
    let content_after_lang = 1 + left_pad + lang_w;
    let fill = btn_start.saturating_sub(content_after_lang);

    let mut spans = Vec::with_capacity(7);
    spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    if left_pad > 0 && (!lang_display.is_empty() || fill > 0 || btn_start > 1) {
        let pad_len = if !lang_display.is_empty() {
            left_pad
        } else {
            btn_start.saturating_sub(1)
        };
        if pad_len > 0 {
            spans.push((" ".repeat(pad_len), fill_style));
        }
    }
    if !lang_display.is_empty() {
        spans.push((lang_display, lang_style));
        if fill > 0 {
            spans.push((" ".repeat(fill), fill_style));
        }
    }
    spans.push((btn.to_string(), btn_style));
    if right_pad > 0 {
        spans.push((" ".repeat(right_pad), fill_style));
    }
    spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));

    CodeHeaderLayout {
        spans,
        button_cols: (
            u16::try_from(btn_start).unwrap_or(u16::MAX),
            u16::try_from(btn_end).unwrap_or(u16::MAX),
        ),
    }
}

/// 构造代码块头部行：`│ <lang> ... [c] │`。
pub(super) fn header_line(lang: &str, block_index: usize, width: Option<usize>) -> MdLine {
    let cols = width.unwrap_or(40).max(1);
    let label = normalize_lang_label(lang).into_owned();
    let layout = build_header_layout(&label, cols, None);
    MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans: layout.spans,
        links: Vec::new(),
        table: None,
        code: Some(CodeLineKind::Header {
            block_index,
            lang: label,
            button_cols: layout.button_cols,
        }),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    }
}

/// 渲染代码块中的单行代码正文（`code_chrome = true` 时标记为 [`CodeLineKind::Body`]，
/// 由 `wrap_md_line` 折行后统一包裹左右边框与内边距）。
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
        code: code_chrome.then_some(CodeLineKind::Body {
            content_min_col: 0,
            content_max_col: 0,
        }),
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

/// 为折行后的单个代码块正文视觉行包裹左右边框与内边距（`│ <code...> │`），
/// 返回 `(spans, content_min_col, content_max_col)`，保证总宽恰好不超过 `cols` 且右框笔直对齐。
pub(super) fn frame_body_line(
    mut spans: Vec<(String, Style)>,
    cols: usize,
) -> (Vec<(String, Style)>, u16, u16) {
    if cols == 0 {
        return (spans, 0, 0);
    }
    let (left_c, right_c) = body_chrome_widths(cols);
    let max_body = cols.saturating_sub(left_c + right_c);
    let rule = style::md_read_rule();
    let mut out = Vec::with_capacity(spans.len() + 4);
    if left_c >= 1 {
        out.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    }
    if left_c >= 2 {
        out.push((" ".to_string(), style::md_read_body()));
    }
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
    if right_c >= 1 {
        let pad = max_body
            .saturating_sub(used)
            .saturating_add(usize::from(right_c >= 2));
        if pad > 0 {
            out.push((" ".repeat(pad), style::md_read_body()));
        }
        out.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    }
    let min_col = u16::try_from(left_c).unwrap_or(u16::MAX);
    let max_col = u16::try_from(left_c + max_body).unwrap_or(u16::MAX);
    (out, min_col, max_col)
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
        lines.push(divider_line(width));
    }
    for line in &body {
        render_code_line(line, None, code_chrome, lines);
    }
    if code_chrome {
        lines.push(bottom_border_line(width));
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
