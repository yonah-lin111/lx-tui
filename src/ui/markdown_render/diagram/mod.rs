//! 纯文本流图与单线/双线/圆角字符框图的围栏自动拆壳、两阶段闭合对齐与边框弱化灰描边。
//!
//! - 围栏拆壳：仅对无语言或纯文本/图表类标签（`text`/`ascii`/`diagram` 等）且内容确认为
//!   字符框图或纵向/分支流图时自动剥离围栏，绝不误伤 `rust`、`ts`、`json` 等真实代码块，
//!   也不误伤普通日志/列表；
//! - 两阶段框图闭合对齐：
//!   1. 规范化行尾、剥离公共左缩进、末尾 ASCII `|` 归一、补齐缺失的右侧竖线；
//!   2. Pass 1 优先闭合对齐外层 `│ ... │` 内的嵌套子框；
//!   3. Pass 2 按 `display_width` 将整块外框所有行向右补齐到统一最大列宽；
//!   4. 边框字符使用 `style::md_read_rule()`，框内正文使用 `style::md_read_body()` 且不做行内折叠。

use std::borrow::Cow;

use ratatui::style::Style;

use crate::ui::style;

use super::code_block::sanitize_code_line;
use super::hang_prefix;
use super::{MdLine, char_width, display_width, fence_ticks};

/// 字符图表围栏成功拆壳后的源码切片边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UnwrappedFence {
    pub(super) body_start: usize,
    pub(super) body_end: usize,
    pub(super) next_index: usize,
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
    if super::hang_prefix::parse_tree_hang_prefix(trimmed).is_some() {
        return false;
    }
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
    if super::hang_prefix::parse_tree_hang_prefix(trimmed).is_some() {
        return false;
    }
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

/// 判断一行是否为纯竖柱分隔行（单柱 `│`/`║` 或多列并行竖柱 `│   │`）。
fn is_pure_vertical_pillar_line(trimmed: &str) -> bool {
    !trimmed.is_empty()
        && trimmed.chars().all(|ch| matches!(ch, '│' | '║' | ' '))
        && trimmed.chars().any(|ch| matches!(ch, '│' | '║'))
}

/// 判断一行是否为纵向箭头连接行（`▼`/`▲` 或并行竖柱混排箭头，可选 `(note)`/`[label]`；排除普通标题/正文）。
fn is_vertical_arrow_connector(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if trimmed
        .chars()
        .all(|ch| matches!(ch, '│' | '║' | '▼' | '▲' | ' '))
        && trimmed.chars().any(|ch| matches!(ch, '▼' | '▲'))
    {
        return true;
    }
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !matches!(first, '▼' | '▲') {
        return false;
    }
    let rest = trimmed[first.len_utf8()..].trim();
    rest.is_empty()
        || (rest.starts_with('(') && rest.ends_with(')'))
        || (rest.starts_with('[') && rest.ends_with(']'))
}

/// 判断一行是否为分支箭头连接行：跳过前导空白与 `│`/`║` 列后，以 `├─`/`└─` 起头、后接零个或多个 `─` 并紧跟 `>`。
///
/// 不使用全局 `.contains("├─>")`，避免包含 `"├─>"` 字符串字面量的无语言代码块被误判为流图。
fn is_branch_arrow_connector(line: &str) -> bool {
    let mut rest = line.trim_start();
    loop {
        let stripped = rest.trim_start_matches(['│', '║', ' ']);
        if stripped.len() == rest.len() {
            break;
        }
        rest = stripped;
    }
    let Some(after_head) = rest.strip_prefix("├─").or_else(|| rest.strip_prefix("└─"))
    else {
        return false;
    };
    after_head.trim_start_matches('─').starts_with('>')
}

/// 判断一行是否含纵向流向/分支连接符（用于区分流图与普通日志/列表）。
fn is_flow_connector_line(line: &str) -> bool {
    let trimmed = line.trim();
    is_pure_vertical_pillar_line(trimmed)
        || is_vertical_arrow_connector(trimmed)
        || is_branch_arrow_connector(line)
}

