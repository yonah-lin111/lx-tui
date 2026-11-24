//! `External` tab rendering, `tab_at`/`row_at` hit-testing, scrolling, and selection tests.

use ratatui::layout::Rect;
use ratatui::style::Color;
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::{ExternalAgentRunView, LxEntry, TaskPage, TaskTab};
use crate::chat::hybrid::{ExternalAgentStatus, ExternalTranscriptItem};
use crate::ui::main_content::lx::{Grid, history, history_hit, selection};
use crate::ui::{style, text};

fn external_run(
    agent_id: &str,
    provider: &str,
    title: &str,
    status: ExternalAgentStatus,
    started_at_ms: i64,
) -> ExternalAgentRunView {
    ExternalAgentRunView {
        agent_id: agent_id.into(),
        provider: provider.into(),
        acp_session_id: format!("acp-{agent_id}"),
        title: title.into(),
        cwd: "/workspace/demo".into(),
        model: None,
        status,
        started_at_ms,
        completed_at_ms: (!status.is_active()).then_some(started_at_ms + 45_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        transcript: Vec::new(),
    }
}

fn draw_detail_lines(width: u16, height: u16, lx: &Lx) -> Vec<String> {
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    super::external::draw_detail(&mut grid, rect, lx);
    (rect.y..rect.bottom())
        .map(|y| (rect.x..rect.right()).map(|x| grid.cell(x, y).ch).collect())
        .collect()
}

#[test]
fn hybrid_shows_four_tabs_and_native_shows_three_without_external() {
    let mut hybrid_lx = lx_with_messages();
    hybrid_lx.entry = LxEntry::Hybrid;
    hybrid_lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });
    let hybrid_lines = render_lines(&hybrid_lx, 80, 18);
    let hybrid_tab_row = hybrid_lines
        .iter()
        .find(|line| line.contains(TaskTab::Processes.label()))
        .expect("hybrid tab row");
    assert!(hybrid_tab_row.contains(TaskTab::Processes.label()));
    assert!(hybrid_tab_row.contains(TaskTab::Agents.label()));
    assert!(hybrid_tab_row.contains(TaskTab::External.label()));
    assert!(hybrid_tab_row.contains(TaskTab::Btw.label()));

    let mut native_lx = lx_with_messages();
    native_lx.entry = LxEntry::Native;
    native_lx.task = Some(TaskPage::default());
    let native_lines = render_lines(&native_lx, 80, 18);
    let native_tab_row = native_lines
        .iter()
        .find(|line| line.contains(TaskTab::Processes.label()))
        .expect("native tab row");
    assert!(native_tab_row.contains(TaskTab::Processes.label()));
    assert!(native_tab_row.contains(TaskTab::Agents.label()));
    assert!(!native_tab_row.contains(TaskTab::External.label()));
    assert!(native_tab_row.contains(TaskTab::Btw.label()));
}

#[test]
fn tab_at_resolves_external_accurately_in_hybrid() {
    let rect = Rect::new(0, 10, 80, 8);
    let tab_y = rect.y + TOP_BORDER;
    let sep_w = u16::try_from(text::LX_TASK_TAB_SEP.width()).expect("sep width");
    let proc_w = u16::try_from(TaskTab::Processes.label().width()).expect("proc width");
    let agents_w = u16::try_from(TaskTab::Agents.label().width()).expect("agents width");
    let ext_w = u16::try_from(TaskTab::External.label().width()).expect("ext width");

    let ext_x = rect.x + proc_w + sep_w + agents_w + sep_w;
    assert_eq!(
        tab_at(rect, LxEntry::Hybrid, ext_x, tab_y),
        Some(TaskTab::External)
    );
    assert_eq!(
        tab_at(rect, LxEntry::Hybrid, ext_x + ext_w - 1, tab_y),
        Some(TaskTab::External)
    );
    // Separator column right before External does not hit any tab.
    assert_eq!(tab_at(rect, LxEntry::Hybrid, ext_x - 1, tab_y), None);
    // In Native mode, the 3rd slot is BTW, never External.
    assert_eq!(
        tab_at(rect, LxEntry::Native, ext_x, tab_y),
        Some(TaskTab::Btw)
    );

    let mut hybrid_lx = Lx::new();
    hybrid_lx.entry = LxEntry::Hybrid;
    hybrid_lx.task = Some(TaskPage::default());
    assert_eq!(
        hit(rect, &hybrid_lx, ext_x, tab_y),
        Some(TaskHit::Tab(2)),
        "TaskHit::Tab(2) maps to External in Hybrid"
    );
}

