//! Todo 作用域列表管理视图的事件层集成测试（工具栏、快捷键、滚轮/滚动条、搜索与右键菜单）。

use super::test_support::{demo_terminal, mouse, toolbar_geometry};
use super::*;

#[test]
fn todo_scope_list_mouse_keyboard_wheel_scrollbar_and_menu_wiring() {
    use crate::app::overlay::OverlayTarget;
    use crate::app::state::todo::{TodoScope, TodoViewMode};
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    struct Env {
        state: AppState,
        sessions: HashMap<PaneId, super::super::remote::PaneSession>,
        geo: super::super::session::Geometry,
        config: Config,
        cache: ui::RenderCache,
        dirty: bool,
    }
    impl Env {
        fn ev(&mut self, ev: TerminalEvent) {
            handle_terminal_event(
                ev,
                &mut self.state,
                &mut self.sessions,
                &self.geo,
                &self.config,
                &mut self.cache,
                &mut self.dirty,
            );
        }
        fn key(&mut self, c: KeyCode, m: KeyModifiers) {
            self.ev(TerminalEvent::Key(KeyEvent::new(c, m)));
        }
        fn m(&mut self, k: MouseEventKind, x: u16, y: u16) {
            self.ev(mouse(k, x, y));
        }
    }

    let mut state = demo_terminal();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/todo-ev-a"));
    state.workspaces[0].git = None;
    state.workspace_history.loaded = true;
    let today = state.todo.today_date().to_string();
    let records: Vec<TodoRecord> = (0..30)
        .map(|i| {
            let mut r = TodoRecord::new_on(
                &today,
                format!("h-{i}"),
                TodoStatus::Todo,
                TodoPriority::P1,
                0,
            )
            .with_workspace_key(format!("/tmp/hist-ev-{i:02}"));
            r.id = format!("h-{i}");
            r
        })
        .collect();
    update::apply_todo_list(&mut state, records);
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    let mut env = Env {
        state,
        sessions: HashMap::new(),
        geo,
        config,
        cache: ui::RenderCache::default(),
        dirty: false,
    };
    let (down, drag, up, rdown) = (
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::Down(MouseButton::Right),
    );

    let btn = ui::right_panel::todo::button_rect(
        env.geo.view.right_panel,
        &env.state,
        crate::app::tooltip::TodoButton::List,
    )
    .expect("[≡]");
    env.m(down, btn.x, btn.y);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::ScopeList);
    env.key(KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::Items);
    env.key(KeyCode::Char('l'), KeyModifiers::SUPER);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::ScopeList);

    let bar = ui::right_panel::todo::scope_list::scrollbar(env.geo.view.right_panel, &env.state)
        .expect("sb");
    env.m(MouseEventKind::ScrollDown, bar.track.x - 2, bar.track.y);
    assert!(env.state.todo.scope_list.scroll > 0);
    let bar = ui::right_panel::todo::scope_list::scrollbar(env.geo.view.right_panel, &env.state)
        .expect("sb after scroll");
    env.m(down, bar.thumb.x, bar.thumb.y);
    assert!(env.state.todo.scope_list.scroll_drag.is_some());
    env.m(drag, bar.track.x, bar.track.bottom() - 1);
    env.m(up, bar.track.x, bar.track.bottom() - 1);
    assert!(env.state.todo.scope_list.scroll_drag.is_none());
    let _ = update::set_todo_scope_scroll(&mut env.state, 0, bar.visible);

    let body =
        ui::right_panel::geometry::body_rect(tiling::pane_inner_rect(env.geo.view.right_panel));
    env.m(MouseEventKind::Moved, body.x + 2, body.y + 2);
    assert_eq!(env.state.todo.scope_list.hover, Some(0));
    env.m(rdown, body.x + 2, body.y + 2);
    assert!(
        matches!(env.state.overlay, Some(Overlay::Menu(ref m)) if matches!(m.target, OverlayTarget::TodoScope { scope: TodoScope::Global, .. }))
    );
    update::close_overlay(&mut env.state);

    env.key(KeyCode::Char('h'), KeyModifiers::NONE);
    env.key(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    env.key(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(env.state.todo.scope_list.search.text(), "");
    assert!(env.state.toast.is_some());
    env.m(down, body.x + 2, body.y + 2);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(env.state.todo.active_scope(), &TodoScope::Global);
}

#[test]
fn compact_mode_with_prompt_collapsed_supports_todo_and_scope_list_interactions() {
    use crate::app::overlay::OverlayTarget;
    use crate::app::state::todo::{TodoScope, TodoViewMode};
    use crate::app::state::{CompactPanel, FocusedContainer};
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    let mut state = demo_terminal();
    state.workspaces[0].name = "compact-ws".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/todo-compact-ws"));
    state.workspaces[0].git = None;
    state.workspace_history.loaded = true;
    let today = state.todo.today_date().to_string();
    let records: Vec<TodoRecord> = (0..25)
        .map(|i| {
            let mut r = TodoRecord::new_on(
                &today,
                format!("hc-{i}"),
                TodoStatus::Todo,
                TodoPriority::P1,
                0,
            )
            .with_workspace_key(format!("/tmp/hist-compact-{i:02}"));
            r.id = format!("hc-{i}");
            r
        })
        .collect();
    update::apply_todo_list(&mut state, records);

    // 模拟桌面态曾折叠右栏后进入紧凑模式并切到全屏右栏 Todo。
    state.prompt_collapsed = true;
    state.right_tab = RightTab::Todo;
    state.set_focus(FocusedContainer::Todo);
    assert_eq!(state.compact_panel(), Some(CompactPanel::Right));

    let config = Config::default();
    let geo = super::test_support::geometry(&state, &config, Rect::new(0, 0, 100, 24));
    assert!(geo.view.compact);
    assert_eq!(geo.view.right_panel.width, 100);
    assert!(geo.rects.is_empty());

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    let mut send = |state: &mut AppState, ev| {
        handle_terminal_event(
            ev,
            state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    };

    // 1) 点击 `[≡]` 进入 ScopeList。
    let btn = ui::right_panel::todo::button_rect(
        geo.view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::List,
    )
    .expect("[≡]");
    send(
        &mut state,
        mouse(MouseEventKind::Down(MouseButton::Left), btn.x, btn.y),
    );
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);

    // 2) 悬停与滚轮生效。
    let body = ui::right_panel::geometry::body_rect(tiling::pane_inner_rect(geo.view.right_panel));
    send(
        &mut state,
        mouse(MouseEventKind::Moved, body.x + 2, body.y + 2),
    );
    assert_eq!(state.todo.scope_list.hover, Some(0));

    send(
        &mut state,
        mouse(MouseEventKind::ScrollDown, body.x + 2, body.y + 2),
    );
    assert!(state.todo.scope_list.scroll > 0);

    // 3) ScopeList 滚动条 thumb 拖拽有效。
    let bar = ui::right_panel::todo::scope_list::scrollbar(geo.view.right_panel, &state)
        .expect("compact scope_list scrollbar");
    send(
        &mut state,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            bar.thumb.x,
            bar.thumb.y,
        ),
    );
    assert!(state.todo.scope_list.scroll_drag.is_some());
    send(
        &mut state,
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            bar.track.x,
            bar.track.bottom() - 1,
        ),
    );
    send(
        &mut state,
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            bar.track.x,
            bar.track.bottom() - 1,
        ),
    );
    assert!(state.todo.scope_list.scroll_drag.is_none());
    let _ = update::set_todo_scope_scroll(&mut state, 0, bar.visible);

    // 4) 搜索框拖拽选中与释放不提前丢失。
    let _ = update::apply_todo_scope_search(
        &mut state,
        &crate::app::actions::EditorCommand::InsertText("compact".into()),
    );
    send(
        &mut state,
        mouse(MouseEventKind::Down(MouseButton::Left), body.x + 2, body.y),
    );
    assert!(state.todo_input_drag);
    send(
        &mut state,
        mouse(MouseEventKind::Drag(MouseButton::Left), body.x + 6, body.y),
    );
    assert!(state.todo.scope_list.search.has_selection());
    send(
        &mut state,
        mouse(MouseEventKind::Up(MouseButton::Left), body.x + 6, body.y),
    );
    assert!(!state.todo_input_drag);
    let _ = update::clear_todo_scope_search(&mut state);

    // 5) 右键作用域行打开管理菜单。
    send(
        &mut state,
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            body.x + 2,
            body.y + 2,
        ),
    );
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m))
            if matches!(m.target, OverlayTarget::TodoScope { scope: TodoScope::Global, .. })
    ));
    update::close_overlay(&mut state);

    // 6) 左键点击作用域行切入对应作用域并回到 Items 视图。
    send(
        &mut state,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x + 2,
            body.y + 2,
        ),
    );
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
}

