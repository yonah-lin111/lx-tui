//! 进程卡片与计划卡片的渲染测试：宽/窄/零宽、中文宽字符、无输出、展开与几何一致。
//!
//! 断言口径与文件工具一致：`rows` 与 `draw` 推进行数必须相等（否则滚动条、
//! 置顶行与命中矩形都会漂移）。

use ratatui::layout::Rect;

use crate::app::state::{
    CommandView, InteractionAction, PlanSnapshotView, PlanStepView, ProcessInteractionView,
    ProcessStateView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::tool::{draw, rows};

#[allow(unused_imports)]
use super::*;

/// 构造一个运行中的命令卡片（六行以上输出）。
fn running_command(output: &str) -> ToolCallView {
    ToolCallView {
        call_id: "call-1".into(),
        name: "exec_command".into(),
        position: 0,
        arguments_json: r#"{"cmd":"cargo test"}"#.into(),
        status: ToolStatus::Running,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Command(CommandView {
            process_session_id: Some(12),
            command: "cargo test chat::tools".into(),
            cwd: "/workspace/lx".into(),
            tty: false,
            duration_ms: None,
            state: ProcessStateView::Running,
            output_preview: Vec::new(),
            truncated: false,
            dropped_bytes: 0,
            output_tail: output.to_string(),
            started_at_ms: Some(crate::db::now_ms()),
            ended_at_ms: None,
        }))),
        model_output: None,
    }
}

/// 交互卡片。
fn interaction(output: &str, input: Option<&str>) -> ToolCallView {
    ToolCallView {
        call_id: "call-2".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: r#"{"session_id":12}"#.into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: if input.is_some() {
                    InteractionAction::SendInput
                } else {
                    InteractionAction::ReadOutput
                },
                process_session_id: 12,
                command: "cargo test chat::tools".into(),
                input_preview: input.map(str::to_string),
                output: output.to_string(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    }
}

/// 计划卡片。
fn plan(steps: Vec<(&str, PlanStepView)>) -> ToolCallView {
    ToolCallView {
        call_id: "call-3".into(),
        name: "update_plan".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Plan(PlanSnapshotView {
            revision: 1,
            explanation: Some("checking behavior".into()),
            steps: steps
                .into_iter()
                .map(|(text, status)| (text.to_string(), status))
                .collect(),
        }))),
        model_output: None,
    }
}

/// 渲染卡片并返回（整块文本，推进行数）。
///
/// 宽度 0 时网格不可用（`Grid` 要求非零尺寸），仍调用 `draw` 验证「不推进不 panic」。
fn render(call: &ToolCallView, width: u16, expanded: bool) -> (String, usize) {
    let height = rows(call, width, folds(expanded)).max(1) as u16;
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(&mut grid, rect, 0, &mut row_index, call, 0, folds(expanded));
    let mut lines: Vec<String> = Vec::new();
    for y in rect.y..rect.bottom() {
        let mut line = String::new();
        for x in rect.x..rect.right() {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                line.push(glyph.ch);
            }
        }
        lines.push(line.trim_end().to_string());
    }
    (lines.join("\n"), row_index)
}

#[test]
fn rows_and_draw_agree_for_every_width_and_state() {
    let long_output: String = (0..40).map(|index| format!("line {index}\n")).collect();
    let cases = vec![
        running_command(&long_output),
        running_command(""),
        interaction("hello\n", None),
        interaction("", Some("yes\\n")),
        plan(vec![
            ("one", PlanStepView::Completed),
            ("two", PlanStepView::InProgress),
            ("three", PlanStepView::Pending),
        ]),
    ];
    for call in &cases {
        for width in [
            0u16, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 20, 40, 80, 120,
        ] {
            for expanded in [false, true] {
                let (rendered, advanced) = render(call, width, expanded);
                let expected = rows(call, width, folds(expanded));
                // 宽度 0 不占行、也不推进（外层布局已跳过该块）。
                assert_eq!(
                    advanced, expected,
                    "{} 宽 {width} 展开 {expanded}：绘制行数必须等于 rows",
                    call.name
                );
                if width > 0 {
                    assert!(
                        !rendered.contains('\u{fffd}'),
                        "{} 宽 {width} 展开 {expanded}：不得产生替换字符：\n{rendered}",
                        call.name
                    );
                }
            }
        }
    }
}

