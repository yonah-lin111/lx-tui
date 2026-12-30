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
    let area = collapse_area(&view, ui::CollapseTarget::Sidebar);
    assert_eq!(
        target_at(&view, &state, SCREEN, area.x + 1, area.y),
        Some(TooltipTarget::CollapseSidebar)
    );
    let pane_point = (view.main_content.x + 2, view.main_content.y + 2);
    assert_eq!(
        target_at(&view, &state, SCREEN, pane_point.0, pane_point.1),
        None
    );
}

#[test]
fn hits_swap_prompt_button() {
    let state = AppState::demo();
    let view = view_for(&state);
    let button = ui::swap_button(&view).expect("swap button visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, button.x, button.y),
        Some(TooltipTarget::SwapPromptSide)
    );
}

#[test]
fn hits_add_workspace_tab_bar_and_exit() {
    let state = AppState::demo();
    let view = view_for(&state);
    let add_workspace = left_panel::add_workspace_button(&view).expect("add workspace visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, add_workspace.x + 1, add_workspace.y),
        Some(TooltipTarget::AddWorkspace)
    );

    let bar = tab_bar::layout(&view, state.active_workspace(), state.tab_scroll);
    let add = bar.add.expect("add tab visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, add.x, add.y),
        Some(TooltipTarget::AddTab)
    );
    let exit = ui::exit_button(&view).expect("exit visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, exit.x + 1, exit.y),
        Some(TooltipTarget::Exit)
    );
}

#[test]
fn hits_prompt_toolbar_and_pin_but_not_when_collapsed() {
    let mut state = AppState::demo();
    let view = view_for(&state);
    let undo = geometry::prompt_toolbar_button_rect(
        view.right_panel,
        geometry::PromptToolbarButton::Undo,
        PromptMode::Editor,
        Some("1/2"),
    )
    .expect("undo button visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, undo.x, undo.y),
        Some(TooltipTarget::PromptUndo)
    );
    let pin = ui::prompt_pin_button(view.right_panel, state.prompt_pinned.is_some())
        .expect("pin button visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, pin.x, pin.y),
        Some(TooltipTarget::PromptPin)
    );

    state.prompt_collapsed = true;
    let view = view_for(&state);
    assert!(
        targets(&view, &state, SCREEN)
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
        target_at(&view_for(&state), &state, SCREEN, row.x, row.y),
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
            SCREEN,
            layout.copy_path.x,
            layout.copy_path.y
        ),
        Some(TooltipTarget::ReferencedSearchCopyPath)
    );
}

