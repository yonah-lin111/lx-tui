//! Docs 全局面板端到端事件层测试：
//! 键盘/粘贴不泄 PTY、鼠标 Tab 切换与工具栏按钮、树双击与右键行内二次确认、
//! 拖拽归类与滚轮、三大面板键鼠操作、跨工作区切换文档不变但 `@` 扫描根随动。

use std::collections::HashMap;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::docs::{DocsEffect, DocsMode};
use crate::app::effects::Effect;
use crate::app::markdown::MentionEntry;
use crate::app::overlay::Overlay;
use crate::app::state::{FocusedContainer, RightTab, Workspace};
use crate::db::{DocFolderRecord, DocRecord};
use crate::event::session::Geometry;
use crate::ui::right_panel::docs::geometry::{DocsToolbarButton, docs_toolbar_button_rect};

use super::test_support::{desktop_config, geometry, mouse};
use super::*;

fn setup_docs_event_state() -> (AppState, crate::config::Config, Geometry) {
    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 40;
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-alpha"));
    state.workspaces.push(Workspace::single_terminal(
        "beta".into(),
        Some(PathBuf::from("/tmp/ws-beta")),
    ));
    update::apply_docs_tree(
        &mut state,
        vec![DocFolderRecord {
            id: 1,
            parent_id: None,
            name: "Notes".into(),
        }],
        vec![DocRecord {
            id: 10,
            folder_id: None,
            name: "Scratch".into(),
            content: "hello".into(),
            updated_at: 10,
        }],
    );
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    update::resize_panes(&mut state, &geo.rects);
    (state, config, geo)
}

#[test]
fn docs_mouse_tab_click_toolbar_double_click_and_right_click_menu_work() {
    let (mut state, config, geo) = setup_docs_event_state();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 点击顶边框 Docs tab 切换并聚焦。
    let docs_tab = ui::right_panel::tab_rects(geo.view.right_panel)
        .into_iter()
        .find_map(|(tab, rect)| (tab == RightTab::Docs).then_some(rect))
        .expect("Docs tab");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            docs_tab.x,
            docs_tab.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_tab, RightTab::Docs);
    assert_eq!(state.focus(), FocusedContainer::Docs);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);

    // 2. 树视图下双击第 1 条文档行（row index 1：row 0 为 Notes，row 1 为 Scratch）进入编辑视图。
    let main = ui::right_panel::docs::frame::docs_main_rect(geo.view.right_panel, &state);
    let doc_y = main.y + 3; // y+0 搜索, y+1 分割线, y+2 row0(Notes), y+3 row1(Scratch)
    for _ in 0..2 {
        handle_terminal_event(
            mouse(MouseEventKind::Down(MouseButton::Left), main.x + 2, doc_y),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
        handle_terminal_event(
            mouse(MouseEventKind::Up(MouseButton::Left), main.x + 2, doc_y),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    assert_eq!(state.docs_panel.editing, Some(10));

    // 3. 在编辑区敲字 + 粘贴，再点工具栏 Undo / [refDir]。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Paste(" world".into()),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.docs.text(), "hello! world");

    let undo_btn = docs_toolbar_button_rect(
        geo.view.right_panel,
        DocsToolbarButton::Undo,
        DocsMode::Editor,
    )
    .expect("undo btn");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            undo_btn.x,
            undo_btn.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_ne!(state.docs.text(), "hello! world");

    let folders_btn = docs_toolbar_button_rect(
        geo.view.right_panel,
        DocsToolbarButton::Folders,
        DocsMode::Editor,
    )
    .expect("folders btn");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            folders_btn.x,
            folders_btn.y,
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
        Some(Overlay::ReferencedFolderMenu(_))
    ));
    state.overlay = None;

    // 4. 编辑区右键菜单打开。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            main.x + 1,
            main.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(state.overlay, Some(Overlay::Menu(_))));
}

