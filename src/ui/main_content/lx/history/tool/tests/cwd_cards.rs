//! `change_directory` 工具卡片测试：单行折叠、展开树、运行/失败/取消态、非折叠与禁止合并。

use super::*;
use crate::app::state::{
    AssistantStepView, CardSection, ChatMessageView, CwdToolDetailView, Lx, ToolCallView,
    ToolDetailView, ToolStatus, ToolSummary,
};
use crate::ui::main_content::lx::history::{CardKind, PaneCache, layout, render};

fn cwd_call(
    status: ToolStatus,
    args: &str,
    detail: Option<CwdToolDetailView>,
    error: Option<&str>,
) -> ToolCallView {
    ToolCallView {
        call_id: "call-cd".into(),
        name: "change_directory".into(),
        position: 0,
        arguments_json: args.into(),
        status,
        summary: detail.as_ref().map(|view| {
            Box::new(ToolSummary {
                path: Some(view.to.clone()),
                ..ToolSummary::default()
            })
        }),
        error: error.map(str::to_string),
        result_json: None,
        detail: detail.map(|view| Box::new(ToolDetailView::Cwd(view))),
        model_output: None,
    }
}

fn render_cwd(call: &ToolCallView, width: u16, expanded: bool, frame: usize) -> (String, Grid) {
    let total = rows(call, width, folds(expanded));
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(
        &mut grid,
        rect,
        0,
        &mut row_index,
        call,
        frame,
        folds(expanded),
    );
    assert_eq!(row_index, total, "绘制行数必须与 rows 一致");
    (grid_text(&grid, rect), grid)
}

#[test]
fn completed_change_directory_is_one_line_when_collapsed_and_expands_tree() {
    let (from_path, to_path, expected_from, expected_to) =
        if let Some(home) = crate::platform::home_dir() {
            (
                home.join("projects/lx-tui").to_string_lossy().into_owned(),
                home.join("projects/opencode-v2")
                    .to_string_lossy()
                    .into_owned(),
                "~/projects/lx-tui".to_string(),
                "~/projects/opencode-v2".to_string(),
            )
        } else {
            (
                "/ws/lx-tui".to_string(),
                "/ws/opencode-v2".to_string(),
                "/ws/lx-tui".to_string(),
                "/ws/opencode-v2".to_string(),
            )
        };
    let call = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"../opencode-v2","reason":"fix backend"}"#,
        Some(CwdToolDetailView {
            from: from_path,
            to: to_path,
            changed: true,
            reason: Some("fix backend".into()),
        }),
        None,
    );

    assert_eq!(rows(&call, 80, folds(false)), 1);
    assert!(has_expandable_content(&call, 80));
    let (collapsed, grid) = render_cwd(&call, 80, false, 0);
    assert_eq!(
        collapsed.trim_end(),
        format!("■ Change directory {expected_to}")
    );
    assert_eq!(grid.cell(0, 0).style.fg, style::chat_tool_verb().fg);
    let path_col = collapsed.find(&expected_to).expect("target path");
    assert_eq!(
        grid.cell(path_col as u16, 0).style,
        style::chat_tool_param(),
        "路径使用默认前景而非动词绿"
    );

    let regions = card_regions(&call, 80, folds(false), 1);
    assert_eq!(regions.len(), 1);
    assert!(regions[0].clickable);
    assert_eq!(regions[0].section, CardSection::Body);
    assert_eq!(regions[0].card.offset, 0);
    assert_eq!(regions[0].card.rows, 1);

    let (expanded, exp_grid) = render_cwd(&call, 80, true, 0);
    let lines: Vec<&str> = expanded.lines().collect();
    assert_eq!(lines.len(), 4, "{expanded}");
    assert_eq!(
        lines[0].trim_end(),
        format!("■ Change directory {expected_to}")
    );
    assert_eq!(lines[1].trim_end(), format!("  ├─ from: {expected_from}"));
    assert_eq!(lines[2].trim_end(), format!("  ├─ to: {expected_to}"));
    assert_eq!(lines[3].trim_end(), "  └─ reason: fix backend");
    assert_eq!(
        exp_grid.cell(5, 1).style,
        style::muted(),
        "树体文字保持 muted"
    );
    assert_eq!(
        exp_grid.cell(2, 1).style,
        style::chat_notice_connector(),
        "树体连接符样式"
    );
}

