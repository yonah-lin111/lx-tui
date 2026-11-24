//! 纯文本流图与单线/双线/圆角字符框图的围栏自动拆壳、两阶段闭合对齐与边框弱化灰描边。
//!
//! - 围栏拆壳：仅对无语言或纯文本/图表类标签（`text`/`ascii`/`diagram` 等）且内容确认为
//!   字符框图或纵向/分支流图时自动剥离围栏，绝不误伤 `rust`、`ts`、`json` 等真实代码块，
//!   也不误伤普通日志/列表；
//! - 两阶段框图闭合对齐：
//!   1. 规范化行尾、剥离公共左缩进、末尾 ASCII `|` 归一、补齐缺失的右侧竖线；
//!   2. Pass 1 优先闭合对齐外层 `│ ... │` 内的嵌套子框；
//!   3. Pass 2 按 `display_width` 将整块外框所有行向右补齐到统一最大列宽；
//!   4. 边框字符使用 `style::md_read_rule()`，框内正文保留 `style::text()` 且不做行内折叠。

use ratatui::style::Style;

use crate::ui::style;

use super::{MdLine, PrevBlock, char_width, display_width, fence_ticks};

/// 字符图表围栏成功拆壳后的源码切片边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UnwrappedFence {
    pub(super) body_start: usize,
    pub(super) body_end: usize,
    pub(super) next_index: usize,
    pub(super) closed: bool,
}

/// 判断围栏语言标记是否允许触发字符图表自动拆壳。
///
/// 仅对无语言或纯文本/图表类标签生效，绝不误伤 `rust`、`ts`、`json` 等真实代码块。
pub(super) fn is_diagram_fence_lang(lang: &str) -> bool {
    let trimmed = lang.trim();
    trimmed.is_empty()
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "text"
                | "plaintext"
                | "plain"
                | "txt"
                | "ascii"
                | "diagram"
                | "box"
                | "wireframe"
                | "layout"
                | "flowchart"
                | "flow"
                | "art"
        )
}

/// 判断一行是否以制表符/框线字符或纵向流向箭头开头（忽略前导空白）。
pub(super) fn is_diagram_line(line: &str) -> bool {
    line.trim_start().chars().next().is_some_and(|ch| {
        matches!(
            ch,
            '┌' | '┐'
                | '└'
                | '┘'
                | '├'
                | '┤'
                | '┬'
                | '┴'
                | '┼'
                | '─'
                | '│'
                | '▼'
                | '▲'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '╔'
                | '╗'
                | '╚'
                | '╝'
                | '╠'
                | '╣'
                | '╦'
                | '╩'
                | '╬'
                | '═'
                | '║'
        )
    })
}

/// 判断一行是否为闭合字符框图行（顶边、底边、分隔行或左右双竖线围合的内容行）。
///
/// 命中后跳过行内 Markdown 解析，避免框内的反引号/星号/下划线/删除线被折叠后导致右边框错位。
pub(super) fn is_box_frame_line(line: &str) -> bool {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    match first {
        '┌' | '╭' | '╔' => chars.any(|ch| matches!(ch, '┐' | '╮' | '╗')),
        '└' | '╰' | '╚' => chars.any(|ch| matches!(ch, '┘' | '╯' | '╝')),
        '├' | '╠' => chars.any(|ch| matches!(ch, '┤' | '╣')),
        '│' | '║' => chars.any(|ch| matches!(ch, '│' | '║')),
        _ => false,
    }
}

/// 宽松框线行判定：除标准框线外，还兼容内容行右侧误写为 ASCII `|` 的情形。
pub(super) fn is_box_frame_line_relaxed(line: &str) -> bool {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    match first {
        '┌' | '╭' | '╔' => chars.any(|ch| matches!(ch, '┐' | '╮' | '╗')),
        '└' | '╰' | '╚' => chars.any(|ch| matches!(ch, '┘' | '╯' | '╝')),
        '├' | '╠' => chars.any(|ch| matches!(ch, '┤' | '╣')),
        '│' | '║' => chars.any(|ch| matches!(ch, '│' | '║' | '|')),
        _ => false,
    }
}

