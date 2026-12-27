use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::SubagentDetailView;
use crate::chat::agent::{AgentRole, AgentStatusView};
use crate::ui::main_content::lx::history::paint::GroupSlot;
use crate::ui::main_content::lx::history::tool::{Folds, group};
use crate::ui::{style, text};

fn empty_detail() -> SubagentDetailView {
    SubagentDetailView {
        role: None,
        nickname: None,
        title: None,
        task: None,
        agent_id: None,
        agent_path: None,
        live_activity: None,
        agent_status: None,
        model_label: None,
        fork_context: false,
        targets: Vec::new(),
        all: false,
        mode: WaitMode::All,
        timeout_ms: None,
        timed_out: false,
        agents: Vec::new(),
        report: None,
        closed_status: None,
        unchanged_note: None,
    }
}

fn call(name: &str, detail: SubagentDetailView) -> ToolCallView {
    ToolCallView {
        call_id: "call-1".into(),
        name: name.into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Subagent(detail))),
        model_output: None,
    }
}

fn wait_view() -> SubagentDetailView {
    SubagentDetailView {
        targets: vec!["a1".into(), "a2".into()],
        agents: vec![
            AgentStatusView {
                agent_id: "a1".into(),
                nickname: None,
                agent_path: None,
                title: "调查事件流".into(),
                role: AgentRole::Explorer,
                status: "completed".into(),
                stopped_by_user: false,
                report: None,
                progress: None,
            },
            AgentStatusView {
                agent_id: "a2".into(),
                nickname: None,
                agent_path: None,
                title: "检查存储层".into(),
                role: AgentRole::Explorer,
                status: "running".into(),
                stopped_by_user: false,
                report: None,
                progress: None,
            },
        ],
        ..empty_detail()
    }
}

fn render_grid(call: &ToolCallView, width: u16, expanded: bool) -> (String, Grid) {
    let height = rows(call, width, expanded).max(1) as u16;
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, 0, expanded, false);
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
    (out, grid)
}

fn flat(call: &ToolCallView, width: u16, expanded: bool) -> String {
    render_grid(call, width, expanded).0
}

fn render_group_body(calls: &[&ToolCallView], width: u16) -> (String, Grid) {
    let mut total_rows = 1usize;
    for (idx, call) in calls.iter().enumerate() {
        let slot = GroupSlot {
            index: idx,
            count: calls.len(),
        };
        total_rows += group::body_rows(call, width, Folds::default(), slot);
    }
    let rect = Rect::new(
        0,
        0,
        width,
        u16::try_from(total_rows.max(1)).unwrap_or(u16::MAX),
    );
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    group::draw_group_header(
        &mut grid,
        rect,
        0,
        &mut row_index,
        calls,
        calls.len(),
        group::GroupMode::List,
        0,
        false,
    );
    for (idx, call) in calls.iter().enumerate() {
        let slot = GroupSlot {
            index: idx,
            count: calls.len(),
        };
        group::draw_body_animated(
            &mut grid,
            rect,
            0,
            &mut row_index,
            call,
            slot,
            0,
            Folds::default(),
            false,
        );
    }
    assert_eq!(row_index, total_rows);
    let mut out = String::new();
    for y in 0..rect.height {
        for x in 0..width {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                out.push(glyph.ch);
            }
        }
        out.push('\n');
    }
    (out, grid)
}

#[test]
fn wait_conditions_stay_in_the_title_and_targets_omit_squares() {
    let call = call("wait_agent", wait_view());
    let text = flat(&call, 70, false);
    let title = text.lines().next().unwrap_or("");
    assert!(title.contains("Wait agents"), "{text}");
    assert!(title.contains("2 targets"), "调用条件在标题右侧：{text}");
    assert!(title.contains("all"), "{text}");
    assert!(title.contains("until done"), "{text}");
    let body: String = text.lines().skip(1).collect::<Vec<_>>().join("\n");
    assert!(!body.contains(text::agent::STEP_MARK_FILLED), "{text}");
    assert!(body.contains("explorer — 调查事件流 (completed)"), "{text}");
    assert!(body.contains("explorer — 检查存储层 (running)"), "{text}");
}