#[test]
fn lx_session_cost_tooltip_hits_exact_amount_rect_and_renders_source_breakdown() {
    use crate::app::tooltip::{TOOLTIP_DELAY, Tooltip};
    use crate::db::chat::{SessionCostBreakdown, SessionFamilyCostCoverage};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut state = AppState::standalone_lx();
    let pane_id = state.standalone_pane_id().expect("standalone pane");
    let breakdown = SessionCostBreakdown {
        main: SessionFamilyCostCoverage {
            total_cost_usd: 29.113_998,
            total_requests: 393,
            priced_requests: 393,
            ..Default::default()
        },
        subagents: SessionFamilyCostCoverage {
            total_cost_usd: 0.0,
            total_requests: 60,
            priced_requests: 0,
            ..Default::default()
        },
        btw: SessionFamilyCostCoverage::default(),
    };
    state
        .pane_mut_anywhere(pane_id)
        .expect("pane")
        .lx
        .chat
        .set_session_cost_breakdown(breakdown);

    let screen = Rect::new(0, 0, 100, 24);
    let view = ui::standalone::view(screen);
    let cost_rect = ui::main_content::lx::status_cost_rect(
        view.main_content,
        &state.pane_anywhere(pane_id).expect("pane").lx,
    )
    .expect("cost rect");
    // E3: 金额字符首尾命中，前一列空白不命中。
    assert_eq!(
        target_at(&view, &state, screen, cost_rect.x, cost_rect.y),
        Some(TooltipTarget::LxSessionCost(pane_id))
    );
    assert_eq!(
        target_at(&view, &state, screen, cost_rect.right() - 1, cost_rect.y),
        Some(TooltipTarget::LxSessionCost(pane_id))
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            screen,
            cost_rect.x.saturating_sub(1),
            cost_rect.y
        ),
        None
    );

    // E1/E4: 400 ms 后渲染完整 Main / Subagents / BTW / Total 明细，位于金额正上方且贴右缘。
    let now = Instant::now();
    let mut tip = Tooltip::new(TooltipTarget::LxSessionCost(pane_id), now);
    assert!(!tip.reveal(now + TOOLTIP_DELAY - std::time::Duration::from_millis(1)));
    assert!(tip.reveal(now + TOOLTIP_DELAY));
    state.tooltip = Some(tip);

    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut box_area = None;
    terminal
        .draw(|frame| {
            box_area = render(frame, screen, &state, &view);
        })
        .expect("draw");
    let area = box_area.expect("tooltip box rendered");
    assert!(
        area.bottom() <= cost_rect.y,
        "tooltip 应位于金额正上方：{area:?} vs {cost_rect:?}"
    );
    assert_eq!(area.right(), cost_rect.right());

    let buf = terminal.backend().buffer();
    let mut rendered = String::new();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    assert!(rendered.contains("Session cost"), "{rendered}");
    assert!(rendered.contains("$29.11"), "{rendered}");
    assert!(
        rendered.contains("Main") && rendered.contains("393/393 priced"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Subagents")
            && rendered.contains("Unpriced")
            && rendered.contains("0/60 priced"),
        "{rendered}"
    );
    assert!(
        rendered.contains("BTW") && rendered.contains("No requests"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Total") && rendered.contains("393/453 priced"),
        "{rendered}"
    );

    // E6: 极窄屏无法容纳完整金额时自动隐藏，绝不截断成错误金额。
    assert!(
        text::session_cost_tooltip_lines(&state, pane_id, 10).is_none(),
        "极窄屏应隐藏 tooltip 而非截断金额"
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
    let area = geometry::prompt_text_rect(view.right_panel);
    let hits = ui::right_panel::prompt::template_buttons(&state.prompt, area);
    assert_eq!(hits.len(), 3, "复制、清理、删除按钮可见");
    let copy = hits
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::TemplateBlockButton::Copy)
        .expect("copy button visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, copy.rect.x, copy.rect.y),
        Some(TooltipTarget::TemplateButton {
            line: copy.line,
            button: TemplateButtonKind::Copy,
        })
    );
    assert_eq!(target_at(&view, &state, SCREEN, 0, 0), None, "边框角不命中");
}

#[test]
fn hits_files_panel_buttons_and_flips_hints() {
    use crate::app::files::{FilesPath, FilesScope, FilesViewMode};
    use crate::app::state::{FocusedContainer, RightTab};

    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.set_focus(FocusedContainer::Files);
    state.files_panel.scope = FilesScope::Local;
    state.files_panel.current_dir = Some(FilesPath::Posix("/repo".into()));
    let view = view_for(&state);
    let layout = ui::right_panel::files::geometry::compute_list_layout(
        view.right_panel,
        state.files_panel.show_hidden,
        state.files_panel.favorites_open,
        state.files_panel.scoped_favorites().len(),
    )
    .expect("files list layout");

    assert_eq!(
        target_at(&view, &state, SCREEN, layout.fav_btn.x, layout.fav_btn.y),
        Some(TooltipTarget::FilesFavorites)
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            SCREEN,
            layout.hidden_btn.x,
            layout.hidden_btn.y
        ),
        Some(TooltipTarget::FilesHidden)
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            SCREEN,
            layout.refresh_btn.x,
            layout.refresh_btn.y
        ),
        Some(TooltipTarget::FilesRefresh)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesFavorites, &state),
        "show favorites (^f)"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesHidden, &state),
        "show hidden files (^h)"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesRefresh, &state),
        "refresh (^r)"
    );

    // 抽屉展开后 `[x]` 关闭按钮可提示，`[fav]`/`[H]` 文案随状态翻转。
    state.files_panel.favorites_open = true;
    state.files_panel.show_hidden = true;
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesFavorites, &state),
        "hide favorites (^f)"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesHidden, &state),
        "hide hidden files (^h)"
    );
    let opened = ui::right_panel::files::geometry::compute_list_layout(
        view.right_panel,
        state.files_panel.show_hidden,
        state.files_panel.favorites_open,
        state.files_panel.scoped_favorites().len(),
    )
    .expect("files list layout with favorites open");
    let close = opened.favorites_close_btn.expect("favorites close visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, close.x, close.y),
        Some(TooltipTarget::FilesFavoritesClose)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesFavoritesClose, &state),
        "close favorites (esc)"
    );

    // 预览模式：返回按钮与 `[Copy]` 均有提示。
    state.files_panel.view_mode = FilesViewMode::Preview;
    let preview = ui::right_panel::files::geometry::compute_preview_layout(view.right_panel)
        .expect("files preview layout");
    assert_eq!(
        target_at(
            &view,
            &state,
            SCREEN,
            preview.back_btn.x,
            preview.back_btn.y
        ),
        Some(TooltipTarget::FilesPreviewBack)
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            SCREEN,
            preview.copy_btn.x,
            preview.copy_btn.y
        ),
        Some(TooltipTarget::FilesPreviewCopy)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesPreviewBack, &state),
        "back to list (esc)"
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::FilesPreviewCopy, &state),
        "copy path"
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
    let rect = ui::right_panel::prompt::frame::prompt_status_rect(view.right_panel, &state)
        .expect("page title rect");
    assert_eq!(
        target_at(&view, &state, SCREEN, rect.x, rect.y),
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
            target_at(&view, &state, SCREEN, control_rect.x, control_rect.y),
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
    let area = geometry::prompt_text_rect(view.right_panel);
    let hits = ui::right_panel::prompt::block_buttons(&state.prompt, area);
    assert_eq!(hits.len(), 3, "复制、清理、删除按钮可见");
    let clean = hits
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::BlockButton::Clean)
        .expect("clean button visible");
    assert_eq!(
        target_at(&view, &state, SCREEN, clean.rect.x, clean.rect.y),
        Some(TooltipTarget::BlockButton {
            line: clean.line,
            button: BlockButtonKind::Clean,
        })
    );
}

