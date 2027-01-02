//! 本地命令卡片：标题状态、命令与输出预览。
//!
//! 与工具步骤共用同一套树体语法（[`tree`]，`├─` / `│` / `└─`）：
//!
//! ```text
//! ◆ You run command · exit 2 · 1.2s
//!   ├─ $ cargo test
//!   └─ error[E0308]: mismatched…
//!      … 18 more lines
//! ```
//!
//! - 退出状态与耗时在**标题右侧**，不再占树体行；
//! - **两个可独立折叠的区域**：命令参数与命令输出各有展开状态；
//! - 输出正文是一块多行节点：首行 `└─`，其余行左对齐；
//! - 折叠与展开态均采用思考块同款的压暗 markdown 格式（没有整行灰底，也不随展开或鼠标悬停变亮白前景）；
//! - **运行中（长任务）只给一行引导**：命令 + `open task panel · live output`；
//! - 输出被丢弃（`dropped_bytes`）是执行事实，附在输出块末尾，不混进 UI 省略行数。

use ratatui::layout::Rect;
use ratatui::style::Style;
#[cfg(test)]
use unicode_width::UnicodeWidthChar;

use crate::app::state::{CardSection, UserShellView};
use crate::ui::{style, text};

use super::CardCols;
use super::tool::tree::{self, Node, Preview, Section};
use super::tool::{
    Folds, Segment, muted_markdown_lines, output_style, put_segments, sample_markdown_source,
    segments_cols,
};
use super::{Grid, truncate_with_ellipsis, visible_row};

/// 折叠态保留的真实输出行数：首 3 + 尾 2（提示行另占一行）。
const PREVIEW_HEAD: usize = 3;
const PREVIEW_TAIL: usize = 2;
/// 命令参数折叠态保留的物理行数。
const PARAM_PREVIEW: usize = 2;

/// 树体两块的行数与逐行文字列区间（标题之外）：命令参数与输出。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    pub params: usize,
    pub output: usize,
    pub params_cols: Vec<Option<(u16, u16)>>,
    pub output_cols: Vec<Option<(u16, u16)>>,
}

/// 标题右侧状态：`running` / `exit 2 · 1.2s`。
fn title_status(shell: &UserShellView) -> String {
    if shell.is_running() {
        return text::tool_status_label(crate::app::state::ToolStatus::Running).to_string();
    }
    let mut parts = vec![text::agent::proc_exit_label(shell.state)];
    if let Some(duration) = shell.duration_ms {
        parts.push(text::agent::duration_label(duration));
    }
    parts.join(text::LX_CHAT_TOOL_STATUS_SEP)
}

/// 命令参数块：`$ 命令`；运行中把引导语作为同一节点的续行。
fn param_section(shell: &UserShellView, folded: bool) -> Section {
    let mut lines = vec![vec![Segment::new(
        format!("$ {}", shell.command),
        style::chat_tool_param(),
    )]];
    if shell.is_running() {
        lines.push(vec![Segment::new(
            text::agent::running_task_guide(shell.is_foreground_running()),
            output_style(false),
        )]);
    }
    Section::new(
        vec![Node::block(lines)],
        folded.then(|| Preview::head(PARAM_PREVIEW)),
    )
}

/// 输出块：整块一个多行节点；折叠首尾预览；丢弃字节作为块内续行。
fn output_section(shell: &UserShellView, width: u16, folded: bool) -> Option<Section> {
    if shell.is_running() {
        return None;
    }
    let body_width = u16::try_from(tree::content_width(width)).unwrap_or(u16::MAX);
    let sampled = sample_markdown_source(&shell.output);
    let rows = muted_markdown_lines(&sampled, body_width);
    let mut lines: Vec<Vec<Segment>> = if rows.is_empty() {
        vec![vec![Segment::new(
            text::LX_SHELL_NO_OUTPUT,
            output_style(!folded),
        )]]
    } else {
        rows
    };
    if shell.output_truncated() {
        lines.push(vec![Segment::new(
            text::agent::dropped_bytes_label(shell.dropped_bytes),
            style::agent_warn(),
        )]);
    }
    Some(Section::new(
        vec![Node::block(lines)],
        folded.then(|| Preview::head_tail(PREVIEW_HEAD, PREVIEW_TAIL)),
    ))
}

/// 卡片的两块（参数 / 输出）。
fn sections(shell: &UserShellView, width: u16, folds: Folds) -> (Vec<Section>, Vec<Section>) {
    let params = vec![param_section(shell, !folds.body)];
    let output = output_section(shell, width, !folds.output)
        .into_iter()
        .collect();
    (params, output)
}

/// 树体布局（不含标题行）。
fn body_layout(shell: &UserShellView, width: u16, folds: Folds) -> tree::Layout {
    let (params, output) = sections(shell, width, folds);
    let mut all = params;
    all.extend(output);
    tree::layout(&all, width)
}

/// 卡片占用的渲染行数。
pub fn rows(
    shell: &UserShellView,
    width: u16,
    loading_frame: usize,
    animating: bool,
    folds: Folds,
) -> usize {
    let _ = (loading_frame, animating);
    if width == 0 {
        return 0;
    }
    1 + body_layout(shell, width, folds).rows.len()
}