/// 判断一行是否含纵向流向/分支连接符（用于区分流图与普通日志/列表）。
fn is_flow_connector_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "│"
        || trimmed == "║"
        || trimmed.starts_with('▼')
        || trimmed.starts_with('▲')
        || trimmed.contains("├─>")
        || trimmed.contains("└─>")
}

/// 判断单行是否具备明确图表特征（框线、流向连接符或制表符号起头）。
fn has_diagram_evidence(line: &str) -> bool {
    is_box_frame_line_relaxed(line) || is_diagram_line(line) || is_flow_connector_line(line)
}

/// 判定候选围栏内部正文是否确认为字符框图或纯文本流图。
///
/// 保护规则：普通日志、报错堆栈或无特征纯文本列表返回 `false`，保持完整代码块样式。
pub(super) fn is_diagram_block(body: &[&str]) -> bool {
    let non_empty: Vec<&str> = body
        .iter()
        .copied()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if non_empty.len() < 2 {
        return false;
    }
    // 锁定前 4 行探测窗口，确保与流式增量 `is_pending_diagram_fence` 判定口径 100% 一致。
    if !non_empty
        .iter()
        .take(4)
        .any(|line| has_diagram_evidence(line))
    {
        return false;
    }
    let has_box_cap = non_empty.iter().any(|line| {
        let trimmed = line.trim();
        matches!(
            (trimmed.chars().next(), trimmed.chars().next_back()),
            (
                Some('┌' | '╭' | '╔' | '└' | '╰' | '╚'),
                Some('┐' | '╮' | '╗' | '┘' | '╯' | '╝')
            )
        )
    });
    let mut box_lines = 0usize;
    let mut flow_connectors = 0usize;
    let mut diagram_lines = 0usize;
    for &line in &non_empty {
        let is_box = is_box_frame_line_relaxed(line)
            || (has_box_cap
                && line
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|ch| matches!(ch, '│' | '║')));
        if is_box {
            box_lines += 1;
        }
        if is_flow_connector_line(line) {
            flow_connectors += 1;
        }
        if is_box || is_diagram_line(line) || line.contains("->") || line.contains("─>") {
            diagram_lines += 1;
        }
    }
    let is_box_block = box_lines >= 2 && box_lines * 2 >= non_empty.len();
    let is_flow_block =
        flow_connectors >= 1 && diagram_lines >= 2 && diagram_lines * 2 >= non_empty.len();
    is_box_block || is_flow_block
}

/// 若 `source_lines[open_index]` 开启的是候选语言围栏且内容确认为字符图表，
/// 返回正文切片范围与跳过闭合围栏后的下一行下标。
pub(super) fn try_unwrap_fenced_diagram(
    source_lines: &[&str],
    open_index: usize,
    open_ticks: usize,
    lang: &str,
) -> Option<UnwrappedFence> {
    if !is_diagram_fence_lang(lang) {
        return None;
    }
    let body_start = open_index.saturating_add(1);
    if body_start > source_lines.len() {
        return None;
    }
    let mut close_index = None;
    for (offset, line) in source_lines[body_start..].iter().enumerate() {
        if fence_ticks(line).is_some_and(|ticks| ticks >= open_ticks) {
            close_index = Some(body_start + offset);
            break;
        }
    }
    let (body_end, next_index, closed) = match close_index {
        Some(end) => (end, end + 1, true),
        None => (source_lines.len(), source_lines.len(), false),
    };
    is_diagram_block(&source_lines[body_start..body_end]).then_some(UnwrappedFence {
        body_start,
        body_end,
        next_index,
        closed,
    })
}

/// 流式未闭合围栏判定：候选围栏在非空行不足 4 行或已出现图表特征时暂留活跃尾部，
/// 避免先渲染成代码块chrome再跳变成纯图表；若已达 4 行且全无图表特征，按普通代码块流式固化。
pub(super) fn is_pending_diagram_fence(
    source_lines: &[&str],
    open_index: usize,
    lang: &str,
) -> bool {
    if !is_diagram_fence_lang(lang) {
        return false;
    }
    let body_start = open_index.saturating_add(1);
    if body_start >= source_lines.len() {
        return true;
    }
    let mut non_empty = 0usize;
    for &line in &source_lines[body_start..] {
        if line.trim().is_empty() {
            continue;
        }
        non_empty += 1;
        if has_diagram_evidence(line) {
            return true;
        }
    }
    non_empty < 4
}

