//! End-to-end event-loop & DB-replay verification tests for `lx` tool summary collapse.
//!
//! Drives real `handle_terminal_event`, `ui::render_cached`, and `view_message_of`
//! rather than duplicating lower-level unit/snapshot tests in `history/tool_summary/tests.rs`
//! or `history/tests/tool_summary.rs`.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;

use super::test_support::mouse;
use super::*;
use crate::app::state::{
    AppState, AssistantStepView, CardTarget, ChatMessageView, ChatPartView, CommandView, LxChat,
    McpDetailView, ModelsSnapshot, ProcessStateView, SearchDetailView, SubagentRun, TaskPage,
    TaskTab, ToolCallView, ToolDetailView, ToolStatus, ToolSummary,
};
use crate::app::update::{self, view_message_of};
use crate::chat::agent::AgentRole;
use crate::chat::events::PartKind;
use crate::config::Config;
use crate::db::chat::{ChatMessage, ChatPart, SubagentRecord, ToolCallRecord};
use crate::event::session::Geometry;
use crate::tiling::PaneId;
use crate::ui;

struct Harness {
    state: AppState,
    pane: PaneId,
    config: Config,
    geo: Geometry,
    cache: ui::RenderCache,
}

impl Harness {
    fn with_screen(screen: Rect, steps: Vec<AssistantStepView>) -> Self {
        let config = Config::default();
        let mut state = AppState::standalone_lx();
        let pane = state.standalone_pane_id().expect("standalone pane");
        {
            let chat = &mut state.pane_mut_anywhere(pane).expect("pane").lx.chat;
            chat.follow_bottom = true;
            if !steps.is_empty() {
                chat.messages.push(assistant_msg("m1", "complete", steps));
            }
        }
        update::resize_standalone_lx(&mut state, screen);
        let geo = Geometry {
            screen,
            rects: vec![(pane, screen)],
            view: ui::standalone::view(screen),
        };
        Self {
            state,
            pane,
            config,
            geo,
            cache: ui::RenderCache::default(),
        }
    }

    fn new(steps: Vec<AssistantStepView>) -> Self {
        Self::with_screen(Rect::new(0, 0, 100, 30), steps)
    }

    fn screen(&self) -> Rect {
        self.geo.screen
    }

    fn chat(&self) -> &LxChat {
        &self.state.pane_anywhere(self.pane).expect("pane").lx.chat
    }

    fn render(&mut self) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(
            self.geo.screen.width,
            self.geo.screen.height,
        ))
        .expect("test backend");
        let rects = self.geo.rects.clone();
        update::resolve_lx_history(&mut self.state, &rects, &mut self.cache);
        update::resolve_task_output_visible(&mut self.state, &rects);
        update::resolve_task_agents_visible(&mut self.state, &rects, &mut self.cache);
        update::resolve_task_btw_visible(&mut self.state, &rects, &mut self.cache);
        terminal
            .draw(|f| ui::render_cached(f, &self.state, &self.config, &mut self.cache))
            .expect("draw succeeds");
        terminal.backend().buffer().clone()
    }

    fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        let mut sessions = HashMap::new();
        let mut dirty = false;
        let ev = mouse(kind, col, row);
        handle_terminal_event(
            ev,
            &mut self.state,
            &mut sessions,
            &self.geo,
            &self.config,
            &mut self.cache,
            &mut dirty,
        );
    }

    fn click(&mut self, col: u16, row: u16) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), col, row);
        self.mouse(MouseEventKind::Up(MouseButton::Left), col, row);
    }

    fn key(&mut self, key: KeyEvent) {
        let mut sessions = HashMap::new();
        let mut dirty = false;
        let ev = TerminalEvent::Key(key);
        handle_terminal_event(
            ev,
            &mut self.state,
            &mut sessions,
            &self.geo,
            &self.config,
            &mut self.cache,
            &mut dirty,
        );
    }
}

fn row_text_with_cols(buf: &Buffer, area: Rect, y: u16) -> (String, Vec<(usize, u16)>) {
    let mut text = String::new();
    let mut byte_to_col = Vec::new();
    let mut x = area.x;
    while x < area.right() {
        let sym = buf[(x, y)].symbol();
        let w = sym.width().max(1) as u16;
        byte_to_col.push((text.len(), x));
        text.push_str(sym);
        x = x.saturating_add(w);
    }
    (text.trim_end().to_string(), byte_to_col)
}