#[test]
fn wait_condition_shows_explicit_timeout_instead_of_until_done() {
    let mut explicit = wait_view();
    explicit.timeout_ms = Some(8_000);
    let text = flat(&call("wait_agent", explicit), 80, false);
    let header = text.lines().next().unwrap_or("");
    assert!(
        header.contains("2 targets · all · 8s"),
        "expected explicit 8s timeout in header: {text}"
    );
    assert!(
        !header.contains("until done"),
        "must NOT render until done when timeout_ms is Some: {text}"
    );

    let mut all_timed = wait_view();
    all_timed.all = true;
    all_timed.targets.clear();
    all_timed.timeout_ms = Some(30_000);
    all_timed.timed_out = true;
    let text = flat(&call("wait_agent", all_timed), 80, false);
    let header = text.lines().next().unwrap_or("");
    assert!(
        header.contains("all · 30s · timed out"),
        "expected all · 30s · timed out: {text}"
    );
    assert!(!header.contains("until done"), "{text}");
}

#[test]
fn wait_links_point_at_target_rows() {
    let call = call("wait_agent", wait_view());
    let links = agent_links(&call, 60);
    assert_eq!(links.len(), 2);
    let text: Vec<String> = flat(&call, 60, false).lines().map(str::to_string).collect();
    assert!(text[links[0].0].contains("调查事件流"), "{text:?}");
    assert!(text[links[1].0].contains("检查存储层"), "{text:?}");
}

#[test]
fn expanded_report_adds_report_nodes() {
    let mut view = wait_view();
    view.agents[0].report = Some("事件流已确认".into());
    let call = call("wait_agent", view);
    let collapsed = rows(&call, 60, false);
    let expanded = rows(&call, 60, true);
    assert!(expanded > collapsed);
    let text = flat(&call, 60, true);
    assert!(text.contains(text::agent::REPORT_LABEL), "{text}");
    assert!(text.contains("事件流已确认"), "{text}");
}

/// 报告长行按列宽折行，几何与绘制严格一致；不出现 `·` 拼接。
#[test]
fn long_report_wraps_and_geometry_holds() {
    let mut view = wait_view();
    view.agents[0].report = Some(format!("事件流确认{}", "长".repeat(200)));
    let call = call("wait_agent", view);
    for width in [10u16, 20, 40, 80] {
        let text = flat(&call, width, true);
        for line in text.lines() {
            assert!(
                line.chars().count() <= usize::from(width),
                "宽 {width} 越界：{line:?}"
            );
        }
        assert!(text.contains("Repor"), "宽 {width} 缺报告标题：{text}");
    }
}

#[test]
fn spawn_and_close_use_em_dash_and_single_line_was_status() {
    let spawn = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        title: Some("调查".into()),
        agent_id: Some("a1".into()),
        agent_status: Some("running".into()),
        ..empty_detail()
    };
    let text = flat(&call("spawn_agent", spawn), 60, false);
    assert_eq!(
        text.lines().next().unwrap_or("").trim_end(),
        "■ Spawn agent"
    );
    assert!(text.contains("└─ explorer — 调查"), "{text}");

    let close = SubagentDetailView {
        role: Some(AgentRole::Monitor),
        nickname: Some("Euler".into()),
        title: Some("执行 sleep 30".into()),
        agent_id: Some("a1".into()),
        closed_status: Some("running".into()),
        ..empty_detail()
    };
    let close_call = call("close_agent", close);
    let collapsed = flat(&close_call, 80, false);
    assert_eq!(collapsed.lines().count(), 2, "{collapsed}");
    assert_eq!(
        collapsed.lines().next().unwrap_or("").trim_end(),
        "■ Close agent"
    );
    assert!(
        collapsed.contains("└─ Euler [monitor] — 执行 sleep 30 (was running)"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("previous:"), "{collapsed}");
    let expanded = flat(&close_call, 80, true);
    assert!(expanded.contains("agent_id: a1"), "{expanded}");
}

