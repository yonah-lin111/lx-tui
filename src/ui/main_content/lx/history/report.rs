//! 汇报块：子 agent 结束后在主消息流里显示的**工具卡片**。
//!
//! ```text
//! ▲ Subagent report · completed
//!   ├─ explorer · compact 的触发点
//!   └─ Report:
//!      report body preview line 1
//!      report body preview line 2
//!      … 8 more lines
//! ```
//!
//! 数据来自 `ChatMessageView.reports`；同一条内部 user 消息里的所有汇报各成一块。
//! 折叠预览固定 2 行，折叠与展开正文均采用思考块同款的压暗 markdown 格式；点击整块切换展开状态，槽位
//! `report:<agent_id>`。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::SubagentReportView;
use crate::ui::{style, text};

use super::super::Grid;
use super::{StepKind, StepMark, visible_row};
use crate::ui::main_content::lx::history::tool::{
    Segment, muted_markdown_lines, put_segments, segments_cols,
};

/// 汇报块**每次展开**追加的正文行数；展开上限按固定批次递增，
/// `… N more lines` 点击一次只追加一批（避免一次把整段报告铺满历史）。
const REPORT_EXPAND_ROWS: usize = 24;
/// 折叠态正文预览行数。
const REPORT_PREVIEW_ROWS: usize = 2;
/// 树体正文缩进（与 `└─` 前缀等宽）。
const BODY_INDENT: &str = "     ";

/// 汇报状态 → 标题方块。
fn report_mark(status: &str) -> StepMark {
    match status {
        "failed" => StepMark::Failed,
        "cancelled" => StepMark::Cancelled,
        _ => StepMark::Done,
    }
}

/// 标题动词颜色：失败红、取消黄，其余工具绿。
fn verb_style(status: &str) -> ratatui::style::Style {
    match status {
        "failed" => style::agent_fail(),
        "cancelled" => style::agent_warn(),
        _ => style::chat_tool_verb(),
    }
}

/// `Turing [explorer] · title`（shell 汇报渲染为 `shell · <command>`；无昵称时回退 `explorer · title`）。
fn agent_line(report: &SubagentReportView) -> String {
    if report.background_kind() == crate::chat::background_result::BackgroundResultKind::Preview {
        return if report.title.is_empty() {
            "preview".to_string()
        } else {
            format!("preview{}{}", text::agent::SPAWN_ROLE_SEP, report.title)
        };
    }
    if report.background_kind() == crate::chat::background_result::BackgroundResultKind::Shell {
        return if report.title.is_empty() {
            "shell".to_string()
        } else {
            format!("shell{}{}", text::agent::SPAWN_ROLE_SEP, report.title)
        };
    }
    let identity =
        crate::chat::agent::format_agent_identity(report.nickname.as_deref(), report.role.as_str());
    if report.title.is_empty() {
        identity
    } else {
        format!("{identity}{}{}", text::agent::SPAWN_ROLE_SEP, report.title)
    }
}

/// 极窄宽度下让出树体缩进，保证 `body_lines` 与 `draw` 的可用列宽恒一致。
fn body_indent(width: u16) -> u16 {
    let indent = u16::try_from(BODY_INDENT.len()).unwrap_or(5);
    if width > indent { indent } else { 0 }
}

/// 正文的物理行（压暗 markdown 已按宽度折行）。
fn body_lines(report: &SubagentReportView, width: u16) -> Vec<Vec<Segment>> {
    let body_width = width.saturating_sub(body_indent(width)).max(1);
    muted_markdown_lines(&report.body, body_width)
}

/// 当前折叠态/展开态实际显示的正文行与剩余行数。
struct BodyView {
    lines: Vec<Vec<Segment>>,
    remaining: usize,
}

fn body_view(
    report: &SubagentReportView,
    width: u16,
    expanded: bool,
    more_steps: usize,
) -> BodyView {
    let all = body_lines(report, width);
    let cap = if expanded {
        REPORT_EXPAND_ROWS.saturating_mul(more_steps.saturating_add(1))
    } else {
        REPORT_PREVIEW_ROWS
    };
    let shown = all.len().min(cap);
    BodyView {
        remaining: all.len().saturating_sub(shown),
        lines: all.into_iter().take(shown).collect(),
    }
}

