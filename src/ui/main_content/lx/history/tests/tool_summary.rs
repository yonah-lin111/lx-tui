//! 工具折叠摘要组端到端历史测试：分类门槛、跨类型与思考吸收、时态/异常语义色、
//! 文本命中收窄、展开/收起对称性与嵌套同名组、窄宽与 CJK 裁切、缓存失效、锚点稳定性与三视图路由。

use std::sync::Arc;
use std::time::Duration;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::ToolStatus::{
    Cancelled as Can, Completed as Done, Failed as Fail, Interrupted as Int, Running as Run,
};
use crate::app::state::{
    AppState, AssistantStepView, CardTarget, CommandView, InteractionAction, McpDetailView,
    PaneView, ProcessInteractionView, ProcessStateView, SearchDetailView, SubagentRun, TaskPage,
    TaskTab, ToolCallView, ToolDetailView, ToolStatus, ToolSummary, WebSearchDetailView,
};
use crate::app::update::{toggle_agent_card, toggle_btw_card, toggle_lx_card};
use crate::chat::agent::AgentRole;
use crate::db::chat::SubagentRecord;
use crate::ui::main_content::lx as lx_ui;

fn part(p: i64, part: ChatPartView) -> AssistantStepView {
    AssistantStepView::Part { position: p, part }
}

fn tool_step(
    pos: i64,
    id: &str,
    name: &str,
    st: ToolStatus,
    summary: Option<ToolSummary>,
    detail: Option<ToolDetailView>,
) -> AssistantStepView {
    let mut call = ToolCallView::new(id, name, pos);
    call.status = st;
    call.summary = summary.map(Box::new);
    call.detail = detail.map(Box::new);
    if st == Fail {
        call.error = Some("command failed".into());
    }
    AssistantStepView::Tool {
        position: pos,
        call,
    }
}

fn rd(pos: i64, id: &str, st: ToolStatus) -> AssistantStepView {
    let s = ToolSummary {
        path: Some(format!("src/file{pos}.rs")),
        range: Some((1, 20)),
        read_lines: Some(20),
        ..ToolSummary::default()
    };
    tool_step(pos, id, "read", st, Some(s), None)
}

fn srch(pos: i64, id: &str, st: ToolStatus) -> AssistantStepView {
    let s = ToolSummary {
        path: Some("src".into()),
        pattern: Some("summary".into()),
        matches: Some(2),
        ..ToolSummary::default()
    };
    let d = ToolDetailView::Search(SearchDetailView {
        matches: Vec::new(),
        truncated: false,
        files_scanned: 1,
    });
    tool_step(pos, id, "search", st, Some(s), Some(d))
}

fn web(pos: i64, id: &str, st: ToolStatus) -> AssistantStepView {
    let d = ToolDetailView::WebSearch(WebSearchDetailView {
        queries: vec!["rust ratatui".into()],
        search_type: "fast".into(),
        num_results: 1,
        provider: Some("exa".into()),
        result: vec!["Title: Ratatui".into()],
        result_more: 0,
        duration_ms: Some(100),
        truncated: false,
    });
    tool_step(pos, id, "web_search", st, None, Some(d))
}

fn cmd(pos: i64, id: &str, st: ToolStatus, exit: Option<i32>) -> AssistantStepView {
    let active = matches!(st, ToolStatus::InputStreaming | ToolStatus::Pending | Run);
    let state = if active {
        ProcessStateView::Running
    } else {
        ProcessStateView::Exited { code: exit }
    };
    let d = ToolDetailView::Command(CommandView {
        process_session_id: Some(pos.unsigned_abs() + 1),
        command: format!("cargo check --step {pos}"),
        cwd: "/w".into(),
        tty: false,
        state,
        duration_ms: Some(250),
        output_preview: Vec::new(),
        truncated: false,
        dropped_bytes: 0,
        output_tail: "ok".into(),
        started_at_ms: Some(1_000),
        ended_at_ms: Some(1_250),
    });
    tool_step(pos, id, "exec_command", st, None, Some(d))
}

fn mcp(pos: i64, id: &str, qual: &str, srv: &str, st: ToolStatus) -> AssistantStepView {
    let d = ToolDetailView::Mcp(McpDetailView {
        server: srv.into(),
        tool: "explore".into(),
        summary: None,
        arguments: Vec::new(),
        arguments_more: 0,
        result: vec!["ok".into()],
        result_more: 0,
        images: Vec::new(),
        images_omitted: 0,
        duration_ms: Some(12),
    });
    tool_step(pos, id, qual, st, None, Some(d))
}

fn gen_tool(pos: i64, id: &str, name: &str) -> AssistantStepView {
    tool_step(pos, id, name, Done, Some(ToolSummary::default()), None)
}

fn bg_cmd(pos: i64, id: &str, state: ProcessStateView) -> AssistantStepView {
    let mut step = cmd(pos, id, Done, None);
    if let AssistantStepView::Tool { call, .. } = &mut step
        && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
    {
        view.state = state;
        view.ended_at_ms = (!state.is_running()).then_some(1_250);
        view.duration_ms = (!state.is_running()).then_some(250);
    }
    step
}

fn write_stdin_step(
    pos: i64,
    id: &str,
    action: InteractionAction,
    state: ProcessStateView,
) -> AssistantStepView {
    let d = ToolDetailView::Interaction(ProcessInteractionView {
        action,
        process_session_id: pos.unsigned_abs() + 1,
        command: format!("cat --step {pos}"),
        input_preview: (action == InteractionAction::SendInput).then(|| "hello\\n".into()),
        output: "ok".into(),
        state,
        exit_code: state.exit_code(),
        duration_ms: (!state.is_running()).then_some(120),
        truncated: false,
        dropped_bytes: 0,
    });
    tool_step(pos, id, "write_stdin", Done, None, Some(d))
}

fn msg(id: &str, status: &str, steps: Vec<AssistantStepView>) -> ChatMessageView {
    let mut m = message("assistant", status, Vec::new());
    m.id = id.into();
    m.steps = steps;
    m
}

fn render_buf(lx: &Lx, area: Rect) -> Buffer {
    let mut buf = Buffer::empty(area);
    lx_ui::render_history_for_test(area, &mut buf, lx, 0);
    buf
}