#[test]
fn running_command_card_shows_only_the_command_and_guide() {
    // 长任务：命令 + 独立叶子引导；输出一律不进消息列表（完整日志在面板里）。
    let output = "running 24 tests\ntest read::empty_file ... ok\ntest result: ok\n";
    let (text, _) = render(&running_command(output), 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "■ Run command");
    assert_eq!(lines[1], "  ├─ $ cargo test chat::tools (running)");
    assert_eq!(
        lines[2],
        format!("  └─ {}", crate::ui::text::agent::running_task_guide(true))
    );
    assert!(!text.contains("test result: ok"), "不渲染任何输出：{text}");
    assert!(!text.contains("cwd:"), "不再渲染 cwd：{text}");
    assert_eq!(lines.len(), 3, "标题 + 命令 + 引导叶子：{text}");
}

#[test]
fn running_card_never_prints_output_rows() {
    // 运行中的卡片只留引导行：输出只在后台任务面板里。
    let output: String = (0..10).map(|index| format!("line {index}\n")).collect();
    let (text, _) = render(&running_command(&output), 60, false);
    assert!(!text.contains("line 9"), "不渲染输出：{text}");
    assert!(!text.contains("line 0"), "不渲染输出：{text}");
    assert!(!text.contains("… +"), "运行中不给省略提示：{text}");
}

#[test]
fn command_without_output_has_no_placeholder() {
    // 尚无输出时不画「等待中」占位（那是本地命令卡片的口径）；只留命令 + 引导。
    let (text, _) = render(&running_command(""), 60, false);
    assert!(!text.contains("Waiting for output"), "无输出占位：{text}");
    assert!(
        text.contains(crate::ui::text::agent::TASK_OPEN_GUIDE),
        "引导行始终在：{text}"
    );
    assert!(
        !text.lines().any(|line| line.trim_end().ends_with(" open")),
        "{text}"
    );
}

#[test]
fn interaction_card_distinguishes_verbs_and_shows_the_saved_output() {
    // 动词按动作区分（Read command output / Send input），本次调用保存的输出可见。
    let (read, _) = render(&interaction("later output\n", None), 60, false);
    assert!(
        read.contains(text::agent::VERB_READ_OUTPUT),
        "空写是 Read command output：{read}"
    );
    assert!(read.contains("later output"), "本次输出是调用结果：{read}");

    let (send, _) = render(&interaction("", Some("yes\\n")), 60, false);
    assert!(send.contains("Send input"), "非空写是 Send input：{send}");
    assert!(
        send.contains("stdin: yes\\n"),
        "输入预览带 stdin: 前缀：{send}"
    );
    for text in [read, send] {
        assert!(
            !text.contains(crate::ui::text::agent::TASK_OPEN_GUIDE),
            "交互卡片没有面板引导：{text}"
        );
    }
}

#[test]
fn plan_card_renders_three_markers_and_count() {
    let call = plan(vec![
        ("Implement command tools", PlanStepView::Completed),
        ("Verify process cleanup", PlanStepView::InProgress),
        ("Review terminal display", PlanStepView::Pending),
    ]);
    let (text, _) = render(&call, 70, false);
    assert!(text.contains("[x] Implement command tools"), "{text}");
    assert!(text.contains("[~] Verify process cleanup"), "{text}");
    assert!(text.contains("[ ] Review terminal display"), "{text}");
    assert!(
        text.contains("1/3 completed"),
        "完成计数只认 completed：{text}"
    );
    assert!(
        !text.contains("checking behavior"),
        "Plan 卡片不再显示 explanation：{text}"
    );
}

#[test]
fn empty_plan_card_says_cleared() {
    let (text, _) = render(&plan(Vec::new()), 50, false);
    assert!(text.contains("Plan cleared"), "{text}");
    assert!(!text.contains("completed"), "清空不显示计数：{text}");
}