#[test]
fn spawn_card_shows_nickname_model_and_fork_tag_in_parentheses() {
    let spawn = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("investigate event flow".into()),
        agent_id: Some("a1".into()),
        agent_status: Some("running".into()),
        model_label: Some("google/gemini-4-hydrogen (low)".into()),
        fork_context: true,
        ..empty_detail()
    };
    let spawn_call = call("spawn_agent", spawn);
    let (text, _) = render_grid(&spawn_call, 100, false);
    assert_eq!(
        text.lines().next().unwrap_or("").trim_end(),
        "■ Spawn agent"
    );
    assert!(
        text.contains(
            "└─ Turing [explorer] — investigate event flow (gemini-4-hydrogen#low, forked)"
        ),
        "{text}"
    );
    assert!(
        !text.contains("google/"),
        "must strip provider prefix: {text}"
    );
    let (tree, _) = layout(&spawn_call, 100, false);
    assert_eq!(tree.rows[0].segments[0].style, style::md_read_body());
    assert_eq!(tree.rows[0].segments[1].style, style::agent_step_detail());

    // Without title, renders identity + parenthesized model.
    let no_title = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        agent_id: Some("a1".into()),
        model_label: Some("gemini-4-hydrogen".into()),
        ..empty_detail()
    };
    let no_title_text = flat(&call("spawn_agent", no_title), 80, false);
    assert!(
        no_title_text.contains("└─ Turing [explorer] (gemini-4-hydrogen)"),
        "{no_title_text}"
    );

    // Without model or fork, omits parentheses.
    let plain = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查事件流".into()),
        agent_id: Some("a1".into()),
        ..empty_detail()
    };
    let plain_text = flat(&call("spawn_agent", plain), 80, false);
    assert!(
        plain_text.contains("└─ Turing [explorer] — 排查事件流"),
        "{plain_text}"
    );
    assert!(!plain_text.contains('('), "{plain_text}");
}

#[test]
fn spawn_agent_with_completed_call_freezes_green_header_despite_child_status() {
    for child_status in ["interrupted", "cancelled", "stopped", "failed", "running"] {
        let view = SubagentDetailView {
            role: Some(AgentRole::Explorer),
            nickname: Some("Turing".into()),
            title: Some("排查事件流".into()),
            agent_id: Some("a1".into()),
            agent_status: Some(child_status.into()),
            model_label: Some("gemini-4-hydrogen".into()),
            ..empty_detail()
        };
        let spawn_call = call("spawn_agent", view);
        let (rendered, grid) = render_grid(&spawn_call, 80, false);
        let header = rendered.lines().next().unwrap_or("").trim_end();
        assert_eq!(
            header, "■ Spawn agent",
            "child_status={child_status} must not leak into header:\n{rendered}"
        );
        assert_eq!(grid.cell(0, 0).ch, text::agent::STEP_MARK_FILLED);
        assert_eq!(
            grid.cell(0, 0).style,
            style::chat_step_mark_done(),
            "child_status={child_status} mark must freeze green"
        );
        assert_eq!(
            grid.cell(2, 0).style,
            style::chat_tool_verb(),
            "child_status={child_status} title must freeze green"
        );
    }
}

#[test]
fn interrupt_card_formats_single_line_was_status_and_paused_inputs() {
    let interrupt = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查事件流".into()),
        agent_id: Some("a1".into()),
        closed_status: Some("running · 1 paused".into()),
        ..empty_detail()
    };
    let rendered = flat(&call("interrupt_agent", interrupt), 80, false);
    assert_eq!(rendered.lines().count(), 2, "{rendered}");
    assert_eq!(
        rendered.lines().next().unwrap_or("").trim_end(),
        "■ Interrupt agent"
    );
    assert!(
        rendered.contains("└─ Turing [explorer] — 排查事件流 (was running, 1 paused)"),
        "{rendered}"
    );
    assert!(!rendered.contains("previous:"), "{rendered}");
}

