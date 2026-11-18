//! 单元测试：全局按钮命中、锚点几何与渲染。

use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

use super::*;
use crate::app::prompt::PromptMode;
use crate::app::tooltip::{BlockButtonKind, TOOLTIP_DELAY, TemplateButtonKind, Tooltip};
use crate::ui::right_panel::prompt::geometry;

/// 测试屏幕矩形（与 `view_for` 一致）。
const SCREEN: Rect = Rect::new(0, 0, 100, 24);

fn view_for(state: &AppState) -> ViewLayout {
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

fn pane_rects(state: &AppState, view: &ViewLayout) -> Vec<(PaneId, Rect)> {
    crate::tiling::pane_rects(
        &state.active_tab().layout,
        view.main_content,
        crate::ui::test_support::desktop_config().min_pane_width,
        crate::ui::test_support::desktop_config().min_pane_height,
    )
}

/// 渲染一帧并返回缓冲。
fn render_buffer(state: &AppState) -> ratatui::buffer::Buffer {
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        Terminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    if let Err(error) = terminal.draw(|frame| crate::ui::render(frame, state, &config)) {
        panic!("draw failed: {error}");
    }
    terminal.backend().buffer().clone()
}

fn collapse_area(view: &ViewLayout, target: ui::CollapseTarget) -> Rect {
    ui::collapse_buttons(view, false)
        .into_iter()
        .find(|button| button.target == target)
        .expect("collapse button visible")
        .area
}

#[test]
fn hits_collapse_buttons_and_misses_content() {
    let state = AppState::demo();
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let area = collapse_area(&view, ui::CollapseTarget::Sidebar);
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, area.x + 1, area.y),
        Some(TooltipTarget::CollapseSidebar)
    );
    let pane_point = (view.main_content.x + 2, view.main_content.y + 2);
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, pane_point.0, pane_point.1),
        None
    );
}

#[test]
fn hits_swap_prompt_button() {
    let state = AppState::demo();
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let button = ui::swap_button(&view).expect("swap button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, button.x, button.y),
        Some(TooltipTarget::SwapPromptSide)
    );
}

#[test]
fn hits_pane_toggle_add_workspace_tab_bar_and_exit() {
    let state = AppState::demo();
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let pane = state.active_tab().layout.focus();
    let toggle = main_content::toggle_button(
        rects
            .iter()
            .find(|(id, _)| *id == pane)
            .expect("focused pane has rect")
            .1,
    )
    .expect("toggle button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, toggle.x, toggle.y),
        Some(TooltipTarget::PaneToggle(pane))
    );

    let add_workspace = left_panel::add_workspace_button(&view).expect("add workspace visible");
    assert_eq!(
        target_at(
            &view,
            &state,
            &rects,
            SCREEN,
            add_workspace.x + 1,
            add_workspace.y
        ),
        Some(TooltipTarget::AddWorkspace)
    );

    let bar = tab_bar::layout(&view, state.active_workspace(), state.tab_scroll);
    let add = bar.add.expect("add tab visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, add.x, add.y),
        Some(TooltipTarget::AddTab)
    );
    let exit = ui::exit_button(&view).expect("exit visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, exit.x + 1, exit.y),
        Some(TooltipTarget::Exit)
    );
}

#[test]
fn hits_prompt_toolbar_and_pin_but_not_when_collapsed() {
    let mut state = AppState::demo();
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let undo = geometry::prompt_toolbar_button_rect(
        view.right_panel,
        geometry::PromptToolbarButton::Undo,
        PromptMode::Editor,
        Some("1/2"),
    )
    .expect("undo button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, undo.x, undo.y),
        Some(TooltipTarget::PromptUndo)
    );
    let pin = ui::prompt_pin_button(view.right_panel, state.prompt_pinned.is_some())
        .expect("pin button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, pin.x, pin.y),
        Some(TooltipTarget::PromptPin)
    );

    state.prompt_collapsed = true;
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    assert!(
        targets(&view, &state, &rects, SCREEN)
            .iter()
            .all(|(target, _)| !matches!(
                target,
                TooltipTarget::PromptUndo
                    | TooltipTarget::PromptRedo
                    | TooltipTarget::PromptSave
                    | TooltipTarget::PromptPin
            )),
        "折叠后 prompt 按钮不参与命中"
    );
}

