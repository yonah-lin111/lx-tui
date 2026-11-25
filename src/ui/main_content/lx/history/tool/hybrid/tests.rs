use ratatui::layout::Rect;

use super::*;
use crate::app::state::{HybridToolDetailView, ToolCallView, ToolDetailView, ToolStatus};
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
        cwd: None,
        model: None,
        status: None,
        live_activity: None,
        targets: Vec::new(),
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
        live_activity: None,
        report: report.map(str::to_string),
        error: None,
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
fn verb_for_call_maps_all_seven_actions_and_fallback() {
    let cases = [
        ("spawn", text::VERB_TOOL_HYBRID_SPAWN),
        ("send", text::VERB_TOOL_HYBRID_SEND),
        ("wait", text::VERB_TOOL_HYBRID_WAIT),
        ("interrupt", text::VERB_TOOL_HYBRID_INTERRUPT),
        ("resume", text::VERB_TOOL_HYBRID_RESUME),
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
fn header_param_formats_single_line_for_all_actions() {
    let mut spawn = empty_view("spawn");
    spawn.provider = Some("opencode".into());
    spawn.title = Some("Fix\nauth\tbug".into());
    let call = hybrid_call(ToolStatus::Completed, Some(spawn), "{}");
    let (rendered, _) = render_card(&call, 80, 0, false, false);
    let header = rendered.lines().next().unwrap_or("");
    assert!(
        header.contains("Spawn external · opencode · Fix auth bug"),
        "{header:?}"
    );

    for (action, verb) in [
        ("send", text::VERB_TOOL_HYBRID_SEND),
        ("interrupt", text::VERB_TOOL_HYBRID_INTERRUPT),
        ("resume", text::VERB_TOOL_HYBRID_RESUME),
        ("close", text::VERB_TOOL_HYBRID_CLOSE),
    ] {
        let mut view = empty_view(action);
        view.agent_id = Some("ext_01".into());
        let call = hybrid_call(ToolStatus::Completed, Some(view), "{}");
        let (rendered, _) = render_card(&call, 80, 0, false, false);
        let header = rendered.lines().next().unwrap_or("");
        assert!(header.contains(&format!("{verb} · ext_01")), "{header:?}");
    }

    let mut wait_targets = empty_view("wait");
    wait_targets.targets = vec!["ext_01".into(), "ext_02".into()];
    let (rendered, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(wait_targets), "{}"),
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
            .contains("Wait external · ext_01, ext_02")
    );

    let mut wait_all = empty_view("wait");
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
            .contains("Wait external · all · timed out")
    );

    let mut list = empty_view("list");
    list.agents = vec![
        agent_item("ext_01", "opencode", "idle", None),
        agent_item("ext_02", "opencode", "running", None),
    ];
    let (rendered, _) = render_card(
        &hybrid_call(ToolStatus::Completed, Some(list), "{}"),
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
            .contains("List external · 2 agents")
    );
}

#[test]
fn running_breathing_square_vs_terminal_filled_square_and_live_activity() {
    let mut running_view = empty_view("spawn");
    running_view.provider = Some("opencode".into());
    running_view.title = Some("Audit auth".into());
    running_view.status = Some("running".into());
    running_view.live_activity = Some("Edit src/auth.rs".into());
    let running_call = hybrid_call(ToolStatus::Completed, Some(running_view.clone()), "{}");

    // Frame 0 -> filled square, frame STEP_BREATH_TICKS -> hollow square when animating = true.
    let (f0, _) = render_card(&running_call, 80, 0, false, true);
    let (f1, _) = render_card(
        &running_call,
        80,
        text::agent::STEP_BREATH_TICKS,
        false,
        true,
    );
    assert!(f0.starts_with(text::agent::STEP_MARK_FILLED), "{f0:?}");
    assert!(f1.starts_with(text::agent::STEP_MARK_HOLLOW), "{f1:?}");
    assert!(f0.contains("  └─ Edit src/auth.rs"), "{f0:?}");

    // When animating = false, running mark stays filled.
    let (stopped_anim, _) = render_card(
        &running_call,
        80,
        text::agent::STEP_BREATH_TICKS,
        false,
        false,
    );
    assert!(
        stopped_anim.starts_with(text::agent::STEP_MARK_FILLED),
        "{stopped_anim:?}"
    );

    // Direct ToolStatus::Running also breathes and falls back to status when live_activity is None.
    let mut wait_running = empty_view("wait");
    wait_running.targets = vec!["ext_01".into()];
    let wait_call = hybrid_call(ToolStatus::Running, Some(wait_running), "{}");
    let (w0, _) = render_card(&wait_call, 80, 0, false, true);
    let (w1, _) = render_card(&wait_call, 80, text::agent::STEP_BREATH_TICKS, false, true);
    assert!(w0.starts_with(text::agent::STEP_MARK_FILLED), "{w0:?}");
    assert!(w1.starts_with(text::agent::STEP_MARK_HOLLOW), "{w1:?}");
    assert!(w0.contains("  └─ running"), "{w0:?}");

    // Terminal state is always filled square across all loading frames.
    for term_status in ["completed", "idle", "failed", "interrupted", "cancelled"] {
        let mut done_view = running_view.clone();
        done_view.status = Some(term_status.into());
        done_view.live_activity = None;
        let done_call = hybrid_call(ToolStatus::Completed, Some(done_view), "{}");
        let (d0, _) = render_card(&done_call, 80, 0, false, true);
        let (d1, _) = render_card(&done_call, 80, text::agent::STEP_BREATH_TICKS, false, true);
        assert!(
            d0.starts_with(text::agent::STEP_MARK_FILLED),
            "{term_status}: {d0:?}"
        );
        assert!(
            d1.starts_with(text::agent::STEP_MARK_FILLED),
            "{term_status}: {d1:?}"
        );
    }
}

