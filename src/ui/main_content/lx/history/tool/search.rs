//! `search` 工具卡片：标题 + 摘要节点 + 可复制、可展开的命中行。
//!
//! ```text
//! ■ Search
//!   ├─ "pattern" in src (3 matches)
//!   └─ src/foo.rs:12: matching line
//!      src/bar.rs:7: another line
//!      … 8 more lines
//! ```
//!
//! - 标题保持纯净 `■ Search`（失败/中断/取消由 `header_with_mark` 自动附带状态）；
//! - 首节点统一为 `"pattern" in path (N matches)`（失败/中断时为 `"pattern" in path — <error>` 且不铺命中行）；
//! - 命中行就是普通网格文本，历史区的拖拽选区/Ctrl+C 与命令输出同源；
//! - 合成的行尾 `…[truncated]` 不进入可见行：超长行只由 `line_truncated`
//!   元数据追加一个 `…`，不伪造成正文；
//! - 结果级 `truncated` 在折叠提示行末尾追加 `[truncated]`（`… N more lines [truncated]`）。

use ratatui::layout::Rect;
#[cfg(test)]
use ratatui::style::Style;

use crate::app::state::{SearchDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::file_summary;
use super::tree::{self, Node, Preview, Section};
use super::{
    Segment, TEXT_SAMPLE_CHARS, header_with_verb, output_style, put_segments, single_line,
};

/// 折叠态命中行最多显示的物理行数。
const MATCH_PREVIEW_ROWS: usize = 2;

/// 搜索卡片的全部物理行（标题行除外）。
struct SearchLayout {
    layout: tree::Layout,
}

fn hit_line(hit: &crate::app::state::SearchMatchView, expanded: bool) -> Vec<Segment> {
    let path = single_line(&hit.path, TEXT_SAMPLE_CHARS);
    let raw = single_line(&hit.text, TEXT_SAMPLE_CHARS);
    let body = raw
        .strip_suffix("…[truncated]")
        .or_else(|| raw.strip_suffix("[...truncated]"))
        .or_else(|| raw.strip_suffix(text::agent::INLINE_TRUNCATED))
        .map(str::trim_end)
        .unwrap_or(raw.as_str())
        .to_string();
    let mut spans = vec![
        Segment::new(format!("{path}:{}: ", hit.line), style::agent_step_detail()),
        Segment::new(body, output_style(expanded)),
    ];
    if hit.line_truncated {
        spans.push(Segment::new("…", style::agent_step_detail()));
    }
    spans
}

fn layout(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
) -> SearchLayout {
    layout_with_group(call, view, width, expanded, false, false)
}

fn layout_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> SearchLayout {
    let is_error = matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted);
    let view_matches = if !view.matches.is_empty() {
        Some(view.matches.len())
    } else if call.status == ToolStatus::Completed {
        Some(0)
    } else {
        None
    };
    let primary = file_summary::search_primary_node(call, view_matches);
    let mut sections = vec![Section::fixed(vec![primary])];
    if !is_error {
        let truncated = view.truncated
            || call
                .summary
                .as_deref()
                .is_some_and(|summary| summary.truncated);
        let hits: Vec<Vec<Segment>> = view
            .matches
            .iter()
            .map(|hit| hit_line(hit, expanded))
            .collect();
        if !hits.is_empty() {
            sections.push(
                Section::new(
                    vec![Node::block(hits)],
                    (!expanded).then(|| Preview::head(MATCH_PREVIEW_ROWS)),
                )
                .with_truncated(truncated),
            );
        }
    }
    SearchLayout {
        layout: if in_group {
            tree::layout_in_group_final(&sections, width, 1, last)
        } else {
            tree::layout(&sections, width)
        },
    }
}

