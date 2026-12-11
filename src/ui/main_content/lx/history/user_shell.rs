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

/// 标题右侧状态：`Running` / `exit 2 · 1.2s`。
fn title_status(shell: &UserShellView) -> String {
    if shell.is_running() {
        return text::agent::STATE_RUNNING.to_string();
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
mod tests {
    use super::*;
    use crate::app::state::ProcessStateView;

    fn shell(output: &str, state: ProcessStateView) -> UserShellView {
        UserShellView {
            command: "printf hello".into(),
            cwd: "/repo".into(),
            shell: "/bin/zsh".into(),
            state,
            exit_code: state.exit_code(),
            duration_ms: Some(1_200),
            output: output.into(),
            output_start: 0,
            output_end: output.len() as u64,
            dropped_bytes: 0,
            truncated: false,
            runtime_epoch: None,
            process_id: None,
            revision: 1,
            backgrounded: false,
        }
    }

    fn folds(body: bool, output: bool) -> Folds {
        Folds { body, output }
    }

    #[test]
    fn wrapped_params_columns_follow_the_combined_layout() {
        let mut shell = shell("out", ProcessStateView::Exited { code: Some(0) });
        shell.command = format!("echo {}", "x".repeat(80));
        let blocks = blocks(&shell, 40, folds(true, true));
        assert!(blocks.params >= 2, "long command must wrap");
        assert_eq!(
            blocks.params_cols[1].map(|(start, _)| start),
            Some(2),
            "continuation row must include the `│` prefix"
        );
    }

    #[test]
    fn running_guide_shows_ctrl_b_hint_only_in_foreground() {
        let fg = shell("", ProcessStateView::Running);
        let fg_text: String = body_layout(&fg, 80, folds(false, false))
            .rows
            .iter()
            .flat_map(|row| row.segments.iter().map(|seg| seg.text.as_str()))
            .collect();
        assert!(
            fg_text.contains(text::agent::CTRL_B_BACKGROUND_HINT),
            "前台运行中必须显示 ctrl+b 后台快捷键说明：{fg_text}"
        );

        let mut bg = fg;
        bg.backgrounded = true;
        let bg_text: String = body_layout(&bg, 80, folds(false, false))
            .rows
            .iter()
            .flat_map(|row| row.segments.iter().map(|seg| seg.text.as_str()))
            .collect();
        assert!(bg_text.contains(text::agent::TASK_OPEN_GUIDE));
        assert!(
            !bg_text.contains(text::agent::CTRL_B_BACKGROUND_HINT),
            "已转入后台后应隐去 ctrl+b 提示：{bg_text}"
        );
    }

    #[test]
    fn header_mark_uses_diamond_glyphs_like_system_events() {
        let running = shell("", ProcessStateView::Running);
        assert_eq!(
            header_mark(&running, 0, true).0,
            text::agent::STEP_MARK_DIAMOND_FILLED
        );
        assert_eq!(
            header_mark(&running, text::agent::STEP_BREATH_TICKS, true).0,
            text::agent::STEP_MARK_DIAMOND_HOLLOW
        );
        let done = shell("ok", ProcessStateView::Exited { code: Some(0) });
        assert_eq!(
            header_mark(&done, 0, false).0,
            text::agent::STEP_MARK_DIAMOND_FILLED
        );
    }

    /// 把卡片绘制进网格并按行取文本。
    fn text_of(shell: &UserShellView, width: u16, folds: Folds) -> Vec<String> {
        let height = rows(shell, width, 0, false, folds).max(1) as u16;
        let area = Rect::new(0, 0, width, height);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, area, 0, &mut row, shell, 0, false, folds);
        assert_eq!(row, rows(shell, width, 0, false, folds));
        (0..height)
            .map(|y| {
                let mut line = String::new();
                for x in 0..width {
                    let glyph = grid.cell(x, y);
                    if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                        line.push(glyph.ch);
                    }
                }
                line.trim_end().to_string()
            })
            .collect()
    }

    #[test]
    fn title_shows_exit_status_and_duration() {
        let shell = shell("", ProcessStateView::Exited { code: Some(2) });
        let text = text_of(&shell, 40, folds(false, false));
        assert!(text[0].contains("You run command"), "{text:?}");
        assert!(text[0].contains("exit 2"), "状态在标题右侧：{text:?}");
        assert!(text[0].contains("1.2s"), "耗时在标题右侧：{text:?}");
        assert!(
            text.iter().any(|line| line.contains("$ printf hello")),
            "{text:?}"
        );
    }

    #[test]
    fn preview_keeps_head_tail_and_marks_omitted_lines() {
        let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
        let shell = shell(&output, ProcessStateView::Exited { code: Some(0) });
        let text = text_of(&shell, 40, folds(false, false));
        assert!(text.iter().any(|line| line.contains("line 0")), "{text:?}");
        assert!(text.iter().any(|line| line.contains("line 19")), "{text:?}");
        assert!(
            text.iter()
                .any(|line| line.contains("more lines") || line.contains("lines omitted")),
            "{text:?}"
        );
        let output_rows = text
            .iter()
            .filter(|line| {
                line.trim_start_matches([' ', '│', '└', '├', '─'])
                    .starts_with("line ")
            })
            .count();
        assert_eq!(output_rows, PREVIEW_HEAD + PREVIEW_TAIL, "{text:?}");
    }

    #[test]
    fn running_and_finished_use_distinct_labels() {
        let running = shell("", ProcessStateView::Running);
        let done = shell("", ProcessStateView::Exited { code: Some(0) });
        let running_text = text_of(&running, 40, folds(false, false));
        let done_text = text_of(&done, 40, folds(false, false));
        assert!(running_text[0].contains("Running"));
        assert!(done_text[0].contains("You run command"));
        assert!(
            running_text
                .iter()
                .any(|line| line.contains(text::agent::TASK_OPEN_GUIDE)),
            "{running_text:?}"
        );
        assert!(!running_text.iter().any(|line| line.contains("line 0")));
        assert!(done_text.iter().any(|line| line.contains("(no output)")));
        assert!(!done_text[0].contains("Running"), "终态不得残留运行文案");
    }

    #[test]
    fn long_lines_wrap_inside_width() {
        let shell = shell(&"x".repeat(200), ProcessStateView::Exited { code: Some(0) });
        for line in text_of(&shell, 20, folds(false, false)) {
            assert!(display_width(&line) <= 20, "行不得超宽: {line:?}");
        }
    }

    /// 极窄宽度：标题尾部省略，树体让出连接符列后仍不越界。
    #[test]
    fn narrow_width_truncates_title_and_keeps_tree_within_bounds() {
        let shell = shell("output", ProcessStateView::Exited { code: Some(2) });
        for width in [1u16, 4, 8, 12] {
            let text = text_of(&shell, width, folds(false, false));
            assert!(
                text[0].starts_with('◆'),
                "宽度 {width} 下标题仍须保留菱形标记: {text:?}"
            );
            for line in &text {
                assert!(display_width(line) <= usize::from(width), "{line:?}");
            }
        }
    }

    #[test]
    fn expanded_shows_full_saved_output_and_rows_grow() {
        let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
        let shell = shell(&output, ProcessStateView::Exited { code: Some(0) });
        assert!(output_expandable(&shell, 40));
        let collapsed = rows(&shell, 40, 0, false, folds(false, false));
        let expanded = rows(&shell, 40, 0, false, folds(false, true));
        assert!(expanded > collapsed);
        let text = text_of(&shell, 40, folds(false, true));
        assert!(!text.iter().any(|line| line.contains("more lines")));
        assert_eq!(
            text.iter().filter(|line| line.contains("line ")).count(),
            20
        );
    }

    /// 参数区与输出区各自独立折叠：展开参数不动输出，展开输出不动参数。
    #[test]
    fn params_and_output_fold_independently() {
        let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
        let mut view = shell(&output, ProcessStateView::Exited { code: Some(0) });
        view.command = format!("echo {}", "y".repeat(200));
        assert!(params_expandable(&view, 40));
        let collapsed = rows(&view, 40, 0, false, folds(false, false));
        let params_only = rows(&view, 40, 0, false, folds(true, false));
        let output_only = rows(&view, 40, 0, false, folds(false, true));
        assert!(params_only > collapsed);
        assert!(output_only > collapsed);
        assert_ne!(params_only, output_only);
    }

    /// 短输出（没达到折叠额度）不登记点击面。
    #[test]
    fn short_output_has_no_click_face() {
        let shell = shell("one\ntwo\n", ProcessStateView::Exited { code: Some(0) });
        let regions = regions(&shell, 40, folds(false, false));
        let output = regions
            .iter()
            .find(|region| region.section == CardSection::Output)
            .expect("输出区");
        assert!(!output.clickable, "短输出没有可展开内容");
    }

    /// 参数恒为浅黄；输出折叠与展开均采用压暗 markdown（普通文本恒 dim，行内代码带压暗语法色）。
    #[test]
    fn params_stay_light_yellow_and_output_follows_expanded_only() {
        let output: String = (0..20).map(|n| format!("line {n} `code_{n}`\n")).collect();
        let shell = shell(&output, ProcessStateView::Exited { code: Some(0) });
        let dim = body_layout(&shell, 40, folds(false, false));
        let output_expanded = body_layout(&shell, 40, folds(false, true));
        let param_style = |layout: &tree::Layout| {
            layout
                .rows
                .iter()
                .flat_map(|row| row.segments.iter())
                .find(|segment| segment.text.contains("$ "))
                .map(|segment| segment.style)
                .expect("参数段")
        };
        assert_eq!(param_style(&dim), style::chat_tool_param());
        assert_eq!(param_style(&output_expanded), style::chat_tool_param());
        let out_style = |layout: &tree::Layout| {
            layout
                .rows
                .iter()
                .flat_map(|row| row.segments.iter())
                .find(|segment| segment.text.contains("line 0"))
                .map(|segment| segment.style)
                .expect("输出段")
        };
        let code_style = |layout: &tree::Layout| {
            layout
                .rows
                .iter()
                .flat_map(|row| row.segments.iter())
                .find(|segment| segment.text == "code_0")
                .map(|segment| segment.style)
                .expect("行内代码段")
        };
        let muted_body = style::md_read_body().patch(style::muted());
        assert_eq!(out_style(&dim), muted_body, "折叠输出恒为冷岩板灰 + dim");
        assert_eq!(
            out_style(&output_expanded),
            muted_body,
            "展开的输出普通文本仍保持冷岩板灰 + dim"
        );
        assert_eq!(
            code_style(&output_expanded),
            style::md_read_inline_code().patch(style::muted()),
            "展开的输出保留压暗 markdown 行内代码色"
        );
    }

    #[test]
    fn failed_command_is_marked_failed() {
        let shell = shell("", ProcessStateView::Failed);
        let text = text_of(&shell, 40, folds(false, false));
        assert!(text[0].contains("You run command"));
        let area = Rect::new(0, 0, 40, 10);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(
            &mut grid,
            area,
            0,
            &mut row,
            &shell,
            0,
            false,
            folds(false, false),
        );
        assert_eq!(grid.cell(0, 0).style.fg, style::agent_fail().fg);
    }

    #[test]
    fn stopped_command_does_not_use_success_mark() {
        let ok = shell("", ProcessStateView::Exited { code: Some(0) });
        let stopped = shell("", ProcessStateView::Stopped);
        let (_, ok_style) = header_mark(&ok, 0, false);
        let (_, stopped_style) = header_mark(&stopped, 0, false);
        assert_ne!(ok_style, stopped_style, "主动停止不是成功");
        assert_eq!(stopped_style, style::agent_warn());
    }

    #[test]
    fn dropped_bytes_is_a_separate_fact_node() {
        let mut shell = shell("out\n", ProcessStateView::Exited { code: Some(0) });
        shell.truncated = true;
        shell.dropped_bytes = 512;
        let text = text_of(&shell, 50, folds(false, false));
        assert!(
            text.iter()
                .any(|line| line.contains("512 earlier bytes dropped")),
            "{text:?}"
        );
        assert!(
            !text.iter().any(|line| line.contains("more lines")),
            "{text:?}"
        );
    }
}
