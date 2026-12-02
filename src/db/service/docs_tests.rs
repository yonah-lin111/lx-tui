//! Docs 持久化服务（`db::service::docs`）单元测试：
//! 惰性加载、Folder/Doc CRUD、`CreateDoc.open` 分流、Move 非法回灌与 Toast、SaveContent 与 shutdown 兜底。

use crate::app::docs::{DocsEffect, DocsMode};
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::ToastKind;
use crate::app::update;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::ui::text;

fn service() -> Persistence {
    Persistence::with_database(Database::open_in_memory().expect("in-memory db"))
}

#[test]
fn docs_lazy_load_folder_doc_crud_and_open_flag_work() {
    let mut svc = service();
    let mut state = AppState::demo();
    assert!(!state.docs_panel.loaded);

    assert!(svc.pump(&mut state));
    assert!(state.docs_panel.loaded);
    assert!(state.docs_panel.tree.items().is_empty());

    // 1. 新建根文件夹与子文件夹。
    state.effects.push(Effect::Docs(DocsEffect::CreateFolder {
        parent_id: None,
        name: "Notes".into(),
    }));
    svc.pump(&mut state);
    assert_eq!(state.docs_panel.tree.folders().len(), 1);
    let root_id = state.docs_panel.tree.folders()[0].id;

    // 2. 右键新建文档（open = false）：停留在树视图并选中。
    state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
        folder_id: Some(root_id),
        name: "TreeNote".into(),
        open: false,
    }));
    svc.pump(&mut state);
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    let doc1_id = state.docs_panel.tree.items()[0].id;
    assert_eq!(
        state.docs_panel.row_of_item(doc1_id),
        Some(state.docs_panel.selected)
    );

    // 3. 工具栏 [+] 新建文档（open = true）：直接打开进入编辑视图。
    state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
        folder_id: None,
        name: "QuickNote".into(),
        open: true,
    }));
    svc.pump(&mut state);
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    let doc2_id = state.docs_panel.tree.items()[1].id;
    assert_eq!(state.docs_panel.editing, Some(doc2_id));

    // 4. 重命名与删除。
    state.effects.push(Effect::Docs(DocsEffect::RenameDoc {
        id: doc2_id,
        name: "QuickRenamed".into(),
    }));
    svc.pump(&mut state);
    assert_eq!(
        state.docs_panel.tree.item(doc2_id).map(|d| d.name.as_str()),
        Some("QuickRenamed")
    );

    state
        .effects
        .push(Effect::Docs(DocsEffect::DeleteDoc { id: doc2_id }));
    svc.pump(&mut state);
    assert!(state.docs_panel.tree.item(doc2_id).is_none());
    assert_eq!(state.docs_panel.mode, DocsMode::Tree);
    assert_eq!(state.docs_panel.editing, None);
}

#[test]
fn docs_move_rejects_invalid_drop_with_db_reload_and_danger_toast() {
    let mut svc = service();
    let mut state = AppState::demo();
    svc.pump(&mut state);

    let db = svc.database().expect("db");
    let f1 = db.create_doc_folder(None, "F1").expect("f1");
    let f2 = db.create_doc_folder(None, "F2").expect("f2");
    let sub = db.create_doc_folder(Some(f1), "Sub").expect("sub");
    let _leaf = db.create_doc_folder(Some(sub), "Leaf").expect("leaf");
    svc.reload_docs_tree(&mut state);

    // 含 2 层子孙的 F1（总高 3 层）不能整体移入另一文件夹。
    state.effects.push(Effect::Docs(DocsEffect::MoveFolder {
        id: f1,
        parent_id: Some(f2),
    }));
    svc.pump(&mut state);
    assert_eq!(
        state.docs_panel.tree.folder(f1).and_then(|f| f.parent_id),
        None
    );
    let toast = state.toast.as_ref().expect("danger toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_DOCS_MOVE_NESTED);
    assert_eq!(toast.anchor, Some(state.docs.id()));
}

#[test]
fn docs_save_content_failure_resets_autosave_and_shutdown_commits_dirty_doc() {
    // 1. 失败分支：无数据库时 SaveContent 弹 Toast、重置 autosave 并返回 changed = true。
    let mut no_db = Persistence::without_database();
    let mut state = AppState::demo();
    state.docs_panel.loaded = true;
    state.docs.insert_str("unsaved");
    let rev = state.docs.revision();
    let editor_id = state.docs.id();
    let changed = no_db.execute_docs_effect(
        &mut state,
        Effect::Docs(DocsEffect::SaveContent {
            id: 1,
            content: "unsaved".into(),
            editor: editor_id,
            revision: rev,
        }),
    );
    assert!(
        changed,
        "SaveContent 失败写入 Toast 时必须返回 changed = true"
    );
    assert!(!state.docs.is_saved());
    let toast = state.toast.as_ref().expect("save failed toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_DOCS_SAVE_FAILED);
    assert_eq!(toast.anchor, Some(state.docs.id()));

    // 2. 正常库：shutdown 自动提交编辑中未保存正文。
    let mut svc = service();
    let mut state = AppState::demo();
    svc.pump(&mut state);
    state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
        folder_id: None,
        name: "ShutdownNote".into(),
        open: true,
    }));
    svc.pump(&mut state);
    let doc_id = state.docs_panel.editing.expect("editing");
    state.docs.insert_str("persisted on shutdown");
    assert!(!state.docs.is_saved());

    svc.shutdown(&mut state);
    assert!(state.docs.is_saved());
    let saved = svc
        .database()
        .expect("db")
        .list_docs()
        .expect("list docs")
        .into_iter()
        .find(|d| d.id == doc_id)
        .expect("saved doc");
    assert_eq!(saved.content, "persisted on shutdown");
    let _ = update::docs_tree_visible_rows(&state);
}

#[test]
fn referenced_folder_db_failures_return_changed_and_clear_docs_sync() {
    let mut no_db = Persistence::without_database();
    let mut state = AppState::demo();
    let ws = std::path::PathBuf::from("/tmp/ws-ref-fail");
    state.workspaces[0].cwd = Some(ws.clone());
    state.docs_panel.loaded = true;
    state.right_tab = crate::app::state::RightTab::Docs;

    // 预填充一条 Docs refDir，确认无 DB 重载时会同步清空。
    state
        .docs
        .sync_referenced_folders(&[crate::app::referenced::ReferencedFolder {
            id: 7,
            path: std::path::PathBuf::from("/tmp/ref-a"),
        }]);
    assert!(no_db.reload_referenced(&mut state, &ws));
    state.docs.insert_str("@");
    state
        .docs
        .mention_set_tab(crate::app::prompt::MentionTab::RefDir);
    assert!(
        state
            .docs
            .mention()
            .is_none_or(|panel| panel.items().is_empty()),
        "无数据库分支重载 referenced 后必须同步清空 Docs refDir"
    );
    state.docs.clear_panel();

    // AddReferencedFolder 失败返回 changed = true 且挂载错误 Toast。
    state.toast = None;
    state.effects.push(Effect::AddReferencedFolder {
        workspace: ws.clone(),
        path: "/tmp/ref-b".into(),
        anchor: (5, 5),
    });
    assert!(no_db.pump(&mut state));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::TOAST_REFERENCED_SAVE_FAILED)
    );

    // DeleteReferencedFolder 失败返回 changed = true 且挂载错误 Toast。
    state.toast = None;
    state.effects.push(Effect::DeleteReferencedFolder {
        workspace: ws,
        id: 7,
    });
    assert!(no_db.pump(&mut state));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::TOAST_REFERENCED_DELETE_FAILED)
    );
}