#[test]
fn rect_prefers_below_and_flips_above_last_row() {
    let screen = Rect::new(0, 0, 100, 24);
    let hint = "new tab";
    let title = text::TOOLTIP_TITLE;
    let below = rect(screen, Rect::new(10, 5, 6, 1), title, hint).expect("rect resolves");
    assert_eq!(below, Rect::new(10, 6, 11, 3));
    let above = rect(screen, Rect::new(10, 23, 6, 1), title, hint).expect("rect resolves");
    assert_eq!(above.y, 20);
    assert!(above.bottom() <= screen.bottom());
}

#[test]
fn rect_clamps_to_screen_right() {
    let screen = Rect::new(0, 0, 100, 24);
    let hint = "scroll tabs right";
    let area =
        rect(screen, Rect::new(94, 0, 6, 1), text::TOOLTIP_TITLE, hint).expect("rect resolves");
    assert_eq!(area.width, 21);
    assert_eq!(area.x, 79);
    assert_eq!(area.right(), screen.right());
}

#[test]
fn render_skips_until_visible_then_paints_panel_and_hint() {
    let mut state = AppState::demo();
    let now = Instant::now();
    let view = view_for(&state);
    let anchor = collapse_area(&view, ui::CollapseTarget::Sidebar);
    let hint = text::tooltip_hint(TooltipTarget::CollapseSidebar, &state);
    let area =
        rect(Rect::new(0, 0, 100, 24), anchor, text::TOOLTIP_TITLE, hint).expect("rect resolves");

    state.tooltip = Some(Tooltip::new(TooltipTarget::CollapseSidebar, now));
    let buffer = render_buffer(&state);
    let row_before: String = (area.x + 1..area.right() - 1)
        .map(|x| buffer[(x, area.y + 1)].symbol())
        .collect();
    assert!(
        !row_before.contains(hint),
        "未到显示时刻不绘制: {row_before:?}"
    );

    assert!(crate::app::update::tick(&mut state, now + TOOLTIP_DELAY));
    let buffer = render_buffer(&state);
    assert_eq!(buffer[(area.x, area.y)].symbol(), "┌");
    assert_eq!(buffer[(area.right() - 1, area.y + 1)].symbol(), "│");
    assert_eq!(buffer[(area.x, area.y)].bg, Color::Reset);
    assert_eq!(buffer[(area.x + 1, area.y + 1)].bg, Color::Reset);
    let row: String = (area.x + 1..area.right() - 1)
        .map(|x| buffer[(x, area.y + 1)].symbol())
        .collect();
    assert!(row.contains(hint), "正文包含提示文案：{row:?}");
}

#[test]
fn referenced_menu_has_no_tooltip_targets_and_search_copy_path_arms() {
    use crate::app::overlay::TextInput;
    use crate::app::overlay::{
        Overlay, ReferencedFolderMenu, ReferencedFolderMenuRow, ReferencedFolderSearch,
    };
    use std::path::PathBuf;
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::ReferencedFolderMenu(ReferencedFolderMenu {
        anchor: (10, 4),
        key: Some(PathBuf::from("/repo")),
        rows: vec![
            ReferencedFolderMenuRow::Folder {
                id: 1,
                path: PathBuf::from("/tmp/alpha"),
            },
            ReferencedFolderMenuRow::Add,
        ],
        selected: 0,
        hover: None,
        viewport: None,
    }));
    let menu = match state.overlay.as_ref() {
        Some(Overlay::ReferencedFolderMenu(menu)) => menu,
        _ => panic!("menu"),
    };
    // 目录弹窗已无边框按钮：行上不再提示。
    let layout = ui::overlay::referenced_menu_layout(SCREEN, menu);
    let row = layout.rows[0];
    assert_eq!(
        target_at(&view_for(&state), &state, &[], SCREEN, row.x, row.y),
        None
    );

    let mut state = AppState::demo();
    state.overlay = Some(Overlay::ReferencedFolderSearch(ReferencedFolderSearch {
        anchor: (0, 0),
        folder: 1,
        key: Some(PathBuf::from("/repo")),
        root: PathBuf::from("/tmp/alpha"),
        initial_root: PathBuf::from("/tmp/alpha"),
        stack: Vec::new(),
        query: TextInput::new(""),
        entries: Vec::new(),
        items: Vec::new(),
        scan_truncated: false,
        truncated: false,
        selected: 0,
        viewport: None,
        loading: false,
        failed: false,
        request: Some(1),
    }));
    let search = match state.overlay.as_ref() {
        Some(Overlay::ReferencedFolderSearch(search)) => search,
        _ => panic!("search"),
    };
    let layout = ui::overlay::referenced_search_layout(SCREEN, search).expect("layout");
    assert_eq!(
        target_at(
            &view_for(&state),
            &state,
            &[],
            SCREEN,
            layout.copy_path.x,
            layout.copy_path.y
        ),
        Some(TooltipTarget::ReferencedSearchCopyPath)
    );
}

