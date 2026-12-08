use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::{HybridToolDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::chat::agent::WaitMode;
use crate::chat::hybrid::{ExternalAgentItemView, HYBRID_TOOL_NAME};
use crate::ui::main_content::lx::history::paint::GroupSlot;
use crate::ui::main_content::lx::history::tool::{
    Folds, card_regions_with_group, draw_animated, group, has_expandable_content_with_group,
    rows_with_group,
};
use crate::ui::{style, text};

fn empty_view(action: &str) -> HybridToolDetailView {
    HybridToolDetailView {
        action: action.into(),
        provider: None,
        agent_id: None,
        title: None,
        message: None,
        cwd: None,
        model: None,
        status: None,
        live_activity: None,
        targets: Vec::new(),
        all: false,
        mode: WaitMode::All,
        timeout_ms: None,
        timed_out: false,
        agents: Vec::new(),
        report: None,
        error: None,
    }
}

fn hybrid_call(
    status: ToolStatus,
    view: Option<HybridToolDetailView>,
    arguments_json: &str,
) -> ToolCallView {
    ToolCallView {
        call_id: "call-hybrid".into(),
        name: HYBRID_TOOL_NAME.into(),
        position: 0,
        arguments_json: arguments_json.into(),
        status,
        summary: None,
        error: None,
        result_json: None,
        detail: view.map(|v| Box::new(ToolDetailView::Hybrid(v))),
        model_output: None,
    }
}

fn agent_item(
    id: &str,
    provider: &str,
    status: &str,
    report: Option<&str>,
) -> ExternalAgentItemView {
    ExternalAgentItemView {
        agent_id: id.into(),
        provider: provider.into(),
        title: format!("Task for {id}"),
        status: status.into(),
        acp_session_id: Some(format!("ses_{id}")),
        cwd: "/tmp/repo".into(),
        model: None,
        live_activity: Some("Thinking...".into()),
        report: report.map(str::to_string),
        error: None,
        stopped_by_user: false,
    }
}

fn render_card(
    call: &ToolCallView,
    width: u16,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) -> (String, Grid) {
    let folds = Folds {
        body: expanded,
        output: false,
    };
    let total = rows_with_group(call, width, folds, false);
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw_animated(
        &mut grid,
        rect,
        0,
        &mut row_index,
        call,
        loading_frame,
        folds,
        animating,
    );
    assert_eq!(row_index, total, "drawn rows must match rows_with_group");
    (grid_text(&grid, rect), grid)
}

fn render_group(calls: &[&ToolCallView], width: u16) -> (String, Grid) {
    let mut total = 1usize;
    for (idx, call) in calls.iter().enumerate() {
        let slot = GroupSlot {
            index: idx,
            count: calls.len(),
        };
        total += group::body_rows(call, width, Folds::default(), slot);
    }
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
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
    assert_eq!(row_index, total);
    (grid_text(&grid, rect), grid)
}

fn grid_text(grid: &Grid, rect: Rect) -> String {
    let mut lines = Vec::new();
    for y in rect.y..rect.bottom() {
        let mut line = String::new();
        for x in rect.x..rect.right() {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                line.push(glyph.ch);
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[test]
fn verb_for_call_maps_all_actions_and_fallback() {
    let cases = [
        ("spawn", text::VERB_TOOL_HYBRID_SPAWN),
        ("send", text::VERB_TOOL_HYBRID_SEND),
        ("wait", text::VERB_TOOL_HYBRID_WAIT),
        ("interrupt", text::VERB_TOOL_HYBRID_INTERRUPT),
        ("resume", text::VERB_TOOL_HYBRID_RESUME),
        ("set_model", text::VERB_TOOL_HYBRID_SET_MODEL),
        ("close", text::VERB_TOOL_HYBRID_CLOSE),
        ("list", text::VERB_TOOL_HYBRID_LIST),
        ("unknown", text::VERB_TOOL_HYBRID_GENERIC),
    ];
    for (action, expected) in cases {
        let call = hybrid_call(ToolStatus::Completed, Some(empty_view(action)), "{}");
        assert_eq!(verb_for_call(&call), expected, "detail action={action}");

        let fallback_json = format!(r#"{{"action":"{action}"}}"#);
        let call_no_detail = hybrid_call(ToolStatus::Running, None, &fallback_json);
        assert_eq!(
            verb_for_call(&call_no_detail),
            expected,
            "fallback action={action}"
        );
    }

    let invalid = hybrid_call(ToolStatus::Running, None, "{broken");
    assert_eq!(verb_for_call(&invalid), text::VERB_TOOL_HYBRID_GENERIC);
}

#[test]
fn header_and_body_align_with_subagent_cards() {
    let mut spawn = empty_view("spawn");
    spawn.agent_id = Some("ext-18eb3e18a88511e8-bb4".into());
    spawn.provider = Some("opencode".into());
    spawn.title = Some("Fix\nauth\tbug".into());
    spawn.model = Some("opencode-go/hungerg-free".into());
    spawn.status = Some("running".into());
    spawn.live_activity = Some("Thinking...".into());
    let call = hybrid_call(ToolStatus::Completed, Some(spawn), "{}");
    let (rendered, grid) = render_card(&call, 80, text::agent::STEP_BREATH_TICKS, false, true);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "collapsed spawn has header + 1 target line:\n{rendered}"
    );
    assert_eq!(
        lines[0].trim_end(),
        "■ Spawn external",
        "spawn header must stay clean with no post-hoc status: {:?}",
        lines[0]
    );
    // Completed spawn stays solid green regardless of background child status.
    assert_eq!(grid.cell(0, 0).ch, text::agent::STEP_MARK_FILLED);
    assert_eq!(grid.cell(0, 0).style, style::chat_step_mark_done());
    assert_eq!(grid.cell(2, 0).style, style::chat_tool_verb());
    assert!(
        lines[1].contains("└─ [opencode] Fix auth bug (opencode-go/hungerg-free)"),
        "spawn target line must use external badge + parenthesized model: {:?}",
        lines[1]
    );
    assert!(
        !rendered.contains("ext-18eb3e18"),
        "must not leak raw ext ID: {rendered}"
    );
    assert!(
        !rendered.contains("Thinking"),
        "must not show live internal activity: {rendered}"
    );

    // Wait header uses wait_condition and never breathes; target rows have NO inner ■ squares.
    let mut wait_targets = empty_view("wait");
    wait_targets.targets = vec!["ext_01".into(), "ext_02".into()];
    wait_targets.agents = vec![
        agent_item("ext_01", "opencode", "idle", None),
        agent_item("ext_02", "opencode", "running", None),
    ];
    let wait_call = hybrid_call(ToolStatus::Running, Some(wait_targets), "{}");
    let (w0, _) = render_card(&wait_call, 80, 0, false, true);
    let (w1, _) = render_card(&wait_call, 80, text::agent::STEP_BREATH_TICKS, false, true);
    assert!(w0.starts_with(text::agent::STEP_MARK_FILLED), "{w0}");
    assert!(
        w1.starts_with(text::agent::STEP_MARK_FILLED),
        "wait header must not breathe: {w1}"
    );
    assert!(
        w0.lines()
            .next()
            .unwrap_or("")
            .contains("Wait external · 2 targets · all · until done"),
        "{w0}"
    );
    assert!(
        w0.contains("  ├─ [opencode] Task for ext_01 (idle)"),
        "{w0}"
    );
    assert!(
        w0.contains("  └─ [opencode] Task for ext_02 (running)"),
        "{w0}"
    );
    assert_eq!(
        w0.matches(text::agent::STEP_MARK_FILLED).count(),
        1,
        "wait body must have NO inner ■:\n{w0}"
    );
    assert!(
        !w0.contains("Thinking"),
        "wait must not show live activity: {w0}"
    );

    // Wait all + timed out
    let mut wait_all = empty_view("wait");
    wait_all.all = true;
    wait_all.timed_out = true;
    let (rendered, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(wait_all), "{}"),
        80,
        0,
        false,
        false,
    );
    assert!(
        rendered
            .lines()
            .next()
            .unwrap_or("")
            .contains("Wait external · all · until done · timed out"),
        "{rendered}"
    );
    assert!(rendered.contains("└─ All external agents"), "{rendered}");
    assert_eq!(
        rendered.matches(text::agent::STEP_MARK_FILLED).count(),
        1,
        "{rendered}"
    );

    // List renders clean header (no status) and badge target rows with explicit (status).
    let mut list = empty_view("list");
    list.agents = vec![
        agent_item("ext_01", "opencode", "idle", None),
        agent_item("ext_02", "opencode", "failed", None),
    ];
    let (rendered, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(list), "{}"),
        80,
        0,
        false,
        false,
    );
    assert_eq!(
        rendered.lines().next().unwrap_or("").trim_end(),
        "■ List external"
    );
    assert!(
        rendered.contains("  ├─ [opencode] Task for ext_01 (idle)"),
        "{rendered}"
    );
    assert!(
        rendered.contains("  └─ [opencode] Task for ext_02 (failed)"),
        "{rendered}"
    );
    assert_eq!(
        rendered.matches(text::agent::STEP_MARK_FILLED).count(),
        1,
        "list body must have NO inner ■:\n{rendered}"
    );
}

#[test]
fn spawn_completed_freezes_green_header_despite_external_status() {
    for external_status in ["interrupted", "cancelled", "stopped", "failed", "running"] {
        let mut spawn = empty_view("spawn");
        spawn.agent_id = Some("ext_01".into());
        spawn.provider = Some("opencode".into());
        spawn.title = Some("Survey lx-tui".into());
        spawn.model = Some("opencode-go/hungerg-free".into());
        spawn.status = Some(external_status.into());
        spawn.error = Some("post-hoc child failure".into());
        let call = hybrid_call(ToolStatus::Completed, Some(spawn), "{}");
        let (rendered, grid) = render_card(&call, 80, 0, false, false);
        assert_eq!(
            rendered.lines().next().unwrap_or("").trim_end(),
            "■ Spawn external",
            "status={external_status} must not leak into header:\n{rendered}"
        );
        assert_eq!(grid.cell(0, 0).style, style::chat_step_mark_done());
        assert_eq!(grid.cell(2, 0).style, style::chat_tool_verb());
        assert!(
            !rendered.contains("post-hoc child failure"),
            "completed spawn must not render post-hoc error:\n{rendered}"
        );
    }
}

#[test]
fn wait_timeout_ms_shows_duration_instead_of_until_done() {
    let mut wait = empty_view("wait");
    wait.targets = vec!["ext_01".into(), "ext_02".into()];
    wait.timeout_ms = Some(8_000);
    wait.agents = vec![
        agent_item("ext_01", "opencode", "idle", None),
        agent_item("ext_02", "codex", "running", None),
    ];
    wait.agents[0].stopped_by_user = true;
    let (rendered, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(wait), "{}"),
        90,
        0,
        false,
        false,
    );
    let header = rendered.lines().next().unwrap_or("");
    assert!(
        header.contains("2 targets · all · 8s · stopped"),
        "{rendered}"
    );
    assert!(!header.contains("until done"), "{rendered}");
    assert!(
        rendered.contains("[opencode] Task for ext_01 (idle, stopped)"),
        "{rendered}"
    );
}

#[test]
fn control_actions_render_single_line_was_status_set_model_and_send_preview() {
    let mut close = empty_view("close");
    close.agent_id = Some("ext_01".into());
    close.provider = Some("opencode".into());
    close.title = Some("Survey lx-tui".into());
    close.status = Some("running".into());
    let (close_text, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(close), "{}"),
        80,
        0,
        false,
        false,
    );
    assert_eq!(close_text.lines().count(), 2, "{close_text}");
    assert_eq!(
        close_text.lines().next().unwrap_or("").trim_end(),
        "■ Close external"
    );
    assert!(
        close_text.contains("└─ [opencode] Survey lx-tui (was running)"),
        "{close_text}"
    );

    let mut interrupt = empty_view("interrupt");
    interrupt.agent_id = Some("ext_01".into());
    interrupt.provider = Some("opencode".into());
    interrupt.title = Some("Survey lx-tui".into());
    interrupt.status = Some("running · 1 paused".into());
    let (int_text, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(interrupt), "{}"),
        80,
        0,
        false,
        false,
    );
    assert!(
        int_text.contains("└─ [opencode] Survey lx-tui (was running, 1 paused)"),
        "{int_text}"
    );

    let mut resume = empty_view("resume");
    resume.agent_id = Some("ext_01".into());
    resume.provider = Some("opencode".into());
    resume.title = Some("Survey lx-tui".into());
    resume.status = Some("running".into());
    let (resume_text, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(resume), "{}"),
        80,
        0,
        false,
        false,
    );
    assert_eq!(
        resume_text.lines().next().unwrap_or("").trim_end(),
        "■ Resume external"
    );
    assert!(
        resume_text.contains("└─ [opencode] Survey lx-tui"),
        "{resume_text}"
    );
    assert!(!resume_text.contains("was "), "{resume_text}");

    let mut set_model = empty_view("set_model");
    set_model.agent_id = Some("ext_01".into());
    set_model.provider = Some("opencode".into());
    set_model.title = Some("Survey lx-tui".into());
    set_model.model = Some("gpt-5-codex".into());
    let (model_text, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(set_model), "{}"),
        80,
        0,
        false,
        false,
    );
    assert_eq!(
        model_text.lines().next().unwrap_or("").trim_end(),
        "■ Set model"
    );
    assert!(
        model_text.contains("└─ [opencode] Survey lx-tui (gpt-5-codex)"),
        "{model_text}"
    );

    let mut send = empty_view("send");
    send.agent_id = Some("ext_01".into());
    send.provider = Some("opencode".into());
    send.title = Some("Survey lx-tui".into());
    send.message = Some("Check auth flow\nAnd cover edge cases".into());
    let send_call = hybrid_call(ToolStatus::Completed, Some(send.clone()), "{}");
    assert!(has_expandable_content_with_group(&send_call, 80, false));
    let (send_collapsed, _) = render_card(&send_call, 80, 0, false, false);
    assert_eq!(
        send_collapsed.lines().next().unwrap_or("").trim_end(),
        "■ Send external"
    );
    assert!(
        send_collapsed.contains("├─ [opencode] Survey lx-tui"),
        "{send_collapsed}"
    );
    assert!(
        send_collapsed.contains("└─ \"Check auth flow And cover edge cases\""),
        "{send_collapsed}"
    );
    let (send_layout, _, _) = layout_with_group(&send_call, &send, 80, false, false, false);
    assert_eq!(send_layout.rows[1].segments[0].style, style::muted());
    assert_eq!(
        external_agent_links_with_group(&send_call, &send, 80, false),
        vec![(1, "ext_01".into())]
    );
    let (send_expanded, _) = render_card(&send_call, 80, 0, true, false);
    assert!(
        send_expanded.contains("And cover edge cases"),
        "{send_expanded}"
    );
    assert_eq!(send_expanded.lines().count(), 4, "{send_expanded}");
}