#[test]
fn unchanged_and_no_reason_change_directory_cards_format_cleanly() {
    let unchanged = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/tmp/work"}"#,
        Some(CwdToolDetailView {
            from: "/tmp/work".into(),
            to: "/tmp/work".into(),
            changed: false,
            reason: None,
        }),
        None,
    );
    let (collapsed, _) = render_cwd(&unchanged, 80, false, 0);
    assert_eq!(
        collapsed.trim_end(),
        "■ Change directory /tmp/work · already in directory"
    );
    let (expanded, _) = render_cwd(&unchanged, 80, true, 0);
    let lines: Vec<&str> = expanded.lines().collect();
    assert_eq!(lines.len(), 4, "{expanded}");
    assert_eq!(lines[1].trim_end(), "  ├─ from: /tmp/work");
    assert_eq!(lines[2].trim_end(), "  ├─ to: /tmp/work");
    assert_eq!(lines[3].trim_end(), "  └─ already in directory");

    let moved_no_reason = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/tmp/next"}"#,
        Some(CwdToolDetailView {
            from: "/tmp/prev".into(),
            to: "/tmp/next".into(),
            changed: true,
            reason: None,
        }),
        None,
    );
    let (expanded_no_reason, _) = render_cwd(&moved_no_reason, 80, true, 0);
    let lines2: Vec<&str> = expanded_no_reason.lines().collect();
    assert_eq!(lines2.len(), 3, "{expanded_no_reason}");
    assert_eq!(lines2[1].trim_end(), "  ├─ from: /tmp/prev");
    assert_eq!(lines2[2].trim_end(), "  └─ to: /tmp/next");
}

#[test]
fn running_failed_and_cancelled_change_directory_states() {
    let running = cwd_call(
        ToolStatus::Running,
        r#"{"directory":"../opencode-v2"}"#,
        None,
        None,
    );
    assert!(!has_expandable_content(&running, 80));
    assert!(card_regions(&running, 80, folds(false), 1).is_empty());
    let (filled, _) = render_cwd(&running, 80, false, 0);
    let (hollow, _) = render_cwd(&running, 80, false, text::agent::STEP_BREATH_TICKS);
    assert_eq!(
        filled.trim_end(),
        "■ Change directory ../opencode-v2 · running"
    );
    assert_eq!(
        hollow.trim_end(),
        "□ Change directory ../opencode-v2 · running"
    );

    let streaming = cwd_call(ToolStatus::InputStreaming, "{partial", None, None);
    let (stream_text, _) = render_cwd(&streaming, 80, false, text::agent::STEP_BREATH_TICKS);
    assert_eq!(
        stream_text.trim_end(),
        "□ Change directory · receiving input"
    );

    let failed = cwd_call(
        ToolStatus::Failed,
        r#"{"directory":"/missing"}"#,
        None,
        Some("directory does not exist: /missing"),
    );
    assert!(!has_expandable_content(&failed, 80));
    assert!(card_regions(&failed, 80, folds(false), 2).is_empty());
    let (failed_text, failed_grid) = render_cwd(&failed, 80, false, 0);
    let failed_lines: Vec<&str> = failed_text.lines().collect();
    assert_eq!(failed_lines.len(), 2, "{failed_text}");
    assert_eq!(failed_lines[0].trim_end(), "■ Change directory · failed");
    assert_eq!(
        failed_lines[1].trim_end(),
        "  └─ directory does not exist: /missing"
    );
    assert_eq!(failed_grid.cell(0, 0).style.fg, style::agent_fail().fg);

    let cancelled = cwd_call(
        ToolStatus::Cancelled,
        r#"{"directory":"../opencode-v2"}"#,
        None,
        None,
    );
    assert!(!has_expandable_content(&cancelled, 80));
    let (cancelled_text, _) = render_cwd(&cancelled, 80, false, 0);
    assert_eq!(
        cancelled_text.trim_end(),
        "■ Change directory ../opencode-v2 · cancelled"
    );
}

#[test]
fn cwd_rows_and_draw_agree_across_narrow_and_wide_widths() {
    let call = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/ws/very/long/repository/subpath/target"}"#,
        Some(CwdToolDetailView {
            from: "/ws/original/very/long/repository/subpath/start".into(),
            to: "/ws/very/long/repository/subpath/target".into(),
            changed: true,
            reason: Some("inspect and patch nested workspace files with long reason text".into()),
        }),
        None,
    );
    for width in [0u16, 1, 2, 4, 8, 18, 30, 80, 140] {
        for expanded in [false, true] {
            let expected = rows(&call, width, folds(expanded));
            if width == 0 {
                assert_eq!(expected, 0);
                continue;
            }
            let (painted, _) = render_cwd(&call, width, expanded, 0);
            for line in painted.lines() {
                assert!(
                    line.width() <= usize::from(width),
                    "宽 {width} 展开 {expanded} 越界: {line:?}"
                );
            }
        }
    }
}