#[test]
fn wide_characters_and_long_steps_wrap_without_breaking_geometry() {
    let call = plan(vec![(
        "执行命令工具并验证进程清理与终端显示的中文步骤名称",
        PlanStepView::InProgress,
    )]);
    for width in [10u16, 20, 30] {
        let (text, advanced) = render(&call, width, false);
        assert_eq!(
            advanced,
            rows(&call, width, folds(false)),
            "中文换行后几何仍一致"
        );
        assert!(!text.contains('\u{fffd}'), "不得按字节切断宽字符：{text}");
    }
}

#[test]
fn long_command_is_truncated_with_an_ellipsis() {
    let mut call = running_command("");
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = "x".repeat(400);
    }
    let (text, _) = render(&call, 40, false);
    assert!(text.contains('…'), "超长命令尾部省略：{text}");
    assert!(!text.contains(&"x".repeat(80)), "不应整段铺开");
}

#[test]
fn zero_width_card_draws_nothing() {
    let call = running_command("output\n");
    assert_eq!(rows(&call, 0, folds(false)), 0);
    let rect = Rect::new(0, 0, 0, 1);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(&mut grid, rect, 0, &mut row_index, &call, 0, folds(false));
    assert_eq!(row_index, 0, "宽度 0 不推进任何行");
}

#[test]
fn failed_exit_is_visible_on_the_card() {
    let mut call = running_command("boom\n");
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.state = ProcessStateView::Exited { code: Some(2) };
        view.ended_at_ms = Some(crate::db::now_ms());
    }
    let (text, _) = render(&call, 60, false);
    assert!(
        text.contains("exit 2"),
        "非零退出必须显示真实退出码：{text}"
    );
}

#[test]
fn header_is_clean_and_has_no_corner_details_marker() {
    let call = running_command("out\n");
    let (folded, _) = render(&call, 60, false);
    let title = folded.lines().next().unwrap_or("");
    assert_eq!(title, "■ Run command");
    assert!(
        folded.contains("$ cargo test chat::tools (running)"),
        "状态放在命令行括号内：{folded}"
    );
    assert!(
        !folded.contains(text::agent::FILE_DIFF_COLLAPSE),
        "进程卡片没有展开态，不该出现 collapse：{folded}"
    );
    // 极窄：保留方块与动词。
    let (narrow, _) = render(&call, 14, false);
    assert!(narrow.contains('■'), "极窄保留方块：{narrow:?}");
    assert!(narrow.contains("Run"), "极窄保留动词：{narrow:?}");
}

#[test]
fn running_card_guide_is_a_separate_leaf_node() {
    let call = running_command("line\n");
    let (text, _) = render(&call, 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with('■'), "首行是标题：{text}");
    assert!(
        lines[1].starts_with(text::agent::TREE_BRANCH),
        "命令是分支节点：{text}"
    );
    assert!(
        lines[2].starts_with(text::agent::TREE_LEAF)
            && lines[2].contains(text::agent::TASK_OPEN_GUIDE),
        "引导是独立的末梢叶子节点：{text}"
    );
    assert_eq!(
        text.matches(text::agent::TREE_LEAF).count(),
        1,
        "引导叶子收口：{text}"
    );
}

#[test]
fn command_prompt_marker_is_ascii_and_short() {
    let label = text::agent::COMMAND_PROMPT_PREFIX;
    assert!(label.is_ascii());
    assert!(!label.is_empty());
}

// ===== 树形版式（`│` 中间行 + `└─` 收口）=====

#[test]
fn leaf_closes_the_running_guide_node() {
    let output = "aaa\nbbb\nccc\nddd\n";
    let (text, _) = render(&running_command(output), 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with('■'), "第 1 行是标题：{text}");
    assert!(
        lines[1].starts_with(text::agent::TREE_BRANCH),
        "运行中命令是分支节点：{text}"
    );
    assert!(
        lines[2].starts_with(text::agent::TREE_LEAF),
        "引导是收口节点：{text}"
    );
    for line in &lines[1..] {
        assert!(
            [
                text::agent::TREE_BRANCH,
                text::agent::TREE_BAR,
                text::agent::TREE_LEAF,
                text::agent::TREE_PAD,
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix)),
            "树体行必须有连接符：{line:?}"
        );
    }
    assert_eq!(
        text.matches(text::agent::TREE_LEAF).count(),
        1,
        "整张卡片只有一个收口：{text}"
    );
}

