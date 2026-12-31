//! `ask` 卡片：标题（方块 + 动词 + 状态）+ 每题问答节点。
//!
//! ```text
//! ■ Ask · 2 questions
//!   ├─ Q1: 你要哪种布局？
//!   │  A1: 双栏
//!   └─ Q2: 深色还是浅色？
//!      A2: 深色, 用青色
//! ```
//!
//! - 运行中只写 `waiting for you`：参数还在流式接收，不解析、不猜题数；
//! - 每题是一块多行节点：直接显示 `Qn: 题干` 与 `An: 答案`，不显示弹窗 tab 短标签（`header`）；
//! - **永不展示 preview**：字符画只服务于决策现场，历史里是噪音；
//! - `rows` 与 `draw` 必须严格同源（`history::layout` 与 `render` 共用）。

use ratatui::layout::Rect;

use crate::app::state::{AskDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::style;
use crate::ui::text::agent as a;

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{Segment, header_with_verb, put_segments, single_line, title_rows};

/// 单行文本取样上限（限住超长答案的每帧成本）。
const SAMPLE_CHARS: usize = 512;

/// 每题一块：`Qn: 题干` + `An: 答案`（不显示弹窗 tab 标签，仅在题干为空时回退 `header`）。
fn nodes(view: &AskDetailView) -> Vec<Node> {
    let mut nodes: Vec<Node> = view
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let prompt = if question.question.trim().is_empty() {
                &question.header
            } else {
                &question.question
            };
            let (answers, answer_style) = if question.answers.is_empty() {
                (a::ASK_NO_ANSWER.to_string(), style::chat_ask_no_answer())
            } else {
                (
                    question
                        .answers
                        .iter()
                        .map(|answer| single_line(answer, SAMPLE_CHARS))
                        .collect::<Vec<_>>()
                        .join(", "),
                    style::chat_ask_answer_text(),
                )
            };
            let mut lines = vec![
                vec![
                    Segment::new(
                        a::ask_question_prefix(index),
                        style::chat_ask_question_prefix(),
                    ),
                    Segment::new(
                        single_line(prompt, SAMPLE_CHARS),
                        style::chat_ask_question_text(),
                    ),
                ],
                vec![
                    Segment::new(a::ask_answer_prefix(index), style::chat_ask_answer_prefix()),
                    Segment::new(answers, answer_style),
                ],
            ];
            if let Some(note) = question
                .note
                .as_deref()
                .map(str::trim)
                .filter(|note| !note.is_empty())
            {
                lines.push(vec![
                    Segment::new(a::ASK_NOTE_PREFIX, style::muted()),
                    Segment::new(single_line(note, SAMPLE_CHARS), style::agent_step_detail()),
                ]);
            }
            Node::block(lines)
        })
        .collect();
    if let Some(overall) = view
        .overall_note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
    {
        nodes.push(Node::block(vec![vec![
            Segment::new(format!("{}: ", a::ASK_OVERALL_NOTE_HEADER), style::muted()),
            Segment::new(
                single_line(overall, SAMPLE_CHARS),
                style::agent_step_detail(),
            ),
        ]]));
    }
    nodes
}

/// 未结算但已失败/中断时的单行错误节点（绝不暴露裸 JSON）。
fn fallback_error_nodes(call: &ToolCallView) -> Option<Vec<Node>> {
    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        return None;
    }
    let err = call
        .error
        .as_deref()
        .map(|s| single_line(s, 140))
        .filter(|s| !s.is_empty())?;
    let item_style = match call.status {
        ToolStatus::Failed => style::agent_fail(),
        _ => style::agent_step_detail(),
    };
    Some(vec![Node::text(err, item_style)])
}

/// 卡片占用的渲染行数；与 [`draw`] 严格相等。
pub(super) fn rows(call: &ToolCallView, width: u16, _expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    let Some(ToolDetailView::Ask(view)) = call.detail.as_deref() else {
        let extra = fallback_error_nodes(call)
            .map(|items| tree::layout(&[Section::fixed(items)], width).rows.len())
            .unwrap_or(0);
        return title_rows() + extra;
    };
    title_rows()
        + tree::layout(&[Section::fixed(nodes(view))], width)
            .rows
            .len()
}

/// 标题状态：运行中 `waiting for you`，完成态 `2 questions`。
pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
    let running = matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    );
    if running {
        return Some(a::ASK_WAITING.to_string());
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::Ask(view)) => {
            if view.pending {
                Some(a::ASK_ASYNC_PENDING.to_string())
            } else {
                Some(a::ask_question_count(view.questions.len()))
            }
        }
        _ => None,
    }
}

/// 绘制卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    animating: bool,
    _expanded: bool,
) {
    let width = rect.width;
    if width == 0 {
        return;
    }
    let view = match call.detail.as_deref() {
        Some(ToolDetailView::Ask(view)) => Some(view),
        _ => None,
    };
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            a::VERB_TOOL_ASK,
            status_of(call),
        );
        put_segments(grid, rect.x, y, width, &segments);
    }
    *row_index += 1;
    let Some(view) = view else {
        if let Some(items) = fallback_error_nodes(call) {
            tree::draw(
                grid,
                rect,
                scroll,
                row_index,
                &tree::layout(&[Section::fixed(items)], width).rows,
            );
        }
        return;
    };
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&[Section::fixed(nodes(view))], width).rows,
    );
}

/// `ask` 不合并；保留入口以穷尽分派，实际不会被组内调用。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let Some(ToolDetailView::Ask(view)) = call.detail.as_deref() else {
        return;
    };
    let mut layout = tree::layout(&[Section::fixed(nodes(view))], rect.width);
    tree::decorate_group_call(&mut layout.rows, call, status_of(call), rect.width);
    tree::apply_group_connector(&mut layout.rows, last);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