fn render_lines(lx: &Lx, area: Rect) -> Vec<String> {
    let buf = render_buf(lx, area);
    (0..area.height).map(|y| row_text(&buf, area, y)).collect()
}

fn summary_blocks(snap: &HistorySnapshot) -> Vec<(usize, usize, usize, bool, usize)> {
    snap.entries
        .iter()
        .flat_map(|e| e.blocks.iter())
        .filter_map(|b| match b.source {
            BlockSource::ToolSummaryHeader {
                message_index,
                first_step,
                anchor_step: _,
                count,
                expanded,
            } => Some((b.start, message_index, first_step, expanded, count)),
            _ => None,
        })
        .collect()
}

fn hit_at(area: Rect, lx: &Lx, c: &mut PaneCache, row_idx: usize, col: u16) -> Option<CardTarget> {
    let view = lx_ui::history_view(area, lx, c).expect("history view");
    let row = view
        .body
        .y
        .saturating_add(rows_to_u16(row_idx.saturating_sub(view.scroll)));
    assert!(row < view.body.bottom(), "row must be visible");
    lx_ui::card_target_at(area, lx, view.body.x.saturating_add(col), row, c)
}

#[test]
fn single_collapsible_tools_default_to_one_muted_row_without_markers() {
    let cases = [
        (cmd(0, "c1", Done, Some(0)), "» Ran 1 shell command"),
        (rd(0, "c1", Done), "» Read 1 file"),
        (srch(0, "c1", Done), "» Searched for 1 pattern"),
        (web(0, "c1", Done), "» Searched the web"),
        (
            mcp(0, "c1", "mcp__codegraph__explore", "codegraph", Done),
            "» Called codegraph",
        ),
        (gen_tool(0, "c1", "curr_time"), "» Checked time"),
        (
            gen_tool(0, "c1", "custom_unknown_tool"),
            "» Called custom_unknown_tool",
        ),
    ];
    let area = Rect::new(0, 0, 80, 8);
    for (step, expected) in cases {
        let lx = lx_with(vec![msg("m1", "complete", vec![step])]);
        assert_eq!(layout(area, &lx, &mut cache()).total_rows, 2);
        let buf = render_buf(&lx, area);
        let line0 = row_text(&buf, area, 0);
        assert_eq!(line0, expected);
        assert!(!['■', '□', '●', '○'].iter().any(|ch| line0.contains(*ch)));
        assert_eq!(buf[(0, 0)].fg, Color::Reset);
        assert!(buf[(0, 0)].modifier.contains(Modifier::DIM));
    }
}

#[test]
fn standalone_thought_is_not_collapsed() {
    let area = Rect::new(0, 0, 80, 12);
    let cases = [
        vec![part(0, timed_reasoning_part("solo", 1_000, 1_320))],
        vec![
            part(0, timed_reasoning_part("before", 1_000, 1_320)),
            gen_tool(1, "e1", "edit"),
            part(2, timed_reasoning_part("after", 2_000, 2_320)),
        ],
        vec![
            part(0, text_part("lead")),
            part(1, timed_reasoning_part("middle", 1_000, 1_320)),
            part(2, text_part("tail")),
        ],
    ];
    for steps in cases {
        let lx = lx_with(vec![msg("m1", "complete", steps)]);
        assert!(summary_blocks(&cache().snapshot(content_rect(area).width, &lx)).is_empty());
        assert!(render_lines(&lx, area).join("\n").contains("● Thought"));
    }
}

#[test]
fn non_collapsible_tools_stay_expanded_and_split_groups() {
    let area = Rect::new(0, 0, 80, 20);
    let breakers = [
        ("edit", text::agent::VERB_TOOL_EDIT),
        ("write", text::agent::VERB_TOOL_WRITE),
        ("ask", text::agent::VERB_TOOL_ASK),
        ("update_plan", text::agent::VERB_UPDATE_PLAN),
        ("spawn_agent", "Spawn"),
        ("wait_agent", "Wait"),
        ("list_agents", "List agents"),
    ];
    for (name, verb) in breakers {
        let lx = lx_with(vec![msg(
            "m1",
            "complete",
            vec![
                rd(0, "c1", Done),
                gen_tool(1, "b1", name),
                srch(2, "c2", Done),
            ],
        )]);
        let snap = cache().snapshot(content_rect(area).width, &lx);
        let headers = summary_blocks(&snap);
        assert_eq!(headers.len(), 2, "{verb} must split groups");
        assert_eq!((headers[0].2, headers[1].2), (0, 2));
        assert!(snap.entries[0].blocks.iter().any(|b| matches!(
            b.source,
            BlockSource::Step {
                message_index: 0,
                step_index: 1
            }
        )));
        let joined = render_lines(&lx, area).join("\n");
        assert!(joined.contains("» Read 1 file") && joined.contains(verb));
        assert!(joined.contains("» Searched for 1 pattern"));
    }
}

#[test]
fn assistant_text_splits_adjacent_summary_groups() {
    let area = Rect::new(0, 0, 80, 10);
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            rd(0, "c1", Done),
            part(1, text_part("middle reply")),
            srch(2, "c2", Done),
        ],
    )]);
    assert_eq!(
        summary_blocks(&cache().snapshot(content_rect(area).width, &lx)).len(),
        2
    );
    assert_eq!(
        &render_lines(&lx, area)[0..5],
        &[
            "» Read 1 file",
            "",
            "● middle reply",
            "",
            "» Searched for 1 pattern"
        ]
    );
}

#[test]
fn mixed_steps_and_intermediate_thoughts_aggregate_cleanly() {
    let area = Rect::new(0, 0, 80, 6);
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("t1", 1_000, 1_320)),
            cmd(1, "c1", Done, Some(0)),
            part(2, timed_reasoning_part("t2", 2_000, 2_581)),
            cmd(3, "c2", Done, Some(0)),
        ],
    )]);
    assert_eq!(layout(area, &lx, &mut cache()).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thought for 901ms, ran 2 shell commands"
    );
}