#[test]
fn report_collapse_expand_uses_dimmed_markdown_and_leaf_spaces_without_bar() {
    let mut view = empty_view("send");
    view.agent_id = Some("ext_01".into());
    view.status = Some("idle".into());
    view.report = Some("Line 1 with `token_one`\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6".into());
    let call = hybrid_call(ToolStatus::Completed, Some(view.clone()), "{}");

    assert!(has_expandable_content_with_group(&call, 80, false));

    let (collapsed, collapsed_grid) = render_card(&call, 80, 0, false, false);
    let c_lines: Vec<&str> = collapsed.lines().collect();
    assert!(
        c_lines[2].starts_with(text::agent::TREE_LEAF),
        "{collapsed}"
    );
    assert!(
        c_lines[3].starts_with(text::agent::TREE_PAD),
        "leaf continuation must have NO │: {collapsed}"
    );
    assert!(c_lines[4].starts_with(text::agent::TREE_PAD), "{collapsed}");
    assert!(c_lines[5].starts_with(text::agent::TREE_PAD), "{collapsed}");
    assert!(c_lines[5].contains("… 3 more lines"), "{collapsed}");
    assert!(!collapsed.contains("Line 4"), "{collapsed}");
    assert!(
        !c_lines[3..].iter().any(|l| l.contains('│')),
        "no │ under └─: {collapsed}"
    );

    // Verify dimmed markdown styles in collapsed state.
    let c_layout = layout_with_group(&call, &view, 80, false, false, false);
    let plain = c_layout.rows[1]
        .segments
        .iter()
        .find(|s| s.text.contains("Line 1"))
        .expect("plain segment");
    assert_eq!(plain.style, style::muted());
    let code = c_layout.rows[1]
        .segments
        .iter()
        .find(|s| s.text == "token_one")
        .expect("inline code segment");
    assert_eq!(
        code.style,
        style::md_read_inline_code().patch(style::muted())
    );
    let _ = collapsed_grid;

    let (expanded, _) = render_card(&call, 80, 0, true, false);
    let e_lines: Vec<&str> = expanded.lines().collect();
    assert!(e_lines[2].starts_with(text::agent::TREE_LEAF), "{expanded}");
    for (idx, line) in e_lines.iter().enumerate().skip(3) {
        assert!(
            line.starts_with(text::agent::TREE_PAD),
            "expanded └─ continuation line {idx} must use equal-width spaces with NO │: {expanded}"
        );
    }
    assert!(expanded.contains("Line 6"), "{expanded}");
    assert!(!expanded.contains("more lines"), "{expanded}");

    // Verify dimmed markdown styles in expanded state as well.
    let e_layout = layout_with_group(&call, &view, 80, true, false, false);
    let e_code = e_layout.rows[1]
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
fn wait_and_list_render_agent_rows_and_branch_continuations_keep_bar() {
    let mut wait = empty_view("wait");
    wait.targets = vec!["ext_01".into(), "ext_02".into()];
    wait.agents = vec![
        agent_item(
            "ext_01",
            "opencode",
            "completed",
            Some(
                "First report line 1\nFirst report line 2\nFirst report line 3\nFirst report line 4",
            ),
        ),
        agent_item(
            "ext_02",
            "opencode",
            "completed",
            Some("Second report line 1\nSecond report line 2"),
        ),
    ];
    let call = hybrid_call(ToolStatus::Completed, Some(wait.clone()), "{}");

    // Narrow width forces agent rows (├─) to wrap; continuation lines under ├─ must keep │.
    let (narrow, _) = render_card(&call, 22, 0, true, false);
    let narrow_lines: Vec<&str> = narrow.lines().collect();
    let has_bar_continuation = narrow_lines
        .iter()
        .any(|line| line.starts_with(text::agent::TREE_BAR));
    assert!(
        has_bar_continuation,
        "├─ block continuations must keep │:\n{narrow}"
    );

    // Wide expanded multi-report: first report (├─) keeps │ on continuations, last report (└─) uses spaces (no │).
    let (wide, _) = render_card(&call, 80, 0, true, false);
    assert!(
        wide.contains("  ├─ ext_01 [opencode] · completed"),
        "{wide}"
    );
    assert!(
        wide.contains("  ├─ ext_02 [opencode] · completed"),
        "{wide}"
    );
    assert!(wide.contains("  ├─ ext_01:"), "{wide}");
    assert!(
        wide.contains("  │  First report line 1"),
        "├─ report continuations keep │:\n{wide}"
    );
    assert!(wide.contains("  └─ ext_02:"), "{wide}");
    assert!(
        wide.contains("     Second report line 1"),
        "└─ report continuations have NO │:\n{wide}"
    );

    // List with empty agents shows empty state.
    let list_empty = hybrid_call(ToolStatus::Completed, Some(empty_view("list")), "{}");
    let (list_empty_text, _) = render_card(&list_empty, 80, 0, false, false);
    assert!(
        list_empty_text.contains(text::LX_TASK_EXTERNAL_EMPTY),
        "{list_empty_text}"
    );
}

#[test]
fn error_state_renders_error_message_in_error_style() {
    let mut spawn_err = empty_view("spawn");
    spawn_err.provider = Some("opencode".into());
    spawn_err.title = Some("Audit".into());
    let mut call = hybrid_call(ToolStatus::Failed, Some(spawn_err.clone()), "{}");
    call.error = Some("external_agent_not_installed: opencode missing".into());

    let (rendered, _) = render_card(&call, 80, 0, false, false);
    assert!(
        rendered.contains("external_agent_not_installed: opencode missing"),
        "{rendered}"
    );
    let layout = layout_with_group(&call, &spawn_err, 80, false, false, false);
    assert_eq!(layout.rows[0].segments[0].style, style::agent_fail());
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
            // Standalone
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
                    unicode_width::UnicodeWidthStr::width(line) <= usize::from(width),
                    "width={width} overflow: {line:?}"
                );
            }

            // Grouped (non-last and last)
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

                let click_rows = body_expected.saturating_sub(usize::from(!last));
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

    // Non-expandable short report produces no card regions.
    let mut short_view = empty_view("send");
    short_view.agent_id = Some("ext_01".into());
    short_view.status = Some("idle".into());
    short_view.report = Some("One line".into());
    let short_call = hybrid_call(ToolStatus::Completed, Some(short_view), "{}");
    assert!(!has_expandable_content_with_group(&short_call, 80, false));
    assert!(card_regions_with_group(&short_call, 80, Folds::default(), 2, false, false).is_empty());
}

#[test]
fn spawn_card_shows_external_identity_model_and_registers_agent_link() {
    let mut view = empty_view("spawn");
    view.agent_id = Some("ext_01".into());
    view.provider = Some("opencode".into());
    view.model = Some("provider/model-a".into());
    view.status = Some("running".into());
    view.title = Some("inspect auth".into());
    let call = hybrid_call(ToolStatus::Completed, Some(view.clone()), "{}");
    let (text, _) = render_card(&call, 80, 0, false, false);
    assert!(text.contains("■ Spawn external"), "{text}");
    assert!(
        text.contains("ext_01 [opencode] · provider/model-a · running"),
        "{text}"
    );
    let links = super::external_agent_links_with_group(&call, &view, 80, false);
    assert_eq!(links, vec![(1, "ext_01".to_string())]);
}
