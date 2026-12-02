//! Move todo 弹窗的事件流集成测试：右键菜单入口、模式切换、搜索框选区、双击移动、滚轮与滚动条拖拽。

use super::test_support::*;
use super::*;

use crate::app::overlay::{MenuCommand, MoveTodoMode, Overlay};
use crate::app::state::Workspace;
use crate::app::state::todo::{TodoScope, TodoViewMode};
use crate::db::todo::{TodoRecord, TodoStatus};
use crate::event::session::Geometry;

fn todo_move_state(
    path_a: &str,
    path_b: &str,
    extra_closed: usize,
) -> (AppState, Config, Geometry) {
    let mut state = demo_terminal();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from(path_a));
    state.workspaces[0].git = None;
    let mut ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from(path_b)));
    ws_b.name_is_manual = true;
    state.workspaces.push(ws_b);
    state.workspace_history.loaded = true;
    state.workspace_history.entries = (0..extra_closed)
        .map(|i| crate::app::state::WorkspaceHistoryEntry {
            name: format!("closed-{i}"),
            path: PathBuf::from(format!("/lx-ev-closed-{i}")),
            exists: true,
            name_is_manual: true,
            position: i as i64,
            trusted: true,
            git: None,
            remote_host_id: None,
        })
        .collect();
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    let mut r1 = TodoRecord::new("first", TodoStatus::Todo, 0)
        .with_workspace_key(path_a)
        .with_group_id(Some("grp-ev".into()));
    r1.id = "ev-1".into();
    let mut r2 = TodoRecord::new("second", TodoStatus::Todo, 1)
        .with_workspace_key(path_a)
        .with_group_id(Some("grp-ev".into()));
    r2.id = "ev-2".into();
    update::apply_todo_list(&mut state, vec![r1, r2]);
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 14));
    (state, config, geo)
}

#[test]
fn right_click_move_to_opens_dialog_toggles_mode_drags_search_and_double_clicks_to_move() {
    let path_a = "/lx-ev-move-a";
    let path_b = "/lx-ev-move-b";
    let (mut state, config, geo) = todo_move_state(path_a, path_b, 0);
    let list_rect = ui::right_panel::todo::effective_list_rect(geo.view.right_panel, &state);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1) 右键第 0 条 Todo 打开条目菜单，验证 MoveTodo 位于 CycleTodoPriority 与 DeleteTodo 之间。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            list_rect.x + 2,
            list_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let move_rect = {
        let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
            panic!("expected todo item menu");
        };
        let pos = menu
            .commands
            .iter()
            .position(|c| *c == MenuCommand::MoveTodo)
            .expect("MoveTodo present");
        assert_eq!(menu.commands[pos - 1], MenuCommand::CycleTodoPriority);
        assert_eq!(menu.commands[pos + 1], MenuCommand::DeleteTodo);
        ui::overlay::menu_layout(&state, geo.screen, menu).item_rects[pos]
    };

    // 2) 点击 Move to... 打开 MoveTodo 模态弹窗。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            move_rect.x + 1,
            move_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let shell = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo dialog opened");
        };
        assert_eq!(dialog.group, Some(("grp-ev".into(), 2)));
        assert_eq!(dialog.mode, MoveTodoMode::SingleItem);
        ui::overlay::move_todo_shell(geo.screen, dialog).expect("shell")
    };

    // 3) 鼠标点击 Entire group (2) 与 This item 切换模式。
    let (single_rect, group_rect) = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo");
        };
        ui::overlay::move_todo_mode_rects(&shell, dialog).expect("mode rects")
    };
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            group_rect.x + 1,
            group_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if d.mode == MoveTodoMode::EntireGroup
    ));
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            single_rect.x + 1,
            single_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if d.mode == MoveTodoMode::SingleItem
    ));

    // 4) 搜索框输入 + 鼠标点击拖拽选区。
    for ch in ['w', 's', '-', 'b'] {
        handle_terminal_event(
            TerminalEvent::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    let search = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo");
        };
        ui::overlay::move_todo_search_rect(&shell, dialog).expect("search rect")
    };
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            search.x + 2,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            search.x + 6,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            search.x + 6,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .overlay
            .as_ref()
            .and_then(Overlay::input)
            .is_some_and(|i| i.has_selection()),
        "搜索框鼠标拖选生效"
    );

    // 5) 双击候选行 ws-b 立即确认移动并关闭弹窗，Toast 落右侧面板。
    let row0 = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo");
        };
        let rows_rect = ui::overlay::move_todo_rows_rect(&shell, dialog).expect("rows");
        (rows_rect.x + 1, rows_rect.y)
    };
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), row0.0, row0.1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        matches!(state.overlay, Some(Overlay::MoveTodo(_))),
        "单击仅选中"
    );
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), row0.0, row0.1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none(), "双击立即完成移动并关闭弹窗");
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(state.todo.items().len(), 1);
    assert_eq!(state.todo.items()[0].id, "ev-2");
    assert_eq!(
        state.toast.as_ref().and_then(|t| t.anchor),
        Some(state.prompt.id())
    );
    assert!(
        state
            .todo
            .scope_counts()
            .contains_key(&TodoScope::Workspace(PathBuf::from(path_b)))
    );
}

#[test]
fn move_todo_wheel_scrollbar_drag_and_cancel_work_cleanly() {
    let path_a = "/lx-ev-scroll-a";
    let path_b = "/lx-ev-scroll-b";
    let (mut state, config, geo) = todo_move_state(path_a, path_b, 12);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    assert!(update::open_move_todo_dialog(
        &mut state,
        "ev-1".to_string()
    ));
    let (shell, bar) = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo");
        };
        let shell = ui::overlay::move_todo_shell(geo.screen, dialog).expect("shell");
        let bar = ui::overlay::move_todo_scrollbar(&shell, dialog).expect("scrollbar");
        (shell, bar)
    };

    // 滚轮向下滚动视口但不改高亮。
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            shell.area.x + 2,
            shell.area.y + 5,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    match state.overlay.as_ref() {
        Some(Overlay::MoveTodo(dialog)) => {
            assert_eq!(dialog.selected, 0);
            assert!(dialog.viewport.is_some_and(|v| v > 0));
        }
        other => panic!("expected MoveTodo, got {other:?}"),
    }

    // 滚动条 thumb 按下 -> 拖拽到底部 -> 松开清 scroll_drag。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            bar.track.x,
            bar.thumb.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if d.scroll_drag.is_some()
    ));
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            bar.track.x,
            bar.track.bottom() - 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let after_drag = match state.overlay.as_ref() {
        Some(Overlay::MoveTodo(d)) => d.viewport,
        _ => None,
    };
    assert!(after_drag.is_some_and(|v| v > 0));
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            bar.track.x,
            bar.track.bottom() - 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if d.scroll_drag.is_none()
    ));

    // 点击弹窗外部关闭，且未修改 Todo 列表。
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none());
    assert_eq!(state.todo.items().len(), 2);
}