#[test]
fn report_hidden_when_collapsed_and_dimmed_markdown_when_expanded() {
    let mut view = empty_view("send");
    view.agent_id = Some("ext_01".into());
    view.provider = Some("opencode".into());
    view.title = Some("Audit".into());
    view.status = Some("idle".into());
    view.report = Some("Line 1 with `token_one`\nLine 2\nLine 3".into());
    let call = hybrid_call(ToolStatus::Completed, Some(view.clone()), "{}");

    assert!(has_expandable_content_with_group(&call, 80, false));

    let (collapsed, _) = render_card(&call, 80, 0, false, false);
    assert!(!collapsed.contains("Report:"), "{collapsed}");
    assert!(!collapsed.contains("Line 1"), "{collapsed}");

    let (expanded, _) = render_card(&call, 80, 0, true, false);
    let e_lines: Vec<&str> = expanded.lines().collect();
    assert!(
        e_lines[1].starts_with(text::agent::TREE_BRANCH),
        "{expanded}"
    );
    assert!(e_lines[2].starts_with(text::agent::TREE_LEAF), "{expanded}");
    assert!(e_lines[2].contains("Report:"), "{expanded}");
    for (idx, line) in e_lines.iter().enumerate().skip(3) {
        assert!(
            line.starts_with(text::agent::TREE_PAD),
            "expanded └─ continuation line {idx} must use equal-width spaces with NO │: {expanded}"
        );
    }
    assert!(expanded.contains("Line 3"), "{expanded}");

    // Verify dimmed markdown styles in expanded state.
    let (e_layout, _, _) = layout_with_group(&call, &view, 80, true, false, false);
    let e_code = e_layout.rows[2]
        .segments
        .iter()
        .find(|s| s.text == "token_one")
        .expect("expanded inline code");
    assert_eq!(
        e_code.style,
        style::md_read_inline_code().patch(style::muted())
    );
}

