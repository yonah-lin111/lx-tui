//! Todo 作用域列表管理视图测试：置顶 Global、去重、`(closed)` 过滤、`open/total` 计数、
//! 搜索、滚动条与坐标命中、工具栏隐藏、`[/]` 与底边框切换及双态 Tooltip。

use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use super::*;
use crate::app::actions::EditorCommand;
use crate::app::state::todo::{TodoScope, TodoViewMode};
use crate::app::state::{
    AppState, FocusedContainer, RightTab, Workspace, WorkspaceGit, WorkspaceHistoryEntry,
};
use crate::app::tooltip::{TodoButton, TooltipTarget};
use crate::app::update::{
    apply_todo_scope_search, build_todo_scope_rows, enter_todo_scope, set_todo_scope_hover,
    toggle_todo_scope_list,
};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

const SCREEN: Rect = Rect::new(0, 0, 110, 22);

fn render_panel(state: &AppState, area: Rect) -> (Buffer, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(60, 22)).expect("test backend");
    let mut cursor = None;
    terminal
        .draw(|frame| cursor = super::super::render(frame, area, state))
        .expect("draw todo panel");
    (terminal.backend().buffer().clone(), cursor)
}

fn render_screen(state: &AppState) -> Buffer {
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        Terminal::new(TestBackend::new(SCREEN.width, SCREEN.height)).expect("backend");
    terminal
        .draw(|frame| crate::ui::render(frame, state, &config))
        .expect("draw screen");
    terminal.backend().buffer().clone()
}

fn view_for(state: &AppState) -> crate::ui::layout::ViewLayout {
    crate::ui::layout::compute(
        SCREEN,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    )
}

fn row_str(buf: &Buffer, x0: u16, x1: u16, y: u16) -> String {
    (x0..x1).map(|x| buf[(x, y)].symbol()).collect()
}

fn seeded_todo(id: &str, ws_key: &str, date: &str, status: TodoStatus, pos: i64) -> TodoRecord {
    let mut r =
        TodoRecord::new_on(date, id, status, TodoPriority::P1, pos).with_workspace_key(ws_key);
    r.id = id.to_string();
    r
}

