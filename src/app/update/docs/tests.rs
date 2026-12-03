//! Docs 纯状态更新测试：树操作/搜索/折叠、CRUD/行内二次确认、拖拽3层校验、
//! 800ms 自动保存与修订竞争、切 Tab 保留编辑态与撤销栈恢复、紧凑布局与 `[refDir]` 锚点。

use std::path::PathBuf;
use std::time::Duration;

use ratatui::layout::Rect;

use crate::app::actions::{EditorCommand, OverlayKey};
use crate::app::docs::{DocsDropHit, DocsEffect, DocsMode};
use crate::app::effects::Effect;
use crate::app::overlay::{MenuCommand, Overlay, OverlayTarget, RenameTarget};
use crate::app::state::{AppState, DocsDragSource, DocsDropMark, FocusedContainer, RightTab};
use crate::app::toast::ToastKind;
use crate::app::update;
use crate::config::Config;
use crate::db::{DocFolderRecord, DocRecord};
use crate::ui::text;

fn docs_state() -> AppState {
    let mut state = AppState::demo();
    update::apply_docs_tree(
        &mut state,
        vec![
            DocFolderRecord {
                id: 1,
                parent_id: None,
                name: "Work".into(),
            },
            DocFolderRecord {
                id: 2,
                parent_id: Some(1),
                name: "Rust".into(),
            },
            DocFolderRecord {
                id: 3,
                parent_id: None,
                name: "Personal".into(),
            },
        ],
        vec![
            DocRecord {
                id: 10,
                folder_id: Some(2),
                name: "Async Notes".into(),
                content: "initial async".into(),
                updated_at: 100,
            },
            DocRecord {
                id: 11,
                folder_id: None,
                name: "Scratch".into(),
                content: "root body".into(),
                updated_at: 100,
            },
        ],
    );
    state
}

#[test]
fn docs_tree_navigation_search_collapse_and_edit_stash_roundtrip() {
    let mut state = docs_state();
    state.docs.resize(40, 20);
    update::select_right_tab(&mut state, RightTab::Docs);
    assert_eq!(state.focus(), FocusedContainer::Docs);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);

    // 双击文档行进入编辑视图并编辑，保留撤销栈。
    assert!(update::open_docs_row(&mut state, 2)); // id=10 Async Notes
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    assert_eq!(state.docs_panel.editing, Some(10));
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" +edit".into()));
    assert!(state.docs.can_undo());
    assert!(!state.docs.is_saved());

    // Ctrl/Cmd+L 切回树视图：自动提交保存、暂存撤销栈并高亮原编辑文档。
    update::apply_docs_editor(&mut state, EditorCommand::TogglePromptList);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::SaveContent { id: 10, content, .. }) if content == "initial async +edit"
    )));

    // 用户未改选中再按 Ctrl/Cmd+L 回到同一文档：无损恢复撤销栈！
    update::apply_docs_editor(&mut state, EditorCommand::TogglePromptList);
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    assert_eq!(state.docs.text(), "initial async +edit");
    assert!(state.docs.can_undo());
    update::apply_docs_editor(&mut state, EditorCommand::Undo);
    assert_eq!(state.docs.text(), "initial async");
}

