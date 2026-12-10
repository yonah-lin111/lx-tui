//! `External` tab rendering, `tab_at`/`row_at` hit-testing, scrolling, and selection tests.

use ratatui::layout::Rect;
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
        last_active_at_ms: None,
        completed_at_ms: (!status.is_active()).then_some(started_at_ms + 45_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: crate::app::state::LxChat::new(),
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: status.is_running(),
    }
}

fn draw_detail_lines(width: u16, height: u16, lx: &Lx) -> Vec<String> {
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut cache = history::PaneCache::default();
    super::external::draw_detail(&mut grid, rect, lx, &mut cache);
    (rect.y..rect.bottom())
        .map(|y| (rect.x..rect.right()).map(|x| grid.cell(x, y).ch).collect())
        .collect()
}

fn first_non_empty(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim_end().to_string())
}

/// needle 在行内的显示列（Grid 按字符写格，不能用字节偏移）。
fn char_col(row: &str, needle: &str) -> Option<usize> {
    row.find(needle).map(|byte| row[..byte].chars().count())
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
    run.set_transcript(&[
        ExternalTranscriptItem::User {
            text: "Please inspect src/auth.rs".into(),
        },
        ExternalTranscriptItem::Thought {
            text: "Checking token verification path".into(),
            started_at_ms: Some(1_000),
            ended_at_ms: Some(2_100),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-1".into(),
            title: "bash cargo test".into(),
            kind: Some("execute".into()),
            status: "completed".into(),
            output: Some("fn verify() -> bool { true }".into()),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-edit".into(),
            title: "edit src/auth.rs".into(),
            kind: Some("edit".into()),
            status: "completed".into(),
            output: Some("updated src/auth.rs".into()),
        },
        ExternalTranscriptItem::Text {
            text: "Auth check **looks solid**.".into(),
        },
        ExternalTranscriptItem::Notice {
            text: "Waiting for workspace write approval".into(),
        },
    ]);
    lx.external_agents.runs.push(run);
    lx.external_agents.selected_id = Some("ext_abcdef1234567890".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 42_000,
        ..TaskPage::default()
    });

    // Upper detail stream pane：从第一条 transcript item 开始，没有元信息头/前置空行。
    let detail_lines = draw_detail_lines(80, 24, &lx);
    let detail_text = detail_lines.join("\n");
    assert!(
        detail_lines[0].starts_with("> Please inspect src/auth.rs"),
        "detail must start at first transcript item: {detail_text}"
    );
    assert!(!detail_text.contains("[opencode]"));
    // 思考 + 非 edit/write 工具默认折叠为单行摘要（`» Thought for 1.1s, ran 1 shell command`）。
    assert!(
        detail_lines
            .iter()
            .any(|line| line.starts_with("» Thought for 1.1s, ran 1 shell command")),
        "summary row missing: {detail_text}"
    );
    assert!(
        !detail_text.contains("■ bash cargo test"),
        "collapsed tool must stay hidden inside summary: {detail_text}"
    );
    // edit/write 工具保持在摘要之外直接展示（与主 agent 规则一致）。
    assert!(
        detail_text.contains("■ edit src/auth.rs"),
        "edit tool must stay outside summary: {detail_text}"
    );
    let edit_body = detail_lines
        .iter()
        .position(|line| line.contains("updated src/auth.rs"))
        .expect("edit tool output");
    assert!(
        detail_lines[edit_body].starts_with("  └─ updated src/auth.rs"),
        "tool output tree prefix: {:?}",
        detail_lines[edit_body]
    );
    let body = detail_lines
        .iter()
        .position(|line| line.contains("Auth check looks solid."))
        .expect("assistant body");
    assert_eq!(
        detail_lines[body].chars().next(),
        Some('●'),
        "body step mark at column 0: {:?}",
        detail_lines[body]
    );
    assert!(
        detail_lines[body].starts_with("● Auth check looks solid."),
        "body content must start at column 2: {:?}",
        detail_lines[body]
    );
    assert!(
        detail_lines
            .iter()
            .any(|line| line.starts_with("● Waiting for workspace write approval")),
        "notice body mark missing: {detail_text}"
    );

    // 展开摘要组后，显示原思考头与工具卡片。
    assert!(
        lx.external_agents.runs[0]
            .chat
            .toggle_summary_group("ext:ext_abcdef1234567890:a:0", "tc-1")
    );
    let expanded_lines = draw_detail_lines(80, 24, &lx);
    let expanded_text = expanded_lines.join("\n");
    assert!(
        expanded_lines
            .iter()
            .any(|line| line.starts_with("« Thought for 1.1s, ran 1 shell command")),
        "expanded summary row missing: {expanded_text}"
    );
    assert!(
        expanded_text.contains("■ bash cargo test"),
        "expanded tool missing: {expanded_text}"
    );
    assert!(
        expanded_lines
            .iter()
            .any(|line| line.starts_with("  └─ fn verify")),
        "expanded tool output prefix missing: {expanded_text}"
    );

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
    assert!(
        list_text.contains("running"),
        "status label missing in list: {list_text}"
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

    let detail_lines = draw_detail_lines(70, 10, &lx);
    let detail_text = detail_lines.join("\n");
    assert!(!detail_text.contains("[opencode]"));
    assert!(!detail_text.contains("ext_wait"));
    assert_eq!(
        first_non_empty(&detail_lines).as_deref().map(str::trim),
        Some(text::LX_TASK_EXTERNAL_NO_OUTPUT)
    );
}