#[test]
fn wait_multi_report_branch_continuations_keep_bar_and_empty_list_placeholder() {
    let mut wait = empty_view("wait");
    wait.targets = vec!["ext_01".into(), "ext_02".into()];
    wait.agents = vec![
        agent_item(
            "ext_01",
            "opencode",
            "completed",
            Some("First report line 1\nFirst report line 2"),
        ),
        agent_item(
            "ext_02",
            "opencode",
            "completed",
            Some("Second report line 1\nSecond report line 2"),
        ),
    ];
    let call = hybrid_call(ToolStatus::Completed, Some(wait), "{}");

    let (wide, _) = render_card(&call, 80, 0, true, false);
    assert!(
        wide.contains("  ├─ [opencode] Task for ext_01 (completed)"),
        "{wide}"
    );
    assert!(
        wide.contains("  ├─ [opencode] Task for ext_02 (completed)"),
        "{wide}"
    );
    assert!(
        wide.contains("  │  First report line 1"),
        "├─ report continuations keep │:\n{wide}"
    );
    assert!(
        wide.contains("     Second report line 1"),
        "└─ report continuations have NO │:\n{wide}"
    );

    let list_empty = hybrid_call(ToolStatus::Completed, Some(empty_view("list")), "{}");
    let (list_empty_text, _) = render_card(&list_empty, 80, 0, false, false);
    assert!(
        list_empty_text.contains(text::LX_TASK_EXTERNAL_EMPTY),
        "{list_empty_text}"
    );
}

