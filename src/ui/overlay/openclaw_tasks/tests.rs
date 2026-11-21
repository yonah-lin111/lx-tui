//! OpenClaw 3 标签居中管控模态单测：
//! 渲染布局、3 标签与作用域命中、失败任务文案与时间修正、以及对齐 `@` 面板的视口滚动/悬停/点击行为。

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::*;
use crate::app::overlay::OpenClawTasksDialog;
use crate::app::state::{AppState, LxEntry, OpenClawTaskScope, OpenClawTaskTab};
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::{
    OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob, OpenClawCronRunRow, OpenClawSessionRow,
    OpenClawTaskRow,
};
use crate::tiling::PaneId;

const NOW_MS: i64 = 10_000_000;
const SCREEN: Rect = Rect::new(0, 0, 120, 34);

fn make_state() -> (AppState, PaneId) {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Automation;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .selected_gateway = LOCAL_GATEWAY_ID.into();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .selected_agent = "lily".into();

    let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
    gw.status = OpenClawConnStatus::Connected;
    gw.agents = vec![
        OpenClawAgentInfo {
            id: "main".into(),
            name: "main".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: true,
        },
        OpenClawAgentInfo {
            id: "lily".into(),
            name: "Lily".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: false,
        },
    ];
    (state, pane)
}