/// 空 transcript：错误优先，其次最终汇报（压暗 Markdown），最后才是占位文案。
#[test]
fn empty_transcript_prefers_error_then_report_then_placeholder() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut failed = external_run(
        "ext_failed",
        "opencode",
        "Failed task",
        ExternalAgentStatus::Failed,
        0,
    );
    failed.error_message = Some("connection reset by peer".into());
    failed.last_report = Some("- stale report".into());
    lx.external_agents.runs.push(failed);
    lx.external_agents.selected_id = Some("ext_failed".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let lines = draw_detail_lines(70, 10, &lx);
    let joined = lines.join("\n");
    assert!(!joined.contains("[opencode]"));
    assert!(!joined.contains("stale report"));
    assert_eq!(
        first_non_empty(&lines).as_deref(),
        Some("connection reset by peer")
    );

    let run = lx.external_agents.runs.first_mut().expect("run");
    run.error_message = None;
    let lines = draw_detail_lines(70, 10, &lx);
    let joined = lines.join("\n");
    assert!(!joined.contains("[opencode]"));
    assert!(
        joined.contains("stale report"),
        "last_report fallback missing: {joined}"
    );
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
    assert_eq!(rows_rect.height, LIST_MAX_SEARCH as u16);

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
    assert!(page.scroll_external_window(3, LIST_MAX_SEARCH, lx.external_agents.runs.len()));
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y),
        Some(3)
    );
    assert_eq!(
        super::external::row_at(rows_rect, page, &lx.external_agents, 5, rows_rect.y + 4),
        Some(7)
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
    run.set_transcript(&[ExternalTranscriptItem::Text {
        text: (0..30)
            .map(|i| format!("Line {i:02} of output"))
            .collect::<Vec<_>>()
            .join("\n"),
    }]);
    lx.external_agents.runs.push(run);
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        external_scroll: 8,
        external_follow: false,
        ..TaskPage::default()
    });

    let rect = Rect::new(0, 0, 60, 8);
    let mut cache = history::PaneCache::default();
    let bar = super::external::detail_scrollbar(rect, &lx, &mut cache)
        .expect("detail scrollbar on overflow");
    assert!(bar.total > bar.visible);

    let lines = draw_detail_lines(60, 8, &lx);
    let joined = lines.join("\n");
    assert!(!joined.contains("[opencode]"));
    assert!(joined.contains("Line 08"));
    assert!(!joined.contains("Line 29"));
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

    // Active row (y=1) matches Agents style: `❯` in accent, no grey bar background, bright text.
    assert_eq!(grid.cell(0, 1).ch, '❯');
    assert_eq!(grid.cell(0, 1).style, style::accent());
    assert_eq!(grid.cell(5, 1).style.bg, None);
    assert_eq!(grid.cell(5, 1).style, style::text());
    // Inactive row (y=0) uses muted text and StepMark::Running square color.
    assert_eq!(grid.cell(5, 0).style.bg, None);
    assert_eq!(grid.cell(5, 0).style, style::muted());
    assert_eq!(
        grid.cell(2, 0).style,
        history::StepMark::Running.style(history::StepKind::Tool, false)
    );
    // Idle/completed square uses StepMark::Done (green, matching Agents).
    assert_eq!(
        grid.cell(2, 1).style,
        history::StepMark::Done.style(history::StepKind::Tool, false)
    );
    // Failed square (y=2) uses StepMark::Failed (red).
    assert_eq!(
        grid.cell(2, 2).style,
        history::StepMark::Failed.style(history::StepKind::Tool, false)
    );
    // Search placeholder matches Agents (`search external…`).
    assert_eq!(
        text::LX_TASK_EXTERNAL_SEARCH_PLACEHOLDER,
        "search external…"
    );
}

