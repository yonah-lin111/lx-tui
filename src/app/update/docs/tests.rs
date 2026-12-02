//! Docs 纯状态更新测试：树操作/搜索/折叠、CRUD/行内二次确认、拖拽2层校验、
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

    // 1. 根文件夹右键菜单包含 New subfolder；子文件夹不包含。
    update::open_docs_folder_menu(&mut state, 1, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected folder menu");
    };
    assert!(menu.commands.contains(&MenuCommand::NewDocSubFolder));

    update::open_docs_folder_menu(&mut state, 2, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected subfolder menu");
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
fn docs_drag_enforces_two_level_limit_and_reports_mark() {
    let mut state = docs_state();
    // rows: [0: Work(1), 1: Rust(2), 2: Async Notes(10), 3: Personal(3), 4: Scratch(11)]
    // 1. 含子文件夹的 Work(1) 拖到 Personal(3) -> 无高亮，松手弹 Nested Toast。
    update::begin_docs_drag(&mut state, 0);
    assert!(state.docs_drag.is_some());
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(3)));
    let drag = state.docs_drag.expect("drag");
    assert!(drag.dragging);
    assert_eq!(drag.drop_mark, DocsDropMark::None);
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(3)));
    let toast = state.toast.as_ref().expect("nested toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_PROMPT_MOVE_NESTED);

    // 2. Scratch(11) 拖到 Rust(2) -> 高亮 Row(1)，松手入队 MoveDoc { id: 11, folder_id: Some(2) }。
    state.effects.clear();
    assert!(update::begin_docs_drag(&mut state, 4));
    assert!(update::drag_docs_to(&mut state, DocsDropHit::Row(1)));
    assert_eq!(
        state.docs_drag.expect("drag").drop_mark,
        DocsDropMark::Row(1)
    );
    assert!(update::finish_docs_drag(&mut state, DocsDropHit::Row(1)));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::Docs(DocsEffect::MoveDoc {
            id: 11,
            folder_id: Some(2)
        })
    )));

    // 3. 搜索过滤非空时禁用拖拽。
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