/// CommonMark §4.4：缩进代码块不得在无空行间隔的情况下直接打断段落（`Paragraph`）。
pub(super) fn can_start_indented_code(prev_block: Option<PrevBlock>, saw_blank_line: bool) -> bool {
    saw_blank_line || !matches!(prev_block, Some(PrevBlock::Paragraph { .. }))
}

/// 判断 `lines[index]` 是否可开启一个字符框图块。
pub(super) fn starts_box_frame_block(lines: &[&str], index: usize) -> bool {
    lines
        .get(index)
        .is_some_and(|line| is_box_frame_line_relaxed(line))
}

/// 从 `start` 起收集连续字符框图块，返回结束行下标（不含）。
pub(super) fn collect_box_frame_block(lines: &[&str], start: usize) -> usize {
    if !starts_box_frame_block(lines, start) {
        return start;
    }
    let mut depth = box_border_depth_delta(lines[start]).max(0) as usize;
    let mut end = start + 1;
    while end < lines.len() {
        let line = lines[end];
        if is_box_frame_line_relaxed(line) {
            let delta = box_border_depth_delta(line);
            if delta > 0 {
                depth = depth.saturating_add(delta as usize);
            } else if delta < 0 && depth > 0 {
                depth = depth.saturating_sub((-delta) as usize);
                end += 1;
                if depth == 0 {
                    break;
                }
                continue;
            }
            end += 1;
            continue;
        }
        if depth > 0 && is_open_box_content_line(line, &lines[end + 1..]) {
            end += 1;
            continue;
        }
        break;
    }
    end
}

/// 顶边开框 +1、底边闭框 -1，其余 0。
fn box_border_depth_delta(line: &str) -> isize {
    let trimmed = line.trim();
    match (trimmed.chars().next(), trimmed.chars().next_back()) {
        (Some('┌' | '╭' | '╔'), Some('┐' | '╮' | '╗')) => 1,
        (Some('└' | '╰' | '╚'), Some('┘' | '╯' | '╝')) => -1,
        _ => 0,
    }
}

/// 处于已开启的框图内部时，判断缺右侧竖线的内容行是否仍属于该框图块。
fn is_open_box_content_line(line: &str, rest: &[&str]) -> bool {
    let trimmed = line.trim_start();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !matches!(first, '│' | '║') {
        return false;
    }
    let after = trimmed[first.len_utf8()..].trim();
    if !after.is_empty() {
        return true;
    }
    rest.is_empty()
        || rest
            .iter()
            .take_while(|next| !next.trim().is_empty())
            .any(|next| is_box_frame_line_relaxed(next))
}

/// 渲染拆壳后的字符图表正文：框图子块走两阶段闭合对齐与边框分色，流图/标题/空行保持纯文本原缩进。
pub(super) fn render_unwrapped_diagram(body: &[&str], lines: &mut Vec<MdLine>) {
    let first_non_empty = body.iter().position(|line| !line.trim().is_empty());
    let Some(start) = first_non_empty else {
        return;
    };
    let end = body
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(start, |idx| idx + 1);
    let slice = &body[start..end];
    let mut index = 0usize;
    while index < slice.len() {
        let line = slice[index];
        if line.trim().is_empty() {
            lines.push(MdLine::spans(0, Vec::new()));
            index += 1;
            continue;
        }
        if starts_box_frame_block(slice, index) {
            let block_end = collect_box_frame_block(slice, index);
            render_box_frame_block(&slice[index..block_end], lines);
            index = block_end;
            continue;
        }
        let clean = line.trim_end_matches(['\r', ' ']);
        lines.push(MdLine::plain(0, clean, style::text()));
        index += 1;
    }
}