fn draw(
    state: &AppState,
    dialog: &OpenClawTasksDialog,
    screen: Rect,
) -> (Vec<String>, ratatui::buffer::Buffer) {
    let mut terminal =
        Terminal::new(TestBackend::new(screen.width, screen.height)).expect("test backend");
    terminal
        .draw(|frame| {
            render_openclaw_tasks(frame, frame.area(), state, dialog, NOW_MS);
        })
        .expect("draw succeeds");
    let buf = terminal.backend().buffer().clone();
    let lines = (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();
    (lines, buf)
}

#[test]
fn three_tab_modal_renders_tabs_scope_hits_and_failed_task_format() {
    let (mut state, pane) = make_state();
    {
        let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.tasks = vec![
            OpenClawTaskRow {
                id: "t-run".into(),
                title: "Refactor protocol".into(),
                status: "running".into(),
                agent_id: Some("lily".into()),
                session_key: Some("agent:lily:main".into()),
                summary: None,
                progress: Some("step 2/4".into()),
                started_at_ms: Some(NOW_MS - 15_000),
                updated_at_ms: None,
                can_cancel: true,
                can_retry: false,
            },
            OpenClawTaskRow {
                id: "t-fail".into(),
                title: "heartbeat-main".into(),
                status: "failed".into(),
                agent_id: Some("lily".into()),
                session_key: Some("agent:lily:hb".into()),
                summary: None,
                progress: Some("Running automation.".into()),
                started_at_ms: Some(NOW_MS - 4 * 60_000 - 300),
                updated_at_ms: Some(NOW_MS - 4 * 60_000),
                can_cancel: false,
                can_retry: true,
            },
            OpenClawTaskRow {
                id: "t-fail-err".into(),
                title: "nightly-sync".into(),
                status: "failed".into(),
                agent_id: Some("lily".into()),
                session_key: Some("agent:lily:sync".into()),
                summary: Some("connection refused".into()),
                progress: Some("Running automation.".into()),
                started_at_ms: Some(NOW_MS - 10 * 60_000 - 12_000),
                updated_at_ms: Some(NOW_MS - 10 * 60_000),
                can_cancel: false,
                can_retry: true,
            },
        ];
        gw.cron_jobs = vec![OpenClawCronJob {
            id: "c1".into(),
            name: "Water reminder".into(),
            schedule_label: "0 * * * *".into(),
            enabled: true,
            agent_id: Some("lily".into()),
            session_key: None,
            next_run_at_ms: Some(NOW_MS + 12 * 60_000),
            last_run_at_ms: None,
            last_status: Some("ok".into()),
            last_summary: Some("Drink water".into()),
        }];
        gw.cron_runs.insert(
            "c1".into(),
            vec![OpenClawCronRunRow {
                id: "r1".into(),
                started_at_ms: Some(NOW_MS - 60_000),
                finished_at_ms: Some(NOW_MS - 59_000),
                status: "ok".into(),
                summary: Some("sent reminder".into()),
            }],
        );
        gw.sessions.push(OpenClawSessionRow {
            key: "agent:lily:sub1".into(),
            session_id: Some("s1".into()),
            agent_id: Some("lily".into()),
            label: Some("worker-1".into()),
            derived_title: None,
            last_message: None,
            updated_at_ms: None,
            has_active_run: true,
            active_run_ids: vec!["run1".into()],
            spawned_by: Some("agent:lily:main".into()),
            model: None,
        });
    }

    // Tab 1: Tasks
    let mut dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Tasks);
    dialog.hovered_row = Some(1);
    let (lines, buf) = draw(&state, &dialog, SCREEN);
    let text = lines.join("\n");
    assert!(text.contains("[Tasks (3)]"), "{text}");
    assert!(text.contains("[Schedule (1)]"), "{text}");
    assert!(text.contains("[Agents (1)]"), "{text}");
    assert!(text.contains("[Current: lily]"), "{text}");
    assert!(text.contains("Refactor protocol"), "{text}");
    assert!(text.contains("15s · step 2/4"), "{text}");
    // 失败任务不再显示 "Running automation."，而是显示相对时间与真实错误/状态
    assert!(!text.contains("Running automation."), "{text}");
    assert!(text.contains("4m ago · failed"), "{text}");
    assert!(
        text.contains("10m ago · 12s · connection refused"),
        "{text}"
    );

    let layout = compute_tasks_layout(SCREEN, &state, &dialog, NOW_MS).expect("layout");
    // 未选中悬停行铺轻高亮底色（Indexed 236），选中行铺 overlay_selection（Indexed 240）
    assert_eq!(
        buf[(layout.rows[0].0.x, layout.rows[0].0.y)].bg,
        Color::Indexed(240)
    );
    assert_eq!(
        buf[(layout.rows[1].0.x, layout.rows[1].0.y)].bg,
        Color::Indexed(236)
    );

    assert_eq!(
        tasks_hit_at(SCREEN, &state, &dialog, NOW_MS, 0, 0),
        TasksModalHit::Outside
    );
    assert_eq!(
        tasks_hit_at(
            SCREEN,
            &state,
            &dialog,
            NOW_MS,
            layout.tabs[1].1.x,
            layout.tabs[1].1.y
        ),
        TasksModalHit::Tab(OpenClawTaskTab::Schedule)
    );
    assert_eq!(
        tasks_hit_at(
            SCREEN,
            &state,
            &dialog,
            NOW_MS,
            layout.scope.x,
            layout.scope.y
        ),
        TasksModalHit::ToggleScope
    );
    assert_eq!(
        tasks_hit_at(
            SCREEN,
            &state,
            &dialog,
            NOW_MS,
            layout.rows[1].0.x + 2,
            layout.rows[1].0.y
        ),
        TasksModalHit::Row(1)
    );

    // Tab 2: Schedule + expanded runs + inline delete confirmation
    dialog.switch_tab(OpenClawTaskTab::Schedule);
    dialog.scope = OpenClawTaskScope::All;
    dialog.expanded_cron_job_id = Some("c1".into());
    dialog.confirm_delete_cron_id = Some("c1".into());
    let (sched_lines, _) = draw(&state, &dialog, SCREEN);
    let sched_text = sched_lines.join("\n");
    assert!(sched_text.contains("[All OpenClaw]"), "{sched_text}");
    assert!(sched_text.contains("Water reminder"), "{sched_text}");
    assert!(
        sched_text.contains("Press d again to delete"),
        "{sched_text}"
    );
    assert!(sched_text.contains("sent reminder"), "{sched_text}");

    // Tab 3: Agents + spawned subagent
    dialog.switch_tab(OpenClawTaskTab::Agents);
    let (agents_lines, _) = draw(&state, &dialog, SCREEN);
    let agents_text = agents_lines.join("\n");
    assert!(agents_text.contains("[Agents (2)]"), "{agents_text}");
    assert!(agents_text.contains("Working (1)"), "{agents_text}");
    assert!(agents_text.contains("subagent worker-1"), "{agents_text}");
}

