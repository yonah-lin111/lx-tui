//! 单元测试；仅测试构建编译。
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

fn flat(call: &ToolCallView, width: u16, expanded: bool) -> String {
    let height = rows(call, width, expanded).max(1) as u16;
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, 0, false, expanded);
    assert_eq!(row, rows(call, width, expanded));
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
    let text = flat(&call, 70, true);
    assert!(text.contains("1/3 completed"), "{text}");
    assert!(text.contains("[x] Implement command tools"), "{text}");
    assert!(text.contains("[~] Verify process cleanup"), "{text}");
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
    let text = flat(&call, 50, false);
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
        let text = flat(&call, width, true);
        assert_eq!(rows(&call, width, true), text.lines().count());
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
        let rendered = flat(&call, width, true);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(rows(&call, width, true), lines.len());
        assert!(
            lines[1].starts_with(&format!("{}[x] ", text::agent::TREE_LEAF)),
            "{rendered}"
        );
        let in_progress_start = lines
            .iter()
            .position(|line| line.starts_with(&format!("{}[~] ", text::agent::TREE_PAD)))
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
        let expected = rows(&call, width, true);
        if width == 0 {
            assert_eq!(expected, 0);
            continue;
        }
        let rendered = flat(&call, width, true);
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
        '、', '，', '。', '；', '：', '？', '！', '）', '】', '》', '」', '』', '〉', '〕', '｝',
        '．', '％',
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
            rows(&call, width, true),
            title_rows() + expected_body_rows,
            "tree::layout must pass wrapped chunks 1:1 without double-wrapping at width={width}"
        );
        let rendered = flat(&call, width, true);
        assert_eq!(rows(&call, width, true), rendered.lines().count());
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
    let height = rows(&call, width, true).max(1) as u16;
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, &call, 0, false, true);

    // 第 1 行 Completed（`[x]` 压暗无删除线，正文压暗+删除线）、第 2 行 InProgress（黄色）、第 3 行 Pending（默认）；前 9 列为树前缀 + 状态标记。
    let marker_col = 5u16;
    assert_eq!(grid.cell(marker_col, 1).ch, '[');
    assert_eq!(grid.cell(marker_col, 1).style, style::todo_status_done());
    assert!(
        !grid
            .cell(marker_col, 1)
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::CROSSED_OUT)
    );
    let text_col = 9u16;
    assert_eq!(grid.cell(text_col, 1).style, style::todo_text_done());
    assert_eq!(grid.cell(text_col, 2).style, style::todo_status_active());
    assert_eq!(
        grid.cell(text_col, 2).style.fg,
        Some(ratatui::style::Color::Yellow)
    );
    assert_eq!(grid.cell(text_col, 3).ch, 'T');
    assert_eq!(grid.cell(text_col, 3).style, style::text());

    // 已完成长步骤折行续行：正文继续带删除线，但左侧悬挂缩进空白不带删除线。
    let wrapped_call = plan(
        vec![(
            "Completed step with enough words to wrap onto a second line cleanly",
            PlanStepView::Completed,
        )],
        None,
    );
    let narrow = 32u16;
    let wrapped_h = rows(&wrapped_call, narrow, true).max(1) as u16;
    assert!(wrapped_h >= 3, "窄宽应产生至少两行步骤正文");
    let wrapped_rect = Rect::new(0, 0, narrow, wrapped_h);
    let mut wrapped_grid = Grid::new(wrapped_rect);
    let mut wrapped_row = 0;
    draw(
        &mut wrapped_grid,
        wrapped_rect,
        0,
        &mut wrapped_row,
        &wrapped_call,
        0,
        false,
        true,
    );
    // 续行（row 2）前导悬挂缩进（col 5..9）不含 CROSSED_OUT，正文起列（col 9）含 CROSSED_OUT。
    for pad_col in 5..9u16 {
        assert!(
            !wrapped_grid
                .cell(pad_col, 2)
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::CROSSED_OUT),
            "续行缩进空白列 {pad_col} 不应带删除线"
        );
    }
    assert_eq!(wrapped_grid.cell(9, 2).style, style::todo_text_done());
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