#[test]
fn error_state_renders_single_line_error_standalone_and_in_group() {
    let mut spawn_err = empty_view("spawn");
    spawn_err.provider = Some("opencode".into());
    spawn_err.title = Some("Audit".into());
    let mut call = hybrid_call(ToolStatus::Failed, Some(spawn_err), "{}");
    call.call_id = "call-fail".into();
    call.error = Some("external_agent_not_installed: opencode missing".into());

    let (rendered, grid) = render_card(&call, 80, 0, false, false);
    assert_eq!(rendered.lines().count(), 2, "{rendered}");
    assert_eq!(
        rendered.lines().next().unwrap_or("").trim_end(),
        "■ Spawn external · failed"
    );
    assert!(
        rendered.contains("└─ [opencode] — external_agent_not_installed: opencode missing"),
        "{rendered}"
    );
    assert_eq!(grid.cell(0, 0).style, style::agent_fail());
    assert_eq!(grid.cell(2, 1).style.fg, style::chat_notice_connector().fg);

    let mut ok_view = empty_view("spawn");
    ok_view.provider = Some("opencode".into());
    ok_view.title = Some("Ok".into());
    ok_view.agent_id = Some("ext_ok".into());
    let ok_call = hybrid_call(ToolStatus::Completed, Some(ok_view), "{}");
    let (grouped, g_grid) = render_group(&[&ok_call, &call], 80);
    assert_eq!(grouped.lines().count(), 3, "{grouped}");
    assert_eq!(g_grid.cell(0, 0).style, style::chat_step_mark_done());
    assert_eq!(g_grid.cell(2, 0).style, style::chat_tool_verb());
    assert_eq!(
        g_grid.cell(2, 2).style.fg,
        style::chat_notice_connector().fg
    );
    assert_eq!(g_grid.cell(5, 2).style.fg, style::agent_fail().fg);
}