#[test]
fn change_directory_never_collapses_into_summary_or_groups() {
    let mut cd1 = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/ws/b"}"#,
        Some(CwdToolDetailView {
            from: "/ws/a".into(),
            to: "/ws/b".into(),
            changed: true,
            reason: None,
        }),
        None,
    );
    cd1.call_id = "cd-1".into();
    let mut cd2 = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/ws/c"}"#,
        Some(CwdToolDetailView {
            from: "/ws/b".into(),
            to: "/ws/c".into(),
            changed: true,
            reason: None,
        }),
        None,
    );
    cd2.call_id = "cd-2".into();
    cd2.position = 1;

    assert!(!is_groupable(&cd1));
    assert!(!crate::app::state::lx::chat::is_summary_collapsible_tool_name("change_directory"));

    let mut read1 = tool_call("read", ToolStatus::Completed, Some(read_summary()), None);
    read1.call_id = "r-1".into();
    read1.position = 0;
    cd1.position = 1;
    cd2.position = 2;
    let mut read2 = tool_call("read", ToolStatus::Completed, Some(read_summary()), None);
    read2.call_id = "r-2".into();
    read2.position = 3;

    let mut lx = Lx::new();
    lx.chat.messages.push(ChatMessageView {
        sequence: 0,
        id: "a1".into(),
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![
            AssistantStepView::Tool {
                position: 0,
                call: read1,
            },
            AssistantStepView::Tool {
                position: 1,
                call: cd1,
            },
            AssistantStepView::Tool {
                position: 2,
                call: cd2,
            },
            AssistantStepView::Tool {
                position: 3,
                call: read2,
            },
        ],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    });

    let area = Rect::new(0, 0, 80, 20);
    let mut cache = PaneCache::default();
    let snap = layout(area, &lx, &mut cache);
    let summary_hits = snap
        .cards
        .iter()
        .filter(|hit| matches!(hit.kind, CardKind::ToolSummary { .. }))
        .count();
    assert_eq!(
        summary_hits, 2,
        "前后两个 read 各自独立成摘要，中间不吞掉 cd"
    );

    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache);
    let text = grid_text(&grid, area);
    assert!(text.contains("■ Change directory /ws/b"), "{text}");
    assert!(text.contains("■ Change directory /ws/c"), "{text}");
    assert!(
        !text.contains("2 calls"),
        "不得把连续 change_directory 合并"
    );
}

#[test]
fn ctrl_o_toggles_cwd_card_instead_of_opening_task_panel() {
    let mut state = crate::app::state::AppState::demo();
    let pane = state.active_tab().layout.focus();
    let cd = cwd_call(
        ToolStatus::Completed,
        r#"{"directory":"/ws/b"}"#,
        Some(CwdToolDetailView {
            from: "/ws/a".into(),
            to: "/ws/b".into(),
            changed: true,
            reason: None,
        }),
        None,
    );
    let mut running_cd = cwd_call(
        ToolStatus::Running,
        r#"{"directory":"/ws/pending"}"#,
        None,
        None,
    );
    running_cd.call_id = "cd-running".into();

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = crate::app::state::PaneView::Lx;
        target.lx.chat.messages.push(ChatMessageView {
            sequence: 0,
            id: "a1".into(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: vec![AssistantStepView::Tool {
                position: 0,
                call: running_cd,
            }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
    }
    assert!(
        !crate::app::update::select_adjacent_tool(&mut state, pane, true),
        "运行中无 detail 的 change_directory 不可作为 Alt+↑/↓ 展开目标"
    );

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages[0].steps[0] = AssistantStepView::Tool {
            position: 0,
            call: cd,
        };
    }
    assert!(
        crate::app::update::select_adjacent_tool(&mut state, pane, true),
        "已结算的 change_directory 可被 Alt+↑/↓ 选中"
    );

    assert!(crate::app::update::open_task_for_selected_tool(
        &mut state, pane
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.task.is_none(),
        "^o 对 change_directory 不得打开后台任务页"
    );
    assert!(
        target.lx.chat.detail_is_expanded("a1", "call-cd"),
        "^o 必须展开 change_directory 卡片"
    );

    assert!(crate::app::update::open_task_for_selected_tool(
        &mut state, pane
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        !target.lx.chat.detail_is_expanded("a1", "call-cd"),
        "再按一次 ^o 收起卡片"
    );
}