#[test]
fn mcp_and_shell_and_multiple_mcp_servers_preserve_order() {
    let area = Rect::new(0, 0, 90, 6);
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(
                0,
                "c1",
                "mcp__codebase-memory-mcp__search_graph",
                "codebase-memory-mcp",
                Done,
            ),
            cmd(1, "c2", Done, Some(0)),
        ],
    )]);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Called codebase-memory-mcp, ran 1 shell command"
    );

    let lx_multi = lx_with(vec![msg(
        "m2",
        "complete",
        vec![
            mcp(0, "c1", "mcp__codegraph__explore", "codegraph", Done),
            mcp(
                1,
                "c2",
                "mcp__codebase-memory-mcp__query",
                "codebase-memory-mcp",
                Done,
            ),
            mcp(2, "c3", "mcp__codegraph__explore", "codegraph", Done),
        ],
    )]);
    assert_eq!(
        render_lines(&lx_multi, area)[0],
        "» Called codegraph 2 times, called codebase-memory-mcp"
    );
}

#[test]
fn trailing_thought_is_absorbed_into_preceding_summary_group() {
    let area = Rect::new(0, 0, 80, 10);
    let lx_txt = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, timed_reasoning_part("wrap up", 1_000, 1_300)),
            part(2, text_part("Done.")),
        ],
    )]);
    let snap = cache().snapshot(content_rect(area).width, &lx_txt);
    assert_eq!(summary_blocks(&snap)[0].4, 2);
    assert_eq!(
        &render_lines(&lx_txt, area)[0..3],
        &["» Thought for 300ms, ran 1 shell command", "", "● Done."]
    );
    assert!(find_lines_absent(&lx_txt, area, "● Thought"));

    let lx_end = lx_with(vec![msg(
        "m2",
        "complete",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, timed_reasoning_part("final", 1_000, 1_300)),
        ],
    )]);
    assert_eq!(layout(area, &lx_end, &mut cache()).total_rows, 2);
    assert_eq!(
        render_lines(&lx_end, area)[0],
        "» Thought for 300ms, ran 1 shell command"
    );
    assert!(find_lines_absent(&lx_end, area, "● Thought"));
}

fn find_lines_absent(lx: &Lx, area: Rect, needle: &str) -> bool {
    !render_lines(lx, area).iter().any(|l| l.contains(needle))
}

#[test]
fn streaming_tools_with_trailing_thinking_and_blank_text_keep_constant_rows() {
    let area = Rect::new(0, 0, 80, 12);
    let mut c = cache();
    let mut streaming_reason = reasoning_part("still thinking");
    streaming_reason.started_at_ms = Some(1_000);

    // 1. Tool1(running) -> 2 行（摘要 1 + 呼吸 1）
    let mut lx = lx_with(vec![msg("m1", "streaming", vec![cmd(0, "c1", Run, None)])]);
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(render_lines(&lx, area)[0], "» Running 1 shell command…");

    // 2. Tool1(done) + Thinking(streaming) -> 仍然只有 2 行，绝不跳出独立 `● Thinking`
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, streaming_reason.clone()),
    ];
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, ran 1 shell command…"
    );
    assert!(find_lines_absent(&lx, area, "● Thinking"));

    // 3. Tool1(done) + Thinking(streaming) + 空白 Text + Tool2(running) -> 保持 1 组 2 行，不裂组
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, streaming_reason.clone()),
        part(2, text_part("\n   \t")),
        cmd(3, "c2", Run, None),
    ];
    assert_eq!(
        summary_blocks(&c.snapshot(content_rect(area).width, &lx)).len(),
        1
    );
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, running 2 shell commands…"
    );

    // 4. Tool2 完成进入下一段 Thinking(streaming) -> 依然 2 行，暗相帧保持 `» ` 字形仅闪烁颜色、不改行高
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, timed_reasoning_part("t1", 1_000, 1_300)),
        part(2, text_part("\n   ")),
        cmd(3, "c2", Done, Some(0)),
        part(4, streaming_reason),
    ];
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    lx.chat.loading_frame = text::agent::STEP_BREATH_TICKS;
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, ran 2 shell commands…"
    );

    // 5. 思考完成并追加可见正文 -> 1 行摘要 + 空行 + 正文 + 呼吸行 = 4 行，全程无反弹
    lx.chat.messages[0].status = "complete".into();
    lx.chat.messages[0].steps[4] = part(4, timed_reasoning_part("t2", 2_000, 2_200));
    lx.chat.messages[0]
        .steps
        .push(part(5, text_part("All done.")));
    assert_eq!(layout(area, &lx, &mut c).total_rows, 4);
    assert_eq!(
        &render_lines(&lx, area)[0..3],
        &[
            "» Thought for 500ms, ran 2 shell commands",
            "",
            "● All done."
        ]
    );
}

#[test]
fn manually_expanded_leading_thought_stays_outside_collapsed_group() {
    let area = Rect::new(0, 0, 80, 10);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("deep thought", 1_000, 1_300)),
            cmd(1, "c1", Done, Some(0)),
        ],
    )]);
    lx.chat.toggle_reasoning(0, 0);
    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(summary_blocks(&snap), vec![(3, 0, 1, false, 1)]);
    assert_eq!(
        &render_lines(&lx, area)[0..4],
        &[
            "● Thought · 300ms",
            "  └─ deep thought",
            "",
            "» Ran 1 shell command"
        ]
    );
}

#[test]
fn running_state_shows_present_tense_ellipsis_and_transitions_to_past() {
    let area = Rect::new(0, 0, 80, 6);
    let mut lx = lx_with(vec![msg("m1", "streaming", vec![cmd(0, "c1", Run, None)])]);
    assert_eq!(render_lines(&lx, area)[0], "» Running 1 shell command…");

    lx.chat.messages[0].status = "complete".into();
    lx.chat.messages[0].steps[0] = cmd(0, "c1", Done, Some(0));
    assert_eq!(render_lines(&lx, area)[0], "» Ran 1 shell command");

    let mut thinking = reasoning_part("pondering");
    thinking.started_at_ms = Some(1_000);
    let mut lx_mixed = lx_with(vec![msg(
        "m2",
        "streaming",
        vec![part(0, thinking), rd(1, "c1", Run), rd(2, "c2", Run)],
    )]);
    assert_eq!(
        render_lines(&lx_mixed, area)[0],
        "» Thinking, reading 2 files…"
    );

    lx_mixed.chat.messages[0].status = "complete".into();
    lx_mixed.chat.messages[0].steps = vec![
        part(0, timed_reasoning_part("pondering", 1_000, 1_500)),
        rd(1, "c1", Done),
        rd(2, "c2", Done),
    ];
    assert_eq!(
        render_lines(&lx_mixed, area)[0],
        "» Thought for 500ms, read 2 files"
    );
}