#[test]
fn viewport_scroll_matches_command_panel_semantics_without_moving_selection() {
    let (mut state, pane) = make_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).tasks = (0..40)
        .map(|i| OpenClawTaskRow {
            id: format!("t-{i}"),
            title: format!("task-{i:02}"),
            status: "failed".into(),
            agent_id: Some("lily".into()),
            session_key: Some(format!("agent:lily:t-{i}")),
            summary: Some(format!("err-{i}")),
            progress: None,
            started_at_ms: Some(NOW_MS - 60_000),
            updated_at_ms: Some(NOW_MS - 59_500),
            can_cancel: false,
            can_retry: true,
        })
        .collect();

    let mut dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Tasks);
    let lay0 = compute_tasks_layout(SCREEN, &state, &dialog, NOW_MS).expect("layout");
    assert!(lay0.scrollbar.is_some(), "超屏列表应显示右侧滚动条");
    assert_eq!(lay0.start, 0);
    assert_eq!(lay0.rows[0].1, 0);

    // 滚轮向下滚动 5 行：视口下移，selected 仍停在 0（不拖拽选中项，不循环）
    assert!(dialog.scroll_viewport(lay0.start, 5, lay0.max_scroll));
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.viewport, Some(5));
    let lay1 = compute_tasks_layout(SCREEN, &state, &dialog, NOW_MS).expect("layout");
    assert_eq!(lay1.start, 5);
    assert_eq!(lay1.rows[0].1, 5);

    // 滚轮在顶部向上滚不循环到末尾
    dialog.scroll_viewport(lay1.start, -99, lay1.max_scroll);
    assert_eq!(dialog.viewport, Some(0));
    assert_eq!(dialog.selected, 0);

    // 滚到中部后单击可见条目：选中该项但视口保持不动（不跳动）
    dialog.scroll_viewport(0, 10, lay0.max_scroll);
    assert!(dialog.select_row_keep_viewport(12, 40, 10));
    assert_eq!(dialog.selected, 12);
    assert_eq!(dialog.viewport, Some(10));

    // 键盘向下移动：清空显式 viewport，恢复跟随 selected
    assert!(dialog.move_selected(1, 40));
    assert_eq!(dialog.selected, 13);
    assert_eq!(dialog.viewport, None);
}

#[test]
fn tasks_dialog_viewport_ignores_empty_scroll_and_clears_stale_state() {
    let (_state, pane) = make_state();
    let mut dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Tasks);
    dialog.hovered_row = Some(3);

    // 无可滚动空间时不锁定视口，后续条目到达仍按 selected 跟随。
    assert!(!dialog.scroll_viewport(0, 4, 0));
    assert_eq!(dialog.viewport, None);
    assert_eq!(dialog.hovered_row, Some(3), "无溢出滚动不应误清悬停");

    // 真正滚动后清除过期悬停并锁住显式视口。
    assert!(dialog.scroll_viewport(0, 2, 10));
    assert_eq!(dialog.viewport, Some(2));
    assert_eq!(dialog.hovered_row, None);

    // 列表收缩：越界视口直接丢弃，合法视口保留。
    dialog.viewport = Some(9);
    dialog.clamp(5);
    assert_eq!(dialog.viewport, None);
    dialog.viewport = Some(4);
    dialog.clamp(5);
    assert_eq!(dialog.viewport, Some(4));
    dialog.hovered_row = Some(9);
    dialog.clamp(5);
    assert_eq!(dialog.hovered_row, None);

    // 列表清空后视口与悬停一并复位。
    dialog.viewport = Some(2);
    dialog.clamp(0);
    assert_eq!(dialog.viewport, None);
    assert_eq!(dialog.hovered_row, None);
}