#[test]
fn tree_uses_branch_bar_and_leaf_on_aligned_columns() {
    // 命令 + 输出两个节点：命令 `├─`、输出首行 `└─`、输出续行空白。
    let (text, _) = render(&interaction("out\nsecond\n", None), 60, false);
    assert!(
        text.contains(text::agent::TREE_BRANCH),
        "多节点卡片必须有分支连接符：{text}"
    );
    // `│` 与 `└` 落在同一列，树干连成一条线。
    let bar_col = text::agent::TREE_BAR
        .find(text::agent::MARKER_TREE_BAR)
        .expect("`│` 位置");
    let leaf_col = text::agent::TREE_LEAF.find('└').expect("`└` 位置");
    assert_eq!(bar_col, leaf_col, "`│` 与 `└` 必须同列：{text}");
}

#[test]
fn tree_prefixes_are_equal_width_so_content_stays_aligned() {
    // `  │  ` / `  └─ ` / 空白前缀必须等宽，否则正文会左右错位（视觉上树干断裂）。
    for prefix in [text::agent::TREE_LEAF, text::agent::TREE_PAD] {
        assert_eq!(
            text::agent::TREE_BAR.width(),
            prefix.width(),
            "树体与空白前缀必须等宽"
        );
    }
    let (text, _) = render(&running_command("out\n"), 60, false);
    let prefixes = [
        text::agent::TREE_BRANCH,
        text::agent::TREE_BAR,
        text::agent::TREE_LEAF,
        text::agent::TREE_PAD,
    ];
    for line in text.lines().skip(1) {
        let prefix = prefixes
            .into_iter()
            .find(|prefix| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("树体行缺少连接符：{line:?}"));
        assert!(
            !line.strip_prefix(prefix).unwrap_or("").is_empty(),
            "每行都有正文：{text}"
        );
    }
}

#[test]
fn running_card_never_shows_output_or_ellipsis_hint() {
    // 「还有多少行没显示」由面板回答：卡片只画命令与引导，不画输出与省略提示。
    let output: String = (0..40).map(|index| format!("line {index}\n")).collect();
    let (text, _) = render(&running_command(&output), 60, false);
    assert!(!text.contains("… +"), "运行中没有 `… +N` 省略提示：{text}");
    assert!(!text.contains("more lines"), "不再提 more lines：{text}");
    assert!(!text.contains("line 39"), "输出不上卡片：{text}");
    assert!(!text.contains("line 0"), "输出不上卡片：{text}");
}

#[test]
fn command_line_has_a_shell_prompt_marker() {
    let (text, _) = render(&running_command("out\n"), 60, false);
    assert!(
        text.contains(&format!(
            "{}cargo test chat::tools",
            text::agent::COMMAND_PROMPT_PREFIX
        )),
        "命令行带 `$ ` 提示符：{text}"
    );
}

#[test]
fn interaction_card_keeps_the_command_and_saved_output_rows() {
    // `write_stdin` 是调用快照：命令、状态与本次输出各成一个节点。
    let (text, _) = render(&interaction("new line\n", Some("yes\\n")), 60, false);
    let lines: Vec<&str> = text.lines().collect();
    let command_line = lines
        .iter()
        .position(|line| line.contains("cargo test chat::tools"))
        .expect("命令在树体首行");
    assert!(command_line > 0, "命令在标题行之下：{text}");
    assert!(
        lines[command_line].starts_with(text::agent::TREE_BRANCH),
        "命令是中间节点：{text}"
    );
    assert!(text.contains("stdin: yes\\n"), "stdin 预览带前缀：{text}");
    assert!(text.contains("new line"), "本次输出是调用结果：{text}");
    assert!(
        !text.contains(crate::ui::text::agent::TASK_OPEN_GUIDE),
        "没有面板引导：{text}"
    );
    assert!(
        !text.lines().any(|line| line.trim_end().ends_with(" open")),
        "没有 open 入口行：{text}"
    );
}