#[test]
fn failure_interrupted_cancelled_suffixes_and_nonzero_exit_code() {
    let area = Rect::new(0, 0, 90, 6);
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            cmd(0, "c1", Fail, Some(1)),
            cmd(1, "c2", Int, None),
            cmd(2, "c3", Can, None),
        ],
    )]);
    let buf = render_buf(&lx, area);
    let line0 = row_text(&buf, area, 0);
    assert_eq!(
        line0,
        "» Ran 3 shell commands · 1 failed · 1 interrupted · 1 cancelled"
    );
    let fail_col = line0.find("1 failed").expect("failed") as u16;
    let int_col = line0.find("1 interrupted").expect("interrupted") as u16;
    let can_col = line0.find("1 cancelled").expect("cancelled") as u16;
    assert_eq!(Some(buf[(fail_col, 0)].fg), style::agent_fail().fg);
    assert_eq!(Some(buf[(int_col, 0)].fg), style::agent_warn().fg);
    assert_eq!(buf[(can_col, 0)].fg, Color::Reset);
    assert!(buf[(can_col, 0)].modifier.contains(Modifier::DIM));

    let lx_exit1 = lx_with(vec![msg(
        "m2",
        "complete",
        vec![cmd(0, "c1", Done, Some(1))],
    )]);
    assert_eq!(render_lines(&lx_exit1, area)[0], "» Ran 1 shell command");
}

#[test]
fn click_hit_testing_hits_text_only_for_collapsed_and_expanded_headers() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(
                0,
                "c1",
                "mcp__codebase-memory-mcp__query",
                "codebase-memory-mcp",
                Done,
            ),
            cmd(1, "c2", Done, Some(0)),
        ],
    )]);
    let mut c = cache();
    let width = content_rect(area).width;
    let expected = CardTarget::ToolSummary {
        message_id: "m1".into(),
        anchor_call_id: "c1".into(),
    };

    let _ = c.snapshot(width, &lx);
    let cols = "» Called codebase-memory-mcp, ran 1 shell command".width() as u16;
    assert_eq!(hit_at(area, &lx, &mut c, 0, 0), Some(expected.clone()));
    assert_eq!(
        hit_at(area, &lx, &mut c, 0, cols - 1),
        Some(expected.clone())
    );
    assert_eq!(hit_at(area, &lx, &mut c, 0, cols), None);
    assert_eq!(hit_at(area, &lx, &mut c, 0, width - 1), None);

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let _ = c.snapshot(width, &lx);
    let exp_cols = "« Called codebase-memory-mcp, ran 1 shell command".width() as u16;
    assert_eq!(hit_at(area, &lx, &mut c, 0, 0), Some(expected.clone()));
    assert_eq!(hit_at(area, &lx, &mut c, 0, exp_cols - 1), Some(expected));
    assert_eq!(hit_at(area, &lx, &mut c, 0, exp_cols), None);
}

#[test]
fn expand_collapse_symmetry_and_nested_cards_and_thinking_cleanup() {
    let area = Rect::new(0, 0, 80, 24);
    let mut c1 = cmd(1, "c1", Done, Some(0));
    if let AssistantStepView::Tool { call, .. } = &mut c1
        && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
    {
        view.output_tail = (0..10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("hidden reasoning", 1_000, 1_400)),
            c1,
            rd(2, "c2", Done),
            rd(3, "c3", Done),
            rd(4, "c4", Done),
        ],
    )]);
    let mut c = cache();
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let lines = render_lines(&lx, area);
    assert_eq!(
        lines[0],
        "« Thought for 400ms, read 3 files, ran 1 shell command"
    );
    assert_eq!(lines[1], "● Thought · 400ms");
    assert_eq!(lines[2], "");
    assert!(lines[3].starts_with("■ Run command"));
    assert!(lines.join("\n").contains("■ Read · 3 calls"));

    let snap = c.snapshot(content_rect(area).width, &lx);
    let cmd_card = snap
        .cards
        .iter()
        .find(|card| {
            card.clickable
                && matches!(&card.kind, CardKind::Tool { call_id, .. } if call_id == "c1")
        })
        .expect("clickable c1 card");
    let (cmd_row, cmd_col) = match &cmd_card.card_cols {
        CardCols::Text(rows) => rows
            .iter()
            .enumerate()
            .find_map(|(off, cols)| cols.map(|(s, _)| (cmd_card.card_start + off, s)))
            .expect("c1 cols"),
        CardCols::Full => (cmd_card.card_start, 2),
        CardCols::Chip { first, .. } => (cmd_card.card_start, *first),
    };
    assert!(
        matches!(hit_at(area, &lx, &mut c, cmd_row, cmd_col), Some(CardTarget::Tool { call_id, .. }) if call_id == "c1")
    );
    assert!(snap.entries[0].blocks.iter().any(|b| matches!(
        b.source,
        BlockSource::ToolGroupHeader {
            message_index: 0,
            first_step: 2,
            count: 3,
            ..
        }
    )));
    assert_eq!(
        snap.entries[0]
            .blocks
            .iter()
            .filter(|b| matches!(b.source, BlockSource::ToolBody { .. }))
            .count(),
        3
    );
    assert_eq!(
        hit_at(area, &lx, &mut c, 1, 2),
        Some(CardTarget::Thinking {
            message_index: 0,
            step_index: 0
        })
    );

    lx.chat.toggle_reasoning(0, 0);
    assert_eq!(
        summary_blocks(&c.snapshot(content_rect(area).width, &lx)),
        vec![(0, 0, 0, true, 5)]
    );
    assert!(
        render_lines(&lx, area)
            .join("\n")
            .contains("└─ hidden reasoning")
    );
    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    assert!(!lx.chat.reasoning_expanded(0, 0));
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thought for 400ms, read 3 files, ran 1 shell command"
    );
}