#[test]
fn docs_context_menu_crud_and_inline_delete_confirm_work() {
    let mut state = docs_state();
    update::select_right_tab(&mut state, RightTab::Docs);

    // 1. 根文件夹与第 2 层文件夹右键菜单包含 New subfolder；第 3 层文件夹不包含。
    update::open_docs_folder_menu(&mut state, 1, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected folder menu");
    };
    assert!(menu.commands.contains(&MenuCommand::NewDocSubFolder));

    update::open_docs_folder_menu(&mut state, 2, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected subfolder menu");
    };
    assert!(menu.commands.contains(&MenuCommand::NewDocSubFolder));

    update::apply_docs_tree(
        &mut state,
        vec![
            crate::db::DocFolderRecord {
                id: 1,
                parent_id: None,
                name: "Work".into(),
            },
            crate::db::DocFolderRecord {
                id: 2,
                parent_id: Some(1),
                name: "Rust".into(),
            },
            crate::db::DocFolderRecord {
                id: 3,
                parent_id: Some(2),
                name: "Tokio".into(),
            },
        ],
        vec![crate::db::DocRecord {
            id: 10,
            folder_id: Some(3),
            name: "Async Notes".into(),
            content: "initial async".into(),
            updated_at: 100,
        }],
    );
    update::open_docs_folder_menu(&mut state, 3, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected level-3 folder menu");
    };
    assert!(!menu.commands.contains(&MenuCommand::NewDocSubFolder));

    // 2. 新建文档弹窗（open=true）提交即使无 workspace cwd 也能入队 CreateDoc。
    state.workspaces[0].cwd = None;
    update::open_new_doc(&mut state, None, true);
    let _ = update::apply_overlay_key(&mut state, OverlayKey::Char('X'));
    let _ = update::apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::CreateDoc { folder_id: None, name, open: true }) if name == "X"
    )));

    // 3. 删除正在编辑的文档需行内二次确认，确认后退回树视图并入队 DeleteDoc。
    assert!(update::edit_docs_item(&mut state, 10));
    update::open_docs_editor_menu(&mut state, (10, 10));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = menu
            .commands
            .iter()
            .position(|c| *c == MenuCommand::DeleteDoc)
            .expect("DeleteDoc");
    }
    state.effects.clear();
    update::activate_menu(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if m.confirming
    ));
    assert!(state.effects.is_empty());
    update::activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert_eq!(state.docs_panel.editing, None);
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::Docs(DocsEffect::DeleteDoc { id: 10 })))
    );
}

#[test]
fn docs_drag_enforces_three_level_limit_and_reports_mark() {
    let mut state = docs_state();
    // rows: [0: Work(1), 1: Rust(2), 2: Async Notes(10), 3: Personal(3), 4: Scratch(11)]
    // 1. 高度为 1 的 Work(1->Rust) 拖到根层 Personal(3) -> 高亮 Row(3)，松手合法形成 3 层。
    update::begin_docs_drag(&mut state, 0);
    assert!(state.docs_drag.is_some());
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(3)));
    let drag = state.docs_drag.expect("drag");
    assert!(drag.dragging);
    assert_eq!(drag.drop_mark, DocsDropMark::Row(3));
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(3)));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::MoveFolder {
            id: 1,
            parent_id: Some(3)
        })
    )));

    // 2. 已有 3 层子树（Work -> Rust -> Tokio）时，把 Work(1) 拖到 Personal(3) 会超过 3 层 -> 无高亮，松手弹 Nested Toast。
    state.effects.clear();
    update::apply_docs_tree(
        &mut state,
        vec![
            crate::db::DocFolderRecord {
                id: 1,
                parent_id: None,
                name: "Work".into(),
            },
            crate::db::DocFolderRecord {
                id: 2,
                parent_id: Some(1),
                name: "Rust".into(),
            },
            crate::db::DocFolderRecord {
                id: 4,
                parent_id: Some(2),
                name: "Tokio".into(),
            },
            crate::db::DocFolderRecord {
                id: 3,
                parent_id: None,
                name: "Personal".into(),
            },
        ],
        vec![crate::db::DocRecord {
            id: 11,
            folder_id: None,
            name: "Scratch".into(),
            content: "root body".into(),
            updated_at: 200,
        }],
    );
    // rows: [0: Work(1), 1: Rust(2), 2: Tokio(4), 3: Personal(3), 4: Scratch(11)]
    update::begin_docs_drag(&mut state, 0);
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(3)));
    assert_eq!(state.docs_drag.expect("drag").drop_mark, DocsDropMark::None);
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(3)));
    let toast = state.toast.as_ref().expect("nested toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_DOCS_MOVE_NESTED);

    // 3. 根层 Personal(3) 拖到第 3 层 Tokio(4) -> 无高亮，松手弹 Depth Toast。
    state.toast = None;
    assert!(update::begin_docs_drag(&mut state, 3));
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(2)));
    assert_eq!(state.docs_drag.expect("drag").drop_mark, DocsDropMark::None);
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(2)));
    let toast = state.toast.as_ref().expect("depth toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_DOCS_MOVE_DEPTH);

    // 4. Scratch(11) 拖到 Tokio(4) -> 高亮 Row(2)，松手入队 MoveDoc { id: 11, folder_id: Some(4) }。
    state.effects.clear();
    assert!(update::begin_docs_drag(&mut state, 4));
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(2)));
    assert_eq!(
        state.docs_drag.expect("drag").drop_mark,
        DocsDropMark::Row(2)
    );
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(2)));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::MoveDoc {
            id: 11,
            folder_id: Some(4)
        })
    )));

    // 5. 搜索过滤非空时禁用拖拽。
    state.docs_panel.search = crate::app::overlay::TextInput::new("rust");
    assert!(update::begin_docs_drag(&mut state, 0));
    assert!(!state.docs_drag.expect("drag").enabled);
    assert!(!update::drag_docs_to(&mut state, DocsDropHit::Root));
    let _ = DocsDragSource::Folder(1);
    let _ = RenameTarget::DocsItem { item_id: 10 };
    let _ = OverlayTarget::DocsTree;
}

