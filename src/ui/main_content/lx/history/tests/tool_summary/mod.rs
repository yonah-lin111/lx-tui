//! 工具折叠摘要组端到端历史测试：分类门槛、跨类型与思考吸收、状态与异常语义色、
//! 后台进程失败映射、窄宽与 CJK 裁切、三视图点击路由，以及流式/缓存/锚点行为（`streaming`）。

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

mod background;
mod streaming;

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
            part(1, text_part("Key findings:\n- middle reply")),
            srch(2, "c2", Done),
        ],
    )]);
    assert_eq!(
        summary_blocks(&cache().snapshot(content_rect(area).width, &lx)).len(),
        2
    );
    assert_eq!(
        &render_lines(&lx, area)[0..7],
        &[
            "» Read 1 file",
            "",
            "● Key findings:",
            "",
            "  • middle reply",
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
fn background_process_terminal_failure_and_interruption_surface_in_summary() {
    let area = Rect::new(0, 0, 90, 6);
    let ws = |act, st| write_stdin_step(0, "w1", act, st);
    // 已结算完成的命令/交互工具绝不因后台进程事后状态变化在摘要头回写失败/中断。
    for step in [
        bg_cmd(0, "c1", ProcessStateView::TimedOut),
        bg_cmd(0, "c1", ProcessStateView::Failed),
        bg_cmd(0, "c1", ProcessStateView::Interrupted),
        ws(InteractionAction::SendInput, ProcessStateView::TimedOut),
        ws(InteractionAction::ReadOutput, ProcessStateView::Failed),
        ws(InteractionAction::SendInput, ProcessStateView::Interrupted),
    ] {
        let lx = lx_with(vec![msg("m1", "complete", vec![step])]);
        let buf = render_buf(&lx, area);
        let line0 = row_text(&buf, area, 0);
        assert_eq!(line0, "» Ran 1 shell command");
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

    for sep in [
        part(1, text_part("Key finding:\n- divider")),
        gen_tool(1, "e1", "edit"),
    ] {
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
fn width_safety_zero_narrow_and_cjk_wraps_up_to_three_rows_and_preserves_fail() {
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(0, "c1", "mcp__zh__op", "中文服务名测试", Done),
            cmd(1, "c2", Fail, Some(1)),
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

    // content_rect.width = 24：折叠头自然折至最多 3 行，完整保留末尾 `· 1 failed` 且不切半宽字符。
    let narrow_area = Rect::new(0, 0, 25, 10);
    let lay = layout(narrow_area, &lx, &mut c);
    let header_rows = lay.total_rows - 1; // 扣掉底部呼吸空行
    assert!(
        (2..=3).contains(&header_rows),
        "应折为 2..=3 行：total_rows={}",
        lay.total_rows
    );
    let lines = render_lines(&lx, narrow_area);
    let header_lines = &lines[..header_rows];
    for line in header_lines {
        assert!(line.width() <= 24, "超宽: {line:?}");
    }
    assert!(header_lines[0].starts_with("» "), "{header_lines:?}");
    assert!(
        header_lines[1].starts_with("  "),
        "续行应有 2 列缩进: {header_lines:?}"
    );
    assert!(
        header_lines.last().is_some_and(|l| l.contains("1 failed")),
        "末尾必须保留 1 failed: {header_lines:?}"
    );

    // 多行点击命中：对齐完整 lx 页面内 `view.body.width` 的逐行文字区间，
    // 验证第 1 行与续行文字均可点击，而续行左侧 2 列缩进空白与行尾空白不命中。
    let hit_area = Rect::new(0, 0, 28, 12);
    let view = lx_ui::history_view(hit_area, &lx, &mut c).expect("history view");
    let hit_cols = super::super::tool_summary::header_row_cols(
        HistorySource::from(&lx),
        0,
        0,
        2,
        false,
        view.body.width,
    );
    assert!(
        (2..=3).contains(&hit_cols.len()),
        "hit_area 下应折为 2..=3 行：{hit_cols:?}"
    );
    let (s0, e0) = hit_cols[0].expect("row 0 cols");
    assert_eq!(s0, 0);
    assert!(matches!(
        hit_at(hit_area, &lx, &mut c, 0, 0),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert!(matches!(
        hit_at(hit_area, &lx, &mut c, 0, e0 - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    if e0 < view.body.width {
        assert_eq!(hit_at(hit_area, &lx, &mut c, 0, e0), None);
    }
    let (s1, e1) = hit_cols[1].expect("row 1 cols");
    assert_eq!(s1, 2, "续行从第 2 列开始（左侧 2 列悬挂缩进）");
    assert_eq!(
        hit_at(hit_area, &lx, &mut c, 1, 0),
        None,
        "第 2 行左侧缩进空白不命中"
    );
    assert_eq!(
        hit_at(hit_area, &lx, &mut c, 1, 1),
        None,
        "第 2 行左侧缩进空白不命中"
    );
    assert!(matches!(
        hit_at(hit_area, &lx, &mut c, 1, s1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert!(matches!(
        hit_at(hit_area, &lx, &mut c, 1, e1 - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    if e1 < view.body.width {
        assert_eq!(hit_at(hit_area, &lx, &mut c, 1, e1), None);
    }
}

#[test]
fn narrow_expanded_header_and_zwj_sanitized_server_name() {
    use super::super::tool_summary::header_row_cols;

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
    let h_cols = header_row_cols(HistorySource::from(&lx_narrow), 0, 0, 2, true, 16);
    assert!(
        (1..=3).contains(&h_cols.len()),
        "展开头最多 3 行：{h_cols:?}"
    );
    assert!(lines[0].starts_with("« ") && lines[0].width() <= 16);
    assert!(
        lines[h_cols.len()].starts_with("■ "),
        "展开内容紧跟摘要头最后一行：{lines:?}"
    );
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
        let row_cols = header_row_cols(HistorySource::from(&lx_zwj), 0, 0, 1, false, width);
        assert_eq!(
            layout(area, &lx_zwj, &mut c).total_rows,
            row_cols.len() + 1,
            "width={width}"
        );
        let buf = render_buf(&lx_zwj, area);
        let line0 = row_text(&buf, area, 0);
        assert!(!line0.contains('\n') && !line0.contains('\t'));
        assert!(line0.starts_with("» Called team "));
        for (row_idx, expected_cols) in row_cols.iter().enumerate() {
            let rendered_cells = (0..width)
                .rev()
                .find(|&x| {
                    let cell = &buf[(x, row_idx as u16)];
                    cell.symbol() != " "
                        || cell.diff_option == ratatui::buffer::CellDiffOption::Skip
                })
                .map_or(0, |x| x + 1);
            assert_eq!(
                expected_cols.map(|(_, end)| end).unwrap_or(0),
                rendered_cells,
                "width={width} row={row_idx}"
            );
        }
    }
    assert!(lx_zwj.chat.toggle_summary_group("m2", "c1"));
    assert_eq!(
        header_row_cols(HistorySource::from(&lx_zwj), 0, 0, 1, true, 40),
        header_row_cols(HistorySource::from(&lx_zwj), 0, 0, 1, false, 40)
    );

    // 回归 P0-2：ZWJ 与 VS16 emoji 后紧跟不同样式的 `· 1 failed` 时，
    // `put_segments` 必须按 `Grid::put_clipped` 实际写入列宽推进，不覆写宽字符且与 `header_row_cols` 1:1 对齐。
    for server in ["👨\u{200d}👩\u{200d}👧\u{200d}👦", "❤️"] {
        let lx_fail = lx_with(vec![msg(
            "m3",
            "complete",
            vec![mcp(0, "c1", "mcp__team__explore", server, Fail)],
        )]);
        let width = 40u16;
        let area = Rect::new(0, 0, width + SCROLLBAR_COLUMNS, 6);
        let row_cols = header_row_cols(HistorySource::from(&lx_fail), 0, 0, 1, false, width);
        assert_eq!(row_cols.len(), 1);
        let expected_end = row_cols[0].expect("row 0").1;
        let buf = render_buf(&lx_fail, area);
        let line0 = row_text(&buf, area, 0);
        assert!(
            line0.ends_with(" · 1 failed"),
            "server={server:?} 失败后缀必须完整紧跟且无多余空隙或覆写：{line0:?}"
        );
        let rendered_cells = (0..width)
            .rev()
            .find(|&x| {
                let cell = &buf[(x, 0)];
                cell.symbol() != " " || cell.diff_option == ratatui::buffer::CellDiffOption::Skip
            })
            .map_or(0, |x| x + 1);
        assert_eq!(
            expected_end, rendered_cells,
            "server={server:?} 渲染右边界必须与点击命中右边界完全一致：{line0:?}"
        );
    }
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
fn absorbed_short_commentary_renders_muted_inside_expanded_summary_while_findings_stay_bright() {
    let mut lx = Lx::default();
    lx.chat.messages = vec![msg(
        "m-commentary",
        "complete",
        vec![
            part(0, text_part("Checking file first.")),
            rd(1, "c1", Done),
            part(2, text_part("Searching callers next.")),
            srch(3, "c2", Done),
            part(4, text_part("Key findings:\n- Root cause found")),
            rd(5, "c3", Done),
            part(6, text_part("All done.")),
        ],
    )];

    let rect = Rect::new(0, 0, 64, 24);

    // 1. 折叠态：首句方向、多行关键发现与最终回复独立可见；夹在工具间的短独白收进首组摘要行。
    let collapsed_rows = render_lines(&lx, rect);
    assert!(
        collapsed_rows
            .iter()
            .any(|r| r.contains("Checking file first.")),
        "首句方向说明必须保持独立可见: {collapsed_rows:?}"
    );
    assert!(
        collapsed_rows.iter().any(|r| r.contains("Key findings:")),
        "多行/列表关键发现必须保持独立可见: {collapsed_rows:?}"
    );
    assert!(
        collapsed_rows.iter().any(|r| r.contains("All done.")),
        "最终回答必须保持独立可见: {collapsed_rows:?}"
    );
    assert!(
        !collapsed_rows
            .iter()
            .any(|r| r.contains("Searching callers next.")),
        "工具间短独白在折叠态下应被 ToolSummary 吸收隐藏: {collapsed_rows:?}"
    );

    // 2. 展开首组：组内被吸收的短独白呈 DIM 压暗 + 展开浅灰底；首句、独立关键发现与最终回复保持标准正文色且无展开底色。
    assert!(lx.chat.toggle_summary_group("m-commentary", "c1"));
    let expanded_buf = render_buf(&lx, rect);
    let expanded_rows: Vec<String> = (0..rect.height)
        .map(|y| row_text(&expanded_buf, rect, y))
        .collect();
    let find_row = |needle: &str| {
        expanded_rows
            .iter()
            .position(|r| r.contains(needle))
            .unwrap_or_else(|| panic!("expected row containing `{needle}` in {expanded_rows:?}"))
    };

    let summary_bg = crate::ui::style::chat_summary_expanded_bg()
        .bg
        .expect("summary bg");
    let body_fg = crate::ui::style::md_read_body().fg.expect("body fg");

    let absorbed_y = rect.y + find_row("Searching callers next.") as u16;
    let dot = expanded_buf.cell((rect.x, absorbed_y)).expect("dot cell");
    let ch = expanded_buf
        .cell((rect.x + 2, absorbed_y))
        .expect("body cell");
    assert!(
        dot.modifier.contains(Modifier::DIM),
        "展开组内短独白圆点应压暗"
    );
    assert!(
        ch.modifier.contains(Modifier::DIM),
        "展开组内短独白正文应压暗"
    );
    assert_eq!(ch.bg, summary_bg, "展开组内短独白应带展开底色");

    for standalone in ["Checking file first.", "Key findings:", "All done."] {
        let y = rect.y + find_row(standalone) as u16;
        let ch = expanded_buf.cell((rect.x + 2, y)).expect("standalone cell");
        assert_eq!(
            ch.fg, body_fg,
            "独立首句/关键发现/最终正文应保持标准正文色: {standalone}"
        );
        assert!(
            !ch.modifier.contains(Modifier::DIM),
            "独立正文不得被压暗: {standalone}"
        );
        assert_ne!(
            ch.bg, summary_bg,
            "独立正文不得沾染大折叠底色: {standalone}"
        );
    }
}