#[test]
fn width_safety_zero_narrow_and_cjk_truncates_to_single_row() {
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(0, "c1", "mcp__zh__op", "中文服务名测试", Done),
            cmd(1, "c2", Done, Some(0)),
        ],
    )]);

    let mut c = cache();
    let zero_area = Rect::new(0, 0, 0, 10);
    assert_eq!(layout(zero_area, &lx, &mut c).total_rows, 0);
    assert!(c.snapshot(0, &lx).cards.is_empty());
    let _ = render_buf(&lx, zero_area);

    let one_area = Rect::new(0, 0, 2, 10);
    assert_eq!(layout(one_area, &lx, &mut c).total_rows, 2);
    assert_eq!(render_lines(&lx, one_area)[0], "…");

    let narrow_area = Rect::new(0, 0, 13, 10);
    assert_eq!(layout(narrow_area, &lx, &mut c).total_rows, 2);
    let line0 = render_lines(&lx, narrow_area)[0].clone();
    assert!(line0.ends_with('…') && line0.width() <= 12);

    // content_rect.width = 11 时（budget = 10），`"» Called "` 占 9 列，`'中'` 占 2 列放不下，退到 `"» Called …"`
    let cjk_11_area = Rect::new(0, 0, 12, 10);
    assert_eq!(layout(cjk_11_area, &lx, &mut c).total_rows, 2);
    assert_eq!(render_lines(&lx, cjk_11_area)[0], "» Called …");

    // content_rect.width = 12 时（budget = 11），可保留完整 `'中'`（9 + 2 = 11）→ `"» Called 中…"`
    let cjk_area = Rect::new(0, 0, 13, 10);
    assert_eq!(layout(cjk_area, &lx, &mut c).total_rows, 2);
    let cjk_line = render_lines(&lx, cjk_area)[0].clone();
    assert_eq!(cjk_line, "» Called 中…");
    let w = cjk_line.width() as u16;
    assert!(matches!(
        hit_at(cjk_area, &lx, &mut c, 0, 0),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert!(matches!(
        hit_at(cjk_area, &lx, &mut c, 0, w - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(cjk_area, &lx, &mut c, 0, w), None);
}

#[test]
fn cache_invalidation_and_frame_only_stability() {
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![part(0, text_part("lead")), cmd(1, "c1", Done, Some(0))],
    )]);
    let mut c = cache();
    let snap1 = c.snapshot(60, &lx);
    let header_paint = Arc::clone(&snap1.entries[0].blocks[1].paint);

    lx.chat.loading_frame = 9;
    lx.chat.hover = Some(CardTarget::ToolSummary {
        message_id: "m1".into(),
        anchor_call_id: "c1".into(),
    });
    let snap2 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 1);
    assert!(Arc::ptr_eq(&snap1, &snap2));

    if let AssistantStepView::Part { part: p, .. } = &mut lx.chat.messages[0].steps[0] {
        p.content = "updated lead".into();
    }
    let snap3 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 2);
    assert!(Arc::ptr_eq(
        &header_paint,
        &snap3.entries[0].blocks[1].paint
    ));

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap4 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 3);
    assert!(snap4.total_rows > snap3.total_rows);

    let mut msgs: Vec<ChatMessageView> = (0..10)
        .map(|i| {
            let mut m = message("user", "complete", vec![text_part(&format!("p{i}\nl2"))]);
            m.id = format!("u-{i}");
            m
        })
        .collect();
    msgs.push(msg(
        "tail",
        "streaming",
        vec![part(0, text_part("working")), cmd(1, "c-tail", Run, None)],
    ));
    let mut lx_s = lx_with(msgs);
    lx_s.chat.follow_bottom = false;
    lx_s.chat.history_scroll = 0;

    let mut sc = cache();
    sc.set_viewport_rows(4);
    sc.set_offscreen_coalesce(Duration::from_secs(60));
    assert!(sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    let builds_before = sc.builds();

    if let AssistantStepView::Part { part: p, .. } = &mut lx_s.chat.messages[10].steps[0] {
        p.content.push_str(" more");
    }
    assert!(!sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    assert_eq!(sc.builds(), builds_before);

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_tail, fresh) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh);
    assert_eq!(sc.builds(), builds_before + 1);
    assert!(summary_blocks(&snap_tail).iter().any(|b| b.1 == 10 && b.3));
}

#[test]
fn scroll_anchor_stays_on_summary_header_across_toggle_and_append() {
    let mut u0 = message("user", "complete", vec![text_part("question")]);
    u0.id = "u0".into();
    let a1 = msg(
        "a1",
        "streaming",
        vec![part(0, text_part("intro")), cmd(1, "c1", Done, Some(0))],
    );
    let mut lx = lx_with(vec![u0, a1]);
    let mut c = cache();
    let width = 50u16;

    let snap1 = c.snapshot(width, &lx);
    let header_row = summary_blocks(&snap1)[0].0;
    let anchor = anchor_at(&snap1, header_row, width).expect("summary anchor");
    assert!(matches!(
        anchor.source,
        BlockSource::ToolSummaryHeader {
            message_index: 1,
            first_step: 1,
            anchor_step: 1,
            count: 1,
            expanded: false
        }
    ));

    assert!(lx.chat.toggle_summary_group("a1", "c1"));
    let snap2 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap2, HistorySource::from(&lx), &anchor, width),
        Some(header_row)
    );

    assert!(lx.chat.toggle_summary_group("a1", "c1"));
    let snap3 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap3, HistorySource::from(&lx), &anchor, width),
        Some(header_row)
    );

    if let AssistantStepView::Part { part: p, .. } = &mut lx.chat.messages[0].steps[0] {
        p.content = "l1\nl2\nl3\nl4".into();
    }
    lx.chat.messages[1].steps.push(rd(2, "c2", Run));
    let snap4 = c.snapshot(width, &lx);
    assert_eq!(summary_blocks(&snap4)[0].4, 2);
    assert_eq!(
        anchor_row(&snap4, HistorySource::from(&lx), &anchor, width),
        Some(header_row + 3)
    );
}