#[test]
fn prompt_bound_todo_body_has_no_tooltip_while_jump_and_collapse_do() {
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
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(view.right_panel, &state)
        .expect("bound todo body rect");
    assert_eq!(
        target_at(&view, &state, SCREEN, body.x + 1, body.y),
        None,
        "底部 todo 条目正文悬停不显示 tooltip"
    );

    let jump = ui::right_panel::prompt::frame::prompt_todo_jump_rect(view.right_panel, &state)
        .expect("jump rect");
    assert_eq!(
        target_at(&view, &state, SCREEN, jump.x, jump.y),
        Some(TooltipTarget::PromptTodoJump)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptTodoJump, &state),
        "jump to todo"
    );

    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(view.right_panel, &state)
            .expect("collapse rect");
    let divider = ui::right_panel::prompt::frame::prompt_split(view.right_panel, &state)
        .todo_divider
        .expect("todo divider");
    assert_eq!(collapse.x, divider.right() - 3, "折叠钮贴右缘");
    assert_eq!(jump.right() + 1, collapse.x, "两个按钮之间隔 1 列横线");
    assert_eq!(
        target_at(&view, &state, SCREEN, collapse.x, collapse.y),
        Some(TooltipTarget::PromptTodoCollapse)
    );
    assert_eq!(
        target_at(&view, &state, SCREEN, collapse.x - 1, collapse.y),
        None,
        "按钮间隙不触发 tooltip"
    );
}

