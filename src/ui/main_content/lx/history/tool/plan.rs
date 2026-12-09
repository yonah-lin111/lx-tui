//! `update_plan` 卡片：完成计数与三态步骤成树节点。
//!
//! ```text
//! ■ Plan · 1/3 completed
//!   └─ [x] Implement command tools
//!      [>] Verify process cleanup
//!      [ ] Review terminal display
//! ```
//!
//! - 完成计数在标题右侧；步骤正文是一块多行节点，只在首行画 `└─`；
//! - 计数只认 `completed`，`in_progress` 不算完成；
//! - 三种状态都用 ASCII 标记（`[ ]` / `[>]` / `[x]`），不只靠颜色；
//! - 长步骤按显示列折行，续行由共用树体补 `│` / 空白；
//! - 空计划只有一个 `Plan cleared` 节点；
//! - 不提供用户点击改状态：这里是模型列出的待办。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::state::{PlanSnapshotView, PlanStepView, ToolCallView};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{Segment, header_with_verb, put_segments, single_line, title_rows};

/// 计划解释文字的单行取样上限。
const EXPLANATION_SAMPLE_CHARS: usize = 512;
/// 步骤状态标记宽度：`"[x] "` / `"[>] "` / `"[ ] "` 均为 4 列。
const MARKER_COLS: usize = 4;
/// 启用悬挂缩进时正文至少保留的列数（与 `markdown_render::wrap` 对齐）。
const MIN_HANG_BODY_WIDTH: usize = 4;

fn is_cjk_opening_bracket(ch: char) -> bool {
    matches!(
        ch,
        '（' | '【' | '《' | '〈' | '「' | '『' | '“' | '‘' | '〔' | '［' | '｛'
    )
}

fn is_cjk_closing_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '，'
            | '。'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '〉'
            | '〕'
            | '｝'
            | '．'
            | '％'
    )
}

fn is_cjk_break_after(ch: char, width: usize) -> bool {
    if is_cjk_opening_bracket(ch) {
        return false;
    }
    width == 2 || is_cjk_closing_punct(ch) || matches!(ch, '”' | '’' | '］' | '…' | '—')
}