#[test]
fn control_tools_render_clean_headers_and_concise_bodies() {
    let resume = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查事件流".into()),
        agent_id: Some("a1".into()),
        agent_status: Some("running".into()),
        ..empty_detail()
    };
    let resume_text = flat(&call("resume_agent", resume), 80, false);
    assert_eq!(
        resume_text.lines().next().unwrap_or("").trim_end(),
        "■ Resume agent"
    );
    assert!(
        resume_text.contains("└─ Turing [explorer] — 排查事件流"),
        "{resume_text}"
    );

    let cancel = SubagentDetailView {
        agent_id: Some("subm-42".into()),
        agent_status: Some("cancelled".into()),
        ..empty_detail()
    };
    let cancel_call = call("cancel_agent_input", cancel);
    let cancel_text = flat(&cancel_call, 80, false);
    assert_eq!(
        cancel_text.lines().next().unwrap_or("").trim_end(),
        "■ Cancel agent input"
    );
    assert!(cancel_text.contains("└─ subm-42"), "{cancel_text}");
    assert!(agent_links(&cancel_call, 80).is_empty());
    assert!(!has_more_with_group(&cancel_call, 80, false));
}

#[test]
fn send_input_renders_muted_quoted_preview_and_expands_long_instruction() {
    let short_view = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查事件流".into()),
        agent_id: Some("a1".into()),
        task: Some("Check error handling".into()),
        agent_status: Some("running".into()),
        ..empty_detail()
    };
    let short_call = call("send_input", short_view);
    let (short_text, _) = render_grid(&short_call, 80, false);
    assert_eq!(
        short_text.lines().next().unwrap_or("").trim_end(),
        "■ Send agent input"
    );
    assert!(
        short_text.contains("├─ Turing [explorer] — 排查事件流"),
        "{short_text}"
    );
    assert!(
        short_text.contains("└─ \"Check error handling\""),
        "{short_text}"
    );
    assert_eq!(agent_links(&short_call, 80), vec![(1, "a1".to_string())]);
    let (short_layout, _) = layout(&short_call, 80, false);
    assert_eq!(short_layout.rows[1].segments[0].style, style::muted());
    assert!(!has_more_with_group(&short_call, 80, false));

    let long_view = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查事件流".into()),
        agent_id: Some("a1".into()),
        task: Some(format!("Line 1 `code_sym`\nLine 2 {}", "x".repeat(120))),
        ..empty_detail()
    };
    let long_call = call("send_input", long_view);
    assert!(has_more_with_group(&long_call, 80, false));
    let collapsed = flat(&long_call, 80, false);
    assert_eq!(collapsed.lines().count(), 3, "{collapsed}");
    assert!(collapsed.contains('…'), "{collapsed}");
    let expanded = flat(&long_call, 80, true);
    assert!(expanded.lines().count() > 3, "{expanded}");
    assert!(expanded.contains("Line 2"), "{expanded}");
}

#[test]
fn expanded_subagent_report_uses_muted_markdown_instead_of_bright_text() {
    let mut view = wait_view();
    view.agents[0].report = Some("found `target_fn` in module".into());
    let call = call("wait_agent", view);
    let (tree, _) = layout(&call, 80, true);
    let report_label = tree
        .rows
        .iter()
        .flat_map(|row| row.segments.iter())
        .find(|seg| seg.text.contains("Report:"))
        .expect("Report label");
    assert_eq!(report_label.style, style::muted());
    let plain_seg = tree
        .rows
        .iter()
        .flat_map(|row| row.segments.iter())
        .find(|seg| seg.text.contains("found "))
        .expect("plain segment");
    assert_eq!(plain_seg.style, style::md_read_body().patch(style::muted()));
    let code_seg = tree
        .rows
        .iter()
        .flat_map(|row| row.segments.iter())
        .find(|seg| seg.text == "target_fn")
        .expect("inline code segment");
    assert_eq!(
        code_seg.style,
        style::md_read_inline_code().patch(style::muted())
    );
}