#[test]
fn plan_steps_use_the_tree_and_omit_explanation() {
    let call = plan(vec![
        ("one", PlanStepView::Completed),
        ("two", PlanStepView::Pending),
    ]);
    let (text, _) = render(&call, 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].contains("1/2 completed"), "完成计数在标题：{text}");
    assert!(
        lines[1].starts_with(text::agent::TREE_LEAF) && lines[1].contains("[x] one"),
        "步骤块首行收口：{text}"
    );
    assert!(
        lines[2].starts_with(text::agent::TREE_PAD) && lines[2].contains("[ ] two"),
        "步骤续行左对齐：{text}"
    );
    assert_eq!(
        lines.len(),
        3,
        "只显示标题与步骤行，不显示 explanation：{text}"
    );
    assert!(
        !text.contains("checking behavior"),
        "不显示 explanation：{text}"
    );
    // 没有解释时，最后一条步骤自己收口（树干照样只有一根）。
    let mut without = call.clone();
    if let Some(ToolDetailView::Plan(view)) = without.detail.as_deref_mut() {
        view.explanation = None;
    }
    let (text, _) = render(&without, 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[1].starts_with(text::agent::TREE_LEAF),
        "无解释时步骤块首行收口：{text}"
    );
    assert_eq!(text.matches(text::agent::TREE_LEAF).count(), 1, "{text}");
}

#[test]
fn empty_plan_also_closes_with_a_leaf() {
    let (text, _) = render(&plan(Vec::new()), 50, false);
    let last = text.lines().last().expect("至少两行");
    assert!(
        last.starts_with(text::agent::TREE_LEAF),
        "空计划同样用直角收口：{text}"
    );
}

#[test]
fn running_process_keeps_breathing_only_while_call_status_is_running() {
    // 颜色冻结（Q2）：`call.status == Completed` 后即便后台进程仍在跑，方块也恒静止绿色。
    let mut settled = running_command("out\n");
    settled.status = ToolStatus::Completed;
    let rect = Rect::new(0, 0, 60, 30);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &settled,
        text::agent::STEP_BREATH_TICKS,
        folds(false),
    );
    assert_eq!(
        grid.cell(rect.x, rect.y).ch,
        text::agent::STEP_MARK_FILLED,
        "已结算的进程卡片即使后台仍在跑也必须静止实心"
    );

    // 只有工具本身处于 Running 时才随相位呼吸。
    let running = running_command("out\n");
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &running,
        text::agent::STEP_BREATH_TICKS,
        folds(false),
    );
    assert_eq!(
        grid.cell(rect.x, rect.y).ch,
        text::agent::STEP_MARK_HOLLOW,
        "工具本身仍在运行中时跟随呼吸相位"
    );
}

#[test]
fn finished_process_stops_breathing() {
    let mut call = running_command("out\n");
    call.status = ToolStatus::Completed;
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.state = ProcessStateView::Exited { code: Some(0) };
    }
    let rect = Rect::new(0, 0, 60, 30);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &call,
        text::agent::STEP_BREATH_TICKS,
        folds(false),
    );
    assert_eq!(
        grid.cell(rect.x, rect.y).ch,
        text::agent::STEP_MARK_FILLED,
        "已退出的进程停为实心方块（不随相位变化）"
    );
}

// ===== 非零退出不应被画成失败（真实案例回归，design §14.7）=====

/// 构造一个已退出的命令卡片（指定退出码与工具状态）。
fn exited_command(code: i32, status: ToolStatus, error: Option<&str>) -> ToolCallView {
    let mut call = running_command("35293\n---\n0\n");
    call.status = status;
    call.error = error.map(str::to_string);
    let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() else {
        panic!("expected command view");
    };
    view.state = ProcessStateView::Exited { code: Some(code) };
    view.ended_at_ms = Some(crate::db::now_ms());
    call
}