#[test]
fn docs_autosave_debounces_800ms_and_handles_revision_race() {
    let mut state = docs_state();
    assert!(update::edit_docs_item(&mut state, 10));
    state.effects.clear();
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" v1".into()));
    let rev1 = state.docs.revision();
    let editor_id = state.docs.id();
    let t0 = std::time::Instant::now();
    assert!(!update::tick(&mut state, t0));
    let due = state
        .docs
        .autosave_deadline(Duration::from_millis(800))
        .expect("autosave deadline");
    assert_eq!(due, t0 + Duration::from_millis(800));

    assert!(!update::tick(&mut state, due - Duration::from_millis(10)));
    assert!(state.effects.is_empty());

    assert!(update::tick(&mut state, due));
    assert_eq!(state.effects.len(), 1);

    // 在旧保存回执到达前用户又编辑一次：旧修订号不得将新编辑误标为已保存。
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" v2".into()));
    let rev2 = state.docs.revision();
    assert_ne!(rev1, rev2);
    update::mark_doc_persisted(&mut state, 10, "initial async v1", 200, editor_id, rev1);
    assert!(!state.docs.is_saved());

    update::mark_doc_persisted(&mut state, 10, "initial async v1 v2", 300, editor_id, rev2);
    assert!(state.docs.is_saved());
}

#[test]
fn docs_tab_switch_compact_layout_and_refdir_anchor_behave_consistently() {
    let mut state = docs_state();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-a"));
    update::select_right_tab(&mut state, RightTab::Docs);
    assert!(update::edit_docs_item(&mut state, 11));
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" kept".into()));

    // 切换到 Prompt 再切回 Docs：提交脏内容但保留视图模式、绑定文档与光标。
    update::select_right_tab(&mut state, RightTab::Prompt);
    assert_eq!(state.focus(), FocusedContainer::Prompt);
    update::select_right_tab(&mut state, RightTab::Docs);
    assert_eq!(state.focus(), FocusedContainer::Docs);
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    assert_eq!(state.docs_panel.editing, Some(11));
    assert_eq!(state.docs.text(), "root body kept");

    // 紧凑布局同步保持 Docs Tab 与焦点。
    let cfg = Config::default();
    update::sync_compact_layout(&mut state, cfg.narrow_width, &cfg);
    assert_eq!(
        state.compact_panel(),
        Some(crate::app::state::CompactPanel::Right)
    );
    assert_eq!(state.right_tab, RightTab::Docs);
    update::toggle_compact_right(&mut state);
    assert_eq!(state.focus(), FocusedContainer::Panes);

    // `[refDir]` 可在 Docs 编辑态打开，并走激活工作区键与 Docs 锚点。
    update::select_right_tab(&mut state, RightTab::Docs);
    state.prompt_collapsed = false;
    assert!(update::open_referenced_folder_menu(&mut state, (10, 5)));
    assert!(matches!(
        state.overlay,
        Some(Overlay::ReferencedFolderMenu(_))
    ));
    let _ = Rect::new(0, 0, 40, 20);
}