/// 按词边界软折行（中英文混排）：
/// - 优先在 ASCII 空白或 CJK/全角标点边界折行，跳过续行前导 ASCII 空格；
/// - 避头尾禁则：不在行首禁则标点前折行，防止 `、` / `，` / `）` 等孤立到续行行首；
/// - 零宽组合字符（`\u{0301}` / `\u{FE0F}`）与 ZWJ 序列（`👨\u{200D}💻`）不从中间切断；
/// - 保留完整英文单词（如 `Esc` / `PendingTurnAction`）整体移至下一行；
/// - 单个超宽 token 按显示列安全硬切，不切断宽字符，不产生 `U+FFFD`；
/// - 空输入返回单行空串。
fn wrap_step_text(text: &str, max_width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let max_width = max_width.max(1);
    let mut lines = Vec::new();
    let mut rem = text;
    while !rem.is_empty() {
        let mut col = 0usize;
        let mut last_break: Option<usize> = None;
        let mut hard_cut: Option<usize> = None;
        let mut seen_non_ws = false;
        let mut cluster_breakable = false;
        let mut after_zwj = false;
        let mut prev_opening_bracket = false;

        let mut chars = rem.char_indices().peekable();
        while let Some((byte_idx, ch)) = chars.next() {
            let next_ch = chars.peek().map(|&(_, c)| c);
            let w = ch.width().unwrap_or(0);
            if col > 0 && col + w > max_width {
                let cut = if ch.is_ascii_whitespace() {
                    byte_idx
                } else {
                    last_break.unwrap_or(byte_idx)
                };
                hard_cut = Some(cut);
                break;
            }
            if is_cjk_opening_bracket(ch) && col > 0 {
                last_break = Some(byte_idx);
            }
            if w > 0
                && !after_zwj
                && !prev_opening_bracket
                && next_ch == Some('\u{200D}')
                && col > 0
            {
                last_break = Some(byte_idx);
            }
            col += w;
            let next_byte = byte_idx + ch.len_utf8();
            let next_is_closing = next_ch.is_some_and(is_cjk_closing_punct);
            let next_is_zw =
                next_ch.is_some_and(|nc| nc.width().unwrap_or(0) == 0 && !nc.is_ascii_whitespace());

            if ch == '\u{200D}' {
                after_zwj = true;
                cluster_breakable = false;
            } else if w == 0 && !ch.is_ascii_whitespace() && !is_cjk_opening_bracket(ch) {
                if last_break == Some(byte_idx) && !after_zwj && !next_is_closing && !next_is_zw {
                    last_break = Some(next_byte);
                }
                if after_zwj {
                    cluster_breakable = false;
                } else if cluster_breakable && !next_is_closing && !next_is_zw {
                    last_break = Some(next_byte);
                    cluster_breakable = false;
                }
            } else if ch.is_ascii_whitespace() {
                after_zwj = false;
                if seen_non_ws {
                    if next_is_closing || next_is_zw {
                        cluster_breakable = true;
                    } else {
                        last_break = Some(next_byte);
                        cluster_breakable = false;
                    }
                } else {
                    cluster_breakable = false;
                }
            } else {
                seen_non_ws = true;
                after_zwj = false;
                if is_cjk_break_after(ch, w) {
                    if next_is_closing || next_is_zw {
                        cluster_breakable = true;
                    } else {
                        last_break = Some(next_byte);
                        cluster_breakable = false;
                    }
                } else {
                    cluster_breakable = false;
                }
            }

            if w > 0 {
                prev_opening_bracket = is_cjk_opening_bracket(ch);
            }
        }

        let Some(cut) = hard_cut else {
            lines.push(rem.to_string());
            break;
        };
        let head = rem[..cut].trim_end_matches(|c: char| c.is_ascii_whitespace());
        lines.push(head.to_string());
        rem = rem[cut..].trim_start_matches(|c: char| c.is_ascii_whitespace());
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 计划卡片的全部节点（标题之外），按目标宽度预折行并应用 4 列悬挂缩进。
fn nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node> {
    if view.is_empty() {
        return vec![Node::text(
            text::agent::PLAN_EMPTY,
            style::agent_step_detail(),
        )];
    }
    let body_width = tree::content_width(width);
    let can_hang = body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH;
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let hang_pad = " ".repeat(MARKER_COLS);

    let mut lines: Vec<Vec<Segment>> = Vec::new();
    for (step, status) in &view.steps {
        let marker = text::agent::plan_marker(*status);
        // 「进行中」与其它运行中工具同档（橙黄）；完成用 dim，待办同步 Crisp Slate 阅读正文色 `#dce2ec`。
        let step_style = match status {
            PlanStepView::Completed => style::agent_step_detail(),
            PlanStepView::InProgress => style::chat_tool_verb_running(),
            PlanStepView::Pending => style::md_read_body(),
        };
        let marker_style = match status {
            PlanStepView::InProgress => style::chat_step_label_alive(),
            _ => style::agent_step_detail(),
        };
        let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
        if !can_hang {
            lines.push(vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(cleaned, step_style),
            ]);
            continue;
        }
        let wrapped = wrap_step_text(&cleaned, text_width);
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            if idx == 0 {
                lines.push(vec![
                    Segment::new(format!("{marker} "), marker_style),
                    Segment::new(chunk, step_style),
                ]);
            } else {
                lines.push(vec![
                    Segment::new(hang_pad.clone(), step_style),
                    Segment::new(chunk, step_style),
                ]);
            }
        }
    }
    vec![Node::block(lines)]
}

/// 计划卡片占用的渲染行数。
pub(super) fn rows(call: &ToolCallView, width: u16, _expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    if let Some(crate::app::state::ToolDetailView::Plan(view)) = call.detail.as_deref() {
        return title_rows()
            + tree::layout(&[Section::fixed(nodes(view, width))], width)
                .rows
                .len();
    }
    if let Some(err_nodes) = fallback_error_nodes(call) {
        return title_rows() + tree::layout(&[Section::fixed(err_nodes)], width).rows.len();
    }
    title_rows()
}