#[test]
fn mouse_click_scope_shortcut_buttons_switches_scope_only_in_items_mode() {
    use crate::app::state::todo::{TodoScope, TodoScopeMode, TodoViewMode};
    use crate::app::tooltip::TodoButton;
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    let mut state = demo_terminal();
    let ws_path = PathBuf::from("/tmp/todo-scope-click-e2e");
    state.workspaces[0].name = "click-e2e".into();
    state.workspaces[0].cwd = Some(ws_path.clone());
    state.workspaces[0].git = None;

    let today = state.todo.today_date().to_string();
    let ws_record = TodoRecord::new_on(&today, "ws-item", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_path.to_string_lossy().as_ref());
    let global_record =
        TodoRecord::new_on(&today, "global-item", TodoStatus::Todo, TodoPriority::P1, 0);
    update::apply_todo_list(&mut state, vec![ws_record, global_record]);

    let (config, geo) = toolbar_geometry(&mut state);
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    assert_eq!(
        *state.todo.active_scope(),
        TodoScope::Workspace(ws_path.clone())
    );
    assert_eq!(state.todo.items()[0].text, "ws-item");

    let global_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Global)
            .expect("[global] visible");
    let current_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Current)
            .expect("[cur] visible");
    let list_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::List)
            .expect("[≡] visible");

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1) Items 模式下点击 `[global]`：切到 Global (PinnedGlobal)。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            global_rect.x + 1,
            global_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(*state.todo.active_scope(), TodoScope::Global);
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::PinnedGlobal);
    assert_eq!(state.todo.items()[0].text, "global-item");

    // 2) Items 模式下点击 `[cur]`：切回当前工作区 (FollowWorkspace)。
    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            current_rect.x + 1,
            current_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(
        *state.todo.active_scope(),
        TodoScope::Workspace(ws_path.clone())
    );
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::FollowWorkspace);
    assert_eq!(state.todo.items()[0].text, "ws-item");

    // 3) 切入 ScopeList 模式后，点击原 `[global]` / `[cur]` 坐标不得触发作用域切换。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            list_rect.x,
            list_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert!(
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Global)
            .is_none()
    );
    assert!(
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Current)
            .is_none()
    );

    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            global_rect.x + 1,
            global_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty);
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert_eq!(*state.todo.active_scope(), TodoScope::Workspace(ws_path));

    // 再以 Global 为当前作用域进入 ScopeList，点击原 `[cur]` 坐标同样不切换作用域。
    assert!(update::enter_todo_scope(&mut state, TodoScope::Global));
    assert!(update::toggle_todo_scope_list(&mut state));
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);

    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            current_rect.x + 1,
            current_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty);
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert_eq!(*state.todo.active_scope(), TodoScope::Global);
}