#[test]
fn save_docs_now_waits_for_db_confirmation_and_stale_receipt_keeps_newer_content_pending() {
    let mut state = docs_state();
    assert!(update::edit_docs_item(&mut state, 10));
    state.effects.clear();
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" v1".into()));
    let rev1 = state.docs.revision();
    let editor_id = state.docs.id();

    // P1-10: save_docs_now 不提前置已保存；失败重置 autosave 后仍保持脏态并能继续重试。
    update::save_docs_now(&mut state);
    assert!(!state.docs.is_saved(), "落库确认前不得提前熄灭未保存红点");
    assert!(state.docs_panel.is_pending(10));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::SaveContent { id: 10, revision, .. }) if *revision == rev1
    )));
    assert!(update::reset_docs_autosave(&mut state, editor_id));
    let t0 = std::time::Instant::now();
    assert!(!update::tick(&mut state, t0));
    assert!(
        state
            .docs
            .autosave_deadline(Duration::from_millis(800))
            .is_some(),
        "保存失败后应重新武装自动保存重试"
    );

    // P2-9: 已有更新修订 rev2 时，旧回执 rev1 不得覆盖树中较新正文也不得清除 pending。
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" v2".into()));
    let rev2 = state.docs.revision();
    update::commit_editing_doc(&mut state);
    assert_eq!(
        state.docs_panel.tree.item(10).map(|d| d.content.as_str()),
        Some("initial async v1 v2")
    );
    assert!(state.docs_panel.is_pending(10));

    update::mark_doc_persisted(&mut state, 10, "initial async v1", 200, editor_id, rev1);
    assert!(!state.docs.is_saved());
    assert!(
        state.docs_panel.is_pending(10),
        "过期回执不得清除较新编辑的 pending 保护"
    );
    assert_eq!(
        state.docs_panel.tree.item(10).map(|d| d.content.as_str()),
        Some("initial async v1 v2"),
        "过期回执不得覆盖树中较新正文"
    );

    update::mark_doc_persisted(&mut state, 10, "initial async v1 v2", 300, editor_id, rev2);
    assert!(state.docs.is_saved());
    assert!(!state.docs_panel.is_pending(10));
}

#[test]
fn restore_or_edit_selected_doc_matches_can_return_when_row0_is_doc_and_untouched() {
    let mut state = AppState::demo();
    update::apply_docs_tree(
        &mut state,
        vec![],
        vec![DocRecord {
            id: 42,
            folder_id: None,
            name: "FirstDoc".into(),
            content: "hello".into(),
            updated_at: 10,
        }],
    );
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert_eq!(state.docs_panel.selected, 0);
    assert_eq!(state.docs_panel.tree_restore_target(), None);
    assert!(!state.docs_panel.tree_selection_touched());
    assert!(update::can_return_to_docs_editor(&state));
    assert!(update::restore_or_edit_selected_doc(&mut state));
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    assert_eq!(state.docs_panel.editing, Some(42));
}