fn area_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| row_text_with_cols(buf, area, y).0)
        .collect()
}

fn find_text_pos(buf: &Buffer, area: Rect, needle: &str) -> Option<(u16, u16)> {
    for y in area.y..area.bottom() {
        let (line, cols) = row_text_with_cols(buf, area, y);
        if let Some(byte_idx) = line.find(needle) {
            let col = cols
                .iter()
                .rev()
                .find(|(b, _)| *b <= byte_idx)
                .map(|(_, c)| *c)
                .unwrap_or(area.x);
            return Some((col, y));
        }
    }
    None
}

fn find_row(buf: &Buffer, area: Rect, needle: &str) -> Option<u16> {
    find_text_pos(buf, area, needle).map(|(_, y)| y)
}

fn assistant_msg(id: &str, status: &str, steps: Vec<AssistantStepView>) -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: id.into(),
        role: "assistant".into(),
        status: status.into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps,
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
    }
}

fn text_step(pos: i64, content: &str) -> AssistantStepView {
    AssistantStepView::Part {
        position: pos,
        part: ChatPartView {
            kind: PartKind::Text,
            content: content.into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }
}

fn reasoning_step(
    pos: i64,
    content: &str,
    start: Option<i64>,
    end: Option<i64>,
) -> AssistantStepView {
    AssistantStepView::Part {
        position: pos,
        part: ChatPartView {
            kind: PartKind::Reasoning,
            content: content.into(),
            provider_metadata_json: None,
            started_at_ms: start,
            ended_at_ms: end,
            completed_at_ms: end,
        },
    }
}

fn read_step(position: i64, call_id: &str) -> AssistantStepView {
    let mut call = ToolCallView::new(call_id, "read", position);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some(format!("src/file{position}.rs")),
        range: Some((1, 20)),
        read_lines: Some(20),
        ..Default::default()
    }));
    AssistantStepView::Tool { position, call }
}

fn search_step(position: i64, call_id: &str) -> AssistantStepView {
    let mut call = ToolCallView::new(call_id, "search", position);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some("src".into()),
        pattern: Some("summary".into()),
        matches: Some(2),
        ..Default::default()
    }));
    call.detail = Some(Box::new(ToolDetailView::Search(SearchDetailView {
        matches: Vec::new(),
        truncated: false,
        files_scanned: 1,
    })));
    AssistantStepView::Tool { position, call }
}

fn mcp_step(position: i64, call_id: &str, qual: &str, server: &str) -> AssistantStepView {
    let mut call = ToolCallView::new(call_id, qual, position);
    call.status = ToolStatus::Completed;
    call.detail = Some(Box::new(ToolDetailView::Mcp(McpDetailView {
        server: server.into(),
        tool: "explore".into(),
        summary: None,
        arguments: Vec::new(),
        arguments_more: 0,
        result: vec!["ok".into()],
        result_more: 0,
        images: Vec::new(),
        images_omitted: 0,
        duration_ms: Some(12),
    })));
    AssistantStepView::Tool { position, call }
}

fn cmd_step(
    position: i64,
    call_id: &str,
    status: ToolStatus,
    exit_code: Option<i32>,
    output_tail: &str,
) -> AssistantStepView {
    let active = matches!(
        status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    );
    let mut call = ToolCallView::new(call_id, "exec_command", position);
    call.status = status;
    if status == ToolStatus::Failed {
        call.error = Some("command failed".into());
    }
    let preview: Vec<String> = output_tail.lines().take(3).map(str::to_string).collect();
    call.detail = Some(Box::new(ToolDetailView::Command(CommandView {
        process_session_id: Some(position.unsigned_abs() + 10),
        command: format!("cargo check --step {position}"),
        cwd: "/work/demo".into(),
        tty: false,
        state: if active {
            ProcessStateView::Running
        } else {
            ProcessStateView::Exited { code: exit_code }
        },
        duration_ms: (!active).then_some(150),
        output_preview: preview,
        truncated: false,
        dropped_bytes: 0,
        output_tail: output_tail.into(),
        started_at_ms: Some(1_000),
        ended_at_ms: (!active).then_some(1_150),
    })));
    AssistantStepView::Tool { position, call }
}