#[test]
fn scope_list_pins_global_dedups_open_workspaces_and_includes_nonempty_closed_history() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.set_focus(FocusedContainer::Todo);

    // 1) repo-a 主工作区 + 同仓库 linked worktree（必须合并去重为 1 条 `repo-a`）。
    let repo_a = PathBuf::from("/tmp/repo-a");
    let repo_a_wt = PathBuf::from("/tmp/repo-a/.worktrees/feat");
    let repo_b = PathBuf::from("/tmp/repo-b");
    state.workspaces[0].name = "repo-a".into();
    state.workspaces[0].cwd = Some(repo_a.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_a.clone(),
        checkout_path: repo_a.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });

    let mut ws_wt = Workspace::single_terminal("feat".into(), Some(repo_a_wt.clone()));
    ws_wt.git = Some(WorkspaceGit {
        repo_root: repo_a.clone(),
        checkout_path: repo_a_wt,
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces.push(ws_wt);

    let ws_b = Workspace::single_terminal("repo-b".into(), Some(repo_b.clone()));
    state.workspaces.push(ws_b);

    // 2) 历史工作区：一个空（不得出现），一个有 todo（必须出现且带 closed）。
    state.workspace_history.loaded = true;
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "closed-empty".into(),
            path: PathBuf::from("/tmp/closed-empty"),
            exists: false,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "closed-proj".into(),
            path: PathBuf::from("/tmp/closed-proj"),
            exists: false,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
    ];

    // 3) 注入跨日期 todo + 一个未在 history 中记录的孤立 DB 工作区（也应以 basename + closed 展示）。
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        seeded_todo("a1", "/tmp/repo-a", &today, TodoStatus::Todo, 0),
        seeded_todo("a2", "/tmp/repo-a", "2026-10-01", TodoStatus::Done, 0),
        seeded_todo("c1", "/tmp/closed-proj", &today, TodoStatus::InProgress, 0),
        seeded_todo("c2", "/tmp/closed-proj", &today, TodoStatus::Done, 1),
        seeded_todo("o1", "/tmp/orphan-ws", &today, TodoStatus::Todo, 0),
    ]);
    assert!(
        state
            .todo
            .select_scope(TodoScope::Workspace(repo_a.clone()))
    );
    assert!(toggle_todo_scope_list(&mut state));
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);

    let rows = build_todo_scope_rows(&state);
    assert_eq!(
        rows.len(),
        5,
        "Global + repo-a + repo-b + closed-proj + orphan-ws"
    );
    assert_eq!(rows[0].scope, TodoScope::Global);
    assert_eq!(rows[0].label, "Global");
    assert!(!rows[0].closed);
    assert_eq!((rows[0].open_count, rows[0].total_count), (0, 0));

    assert_eq!(rows[1].scope, TodoScope::Workspace(repo_a));
    assert_eq!(rows[1].label, "repo-a");
    assert!(rows[1].current);
    assert!(!rows[1].closed);
    assert_eq!((rows[1].open_count, rows[1].total_count), (1, 2));

    assert_eq!(rows[2].scope, TodoScope::Workspace(repo_b));
    assert_eq!((rows[2].open_count, rows[2].total_count), (0, 0));

    assert_eq!(
        rows[3].scope,
        TodoScope::Workspace(PathBuf::from("/tmp/closed-proj"))
    );
    assert!(rows[3].closed);
    assert_eq!((rows[3].open_count, rows[3].total_count), (1, 2));

    assert_eq!(
        rows[4].scope,
        TodoScope::Workspace(PathBuf::from("/tmp/orphan-ws"))
    );
    assert_eq!(rows[4].label, "orphan-ws");
    assert!(rows[4].closed);
    assert_eq!((rows[4].open_count, rows[4].total_count), (1, 1));

    // 4) 渲染校验：工具栏仅有 `[/]`，无 `[+]`/`[sort]`；分割线无日期/周跨度；搜索占位与各行正确渲染。
    let area = Rect::new(0, 0, 44, 14);
    let (buf, cursor) = render_panel(&state, area);
    let body = super::super::body_rect(area);
    assert_eq!(cursor.map(|(_, y)| y), Some(body.y), "搜索框返回硬件光标");

    let toolbar = crate::ui::right_panel::geometry::toolbar_rect(area).expect("toolbar");
    let toolbar_line = row_str(&buf, toolbar.x, toolbar.right(), toolbar.y);
    assert!(toolbar_line.starts_with("[/]"));
    assert!(!toolbar_line.contains("[+]"));
    assert!(!toolbar_line.contains("[sort]"));

    let divider = crate::ui::right_panel::geometry::divider_rect(area).expect("divider");
    let divider_line = row_str(&buf, divider.x, divider.right(), divider.y);
    assert!(
        divider_line.chars().all(|ch| ch == '─'),
        "列表态工具栏下分割线纯横线: {divider_line:?}"
    );

    let search_line = row_str(&buf, body.x, body.right(), body.y);
    assert!(search_line.contains(text::TODO_SCOPE_SEARCH_PLACEHOLDER));

    let row0 = row_str(&buf, body.x, body.right(), body.y + 2);
    let row1 = row_str(&buf, body.x, body.right(), body.y + 3);
    let row3 = row_str(&buf, body.x, body.right(), body.y + 5);
    assert!(row0.contains("Global") && row0.ends_with("0/0"), "{row0:?}");
    assert!(
        row1.starts_with("❯ repo-a ●") && row1.ends_with("1/2"),
        "当前高亮与 ● 标记: {row1:?}"
    );
    assert!(
        row3.contains("closed-proj (closed)") && row3.ends_with("1/2"),
        "{row3:?}"
    );

    // 验证当前作用域 `●` 标记使用 accent（Cyan + BOLD）。
    let mark_x = body.x + "❯ repo-a ".chars().count() as u16;
    let mark_cell = &buf[(mark_x, body.y + 3)];
    assert_eq!(mark_cell.symbol(), "●");
    assert_eq!(mark_cell.fg, Color::Cyan);
    assert!(mark_cell.modifier.contains(Modifier::BOLD));
}

