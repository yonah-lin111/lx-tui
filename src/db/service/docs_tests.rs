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
    let _sub = db.create_doc_folder(Some(f1), "Sub").expect("sub");
    svc.reload_docs_tree(&mut state);

    // 含子文件夹不能整体移入另一文件夹。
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
    assert_eq!(toast.message, text::TOAST_PROMPT_MOVE_NESTED);
    assert_eq!(toast.anchor, Some(state.docs.id()));
}

#[test]
fn docs_save_content_failure_resets_autosave_and_shutdown_commits_dirty_doc() {
    // 1. 失败分支：无数据库时 SaveContent 弹 Toast 并重置 autosave。
    let mut no_db = Persistence::without_database();
    let mut state = AppState::demo();
    state.docs_panel.loaded = true;
    state.docs.insert_str("unsaved");
    let rev = state.docs.revision();
    let editor_id = state.docs.id();
    no_db.execute_docs_effect(
        &mut state,
        Effect::Docs(DocsEffect::SaveContent {
            id: 1,
            content: "unsaved".into(),
            editor: editor_id,
            revision: rev,
        }),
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
