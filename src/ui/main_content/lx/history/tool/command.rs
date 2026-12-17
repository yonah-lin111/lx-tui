//! `exec_command` / `write_stdin` 卡片：纯净标题 + 命令（含括号状态/耗时）+ 输出树体。
//!
//! ```text
//! ■ Run command
//!   ├─ $ cargo test (exit 0, 241ms)
//!   └─ test one ... ok
//!      … 18 more lines
//! ```
//!
//! - 颜色冻结（Q2）：单卡标题与合并组条目的颜色严格由 `call.status` 决定，
//!   工具一旦结算完成，不再随后台 `ProcessStateView` 回写变色；
//! - 进程状态与耗时放在命令行末尾括号内（`$ cargo test (exit 0, 241ms)` /
//!   `$ cargo watch (running)` / `$ cargo test (interrupted, 1.5s)`），单体与合并组同形；
//! - 后台运行中的 `exec_command` 将 `open task panel · live output` 作为独立末梢子节点；
//! - `Send input` 的输入预览节点带 `stdin: ` 前缀；
//! - `Failed` / `Interrupted` 且存在错误文本时显示 `$ cmd — <error>`；
//! - 卡片只读快照：不读进程、不读数据库。

use std::borrow::Cow;

use ratatui::layout::Rect;

use crate::app::state::{
    InteractionAction, ProcessStateView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::file_summary::{self, DETAIL_MAX_ROWS, DETAIL_PREVIEW_ROWS};
use super::tree::{self, Node, Preview, Section};
use super::{
    Folds, Segment, header_with_verb, muted_markdown_lines, output_style, sample_markdown_source,
    single_line, title_rows, verb_label,
};

/// 单行取样上限（限住每帧成本）。
const SAMPLE_CHARS: usize = 512;
/// 终态折叠预览的物理行：首 [`OUTPUT_PREVIEW_HEAD`] + 尾 [`OUTPUT_PREVIEW_TAIL`]。
const OUTPUT_PREVIEW_HEAD: usize = 3;
const OUTPUT_PREVIEW_TAIL: usize = 2;

/// 树体两块的行数与逐行文字列区间（标题之外）：命令参数与「输入 + 输出」块。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Blocks {
    pub(super) params: usize,
    pub(super) output: usize,
    pub(super) params_cols: Vec<Option<(u16, u16)>>,
    pub(super) output_cols: Vec<Option<(u16, u16)>>,
}

/// 命令卡片占用的渲染行数：标题 + 树体物理行。
#[cfg(test)]
pub(super) fn rows(call: &ToolCallView, width: u16, folds: Folds) -> usize {
    rows_with_group(call, width, folds, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    let blocks = blocks_with_group(call, width, folds, in_group, false);
    title_rows() + blocks.params + blocks.output
}

/// 树体两块各自的高度（与 [`draw`] / [`draw_body`] 共用同一份构造）。
///
/// `last` 只在合并组内使用：命中列区间必须和绘制后的连接符同源。
pub(super) fn blocks_with_group(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    in_group: bool,
    last: bool,
) -> Blocks {
    if width == 0 {
        return Blocks::default();
    }
    let (params, output) = sections_with_group(call, width, folds, in_group);
    let mut all = params;
    all.extend(output.iter().cloned());
    let (mut all_layout, output_layout) = if in_group {
        (
            tree::layout_in_group_final(&all, width, 1, last),
            tree::layout_in_group_final(&output, width, 0, last),
        )
    } else {
        (tree::layout(&all, width), tree::layout(&output, width))
    };
    if in_group {
        // 状态与耗时已放在 `$ cmd (...)` 内，传 `None` 避免重复追加尾部状态。
        tree::decorate_group_call(&mut all_layout.rows, call, None, width);
    }
    let output_len = output_layout.rows.len().min(all_layout.rows.len());
    let params_len = all_layout.rows.len().saturating_sub(output_len);
    let all_cols = all_layout.row_cols();
    let params_cols = all_cols[..params_len].to_vec();
    let output_cols = all_cols[params_len..].to_vec();
    Blocks {
        params: params_len,
        output: output_len,
        params_cols,
        output_cols,
    }
}

/// 命令参数区展开后是否**真的多出内容**。
pub(super) fn params_expandable(call: &ToolCallView, width: u16) -> bool {
    if width == 0 {
        return false;
    }
    // 折叠态（preview）才有隐藏行；`false` 表示展开，不能用来判定可展开。
    tree::layout(&[param_section(call, true)], width).hidden > 0
}

/// 输出区展开后是否**真的多出内容**。
#[cfg(test)]
pub(super) fn output_expandable(call: &ToolCallView, width: u16) -> bool {
    output_expandable_with_group(call, width, false)
}

pub(super) fn output_expandable_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    let (_, output) = sections_with_group(call, width, Folds::default(), in_group);
    output_section_hidden(&output, width, in_group)
}