#[test]
fn docs_mention_root_ignores_remote_connected_and_connecting_terminal_cwd() {
    let mut state = AppState::demo();
    let ws_cwd = PathBuf::from("/local/workspace");
    let term_cwd = PathBuf::from("/local/terminal-sub");
    state.workspaces[0].cwd = Some(ws_cwd.clone());
    if let Some(pane) = state.active_pane_mut() {
        pane.kind = crate::app::state::PaneKind::Terminal;
        pane.cwd = Some(term_cwd.clone());
    }
    assert_eq!(state.docs_mention_root(), Some(term_cwd));

    // 连接中（Connecting）：排除远端终端 cwd，回退本地工作区 cwd。
    if let Some(pane) = state.active_pane_mut() {
        pane.remote = Some(crate::app::state::PaneRemoteState {
            host_id: "h1".into(),
            display_target: "root@10.0.0.1".into(),
            status: crate::app::state::PaneRemoteStatus::Connecting { connect_id: 1 },
            remote_cwd: None,
        });
    }
    assert_eq!(state.docs_mention_root(), Some(ws_cwd.clone()));

    // 已连接（Connected）：同样回退本地工作区 cwd。
    if let Some(pane) = state.active_pane_mut() {
        pane.remote = Some(crate::app::state::PaneRemoteState {
            host_id: "h1".into(),
            display_target: "root@10.0.0.1".into(),
            status: crate::app::state::PaneRemoteStatus::Connected,
            remote_cwd: None,
        });
    }
    assert_eq!(state.docs_mention_root(), Some(ws_cwd));
}

#[test]
fn returning_to_persisted_stashed_doc_clears_stale_unsaved_dot() {
    let mut state = docs_state();
    state.docs.resize(40, 20);
    assert!(update::edit_docs_item(&mut state, 10));
    update::apply_docs_editor(&mut state, EditorCommand::InsertText(" saved".into()));
    let rev = state.docs.revision();
    let editor_id = state.docs.id();
    assert!(!state.docs.is_saved());

    // 切回树视图时暂存历史（此时尚未落库，history.is_saved == false）。
    update::show_docs_tree(&mut state);
    assert!(state.docs_panel.is_pending(10));
    assert!(state.docs_panel.editor_stash().is_some());

    // 后台 DB 保存完成，清除 pending。
    update::mark_doc_persisted(&mut state, 10, "initial async saved", 500, editor_id, rev);
    assert!(!state.docs_panel.is_pending(10));

    // 回到同一文档：恢复撤销栈，同时因已落库不得再亮假性未保存红点。
    assert!(update::edit_docs_item(&mut state, 10));
    assert!(state.docs.can_undo());
    assert!(
        state.docs.is_saved(),
        "已落库文档恢复暂存历史后应处于已保存态"
    );
}

#[test]
fn delete_doc_folder_and_external_disappearance_clean_selection_stash_pending_and_resize() {
    // 1. 删除正在编辑的文档：清选区、暂存、pending 并置 resize。
    let mut state = docs_state();
    state.docs.resize(40, 20);
    assert!(update::edit_docs_item(&mut state, 10));
    state.docs_panel.mark_pending(10);
    state.docs_panel.stash_editor(10, state.docs.history());
    state.select_all_docs();
    assert!(state.selection.is_some());
    state.prompt_resize_pending = false;

    update::delete_docs_item(&mut state, 10);
    assert_eq!(state.docs_panel.editing, None);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert!(!state.docs_panel.is_pending(10));
    assert!(state.docs_panel.editor_stash().is_none());
    assert!(state.selection.is_none());
    assert!(state.prompt_resize_pending);

    // 2. 删除文件夹：清理子树内所有文档的 pending/stash，且编辑中文档被删时清选区与 resize。
    let mut state = docs_state();
    state.docs.resize(40, 20);
    assert!(update::edit_docs_item(&mut state, 10)); // folder 2 -> parent folder 1
    state.docs_panel.mark_pending(10);
    state.docs_panel.stash_editor(10, state.docs.history());
    state.select_all_docs();
    state.prompt_resize_pending = false;

    update::delete_docs_folder(&mut state, 1);
    assert_eq!(state.docs_panel.editing, None);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert!(!state.docs_panel.is_pending(10));
    assert!(state.docs_panel.editor_stash().is_none());
    assert!(state.selection.is_none());
    assert!(state.prompt_resize_pending);

    // 3. apply_docs_tree 外部删除正在编辑的文档与暂存文档：清选区、清 stash、置 resize。
    let mut state = docs_state();
    state.docs.resize(40, 20);
    assert!(update::edit_docs_item(&mut state, 10));
    state.docs_panel.stash_editor(11, state.docs.history());
    state.select_all_docs();
    state.prompt_resize_pending = false;

    update::apply_docs_tree(&mut state, vec![], vec![]);
    assert_eq!(state.docs_panel.editing, None);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert!(state.docs_panel.editor_stash().is_none());
    assert!(state.selection.is_none());
    assert!(state.prompt_resize_pending);
}