fn edit_step_with_diff(position: i64, call_id: &str) -> AssistantStepView {
    let result_json = r#"{"tool":"edit","changes":[{"path":"src/lib.rs","added":1,"removed":1,"kind":"updated","diff":{"version":1,"status":"complete","simplified":false,"hunks":[{"lines":[{"kind":"removed","old_line":1,"new_line":null,"text":"old_value();"},{"kind":"added","old_line":null,"new_line":1,"text":"new_value();"}]}]}}],"partial":false}"#;
    let mut call = ToolCallView::new(call_id, "edit", position);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some("src/lib.rs".into()),
        added: Some(1),
        removed: Some(1),
        ..Default::default()
    }));
    call.detail = ToolDetailView::file_detail(Some(result_json)).map(Box::new);
    AssistantStepView::Tool { position, call }
}

fn db_part(position: i64, kind: &str, content: &str, start: i64, end: i64) -> ChatPart {
    ChatPart {
        position,
        kind: kind.into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: Some(start),
        ended_at_ms: Some(end),
        completed_at_ms: Some(end),
    }
}

fn db_tool(
    position: i64,
    call_id: &str,
    name: &str,
    args: &str,
    result_json: &str,
) -> ToolCallRecord {
    ToolCallRecord {
        call_id: call_id.into(),
        message_id: "m-db".into(),
        name: name.into(),
        arguments_json: args.into(),
        position,
        status: "completed".into(),
        result_json: Some(result_json.into()),
        error_text: None,
        started_at_ms: 1_000,
        completed_at_ms: Some(1_100),
        duration_ms: Some(100),
        model_output: None,
    }
}

#[test]
fn v01_mouse_click_summary_toggles_expand_and_collapse_end_to_end() {
    let mut h = Harness::new(vec![
        mcp_step(
            0,
            "c1",
            "mcp__codebase-memory-mcp__query",
            "codebase-memory-mcp",
        ),
        cmd_step(1, "c2", ToolStatus::Completed, Some(0), "ok"),
        text_step(2, "Final answer ready."),
    ]);

    let inner = h.screen();
    let buf = h.render();
    let body = "Called codebase-memory-mcp, ran 1 shell command";
    let expected = format!("» {body}");
    let (sum_col, sum_row) = find_text_pos(&buf, inner, &expected).expect("summary visible");
    let (line_text, _) = row_text_with_cols(&buf, inner, sum_row);
    assert_eq!(line_text.trim(), expected);
    assert!(!line_text.contains('■') && !line_text.contains('●'));
    assert!(buf[(sum_col, sum_row)].modifier.contains(Modifier::DIM));

    h.mouse(
        MouseEventKind::Down(MouseButton::Left),
        sum_col + 2,
        sum_row,
    );
    assert!(matches!(
        &h.state.lx_card_press,
        Some((p, CardTarget::ToolSummary { message_id, anchor_call_id, .. }))
            if *p == h.pane && message_id == "m1" && anchor_call_id == "c1"
    ));

    h.mouse(MouseEventKind::Up(MouseButton::Left), sum_col + 2, sum_row);
    assert!(h.chat().summary_is_expanded("m1", "c1"));

    let exp_buf = h.render();
    let (exp_col, exp_row) =
        find_text_pos(&exp_buf, inner, &format!("« {body}")).expect("expanded header");
    let mcp_row = find_row(&exp_buf, inner, "■ MCP").expect("inner MCP card");
    assert_eq!(
        mcp_row,
        exp_row + 1,
        "0 blank lines between header and first child"
    );
    assert!(find_row(&exp_buf, inner, "■ Run command").is_some());
    assert!(find_row(&exp_buf, inner, "● Final answer ready.").is_some());

    h.click(exp_col, exp_row);
    assert!(!h.chat().summary_is_expanded("m1", "c1"));
    let col_buf = h.render();
    assert!(find_row(&col_buf, inner, &expected).is_some());
    assert!(find_row(&col_buf, inner, "« ").is_none());
    assert!(find_row(&col_buf, inner, "■ MCP").is_none());
    assert!(find_row(&col_buf, inner, "■ Run command").is_none());
}