#[test]
fn three_surface_click_routing_toggles_summary_groups() {
    let area = Rect::new(0, 0, 80, 24);
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    fn lx_ref(s: &AppState, p: crate::tiling::PaneId) -> &Lx {
        &s.pane_anywhere(p).expect("p").lx
    }

    // 1. Main view (toggle_lx_card)
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.view = PaneView::Lx;
        p.lx.chat.messages = vec![msg(
            "m-main",
            "complete",
            vec![cmd(0, "c-main", Done, Some(0))],
        )];
        p.lx.chat.follow_bottom = true;
        p.lx.chat.viewport_top = Some(0);
    }
    let mut main_cache = cache();
    let main_view = lx_ui::history_view(area, lx_ref(&state, pane), &mut main_cache).expect("v");
    let main_target = lx_ui::card_target_at(
        area,
        lx_ref(&state, pane),
        main_view.body.x + 2,
        main_view.body.y,
        &mut main_cache,
    )
    .expect("main hit");
    assert!(matches!(main_target, CardTarget::ToolSummary { .. }));
    assert!(toggle_lx_card(&mut state, pane, main_target.clone()));
    assert!(
        lx_ref(&state, pane)
            .chat
            .summary_is_expanded("m-main", "c-main")
            && !lx_ref(&state, pane).chat.follow_bottom
    );
    assert!(toggle_lx_card(&mut state, pane, main_target));
    assert!(
        !lx_ref(&state, pane)
            .chat
            .summary_is_expanded("m-main", "c-main")
    );

    // 2. Subagent detail view (toggle_agent_card)
    let mut run = SubagentRun::from_record(&SubagentRecord {
        agent_id: "sub-1".into(),
        nickname: Some("Explorer".into()),
        agent_path: "/root/sub-1".into(),
        child_session_id: "child-1".into(),
        parent_session_id: "parent-1".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: "completed".into(),
        title: "inspect".into(),
        created_at_ms: 0,
        completed_at_ms: Some(100),
        report_json: None,
        report_delivered: false,
    });
    run.loaded = true;
    run.follow = true;
    run.visible = 10;
    run.total_rows = 24;
    run.rows_dirty = false;
    run.chat.messages = vec![msg("m-sub", "complete", vec![rd(0, "c-sub", Done)])];
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.task = Some(TaskPage {
            tab: TaskTab::Agents,
            ..TaskPage::default()
        });
        p.lx.agents.runs = vec![run];
        p.lx.agents.selected_id = Some("sub-1".into());
    }
    let mut sub_cache = cache();
    let out_sub = lx_ui::task::task_output_rect(area, lx_ref(&state, pane)).expect("out");
    let sub_target = (out_sub.y..out_sub.bottom())
        .find_map(|row| {
            lx_ui::task_agents_card_target_at(
                area,
                lx_ref(&state, pane),
                out_sub.x + 2,
                row,
                &mut sub_cache,
            )
        })
        .expect("subagent hit");
    assert!(matches!(sub_target, CardTarget::ToolSummary { .. }));
    assert!(toggle_agent_card(&mut state, pane, sub_target.clone()));
    let r = &lx_ref(&state, pane).agents.runs[0];
    assert!(
        r.chat.summary_is_expanded("m-sub", "c-sub") && !r.follow && r.scroll == 14 && r.rows_dirty
    );
    assert!(toggle_agent_card(&mut state, pane, sub_target));
    assert!(
        !lx_ref(&state, pane).agents.runs[0]
            .chat
            .summary_is_expanded("m-sub", "c-sub")
    );
    assert!(!toggle_agent_card(
        &mut state,
        pane,
        CardTarget::ToolSummary {
            message_id: "m-sub".into(),
            anchor_call_id: "missing".into(),
        }
    ));

    // 3. BTW thread view (toggle_btw_card)
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..TaskPage::default()
        });
        p.lx.btw.ensure_thread("qa-1");
        let thread = p.lx.btw.active_thread_mut().expect("btw thread");
        thread.loaded = true;
        thread.follow = true;
        thread.visible = 10;
        thread.total_rows = 24;
        thread.rows_dirty = false;
        thread.chat.messages = vec![msg("m-btw", "complete", vec![srch(0, "c-btw", Done)])];
    }
    let mut btw_cache = cache();
    let out_btw = lx_ui::task::task_output_rect(area, lx_ref(&state, pane)).expect("out");
    let _ = lx_ui::task::btw_rows(area, lx_ref(&state, pane), &mut btw_cache);
    let btw_target = (out_btw.y..out_btw.bottom())
        .find_map(|row| {
            lx_ui::history_hit::task_btw_card_target_at(
                area,
                lx_ref(&state, pane),
                out_btw.x + 2,
                row,
                &mut btw_cache,
            )
        })
        .expect("btw hit");
    assert!(matches!(btw_target, CardTarget::ToolSummary { .. }));
    assert!(toggle_btw_card(&mut state, pane, btw_target.clone()));
    let t = lx_ref(&state, pane).btw.active_thread().expect("t");
    assert!(
        t.chat.summary_is_expanded("m-btw", "c-btw") && !t.follow && t.scroll == 14 && t.rows_dirty
    );
    assert!(toggle_btw_card(&mut state, pane, btw_target));
    assert!(
        !lx_ref(&state, pane)
            .btw
            .active_thread()
            .expect("t")
            .chat
            .summary_is_expanded("m-btw", "c-btw")
    );
    assert!(!toggle_btw_card(
        &mut state,
        pane,
        CardTarget::ToolSummary {
            message_id: "m-btw".into(),
            anchor_call_id: "missing".into(),
        }
    ));
}