#[test]
fn target_at_works_in_compact_mode_for_visible_controls_and_excludes_swap() {
    let mut state = AppState::demo();
    state.settings_available = true;
    state.set_focus(crate::app::state::FocusedContainer::Sidebar);
    let config = crate::config::Config::default();
    let screen = Rect::new(0, 0, 100, 24);
    let view = crate::ui::layout::compute_for_state(screen, &config, &state);
    assert!(view.compact);
    assert_eq!(
        target_at(
            &view,
            &state,
            screen,
            view.compact_left_button.x,
            view.compact_left_button.y
        ),
        Some(TooltipTarget::CompactLeft)
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            screen,
            view.compact_right_button.x,
            view.compact_right_button.y
        ),
        Some(TooltipTarget::CompactRight)
    );
    assert_eq!(
        target_at(
            &view,
            &state,
            screen,
            view.compact_exit_button.x,
            view.compact_exit_button.y
        ),
        Some(TooltipTarget::Exit)
    );
    let web = ui::web_button(&view, &state).expect("web button visible");
    assert_eq!(
        target_at(&view, &state, screen, web.x, web.y),
        Some(TooltipTarget::SidebarWeb)
    );
    assert!(
        !targets(&view, &state, screen)
            .iter()
            .any(|(t, _)| *t == TooltipTarget::SwapPromptSide)
    );

    // 切到全屏右栏且窄宽（34 列）：支持 [pin] 与右栏 Tab 滚动按钮 [<] / [>]。
    state.right_tab = RightTab::Prompt;
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    let narrow = Rect::new(0, 0, 34, 24);
    let narrow_view = crate::ui::layout::compute_for_state(narrow, &config, &state);
    let pin = ui::controls::prompt_pin_button_in(narrow_view.right_panel, false, true)
        .expect("compact pin visible");
    assert_eq!(
        target_at(&narrow_view, &state, narrow, pin.x, pin.y),
        Some(TooltipTarget::PromptPin)
    );
    let tabs = ui::right_panel::tab_bar_layout(narrow_view.right_panel, state.right_tab, 0);
    let left_scroll = tabs.scroll_left.expect("scroll left");
    let right_scroll = tabs.scroll_right.expect("scroll right");
    assert_eq!(
        target_at(&narrow_view, &state, narrow, left_scroll.x, left_scroll.y),
        Some(TooltipTarget::RightTabScrollLeft)
    );
    assert_eq!(
        target_at(&narrow_view, &state, narrow, right_scroll.x, right_scroll.y),
        Some(TooltipTarget::RightTabScrollRight)
    );
}

#[test]
fn hits_prompt_sync_button_and_flips_tooltip_hint() {
    use crate::app::prompt::{PromptItem, PromptPageId};
    use crate::app::state::{AgentPromptRef, AgentTitleOverride};
    use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    crate::app::update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        }),
    );
    state.workspaces[0].prompt_panel.tree.replace(
        vec![],
        vec![PromptItem::single(7, None, "Auth", "Prompt body")],
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride {
                text: "Auth".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 7,
                    page_id: PromptPageId::Saved(7),
                }),
            }),
        );

    // 1. 右侧打开绑定页但主区切去新标签页：右侧 `[⇄]` 命中 `PromptAgentSync`，文案为 sync 动作。
    assert!(crate::app::update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(7)
    ));
    crate::app::update::create_tab(&mut state);
    let view = view_for(&state);
    let right_rect = ui::right_panel::prompt::frame::prompt_sync_rect(view.right_panel, &state)
        .expect("prompt sync rect");
    assert_eq!(
        target_at(&view, &state, SCREEN, right_rect.x, right_rect.y),
        Some(TooltipTarget::PromptAgentSync)
    );
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptAgentSync, &state),
        "sync with bound agent"
    );

    // 2. 切回绑定标签页（两侧 Synced）：右侧 tooltip 文案同步翻转为 focus 对端。
    crate::app::update::switch_tab(&mut state, 0);
    assert_eq!(
        text::tooltip_hint(TooltipTarget::PromptAgentSync, &state),
        "focus bound agent"
    );
}

#[test]
fn prompt_pin_tooltip_is_hidden_on_right_web_tab() {
    let mut state = AppState::demo();
    state.prompt_width = 48;
    let view = view_for(&state);
    let pin = ui::prompt_pin_button(view.right_panel, false).expect("pin rect");
    assert_eq!(
        target_at(&view, &state, SCREEN, pin.x, pin.y),
        Some(TooltipTarget::PromptPin)
    );

    crate::app::update::select_right_tab(&mut state, crate::app::state::RightTab::Web);
    assert_eq!(target_at(&view, &state, SCREEN, pin.x, pin.y), None);
}