#[test]
fn v02_mouse_click_trailing_blank_space_does_not_toggle_summary() {
    let mut h = Harness::new(vec![
        mcp_step(
            0,
            "c1",
            "mcp__codebase-memory-mcp__query",
            "codebase-memory-mcp",
        ),
        cmd_step(1, "c2", ToolStatus::Completed, Some(0), "ok"),
    ]);

    let inner = h.screen();
    let buf = h.render();
    let summary = "» Called codebase-memory-mcp, ran 1 shell command";
    let (sum_col, sum_row) = find_text_pos(&buf, inner, summary).expect("summary row");
    let blank_col = (sum_col + summary.width() as u16 + 6).min(inner.right() - 2);

    h.mouse(MouseEventKind::Down(MouseButton::Left), blank_col, sum_row);
    assert!(h.state.lx_card_press.is_none());
    h.mouse(MouseEventKind::Up(MouseButton::Left), blank_col, sum_row);
    assert!(!h.chat().summary_is_expanded("m1", "c1"));
}

#[test]
fn v03_mouse_drag_selection_on_summary_copies_without_toggling() {
    let mut h = Harness::new(vec![
        mcp_step(
            0,
            "c1",
            "mcp__codebase-memory-mcp__query",
            "codebase-memory-mcp",
        ),
        cmd_step(1, "c2", ToolStatus::Completed, Some(0), "ok"),
    ]);

    let inner = h.screen();
    let buf = h.render();
    let (sum_col, sum_row) = find_text_pos(
        &buf,
        inner,
        "» Called codebase-memory-mcp, ran 1 shell command",
    )
    .expect("summary row");

    h.mouse(MouseEventKind::Down(MouseButton::Left), sum_col, sum_row);
    h.mouse(
        MouseEventKind::Drag(MouseButton::Left),
        sum_col + 10,
        sum_row,
    );
    h.mouse(MouseEventKind::Up(MouseButton::Left), sum_col + 10, sum_row);

    let sel = h.state.lx_selection.expect("selection kept after drag");
    assert!(!sel.is_dragging());
    assert!(sel.range().is_some());
    assert!(!h.chat().summary_is_expanded("m1", "c1"));
}

#[test]
fn v04_expanded_inner_thought_and_card_work_and_collapse_resets_inner_thought() {
    let multiline = (0..8)
        .map(|i| format!("output-line-{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut h = Harness::new(vec![
        reasoning_step(0, "secret reasoning", Some(1_000), Some(1_320)),
        cmd_step(1, "c1", ToolStatus::Completed, Some(0), &multiline),
        cmd_step(2, "c2", ToolStatus::Completed, Some(0), &multiline),
    ]);

    let inner = h.screen();
    let buf = h.render();
    let (sum_col, sum_row) =
        find_text_pos(&buf, inner, "» Thought for 320ms, ran 2 shell commands").expect("summary");

    h.click(sum_col + 1, sum_row);
    let exp_buf = h.render();
    assert!(find_row(&exp_buf, inner, "« Thought for 320ms, ran 2 shell commands").is_some());
    let (thought_col, thought_row) =
        find_text_pos(&exp_buf, inner, "● Thought · 320ms").expect("inner thought row");
    assert!(find_row(&exp_buf, inner, "■ Run command · 2 calls").is_some());
    assert!(find_row(&exp_buf, inner, "secret reasoning").is_none());

    // Inner command card output expansion works independently inside the summary group.
    let (cmd_col, cmd_row) =
        find_text_pos(&exp_buf, inner, "more lines").expect("inner cmd preview");
    h.click(cmd_col, cmd_row);
    let cmd_exp_buf = h.render();
    assert!(find_row(&cmd_exp_buf, inner, "output-line-0").is_some());

    // Inner thought row expands cleanly while keeping the summary group open.
    h.click(thought_col + 2, thought_row);
    assert!(h.chat().reasoning_expanded(0, 0));
    assert!(h.chat().summary_is_expanded("m1", "c1"));

    let thought_buf = h.render();
    assert!(find_row(&thought_buf, inner, "secret reasoning").is_some());
    let (top_col, top_row) = find_text_pos(
        &thought_buf,
        inner,
        "« Thought for 320ms, ran 2 shell commands",
    )
    .expect("expanded summary header");

    // Collapsing the top summary header collapses the entire group and resets inner thought.
    h.click(top_col, top_row);
    assert!(!h.chat().summary_is_expanded("m1", "c1"));
    assert!(!h.chat().reasoning_expanded(0, 0));

    let final_buf = h.render();
    assert!(
        find_row(
            &final_buf,
            inner,
            "» Thought for 320ms, ran 2 shell commands"
        )
        .is_some()
    );
    assert!(find_row(&final_buf, inner, "secret reasoning").is_none());
    assert!(find_row(&final_buf, inner, "● Thought · 320ms").is_none());
}