/// 判断单行是否具备明确图表特征（框线、流向连接符或制表符号起头）。
fn has_diagram_evidence(line: &str) -> bool {
    is_box_frame_line_relaxed(line) || is_diagram_line(line) || is_flow_connector_line(line)
}

/// 判定候选围栏内部正文是否确认为字符框图或纯文本流图。
///
/// 保护规则：普通日志、报错堆栈、目录树（`tree`）或含图表字面量的无语言代码返回 `false`，保持完整代码块样式。
pub(super) fn is_diagram_block(body: &[&str]) -> bool {
    let non_empty: Vec<&str> = body
        .iter()
        .copied()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if non_empty.len() < 2 {
        return false;
    }
    // 仅探测前 4 个非空行：与流式 `is_pending_diagram_fence` 保持同窗口，避免过晚推翻已固化代码块。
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
    let mut has_explicit_flow_arrow = false;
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
        if is_branch_arrow_connector(line)
            || is_vertical_arrow_connector(line.trim())
            || line.contains("->")
            || line.contains("─>")
        {
            has_explicit_flow_arrow = true;
        }
        if is_box || is_diagram_line(line) || line.contains("->") || line.contains("─>") {
            diagram_lines += 1;
        }
    }
    let is_box_block = box_lines >= 2 && box_lines * 2 >= non_empty.len();
    let is_flow_block = flow_connectors >= 1
        && has_explicit_flow_arrow
        && diagram_lines >= 2
        && diagram_lines * 2 >= non_empty.len();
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
    let (body_end, next_index) = match close_index {
        Some(end) => (end, end + 1),
        None => (source_lines.len(), source_lines.len()),
    };
    is_diagram_block(&source_lines[body_start..body_end]).then_some(UnwrappedFence {
        body_start,
        body_end,
        next_index,
    })
}

/// 流式未闭合围栏判定：候选围栏在非空行不足 4 行或前 4 个非空行内已出现图表特征时暂留活跃尾部，
/// 避免先渲染成代码块chrome再跳变成纯图表；若前 4 个非空行全无图表特征，按普通代码块流式固化。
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
        if non_empty >= 4 {
            return false;
        }
    }
    non_empty < 4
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
///
/// 空竖线行（仅 `│`/`║`）只向前看紧邻下一行（`rest.first()`），不再跨过普通文本行前瞻，
/// 避免流式增量与全量渲染在后续出现 `└──────┘` 时产生永久分歧。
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
    rest.first().is_none_or(|next| {
        is_box_frame_line_relaxed(next) || next.trim_start().starts_with(['│', '║'])
    })
}