#[test]
fn docs_tree_drag_reparent_wheel_panels_and_workspace_switch_mention_root_work() {
    let (mut state, config, geo) = setup_docs_event_state();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    update::select_right_tab(&mut state, RightTab::Docs);
    let main = ui::right_panel::docs::frame::docs_main_rect(geo.view.right_panel, &state);

    // 1. 树拖拽 Scratch(row 1) -> Notes(row 0) 入队 MoveDoc。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            main.x + 2,
            main.y + 3,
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
            main.x + 2,
            main.y + 2,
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
            main.x + 2,
            main.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::MoveDoc {
            id: 10,
            folder_id: Some(1)
        })
    )));

    // 2. 编辑区打开 `@` 与 `md` 面板 + 切换激活工作区不改 Docs 内容但 `@` 扫描根跟随切换。
    assert!(update::edit_docs_item(&mut state, 10));
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('#'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.docs.panel().is_some());
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.docs.text().ends_with("# "));

    // 触发 `@` 扫描并切换工作区验证动态根随动而正文不切走。
    commands::sync_docs_mention_root(&mut state);
    assert_eq!(
        state.docs.mention_root(),
        Some(PathBuf::from("/tmp/ws-alpha").as_path())
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let req = state
        .docs
        .take_mention_scan_request()
        .expect("scan request");
    let generation = req.generation();
    let root = req.local_root().cloned().expect("local root");
    assert_eq!(root, PathBuf::from("/tmp/ws-alpha"));
    handle_app_event(
        AppEvent::DocsMentionScanned {
            editor: state.docs.id(),
            generation,
            entries: vec![MentionEntry {
                path: "README.md".into(),
                is_directory: false,
            }],
        },
        &mut state,
        &mut sessions,
        &mut chat::ChatStreams::default(),
        &crate::db::service::Persistence::without_database(),
    );
    assert!(state.docs.mention().is_some());

    // 切到工作区 beta：Docs 正文保留，mention_root 随动切到 ws-beta。
    state.active_workspace = 1;
    assert_eq!(state.docs_panel.editing, Some(10));
    assert!(state.docs.text().contains("hello"));
    assert!(commands::sync_docs_mention_root(&mut state));
    assert_eq!(
        state.docs.mention_root(),
        Some(PathBuf::from("/tmp/ws-beta").as_path())
    );

    // 滚轮事件在 Docs 面板上正常清理选区。
    handle_terminal_event(
        mouse(MouseEventKind::ScrollDown, main.x + 1, main.y + 1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );

    // 3. `/` 命令面板键盘触发与确认插入纯 Markdown 模板。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    for ch in ['/', 'n', 'o'] {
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
    assert!(state.docs.slash_panel().is_some());
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.docs.slash_panel().is_none());
    assert!(state.docs.text().contains("# \n\n- "));
}

#[test]
fn docs_drag_hit_clamps_scrollbar_and_edges_and_right_click_cancels_drags() {
    let (mut state, config, geo) = setup_docs_event_state();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    update::select_right_tab(&mut state, RightTab::Docs);
    let main = ui::right_panel::docs::frame::docs_main_rect(geo.view.right_panel, &state);

    // P1-12: 滚动条列与上下自动滚动边沿仍命中树内有效落点，仅离开右栏才返回 Outside。
    assert_eq!(
        crate::event::mouse::docs::docs_drag_hit(&geo.view, &state, main.right(), main.y + 2),
        crate::app::docs::DocsDropHit::Row(0)
    );
    assert_eq!(
        crate::event::mouse::docs::docs_drag_hit(
            &geo.view,
            &state,
            main.x + 1,
            geo.view.right_panel.y
        ),
        crate::app::docs::DocsDropHit::Row(0)
    );
    assert_eq!(
        crate::event::mouse::docs::docs_drag_hit(
            &geo.view,
            &state,
            main.x + 1,
            geo.view.right_panel.bottom().saturating_sub(1),
        ),
        crate::app::docs::DocsDropHit::Root
    );
    assert_eq!(
        crate::event::mouse::docs::docs_drag_hit(
            &geo.view,
            &state,
            geo.view.right_panel.x.saturating_sub(1),
            main.y + 2,
        ),
        crate::app::docs::DocsDropHit::Outside
    );

    // P1-15: 右键按下立即取消 docs_drag / docs_scroll_drag / docs_search_drag。
    update::begin_docs_drag(&mut state, 1);
    state.docs_scroll_drag = Some(2);
    state.docs_search_drag = true;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Right), 0, 0),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.docs_drag.is_none());
    assert!(state.docs_scroll_drag.is_none());
    assert!(!state.docs_search_drag);
}