#[test]
fn failed_spawn_renders_single_line_error_standalone_and_in_group() {
    let mut failed_view = empty_detail();
    failed_view.role = Some(AgentRole::Explorer);
    failed_view.title = Some("should be hidden on error".into());
    let mut failed_call = call("spawn_agent", failed_view);
    failed_call.call_id = "call-fail".into();
    failed_call.status = ToolStatus::Failed;
    failed_call.error = Some("model not found: ghost".into());

    let (single_text, single_grid) = render_grid(&failed_call, 80, false);
    assert_eq!(single_text.lines().count(), 2, "{single_text}");
    assert_eq!(
        single_text.lines().next().unwrap_or("").trim_end(),
        "■ Spawn agent · failed"
    );
    assert!(
        single_text.contains("└─ explorer — model not found: ghost"),
        "{single_text}"
    );
    assert_eq!(single_grid.cell(0, 0).style, style::agent_fail());
    assert_eq!(
        single_grid.cell(2, 1).style.fg,
        style::chat_notice_connector().fg
    );

    let ok_view = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("ok task".into()),
        agent_id: Some("a1".into()),
        ..empty_detail()
    };
    let ok_call = call("spawn_agent", ok_view);
    let (grouped_text, grouped_grid) = render_group_body(&[&ok_call, &failed_call], 80);
    // Single-line items stack compactly with no empty │ spacer row between them.
    assert_eq!(grouped_text.lines().count(), 3, "{grouped_text}");
    assert_eq!(grouped_grid.cell(0, 0).style, style::chat_step_mark_done());
    assert_eq!(grouped_grid.cell(2, 0).style, style::chat_tool_verb());
    assert_eq!(
        grouped_grid.cell(2, 2).style.fg,
        style::chat_notice_connector().fg
    );
    assert_eq!(grouped_grid.cell(5, 2).style.fg, style::agent_fail().fg);
}

#[test]
fn cancelled_spawn_renders_muted_header_and_cancelled_status() {
    let view = SubagentDetailView {
        role: Some(AgentRole::Explorer),
        nickname: Some("Turing".into()),
        title: Some("排查".into()),
        ..empty_detail()
    };
    let mut cancelled = call("spawn_agent", view);
    cancelled.status = ToolStatus::Cancelled;
    let (rendered, grid) = render_grid(&cancelled, 80, false);
    assert_eq!(
        rendered.lines().next().unwrap_or("").trim_end(),
        "■ Spawn agent · cancelled"
    );
    assert_eq!(grid.cell(0, 0).style, style::muted());
    assert_eq!(grid.cell(2, 0).style, style::muted());
}

#[test]
fn wait_header_labels_user_stopped_targets_and_explicit_statuses() {
    let mut view = wait_view();
    view.agents[0].status = "cancelled".into();
    view.agents[0].stopped_by_user = true;
    view.agents[1].status = "failed".into();
    let (text, _) = render_grid(&call("wait_agent", view), 80, false);
    assert!(text.contains("stopped"), "等待标题必须标明已停止：{text}");
    assert!(text.contains("(cancelled, stopped)"), "{text}");
    assert!(text.contains("(failed)"), "{text}");
}

#[test]
fn wait_all_and_list_agents_render_no_inner_squares_and_fallbacks() {
    let mut view = wait_view();
    view.targets.clear();
    view.all = true;
    let wait_all = call("wait_agent", view);
    let text = flat(&wait_all, 60, false);
    assert!(text.contains("调查事件流 (completed)"), "{text}");
    assert!(text.contains("检查存储层 (running)"), "{text}");
    assert!(!text.contains("All subagents"), "{text}");
    assert_eq!(
        agent_links(&wait_all, 60),
        vec![(1, "a1".into()), (2, "a2".into())]
    );

    let mut empty_wait = empty_detail();
    empty_wait.all = true;
    let empty_wait_text = flat(&call("wait_agent", empty_wait), 60, false);
    assert!(
        empty_wait_text.contains("└─ All subagents"),
        "{empty_wait_text}"
    );
    assert_eq!(
        empty_wait_text
            .matches(text::agent::STEP_MARK_FILLED)
            .count(),
        1,
        "only header should have ■:\n{empty_wait_text}"
    );

    let empty_list = flat(&call("list_agents", empty_detail()), 60, false);
    assert!(
        empty_list.contains(text::LX_TASK_AGENTS_EMPTY),
        "{empty_list}"
    );

    let mut populated_list = empty_detail();
    populated_list.agents = vec![
        AgentStatusView {
            agent_id: "a1".into(),
            nickname: Some("Turing".into()),
            agent_path: None,
            title: "排查事件流".into(),
            role: AgentRole::Explorer,
            status: "completed".into(),
            stopped_by_user: false,
            report: None,
            progress: None,
        },
        AgentStatusView {
            agent_id: "a2".into(),
            nickname: Some("Curie".into()),
            agent_path: None,
            title: "修复存储".into(),
            role: AgentRole::Executor,
            status: "interrupted".into(),
            stopped_by_user: false,
            report: None,
            progress: None,
        },
    ];
    let list_text = flat(&call("list_agents", populated_list), 80, false);
    assert!(
        list_text.contains("├─ Turing [explorer] — 排查事件流 (completed)"),
        "{list_text}"
    );
    assert!(
        list_text.contains("└─ Curie [executor] — 修复存储 (interrupted)"),
        "{list_text}"
    );
    assert_eq!(
        list_text.matches(text::agent::STEP_MARK_FILLED).count(),
        1,
        "list_agents must not render inner ■:\n{list_text}"
    );
}