/// 渲染拆壳后的字符图表正文：先按 4 列制表位展开 `\t` 并净化控制字符，
/// 框图子块走两阶段闭合对齐与边框分色，流图/标题/空行保持纯文本原缩进。
pub(super) fn render_unwrapped_diagram(body: &[&str], lines: &mut Vec<MdLine>) {
    let first_non_empty = body.iter().position(|line| !line.trim().is_empty());
    let Some(start) = first_non_empty else {
        return;
    };
    let end = body
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(start, |idx| idx + 1);
    let sanitized: Vec<Cow<'_, str>> = body[start..end]
        .iter()
        .map(|line| sanitize_code_line(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let slice: Vec<&str> = sanitized.iter().map(AsRef::as_ref).collect();
    let mut index = 0usize;
    while index < slice.len() {
        let line = slice[index];
        if line.trim().is_empty() {
            lines.push(MdLine::spans(0, Vec::new()));
            index += 1;
            continue;
        }
        if starts_box_frame_block(&slice, index) {
            let block_end = collect_box_frame_block(&slice, index);
            render_box_frame_block(&slice[index..block_end], lines);
            index = block_end;
            continue;
        }
        let clean = line.trim_end_matches(' ');
        lines.push(hang_prefix::build_plain_line(clean, style::md_read_body()));
        index += 1;
    }
}

/// 面向 `ask` 等纯文本字符草图预览的共享入口：
/// 先复用 `sanitize_code_line` 将 `\t` 按 4 列制表位展开并净化控制字符，再对被候选语言
/// 围栏误包的图表自动拆壳，并复用两阶段边框闭合对齐与 `md_read_rule()` / `md_read_body()` 分色；
/// 非框图普通文本行保留前导缩进与空行结构。
pub fn render_preview_diagram(source: &str) -> Vec<MdLine> {
    let expanded: Vec<Cow<'_, str>> = source
        .split('\n')
        .map(|line| sanitize_code_line(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let line_refs: Vec<&str> = expanded.iter().map(AsRef::as_ref).collect();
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
        out.push(super::hang_prefix::build_plain_line(
            clean,
            style::md_read_body(),
        ));
        index += 1;
    }
    out
}

/// 对连续字符框图块执行制表位展开、控制字符净化、两阶段闭合对齐与边框弱化灰描边，并追加到 `lines`。
pub(super) fn render_box_frame_block(raw_lines: &[&str], lines: &mut Vec<MdLine>) {
    if raw_lines.is_empty() {
        return;
    }
    let sanitized: Vec<Cow<'_, str>> = raw_lines
        .iter()
        .map(|line| sanitize_code_line(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let trimmed_right: Vec<&str> = sanitized
        .iter()
        .map(|line| line.trim_end_matches(' '))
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

#[derive(Debug, Clone, Copy)]
struct InnerTopSpan {
    start_col: usize,
    open_ch: char,
    close_ch: char,
    top_core_end_col: usize,
    has_right_content: bool,
    top_tees: usize,
}

/// Step 2 (Pass 1)：优先闭合对齐外层 `│ ... │` 内部嵌套的完整子框（支持左侧分栏与并排多子框）。
fn align_nested_inner_boxes(lines: &mut [String]) {
    let mut row = 0usize;
    while row < lines.len() {
        let mut search_col = 0usize;
        while let Some((outer_left, interior, outer_right)) = split_outer_vertical_row(&lines[row])
        {
            let Some(span) = find_next_inner_top(interior, search_col) else {
                break;
            };
            let Some((end, bottom_has_right)) =
                find_inner_box_end(lines, row, outer_left, outer_right, span)
            else {
                search_col = span.top_core_end_col;
                continue;
            };
            let right_has_content = span.has_right_content || bottom_has_right;
            let Some(layout) = collect_inner_box_splits(&lines[row..=end], span, right_has_content)
            else {
                search_col = span.top_core_end_col;
                continue;
            };

            for (offset, line) in lines[row..=end].iter_mut().enumerate() {
                let (prefix_bytes, core_bytes) = layout.splits[offset];
                let Some((o_left, int, o_right)) = split_outer_vertical_row(line) else {
                    continue;
                };
                let prefix = &int[..prefix_bytes];
                let core = &int[prefix_bytes..prefix_bytes + core_bytes];
                let suffix = &int[prefix_bytes + core_bytes..];
                let w = display_width(core);
                let diff = layout.inner_target.saturating_sub(w);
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
                let leading_ws = suffix.bytes().take_while(|&b| b == b' ').count();
                let tail_after_ws = &suffix[leading_ws..];
                let effective_min_gap = if tail_after_ws.is_empty() {
                    0
                } else {
                    layout.min_gap
                };
                let avail = leading_ws.saturating_sub(effective_min_gap);
                let kept_ws = leading_ws.saturating_sub(diff.min(avail));
                *line = format!(
                    "{o_left}{prefix}{padded_core}{}{tail_after_ws}{o_right}",
                    " ".repeat(kept_ws)
                );
            }
            search_col = span.start_col.saturating_add(layout.inner_target);
        }
        row += 1;
    }
}

/// Step 3 (Pass 2)：把整块外框所有行统一向右补齐到最大显示列宽 `target`。
///
/// 注：若外框自身含 `┬`/`┴`/`┼` 多列分隔，仅向右延展最右列（不重算内部分栏竖线列宽）。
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

/// Step 4：将框图单行按边框字符（`md_read_rule()`）与框内正文（`md_read_body()`）拆分成连续 span，
/// 框内反引号/星号/下划线/删除线全部原样保留。
pub(super) fn styled_box_line(indent: u16, line: &str) -> MdLine {
    let clean = sanitize_code_line(line.strip_suffix('\r').unwrap_or(line));
    if clean.is_empty() {
        return MdLine::spans(indent, Vec::new());
    }
    let rule = style::md_read_rule();
    let text_style = style::md_read_body();
    let mut spans: Vec<(String, Style)> = Vec::new();
    let mut current = String::new();
    let mut current_is_border: Option<bool> = None;
    for ch in clean.chars() {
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

fn matching_top_close(open: char) -> Option<char> {
    match open {
        '┌' => Some('┐'),
        '╭' => Some('╮'),
        '╔' => Some('╗'),
        _ => None,
    }
}

fn matching_bottom_pair(open: char) -> Option<(char, char)> {
    match open {
        '┌' => Some(('└', '┘')),
        '╭' => Some(('╰', '╯')),
        '╔' => Some(('╚', '╝')),
        _ => None,
    }
}

fn matching_divider_pair(open: char) -> Option<(char, char)> {
    match open {
        '┌' | '╭' => Some(('├', '┤')),
        '╔' => Some(('╠', '╣')),
        _ => None,
    }
}

fn matching_bar_char(open: char) -> Option<char> {
    match open {
        '┌' | '╭' => Some('│'),
        '╔' => Some('║'),
        _ => None,
    }
}

/// 在 `interior` 中从 `min_col` 起查找首个匹配闭合顶角（`┌..┐`/`╭..╮`/`╔..╗`）的子框顶边片段。
fn find_next_inner_top(interior: &str, min_col: usize) -> Option<InnerTopSpan> {
    let mut col = 0usize;
    for (byte_idx, ch) in interior.char_indices() {
        let ch_w = char_width(ch) as usize;
        if col >= min_col
            && let Some(close_ch) = matching_top_close(ch)
        {
            let tail_start = byte_idx + ch.len_utf8();
            let mut end_col = col + ch_w;
            let mut tees = 0usize;
            for (rel_idx, inner_ch) in interior[tail_start..].char_indices() {
                end_col += char_width(inner_ch) as usize;
                if inner_ch == close_ch {
                    let after_close = tail_start + rel_idx + inner_ch.len_utf8();
                    let has_right_content = !interior[after_close..].trim().is_empty();
                    return Some(InnerTopSpan {
                        start_col: col,
                        open_ch: ch,
                        close_ch,
                        top_core_end_col: end_col,
                        has_right_content,
                        top_tees: tees,
                    });
                }
                if matches!(inner_ch, '│' | '║' | '┌' | '╭' | '╔') {
                    break;
                }
                if (ch == '╔' && inner_ch == '╦') || (ch != '╔' && inner_ch == '┬') {
                    tees += 1;
                }
            }
        }
        col += ch_w;
    }
    None
}

/// 在 `after_start` 首字符为 `open` 时，定位同框闭合边界（首个 `close` 且中途不跨越 `│`/`║` 等）。
fn slice_closed_border_segment(after_start: &str, open: char, close: char) -> Option<(&str, &str)> {
    let mut chars = after_start.char_indices();
    let (_, first) = chars.next()?;
    if first != open {
        return None;
    }
    for (idx, ch) in chars {
        if ch == close {
            let end = idx + ch.len_utf8();
            return Some((&after_start[..end], &after_start[end..]));
        }
        if matches!(
            ch,
            '│' | '║' | '┌' | '╭' | '╔' | '└' | '╰' | '╚' | '├' | '╠'
        ) {
            return None;
        }
    }
    None
}

fn find_inner_box_end(
    lines: &[String],
    row: usize,
    outer_left: char,
    outer_right: char,
    span: InnerTopSpan,
) -> Option<(usize, bool)> {
    let (bot_open, bot_close) = matching_bottom_pair(span.open_ch)?;
    let (div_open, div_close) = matching_divider_pair(span.open_ch)?;
    let bar_ch = matching_bar_char(span.open_ch)?;

    for (probe, probe_line) in lines.iter().enumerate().skip(row + 1) {
        let (p_left, p_int, p_right) = split_outer_vertical_row(probe_line)?;
        if p_left != outer_left || p_right != outer_right {
            return None;
        }
        let (_, after_start) = split_at_display_col(p_int, span.start_col)?;
        let first = after_start.chars().next()?;
        if first == bot_open {
            let (_, rest) = slice_closed_border_segment(after_start, bot_open, bot_close)?;
            return Some((probe, !rest.trim().is_empty()));
        }
        if first == div_open {
            slice_closed_border_segment(after_start, div_open, div_close)?;
            continue;
        }
        if first == bar_ch {
            if !after_start[first.len_utf8()..].contains(bar_ch) {
                return None;
            }
            continue;
        }
        return None;
    }
    None
}

fn split_inner_row<'a>(
    after_start: &'a str,
    span: InnerTopSpan,
    right_has_content: bool,
    expected_bars: &mut usize,
) -> Option<(&'a str, &'a str)> {
    let (bot_open, bot_close) = matching_bottom_pair(span.open_ch)?;
    let (div_open, div_close) = matching_divider_pair(span.open_ch)?;
    let bar_ch = matching_bar_char(span.open_ch)?;
    let first = after_start.chars().next()?;
    if first == span.open_ch {
        return slice_closed_border_segment(after_start, span.open_ch, span.close_ch);
    }
    if first == bot_open {
        return slice_closed_border_segment(after_start, bot_open, bot_close);
    }
    if first == div_open {
        let (core, suffix) = slice_closed_border_segment(after_start, div_open, div_close)?;
        let tees = core
            .chars()
            .filter(|ch| matches!(ch, '┬' | '┼' | '╦' | '╬'))
            .count();
        *expected_bars = 2 + tees;
        return Some((core, suffix));
    }
    if first != bar_ch {
        return None;
    }
    if !right_has_content {
        let core = after_start.trim_end_matches(' ');
        let suffix = &after_start[core.len()..];
        return is_closed_vertical_row(core).then_some((core, suffix));
    }
    let mut seen = 0usize;
    for (idx, ch) in after_start.char_indices() {
        if ch == bar_ch {
            seen += 1;
            if seen == *expected_bars {
                let end = idx + ch.len_utf8();
                return Some((&after_start[..end], &after_start[end..]));
            }
        }
    }
    None
}

struct InnerBoxLayout {
    inner_target: usize,
    min_gap: usize,
    splits: Vec<(usize, usize)>,
}

fn collect_inner_box_splits(
    slice: &[String],
    span: InnerTopSpan,
    right_has_content: bool,
) -> Option<InnerBoxLayout> {
    let mut expected_bars = 2 + span.top_tees;
    let mut inner_target = 0usize;
    let mut min_gap = usize::MAX;
    let mut splits = Vec::with_capacity(slice.len());
    for line in slice {
        let (_, int, _) = split_outer_vertical_row(line)?;
        let (prefix, after_start) = split_at_display_col(int, span.start_col)?;
        let (core, suffix) =
            split_inner_row(after_start, span, right_has_content, &mut expected_bars)?;
        inner_target = inner_target.max(display_width(core));
        if !suffix.trim().is_empty() {
            let leading_ws = suffix.bytes().take_while(|&b| b == b' ').count();
            min_gap = min_gap.min(leading_ws);
        }
        splits.push((prefix.len(), core.len()));
    }
    if min_gap == usize::MAX {
        min_gap = 0;
    }
    Some(InnerBoxLayout {
        inner_target,
        min_gap,
        splits,
    })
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