#[test]
fn render_suppresses_tooltip_when_docs_or_prompt_command_panels_are_open() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    state.set_focus(crate::app::state::FocusedContainer::Docs);
    crate::app::update::apply_docs_tree(
        &mut state,
        vec![],
        vec![crate::db::DocRecord {
            id: 1,
            folder_id: None,
            name: "Doc".into(),
            content: String::new(),
            updated_at: 1,
        }],
    );
    assert!(crate::app::update::edit_docs_item(&mut state, 1));
    let view = view_for(&state);
    let now = Instant::now();
    let anchor = collapse_area(&view, ui::CollapseTarget::Sidebar);
    let hint = text::tooltip_hint(TooltipTarget::CollapseSidebar, &state);
    let area = rect(SCREEN, anchor, text::TOOLTIP_TITLE, hint).expect("rect resolves");
    state.tooltip = Some(Tooltip::new(TooltipTarget::CollapseSidebar, now));
    assert!(crate::app::update::tick(&mut state, now + TOOLTIP_DELAY));

    let tooltip_visible = |state: &AppState| -> bool {
        let buf = render_buffer(state);
        let row: String = (area.x + 1..area.right() - 1)
            .map(|x| buf[(x, area.y + 1)].symbol())
            .collect();
        row.contains(hint)
    };
    assert!(tooltip_visible(&state), "无命令面板时 tooltip 正常绘制");

    // Docs `/` 斜杠命令面板打开时必须抑制 tooltip。
    state.docs.insert_str("/no");
    assert!(state.docs.slash_panel().is_some());
    assert!(!tooltip_visible(&state));

    // Docs 文本粘贴提案面板打开时必须抑制 tooltip。
    state.docs.set_text("");
    let anchor_zero = crate::app::paste::PasteAnchor {
        selection: None,
        cursor: 0,
    };
    assert!(state.docs.begin_text_paste(
        "line1\nline2\nline3\nline4".into(),
        "line1\nline2\nline3\nline4".into(),
        anchor_zero,
    ));
    assert!(state.docs.text_paste_panel().is_some());
    assert!(!tooltip_visible(&state));
    state.docs.text_paste_cancel();

    // Docs 路径粘贴提案面板打开时必须抑制 tooltip。
    let req = state.docs.begin_paste_read(anchor_zero);
    assert!(state.docs.paste_stage(
        req,
        vec![crate::app::paste::PasteCandidate {
            path: std::path::PathBuf::from("/tmp/example.txt"),
            kind: crate::app::paste::PasteCandidateKind::File,
            reference_ok: true,
        }],
    ));
    assert!(state.docs.paste_panel().is_some());
    assert!(!tooltip_visible(&state));
    state.docs.paste_cancel();

    // Prompt 文本粘贴提案面板打开时同样抑制 tooltip。
    state.right_tab = RightTab::Prompt;
    assert!(state.prompt.begin_text_paste(
        "line1\nline2\nline3\nline4".into(),
        "line1\nline2\nline3\nline4".into(),
        anchor_zero,
    ));
    assert!(state.prompt.text_paste_panel().is_some());
    assert!(!tooltip_visible(&state));
}