/// 首行方块的前景色（行首标记）。
fn mark_style(call: &ToolCallView) -> ratatui::style::Style {
    let area = Rect::new(0, 0, 100, 12);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    draw(&mut grid, area, 0, &mut row, call, 0, folds(false));
    grid.cell(area.x, 0).style
}

#[test]
fn non_zero_exit_keeps_the_tool_color_instead_of_red() {
    // `grep -c` 无匹配返回 1、`pgrep` 无匹配返回 1：这是答案，不是失败。
    // 工具状态是 Completed，方块必须保持工具色（不是红色）。
    let call = exited_command(1, ToolStatus::Completed, None);
    let style = mark_style(&call);
    assert_ne!(
        style.fg,
        style::agent_fail().fg,
        "非零退出不得画成失败红方块"
    );
    // 退出码仍然显示在标题行上（信息不丢）。
    let text = render_row(&call, 100).0;
    assert!(text.contains("exit 1"), "退出码仍可见：{text}");
    assert!(!text.contains("Failed"), "不显示 Failed：{text}");
}

#[test]
fn timeout_still_renders_the_red_failure_mark() {
    // 真正的失败（超时）必须仍然是失败红，不能被上一条放宽掉。
    let mut call = exited_command(1, ToolStatus::Failed, Some("Timed out"));
    let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() else {
        panic!("expected command view");
    };
    view.state = ProcessStateView::TimedOut;
    let style = mark_style(&call);
    assert_eq!(
        style.fg,
        Some(ratatui::style::Color::Rgb(0xd9, 0x6b, 0x6b)),
        "超时仍必须是柔化珊瑚红 #d96b6b"
    );
}

// ===== 消息列表不再显示运行时长（时长只在后台任务面板）=====

#[test]
fn running_card_shows_running_without_elapsed_time() {
    let call = running_command("out\n");
    let (text, _) = render(&call, 80, false);
    assert!(
        text.contains("$ cargo test chat::tools (running)"),
        "运行中在命令行括号内显示 (running)：{text}"
    );
    assert!(!text.contains("12s"), "运行中不出现时长：{text}");
}

#[test]
fn finished_card_shows_exit_code_and_duration_in_command_parentheses() {
    let mut call = running_command("out\n");
    call.status = ToolStatus::Completed;
    let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() else {
        panic!("expected command view");
    };
    view.state = ProcessStateView::Exited { code: Some(0) };
    view.duration_ms = Some(241);
    let (text, _) = render(&call, 80, false);
    assert!(
        text.contains("$ cargo test chat::tools (exit 0, 241ms)"),
        "终态括号显示退出码与耗时：{text}"
    );

    let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() else {
        panic!("expected command view");
    };
    view.duration_ms = None;
    let (no_dur, _) = render(&call, 80, false);
    assert!(
        no_dur.contains("$ cargo test chat::tools (exit 0)"),
        "{no_dur}"
    );
}

// ===== 末尾展开/收起行的宽度让位（整项丢弃，不截半段）=====

#[test]
fn finished_process_card_has_no_guide_and_no_ellipsis() {
    // 终态：不再有打开面板的引导（面板是给「还在跑」的东西看的），
    // 改为命令 + 输出首尾预览，行数与 `rows()` 一致。
    let mut call = running_command("out\n");
    let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() else {
        panic!("expected command view");
    };
    view.state = ProcessStateView::Exited { code: Some(0) };
    let (text, advanced) = render(&call, 60, false);
    assert_eq!(advanced, rows(&call, 60, folds(false)), "几何口径一致");
    assert!(!text.contains(text::agent::TASK_OPEN_GUIDE), "{text}");
    assert!(
        !text.lines().any(|line| line.trim_end().ends_with(" open")),
        "{text}"
    );
    assert!(text.contains("(exit 0)"), "{text}");
    assert!(text.contains("out"), "终态保留输出预览：{text}");
    assert!(
        text.lines().last().is_some_and(|line| {
            line.starts_with(text::agent::TREE_LEAF) || line.starts_with(text::agent::TREE_PAD)
        }),
        "输出走同一棵树并收口：{text}"
    );
}