#[test]
fn background_process_terminal_failure_and_interruption_surface_in_summary() {
    let area = Rect::new(0, 0, 90, 6);
    let ws = |act, st| write_stdin_step(0, "w1", act, st);
    for (step, suffix, expected_fg) in [
        (
            bg_cmd(0, "c1", ProcessStateView::TimedOut),
            "1 failed",
            style::agent_fail().fg,
        ),
        (
            bg_cmd(0, "c1", ProcessStateView::Failed),
            "1 failed",
            style::agent_fail().fg,
        ),
        (
            bg_cmd(0, "c1", ProcessStateView::Interrupted),
            "1 interrupted",
            style::agent_warn().fg,
        ),
        (
            ws(InteractionAction::SendInput, ProcessStateView::TimedOut),
            "1 failed",
            style::agent_fail().fg,
        ),
        (
            ws(InteractionAction::ReadOutput, ProcessStateView::Failed),
            "1 failed",
            style::agent_fail().fg,
        ),
        (
            ws(InteractionAction::SendInput, ProcessStateView::Interrupted),
            "1 interrupted",
            style::agent_warn().fg,
        ),
    ] {
        let lx = lx_with(vec![msg("m1", "complete", vec![step])]);
        let buf = render_buf(&lx, area);
        let line0 = row_text(&buf, area, 0);
        assert_eq!(line0, format!("» Ran 1 shell command · {suffix}"));
        let col = line0.find(suffix).expect("status suffix") as u16;
        assert_eq!(Some(buf[(col, 0)].fg), expected_fg);
    }

    for step in [
        bg_cmd(0, "c1", ProcessStateView::Exited { code: Some(1) }),
        bg_cmd(0, "c1", ProcessStateView::Stopped),
        ws(
            InteractionAction::ReadOutput,
            ProcessStateView::Exited { code: Some(1) },
        ),
        ws(InteractionAction::StopCommand, ProcessStateView::Stopped),
    ] {
        let lx = lx_with(vec![msg("m2", "complete", vec![step])]);
        assert_eq!(render_lines(&lx, area)[0], "» Ran 1 shell command");
    }
}

#[test]
fn anchor_stays_on_summary_header_when_absorbing_leading_expanded_thought() {
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("deep thought", 1_000, 1_300)),
            rd(1, "c1", Done),
            srch(2, "c2", Done),
        ],
    )]);
    lx.chat.toggle_reasoning(0, 0);
    let mut c = cache();
    let width = 60u16;

    let snap1 = c.snapshot(width, &lx);
    let headers1 = summary_blocks(&snap1);
    assert_eq!(headers1, vec![(3, 0, 1, false, 2)]);
    let anchor = anchor_at(&snap1, headers1[0].0, width).expect("summary anchor");
    assert_eq!(
        anchor.source,
        BlockSource::ToolSummaryHeader {
            message_index: 0,
            first_step: 1,
            anchor_step: 1,
            count: 2,
            expanded: false,
        }
    );

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap2 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap2, HistorySource::from(&lx), &anchor, width),
        Some(0)
    );
    let block_at_resolved = snap2.entries[0]
        .blocks
        .iter()
        .find(|b| b.start == 0)
        .expect("block at resolved row");
    assert_eq!(
        block_at_resolved.source,
        BlockSource::ToolSummaryHeader {
            message_index: 0,
            first_step: 0,
            anchor_step: 1,
            count: 3,
            expanded: true,
        }
    );

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap3 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap3, HistorySource::from(&lx), &anchor, width),
        Some(0)
    );
}

#[test]
fn summary_header_signature_and_offscreen_roundtrip_invalidation() {
    use super::super::cache::tool_summary_header_signature as header_sig;
    let sig = |lx: &Lx, count| {
        header_sig(
            HistorySource::from(lx),
            0,
            &lx.chat.messages[0],
            0,
            count,
            false,
        )
    };

    // (a) background command Running -> TimedOut
    let mut lx_cmd = lx_with(vec![msg(
        "m1",
        "complete",
        vec![bg_cmd(0, "c1", ProcessStateView::Running)],
    )]);
    let sig_cmd_running = sig(&lx_cmd, 1);
    lx_cmd.chat.messages[0].steps[0] = bg_cmd(0, "c1", ProcessStateView::TimedOut);
    assert_ne!(sig_cmd_running, sig(&lx_cmd, 1));

    // (b) MCP tool server name updates
    let mut lx_mcp = lx_with(vec![msg(
        "m2",
        "complete",
        vec![mcp(0, "c1", "mcp__codegraph__explore", "codegraph", Done)],
    )]);
    let sig_mcp_a = sig(&lx_mcp, 1);
    lx_mcp.chat.messages[0].steps[0] = mcp(0, "c1", "mcp__context7__query", "context7", Done);
    assert_ne!(sig_mcp_a, sig(&lx_mcp, 1));

    // (c) reasoning streaming -> completed with duration
    let mut streaming_reason = reasoning_part("thinking");
    streaming_reason.started_at_ms = Some(1_000);
    let mut lx_reason = lx_with(vec![msg(
        "m3",
        "streaming",
        vec![part(0, streaming_reason), rd(1, "c1", Done)],
    )]);
    let sig_r_streaming = sig(&lx_reason, 2);
    let mut done_reason = timed_reasoning_part("thinking", 1_000, 1_400);
    done_reason.completed_at_ms = Some(1_400);
    lx_reason.chat.messages[0].steps[0] = part(0, done_reason);
    assert_ne!(sig_r_streaming, sig(&lx_reason, 2));

    // (d) started_at_ms None -> Some(0) with ended_at_ms = Some(100)
    let mut p_none = reasoning_part("edge");
    p_none.ended_at_ms = Some(100);
    p_none.completed_at_ms = Some(100);
    let mut lx_ts = lx_with(vec![msg(
        "m4",
        "complete",
        vec![part(0, p_none), rd(1, "c1", Done)],
    )]);
    let sig_ts_none = sig(&lx_ts, 2);
    if let AssistantStepView::Part { part: p, .. } = &mut lx_ts.chat.messages[0].steps[0] {
        p.started_at_ms = Some(0);
    }
    assert_ne!(sig_ts_none, sig(&lx_ts, 2));

    // PaneCache with coalesce_offscreen = true invalidates on BOTH expand AND subsequent collapse
    let mut msgs: Vec<ChatMessageView> = (0..10)
        .map(|i| {
            let mut m = message("user", "complete", vec![text_part(&format!("p{i}\nl2"))]);
            m.id = format!("u-{i}");
            m
        })
        .collect();
    msgs.push(msg(
        "tail",
        "streaming",
        vec![part(0, text_part("working")), cmd(1, "c-tail", Run, None)],
    ));
    let mut lx_s = lx_with(msgs);
    lx_s.chat.follow_bottom = false;
    lx_s.chat.history_scroll = 0;

    let mut sc = cache();
    sc.set_viewport_rows(4);
    sc.set_offscreen_coalesce(Duration::from_secs(60));
    assert!(sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    let builds0 = sc.builds();

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_exp, fresh_exp) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh_exp);
    assert_eq!(sc.builds(), builds0 + 1);
    assert!(summary_blocks(&snap_exp).iter().any(|b| b.1 == 10 && b.3));

    if let AssistantStepView::Part { part: p, .. } = &mut lx_s.chat.messages[10].steps[0] {
        p.content.push_str(" delta");
    }
    assert!(!sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_col, fresh_col) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh_col);
    assert_eq!(sc.builds(), builds0 + 2);
    assert!(summary_blocks(&snap_col).iter().any(|b| b.1 == 10 && !b.3));
}