#[test]
fn tasks_modal_renders_bold_title_row_and_tiny_screen_fallback() {
    let (state, pane) = make_state();
    let dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Tasks);
    let layout = compute_tasks_layout(SCREEN, &state, &dialog, NOW_MS).expect("layout");
    let (lines, buf) = draw(&state, &dialog, SCREEN);
    // 顶边框内首行粗体标题，次行才是标签行。
    let title_row = &lines[usize::from(layout.area.y + 1)];
    let tab_row = &lines[usize::from(layout.area.y + 2)];
    assert!(title_row.contains("OpenClaw"), "{title_row}");
    assert!(!title_row.contains("[Tasks"), "{title_row}");
    assert!(tab_row.contains("[Tasks"), "{tab_row}");
    assert!(
        buf[(layout.area.x + 2, layout.area.y + 1)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD),
        "标题必须加粗"
    );
    // 列表从标题/标签/呼吸行之下开始。
    assert_eq!(layout.list_area.y, layout.area.y + 4);

    // 超小屏仍绘制可见降级提示，绝不隐形吞输入。
    let tiny = Rect::new(0, 0, 20, 8);
    let (tiny_lines, tiny_buf) = draw(&state, &dialog, tiny);
    let joined = tiny_lines.join("\n");
    assert!(joined.contains("Too small (Esc)"), "{joined}");
    assert!(
        tiny_buf[(0, 0)]
            .modifier
            .contains(ratatui::style::Modifier::DIM)
    );
}

#[test]
fn narrow_tasks_modal_keeps_active_tab_visible_and_right_aligns_esc_hint() {
    let (state, pane) = make_state();
    let mut dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Agents);

    // 32×10 最窄模态：完整/紧凑标签都放不下时，激活的第三个标签仍必须占 8 列可见。
    let narrow = Rect::new(0, 0, 32, 10);
    let narrow_layout =
        compute_tasks_layout(narrow, &state, &dialog, NOW_MS).expect("narrow layout");
    assert_eq!(
        narrow_layout.tabs[2].1.width, 8,
        "激活的 Agents 标签在窄宽下仍必须完整可见"
    );
    let (narrow_lines, _) = draw(&state, &dialog, narrow);
    assert!(
        narrow_lines.iter().any(|line| line.contains("[Agents]")),
        "{}",
        narrow_lines.join("\n")
    );

    let screen = Rect::new(0, 0, 80, 24);
    let layout = compute_tasks_layout(screen, &state, &dialog, NOW_MS).expect("layout");
    assert!(
        layout.tabs[2].1.width > 0,
        "激活的 Agents 标签不允许被挤成 0 宽"
    );
    let (lines, _) = draw(&state, &dialog, screen);
    let joined = lines.join("\n");
    assert!(joined.contains("[Agents (1)]"), "{joined}");
    assert!(
        lines.iter().any(|line| line.contains("esc close")),
        "{joined}"
    );

    // 删除确认态：Esc 提示切换为 `esc cancel` 并完整右对齐可见。
    dialog.switch_tab(OpenClawTaskTab::Schedule);
    dialog.confirm_delete_cron_id = Some("c1".into());
    let (lines_cancel, _) = draw(&state, &dialog, screen);
    let joined_cancel = lines_cancel.join("\n");
    assert!(
        lines_cancel.iter().any(|line| line.contains("esc cancel")),
        "{joined_cancel}"
    );
    assert!(!joined_cancel.contains("esc close"), "{joined_cancel}");

    // 展开历史态：Esc 提示切换为 `esc collapse`。
    dialog.confirm_delete_cron_id = None;
    dialog.expanded_cron_job_id = Some("c1".into());
    let (lines_collapse, _) = draw(&state, &dialog, screen);
    assert!(
        lines_collapse
            .iter()
            .any(|line| line.contains("esc collapse")),
        "{}",
        lines_collapse.join("\n")
    );
}