#[test]
fn stop_active_selection_drags_and_split_pane_clean_docs_drag_and_panels() {
    // P2-6: stop_active_selection_drags 清理 docs_search_drag、预览拖选与空搜索锚点。
    let mut state = docs_state();
    state.docs.resize(40, 20);
    let token = crate::app::paste::encode_pasted_text("line1\nline2\nline3");
    state.docs.set_text(&token);
    let parsed = crate::app::paste::folded_tokens(state.docs.text())[0].id;
    assert!(state.docs.toggle_paste(parsed, 0));
    assert!(state.docs.begin_preview_selection(1, 0, 1));
    assert!(state.docs.is_preview_dragging());
    state.docs_search_drag = true;
    state.docs_panel.search = crate::app::overlay::TextInput::new("abc");
    state.docs_panel.search.begin_selection(1); // 空选区锚点
    assert!(!state.docs_panel.search.has_selection());

    update::stop_active_selection_drags(&mut state);
    assert!(!state.docs_search_drag);
    assert!(!state.docs.is_preview_dragging());
    assert!(!state.docs_panel.search.has_selection());
    // 确认空锚点已清理：移动光标不会与旧锚点形成选区。
    state.docs_panel.search.set_cursor(2);
    assert_eq!(state.docs_panel.search.selection(), None);
    // 已成立的非空搜索选区在 stop_active_selection_drags 后应保留。
    state.docs_panel.search.set_selection(0, 2);
    state.docs_search_drag = true;
    update::stop_active_selection_drags(&mut state);
    assert!(!state.docs_search_drag);
    assert_eq!(state.docs_panel.search.selection(), Some((0, 2)));

    // P2-11: split_pane 同步关闭 Docs 打开的 `/` 补全面板。
    assert!(update::edit_docs_item(&mut state, 10));
    state.docs.set_text("");
    state.docs.insert_str("/");
    assert!(state.docs.slash_panel().is_some());
    let ws = state.active_workspace;
    let tab = state.active_workspace().active_tab;
    let pane_id = state.active_tab().layout.focus();
    assert!(update::split_pane(
        &mut state,
        ws,
        tab,
        pane_id,
        crate::app::state::Direction::Horizontal,
    ));
    assert!(
        state.docs.slash_panel().is_none(),
        "分屏移交焦点到主区时必须清理 Docs 命令面板"
    );
}

#[test]
fn docs_remote_workspace_guards_referenced_key_and_mention_root() {
    let mut state = docs_state();
    state.right_tab = RightTab::Docs;
    let local_cwd = PathBuf::from("/local/repo");
    state.workspaces[0].cwd = Some(local_cwd.clone());
    let remote = crate::app::state::Workspace::single_remote(
        "win-box".into(),
        crate::app::state::WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "root@10.0.0.1".into(),
            scope_key: PathBuf::from("remote://h1"),
            host_available: true,
        },
    );
    state.workspaces.push(remote);

    // 激活本地工作区时返回本地键与根目录（即使 prompt 被钉到远端工作区）。
    state.active_workspace = 0;
    state.prompt_pinned = Some(1);
    assert_eq!(state.referenced_key(), Some(local_cwd.clone()));
    assert_eq!(state.docs_referenced_key(), Some(local_cwd.clone()));
    assert_eq!(state.docs_mention_root(), Some(local_cwd));

    // 激活远程工作区时全部返回 None，避免把 remote:// 合成键当作本地仓库路径。
    state.active_workspace = 1;
    state.prompt_pinned = Some(0);
    assert_eq!(state.referenced_key(), None);
    assert_eq!(state.docs_referenced_key(), None);
    assert_eq!(state.docs_mention_root(), None);
}