/// 标题状态：运行/流式期显示等待状态；结算后显示 `1/3 completed`（空计划不写）。
pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => view,
        _ => return None,
    };
    (!view.is_empty()).then(|| text::agent::plan_progress(view.completed(), view.steps.len()))
}

/// 未结算但已失败/中断时的单行错误节点（绝不暴露裸 JSON）。
fn fallback_error_nodes(call: &ToolCallView) -> Option<Vec<Node>> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return None;
    }
    let err = call
        .error
        .as_deref()
        .map(|s| single_line(s, EXPLANATION_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())?;
    let item_style = match call.status {
        crate::app::state::ToolStatus::Failed => style::agent_fail(),
        _ => style::agent_step_detail(),
    };
    Some(vec![Node::text(err, item_style)])
}

/// 绘制计划卡片；推进行数必须与 [`rows`] 严格相等。
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    animating: bool,
) {
    let width = rect.width;
    if width == 0 {
        return;
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => Some(view),
        _ => None,
    };
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            text::agent::VERB_UPDATE_PLAN,
            status_of(call),
        );
        put_segments(grid, rect.x, y, width, &segments);
    }
    *row_index += 1;
    let body_nodes = if let Some(view) = view {
        nodes(view, width)
    } else if let Some(err_nodes) = fallback_error_nodes(call) {
        err_nodes
    } else {
        return;
    };
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&[Section::fixed(body_nodes)], width).rows,
    );
}