#[test]
fn cancelled_hybrid_call_renders_muted_header() {
    let mut close = empty_view("close");
    close.agent_id = Some("ext_01".into());
    close.provider = Some("opencode".into());
    close.title = Some("Audit".into());
    let call = hybrid_call(ToolStatus::Cancelled, Some(close), "{}");
    let (rendered, grid) = render_card(&call, 80, 0, false, false);
    assert_eq!(
        rendered.lines().next().unwrap_or("").trim_end(),
        "■ Close external · cancelled"
    );
    assert_eq!(grid.cell(0, 0).style, style::muted());
    assert_eq!(grid.cell(2, 0).style, style::muted());
}

#[test]
fn rows_expandable_and_card_regions_consistency_standalone_and_grouped() {
    let mut view = empty_view("spawn");
    view.provider = Some("opencode".into());
    view.title = Some("Analyze".into());
    view.status = Some("completed".into());
    view.report = Some("Line 1\nLine 2\nLine 3\nLine 4".into());
    let call = hybrid_call(ToolStatus::Completed, Some(view), "{}");

    for width in [8u16, 20, 40, 80] {
        for expanded in [false, true] {
            let folds = Folds {
                body: expanded,
                output: false,
            };
            let expected = rows_with_group(&call, width, folds, false);
            let expandable = has_expandable_content_with_group(&call, width, false);
            let regions = card_regions_with_group(&call, width, folds, expected, false, false);
            if expandable {
                assert_eq!(regions.len(), 1, "width={width}");
                assert_eq!(regions[0].card.rows, expected);
                assert!(regions[0].clickable);
                if let crate::ui::main_content::lx::history::CardCols::Text(cols) = &regions[0].cols
                {
                    assert_eq!(cols.len(), expected);
                } else {
                    panic!("expected Text card cols");
                }
            } else {
                assert!(regions.is_empty());
            }
            let (painted, _) = render_card(&call, width, 0, expanded, false);
            for line in painted.lines() {
                assert!(
                    line.width() <= usize::from(width),
                    "width={width} overflow: {line:?}"
                );
            }

            for last in [false, true] {
                let slot = GroupSlot {
                    index: usize::from(last),
                    count: 2,
                };
                let body_expected = group::body_rows(&call, width, folds, slot);
                let rect = Rect::new(
                    0,
                    0,
                    width,
                    u16::try_from(body_expected.max(1)).unwrap_or(u16::MAX),
                );
                let mut grid = Grid::new(rect);
                let mut row_index = 0usize;
                group::draw_body_animated(
                    &mut grid,
                    rect,
                    0,
                    &mut row_index,
                    &call,
                    slot,
                    0,
                    folds,
                    false,
                );
                assert_eq!(row_index, body_expected, "width={width} last={last}");

                let click_rows = group::body_tree_rows(&call, width, folds);
                let regions = group::body_card_regions(
                    &call,
                    width,
                    folds,
                    click_rows.saturating_add(1),
                    last,
                );
                if has_expandable_content_with_group(&call, width, true) {
                    assert_eq!(regions.len(), 1);
                    assert_eq!(regions[0].card.rows, click_rows);
                } else {
                    assert!(regions.is_empty());
                }
            }
        }
    }

    // Spawn without report has no expandable body.
    let mut plain_view = empty_view("spawn");
    plain_view.agent_id = Some("ext_01".into());
    plain_view.provider = Some("opencode".into());
    plain_view.status = Some("running".into());
    let plain_call = hybrid_call(ToolStatus::Completed, Some(plain_view), "{}");
    assert!(!has_expandable_content_with_group(&plain_call, 80, false));
    assert!(card_regions_with_group(&plain_call, 80, Folds::default(), 2, false, false).is_empty());
}

#[test]
fn spawn_card_shows_clean_provider_title_model_and_registers_agent_link() {
    let mut view = empty_view("spawn");
    view.agent_id = Some("ext_01".into());
    view.provider = Some("opencode".into());
    view.model = Some("provider/model-a".into());
    view.status = Some("running".into());
    view.title = Some("inspect auth".into());
    let call = hybrid_call(ToolStatus::Completed, Some(view.clone()), "{}");
    let (text, _) = render_card(&call, 80, 0, false, false);
    assert_eq!(
        text.lines().next().unwrap_or("").trim_end(),
        "■ Spawn external"
    );
    assert!(
        text.contains("└─ [opencode] inspect auth (provider/model-a)"),
        "{text}"
    );
    let (h_layout, _, _) = layout_with_group(&call, &view, 80, false, false, false);
    assert_eq!(h_layout.rows[0].segments[0].style, style::md_read_body());
    let links = super::external_agent_links_with_group(&call, &view, 80, false);
    assert_eq!(links, vec![(1, "ext_01".to_string())]);
}