/// 汇报块一次排版的结果：行数、提示行偏移与是否还能展开。
///
/// 快照构建原先分别调用 `rows` / `hint_row` / `has_more`，同一份 markdown 会被
/// 排版三次；这里一次算完，避免汇报较多的会话每次增量都重复全量折行。
pub(super) struct Measure {
    pub(super) rows: usize,
    pub(super) hint_row: Option<usize>,
    pub(super) has_more: bool,
    /// 每个物理行的文字列区间（相对卡片左缘，正文行已叠加缩进）；与 `rows` 等长。
    pub(super) cols: Vec<Option<(u16, u16)>>,
}

/// 汇报块的行数（宽度 0 时为 0）。
#[cfg(test)]
pub(super) fn rows(
    report: &SubagentReportView,
    width: u16,
    expanded: bool,
    more_steps: usize,
) -> usize {
    measure(report, width, expanded, more_steps).rows
}

/// `… N more lines` 在块内的相对行号；没有剩余或折叠态返回 None。
/// 供快照把这个提示行单独登记成「再展开一批」的点击面。
#[cfg(test)]
pub(super) fn hint_row(
    report: &SubagentReportView,
    width: u16,
    expanded: bool,
    more_steps: usize,
) -> Option<usize> {
    measure(report, width, expanded, more_steps).hint_row
}

pub(super) fn measure(
    report: &SubagentReportView,
    width: u16,
    expanded: bool,
    more_steps: usize,
) -> Measure {
    if width == 0 {
        return Measure {
            rows: 0,
            hint_row: None,
            has_more: false,
            cols: Vec::new(),
        };
    }
    let all = body_lines(report, width);
    let cap = if expanded {
        REPORT_EXPAND_ROWS.saturating_mul(more_steps.saturating_add(1))
    } else {
        REPORT_PREVIEW_ROWS
    };
    let shown = all.len().min(cap);
    let remaining = all.len().saturating_sub(shown);
    let body_label = usize::from(!all.is_empty());
    let hint_row = (expanded && remaining > 0).then_some(2 + body_label + shown);
    let indent = body_indent(width);
    let mut cols = vec![
        super::text_cols::segment_cols(&header_segments(report, width)),
        super::text_cols::segment_cols(&agent_segments(report, width, !all.is_empty())),
    ];
    if !all.is_empty() {
        cols.push(super::text_cols::segment_cols(&label_segments()));
    }
    cols.extend(all.iter().take(shown).map(|line| {
        super::text_cols::segment_cols(line)
            .map(|(start, end)| (indent.saturating_add(start), indent.saturating_add(end)))
    }));
    if remaining > 0 {
        let hint = text::agent::file_diff_more_lines(remaining);
        cols.push(
            super::text_cols::line_cols(&hint)
                .map(|(start, end)| (indent.saturating_add(start), indent.saturating_add(end))),
        );
    }
    Measure {
        rows: 2 + body_label + shown + usize::from(remaining > 0),
        hint_row,
        has_more: all.len() > REPORT_PREVIEW_ROWS,
        cols,
    }
}

/// 标题行分段：方块 + 动词 + 状态（宽度不够时省略状态）。
fn header_segments(report: &SubagentReportView, width: u16) -> Vec<Segment> {
    let mark = report_mark(&report.status);
    let verb = match report.background_kind() {
        crate::chat::background_result::BackgroundResultKind::Shell => {
            text::agent::VERB_TOOL_SHELL_REPORT
        }
        crate::chat::background_result::BackgroundResultKind::Preview => {
            text::agent::VERB_TOOL_PREVIEW_REPORT
        }
        _ => text::agent::VERB_TOOL_SUBAGENT_REPORT,
    };
    let mut header = vec![
        Segment::new(
            mark.segment(StepKind::Report, 0, false),
            mark.style(StepKind::Report, false),
        ),
        Segment::new(format!("{verb} "), verb_style(&report.status)),
    ];
    let status = format!("{}{}", text::LX_CHAT_TOOL_STATUS_SEP, report.status);
    let status_segment = Segment::new(status, style::agent_step_detail());
    if segments_cols(&header) + status_segment.cols() <= usize::from(width) {
        header.push(status_segment);
    }
    header
}

/// `├─ agent名 · title` 行；正文为空时改用收口连接符。
fn agent_segments(report: &SubagentReportView, width: u16, has_body: bool) -> Vec<Segment> {
    let line = agent_line(report);
    let connector = if has_body {
        text::agent::TREE_BRANCH
    } else {
        text::agent::TREE_LEAF
    };
    let mut detail = vec![
        Segment::new(connector, style::chat_notice_connector()),
        Segment::new(line.clone(), style::md_read_body()),
    ];
    let room = usize::from(width).saturating_sub(connector.width());
    if line.width() > room {
        detail[1] = Segment::new(
            crate::ui::text::truncate_to_width(&line, room),
            style::md_read_body(),
        );
    }
    detail
}