/// 树体两块各自的高度（布局/命中共用）。
pub fn blocks(shell: &UserShellView, width: u16, folds: Folds) -> Blocks {
    if width == 0 {
        return Blocks::default();
    }
    // 列区间必须和绘制共用合并后的布局：参数区后面还有输出时，续行画 `│`
    // 而不是空白，分段 layout 会让列起点偏差。
    let layout = body_layout(shell, width, folds);
    let params = layout
        .node_rows
        .get(1)
        .copied()
        .unwrap_or(layout.rows.len());
    let mut cols = layout.row_cols();
    let output_cols = cols.split_off(params);
    Blocks {
        params,
        output: layout.rows.len().saturating_sub(params),
        params_cols: cols,
        output_cols,
    }
}

/// 卡片内的一个交互区域（行偏移相对卡片首行，标题行是偏移 0）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub section: CardSection,
    pub offset: usize,
    pub rows: usize,
    pub cols: CardCols,
    pub clickable: bool,
}

/// 卡片的可交互区域：运行中所有区域都打开面板；终态参数/输出各自独立折叠。
pub fn regions(shell: &UserShellView, width: u16, folds: Folds) -> Vec<Region> {
    let blocks = blocks(shell, width, folds);
    let params_end = 1 + blocks.params;
    if shell.is_running() {
        let mut out = vec![Region {
            section: CardSection::Body,
            offset: 0,
            rows: params_end,
            cols: CardCols::Full,
            clickable: true,
        }];
        if blocks.output > 0 {
            out.push(Region {
                section: CardSection::Output,
                offset: params_end,
                rows: blocks.output,
                cols: CardCols::Full,
                clickable: true,
            });
        }
        return out;
    }
    let mut out = vec![Region {
        section: CardSection::Body,
        offset: 1,
        rows: blocks.params,
        cols: CardCols::Text(blocks.params_cols),
        clickable: params_expandable(shell, width),
    }];
    if blocks.output > 0 {
        out.push(Region {
            section: CardSection::Output,
            offset: params_end,
            rows: blocks.output,
            cols: CardCols::Text(blocks.output_cols),
            clickable: output_expandable(shell, width),
        });
    }
    out
}

/// 命令参数区展开后是否**真的多出内容**。
pub fn params_expandable(shell: &UserShellView, width: u16) -> bool {
    width > 0 && tree::layout(&[param_section(shell, true)], width).hidden > 0
}

/// 输出区展开后是否**真的多出内容**。
pub fn output_expandable(shell: &UserShellView, width: u16) -> bool {
    if shell.is_running() || width == 0 {
        return false;
    }
    output_section(shell, width, true)
        .is_some_and(|section| tree::layout(&[section], width).hidden > 0)
}

/// 绘制卡片并推进 `row_index`。
#[allow(clippy::too_many_arguments)]
pub fn draw(
    grid: &mut Grid,
    content: Rect,
    scroll: usize,
    row_index: &mut usize,
    shell: &UserShellView,
    loading_frame: usize,
    animating: bool,
    folds: Folds,
) {
    if content.width == 0 {
        return;
    }
    let (mark, mark_style) = header_mark(shell, loading_frame, animating);
    let label = if shell.is_running() {
        text::LX_SHELL_RUNNING
    } else {
        text::LX_SHELL_COMMAND
    };
    if let Some(y) = visible_row(content, scroll, *row_index) {
        let title = format!("{mark} {label}");
        let mut segments = vec![Segment::new(title.clone(), mark_style)];
        let tail = Segment::new(
            format!("{}{}", text::LX_CHAT_TOOL_STATUS_SEP, title_status(shell)),
            style::agent_step_detail(),
        );
        if segments_cols(&segments) + tail.cols() <= usize::from(content.width) {
            segments.push(tail);
        }
        if segments_cols(&segments) > usize::from(content.width) {
            let trimmed = if content.width < 2 {
                title.chars().take(1).collect()
            } else {
                truncate_with_ellipsis(&title, usize::from(content.width))
            };
            segments = vec![Segment::new(trimmed, mark_style)];
        }
        put_segments(grid, content.x, y, content.width, &segments);
    }
    *row_index += 1;
    tree::draw(
        grid,
        content,
        scroll,
        row_index,
        &body_layout(shell, content.width, folds).rows,
    );
}

/// 标题菱形与颜色（与系统事件卡统一）：运行中橙/呼吸，失败红，主动停止警告色，正常结束绿。
fn header_mark(shell: &UserShellView, loading_frame: usize, animating: bool) -> (char, Style) {
    if shell.is_running() {
        let filled =
            !animating || (loading_frame / text::agent::STEP_BREATH_TICKS).is_multiple_of(2);
        let glyph = if filled {
            text::agent::STEP_MARK_DIAMOND_FILLED
        } else {
            text::agent::STEP_MARK_DIAMOND_HOLLOW
        };
        return (glyph, style::chat_step_mark_alive());
    }
    if shell.is_failed() {
        return (text::agent::STEP_MARK_DIAMOND_FILLED, style::agent_fail());
    }
    // 用户主动停止不是成功：绿色勾会让标题与底部 `stopped` 自相矛盾。
    if matches!(shell.state, crate::app::state::ProcessStateView::Stopped) {
        return (text::agent::STEP_MARK_DIAMOND_FILLED, style::agent_warn());
    }
    (text::agent::STEP_MARK_DIAMOND_FILLED, style::agent_ok())
}

/// 输出行的显示宽度（测试用）。
#[cfg(test)]
pub fn display_width(value: &str) -> usize {
    value.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

#[cfg(test)]
mod tests;