#[test]
fn scope_list_search_filters_rows_and_shows_empty_placeholder() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.workspaces[0].name = "alpha-app".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/work/alpha-app"));
    state.workspaces[0].git = None;
    state.workspace_history.loaded = true;
    state.todo.replace(vec![seeded_todo(
        "c1",
        "/archive/beta-tool",
        state.todo.today_date(),
        TodoStatus::Todo,
        0,
    )]);
    assert!(toggle_todo_scope_list(&mut state));

    // 输入 `"beta"` 仅保留 `/archive/beta-tool`，连 `Global` 一并参与过滤。
    for ch in "beta".chars() {
        assert!(apply_todo_scope_search(
            &mut state,
            &EditorCommand::InsertChar(ch)
        ));
    }
    let rows = build_todo_scope_rows(&state);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "beta-tool");

    // 输入 `"/work/"` 命中工作区路径子串。
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::SelectAll
    ));
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::InsertText("/work/".into())
    ));
    let rows = build_todo_scope_rows(&state);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "alpha-app");

    // 无命中时居中显示 `no matching workspaces` 且 `row_at` 返回 None。
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::SelectAll
    ));
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::InsertText("zzz-none".into())
    ));
    assert!(build_todo_scope_rows(&state).is_empty());

    let area = Rect::new(0, 0, 40, 12);
    let (buf, _) = render_panel(&state, area);
    let body = super::super::body_rect(area);
    let empty_row = row_str(&buf, body.x, body.right(), body.y + 2);
    assert!(empty_row.contains(text::TODO_SCOPE_NO_MATCHES));
    assert_eq!(row_at(area, &state, body.x + 2, body.y + 2), None);
}

#[test]
fn scope_list_hover_selection_scrollbar_and_hit_testing() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.set_focus(FocusedContainer::Todo);
    state.workspace_history.loaded = true;
    let today = state.todo.today_date().to_string();
    let records: Vec<TodoRecord> = (0..12)
        .map(|i| {
            seeded_todo(
                &format!("t-{i}"),
                &format!("/tmp/hist-{i:02}"),
                &today,
                TodoStatus::Todo,
                0,
            )
        })
        .collect();
    state.todo.replace(records);
    assert!(toggle_todo_scope_list(&mut state));

    let area = Rect::new(0, 0, 42, 12);
    let vis = visible_rows(area);
    assert_eq!(vis, 6);
    let bar = scrollbar(area, &state).expect("14 rows > 6 visible should show scrollbar");
    assert_eq!(bar.total, 14);
    assert_eq!(bar.visible, 6);

    let body = super::super::body_rect(area);
    // 命中约束：搜索框行、分割线行与滚动条列均不命中作用域行。
    assert_eq!(row_at(area, &state, body.x + 2, body.y), None);
    assert_eq!(row_at(area, &state, body.x + 2, body.y + 1), None);
    assert_eq!(row_at(area, &state, bar.track.x, body.y + 2), None);
    assert_eq!(row_at(area, &state, body.x + 2, body.y + 2), Some(0));

    // 搜索框文字列点击换算：前缀 `> ` 不命中，输入起始列命中 0。
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::InsertText("hist".into())
    ));
    assert_eq!(search_char_at(area, &state, body.x, body.y), None);
    assert_eq!(search_char_at(area, &state, body.x + 1, body.y), None);
    assert_eq!(search_char_at(area, &state, body.x + 2, body.y), Some(0));
    assert_eq!(search_char_at(area, &state, body.x + 4, body.y), Some(2));
    assert_eq!(search_drag_char_at(area, &state, body.x), Some(0));

    // 清空搜索词后验证 hover 样式（铺 selection 背景）与选中行（仅 `❯` 不铺 selection 背景）。
    assert!(apply_todo_scope_search(&mut state, &EditorCommand::Escape));
    assert!(set_todo_scope_hover(&mut state, Some(1)));
    let (buf, _) = render_panel(&state, area);
    let sel_bg = style::selection().bg.expect("selection bg");
    assert_ne!(
        buf[(body.x, body.y + 2)].bg,
        sel_bg,
        "选中行只显示 ❯ 标记，不铺 selection 背景"
    );
    assert_eq!(buf[(body.x, body.y + 2)].symbol(), "❯");
    assert_eq!(
        buf[(body.x + 2, body.y + 3)].bg,
        sel_bg,
        "悬停行铺满 selection 背景"
    );
}