/// `└─ Report:` 标签行。
fn label_segments() -> Vec<Segment> {
    vec![
        Segment::new(
            text::agent::TREE_LEAF.to_string(),
            style::chat_notice_connector(),
        ),
        Segment::new(text::agent::REPORT_LABEL, style::muted()),
    ]
}

/// 绘制汇报块；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    report: &SubagentReportView,
    scroll: usize,
    row: &mut usize,
    _loading_frame: usize,
    _animating: bool,
    expanded: bool,
    more_steps: usize,
) {
    if rect.width == 0 {
        return;
    }
    let header = header_segments(report, rect.width);
    if let Some(y) = visible_row(rect, scroll, *row) {
        put_segments(grid, rect.x, y, rect.width, &header);
    }
    *row += 1;

    // `├─ agent名 · title`：后面还有 Report 正文时用分支，否则收口。
    let body = body_view(report, rect.width, expanded, more_steps);
    let detail = agent_segments(report, rect.width, !body.lines.is_empty());
    if let Some(y) = visible_row(rect, scroll, *row) {
        put_segments(grid, rect.x, y, rect.width, &detail);
    }
    *row += 1;

    if !body.lines.is_empty() {
        let label = label_segments();
        if let Some(y) = visible_row(rect, scroll, *row) {
            put_segments(grid, rect.x, y, rect.width, &label);
        }
        *row += 1;
    }

    let indent = body_indent(rect.width);
    let body_x = rect.x.saturating_add(indent);
    let body_width = rect.width.saturating_sub(indent);
    for line in &body.lines {
        if let Some(y) = visible_row(rect, scroll, *row) {
            put_segments(grid, body_x, y, body_width, line);
        }
        *row += 1;
    }
    if body.remaining > 0 {
        if let Some(y) = visible_row(rect, scroll, *row) {
            let hint = text::agent::file_diff_more_lines(body.remaining);
            grid.put_clipped(body_x, y, &hint, style::fold_hint(), body_width);
        }
        *row += 1;
    }
}