#[test]
fn compact_all_completed_collapses_to_hint_and_expands() {
    let call = plan(
        vec![
            ("done one", PlanStepView::Completed),
            ("done two", PlanStepView::Completed),
            ("done three", PlanStepView::Completed),
            ("done four", PlanStepView::Completed),
            ("done five", PlanStepView::Completed),
            ("done six", PlanStepView::Completed),
        ],
        None,
    );
    let view = match call.detail.as_deref() {
        Some(ToolDetailView::Plan(view)) => view,
        _ => panic!("expected plan view"),
    };
    assert!(has_more(view, 60), "全完成计划必须可点击展开");
    assert_eq!(rows(&call, 60, false), 2, "标题 + 折叠提示");
    let compact = flat(&call, 60, false);
    assert!(
        compact.contains("All 6 steps completed"),
        "全完成必须折叠为提示：{compact}"
    );
    assert!(
        !compact.contains("done one"),
        "紧凑态不铺已完成清单：{compact}"
    );
    let expanded = flat(&call, 60, true);
    assert!(expanded.contains("[x] done one"), "{expanded}");
    assert!(rows(&call, 60, true) > rows(&call, 60, false));
}

#[test]
fn compact_hides_completed_prioritizes_in_progress_and_caps_five() {
    let call = plan(
        vec![
            ("done a", PlanStepView::Completed),
            ("done b", PlanStepView::Completed),
            ("done c", PlanStepView::Completed),
            ("active work", PlanStepView::InProgress),
            ("todo 1", PlanStepView::Pending),
            ("todo 2", PlanStepView::Pending),
            ("todo 3", PlanStepView::Pending),
            ("todo 4", PlanStepView::Pending),
            ("todo 5", PlanStepView::Pending),
        ],
        None,
    );
    let compact = flat(&call, 70, false);
    assert!(compact.contains("[~] active work"), "{compact}");
    for item in ["todo 1", "todo 2", "todo 3", "todo 4"] {
        assert!(compact.contains(&format!("[ ] {item}")), "{compact}");
    }
    assert!(!compact.contains("done a"), "紧凑态隐藏已完成：{compact}");
    assert!(!compact.contains("todo 5"), "最多展示 5 条待办：{compact}");
    assert!(
        compact.contains("… 3 completed · +1 more"),
        "摘要行必须说明隐藏数量：{compact}"
    );
    assert_eq!(
        rows(&call, 70, false) as usize,
        compact.lines().count(),
        "rows 与 draw 同源"
    );
    let expanded = flat(&call, 70, true);
    assert!(expanded.contains("[x] done a"), "{expanded}");
    assert!(expanded.contains("[ ] todo 5"), "{expanded}");
}

#[test]
fn compact_truncates_long_step_single_line_and_is_expandable() {
    let long = "step with a deliberately long description that must be truncated on a single line";
    let call = plan(vec![(long, PlanStepView::Pending)], None);
    let view = match call.detail.as_deref() {
        Some(ToolDetailView::Plan(view)) => view,
        _ => panic!("expected plan view"),
    };
    assert!(has_more(view, 30), "单行被截断时必须可展开");
    assert_eq!(rows(&call, 30, false), 2, "紧凑态单行截断，不折行");
    let compact = flat(&call, 30, false);
    assert!(compact.contains('…'), "超宽步骤必须单行省略：{compact}");
    assert!(
        rows(&call, 30, true) > 2,
        "展开态恢复完整折行：{}",
        flat(&call, 30, true)
    );
}

#[test]
fn short_incomplete_plan_is_not_expandable_but_completed_is() {
    let short = plan(
        vec![
            ("one", PlanStepView::Pending),
            ("two", PlanStepView::InProgress),
        ],
        None,
    );
    let view = match short.detail.as_deref() {
        Some(ToolDetailView::Plan(view)) => view,
        _ => panic!("expected plan view"),
    };
    assert!(!has_more(view, 60), "短未完成计划无需展开");
    assert!(!super::super::has_expandable_content(&short, 60));
    let step_rows = rows(&short, 60, false);
    assert!(
        super::super::card_regions(&short, 60, super::super::Folds::default(), step_rows)
            .is_empty(),
        "不可展开时不得登记点击面"
    );

    let done = plan(vec![("one", PlanStepView::Completed)], None);
    assert!(super::super::has_expandable_content(&done, 60));
    let step_rows = rows(&done, 60, false);
    assert_eq!(
        super::super::card_regions(&done, 60, super::super::Folds::default(), step_rows).len(),
        1,
        "全完成折叠后点击可展开"
    );
}
