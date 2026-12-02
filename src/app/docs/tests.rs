//! Docs 树与面板纯数据模型单测。

use crate::app::prompt::Prompt;
use crate::tiling::PaneId;

use super::{DocsFolder, DocsItem, DocsMode, DocsPanel, DocsRowKind, DocsTree};

fn folder(id: i64, parent_id: Option<i64>, name: &str) -> DocsFolder {
    DocsFolder {
        id,
        parent_id,
        name: name.to_string(),
        collapsed: false,
    }
}

fn item(id: i64, folder_id: Option<i64>, name: &str, content: &str) -> DocsItem {
    DocsItem {
        id,
        folder_id,
        name: name.to_string(),
        content: content.to_string(),
        updated_at: 0,
    }
}

#[test]
fn docs_tree_orders_rows_preserves_collapse_and_enforces_three_level_depth() {
    let mut tree = DocsTree::new();
    tree.replace(
        vec![
            folder(30, Some(20), "Leaf"),
            folder(20, Some(10), "Sub"),
            folder(10, None, "RootFolder"),
        ],
        vec![
            item(2, Some(10), "InRootFolder", "a"),
            item(3, Some(20), "InSubFolder", "b"),
            item(4, Some(30), "InLeafFolder", "d"),
            item(1, None, "TopDoc", "c"),
        ],
    );

    assert_eq!(tree.folder_depth(10), Some(0));
    assert_eq!(tree.folder_depth(20), Some(1));
    assert_eq!(tree.folder_depth(30), Some(2));
    assert_eq!(tree.folder_depth(99), None);
    assert!(tree.can_create_subfolder(10));
    assert!(tree.can_create_subfolder(20));
    assert!(!tree.can_create_subfolder(30));

    assert_eq!(
        tree.doc_path(4).as_deref(),
        Some("/RootFolder/Sub/Leaf/InLeafFolder")
    );
    assert_eq!(tree.doc_path(1).as_deref(), Some("/TopDoc"));
    assert_eq!(tree.doc_path(999), None);

    let rows = tree.rows();
    assert_eq!(rows.len(), 7);
    assert_eq!(tree.folder_of_row(rows[0]).map(|f| f.id), Some(10));
    assert_eq!(rows[0].depth, 0);
    assert_eq!(tree.folder_of_row(rows[1]).map(|f| f.id), Some(20));
    assert_eq!(rows[1].depth, 1);
    assert_eq!(tree.folder_of_row(rows[2]).map(|f| f.id), Some(30));
    assert_eq!(rows[2].depth, 2);
    assert_eq!(tree.item_of_row(rows[3]).map(|i| i.id), Some(4));
    assert_eq!(rows[3].depth, 3);
    assert_eq!(tree.item_of_row(rows[4]).map(|i| i.id), Some(3));
    assert_eq!(rows[4].depth, 2);
    assert_eq!(tree.item_of_row(rows[5]).map(|i| i.id), Some(2));
    assert_eq!(rows[5].depth, 1);
    assert_eq!(tree.item_of_row(rows[6]).map(|i| i.id), Some(1));
    assert_eq!(rows[6].depth, 0);

    // 折叠态在 replace 后保持。
    tree.toggle_folder(10);
    assert_eq!(tree.rows().len(), 2);
    tree.replace(
        vec![
            folder(10, None, "RootFolder"),
            folder(20, Some(10), "Sub"),
            folder(30, Some(20), "Leaf"),
        ],
        vec![
            item(1, None, "TopDoc", "c"),
            item(4, Some(30), "InLeafFolder", "d"),
        ],
    );
    assert!(tree.folder(10).expect("folder 10").collapsed);
    assert_eq!(tree.rows().len(), 2);
}

#[test]
fn docs_panel_search_ignores_collapse_and_shows_three_level_ancestors() {
    let mut panel = DocsPanel::new();
    assert_eq!(panel.mode, DocsMode::Tree);
    panel.tree.replace(
        vec![
            folder(1, None, "Work"),
            folder(2, Some(1), "Rust"),
            folder(4, Some(2), "Tokio"),
            folder(3, None, "Other"),
        ],
        vec![
            item(10, Some(4), "Async Notes", ""),
            item(11, Some(3), "Cooking", ""),
        ],
    );
    panel.tree.toggle_folder(1);
    assert_eq!(panel.rows().len(), 3);

    panel.search = crate::app::overlay::TextInput::new("async");
    let filtered = panel.rows();
    assert_eq!(filtered.len(), 4);
    assert_eq!(filtered[0].kind, DocsRowKind::Folder);
    assert_eq!(panel.tree.folder_of_row(filtered[0]).map(|f| f.id), Some(1));
    assert_eq!(panel.tree.folder_of_row(filtered[1]).map(|f| f.id), Some(2));
    assert_eq!(panel.tree.folder_of_row(filtered[2]).map(|f| f.id), Some(4));
    assert_eq!(panel.tree.item_of_row(filtered[3]).map(|i| i.id), Some(10));
    assert_eq!(filtered[3].depth, 3);

    // 清空搜索恢复原折叠态。
    panel.search.clear();
    assert_eq!(panel.rows().len(), 3);
}

#[test]
fn docs_panel_tracks_pending_saves_stash_and_tree_restore() {
    let mut panel = DocsPanel::new();
    panel
        .tree
        .replace(vec![], vec![item(5, None, "Note", "body")]);

    panel.mark_pending(5);
    panel.mark_pending(5);
    assert_eq!(panel.pending_saves(), &[5]);
    assert!(panel.is_pending(5));
    panel.clear_pending(5);
    assert!(!panel.is_pending(5));

    panel.editing = Some(5);
    panel.enter_tree_view();
    assert_eq!(panel.tree_restore_target(), Some(5));

    let mut editor = Prompt::new_docs(PaneId::from_raw_for_test(1));
    editor.set_text("draft");
    panel.stash_editor(5, editor.history());
    assert!(panel.editor_stash().is_some());
    assert_eq!(panel.take_editor_stash().map(|s| s.doc_id), Some(5));
    assert!(panel.editor_stash().is_none());
}

#[test]
fn docs_tree_doc_path_returns_none_on_cyclic_folder_ancestors() {
    let mut tree = DocsTree::new();
    tree.replace(
        vec![folder(1, Some(2), "A"), folder(2, Some(1), "B")],
        vec![item(10, Some(1), "CyclicDoc", "")],
    );
    assert_eq!(tree.folder_depth(1), None);
    assert_eq!(tree.doc_path(10), None);
}