/// 面向 `ask` 等纯文本字符草图预览的共享入口：
/// 先将 `\t` 按 4 列展开，再对被候选语言围栏误包的图表自动拆壳，
/// 并复用两阶段边框闭合对齐与 `md_read_rule()` / `text()` 分色；
/// 非框图普通文本行保留前导缩进与空行结构。
pub fn render_preview_diagram(source: &str) -> Vec<MdLine> {
    let expanded: Vec<String> = source
        .split('\n')
        .map(|line| expand_preview_tabs(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let line_refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
    let mut out = Vec::with_capacity(line_refs.len());
    let mut index = 0usize;
    while index < line_refs.len() {
        let line = line_refs[index];
        if let Some(ticks) = fence_ticks(line) {
            let lang = line.trim().trim_start_matches('`').trim();
            if let Some(unwrapped) = try_unwrap_fenced_diagram(&line_refs, index, ticks, lang) {
                render_unwrapped_diagram(
                    &line_refs[unwrapped.body_start..unwrapped.body_end],
                    &mut out,
                );
                index = unwrapped.next_index;
                continue;
            }
        }
        if line.trim().is_empty() {
            out.push(MdLine::spans(0, Vec::new()));
            index += 1;
            continue;
        }
        if starts_box_frame_block(&line_refs, index) {
            let block_end = collect_box_frame_block(&line_refs, index);
            render_box_frame_block(&line_refs[index..block_end], &mut out);
            index = block_end;
            continue;
        }
        let clean = line.trim_end_matches(' ');
        out.push(MdLine::plain(0, clean, style::text()));
        index += 1;
    }
    out
}

fn expand_preview_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch == '\t' {
            out.push_str("    ");
        } else {
            out.push(ch);
        }
    }
    out
}

/// 对连续字符框图块执行两阶段闭合对齐与边框弱化灰描边，并追加到 `lines`。
pub(super) fn render_box_frame_block(raw_lines: &[&str], lines: &mut Vec<MdLine>) {
    if raw_lines.is_empty() {
        return;
    }
    let trimmed_right: Vec<&str> = raw_lines
        .iter()
        .map(|line| line.trim_end_matches(['\r', ' ']))
        .collect();
    let common_indent = trimmed_right
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take_while(|ch| *ch == ' ').count())
        .min()
        .unwrap_or(0);
    let base_indent = u16::try_from(common_indent).unwrap_or(u16::MAX);

    let mut normalized: Vec<String> = trimmed_right
        .iter()
        .map(|line| strip_leading_spaces(line, common_indent).to_string())
        .collect();

    normalize_right_edges(&mut normalized);
    align_nested_inner_boxes(&mut normalized);
    align_outer_box(&mut normalized);

    for line in &normalized {
        lines.push(styled_box_line(base_indent, line));
    }
}

/// Step 1：把框内容行末尾误写的 ASCII `|` 归一为 `│`/`║`，并补全缺失的右侧竖线。
fn normalize_right_edges(lines: &mut [String]) {
    let has_closed_horizontal = lines
        .iter()
        .any(|line| horizontal_fill_char(line.trim_start()).is_some());

    for line in lines.iter_mut() {
        let leading = line.chars().take_while(|ch| *ch == ' ').count();
        let rest = &line[leading..];
        let Some(first) = rest.chars().next() else {
            continue;
        };
        if !matches!(first, '│' | '║') {
            continue;
        }
        if line.ends_with('|') {
            line.pop();
            line.push(first);
            continue;
        }
        if has_closed_horizontal
            && (!matches!(rest.chars().next_back(), Some('│' | '║')) || rest.chars().count() == 1)
        {
            line.push(first);
        }
    }
}

