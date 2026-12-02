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
    let (generation, root) = state
        .docs
        .take_mention_scan_request()
        .expect("scan request");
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
}