#[test]
fn spawn_card_never_shows_live_activity() {
    let mut view = SubagentDetailView::from_arguments(
        "spawn_agent",
        r#"{"role":"explorer","task":"investigate","title":"investigate"}"#,
    )
    .expect("spawn detail");
    view.agent_id = Some("a1".into());
    view.agent_status = Some("running".into());
    view.live_activity = Some("$ cargo test".into());
    let text = flat(&call("spawn_agent", view.clone()), 80, false);
    assert!(!text.contains("$ cargo test"), "{text}");
    assert!(text.contains("└─"), "{text}");

    view.agent_status = Some("completed".into());
    let text = flat(&call("spawn_agent", view), 80, false);
    assert!(!text.contains("$ cargo test"), "{text}");
    assert!(text.contains("└─"), "{text}");
}

#[test]
fn expanded_report_lists_changed_paths() {
    let mut view = SubagentDetailView::from_arguments(
        "spawn_agent",
        r#"{"role":"executor","task":"edit","title":"edit"}"#,
    )
    .expect("spawn detail");
    view.agent_id = Some("a1".into());
    view.agent_status = Some("completed".into());
    view.report = Some(crate::chat::agent::SubagentReportView {
        agent_id: "a1".into(),
        nickname: None,
        title: "edit".into(),
        role: AgentRole::Executor,
        status: "completed".into(),
        files_changed: 2,
        changed_paths: vec!["src/a.rs".into(), "src/b.rs".into()],
        duration_ms: Some(1_000),
        body: "done".into(),
        output_truncated: false,
        delivered_at_ms: 1,
    });
    let text = flat(&call("spawn_agent", view), 80, true);
    assert!(
        text.contains("Changed files: src/a.rs, src/b.rs"),
        "变更文件明细在报告正文上方：{text}"
    );
}

#[test]
fn merged_send_input_group_retains_bar_separator_between_multi_line_items() {
    let send1 = call(
        "send_input",
        SubagentDetailView {
            role: Some(AgentRole::Explorer),
            nickname: Some("Turing".into()),
            title: Some("first".into()),
            agent_id: Some("a1".into()),
            task: Some("first instruction".into()),
            ..empty_detail()
        },
    );
    let send2 = call(
        "send_input",
        SubagentDetailView {
            role: Some(AgentRole::Executor),
            nickname: Some("Curie".into()),
            title: Some("second".into()),
            agent_id: Some("a2".into()),
            task: Some("second instruction".into()),
            ..empty_detail()
        },
    );
    let (rendered, _) = render_group_body(&[&send1, &send2], 80);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(lines.len(), 6, "{rendered}");
    assert_eq!(lines[3].trim_end(), text::agent::TREE_BAR.trim_end());
    assert!(lines[2].contains("\"first instruction\""), "{rendered}");
    assert!(lines[5].contains("\"second instruction\""), "{rendered}");
    for (idx, line) in lines.iter().enumerate() {
        assert!(line.width() <= 80, "row {idx} overflow: {line:?}");
    }
}