#[test]
fn render_skips_while_overlay_open() {
    let mut state = AppState::demo();
    let now = Instant::now();
    state.tooltip = Some(Tooltip::new(TooltipTarget::CollapseSidebar, now));
    assert!(crate::app::update::tick(&mut state, now + TOOLTIP_DELAY));
    let view = view_for(&state);
    let anchor = collapse_area(&view, ui::CollapseTarget::Sidebar);
    let hint = text::tooltip_hint(TooltipTarget::CollapseSidebar, &state);
    let area =
        rect(Rect::new(0, 0, 100, 24), anchor, text::TOOLTIP_TITLE, hint).expect("rect resolves");

    crate::app::update::open_tab_menu(&mut state, 0, (2, 2));
    let buffer = render_buffer(&state);
    assert_ne!(
        buffer[(area.x, area.y)].bg,
        Color::Indexed(236),
        "浮层打开时模态优先"
    );
}

#[test]
fn hint_flips_with_state() {
    let mut state = AppState::demo();
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptPin, &state),
        "pin prompt"
    );
    state.prompt_pinned = Some(0);
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptPin, &state),
        "unpin prompt"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::CollapseSidebar, &state),
        "collapse sidebar"
    );
    state.sidebar_collapsed = true;
    assert_eq!(
        text::tooltip_hint(TooltipTarget::CollapseSidebar, &state),
        "expand sidebar"
    );
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PaneToggle(pane), &state),
        "switch to terminal"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptTemplateStatus, &state),
        "cycle block status"
    );
    for (button, hint) in [
        (TemplateButtonKind::Copy, "copy block"),
        (TemplateButtonKind::Clean, "clean block"),
        (TemplateButtonKind::Delete, "delete block"),
    ] {
        assert_eq!(
            text::tooltip_hint(TooltipTarget::TemplateButton { line: 0, button }, &state),
            hint
        );
    }
}

#[test]
fn hits_template_block_buttons_via_prompt_text_area() {
    let mut state = AppState::demo();
    state.prompt.resize(28, 20);
    state
        .prompt
        .insert_str("&&& addTemplate --start\n# add\n&&& addTemplate --end");
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let area = geometry::prompt_text_rect(view.right_panel);
    let hits = ui::right_panel::prompt::template_buttons(&state.prompt, area);
    assert_eq!(hits.len(), 3, "复制、清理、删除按钮可见");
    let copy = hits
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::TemplateBlockButton::Copy)
        .expect("copy button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, copy.rect.x, copy.rect.y),
        Some(TooltipTarget::TemplateButton {
            line: copy.line,
            button: TemplateButtonKind::Copy,
        })
    );
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, 0, 0),
        None,
        "边框角不命中"
    );
}