#[test]
fn lx_context_tooltip_hits() {
    use crate::db::chat::{ContextInputEstimate, ContextUsageView};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut state = AppState::standalone_lx();
    let pane_id = state.standalone_pane_id().expect("standalone pane");
    let est = ContextInputEstimate::v1(4_000, 6_000, 3_000, 5_000, 7_000, 1_100, 16_000, false);
    {
        let chat = &mut state.pane_mut_anywhere(pane_id).expect("pane").lx.chat;
        chat.status.model_name = Some("模型Test".into());
        chat.status.input_tokens = Some(45_200);
        chat.status.context_limit = Some(200_000);
        chat.status.context_usage = Some(ContextUsageView {
            input: Some(42_100),
            output: Some(3_100),
            estimate: Some(est),
        });
        chat.status.session_cost_micro_usd = 120_000;
        chat.status.session_cost_total_requests = 2;
        chat.status.session_cost_priced_requests = 2;
    }

    let screen = Rect::new(0, 0, 100, 24);
    let view = ui::standalone::view(screen);
    let lx = &state.pane_anywhere(pane_id).expect("pane").lx;

    // 渲染 lx 页以从真实屏幕缓冲定位 "45.2k(23%)" 所在精确首尾列（含中文宽字符模型名）。
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut pane_cache = crate::ui::main_content::lx::PaneCache::default();
    terminal
        .draw(|frame| {
            crate::ui::main_content::lx::render(
                view.main_content,
                frame.buffer_mut(),
                lx,
                true,
                None,
                &mut pane_cache,
            );
        })
        .expect("draw");
    let buf = terminal.backend().buffer();
    let mut hit_span = None;
    let label = "45.2k(23%)";
    let label_chars: Vec<String> = label.chars().map(|c| c.to_string()).collect();
    for y in view.main_content.y..view.main_content.bottom() {
        let cols: Vec<(u16, &str)> = (view.main_content.x..view.main_content.right())
            .map(|x| (x, buf[(x, y)].symbol()))
            .collect();
        if let Some(pos) = cols.windows(label_chars.len()).position(|win| {
            win.iter()
                .zip(label_chars.iter())
                .all(|((_, sym), ch)| *sym == ch.as_str())
        }) {
            hit_span = Some((cols[pos].0, label_chars.len() as u16, y));
            break;
        }
    }
    let (ctx_x, ctx_w, ctx_y) = hit_span.expect("45.2k(23%) rendered in status bar");

    // 1. 精确命中：首列与末列均命中 LxContext(pane_id)。
    assert_eq!(
        target_at(&view, &state, screen, ctx_x, ctx_y),
        Some(TooltipTarget::LxContext(pane_id))
    );
    assert_eq!(
        target_at(&view, &state, screen, ctx_x + ctx_w - 1, ctx_y),
        Some(TooltipTarget::LxContext(pane_id))
    );
    // 2. 邻近边界不误命中：左侧分隔符、右侧空白、上方行、模型名均不命中 LxContext。
    assert_ne!(
        target_at(&view, &state, screen, ctx_x.saturating_sub(1), ctx_y),
        Some(TooltipTarget::LxContext(pane_id))
    );
    assert_ne!(
        target_at(&view, &state, screen, ctx_x + ctx_w, ctx_y),
        Some(TooltipTarget::LxContext(pane_id))
    );
    assert_ne!(
        target_at(&view, &state, screen, ctx_x, ctx_y.saturating_sub(1)),
        Some(TooltipTarget::LxContext(pane_id))
    );
    assert_ne!(
        target_at(&view, &state, screen, view.main_content.x + 1, ctx_y),
        Some(TooltipTarget::LxContext(pane_id))
    );

    // 3. 计时与渲染：399ms 不显示，400ms 显示完整实测 + 七类估算（英文，含 154.8k 剩余）。
    let t0 = Instant::now();
    let mut tip = Tooltip::new(TooltipTarget::LxContext(pane_id), t0);
    assert!(!tip.reveal(t0 + std::time::Duration::from_millis(399)));
    assert!(!tip.is_visible());
    assert!(tip.reveal(t0 + std::time::Duration::from_millis(400)));
    assert!(tip.is_visible());
    state.tooltip = Some(tip);

    let mut render_term = Terminal::new(TestBackend::new(screen.width, screen.height)).unwrap();
    let mut painted = None;
    render_term
        .draw(|frame| {
            painted = render(frame, screen, &state, &view);
        })
        .unwrap();
    let box_rect = painted.expect("context tooltip rendered");
    let rbuf = render_term.backend().buffer();
    let rendered: String = (box_rect.y..box_rect.bottom())
        .map(|y| {
            (box_rect.x..box_rect.right())
                .map(|x| rbuf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("45.2k / 200k (23%)"), "{rendered}");
    assert!(rendered.contains("Remaining: 154.8k"), "{rendered}");
    assert!(rendered.contains("Input: 42.1k"), "{rendered}");
    assert!(rendered.contains("Output: 3.1k"), "{rendered}");
    assert!(rendered.contains("System"), "{rendered}");
    assert!(rendered.contains("Tool definitions"), "{rendered}");
    assert!(rendered.contains("Summary"), "{rendered}");
    assert!(rendered.contains("User / context"), "{rendered}");
    assert!(rendered.contains("Assistant"), "{rendered}");
    assert!(rendered.contains("Tool calls"), "{rendered}");
    assert!(rendered.contains("Tool results"), "{rendered}");

    // 4. 费用单独归零清理不得关闭有效的上下文 tooltip。
    crate::app::update::set_session_cost_breakdown_for_session(
        &mut state,
        "non-matching-session",
        Default::default(),
    );
    assert_eq!(
        state.tooltip.as_ref().map(|t| t.target),
        Some(TooltipTarget::LxContext(pane_id))
    );

    // 5. 降级场景：缺 limit 不算百分比；超限剩余为 0；无估算仅显示实测（不绘空框/NaN）；极窄极矮隐藏。
    {
        let chat = &mut state.pane_mut_anywhere(pane_id).expect("pane").lx.chat;
        chat.status.context_limit = None;
        chat.status.context_usage = Some(ContextUsageView {
            input: Some(45_200),
            output: None,
            estimate: None,
        });
    }
    let no_limit = text::context_tooltip_lines(&state, pane_id, 40, 20).expect("measured only");
    assert!(
        no_limit[0].contains("45.2k") && !no_limit[0].contains('%'),
        "{no_limit:?}"
    );
    assert!(
        no_limit.iter().any(|l| l.contains("Output: —")),
        "{no_limit:?}"
    );
    assert!(!no_limit.iter().any(|l| l.contains("NaN")), "{no_limit:?}");

    {
        let chat = &mut state.pane_mut_anywhere(pane_id).expect("pane").lx.chat;
        chat.status.input_tokens = Some(250_000);
        chat.status.context_limit = Some(200_000);
        chat.status.context_usage = Some(ContextUsageView {
            input: Some(240_000),
            output: Some(10_000),
            estimate: Some(ContextInputEstimate {
                media_incomplete: true,
                ..est
            }),
        });
    }
    let over = text::context_tooltip_lines(&state, pane_id, 40, 20).expect("over limit");
    assert!(over.iter().any(|l| l.contains("Remaining: 0")), "{over:?}");
    assert!(
        over.iter()
            .any(|l| l.contains("tool images not fully counted")),
        "{over:?}"
    );
    // 矮屏降级为仅实测摘要（不截断 7 行表）；极窄放不下完整数字时返回 None。
    let short = text::context_tooltip_lines(&state, pane_id, 40, 3).expect("short fallback");
    assert_eq!(short.len(), 3, "{short:?}");
    assert!(text::context_tooltip_lines(&state, pane_id, 8, 3).is_none());
}

#[test]
fn lx_context_tooltip_cache_hit_and_compactions() {
    use crate::app::state::{CompactNoticeKind, CompactNoticeView};
    use crate::db::chat::{
        ContextInputEstimate, ContextUsageView, SessionCostBreakdown, SessionFamilyCostCoverage,
    };

    let mut state = AppState::standalone_lx();
    let pane_id = state.standalone_pane_id().expect("standalone pane");
    let est = ContextInputEstimate::v1(4_000, 6_000, 3_000, 5_000, 7_000, 1_100, 16_000, false);

    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.lx.chat.status.input_tokens = Some(142_300);
        pane.lx.chat.status.context_limit = Some(200_000);
        pane.lx.chat.status.context_usage = Some(ContextUsageView {
            input: Some(138_100),
            output: Some(4_200),
            estimate: Some(est),
        });
    }

    // 1. 尚无主会话缓存输入且未发生压缩：显示 Cache hit: — 与 Compactions: None。
    let empty = text::context_tooltip_lines(&state, pane_id, 44, 20).expect("full tooltip");
    assert!(
        empty.iter().any(|l| l == "Cache hit: —"),
        "expected dash cache hit: {empty:?}"
    );
    assert!(
        empty.iter().any(|l| l == "Compactions: None"),
        "expected None compactions: {empty:?}"
    );

    // 2. 注入主会话/子代理/BTW 用量：缓存命中率仅统计主会话（78.4%），不混入子代理与 BTW。
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.lx
            .chat
            .set_session_cost_breakdown(SessionCostBreakdown {
                main: SessionFamilyCostCoverage {
                    total_cost_usd: 1.0,
                    total_requests: 5,
                    priced_requests: 5,
                    input_tokens: 100_000,
                    cache_read_tokens: 78_400,
                },
                subagents: SessionFamilyCostCoverage {
                    total_cost_usd: 0.5,
                    total_requests: 3,
                    priced_requests: 3,
                    input_tokens: 100_000,
                    cache_read_tokens: 0,
                },
                btw: SessionFamilyCostCoverage {
                    total_cost_usd: 0.1,
                    total_requests: 1,
                    priced_requests: 1,
                    input_tokens: 50_000,
                    cache_read_tokens: 0,
                },
            });
        let make_notice = |id: &str, kind: CompactNoticeKind, report: bool| CompactNoticeView {
            id: id.into(),
            sequence: 1,
            model_label: "m".into(),
            created_at_ms: 1_000,
            start_sequence: 0,
            end_sequence: 1,
            summary: String::new(),
            active: true,
            auto: !matches!(kind, CompactNoticeKind::Manual | CompactNoticeKind::Report),
            report,
            kind,
            header_meta: None,
            detail_meta: None,
            trim_anchor: None,
        };
        pane.lx.compact.replace(vec![
            make_notice("t1", CompactNoticeKind::ContextTrimmed, false),
            make_notice("t2", CompactNoticeKind::ContextTrimmed, false),
            make_notice("t3", CompactNoticeKind::ContextTrimmed, false),
            make_notice("a1", CompactNoticeKind::AutoCompletedPrefix, false),
            make_notice("r1", CompactNoticeKind::Report, true),
        ]);
    }

    let full = text::context_tooltip_lines(&state, pane_id, 50, 20).expect("full");
    assert!(full.iter().any(|l| l == "Cache hit: 78.4%"), "{full:?}");
    assert!(
        full.iter()
            .any(|l| l == "Compactions: Trimmed x3 · Auto x1"),
        "report must be excluded and zero kinds omitted: {full:?}"
    );
    // 位置检查：缓存与压缩在 Input/Output 之后、Estimated input breakdown 之前。
    let io_idx = full.iter().position(|l| l.starts_with("Input:")).unwrap();
    let cache_idx = full
        .iter()
        .position(|l| l.starts_with("Cache hit:"))
        .unwrap();
    let cmp_idx = full
        .iter()
        .position(|l| l.starts_with("Compactions:"))
        .unwrap();
    let est_idx = full
        .iter()
        .position(|l| l == "Estimated input breakdown")
        .unwrap();
    assert!(io_idx < cache_idx && cache_idx < cmp_idx && cmp_idx < est_idx);

    // 3. 降级顺序：高度=5 时优先裁掉七类估算，保留 Header + Remaining + Input/Output + Cache + Compactions。
    let mid = text::context_tooltip_lines(&state, pane_id, 50, 5).expect("mid fallback");
    assert_eq!(mid.len(), 5, "{mid:?}");
    assert!(mid.iter().any(|l| l == "Cache hit: 78.4%"), "{mid:?}");
    assert!(
        mid.iter().any(|l| l == "Compactions: Trimmed x3 · Auto x1"),
        "{mid:?}"
    );
    assert!(!mid.iter().any(|l| l.contains("System")), "{mid:?}");

    // 4. 高度=3 时退化为纯实测摘要（不含缓存/压缩）；高度=1 退化为单行。
    let short = text::context_tooltip_lines(&state, pane_id, 50, 3).expect("short fallback");
    assert_eq!(short.len(), 3, "{short:?}");
    assert!(!short.iter().any(|l| l.contains("Cache")), "{short:?}");
    let one = text::context_tooltip_lines(&state, pane_id, 50, 1).expect("single line");
    assert_eq!(one.len(), 1, "{one:?}");
}