/// Step 2 (Pass 1)：优先闭合对齐外层 `│ ... │` 内部嵌套的完整子框。
fn align_nested_inner_boxes(lines: &mut [String]) {
    let mut row = 0usize;
    while row < lines.len() {
        let Some((outer_left, interior, outer_right)) = split_outer_vertical_row(&lines[row])
        else {
            row += 1;
            continue;
        };
        let Some(left_col) = find_single_inner_top_col(interior) else {
            row += 1;
            continue;
        };
        let mut end_row = None;
        for (probe, probe_line) in lines.iter().enumerate().skip(row + 1) {
            let Some((p_left, p_int, p_right)) = split_outer_vertical_row(probe_line) else {
                break;
            };
            if p_left != outer_left || p_right != outer_right {
                break;
            }
            let Some((_, rem)) = split_at_display_col(p_int, left_col) else {
                break;
            };
            let core = rem.trim_end_matches(' ');
            if is_single_inner_bottom(core) {
                end_row = Some(probe);
                break;
            }
            if !is_inner_body_or_divider(core) {
                break;
            }
        }
        let Some(end) = end_row else {
            row += 1;
            continue;
        };
        let inner_target = (row..=end)
            .filter_map(|idx| {
                let (_, int, _) = split_outer_vertical_row(&lines[idx])?;
                let (_, rem) = split_at_display_col(int, left_col)?;
                Some(display_width(rem.trim_end_matches(' ')))
            })
            .max()
            .unwrap_or(0);

        for line in &mut lines[row..=end] {
            let Some((o_left, int, o_right)) = split_outer_vertical_row(line) else {
                continue;
            };
            let Some((prefix, rem)) = split_at_display_col(int, left_col) else {
                continue;
            };
            let core = rem.trim_end_matches(' ');
            let right_ws = rem.len() - core.len();
            let w = display_width(core);
            let diff = inner_target.saturating_sub(w);
            if diff == 0 {
                continue;
            }
            let padded_core = if let Some(fill) = horizontal_fill_char(core) {
                insert_before_last_char(core, fill, diff)
            } else if is_closed_vertical_row(core) {
                insert_before_last_char(core, ' ', diff)
            } else {
                continue;
            };
            let kept_ws = right_ws.saturating_sub(diff);
            *line = format!(
                "{o_left}{prefix}{padded_core}{}{o_right}",
                " ".repeat(kept_ws)
            );
        }
        row = end + 1;
    }
}

/// Step 3 (Pass 2)：把整块外框所有行统一向右补齐到最大显示列宽 `target`。
fn align_outer_box(lines: &mut [String]) {
    let target = lines
        .iter()
        .map(|line| display_width(line))
        .max()
        .unwrap_or(0);
    for line in lines.iter_mut() {
        let w = display_width(line);
        let diff = target.saturating_sub(w);
        if diff == 0 {
            continue;
        }
        let trimmed_start = line.trim_start();
        if let Some(fill) = horizontal_fill_char(trimmed_start) {
            *line = insert_before_last_char(line, fill, diff);
        } else if is_closed_vertical_row(trimmed_start) {
            *line = insert_before_last_char(line, ' ', diff);
        }
    }
}

/// Step 4：将框图单行按边框字符（`md_read_rule()`）与框内正文（`text()`）拆分成连续 span，
/// 框内反引号/星号/下划线/删除线全部原样保留。
pub(super) fn styled_box_line(indent: u16, line: &str) -> MdLine {
    if line.is_empty() {
        return MdLine::spans(indent, Vec::new());
    }
    let rule = style::md_read_rule();
    let text_style = style::text();
    let mut spans: Vec<(String, Style)> = Vec::new();
    let mut current = String::new();
    let mut current_is_border: Option<bool> = None;
    for ch in line.chars() {
        let is_border = is_box_border_char(ch);
        if current_is_border == Some(is_border) {
            current.push(ch);
        } else {
            if let Some(prev_border) = current_is_border {
                let style = if prev_border { rule } else { text_style };
                spans.push((std::mem::take(&mut current), style));
            }
            current.push(ch);
            current_is_border = Some(is_border);
        }
    }
    if let Some(prev_border) = current_is_border {
        let style = if prev_border { rule } else { text_style };
        spans.push((current, style));
    }
    MdLine::spans(indent, spans)
}