#[test]
fn failed_and_interrupted_commands_with_or_without_detail_show_inline_error() {
    // detail == Some(Command) with Failed + error
    let failed_with_detail = exited_command(1, ToolStatus::Failed, Some("permission denied"));
    let (rendered, grid_rect) = {
        let h = rows(&failed_with_detail, 80, folds(false)).max(1) as u16;
        let rect = Rect::new(0, 0, 80, h);
        let mut grid = Grid::new(rect);
        let mut row = 0;
        draw(
            &mut grid,
            rect,
            0,
            &mut row,
            &failed_with_detail,
            0,
            folds(false),
        );
        assert_eq!(row, usize::from(h));
        (grid, rect)
    };
    assert_eq!(rendered.cell(0, 0).style.fg, style::agent_fail().fg);
    let text = grid_text(&rendered, grid_rect);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Run command · failed");
    assert_eq!(
        lines[1].trim_end(),
        "  ├─ $ cargo test chat::tools — permission denied"
    );

    // detail == None with Failed + error (routed through file_summary fallback)
    let no_detail = ToolCallView {
        call_id: "call-no-detail".into(),
        name: "exec_command".into(),
        position: 0,
        arguments_json: r#"{"cmd":"cargo test --all"}"#.into(),
        status: ToolStatus::Interrupted,
        summary: None,
        error: Some("user cancelled".into()),
        result_json: None,
        detail: None,
        model_output: None,
    };
    let (nd_text, nd_rows) = render(&no_detail, 80, false);
    assert_eq!(nd_rows, 2);
    let nd_lines: Vec<&str> = nd_text.lines().collect();
    assert_eq!(nd_lines[0], "■ Run command · interrupted");
    assert_eq!(nd_lines[1], "  └─ $ cargo test --all — user cancelled");
}

#[test]
fn merged_command_group_nests_live_guide_and_avoids_duplicate_status() {
    use super::super::group::{self, GroupMode};
    use crate::ui::main_content::lx::history::paint::GroupSlot;

    let mut live = running_command("");
    live.call_id = "cmd-live".into();
    live.status = ToolStatus::Completed;
    if let Some(ToolDetailView::Command(v)) = live.detail.as_deref_mut() {
        v.command = "cargo watch".into();
    }
    let mut finished = running_command("ok\n");
    finished.call_id = "cmd-done".into();
    finished.status = ToolStatus::Completed;
    if let Some(ToolDetailView::Command(v)) = finished.detail.as_deref_mut() {
        v.command = "cargo test".into();
        v.state = ProcessStateView::Exited { code: Some(0) };
        v.duration_ms = Some(241);
    }

    let refs = [&live, &finished];
    let width = 80u16;
    let total_rows = 1usize
        + refs
            .iter()
            .enumerate()
            .map(|(index, call)| {
                group::body_rows(
                    call,
                    width,
                    folds(false),
                    GroupSlot {
                        index,
                        count: refs.len(),
                    },
                )
            })
            .sum::<usize>();
    let rect = Rect::new(0, 0, width, u16::try_from(total_rows).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row_index = 0;
    group::draw_group_header(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &refs,
        refs.len(),
        GroupMode::List,
        0,
        false,
    );
    for (index, call) in refs.iter().enumerate() {
        group::draw_body_animated(
            &mut grid,
            rect,
            0,
            &mut row_index,
            call,
            GroupSlot {
                index,
                count: refs.len(),
            },
            0,
            folds(false),
            false,
        );
    }
    assert_eq!(row_index, total_rows);
    let rendered = grid_text(&grid, rect);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Run command · 2 calls");
    assert_eq!(lines[1].trim_end(), "  ├─ $ cargo watch (running)");
    assert_eq!(
        lines[2].trim_end(),
        format!("  │  └─ {}", text::agent::TASK_OPEN_GUIDE)
    );
    assert_eq!(lines[3].trim_end(), "  │");
    assert_eq!(lines[4].trim_end(), "  └─ $ cargo test (exit 0, 241ms)");
    assert_eq!(lines[5].trim_end(), "     └─ ok");
    assert!(
        !rendered.contains("Exited 0"),
        "不再出现重复 Exited 0：{rendered}"
    );
}

// ===== review 回归：计划卡片的行数口径必须与绘制一致 =====

#[test]
fn empty_plan_with_an_explanation_keeps_rows_and_draw_in_step() {
    // 真实缺陷：`rows()` 无条件把解释行算进去，而 `draw()` 在空计划分支画完
    // `Plan cleared` 就 return，永不画解释。多算的 1 行会让该卡片之后的所有内容
    // 与命中矩形整体错位一行。模型发 `{steps: [], explanation: "..."}`（收尾
    // 清空计划时很常见）就会触发。
    let call = ToolCallView {
        call_id: "call-empty-plan".into(),
        name: "update_plan".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Plan(PlanSnapshotView {
            revision: 1,
            steps: Vec::new(),
            explanation: Some("wrapped up".into()),
        }))),
        model_output: None,
    };
    for width in [0u16, 1, 2, 10, 40, 120] {
        let (_, advanced) = render(&call, width, false);
        assert_eq!(
            advanced,
            rows(&call, width, folds(false)),
            "空计划 + 解释：宽 {width} 的绘制行数必须等于 rows"
        );
    }
}