#[test]
fn idle_external_agent_freezes_elapsed_at_last_active_at_ms() {
    let mut idle = external_run(
        "ext_idle",
        "opencode",
        "Idle worker",
        ExternalAgentStatus::Idle,
        1_000,
    );
    idle.completed_at_ms = None;
    idle.last_active_at_ms = Some(181_000); // 3m 00s after start
    // 即使当前时钟已过 2 小时，Idle 态展示耗时也必须冻结在 last_active_at_ms（3m 00s）。
    let two_hours_later = 1_000 + 2 * 3_600 * 1_000;
    assert_eq!(idle.elapsed_ms(two_hours_later), 180_000);
    assert_eq!(idle.age_label(two_hours_later), "3m 00s");

    // 再次进入 Running 后，耗时随 now_ms 实时推进。
    idle.status = ExternalAgentStatus::Running;
    assert_eq!(idle.elapsed_ms(201_000), 200_000);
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
    run.set_transcript(&[ExternalTranscriptItem::Text {
        text: "alpha beta gamma".into(),
    }]);
    lx.external_agents.runs.push(run);
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let area = Rect::new(0, 0, 70, 18);
    let mut cache = history::PaneCache::default();
    let geom = selection::content_geom(area, &lx, &mut cache).expect("external detail geom");
    assert!(geom.total_rows >= 1);
    assert_eq!(geom.scroll, 0);
    let copied = selection::copy_text(area, &lx, ((0, 0), (2, 16)), &mut cache);
    assert!(!copied.contains("[opencode]"));
    assert!(copied.contains("alpha beta gamma"));
    assert_eq!(
        history_hit::chat_hit(area, &lx, area.x + 2, area.y + 1, &mut cache),
        None
    );
}

#[test]
fn external_detail_follows_bottom_and_resets_when_switching_runs() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut long = external_run(
        "ext_long",
        "opencode",
        "Long transcript",
        ExternalAgentStatus::Idle,
        0,
    );
    long.set_transcript(&[ExternalTranscriptItem::Text {
        text: (0..30)
            .map(|i| format!("Line {i:02} of output"))
            .collect::<Vec<_>>()
            .join("\n"),
    }]);
    let other = external_run(
        "ext_other",
        "opencode",
        "Other task",
        ExternalAgentStatus::Completed,
        0,
    );
    lx.external_agents.runs.push(long);
    lx.external_agents.runs.push(other);
    lx.external_agents.selected_id = Some("ext_long".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 42_000,
        ..TaskPage::default()
    });

    // 默认跟随底部：首屏就是最后几行，并出现滚动条 thumb。
    assert!(lx.task.as_ref().expect("task").external_follow);
    let lines = draw_detail_lines(60, 8, &lx);
    let joined = lines.join("\n");
    assert!(joined.contains("Line 29"), "follow bottom: {joined}");
    assert!(lines.iter().any(|line| line.ends_with('▐')));

    // 手动上翻到顶部：展示第一段内容。
    let page = lx.task.as_mut().expect("task");
    page.external_follow = false;
    page.external_scroll = 0;
    let lines = draw_detail_lines(60, 8, &lx);
    let joined = lines.join("\n");
    assert!(joined.contains("Line 00"), "manual top: {joined}");
    assert!(!joined.contains("Line 29"));

    // 滚到底部：跟随自动恢复。
    let mut cache = history::PaneCache::default();
    let (_visible, total) = super::external::detail_rows(Rect::new(0, 0, 60, 8), &lx, &mut cache);
    let max = total.saturating_sub(8);
    let page = lx.task.as_mut().expect("task");
    assert!(page.set_external_detail_scroll(max, max));
    assert!(page.external_follow);
    let lines = draw_detail_lines(60, 8, &lx);
    assert!(lines.join("\n").contains("Line 29"));

    // 选中另一个外部实例：偏移归零并恢复跟随。
    let page = lx.task.as_mut().expect("task");
    page.external_scroll = 3;
    page.external_follow = false;
    let mut external = lx.external_agents.clone();
    external.selected_id = Some("ext_other".into());
    page.sync_external_window(&external);
    assert_eq!(page.external_scroll, 0);
    assert!(page.external_follow);
}