fn is_box_border_char(ch: char) -> bool {
    matches!(
        ch,
        '┌' | '┐'
            | '└'
            | '┘'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
            | '─'
            | '│'
            | '╭'
            | '╮'
            | '╰'
            | '╯'
            | '╔'
            | '╗'
            | '╚'
            | '╝'
            | '╠'
            | '╣'
            | '╦'
            | '╩'
            | '╬'
            | '═'
            | '║'
    )
}

fn strip_leading_spaces(line: &str, count: usize) -> &str {
    let mut rest = line;
    for _ in 0..count {
        if let Some(stripped) = rest.strip_prefix(' ') {
            rest = stripped;
        } else {
            break;
        }
    }
    rest
}

fn horizontal_fill_char(trimmed_start: &str) -> Option<char> {
    let first = trimmed_start.chars().next()?;
    let last = trimmed_start.chars().next_back()?;
    match (first, last) {
        ('╔' | '╠' | '╚', '╗' | '╣' | '╝') => Some('═'),
        ('┌' | '╭' | '├' | '└' | '╰', '┐' | '╮' | '┤' | '┘' | '╯') => Some('─'),
        _ => None,
    }
}

fn is_closed_vertical_row(trimmed_start: &str) -> bool {
    let mut chars = trimmed_start.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let Some(last) = chars.next_back() else {
        return false;
    };
    matches!(first, '│' | '║') && matches!(last, '│' | '║')
}

fn split_outer_vertical_row(line: &str) -> Option<(char, &str, char)> {
    let mut chars = line.chars();
    let first = chars.next()?;
    let last = chars.next_back()?;
    if !matches!(first, '│' | '║') || !matches!(last, '│' | '║') {
        return None;
    }
    let interior = &line[first.len_utf8()..line.len() - last.len_utf8()];
    Some((first, interior, last))
}

fn find_single_inner_top_col(interior: &str) -> Option<usize> {
    let trimmed = interior.trim_end_matches(' ');
    for (byte_idx, ch) in trimmed.char_indices() {
        if matches!(ch, '┌' | '╭' | '╔') {
            let core = &trimmed[byte_idx..];
            if is_single_inner_top(core) {
                return Some(display_width(&interior[..byte_idx]));
            }
        }
    }
    None
}

fn is_single_inner_top(core: &str) -> bool {
    let mut chars = core.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let Some(last) = chars.next_back() else {
        return false;
    };
    let valid_pair = matches!((first, last), ('┌', '┐') | ('╭', '╮') | ('╔', '╗'));
    valid_pair && !chars.any(|ch| matches!(ch, '┐' | '╮' | '╗'))
}

fn is_single_inner_bottom(core: &str) -> bool {
    let mut chars = core.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let Some(last) = chars.next_back() else {
        return false;
    };
    let valid_pair = matches!((first, last), ('└', '┘') | ('╰', '╯') | ('╚', '╝'));
    valid_pair && !chars.any(|ch| matches!(ch, '┘' | '╯' | '╝'))
}

fn is_inner_body_or_divider(core: &str) -> bool {
    let mut chars = core.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let Some(last) = chars.next_back() else {
        return false;
    };
    matches!(
        (first, last),
        ('│', '│') | ('║', '║') | ('├', '┤') | ('╠', '╣')
    )
}

fn split_at_display_col(s: &str, target_col: usize) -> Option<(&str, &str)> {
    if target_col == 0 {
        return Some(("", s));
    }
    let mut col = 0usize;
    for (idx, ch) in s.char_indices() {
        if col == target_col {
            return Some((&s[..idx], &s[idx..]));
        }
        let w = char_width(ch) as usize;
        if col + w > target_col {
            return None;
        }
        col += w;
    }
    (col == target_col).then_some((s, ""))
}

fn insert_before_last_char(line: &str, fill: char, count: usize) -> String {
    if count == 0 {
        return line.to_string();
    }
    let Some((last_idx, _)) = line.char_indices().next_back() else {
        return line.to_string();
    };
    let mut out = String::with_capacity(line.len() + count * fill.len_utf8());
    out.push_str(&line[..last_idx]);
    for _ in 0..count {
        out.push(fill);
    }
    out.push_str(&line[last_idx..]);
    out
}

#[cfg(test)]
mod tests;