/// 卡片行数（含标题行）。
#[cfg(test)]
pub(super) fn rows(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
) -> usize {
    rows_with_group(call, view, width, expanded, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    1 + layout_with_group(call, view, width, expanded, in_group, false)
        .layout
        .rows
        .len()
}

/// 标题行的文字列区间（与 [`draw`] 同文案；帧不影响宽度，固定传 0/true）。
pub(super) fn header_cols(
    call: &ToolCallView,
    _view: &SearchDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, text::agent::VERB_TOOL_SEARCH, None);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let mut layout = layout_with_group(call, view, width, expanded, in_group, last).layout;
    if in_group {
        // 状态尾巴与 draw_body 同源：不重复附加 `(N matches)`，只对异常项文本着语义色。
        super::tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    layout.row_cols()
}

/// 展开后是否真的多出内容（决定是否登记点击面）。
#[cfg(test)]
pub(super) fn has_more(call: &ToolCallView, view: &SearchDetailView, width: u16) -> bool {
    has_more_with_group(call, view, width, false)
}

pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    layout_with_group(call, view, width, false, in_group, false)
        .layout
        .hidden
        > 0
}

/// 绘制搜索卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SearchDetailView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            animating,
            text::agent::VERB_TOOL_SEARCH,
            None,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &layout(call, view, rect.width, expanded).layout.rows,
    );
}