/// 正文是否还能展开（超过 2 行预览）。
#[cfg(test)]
pub(super) fn has_more(report: &SubagentReportView, width: u16) -> bool {
    measure(report, width, false, 0).has_more
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(body: &str) -> SubagentReportView {
        SubagentReportView {
            agent_id: "sub-1".into(),
            nickname: None,
            title: "test title".into(),
            role: crate::chat::agent::AgentRole::Explorer,
            status: "completed".into(),
            files_changed: 2,
            changed_paths: Vec::new(),
            duration_ms: Some(14_200),
            body: body.into(),
            delivered_at_ms: 1,
        }
    }

    #[test]
    fn zero_width_has_no_rows() {
        assert_eq!(rows(&report("body"), 0, false, 0), 0);
    }

    #[test]
    fn collapsed_preview_is_two_lines_and_shows_remainder() {
        let report = report("line one\nline two\nline three\nline four");
        assert_eq!(
            rows(&report, 60, false, 0),
            6,
            "标题 + 链接 + Report + 2 行 + 剩余行"
        );
        assert!(rows(&report, 60, true, 0) > 6);
        assert!(has_more(&report, 60));
    }

    #[test]
    fn expanded_report_expands_in_fixed_batches() {
        let body = (0..60)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let report = report(&body);
        assert_eq!(
            hint_row(&report, 60, false, 0),
            None,
            "折叠态没有更多点击面"
        );
        assert_eq!(hint_row(&report, 60, true, 0), Some(27), "首批 24 行");
        assert_eq!(rows(&report, 60, true, 0), 28);
        assert_eq!(hint_row(&report, 60, true, 1), Some(51), "第二批再 24 行");
        assert_eq!(rows(&report, 60, true, 1), 52);
        assert_eq!(hint_row(&report, 60, true, 2), None, "全部展开后提示消失");
        assert_eq!(rows(&report, 60, true, 2), 63);
    }

    #[test]
    fn short_body_has_no_remainder_hint() {
        let report = report("line one");
        assert_eq!(rows(&report, 60, false, 0), 4);
        assert!(!has_more(&report, 60));
    }

    #[test]
    fn empty_body_is_title_and_link_only() {
        assert_eq!(rows(&report(""), 60, false, 0), 2);
    }

    #[test]
    fn summary_uses_the_subagent_title() {
        let line = agent_line(&report("body"));
        assert!(
            line.contains("test title"),
            "汇报头必须带自己的标题：{line}"
        );
        assert!(!line.contains("任务提示词"), "{line}");
    }

    #[test]
    fn nickname_renders_in_the_report_header() {
        let report = SubagentReportView {
            nickname: Some("Curie".into()),
            ..report("body")
        };
        let area = Rect::new(0, 0, 60, 10);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, area, &report, 0, &mut row, 0, false, false, 0);
        let header: String = (0..60).map(|x| grid.cell(x, 1).ch).collect();
        assert!(
            header.contains("Curie [explorer] · test title"),
            "汇报头显示昵称与角色：{header}"
        );
    }

    #[test]
    fn renders_as_a_report_card_with_triangle_title() {
        let report = report("line one\nline two\nline three");
        let area = Rect::new(0, 0, 60, 20);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, area, &report, 0, &mut row, 0, false, false, 0);
        let text: String = (0..60).map(|x| grid.cell(x, 0).ch).collect();
        assert!(
            text.contains(text::agent::VERB_TOOL_SUBAGENT_REPORT),
            "{text}"
        );
        assert!(
            text.contains(text::agent::STEP_MARK_TRIANGLE_FILLED),
            "{text}"
        );
        assert!(
            !text.contains(text::agent::STEP_MARK_FILLED),
            "汇报块不再使用工具方块：{text}"
        );
        let detail: String = (0..60).map(|x| grid.cell(x, 1).ch).collect();
        assert!(detail.contains("explorer · test title"), "{detail}");
        // `Report:` 标签保持 `style::muted()`，Markdown 正文采用 Crisp Slate 冷岩板灰叠加 `DIM`（均不升为亮白默认前景）。
        let muted_body = style::md_read_body().patch(style::muted());
        assert_eq!(grid.cell(5, 2).style, style::muted());
        assert_eq!(grid.cell(5, 3).style, muted_body);
        let mut expanded_grid = Grid::new(area);
        let mut expanded_row = 0;
        draw(
            &mut expanded_grid,
            area,
            &report,
            0,
            &mut expanded_row,
            0,
            false,
            true,
            0,
        );
        assert_eq!(expanded_grid.cell(5, 2).style, style::muted());
        assert_eq!(expanded_grid.cell(5, 3).style, muted_body);
        // 极窄宽度（<= 5 列）让出缩进，正文仍写进网格且行数与 measure 一致。
        let narrow_area = Rect::new(0, 0, 4, 20);
        let mut narrow_grid = Grid::new(narrow_area);
        let mut narrow_row = 0;
        draw(
            &mut narrow_grid,
            narrow_area,
            &report,
            0,
            &mut narrow_row,
            0,
            false,
            false,
            0,
        );
        assert_eq!(narrow_row, rows(&report, 4, false, 0));
        let narrow_body: String = (0..4).map(|x| narrow_grid.cell(x, 3).ch).collect();
        assert!(
            !narrow_body.trim().is_empty(),
            "极窄宽度正文可见：{narrow_body:?}"
        );
    }

    #[test]
    fn report_body_preserves_muted_markdown_syntax_styles_when_expanded() {
        let report = report("plain `inline_code` tail");
        let area = Rect::new(0, 0, 60, 10);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, area, &report, 0, &mut row, 0, false, true, 0);
        assert_eq!(row, rows(&report, 60, true, 0));
        // 第 3 行（y=3）是正文首行：`plain inline_code tail`（反引号被折叠，保留压暗行内代码色）。
        let line_text: String = (5..40).map(|x| grid.cell(x, 3).ch).collect();
        assert!(
            line_text.starts_with("plain inline_code tail"),
            "{line_text}"
        );
        assert_eq!(
            grid.cell(5, 3).style,
            style::md_read_body().patch(style::muted()),
            "普通文本段为 Crisp Slate 冷岩板灰叠加 dim"
        );
        assert_eq!(
            grid.cell(5 + 6, 3).style,
            style::md_read_inline_code().patch(style::muted()),
            "行内代码保留语法色并叠加 dim"
        );
    }

    #[test]
    fn shell_report_renders_shell_verb_and_command_line() {
        let report = SubagentReportView::shell_report(
            42,
            "cargo test (exit 0)".into(),
            "completed".into(),
            Some(1200),
            "test result: ok.".into(),
            1,
        );
        let header: String = header_segments(&report, 60)
            .into_iter()
            .map(|seg| seg.text)
            .collect();
        assert!(
            header.contains(text::agent::VERB_TOOL_SHELL_REPORT),
            "{header}"
        );
        assert_eq!(agent_line(&report), "shell · cargo test (exit 0)");
    }
}
