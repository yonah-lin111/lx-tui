//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::state::{
    CommandView, InteractionAction, ProcessInteractionView, ProcessStateView, ToolDetailView,
};

pub(super) fn command_call(
    state: ProcessStateView,
    output: &str,
    duration_ms: Option<u64>,
) -> ToolCallView {
    ToolCallView {
        call_id: "call-1".into(),
        name: "exec_command".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Command(CommandView {
            process_session_id: Some(1),
            command: "cargo test".into(),
            cwd: "/w".into(),
            tty: false,
            state,
            duration_ms,
            output_preview: Vec::new(),
            truncated: false,
            dropped_bytes: 0,
            output_tail: output.to_string(),
            started_at_ms: None,
            ended_at_ms: None,
        }))),
        model_output: None,
    }
}

#[test]
fn finished_command_is_a_tree_with_status_duration_and_output() {
    let call = command_call(
        ProcessStateView::Exited { code: Some(2) },
        "boom\n",
        Some(1_200),
    );
    let text = flat(&call, 60, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    let title = lines[0].trim_end();
    assert_eq!(title, "■ Run command");
    assert!(
        lines[1].contains("$ cargo test (exit 2, 1.2s)"),
        "状态与耗时在命令行括号内：{text}"
    );
    assert!(text.contains("boom"), "{text}");
}

#[test]
fn running_command_hides_output_and_points_at_the_panel() {
    let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
    let mut call = command_call(ProcessStateView::Running, &output, None);
    call.status = ToolStatus::Running;
    let text = flat(&call, 60, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Run command");
    assert_eq!(lines[1].trim_end(), "  ├─ $ cargo test (running)");
    assert_eq!(
        lines[2].trim_end(),
        format!("  └─ {}", text::agent::TASK_OPEN_AND_BACKGROUND_GUIDE)
    );
    assert!(!text.contains("line 0"), "{text}");
    assert!(!text.contains("more lines"), "{text}");

    // 转入后台后（工具已结算但进程仍在运行），隐去 `ctrl+b background` 提示。
    call.status = ToolStatus::Completed;
    let bg_text = flat(&call, 60, Folds::default());
    let bg_lines: Vec<&str> = bg_text.lines().collect();
    assert_eq!(
        bg_lines[2].trim_end(),
        format!("  └─ {}", text::agent::TASK_OPEN_GUIDE)
    );
}

#[test]
fn interaction_shows_saved_output_and_status() {
    let call = ToolCallView {
        call_id: "call-2".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: InteractionAction::ReadOutput,
                process_session_id: 1,
                command: "cargo test".into(),
                input_preview: None,
                output: "late output\n".into(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    };
    let text = flat(&call, 60, Folds::default());
    assert!(text.contains(text::agent::VERB_READ_OUTPUT), "{text}");
    assert!(text.contains("$ cargo test (running)"), "{text}");
    assert!(text.contains("late output"), "{text}");
}

#[test]
fn output_preview_keeps_head_tail_and_counts_hidden_rows() {
    let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
    let call = command_call(ProcessStateView::Exited { code: Some(0) }, &output, None);
    let text = flat(&call, 40, Folds::default());
    assert!(
        text.contains("line 0") && text.contains("line 19"),
        "{text}"
    );
    assert!(text.contains("more lines"), "{text}");
    assert!(output_expandable(&call, 40));
    assert!(
        !output_expandable(&call, 40)
            || rows(&call, 40, folds(true)) > rows(&call, 40, folds(false))
    );
}

/// 参数与输出各是一个节点：命令首行 `├─`、输出首行 `└─`，输出其余行左对齐。
#[test]
fn folded_blocks_use_per_node_connectors() {
    let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
    let mut call = command_call(ProcessStateView::Exited { code: Some(0) }, &output, None);
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = format!("echo {}", "y".repeat(300));
    }
    for expanded in [false, true] {
        let text = flat(
            &call,
            60,
            Folds {
                body: expanded,
                output: expanded,
            },
        );
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows.len() > 4, "{text}");
        assert!(
            rows[1].starts_with(text::agent::TREE_BRANCH),
            "折叠 {expanded}：命令首行是分支：{text}"
        );
        let output_row = rows
            .iter()
            .position(|line| line.contains("line 0"))
            .unwrap_or_else(|| panic!("缺少输出首行：{text}"));
        assert!(
            rows[output_row].starts_with(text::agent::TREE_LEAF),
            "折叠 {expanded}：输出首行收口：{text}"
        );
        assert!(
            rows[output_row + 1..]
                .iter()
                .all(|line| line.starts_with(text::agent::TREE_PAD)),
            "折叠 {expanded}：输出续行左对齐：{text}"
        );
        assert_eq!(
            text.matches(text::agent::TREE_BRANCH).count(),
            1,
            "折叠 {expanded}：命令只占一个分支符：{text}"
        );
        assert_eq!(
            text.matches(text::agent::TREE_LEAF).count(),
            1,
            "折叠 {expanded}：输出只占一个收口符：{text}"
        );
    }
}

/// `Send input`：命令节点 + 带 `stdin: ` 前缀的输入节点。
#[test]
fn send_input_shows_the_input_after_the_command() {
    let call = ToolCallView {
        call_id: "call-3".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Running,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: InteractionAction::SendInput,
                process_session_id: 1,
                command: "bc".into(),
                input_preview: Some("2+3*4\\n".into()),
                output: String::new(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    };
    let text = flat(&call, 60, Folds::default());
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows[0].trim_end(), "■ Send input");
    assert_eq!(rows[1].trim_end(), "  ├─ $ bc (running)");
    assert_eq!(rows[2].trim_end(), "  └─ stdin: 2+3*4\\n");
    let input_styles = |expanded: bool| {
        let (_, output) = sections(
            &call,
            60,
            Folds {
                body: false,
                output: expanded,
            },
        );
        let segs = &tree::layout(&output, 60).rows[0].segments;
        (segs[0].style, segs[1].style)
    };
    assert_eq!(
        input_styles(false),
        (style::agent_step_detail(), style::muted()),
        "默认折叠态 stdin: 与正文均为压暗色"
    );
    assert_eq!(
        input_styles(true),
        (style::agent_step_detail(), style::muted()),
        "展开后仍保持压暗灰色"
    );
}

/// TTY 回显与输入相同：只显示输入，不重复输出。
#[test]
fn send_input_does_not_repeat_the_echoed_input() {
    let call = ToolCallView {
        call_id: "call-4".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: InteractionAction::SendInput,
                process_session_id: 1,
                command: "cat".into(),
                input_preview: Some("hello\\n".into()),
                output: "hello\n".into(),
                state: ProcessStateView::Interrupted,
                exit_code: None,
                duration_ms: Some(1_500),
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    };
    let text = flat(&call, 60, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Send input");
    assert!(lines[1].contains("$ cat (interrupted, 1.5s)"), "{text}");
    assert_eq!(
        text.matches("hello").count(),
        1,
        "回显与输入只保留一份：{text}"
    );
    assert!(text.contains("stdin: hello\\n"), "保留输入预览：{text}");
}

/// 回显之后还有真实响应：删掉回显行，保留响应。
#[test]
fn send_input_keeps_only_the_response_after_the_echo() {
    let call = ToolCallView {
        call_id: "call-5".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: InteractionAction::SendInput,
                process_session_id: 1,
                command: "cat".into(),
                input_preview: Some("hello\\n".into()),
                output: "hello\nworld\n".into(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    };
    let text = flat(&call, 60, Folds::default());
    assert_eq!(text.matches("hello").count(), 1, "回显不重复：{text}");
    assert!(text.contains("world"), "后续响应仍显示：{text}");
}

#[test]
fn truncation_facts_are_separate_nodes() {
    let output: String = (0..8)
        .map(|index| format!("line {index}…[truncated]\n"))
        .collect();
    let mut call = command_call(ProcessStateView::Exited { code: Some(0) }, &output, None);
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.truncated = true;
        view.dropped_bytes = 512;
    }
    let text = flat(&call, 60, Folds::default());
    assert!(text.contains("more lines [truncated]"), "{text}");
    assert_eq!(
        text.matches(text::agent::INLINE_TRUNCATED).count(),
        1,
        "只允许在 more lines 行出现一次 [truncated]：{text}"
    );
    assert!(!text.contains(text::agent::OUTPUT_LIMITED), "{text}");
    assert!(text.contains("earlier bytes dropped"), "{text}");
}

#[test]
fn params_and_output_fold_independently() {
    let output: String = (0..20).map(|n| format!("line {n}\n")).collect();
    let mut call = command_call(ProcessStateView::Exited { code: Some(0) }, &output, None);
    if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = format!("echo {}", "y".repeat(200));
    }
    let folded = rows(&call, 40, Folds::default());
    let params = rows(
        &call,
        40,
        Folds {
            body: true,
            output: false,
        },
    );
    let out = rows(
        &call,
        40,
        Folds {
            body: false,
            output: true,
        },
    );
    assert!(params > folded);
    assert!(out > folded);
    assert_ne!(params, out);
}

#[test]
fn interaction_with_long_output_and_echo_dedupe_behaves_consistently() {
    let long_output: String = (0..10).map(|n| format!("line {n}\n")).collect();
    let call = ToolCallView {
        call_id: "call-int-expand".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: InteractionAction::ReadOutput,
                process_session_id: 1,
                command: "cat".into(),
                input_preview: None,
                output: long_output,
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    };
    assert!(
        super::super::has_expandable_content(&call, 60),
        "长输出的 write_stdin 必须判定为可展开"
    );
    // 单行输入只消费一次回显：若输出里出现两次相同行（回显 + 真实输出），保留第二次。
    assert_eq!(without_echoed_input("hello\\n", "hello\nhello\n"), "hello");
    // 控制字符转义 `\u{3}` 与截断省略号 `…` 还原。
    assert_eq!(without_echoed_input("ab\\u{3}\\n", "ab\u{3}\nok\n"), "ok");
    assert_eq!(without_echoed_input("prefix…", "prefix_full_line\n"), "");
}

fn folds(expanded: bool) -> Folds {
    Folds {
        body: expanded,
        output: expanded,
    }
}

pub(super) fn flat(call: &ToolCallView, width: u16, folds: Folds) -> String {
    let rect = Rect::new(0, 0, width, 80);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, 0, folds, false);
    assert_eq!(row, rows(call, width, folds));
    let mut text = String::new();
    for y in 0..u16::try_from(row).unwrap_or(0) {
        for x in 0..width {
            text.push(grid.cell(x, y).ch);
        }
        text.push('\n');
    }
    text
}

#[test]
fn oversized_single_output_line_is_sampled_with_an_ellipsis() {
    let line = "x".repeat(super::super::MAX_OUTPUT_LINE_CHARS + 100);
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        &format!("{line}\n"),
        None,
    );
    let total = rows(&call, 80, Folds::default());
    assert!(total <= 200, "单行输出必须有界：{total} 行");
    let text = flat(&call, 80, Folds::default());
    assert!(text.contains('…'), "截断必须显式标出：{text}");
}