#[test]
fn external_tab_renders_upper_transcript_items_and_lower_run_list() {
    let mut lx = lx_with_messages();
    lx.entry = LxEntry::Hybrid;
    let mut run = external_run(
        "ext_abcdef1234567890",
        "opencode",
        "Refactor auth module",
        ExternalAgentStatus::Running,
        10_000,
    );
    run.transcript = vec![
        ExternalTranscriptItem::User {
            text: "Please inspect src/auth.rs".into(),
        },
        ExternalTranscriptItem::Thought {
            text: "Checking token verification path".into(),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-1".into(),
            title: "read src/auth.rs".into(),
            kind: Some("read".into()),
            status: "completed".into(),
            output: Some("fn verify() -> bool { true }".into()),
        },
        ExternalTranscriptItem::Text {
            text: "Auth check **looks solid**.".into(),
        },
        ExternalTranscriptItem::Notice {
            text: "Waiting for workspace write approval".into(),
        },
    ];
    lx.external_agents.runs.push(run);
    lx.external_agents.selected_id = Some("ext_abcdef1234567890".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 42_000,
        ..TaskPage::default()
    });

    // Upper detail stream pane
    let detail_lines = draw_detail_lines(80, 24, &lx);
    let detail_text = detail_lines.join("\n");
    assert!(
        detail_text.contains("ext_abcdef12 [opencode] · running · Refactor auth module"),
        "metadata header missing: {detail_text}"
    );
    assert!(detail_text.contains("Please inspect src/auth.rs"));
    assert!(detail_text.contains("Checking token verification path"));
    assert!(detail_text.contains("■ read src/auth.rs (completed)"));
    assert!(detail_text.contains("fn verify() -> bool { true }"));
    assert!(detail_text.contains("Auth check looks solid."));
    assert!(detail_text.contains("Waiting for workspace write approval"));

    // Lower run list pane & footer hints via full page render
    let page_lines = render_lines(&lx, 80, 20);
    let tab_row = page_lines
        .iter()
        .position(|line| line.contains(TaskTab::External.label()))
        .expect("tab row");
    let list_text = page_lines[tab_row + 1..page_lines.len() - 2].join("\n");
    assert!(
        list_text.contains("ext_abcdef12"),
        "short_id missing in list: {list_text}"
    );
    assert!(
        list_text.contains("[opencode]"),
        "provider missing in list: {list_text}"
    );
    assert!(
        list_text.contains("Refactor auth module"),
        "title missing in list: {list_text}"
    );
    assert!(
        list_text.contains("32s"),
        "age_label missing in list: {list_text}"
    );

    let footer = &page_lines[page_lines.len() - 2];
    for hint in text::LX_TASK_HINTS_EXTERNAL_ITEMS {
        assert!(
            footer.contains(&hint.label()),
            "footer missing `{}`: {footer}",
            hint.label()
        );
    }
}

#[test]
fn empty_state_renders_no_external_agents_message() {
    let mut lx = lx_with_messages();
    lx.entry = LxEntry::Hybrid;
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let detail_text = draw_detail_lines(70, 10, &lx).join("\n");
    assert!(detail_text.contains(text::LX_TASK_EXTERNAL_EMPTY));

    let page_lines = render_lines(&lx, 70, 18);
    let tab_row = page_lines
        .iter()
        .position(|line| line.contains(TaskTab::External.label()))
        .expect("tab row");
    let list_area = page_lines[tab_row + 1..page_lines.len() - 2].join("\n");
    assert!(
        list_area.contains(text::LX_TASK_EXTERNAL_EMPTY),
        "lower list empty state missing: {list_area}"
    );
}

#[test]
fn running_external_without_transcript_shows_waiting_for_output() {
    let mut lx = lx_with_messages();
    lx.entry = LxEntry::Hybrid;
    lx.external_agents.runs.push(external_run(
        "ext_wait",
        "opencode",
        "Pending task",
        ExternalAgentStatus::Running,
        1_000,
    ));
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 5_000,
        ..TaskPage::default()
    });

    let detail_text = draw_detail_lines(70, 10, &lx).join("\n");
    assert!(detail_text.contains("ext_wait [opencode] · running · Pending task"));
    assert!(detail_text.contains(text::LX_TASK_EXTERNAL_NO_OUTPUT));
}