#[test]
fn external_list_uses_fixed_columns_and_right_aligned_age() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    lx.external_agents.runs = vec![
        external_run(
            "ext_a",
            "opencode",
            "Alpha",
            ExternalAgentStatus::Completed,
            0,
        ),
        external_run(
            "ext_longer_id",
            "codex",
            "Beta",
            ExternalAgentStatus::Running,
            120_000,
        ),
    ];
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        now_ms: 122_000,
        ..TaskPage::default()
    });

    let list_rect = Rect::new(0, 0, 70, 2);
    let mut grid = Grid::new(list_rect);
    let page = lx.task.as_ref().expect("task");
    super::external::draw_list(&mut grid, list_rect, page, &lx.external_agents, 0);
    let rows: Vec<String> = (0..2)
        .map(|y| (0..70).map(|x| grid.cell(x, y).ch).collect())
        .collect();

    assert_eq!(rows[0].chars().next(), Some('❯'));
    assert_eq!(rows[1].chars().next(), Some(' '));
    // 身份列固定在状态标记之后（0 列标记 + 2 列状态标记）。
    assert_eq!(char_col(&rows[0], "ext_a"), Some(4));
    assert_eq!(char_col(&rows[1], "ext_longer_i"), Some(4));
    // 状态、时长、标题在所有行同一起点（与 Agents 固定列同口径）。
    let status_cols: Vec<usize> = rows
        .iter()
        .map(|row| {
            let needle = if row.contains("ext_a") {
                "completed"
            } else {
                "running"
            };
            char_col(row, needle).unwrap_or_else(|| panic!("status column missing: {row}"))
        })
        .collect();
    assert_eq!(status_cols[0], status_cols[1]);
    let age_ends: Vec<usize> = rows
        .iter()
        .map(|row| {
            let needle = if row.contains("ext_a") { "45s" } else { "2s" };
            let start =
                char_col(row, needle).unwrap_or_else(|| panic!("age column missing: {row}"));
            start + needle.chars().count()
        })
        .collect();
    assert_eq!(age_ends[0], age_ends[1]);
    let title_cols: Vec<usize> = rows
        .iter()
        .map(|row| {
            let needle = if row.contains("Alpha") {
                "Alpha"
            } else {
                "Beta"
            };
            char_col(row, needle).unwrap_or_else(|| panic!("title column missing: {row}"))
        })
        .collect();
    assert_eq!(title_cols[0], title_cols[1]);

    // 窄窗格：标题、状态整列丢弃，身份按可用宽度省略。
    let narrow = Rect::new(0, 0, 14, 2);
    let mut grid = Grid::new(narrow);
    super::external::draw_list(&mut grid, narrow, page, &lx.external_agents, 0);
    let rows: Vec<String> = (0..2)
        .map(|y| (0..14).map(|x| grid.cell(x, y).ch).collect())
        .collect();
    assert!(rows[0].contains("ext_a") || rows[0].contains('…'));
    assert!(!rows[0].contains("Alpha"));
    assert!(!rows[0].contains("completed"));
}