fn output_section_hidden(sections: &[Section], width: u16, in_group: bool) -> bool {
    sections.iter().any(|section| {
        if section.nodes.is_empty() {
            return false;
        }
        let layout = if in_group {
            tree::layout_in_group(std::slice::from_ref(section), width, 0)
        } else {
            tree::layout(std::slice::from_ref(section), width)
        };
        layout.hidden > 0
    })
}

/// 取出命令文本（`exec_command` 与 `write_stdin` 共用）。
fn command_of(call: &ToolCallView) -> Option<&str> {
    match call.detail.as_deref()? {
        ToolDetailView::Command(view) => Some(view.command.as_str()),
        ToolDetailView::Interaction(view) => Some(view.command.as_str()),
        _ => None,
    }
}

/// 取出命令文本并补 `$ ` 前缀（`detail == None` 时回退解析 `arguments_json`）。
fn command_text(call: &ToolCallView) -> Option<String> {
    let raw = command_of(call)
        .map(str::to_string)
        .or_else(|| file_summary::command_fallback_text(&call.arguments_json))?;
    let prefixed = if raw.starts_with(text::agent::COMMAND_PROMPT_PREFIX) {
        raw
    } else {
        format!("{}{raw}", text::agent::COMMAND_PROMPT_PREFIX)
    };
    let cleaned = single_line(&prefixed, SAMPLE_CHARS * DETAIL_MAX_ROWS);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// 取出进程状态与已停住耗时。
fn process_meta(call: &ToolCallView) -> Option<(ProcessStateView, Option<u64>)> {
    match call.detail.as_deref()? {
        ToolDetailView::Command(view) => Some((view.state, view.duration_ms)),
        ToolDetailView::Interaction(view) => Some((view.state, view.duration_ms)),
        _ => None,
    }
}

/// 括号内的进程状态文本（全部小写：`exit 0` / `running` / `interrupted`）。
fn command_state_label(state: ProcessStateView) -> String {
    match state {
        ProcessStateView::Starting => "starting".to_string(),
        ProcessStateView::Running => "running".to_string(),
        ProcessStateView::Exited { code: Some(code) } => format!("exit {code}"),
        ProcessStateView::Exited { code: None } => "exited".to_string(),
        ProcessStateView::Stopped => "stopped".to_string(),
        ProcessStateView::TimedOut => "timed out".to_string(),
        ProcessStateView::Interrupted => "interrupted".to_string(),
        ProcessStateView::Failed => "failed".to_string(),
    }
}

/// 命令行末尾括号元信息：` (exit 0, 241ms)` / ` (running)` / ` (interrupted, 1.5s)`。
fn command_inline_meta(state: ProcessStateView, duration_ms: Option<u64>) -> String {
    let label = command_state_label(state);
    if !state.is_running()
        && let Some(duration) = duration_ms
    {
        format!(" ({label}, {})", text::agent::duration_label(duration))
    } else {
        format!(" ({label})")
    }
}

/// 命令参数块：`$ cmd (exit 0, 241ms)` / `$ cmd (running)` / `$ cmd — <error>`。
fn param_section(call: &ToolCallView, folded: bool) -> Section {
    let error = matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted)
        .then(|| {
            call.error
                .as_deref()
                .map(|err| single_line(err, SAMPLE_CHARS))
                .filter(|err| !err.is_empty())
        })
        .flatten();
    let cmd = command_text(call);
    let spans = match (cmd, error) {
        (Some(cmd), Some(err)) => vec![
            Segment::new(cmd, style::chat_tool_param()),
            Segment::new(" — ", style::agent_step_detail()),
            Segment::new(err, style::md_read_body()),
        ],
        (None, Some(err)) => vec![Segment::new(err, style::md_read_body())],
        (Some(cmd), None) => {
            let mut spans = vec![Segment::new(cmd, style::chat_tool_param())];
            if let Some((state, duration_ms)) = process_meta(call) {
                spans.push(Segment::new(
                    command_inline_meta(state, duration_ms),
                    style::agent_step_detail(),
                ));
            } else if call.status == ToolStatus::Cancelled {
                spans.push(Segment::new(
                    format!(" ({})", text::tool_status_label(ToolStatus::Cancelled)),
                    style::agent_step_detail(),
                ));
            }
            spans
        }
        (None, None) => {
            if matches!(
                call.status,
                ToolStatus::InputStreaming
                    | ToolStatus::Pending
                    | ToolStatus::Running
                    | ToolStatus::Cancelled
            ) {
                vec![Segment::new(
                    text::tool_status_label(call.status),
                    style::agent_step_detail(),
                )]
            } else {
                return Section::new(Vec::new(), None);
            }
        }
    };
    Section::new(
        vec![Node::block(vec![spans])],
        folded.then(|| Preview::head(DETAIL_PREVIEW_ROWS)),
    )
}