#[test]
fn plan_row_indices_advance_even_when_rows_scroll_out_of_view() {
    // 真实缺陷：解释行的 `row_index += 1` 被写进了 `visible_row` 分支内，
    // 滚出视口时少加一行，其后所有内容都比 `layout` 认为的位置高一行。
    // 这里把滚动偏移推到卡片之外，验证推进行数仍与 `rows()` 相等。
    let call = plan(vec![
        ("one", PlanStepView::Completed),
        ("two", PlanStepView::InProgress),
    ]);
    let width = 40u16;
    let expected = rows(&call, width, folds(false));
    for scroll in [0usize, 1, 2, 5, 50] {
        let area = Rect::new(0, 0, width, 1);
        let mut grid = Grid::new(area);
        let mut row = 0usize;
        draw(&mut grid, area, scroll, &mut row, &call, 0, folds(false));
        assert_eq!(
            row, expected,
            "scroll={scroll} 时推进行数必须与 rows 相等（命中靠它）"
        );
    }
}

#[test]
fn plan_long_step_uses_hanging_indent_and_preserves_word_boundaries() {
    let call = plan(vec![
        (
            "更新 design.md 与 task.md 补充 Phase 8 统一有序待生效队列与 Esc 依次撤销设计",
            PlanStepView::Completed,
        ),
        (
            "实施 PendingTurnAction 有序队列（Model/Permission/Usage/Shell）、轮末 FIFO 执行、Esc LIFO 依次撤销、steer_strip 序号展示与流中 HookGroup 暂缓，并补齐单元测试提交",
            PlanStepView::InProgress,
        ),
        (
            "https://example.com/very/long/unbroken/path/segment/for/plan/wrapping",
            PlanStepView::Pending,
        ),
    ]);
    let (rendered, advanced) = render(&call, 91, false);
    assert_eq!(advanced, rows(&call, 91, folds(false)));
    assert!(rendered.contains("Esc LIFO"), "{rendered}");
    let hang_prefix = format!("{}{}", text::agent::TREE_PAD, "    ");
    let lines: Vec<&str> = rendered.lines().collect();
    let in_progress_start = lines
        .iter()
        .position(|line| line.starts_with(&format!("{}[~] ", text::agent::TREE_PAD)))
        .expect("in-progress start");
    let pending_start = lines
        .iter()
        .position(|line| line.starts_with(&format!("{}[ ] ", text::agent::TREE_PAD)))
        .expect("pending start");
    assert!(pending_start > in_progress_start + 1, "{rendered}");
    for cont in &lines[in_progress_start + 1..pending_start] {
        assert!(cont.starts_with(&hang_prefix), "9 列悬挂缩进：{cont:?}");
    }

    for width in [0u16, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 20, 30, 40, 80] {
        let (text, adv) = render(&call, width, false);
        assert_eq!(adv, rows(&call, width, folds(false)), "width={width}");
        assert!(!text.contains('\u{fffd}'), "width={width}: {text}");
    }
}