/// 快照合并调用体：跳过标题，直接平铺最新计划步骤（完成计数或等待状态已在组头展示）。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    _animating: bool,
    _last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let body_nodes = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => nodes(view, rect.width),
        _ => fallback_error_nodes(call).unwrap_or_else(|| {
            vec![Node::text(
                text::tool_status_label(call.status),
                style::agent_step_detail(),
            )]
        }),
    };
    let mut layout = tree::layout(&[Section::fixed(body_nodes)], rect.width);
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::{PlanSnapshotView, PlanStepView, ToolCallView, ToolDetailView};

    fn plan(steps: Vec<(&str, PlanStepView)>, explanation: Option<&str>) -> ToolCallView {
        ToolCallView {
            call_id: "call-plan".into(),
            name: "update_plan".into(),
            position: 0,
            arguments_json: "{}".into(),
            status: crate::app::state::ToolStatus::Completed,
            summary: None,
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::Plan(PlanSnapshotView {
                revision: 1,
                explanation: explanation.map(str::to_string),
                steps: steps
                    .into_iter()
                    .map(|(step, status)| (step.to_string(), status))
                    .collect(),
            }))),
            model_output: None,
        }
    }

    fn flat(call: &ToolCallView, width: u16) -> String {
        let height = rows(call, width, false).max(1) as u16;
        let rect = Rect::new(0, 0, width, height);
        let mut grid = Grid::new(rect);
        let mut row = 0;
        draw(&mut grid, rect, 0, &mut row, call, 0, false);
        assert_eq!(row, rows(call, width, false));
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                let glyph = grid.cell(x, y);
                if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                    out.push(glyph.ch);
                }
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn title_has_progress_and_steps_form_one_block() {
        let call = plan(
            vec![
                ("Implement command tools", PlanStepView::Completed),
                ("Verify process cleanup", PlanStepView::InProgress),
                ("Review terminal display", PlanStepView::Pending),
            ],
            Some("checking behavior"),
        );
        let text = flat(&call, 70);
        assert!(text.contains("1/3 completed"), "{text}");
        assert!(text.contains("[x] Implement command tools"), "{text}");
        assert!(text.contains("[>] Verify process cleanup"), "{text}");
        assert!(text.contains("[ ] Review terminal display"), "{text}");
        assert!(
            !text.contains("checking behavior"),
            "Plan 卡片不再显示 explanation：{text}"
        );
        let title = text.lines().next().unwrap_or("");
        assert!(title.contains("1/3 completed"), "计数在标题：{title}");
        let body: String = text.lines().skip(1).collect::<Vec<_>>().join("\n");
        assert!(!body.contains('·'), "步骤区不拼 `·`：{text}");
        let leaves = text.matches(text::agent::TREE_LEAF).count();
        assert_eq!(leaves, 1, "整块步骤只有一个收口：{text}");
        assert!(
            text.contains(text::agent::TREE_PAD),
            "步骤续行左对齐：{text}"
        );
    }

    #[test]
    fn empty_plan_closes_with_cleared_node() {
        let call = plan(Vec::new(), Some("wrapped up"));
        let text = flat(&call, 50);
        assert!(text.contains(text::agent::PLAN_EMPTY), "{text}");
        assert!(!text.contains("completed"), "{text}");
        assert!(!text.contains("wrapped up"), "空计划不画解释：{text}");
    }

    #[test]
    fn long_chinese_step_wraps_and_geometry_holds() {
        let call = plan(
            vec![(
                "执行命令工具并验证进程清理与终端显示的中文步骤名称",
                PlanStepView::InProgress,
            )],
            None,
        );
        for width in [10u16, 20, 30] {
            let text = flat(&call, width);
            assert_eq!(rows(&call, width, false), text.lines().count());
            assert!(!text.contains('\u{fffd}'), "{text}");
            assert!(
                text.lines()
                    .any(|line| line.starts_with(text::agent::TREE_PAD)),
                "步骤续行左对齐：{text}"
            );
        }
    }

    #[test]
    fn wrap_step_text_handles_empty_whitespace_cjk_and_overwide_tokens() {
        assert_eq!(wrap_step_text("", 20), vec![String::new()]);
        assert_eq!(wrap_step_text("hello   world", 5), vec!["hello", "world"]);
        assert_eq!(
            wrap_step_text("实施 PendingTurnAction 队列", 18),
            vec!["实施", "PendingTurnAction", "队列"]
        );
        assert_eq!(
            wrap_step_text("轮末 FIFO 执行、Esc LIFO", 17),
            vec!["轮末 FIFO 执行、", "Esc LIFO"]
        );
        let wide_broken = wrap_step_text("中文abcdefg", 3);
        assert!(wide_broken.iter().all(|chunk| !chunk.contains('\u{fffd}')));
        assert_eq!(wide_broken, vec!["中", "文", "abc", "def", "g"]);
        assert_eq!(wrap_step_text("中文测试", 3), vec!["中", "文", "测", "试"]);
        assert_eq!(wrap_step_text("abcdefg", 3), vec!["abc", "def", "g"]);
    }

    #[test]
    fn wrapped_step_indents_continuations_to_text_column_and_avoids_word_split() {
        let call = plan(
            vec![
                (
                    "更新 design.md 与 task.md 补充 Phase 8 统一有序待生效队列与 Esc 依次撤销设计",
                    PlanStepView::Completed,
                ),
                (
                    "实施 PendingTurnAction 有序队列（Model/Permission/Usage/Shell）、轮末 FIFO 执行、Esc LIFO 依次撤销、steer_strip 序号展示与流中 HookGroup 暂缓，并补齐单元测试提交",
                    PlanStepView::InProgress,
                ),
                (
                    "升级端到端 PTY 集成测试覆盖 Model+Permission+Usage+Shell 排队、序号、Esc 依次撤销与轮末 FIFO 落位，更新 verification.md 并全量校验提交",
                    PlanStepView::Pending,
                ),
            ],
            None,
        );
        let hang_prefix = format!("{}{}", text::agent::TREE_PAD, " ".repeat(MARKER_COLS));
        for width in [80u16, 91] {
            let rendered = flat(&call, width);
            let lines: Vec<&str> = rendered.lines().collect();
            assert_eq!(rows(&call, width, false), lines.len());
            assert!(
                lines[1].starts_with(&format!("{}[x] ", text::agent::TREE_LEAF)),
                "{rendered}"
            );
            let in_progress_start = lines
                .iter()
                .position(|line| line.starts_with(&format!("{}[>] ", text::agent::TREE_PAD)))
                .expect("in-progress step start");
            let pending_start = lines
                .iter()
                .position(|line| line.starts_with(&format!("{}[ ] ", text::agent::TREE_PAD)))
                .expect("pending step start");
            assert!(
                pending_start > in_progress_start + 1,
                "in-progress step should wrap at width {width}:\n{rendered}"
            );
            for cont in &lines[in_progress_start + 1..pending_start] {
                assert!(
                    cont.starts_with(&hang_prefix),
                    "continuation must start with 9 spaces at width {width}, got {cont:?}\n{rendered}"
                );
                assert!(
                    !cont[hang_prefix.len()..].starts_with(' '),
                    "continuation must skip leading ASCII spaces: {cont:?}"
                );
            }
            assert!(
                rendered.contains("Esc LIFO"),
                "Esc must stay intact at width {width}:\n{rendered}"
            );
            assert!(
                !rendered.contains("、E\n") && !rendered.contains("E\n         sc"),
                "Esc must not split into E/sc at width {width}:\n{rendered}"
            );
        }
    }

    #[test]
    fn narrow_width_falls_back_cleanly_and_rows_equal_draw() {
        let call = plan(
            vec![
                (
                    "实施 PendingTurnAction 有序队列与 Esc LIFO 撤销",
                    PlanStepView::InProgress,
                ),
                ("", PlanStepView::Pending),
                (
                    "https://example.com/very/long/unbroken/path/segment/for/testing",
                    PlanStepView::Completed,
                ),
            ],
            None,
        );
        for width in [0u16, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 20, 30, 40, 80] {
            let expected = rows(&call, width, false);
            if width == 0 {
                assert_eq!(expected, 0);
                continue;
            }
            let rendered = flat(&call, width);
            assert_eq!(expected, rendered.lines().count(), "width={width}");
            assert!(!rendered.contains('\u{fffd}'), "width={width}\n{rendered}");
            if tree::content_width(width) >= MARKER_COLS + MIN_HANG_BODY_WIDTH {
                let url_start = rendered
                    .lines()
                    .position(|l| l.contains("[x] http"))
                    .expect("url start");
                let url_cont = rendered.lines().nth(url_start + 1);
                if width < 80 {
                    let cont = url_cont.expect("url continuation");
                    assert!(
                        cont.starts_with(&format!("{}    ", text::agent::TREE_PAD)),
                        "over-wide token continuation keeps 4-col hang indent at width={width}: {cont:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn wrap_step_text_respects_cjk_kinsoku_closing_punctuation() {
        let lines = wrap_step_text("更新文档、代码与测试", 8);
        assert_eq!(lines, vec!["更新文", "档、代码", "与测试"]);
        assert!(
            lines.iter().skip(1).all(|line| !line.starts_with('、')),
            "line 2+ must not start with CJK closing punct: {lines:?}"
        );

        // Chained closing punctuation stays attached together.
        let chained = wrap_step_text("更新文档）」测试", 8);
        assert!(
            chained
                .iter()
                .skip(1)
                .all(|line| !line.starts_with('）') && !line.starts_with('」')),
            "chained closing punct must not orphan at line start: {chained:?}"
        );
        assert_eq!(chained, vec!["更新文", "档）」测", "试"]);

        // All kinsoku closing punct chars stay attached when earlier break exists.
        for punct in [
            '、', '，', '。', '；', '：', '？', '！', '）', '】', '》', '」', '』', '〉', '〕',
            '｝', '．', '％',
        ] {
            let input = format!("测试文档{punct}结束");
            let wrapped = wrap_step_text(&input, 8);
            assert!(
                wrapped.iter().skip(1).all(|line| !line.starts_with(punct)),
                "punct {punct:?} orphaned at line start in {wrapped:?}"
            );
        }
    }

    #[test]
    fn wrap_step_text_preserves_zero_width_combining_and_zwj_clusters() {
        use unicode_width::UnicodeWidthStr;

        let sample = "测试a\u{0301}和👨\u{200D}💻结束";
        for max_width in [4usize, 5, 6, 7, 8, 9, 10, 11, 12, 13, 20] {
            let wrapped = wrap_step_text(sample, max_width);
            let rejoined = wrapped.concat();
            assert_eq!(rejoined, sample, "no lost chars at max_width={max_width}");
            for chunk in &wrapped {
                assert!(
                    chunk.width() <= max_width,
                    "chunk {chunk:?} width {} exceeds max_width={max_width}",
                    chunk.width()
                );
                assert!(!chunk.contains('\u{fffd}'), "{chunk:?}");
            }
            assert!(
                wrapped.iter().any(|c| c.contains("a\u{0301}")),
                "a+combining acute must stay together at max_width={max_width}: {wrapped:?}"
            );
            assert!(
                wrapped.iter().any(|c| c.contains("👨\u{200D}💻")),
                "ZWJ emoji must stay intact at max_width={max_width}: {wrapped:?}"
            );
        }

        assert_eq!(wrap_step_text("中\u{0301}文", 2), vec!["中\u{0301}", "文"]);
        assert_eq!(
            wrap_step_text("测中\u{0301}、文", 4),
            vec!["测", "中\u{0301}、", "文"]
        );
        assert_eq!(
            wrap_step_text("foo👨\u{200D}💻", 6),
            vec!["foo", "👨\u{200D}💻"]
        );

        // Verify 1:1 tree::layout pass-through (zero double-wrapping) when hanging indent is active.
        let call = plan(
            vec![
                ("更新文档、代码与测试", PlanStepView::Completed),
                (sample, PlanStepView::InProgress),
            ],
            None,
        );
        for width in [13u16, 14, 16, 20, 40, 80] {
            let body_width = tree::content_width(width);
            assert!(body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH);
            let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
            let expected_body_rows = wrap_step_text("更新文档、代码与测试", text_width).len()
                + wrap_step_text(sample, text_width).len();
            assert_eq!(
                rows(&call, width, false),
                title_rows() + expected_body_rows,
                "tree::layout must pass wrapped chunks 1:1 without double-wrapping at width={width}"
            );
            let rendered = flat(&call, width);
            assert_eq!(rows(&call, width, false), rendered.lines().count());
            assert!(!rendered.contains('\u{fffd}'), "width={width}\n{rendered}");
        }
    }

    #[test]
    fn pending_step_uses_crisp_slate_body_color() {
        let call = plan(
            vec![
                ("Done step", PlanStepView::Completed),
                ("Active step", PlanStepView::InProgress),
                ("Todo step", PlanStepView::Pending),
            ],
            None,
        );
        let width = 40u16;
        let height = rows(&call, width, false).max(1) as u16;
        let rect = Rect::new(0, 0, width, height);
        let mut grid = Grid::new(rect);
        let mut row = 0;
        draw(&mut grid, rect, 0, &mut row, &call, 0, false);

        // 第 1 行 Completed、第 2 行 InProgress、第 3 行 Pending；前 9 列为树前缀 + 状态标记。
        let text_col = 9u16;
        assert_eq!(grid.cell(text_col, 1).style, style::agent_step_detail());
        assert_eq!(
            grid.cell(text_col, 2).style,
            style::chat_tool_verb_running()
        );
        assert_eq!(grid.cell(text_col, 3).ch, 'T');
        assert_eq!(grid.cell(text_col, 3).style, style::md_read_body());
        assert_eq!(
            grid.cell(text_col, 3).style.fg,
            Some(ratatui::style::Color::Rgb(0xdc, 0xe2, 0xec))
        );
    }

    #[test]
    fn streaming_and_running_plan_shows_waiting_status_without_raw_json() {
        use crate::app::state::ToolStatus;

        for (status, expected_label) in [
            (ToolStatus::InputStreaming, "receiving input"),
            (ToolStatus::Pending, "pending"),
            (ToolStatus::Running, "running"),
        ] {
            let call = ToolCallView {
                call_id: "call-plan-live".into(),
                name: "update_plan".into(),
                position: 0,
                arguments_json: r#"{"plan":[{"step":"Inspect code","status":"in_progress""#.into(),
                status,
                summary: None,
                error: None,
                result_json: None,
                detail: None,
                model_output: None,
            };
            let width = 60u16;
            let expected_rows = super::super::rows(&call, width, super::super::Folds::default());
            assert_eq!(expected_rows, 1, "等待期仅标题行，不渲染裸 JSON 树体");
            let rect = Rect::new(0, 0, width, expected_rows as u16);
            let mut grid = Grid::new(rect);
            let mut row = 0;
            super::super::draw_animated(
                &mut grid,
                rect,
                0,
                &mut row,
                &call,
                0,
                super::super::Folds::default(),
                true,
            );
            assert_eq!(row, expected_rows);
            let line: String = (0..width)
                .map(|x| grid.cell(x, 0).ch)
                .collect::<String>()
                .trim_end()
                .to_string();
            assert!(line.contains("Plan"), "标题需含 Plan: {line}");
            assert!(
                line.contains(expected_label),
                "标题需含等待状态 {expected_label}: {line}"
            );
            assert!(!line.contains("{\"plan\""), "绝不暴露裸 JSON: {line}");
        }
    }

    #[test]
    fn ask_and_rich_tools_suppress_raw_json_while_streaming_without_detail() {
        use crate::app::state::ToolStatus;

        let ask_call = ToolCallView {
            call_id: "call-ask-live".into(),
            name: crate::chat::tools::ask::ASK_TOOL.into(),
            position: 0,
            arguments_json: r#"{"questions":[{"id":"q1","question":"Pick?"}]}"#.into(),
            status: ToolStatus::Running,
            summary: None,
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        };
        let width = 60u16;
        let ask_rows = super::super::rows(&ask_call, width, super::super::Folds::default());
        assert_eq!(ask_rows, 1);
        let rect = Rect::new(0, 0, width, 1);
        let mut grid = Grid::new(rect);
        let mut row = 0;
        super::super::draw_animated(
            &mut grid,
            rect,
            0,
            &mut row,
            &ask_call,
            0,
            super::super::Folds::default(),
            true,
        );
        let ask_line: String = (0..width).map(|x| grid.cell(x, 0).ch).collect();
        assert!(ask_line.contains("waiting for you"), "{ask_line}");
        assert!(!ask_line.contains("questions"), "{ask_line}");

        for (name, raw_args) in [
            (
                crate::chat::tools::WEB_SEARCH_TOOL,
                r#"{"query":"rust ratatui"#,
            ),
            ("spawn_agent", r#"{"role":"explorer","prompt":"scan"#),
            (
                crate::chat::hybrid::HYBRID_TOOL_NAME,
                r#"{"action":"spawn","provider":"claude""#,
            ),
        ] {
            let call = ToolCallView {
                call_id: format!("call-{name}"),
                name: name.into(),
                position: 0,
                arguments_json: raw_args.into(),
                status: ToolStatus::InputStreaming,
                summary: None,
                error: None,
                result_json: None,
                detail: None,
                model_output: None,
            };
            let h = super::super::rows(&call, width, super::super::Folds::default()).max(1) as u16;
            let rect = Rect::new(0, 0, width, h);
            let mut grid = Grid::new(rect);
            let mut row = 0;
            super::super::draw_animated(
                &mut grid,
                rect,
                0,
                &mut row,
                &call,
                0,
                super::super::Folds::default(),
                true,
            );
            let rendered: String = (0..h)
                .map(|y| (0..width).map(|x| grid.cell(x, y).ch).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !rendered.contains('{'),
                "{name} 流式阶段绝不泄露裸 JSON:\n{rendered}"
            );
        }
    }
}