#[test]
fn v05_subagent_and_btw_panels_toggle_summary_via_mouse_events() {
    let mut h = Harness::new(Vec::new());
    let mut run = SubagentRun::from_record(&SubagentRecord {
        agent_id: "agent-1".into(),
        nickname: None,
        agent_path: "/root/agent-1".into(),
        child_session_id: "child-1".into(),
        parent_session_id: "parent-1".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: "completed".into(),
        title: "scan".into(),
        created_at_ms: 0,
        completed_at_ms: Some(100),
        report_json: None,
        report_delivered: false,
    });
    run.loaded = true;
    run.chat.messages.push(assistant_msg(
        "sub-m1",
        "complete",
        vec![
            read_step(0, "sr1"),
            read_step(1, "sr2"),
            search_step(2, "ss1"),
            text_step(3, "Subagent done."),
        ],
    ));
    {
        let target = h.state.pane_mut_anywhere(h.pane).expect("pane");
        target.lx.agents.runs.push(run);
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Agents,
            ..Default::default()
        });
    }

    let inner = h.screen();
    let agents_buf = h.render();
    let ag_body = "Read 2 files, searched for 1 pattern";
    let ag_sum = format!("» {ag_body}");
    let (ag_col, ag_row) = find_text_pos(&agents_buf, inner, &ag_sum).expect("agents summary");

    h.click(ag_col + 1, ag_row);
    {
        let run = &h.state.pane_anywhere(h.pane).expect("pane").lx.agents.runs[0];
        assert!(run.chat.summary_is_expanded("sub-m1", "sr1"));
        assert!(!run.follow);
        assert!(run.rows_dirty);
    }

    let ag_exp_buf = h.render();
    let (ag_exp_col, ag_exp_row) =
        find_text_pos(&ag_exp_buf, inner, &format!("« {ag_body}")).expect("agents expanded");
    assert!(find_row(&ag_exp_buf, inner, "■ Read · 2 calls").is_some());

    h.click(ag_exp_col, ag_exp_row);
    assert!(
        !h.state.pane_anywhere(h.pane).expect("pane").lx.agents.runs[0]
            .chat
            .summary_is_expanded("sub-m1", "sr1")
    );
    let ag_col_buf = h.render();
    assert!(find_row(&ag_col_buf, inner, &ag_sum).is_some());
    assert!(find_row(&ag_col_buf, inner, "■ Read · 2 calls").is_none());

    // Part B: TaskTab::Btw
    {
        let target = h.state.pane_mut_anywhere(h.pane).expect("pane");
        let thread = target.lx.btw.ensure_thread("qa-1");
        thread.loaded = true;
        thread.chat.messages.push(assistant_msg(
            "btw-m1",
            "complete",
            vec![
                cmd_step(0, "bc1", ToolStatus::Completed, Some(0), "ok"),
                text_step(1, "BTW answer."),
            ],
        ));
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..Default::default()
        });
    }

    let btw_buf = h.render();
    let btw_body = "Ran 1 shell command";
    let btw_sum = format!("» {btw_body}");
    let (btw_col, btw_row) = find_text_pos(&btw_buf, inner, &btw_sum).expect("btw summary");

    h.click(btw_col + 1, btw_row);
    {
        let thread = h
            .state
            .pane_anywhere(h.pane)
            .expect("pane")
            .lx
            .btw
            .active_thread()
            .expect("btw thread");
        assert!(thread.chat.summary_is_expanded("btw-m1", "bc1"));
        assert!(!thread.follow);
        assert!(thread.rows_dirty);
    }

    let btw_exp_buf = h.render();
    let (btw_exp_col, btw_exp_row) =
        find_text_pos(&btw_exp_buf, inner, &format!("« {btw_body}")).expect("btw expanded");
    assert!(find_row(&btw_exp_buf, inner, "■ Run command").is_some());

    h.click(btw_exp_col, btw_exp_row);
    assert!(
        !h.state
            .pane_anywhere(h.pane)
            .expect("pane")
            .lx
            .btw
            .active_thread()
            .expect("btw thread")
            .chat
            .summary_is_expanded("btw-m1", "bc1")
    );
    let btw_col_buf = h.render();
    assert!(find_row(&btw_col_buf, inner, &btw_sum).is_some());
    assert!(find_row(&btw_col_buf, inner, "■ Run command").is_none());
}