#[test]
fn row_at_maps_clicked_row_accurately_with_scroll_offset() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    for i in 0..10 {
        lx.external_agents.runs.push(external_run(
            &format!("ext_{i:02}"),
            "opencode",
            &format!("Task {i}"),
            if i == 0 {
                ExternalAgentStatus::Running
            } else {
                ExternalAgentStatus::Completed
            },
            i as i64 * 1_000,
        ));
    }
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 20_000,
        ..TaskPage::default()
    });

    let panel_rect = Rect::new(0, 10, 70, 8);
    let rows_rect = list_rows_rect(panel_rect, TaskTab::External);
    assert_eq!(rows_rect.height, 6);

    // Without scroll offset: row 0 -> index 0, row 3 -> index 3.
    let page = lx.task.as_ref().expect("task");
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y),
        Some(0)
    );
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y + 3),
        Some(3)
    );
    assert_eq!(
        hit(panel_rect, &lx, 5, rows_rect.y + 2),
        Some(TaskHit::External(2))
    );

    // Scroll list viewport to offset 3: first visible row maps to index 3, row 5 maps to index 8.
    let page = lx.task.as_mut().expect("task");
    assert!(page.scroll_external_window(3, LIST_MAX, lx.external_agents.runs.len()));
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y),
        Some(3)
    );
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y + 5),
        Some(8)
    );
    assert_eq!(
        hit(panel_rect, &lx, 5, rows_rect.y + 1),
        Some(TaskHit::External(4))
    );

    // Clicking scrollbar column on the right edge does not trigger row selection.
    assert_eq!(
        hit(panel_rect, &lx, panel_rect.right() - 1, rows_rect.y),
        None
    );
}

#[test]
fn external_detail_scroll_and_scrollbar_handle_overflow() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut run = external_run(
        "ext_scroll",
        "opencode",
        "Long transcript",
        ExternalAgentStatus::Idle,
        0,
    );
    run.transcript.push(ExternalTranscriptItem::Text {
        text: (0..30)
            .map(|i| format!("Line {i:02} of output"))
            .collect::<Vec<_>>()
            .join("\n"),
    });
    lx.external_agents.runs.push(run);
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        external_scroll: 8,
        ..TaskPage::default()
    });

    let rect = Rect::new(0, 0, 60, 8);
    let bar = super::external::detail_scrollbar(rect, &lx).expect("detail scrollbar on overflow");
    assert!(bar.total > bar.visible);

    let lines = draw_detail_lines(60, 8, &lx);
    let joined = lines.join("\n");
    assert!(!joined.contains("ext_scroll [opencode]"));
    assert!(joined.contains("Line 08"));
    assert!(lines.iter().any(|l| l.ends_with('▐')));
}

#[test]
fn external_list_highlights_active_row_and_colors_statuses() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    lx.external_agents.runs = vec![
        external_run(
            "ext_run",
            "opencode",
            "Running",
            ExternalAgentStatus::Running,
            0,
        ),
        external_run("ext_idle", "opencode", "Idle", ExternalAgentStatus::Idle, 0),
        external_run(
            "ext_fail",
            "opencode",
            "Failed",
            ExternalAgentStatus::Failed,
            0,
        ),
    ];
    let mut page = TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    };
    page.external_window.active = 1;
    lx.task = Some(page);

    let list_rect = Rect::new(0, 0, 60, 3);
    let mut grid = Grid::new(list_rect);
    let page = lx.task.as_ref().expect("task");
    super::external::draw_list(&mut grid, list_rect, page, &lx.external_agents, 0);

    // Active row (y=1) has overlay_selection background and selection marker.
    assert_eq!(grid.cell(0, 1).ch, '❯');
    assert_eq!(grid.cell(5, 1).style.bg, style::overlay_selection().bg);
    // Inactive row (y=0) does not have overlay_selection background; running dot is green.
    assert_eq!(grid.cell(5, 0).style.bg, None);
    assert_eq!(grid.cell(2, 0).style.fg, Some(Color::Green));
    // Idle dot on active row keeps Cyan foreground on top of selection background.
    assert_eq!(grid.cell(2, 1).style.fg, Some(Color::Cyan));
    // Failed dot (y=2) is red.
    assert_eq!(grid.cell(2, 2).style.fg, Some(Color::Red));
}

#[test]
fn external_selection_and_hit_do_not_panic() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut run = external_run(
        "ext_sel",
        "opencode",
        "Copy test",
        ExternalAgentStatus::Completed,
        0,
    );
    run.transcript.push(ExternalTranscriptItem::Text {
        text: "alpha beta gamma".into(),
    });
    lx.external_agents.runs.push(run);
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let area = Rect::new(0, 0, 70, 18);
    let mut cache = history::PaneCache::default();
    let geom = selection::content_geom(area, &lx, &mut cache).expect("external detail geom");
    assert!(geom.total_rows >= 3);
    let copied = selection::copy_text(area, &lx, ((0, 0), (2, 16)), &mut cache);
    assert!(copied.contains("ext_sel [opencode]"));
    assert!(copied.contains("alpha beta gamma"));
    assert_eq!(
        history_hit::chat_hit(area, &lx, area.x + 2, area.y + 1, &mut cache),
        None
    );
}