/// 输出块：已保存输出按压暗 markdown 折行，整块是一个多行节点；折叠首尾预览。
fn output_section(
    output: &str,
    width: u16,
    folded: bool,
    truncated: bool,
    dropped: u64,
    in_group: bool,
) -> Option<Section> {
    let cols = if in_group {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX);
    let sampled = sample_markdown_source(output);
    let mut lines: Vec<Vec<Segment>> = muted_markdown_lines(&sampled, body_width);
    if dropped > 0 {
        lines.push(vec![Segment::new(
            text::agent::dropped_bytes_label(dropped),
            style::agent_warn(),
        )]);
    }
    if lines.is_empty() {
        return None;
    }
    Some(
        Section::new(
            vec![Node::block(lines)],
            folded.then(|| Preview::head_tail(OUTPUT_PREVIEW_HEAD, OUTPUT_PREVIEW_TAIL)),
        )
        .with_truncated(truncated),
    )
}

/// 输入预览的转义还原（`preview_input` 转义 `\\`/`\n`/`\r`/`\t`/`\u{hex}` 并在超长时追加 `…`）。
fn unescape_input(preview: &str) -> (String, bool) {
    let (body, truncated) = match preview.strip_suffix('…') {
        Some(prefix) => (prefix, true),
        None => (preview, false),
    };
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('u') if chars.peek() == Some(&'{') => {
                let _ = chars.next();
                let mut hex = String::new();
                while let Some(&digit) = chars.peek() {
                    let _ = chars.next();
                    if digit == '}' {
                        break;
                    }
                    hex.push(digit);
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16)
                    && let Some(decoded) = char::from_u32(code)
                {
                    out.push(decoded);
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    (out, truncated)
}

/// 去掉输出里对输入的单次原样回显：`cat` 这类进程会同时给出 input 与 echo。
///
/// 每条输入行最多按序消费一次回显（若预览末行被 `…` 截断则按前缀匹配一次）；
/// 回显之后的真实响应（含再次输出同文内容）仍然保留。
fn without_echoed_input(input_preview: &str, output: &str) -> String {
    let (input, truncated) = unescape_input(input_preview);
    let raw_lines: Vec<&str> = input.lines().collect();
    let last_index = raw_lines.len().saturating_sub(1);
    let mut pending: Vec<(&str, bool)> = raw_lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| (line.trim_end(), truncated && index == last_index))
        .filter(|(line, _)| !line.is_empty())
        .collect();
    if pending.is_empty() {
        return output.to_string();
    }
    let mut kept = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_end();
        if let Some(pos) = pending.iter().position(|(echo, prefix_match)| {
            if *prefix_match {
                trimmed.starts_with(echo)
            } else {
                trimmed == *echo
            }
        }) {
            pending.remove(pos);
            continue;
        }
        kept.push(line);
    }
    kept.join("\n")
}