/// 合并组内调用体：跳过标题，命中数已在主节点内联展示，不再重复追加尾部状态。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SearchDetailView,
    _loading_frame: usize,
    expanded: bool,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = layout_with_group(call, view, rect.width, expanded, true, last).layout;
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 命中行的样式在网格里读取（测试用）。
#[cfg(test)]
fn row_style(layout: &SearchLayout, needle: &str) -> Option<Style> {
    layout
        .layout
        .rows
        .iter()
        .flat_map(|row| row.segments.iter())
        .find(|segment| segment.text.contains(needle))
        .map(|segment| segment.style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::{SearchMatchView, ToolCallView, ToolStatus, ToolSummary};

    fn call() -> ToolCallView {
        ToolCallView {
            call_id: "call-search".into(),
            name: "search".into(),
            position: 0,
            arguments_json: r#"{"pattern":"fn render","path":"src"}"#.into(),
            status: ToolStatus::Completed,
            summary: Some(Box::new(ToolSummary {
                path: Some("src".into()),
                pattern: Some("fn render".into()),
                matches: Some(3),
                ..ToolSummary::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        }
    }

    fn view() -> SearchDetailView {
        SearchDetailView {
            matches: vec![
                SearchMatchView {
                    path: "src/foo.rs".into(),
                    line: 12,
                    text: "pub fn render() {".into(),
                    line_truncated: false,
                },
                SearchMatchView {
                    path: "src/bar.rs".into(),
                    line: 7,
                    text: "fn render_search() {".into(),
                    line_truncated: false,
                },
                SearchMatchView {
                    path: "src/baz.rs".into(),
                    line: 3,
                    text: "render…[truncated]".into(),
                    line_truncated: true,
                },
            ],
            truncated: true,
            files_scanned: 12,
        }
    }

    fn text_of(call: &ToolCallView, view: &SearchDetailView, width: u16, expanded: bool) -> String {
        let total = rows(call, view, width, expanded);
        let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
        let mut grid = Grid::new(rect);
        let mut row = 0;
        draw(&mut grid, rect, 0, &mut row, call, view, 0, expanded, false);
        assert_eq!(row, total, "绘制行数必须与 rows 一致");
        let mut text = String::new();
        for y in 0..total {
            for x in 0..width {
                text.push(grid.cell(x, y as u16).ch);
            }
            text.push('\n');
        }
        text
    }

    fn group_body_text(
        call: &ToolCallView,
        view: &SearchDetailView,
        width: u16,
        expanded: bool,
        last: bool,
    ) -> (String, Grid) {
        let total = layout_with_group(call, view, width, expanded, true, last)
            .layout
            .rows
            .len();
        let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
        let mut grid = Grid::new(rect);
        let mut row = 0;
        draw_body(
            &mut grid, rect, 0, &mut row, call, view, 0, expanded, false, last,
        );
        assert_eq!(row, total);
        let mut text = String::new();
        for y in 0..total {
            for x in 0..width {
                text.push(grid.cell(x, y as u16).ch);
            }
            text.push('\n');
        }
        (text, grid)
    }

    #[test]
    fn folded_search_shows_match_lines_and_more_hint() {
        let call = call();
        let view = view();
        let folded = text_of(&call, &view, 80, false);
        let lines: Vec<&str> = folded.lines().collect();
        let header = lines.first().copied().unwrap_or("");
        assert_eq!(header.trim_end(), "■ Search");
        assert!(!header.contains(text::agent::SEARCH_TRUNCATED), "{header}");
        assert!(
            lines[1].contains("\"fn render\" in src (3 matches)"),
            "{lines:?}"
        );
        assert!(
            folded.contains("src/foo.rs:12: pub fn render() {"),
            "{folded}"
        );
        assert!(
            folded.contains("src/bar.rs:7: fn render_search() {"),
            "{folded}"
        );
        assert!(folded.contains("… 1 more line [truncated]"), "{folded}");
        assert!(has_more(&call, &view, 80));
    }

    #[test]
    fn expanded_search_shows_all_matches_without_inline_truncated_noise() {
        let call = call();
        let view = view();
        let expanded = text_of(&call, &view, 100, true);
        let header = expanded.lines().next().unwrap_or("");
        assert!(!header.contains(text::agent::SEARCH_TRUNCATED), "{header}");
        assert!(expanded.contains("src/baz.rs:3: render…"), "{expanded}");
        assert!(
            !expanded.contains(text::agent::INLINE_TRUNCATED),
            "展开态无 more lines 行时不显示 [truncated]：{expanded}"
        );
        assert!(
            !expanded.contains("more line"),
            "全部展开后没有提示：{expanded}"
        );
    }

    #[test]
    fn zero_matches_and_no_path_format_cleanly() {
        let mut call = call();
        call.summary = Some(Box::new(ToolSummary {
            path: Some("src".into()),
            pattern: Some("nothing".into()),
            matches: Some(0),
            ..ToolSummary::default()
        }));
        let view = SearchDetailView {
            matches: Vec::new(),
            truncated: false,
            files_scanned: 3,
        };
        let text = text_of(&call, &view, 60, false);
        assert!(text.contains("\"nothing\" in src (0 matches)"), "{text}");
        assert!(!has_more(&call, &view, 60));

        call.summary = Some(Box::new(ToolSummary {
            path: None,
            pattern: Some("needle".into()),
            matches: Some(1),
            ..ToolSummary::default()
        }));
        call.arguments_json = r#"{"pattern":"needle"}"#.into();
        let single_match = text_of(&call, &view, 60, false);
        assert!(
            single_match.contains("\"needle\" (1 match)"),
            "{single_match}"
        );
    }

    #[test]
    fn folded_search_hits_are_dim_until_expanded() {
        let call = call();
        let view = view();
        assert_eq!(
            row_style(&layout(&call, &view, 80, false), "pub fn render"),
            Some(style::muted())
        );
        assert_eq!(
            row_style(&layout(&call, &view, 80, true), "pub fn render"),
            Some(style::muted())
        );
    }

    #[test]
    fn search_match_text_is_grid_text_for_copy() {
        let call = call();
        let view = view();
        let text = text_of(&call, &view, 80, true);
        assert!(text.contains("pub fn render"), "{text}");
        assert_eq!(
            row_style(&layout(&call, &view, 80, true), "pub fn render"),
            Some(style::muted())
        );
    }

    #[test]
    fn expanded_search_hits_preserve_raw_code_syntax_without_markdown_folding() {
        let call = call();
        let view = SearchDetailView {
            matches: vec![SearchMatchView {
                path: "src/foo.rs".into(),
                line: 7,
                text: "# Heading *not_italic* `raw_backtick`".into(),
                line_truncated: false,
            }],
            truncated: false,
            files_scanned: 1,
        };
        let text = text_of(&call, &view, 80, true);
        assert!(
            text.contains("# Heading *not_italic* `raw_backtick`"),
            "搜索代码行不得被当成 markdown 折叠符号：{text}"
        );
        assert_eq!(
            row_style(&layout(&call, &view, 80, true), "# Heading"),
            Some(style::muted())
        );
    }

    #[test]
    fn long_match_wraps_under_a_hit_block_and_keeps_count_exact() {
        let mut call = call();
        call.summary = Some(Box::new(ToolSummary {
            path: Some("src".into()),
            pattern: Some("x".into()),
            matches: Some(1),
            ..ToolSummary::default()
        }));
        let view = SearchDetailView {
            matches: vec![SearchMatchView {
                path: "src/a.rs".into(),
                line: 1,
                text: "y".repeat(120),
                line_truncated: false,
            }],
            truncated: false,
            files_scanned: 1,
        };
        let folded = layout(&call, &view, 40, false);
        let text: Vec<String> = folded
            .layout
            .segments()
            .iter()
            .map(|row| row.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert!(text[0].contains("\"x\" in src (1 match)"), "{text:?}");
        assert!(
            text.iter()
                .any(|line| line.contains("src/a.rs:1") && line.starts_with(text::agent::TREE_LEAF)),
            "命中块首行收口：{text:?}"
        );
        assert!(
            text.iter()
                .skip(2)
                .all(|line| line.starts_with(text::agent::TREE_PAD)),
            "命中续行与省略提示左对齐：{text:?}"
        );
        assert!(folded.layout.hidden > 0, "折叠态只展示前 2 个物理行");
        assert!(has_more(&call, &view, 40), "长命中行必须可以展开");
        let expanded = layout(&call, &view, 40, true);
        assert_eq!(expanded.layout.hidden, 0, "展开后没有隐藏行");

        // 失败态标题含 · failed，首行显示 `"x" in src — search failed` 且隐藏命中行。
        call.status = ToolStatus::Failed;
        call.error = Some("search failed".into());
        let failed = text_of(&call, &view, 80, false);
        let lines: Vec<&str> = failed.lines().collect();
        assert_eq!(lines.len(), 2, "失败态只有标题 + 错误主行：{lines:?}");
        assert_eq!(lines[0].trim_end(), "■ Search · failed");
        assert_eq!(lines[1].trim_end(), "  └─ \"x\" in src — search failed");
        assert!(!failed.contains("src/a.rs:1"), "失败态不渲染命中行");
        assert!(!has_more(&call, &view, 80));
    }

    #[test]
    fn merged_search_omits_duplicate_status_tail_and_tints_errors() {
        let ok = call();
        let view = view();
        let (ok_text, _) = group_body_text(&ok, &view, 80, false, false);
        let ok_lines: Vec<&str> = ok_text.lines().collect();
        assert_eq!(
            ok_lines[0].trim_end(),
            "  ├─ \"fn render\" in src (3 matches)"
        );
        assert_eq!(
            ok_lines[0].matches("3 matches").count(),
            1,
            "合并组内不得重复附加 · 3 matches：{ok_lines:?}"
        );
        assert!(ok_lines[1].starts_with(text::agent::TREE_NESTED_BRANCH_LEAF));

        let mut failed = call();
        failed.status = ToolStatus::Failed;
        failed.error = Some("invalid regex".into());
        let (fail_text, fail_grid) = group_body_text(&failed, &view, 80, false, true);
        assert_eq!(fail_text.lines().count(), 1);
        assert_eq!(
            fail_text.trim_end(),
            "  └─ \"fn render\" in src — invalid regex"
        );
        assert_eq!(
            fail_grid.cell(2, 0).style.fg,
            style::chat_notice_connector().fg
        );
        assert_eq!(fail_grid.cell(5, 0).style.fg, style::agent_fail().fg);
        assert_eq!(
            body_cols(&ok, &view, 80, false, false, false).len(),
            ok_lines.len()
        );
    }
}