#[test]
fn external_detail_tool_header_exposes_a_click_target() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut run = external_run(
        "ext_click",
        "opencode",
        "Click fold",
        ExternalAgentStatus::Idle,
        0,
    );
    run.set_transcript(&[
        ExternalTranscriptItem::User { text: "run".into() },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-click".into(),
            title: "read src/lib.rs".into(),
            kind: Some("read".into()),
            status: "completed".into(),
            output: Some(
                (0..20)
                    .map(|index| format!("click output {index}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        },
    ]);
    lx.external_agents.runs.push(run);
    lx.external_agents.selected_id = Some("ext_click".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let area = Rect::new(0, 0, 80, 24);
    let lines = render_lines(&lx, 80, 24);
    let summary_y = lines
        .iter()
        .position(|line| line.contains("» Read 1 file"))
        .expect("summary row") as u16;
    let mut cache = history::PaneCache::default();
    let summary_target =
        history_hit::task_external_card_target_at(area, &lx, 5, summary_y, &mut cache)
            .expect("summary click target");
    assert!(matches!(
        summary_target,
        crate::app::state::CardTarget::ToolSummary { anchor_call_id, .. } if anchor_call_id == "tc-click"
    ));

    // 展开摘要组后，重绘刷新同一份缓存，再点击内部工具标题可命中该工具卡片。
    assert!(
        lx.external_agents.runs[0]
            .chat
            .toggle_summary_group("ext:ext_click:a:0", "tc-click")
    );
    let mut buf = ratatui::buffer::Buffer::empty(area);
    let _ = crate::ui::main_content::lx::render(area, &mut buf, &lx, true, None, &mut cache);
    let expanded: Vec<String> = (0..area.height)
        .map(|row| {
            (0..area.width)
                .map(|col| buf[(col, row)].symbol().chars().next().unwrap_or(' '))
                .collect()
        })
        .collect();
    let y = expanded
        .iter()
        .position(|line| line.contains("read src/lib.rs"))
        .expect("tool header row") as u16;
    let target = history_hit::task_external_card_target_at(area, &lx, 10, y, &mut cache)
        .expect("tool card click target");
    assert!(matches!(
        target,
        crate::app::state::CardTarget::Tool { call_id, .. } if call_id == "tc-click"
    ));
}

#[test]
fn external_detail_folds_thought_and_shell_tools_while_keeping_edit_outside() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut run = external_run(
        "ext_fold_summary",
        "opencode",
        "Summary test",
        ExternalAgentStatus::Idle,
        0,
    );
    run.set_transcript(&[
        ExternalTranscriptItem::User {
            text: "run checks".into(),
        },
        ExternalTranscriptItem::Thought {
            text: "planning checks".into(),
            started_at_ms: Some(1_000),
            ended_at_ms: Some(2_100),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-sh-1".into(),
            title: "bash cargo fmt --check".into(),
            kind: Some("execute".into()),
            status: "completed".into(),
            output: Some("ok".into()),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-sh-2".into(),
            title: "bash cargo clippy".into(),
            kind: Some("execute".into()),
            status: "completed".into(),
            output: Some("ok".into()),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-sh-3".into(),
            title: "bash cargo test".into(),
            kind: Some("execute".into()),
            status: "completed".into(),
            output: Some("ok".into()),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-edit-1".into(),
            title: "edit src/lib.rs".into(),
            kind: Some("edit".into()),
            status: "completed".into(),
            output: Some("patched".into()),
        },
    ]);
    lx.external_agents.runs.push(run);
    lx.external_agents.selected_id = Some("ext_fold_summary".into());
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    let detail = draw_detail_lines(80, 20, &lx).join("\n");
    assert!(
        detail.contains("» Thought for 1.1s, ran 3 shell commands"),
        "expected Claude-style folded summary:\n{detail}"
    );
    assert!(
        detail.contains("■ edit src/lib.rs"),
        "edit tool must remain visible outside the summary:\n{detail}"
    );
    assert!(
        !detail.contains("■ bash cargo test"),
        "shell tool must stay collapsed inside the summary:\n{detail}"
    );
}

#[test]
fn waiting_run_renders_yellow_waiting_status_instead_of_running() {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let mut waiting = external_run(
        "ext_wait",
        "opencode",
        "Needs approval",
        ExternalAgentStatus::Running,
        0,
    );
    waiting.waiting_interaction = Some(crate::app::state::ExternalWaitingKind::Permission);
    let running = external_run(
        "ext_run2",
        "opencode",
        "Still running",
        ExternalAgentStatus::Running,
        0,
    );
    lx.external_agents.runs = vec![waiting, running];

    let list_rect = Rect::new(0, 0, 72, 2);
    let mut grid = Grid::new(list_rect);
    let page = TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    };
    super::external::draw_list(&mut grid, list_rect, &page, &lx.external_agents, 0);

    let row = (list_rect.x..list_rect.right())
        .map(|x| grid.cell(x, 0).ch)
        .collect::<String>();
    assert!(
        row.contains(text::LX_EXTERNAL_WAITING),
        "waiting instance must label `waiting`: {row}"
    );

    // 状态文字与状态方块都必须是黄色（agent_warn），且优先于 `running`。
    let label_col = char_col(&row, text::LX_EXTERNAL_WAITING).expect("waiting label column");
    let x = u16::try_from(label_col).unwrap_or(0);
    assert_eq!(grid.cell(x, 0).style, style::agent_warn());
    assert_eq!(
        grid.cell(2, 0).style,
        history::StepMark::Interrupted.style(history::StepKind::Tool, false)
    );

    // 同一列表里的普通运行行仍是绿色 `running`。
    let second = (list_rect.x..list_rect.right())
        .map(|x| grid.cell(x, 1).ch)
        .collect::<String>();
    assert!(second.contains(ExternalAgentStatus::Running.as_str()));
    assert!(!second.contains(text::LX_EXTERNAL_WAITING));
}