/// 卡片的两块（参数 / 输入+输出），与 [`draw`] 共用。
fn sections(call: &ToolCallView, width: u16, folds: Folds) -> (Vec<Section>, Vec<Section>) {
    sections_with_group(call, width, folds, false)
}

fn sections_with_group(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    in_group: bool,
) -> (Vec<Section>, Vec<Section>) {
    let params = vec![param_section(call, !folds.body)];
    let mut output = Vec::new();
    match call.detail.as_deref() {
        Some(ToolDetailView::Command(view)) => {
            if view.state.is_running() {
                let can_background =
                    matches!(call.status, ToolStatus::Pending | ToolStatus::Running);
                output.push(Section::fixed(vec![Node::text(
                    text::agent::running_task_guide(can_background),
                    output_style(false),
                )]));
            } else if let Some(section) = output_section(
                &view.output_tail,
                width,
                !folds.output,
                view.truncated,
                view.dropped_bytes,
                in_group,
            ) {
                output.push(section);
            }
        }
        None if call.name == "exec_command"
            && matches!(call.status, ToolStatus::Pending | ToolStatus::Running) =>
        {
            output.push(Section::fixed(vec![Node::text(
                text::agent::TASK_OPEN_AND_BACKGROUND_GUIDE,
                output_style(false),
            )]));
        }
        Some(ToolDetailView::Interaction(view)) => {
            let input = if view.action == InteractionAction::SendInput {
                view.input_preview
                    .as_deref()
                    .filter(|input| !input.is_empty())
            } else {
                None
            };
            if let Some(input) = input {
                output.push(Section::new(
                    vec![Node::new(vec![
                        Segment::new(
                            format!("{} ", text::agent::INPUT_PREFIX),
                            style::agent_step_detail(),
                        ),
                        Segment::new(
                            single_line(input, SAMPLE_CHARS * DETAIL_MAX_ROWS),
                            output_style(folds.output),
                        ),
                    ])],
                    (!folds.output)
                        .then(|| Preview::head_tail(OUTPUT_PREVIEW_HEAD, OUTPUT_PREVIEW_TAIL)),
                ));
            }
            let body: Cow<'_, str> = match input {
                Some(input) => Cow::Owned(without_echoed_input(input, &view.output)),
                None => Cow::Borrowed(view.output.as_str()),
            };
            if let Some(section) = output_section(
                &body,
                width,
                !folds.output,
                view.truncated,
                view.dropped_bytes,
                in_group,
            ) {
                output.push(section);
            }
        }
        _ => {}
    }
    (params, output)
}

/// 绘制命令或交互卡片；推进的行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    folds: Folds,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    let verb: Cow<'static, str> = match call.detail.as_deref() {
        Some(ToolDetailView::Command(_)) => Cow::Borrowed(text::agent::VERB_EXEC_COMMAND),
        Some(ToolDetailView::Interaction(view)) => {
            Cow::Borrowed(text::agent::interaction_verb(view.action))
        }
        _ => Cow::Owned(verb_label(call)),
    };
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(call, rect.width, loading_frame, animating, &verb, None);
        super::put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let (params, output) = sections(call, rect.width, folds);
    let mut all = params;
    all.extend(output);
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&all, rect.width).rows,
    );
}

/// 合并组内调用体：跳过标题，状态与耗时已内联在命令行上。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    folds: Folds,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let (params, output) = sections_with_group(call, rect.width, folds, true);
    let mut all = params;
    all.extend(output);
    let mut layout = tree::layout_in_group_final(&all, rect.width, 1, last);
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