#[test]
fn scope_list_tooltips_and_bottom_border_switch_between_views() {
    let mut state = AppState::demo();
    state.prompt_width = 48;
    state.right_tab = RightTab::Todo;
    state.workspaces[0].name = "lx-tui".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/lx-tui"));
    state.workspaces[0].git = None;
    let view = view_for(&state);

    // 1) Items 视图：包含 List / Global / Current / New / Sort 与日期周带 tooltip。
    let items_targets = crate::ui::tooltip::targets(&view, &state, SCREEN);
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::List))
    );
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Global))
    );
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Current))
    );
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::New))
    );
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Sort))
    );
    assert!(
        items_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoDayPrev)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::TodoButton(TodoButton::List), &state),
        text::TODO_TOOLTIP_LIST
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::TodoButton(TodoButton::Global), &state),
        text::TODO_TOOLTIP_GLOBAL
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::TodoButton(TodoButton::Current), &state),
        text::TODO_TOOLTIP_CURRENT
    );

    // 2) ScopeList 视图：仅保留 List (`back to todos (^l)`)，隐藏 Global/Current/New/Sort 与周带 tooltip。
    assert!(toggle_todo_scope_list(&mut state));
    let list_targets = crate::ui::tooltip::targets(&view, &state, SCREEN);
    assert!(
        list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::List))
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Global))
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Current))
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::New))
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoButton(TodoButton::Sort))
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoDayPrev)
    );
    assert!(
        !list_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoWeekPrev)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::TodoButton(TodoButton::List), &state),
        text::TODO_TOOLTIP_BACK
    );

    // 3) 整屏渲染底边框：当前作用域为 Global 时显示 Global；切入 open workspace 后显示 lx-tui。
    let bottom_y = view.right_panel.bottom() - 1;
    let buf_global = render_screen(&state);
    let bottom_global = row_str(
        &buf_global,
        view.right_panel.x,
        view.right_panel.right(),
        bottom_y,
    );
    assert!(bottom_global.contains("Global"), "{bottom_global:?}");

    assert!(enter_todo_scope(
        &mut state,
        TodoScope::Workspace(PathBuf::from("/tmp/lx-tui"))
    ));
    let buf_ws = render_screen(&state);
    let bottom_ws = row_str(
        &buf_ws,
        view.right_panel.x,
        view.right_panel.right(),
        bottom_y,
    );
    assert!(bottom_ws.contains("lx-tui"), "{bottom_ws:?}");
}

#[test]
fn search_hit_returns_none_when_panel_height_hides_header() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    assert!(toggle_todo_scope_list(&mut state));
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::InsertText("abc".into())
    ));

    for height in 0..=4u16 {
        let tiny = Rect::new(0, 0, 40, height);
        let body = super::super::body_rect(tiny);
        assert_eq!(
            search_char_at(tiny, &state, body.x + 2, body.y),
            None,
            "height={height} 时 todo::render 跳过绘制，搜索框点击不得命中"
        );
        assert_eq!(
            search_drag_char_at(tiny, &state, body.x + 2),
            None,
            "height={height} 时 todo::render 跳过绘制，搜索框拖拽不得命中"
        );
    }

    let visible_header = Rect::new(0, 0, 40, 5);
    let body = super::super::body_rect(visible_header);
    assert_eq!(
        search_char_at(visible_header, &state, body.x + 2, body.y),
        Some(0)
    );
    assert_eq!(
        search_drag_char_at(visible_header, &state, body.x + 2),
        Some(0)
    );
}