#[test]
fn hits_title_row_page_title_and_page_controls_for_tooltips() {
    let mut state = AppState::demo();
    state.prompt_width = 56;
    state
        .prompt
        .set_text("&&& addTemplate --start\n{title: MyPage}\n&&& addTemplate --end");
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let rect = ui::right_panel::prompt::frame::prompt_status_rect(view.right_panel, &state)
        .expect("page title rect");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, rect.x, rect.y),
        Some(TooltipTarget::PromptTemplateStatus)
    );

    let bar = geometry::prompt_toolbar_rect(view.right_panel).expect("toolbar");
    let controls = geometry::toolbar_page_controls(bar, "1/1", true).expect("page controls");
    for (control_rect, expected, hint) in [
        (
            controls.prev,
            TooltipTarget::PromptPagePrev,
            "previous page (^←)",
        ),
        (
            controls.counter,
            TooltipTarget::PromptPageCounter,
            "open page list (^p)",
        ),
        (
            controls.next,
            TooltipTarget::PromptPageNext,
            "next page (^→)",
        ),
    ] {
        assert_eq!(
            target_at(
                &view,
                &state,
                &rects,
                SCREEN,
                control_rect.x,
                control_rect.y
            ),
            Some(expected)
        );
        assert_eq!(text::tooltip_hint(expected, &state), hint);
    }
}

#[test]
fn block_button_tooltips_have_hints() {
    let state = AppState::demo();
    for (button, hint) in [
        (BlockButtonKind::Copy, "copy block"),
        (BlockButtonKind::Clean, "clean block"),
        (BlockButtonKind::Delete, "delete block"),
    ] {
        assert_eq!(
            text::tooltip_hint(TooltipTarget::BlockButton { line: 0, button }, &state),
            hint
        );
    }
}

#[test]
fn hits_block_buttons_via_prompt_text_area() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 20);
    state
        .prompt
        .insert_str("+++ supplement --start\nbody\n+++ supplement --end");
    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let area = geometry::prompt_text_rect(view.right_panel);
    let hits = ui::right_panel::prompt::block_buttons(&state.prompt, area);
    assert_eq!(hits.len(), 3, "复制、清理、删除按钮可见");
    let clean = hits
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::BlockButton::Clean)
        .expect("clean button visible");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, clean.rect.x, clean.rect.y),
        Some(TooltipTarget::BlockButton {
            line: clean.line,
            button: BlockButtonKind::Clean,
        })
    );
}

#[test]
fn prompt_bound_todo_body_does_not_trigger_tooltip_while_collapse_still_does() {
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
    use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

    let mut state = AppState::demo();
    let prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "Item".into(),
        content: "hello".into(),
        active_page_id: Some(100),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: "hello".into(),
            updated_at: 0,
            todo_binding: None,
        }],
    }];
    crate::app::update::apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws"),
        Vec::new(),
        prompts,
    );
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    let mut item = TodoRecord::new_on(
        "2026-11-18",
        "Ship feature",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    );
    item.id = "todo-1".into();
    state.todo.replace(vec![item]);
    assert!(crate::app::update::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-1".into())),
    ));

    let view = view_for(&state);
    let rects = pane_rects(&state, &view);
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(view.right_panel, &state)
        .expect("bound todo body rect");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, body.x + 1, body.y),
        None,
        "底部 todo 条目正文悬停不显示 tooltip"
    );

    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(view.right_panel, &state)
            .expect("collapse rect");
    assert_eq!(
        target_at(&view, &state, &rects, SCREEN, collapse.x, collapse.y),
        Some(TooltipTarget::PromptTodoCollapse)
    );
}

#[test]
fn target_at_returns_none_in_compact_mode() {
    let mut state = AppState::demo();
    state.settings_available = true;
    state.set_focus(crate::app::state::FocusedContainer::Sidebar);
    let config = crate::config::Config::default();
    let view = crate::ui::layout::compute_with_panel(
        Rect::new(0, 0, 100, 24),
        &config,
        false,
        24,
        false,
        30,
        false,
        false,
        state.compact_panel(),
    );
    let web = ui::web_button(&view, &state).expect("web button visible");
    assert_eq!(
        target_at(&view, &state, &[], Rect::new(0, 0, 100, 24), web.x, web.y),
        None
    );
}