#[test]
fn mouse_click_disabled_todo_buttons_keeps_panes_focus_while_toolbar_gap_focuses_todo() {
    use crate::app::state::FocusedContainer;
    use crate::app::tooltip::TodoButton;

    let mut state = demo_terminal();
    state.workspaces[0].cwd = None;
    state.workspaces[0].git = None;
    update::apply_todo_list(&mut state, vec![]);
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    state.set_focus(FocusedContainer::Panes);
    assert!(!update::todo_button_enabled(&state, TodoButton::Current));
    assert!(!update::todo_button_enabled(&state, TodoButton::Sort));

    let cur_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Current)
            .expect("[cur] rect visible");
    let sort_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Sort)
            .expect("[sort] rect visible");
    let global_rect =
        ui::right_panel::todo::button_rect(geo.view.right_panel, &state, TodoButton::Global)
            .expect("[global] rect visible");

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1) 无路径工作区点击禁用的 `[cur]`：保持 Panes 焦点且 dirty == false。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cur_rect.x + 1,
            cur_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty, "点击禁用 [cur] 不得置脏");
    assert_eq!(state.focus(), FocusedContainer::Panes);
    assert!(!state.todo_focused());

    // 2) 空列表点击禁用的 `[sort]`：保持 Panes 焦点且 dirty == false。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            sort_rect.x + 1,
            sort_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty, "点击禁用 [sort] 不得置脏");
    assert_eq!(state.focus(), FocusedContainer::Panes);
    assert!(!state.todo_focused());

    // 3) 点击工具栏按钮间空白仍会聚焦 Todo。
    let gap_x = global_rect.right();
    assert!(gap_x < cur_rect.x);
    assert_eq!(
        ui::right_panel::todo::button_at(geo.view.right_panel, &state, gap_x, global_rect.y),
        None
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            gap_x,
            global_rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty, "点击工具栏空白应聚焦 Todo 并置脏");
    assert_eq!(state.focus(), FocusedContainer::Todo);
    assert!(state.todo_focused());
}