#[test]
fn v06_ctrl_o_keeps_existing_behavior_without_toggling_summary() {
    let mut h = Harness::new(vec![
        read_step(0, "c-read"),
        edit_step_with_diff(1, "c-edit"),
    ]);

    let inner = h.screen();
    let before = h.render();
    assert!(find_row(&before, inner, "» Read 1 file").is_some());
    assert!(find_row(&before, inner, "■ Edit").is_some());

    h.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(!h.chat().summary_is_expanded("m1", "c-read"));
    assert!(h.chat().detail_is_expanded("m1", "c-edit"));

    let after = h.render();
    assert!(find_row(&after, inner, "» Read 1 file").is_some());
    assert!(find_row(&after, inner, "new_value();").is_some());
}

#[test]
fn v07_db_record_resume_replay_matches_live_collapse_and_preserves_edit() {
    let db_msg = ChatMessage {
        external_id: "m-db".into(),
        sequence: 1,
        turn_index: 0,
        kind: "chat".into(),
        user_shell: None,
        subagent_reports: None,
        role: "assistant".into(),
        status: "complete".into(),
        model_provider: None,
        model_id: None,
        variant: None,
        stop_reason: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 0,
        completed_at_ms: Some(2_000),
        parts: vec![
            db_part(0, "reasoning", "investigating module", 1_000, 1_450),
            db_part(6, "text", "Updated src/lib.rs cleanly.", 1_900, 2_000),
        ],
        tools: vec![
            db_tool(
                1,
                "c1",
                "read",
                r#"{"path":"src/lib.rs","offset":1,"limit":20}"#,
                r#"{"tool":"read","path":"src/lib.rs","kind":"file","content":"fn a() {}","start_line":1,"end_line":20,"next_offset":null,"truncated":false,"total_lines":20}"#,
            ),
            db_tool(
                2,
                "c2",
                "search",
                r#"{"pattern":"old_value","path":"src"}"#,
                r#"{"tool":"search","matches":[{"path":"src/lib.rs","line":1,"text":"old_value();","line_truncated":false}],"truncated":false,"files_scanned":1}"#,
            ),
            db_tool(
                3,
                "c3",
                "exec_command",
                r#"{"cmd":"cargo test"}"#,
                r#"{"tool":"exec_command","session_id":7,"command":"cargo test","cwd":"/w","tty":false,"process_state":"exited","exit_code":0,"output":"ok\n","output_start":0,"output_end":3,"dropped_bytes":0,"truncated":false,"wrote_input":false,"terminate":false}"#,
            ),
            db_tool(
                4,
                "c4",
                "mcp__codegraph__codegraph_explore",
                r#"{"query":"view_message_of"}"#,
                r#"{"kind":"mcp","server":"codegraph","tool":"codegraph_explore","text":"found"}"#,
            ),
            db_tool(
                5,
                "c5",
                "edit",
                r#"{"patch":"*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n*** End Patch"}"#,
                r#"{"tool":"edit","changes":[{"path":"src/lib.rs","added":1,"removed":1,"kind":"updated"}],"partial":false}"#,
            ),
        ],
        attachments: Vec::new(),
        turn_stats: Default::default(),
        turn_context: None,
    };

    let replayed = view_message_of(&db_msg, &ModelsSnapshot::default());
    let mut h = Harness::new(Vec::new());
    h.state
        .pane_mut_anywhere(h.pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(replayed);

    let inner = h.screen();
    let buf = h.render();
    let body = "Thought for 450ms, read 1 file, searched for 1 pattern, called codegraph, ran 1 shell command";
    let expected = format!("» {body}");
    let (sum_col, sum_row) = find_text_pos(&buf, inner, &expected).expect("replayed summary");
    assert!(buf[(sum_col, sum_row)].modifier.contains(Modifier::DIM));
    let edit_row = find_row(&buf, inner, "■ Edit").expect("edit remains expanded below summary");
    let text_row =
        find_row(&buf, inner, "● Updated src/lib.rs cleanly.").expect("final text visible");
    assert!(sum_row < edit_row && edit_row < text_row);

    h.click(sum_col + 1, sum_row);
    let exp_buf = h.render();
    assert!(find_row(&exp_buf, inner, &format!("« {body}")).is_some());
    assert!(find_row(&exp_buf, inner, "● Thought · 450ms").is_some());
    assert!(find_row(&exp_buf, inner, "■ Read").is_some());
    assert!(find_row(&exp_buf, inner, "■ Search").is_some());
    assert!(find_row(&exp_buf, inner, "■ Run command").is_some());
    assert!(find_row(&exp_buf, inner, "■ MCP").is_some());
    assert!(find_row(&exp_buf, inner, "■ Edit").is_some());
}

#[test]
fn v08_streaming_tense_failure_nonzero_exit_and_trailing_thought_e2e() {
    let mut h = Harness::new(Vec::new());
    h.state
        .pane_mut_anywhere(h.pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(assistant_msg(
            "m1",
            "streaming",
            vec![
                reasoning_step(0, "checking", Some(1_000), None),
                cmd_step(1, "c1", ToolStatus::Running, None, ""),
            ],
        ));

    let inner = h.screen();
    let streaming_buf = h.render();
    assert!(
        find_row(
            &streaming_buf,
            inner,
            "» Thinking, running 1 shell command…"
        )
        .is_some()
    );

    h.state
        .pane_mut_anywhere(h.pane)
        .expect("pane")
        .lx
        .chat
        .messages[0] = assistant_msg(
        "m1",
        "complete",
        vec![
            reasoning_step(0, "initial check", Some(1_000), Some(5_000)),
            cmd_step(1, "c1", ToolStatus::Failed, Some(1), "boom"),
            cmd_step(2, "c2", ToolStatus::Completed, Some(1), "no matches"),
            reasoning_step(3, "final framing", Some(5_000), Some(5_500)),
            text_step(4, "Here are the findings."),
        ],
    );

    let done_buf = h.render();
    let expected = "» Thought for 4.0s, ran 2 shell commands · 1 failed";
    let sum_row = find_row(&done_buf, inner, expected).expect("settled summary with 1 failed");
    let (fail_col, _) = find_text_pos(&done_buf, inner, "1 failed").expect("1 failed token");
    assert_eq!(
        done_buf[(fail_col, sum_row)].fg,
        ui::style::agent_fail().fg.expect("fail color")
    );
    assert!(find_row(&done_buf, inner, "2 failed").is_none());

    let trailing_row =
        find_row(&done_buf, inner, "● Thought · 500ms").expect("trailing thought stays outside");
    let text_row = find_row(&done_buf, inner, "● Here are the findings.").expect("final text");
    assert!(sum_row < trailing_row && trailing_row < text_row);
}

#[test]
fn v09_narrow_viewport_and_wide_cjk_mcp_server_truncate_and_click_cleanly() {
    let mut h = Harness::with_screen(
        Rect::new(0, 0, 28, 16),
        vec![
            mcp_step(0, "c1", "mcp__cjk__explore", "代码知识图谱服务"),
            cmd_step(1, "c2", ToolStatus::Completed, Some(0), "ok"),
        ],
    );

    let inner = h.screen();
    let buf = h.render();
    let (sum_col, sum_row) = find_text_pos(&buf, inner, "» Called ").expect("truncated summary");
    let (line_text, _) = row_text_with_cols(&buf, inner, sum_row);
    assert!(line_text.trim().ends_with('…'));
    assert!(line_text.width() <= usize::from(inner.width));
    let matching_rows: Vec<String> = area_lines(&buf, inner)
        .into_iter()
        .filter(|l| l.contains("代码") || l.contains("Called") || l.contains("shell"))
        .collect();
    assert_eq!(
        matching_rows.len(),
        1,
        "must stay on a single line without wrapping"
    );

    h.click(sum_col + 2, sum_row);
    assert!(h.chat().summary_is_expanded("m1", "c1"));
    let exp_buf = h.render();
    assert!(find_row(&exp_buf, inner, "« Called ").is_some());
    assert!(find_row(&exp_buf, inner, "■ MCP").is_some());
}
