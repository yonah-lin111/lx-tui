//! 单元测试；仅测试构建编译。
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
    assert!(running_text[0].contains("running"));
    assert!(done_text[0].contains("You run command"));
    assert!(done_text[0].contains("exit 0"));
    assert!(
        running_text
            .iter()
            .any(|line| line.contains(text::agent::TASK_OPEN_GUIDE)),
        "{running_text:?}"
    );
    assert!(!running_text.iter().any(|line| line.contains("line 0")));
    assert!(done_text.iter().any(|line| line.contains("(no output)")));
    assert!(!done_text[0].contains("running"), "终态不得残留运行文案");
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