#[test]
fn write_stdin_and_mcp_resources_and_independent_groups() {
    let area = Rect::new(0, 0, 80, 24);

    let mut lx_ws = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            cmd(0, "c1", Done, Some(0)),
            write_stdin_step(
                1,
                "w1",
                InteractionAction::SendInput,
                ProcessStateView::Exited { code: Some(0) },
            ),
            write_stdin_step(
                2,
                "w2",
                InteractionAction::ReadOutput,
                ProcessStateView::Exited { code: Some(0) },
            ),
        ],
    )]);
    assert_eq!(render_lines(&lx_ws, area)[0], "» Ran 3 shell commands");
    assert!(lx_ws.chat.toggle_summary_group("m1", "c1"));
    let expanded = render_lines(&lx_ws, area).join("\n");
    assert!(expanded.contains("« Ran 3 shell commands"));
    assert!(expanded.contains("■ Run command"));
    assert!(expanded.contains("■ Send input"));
    assert!(expanded.contains("■ Read command output"));

    let mut lx_res = lx_with(vec![msg(
        "m2",
        "complete",
        vec![
            mcp(0, "r1", "list_resources", "docs", Done),
            mcp(1, "r2", "read_resource", "docs", Done),
        ],
    )]);
    assert_eq!(render_lines(&lx_res, area)[0], "» Called docs 2 times");
    assert!(lx_res.chat.toggle_summary_group("m2", "r1"));
    let res_expanded = render_lines(&lx_res, area).join("\n");
    assert!(res_expanded.contains("« Called docs 2 times"));
    assert!(res_expanded.contains("■ MCP · 2 calls"));

    for sep in [part(1, text_part("divider")), gen_tool(1, "e1", "edit")] {
        let mut lx_two = lx_with(vec![msg(
            "m3",
            "complete",
            vec![rd(0, "g1", Done), sep, srch(2, "g2", Done)],
        )]);
        assert!(lx_two.chat.toggle_summary_group("m3", "g1"));
        assert!(lx_two.chat.summary_is_expanded("m3", "g1"));
        assert!(!lx_two.chat.summary_is_expanded("m3", "g2"));
        let joined = render_lines(&lx_two, area).join("\n");
        assert!(joined.contains("« Read 1 file") && joined.contains("» Searched for 1 pattern"));

        assert!(lx_two.chat.toggle_summary_group("m3", "g2"));
        assert!(
            lx_two.chat.summary_is_expanded("m3", "g1")
                && lx_two.chat.summary_is_expanded("m3", "g2")
        );

        assert!(lx_two.chat.toggle_summary_group("m3", "g1"));
        assert!(
            !lx_two.chat.summary_is_expanded("m3", "g1")
                && lx_two.chat.summary_is_expanded("m3", "g2")
        );
    }
}

#[test]
fn narrow_expanded_header_and_zwj_sanitized_server_name() {
    use super::super::tool_summary::header_cols;

    let narrow_area = Rect::new(0, 0, 17, 12);
    assert_eq!(content_rect(narrow_area).width, 16);
    let mut lx_narrow = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(
                0,
                "c1",
                "mcp__codebase-memory-mcp__query",
                "codebase-memory-mcp",
                Done,
            ),
            cmd(1, "c2", Done, Some(0)),
        ],
    )]);
    assert!(lx_narrow.chat.toggle_summary_group("m1", "c1"));
    let lines = render_lines(&lx_narrow, narrow_area);
    assert!(lines[0].starts_with("« ") && lines[0].ends_with('…') && lines[0].width() <= 16);
    assert!(lines[1].starts_with("■ "));
    assert_eq!(lines.iter().filter(|l| l.starts_with("« ")).count(), 1);

    let mut lx_zwj = lx_with(vec![msg(
        "m2",
        "complete",
        vec![mcp(
            0,
            "c1",
            "mcp__team__explore",
            "team\tdev\n👨\u{200d}👩\u{200d}👧\u{200d}👦",
            Done,
        )],
    )]);
    let mut c = cache();
    for width in [40u16, 22, 17] {
        let area = Rect::new(0, 0, width + SCROLLBAR_COLUMNS, 8);
        assert_eq!(layout(area, &lx_zwj, &mut c).total_rows, 2);
        let buf = render_buf(&lx_zwj, area);
        let line0 = row_text(&buf, area, 0);
        assert!(!line0.contains('\n') && !line0.contains('\t'));
        assert!(line0.starts_with("» Called team "));
        if width >= 20 {
            assert!(line0.starts_with("» Called team dev"), "line0={line0:?}");
        } else {
            assert!(line0.ends_with('…'), "line0={line0:?}");
        }
        let cols = header_cols(HistorySource::from(&lx_zwj), 0, 0, 1, false, width)
            .expect("cols")
            .1;
        let rendered_cells = (0..width)
            .rev()
            .find(|&x| {
                let cell = &buf[(x, 0)];
                cell.symbol() != " " || cell.diff_option == ratatui::buffer::CellDiffOption::Skip
            })
            .map_or(0, |x| x + 1);
        assert_eq!(cols, rendered_cells, "width={width} line0={line0:?}");
    }
    assert!(lx_zwj.chat.toggle_summary_group("m2", "c1"));
    assert_eq!(
        header_cols(HistorySource::from(&lx_zwj), 0, 0, 1, true, 40)
            .expect("expanded")
            .1,
        header_cols(HistorySource::from(&lx_zwj), 0, 0, 1, false, 40)
            .expect("collapsed")
            .1
    );
}