#[test]
fn docs_selection_drag_guards_non_dragging_and_overlay_and_search_drag_clamps() {
    let (mut state, config, geo) = setup_docs_event_state();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    update::select_right_tab(&mut state, RightTab::Docs);
    let main = ui::right_panel::docs::frame::docs_main_rect(geo.view.right_panel, &state);

    // P2-3: 树搜索框拖出左/右界仍更新选区到 0 / 末字符。
    state.docs_panel.search.insert_str("hello");
    state.docs_panel.search.begin_selection_with_clicks(3, 1);
    state.docs_search_drag = true;
    handle_terminal_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), 0, main.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.docs_panel.search.selection(), Some((0, 3)));
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            geo.view.right_panel.right(),
            main.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.docs_panel.search.selection(), Some((3, 5)));
    state.docs_search_drag = false;

    // P1-14: 松手后的非拖拽态选区不得在后续拖动中改写光标或登记自动滚动。
    assert!(update::edit_docs_item(&mut state, 10));
    state.docs.set_text("hello world");
    let docs_id = state.docs.id();
    update::begin_selection_with_clicks(&mut state, docs_id, 0, 1, 1);
    update::drag_selection(&mut state, docs_id, 0, 4);
    state.selection = state.selection.map(|mut sel| {
        sel.finish();
        sel
    });
    let cursor_before = state.docs.cursor_cell();
    handle_terminal_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), main.x + 8, main.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.docs.cursor_cell(), cursor_before);
    assert!(state.selection_autoscroll.is_none());

    // 浮层打开时，即便选区处于 dragging 也不得响应拖动。
    update::begin_selection_with_clicks(&mut state, docs_id, 0, 1, 1);
    update::open_tab_menu(&mut state, 0, (1, 1));
    let cursor_before = state.docs.cursor_cell();
    handle_terminal_event(
        mouse(MouseEventKind::Drag(MouseButton::Left), main.x + 8, main.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.docs.cursor_cell(), cursor_before);
    assert!(state.selection_autoscroll.is_none());
}

#[test]
fn docs_command_panel_hover_click_focus_and_horizontal_wheel_behave_consistently() {
    let (mut state, config, geo) = setup_docs_event_state();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    update::select_right_tab(&mut state, RightTab::Docs);
    assert!(update::edit_docs_item(&mut state, 10));
    state.docs.set_text("");
    state.docs.insert_str("/no");
    assert!(state.docs.slash_panel().is_some());

    let main = ui::right_panel::docs::frame::docs_main_rect(geo.view.right_panel, &state);
    let slash_layout =
        ui::right_panel::prompt::slash_layout(&state.docs, main).expect("slash panel layout");

    // P2-1: 悬停在命令面板边框上应拦截并清空 tooltip。
    state.tooltip = Some(crate::app::tooltip::Tooltip::new(
        crate::app::tooltip::TooltipTarget::DocsSave,
        std::time::Instant::now(),
    ));
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            slash_layout.rect.x,
            slash_layout.rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.tooltip.is_none());

    // P3-5: 命令面板打开时横向滚轮不得清空编辑区选区。
    let docs_id = state.docs.id();
    update::begin_selection_with_clicks(&mut state, docs_id, 0, 0, 1);
    update::drag_selection(&mut state, docs_id, 0, 2);
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollRight,
            slash_layout.rect.x + 1,
            slash_layout.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.selection.is_some());

    // P2-2: 焦点在主区时点击 Docs 命令面板条目，确认插入并把焦点切回 Docs。
    state.set_focus(FocusedContainer::Panes);
    let item_y = slash_layout.content.y;
    let item_x = slash_layout.content.x;
    assert!(ui::right_panel::prompt::slash_item_at(&state.docs, main, item_x, item_y).is_some());
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), item_x, item_y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.focus(), FocusedContainer::Docs);
    assert!(state.docs.slash_panel().is_none());
}
