//! 远程工作区 Prompt 持久化与记录更新回归测试。
//!
//! 覆盖所有原读取 `workspace.cwd` 导致在远程工作区（`cwd == None`、`persistence_key() == Some("remote://<host_id>")`）
//! 下静默早退的写路径：草稿升格、新建文件夹/条目、正文保存与自动保存、Recent 刷新、重命名、删除、
//! 多页增删/Fork/切页记忆、树拖拽移动、Todo 绑定与状态双向回写、`/title` 后台生成回写，以及
//! 失效远程主机可读写与无路径本地工作区静默不落库边界。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;
use crate::app::actions::OverlayKey;
use crate::app::overlay::{NewNodeKind, Overlay, RenameTarget, TextInput};
use crate::app::prompt::{PromptDropHit, PromptEditing, PromptMode, PromptPageId};
use crate::app::state::{ModelsSnapshot, Workspace, WorkspaceRemote, remote_workspace_key};
use crate::app::update::{
    apply_editor, apply_overlay_key, begin_prompt_drag, commit_editing_prompt, commit_new_node,
    commit_prompt_rename, commit_save_draft, delete_prompt_folder, delete_prompt_item,
    drag_prompt_to, edit_prompt_item, finish_prompt_drag, fork_prompt_page, open_new_folder,
    open_new_page, open_new_prompt, open_prompt_item_page, open_prompt_page, open_saved_draft,
    open_temp_prompt, perform_delete_page, save_prompt_now, select_prompt_page,
    set_current_page_todo_binding, show_prompt_tree, switch_workspace, tick,
};
use crate::config::ai::{
    AiSettings, ModelConfig, ModelSelection, ProviderConfig, ProviderOptions, ProviderTransport,
};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{FolderRecord, PromptPageRecord, PromptRecord, PromptTodoBinding};

const AUTOSAVE_WAIT: Duration = Duration::from_millis(850);

fn remote_demo_state(host_id: &str, host_available: bool) -> (AppState, PathBuf) {
    let key = remote_workspace_key(host_id);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_remote(
        host_id.to_string(),
        WorkspaceRemote {
            host_id: host_id.to_string(),
            display_target: format!("user@{host_id}"),
            scope_key: key.clone(),
            host_available,
        },
    );
    state.active_workspace = 0;
    state.prompt_pinned = None;
    state.prompt_root = None;
    assert!(
        state.workspaces[0].cwd.is_none(),
        "远程工作区 cwd 必须为 None"
    );
    assert_eq!(state.workspaces[0].persistence_key(), Some(key.as_path()));
    (state, key)
}

fn sample_title_models() -> ModelsSnapshot {
    let mut models = BTreeMap::new();
    models.insert(
        "title-fast".to_string(),
        ModelConfig {
            id: "title-fast".to_string(),
            name: "Title Fast".to_string(),
            transport: None,
            limit: None,
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: None,
            extra: serde_json::Map::new(),
        },
    );
    let mut providers = BTreeMap::new();
    providers.insert(
        "p".to_string(),
        ProviderConfig {
            id: "p".to_string(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "Provider".to_string(),
            options: ProviderOptions {
                api_key: Some("test-key".to_string()),
                base_url: "https://api.example.invalid/v1".to_string(),
            },
            models,
            extra: serde_json::Map::new(),
        },
    );
    ModelsSnapshot {
        settings: AiSettings {
            enabled_providers: vec!["p".to_string()],
            providers,
            default_model: Some(ModelSelection {
                provider: "p".to_string(),
                model: "title-fast".to_string(),
                variant: None,
            }),
            recent_models: Vec::new(),
            favorite_models: Vec::new(),
            title_summary: Some(ModelSelection {
                provider: "p".to_string(),
                model: "title-fast".to_string(),
                variant: None,
            }),
            recap_enabled: true,
            update_plan_enabled: true,
            recap_summary: None,
            compact_summary: None,
            report_summary: None,
            title_language: None,
            stream_idle_timeout_ms: None,
            web_search: Default::default(),
            extra: serde_json::Map::new(),
        },
    }
}

fn seed_remote_tree(state: &mut AppState, key: &Path) {
    let folders = vec![
        FolderRecord {
            id: 1,
            parent_id: None,
            name: "ops".into(),
        },
        FolderRecord {
            id: 2,
            parent_id: Some(1),
            name: "win".into(),
        },
    ];
    let prompts = vec![
        PromptRecord {
            id: 10,
            folder_id: None,
            name: "deploy".into(),
            content: "&&& add --start\n{title: First}\nbody 1\n&&& add --end".into(),
            active_page_id: Some(100),
            pages: vec![
                PromptPageRecord {
                    id: 100,
                    position: 0,
                    name: "Page 1".into(),
                    content: "&&& add --start\n{title: First}\nbody 1\n&&& add --end".into(),
                    updated_at: 10,
                    todo_binding: None,
                },
                PromptPageRecord {
                    id: 101,
                    position: 1,
                    name: "Page 2".into(),
                    content: "&&& bug --start\n{title: Second}\nbody 2\n&&& bug --end".into(),
                    updated_at: 20,
                    todo_binding: None,
                },
            ],
        },
        PromptRecord {
            id: 12,
            folder_id: Some(2),
            name: "nested".into(),
            content: "nested body".into(),
            active_page_id: Some(120),
            pages: vec![PromptPageRecord {
                id: 120,
                position: 0,
                name: "Page 1".into(),
                content: "nested body".into(),
                updated_at: 15,
                todo_binding: None,
            }],
        },
    ];
    apply_prompt_tree(state, 0, key, folders, prompts);
    state.effects.clear();
}

#[test]
fn remote_workspace_save_draft_and_create_nodes_emit_remote_key_effects() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);

    // 1. Temp 草稿保存：save_prompt_now 打开 SaveDraft 弹窗，提交后关闭弹窗并发出 SaveDraft 效应。
    assert!(open_temp_prompt(&mut state));
    state.prompt.insert_str("win box note");
    save_prompt_now(&mut state);
    assert!(matches!(state.overlay, Some(Overlay::SaveDraft(_))));
    if let Some(Overlay::SaveDraft(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("WinNote");
    }
    commit_save_draft(&mut state);
    assert!(
        state.overlay.is_none(),
        "远程工作区 SaveDraft 提交后必须关闭浮层"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SaveDraft { workspace, name, pages, .. }
                if workspace == &key
                    && name == "WinNote"
                    && pages.first().is_some_and(|p| p.content == "win box note")
        )),
        "SaveDraft 必须携带 remote://<host_id> 持久化键"
    );

    // 2. 树视图新建文件夹与新建条目：必须发出 CreateFolder / CreatePrompt 效应。
    state.effects.clear();
    open_new_folder(&mut state, None);
    if let Some(Overlay::NewNode(dialog)) = state.overlay.as_mut() {
        assert!(matches!(
            dialog.kind,
            NewNodeKind::Folder { parent_id: None }
        ));
        dialog.name = TextInput::new("scripts");
    }
    commit_new_node(&mut state);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::CreateFolder { workspace, parent_id: None, name }
                if workspace == &key && name == "scripts"
        )),
        "CreateFolder 必须携带 remote://<host_id> 持久化键"
    );

    state.effects.clear();
    open_new_prompt(&mut state, Some(1));
    if let Some(Overlay::NewNode(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("healthcheck");
    }
    commit_new_node(&mut state);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::CreatePrompt { workspace, folder_id: Some(1), name }
                if workspace == &key && name == "healthcheck"
        )),
        "CreatePrompt 必须携带 remote://<host_id> 持久化键"
    );
}

#[test]
fn remote_workspace_commit_prompt_buffer_and_autosave_emit_save_content_and_touch_recent() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);
    assert!(edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();

    // 1. 手动保存（save_prompt_now）必须更新内存正文、刷新 updated_at（驱动 Recent）并发出 SavePromptContent。
    state.prompt.insert_str("\nextra line");
    save_prompt_now(&mut state);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SavePromptContent { workspace, id: 10, page_id: 100, content, .. }
                if workspace == &key && content.ends_with("\nextra line")
        )),
        "手动保存必须发出 SavePromptContent"
    );
    let page = state.workspaces[0]
        .prompt_panel
        .tree
        .item(10)
        .and_then(|item| item.page(PromptPageId::Saved(100)))
        .expect("saved page 100");
    assert!(page.content.ends_with("\nextra line"));
    assert!(
        page.updated_at > 10,
        "保存后必须刷新 updated_at 以更新 Recent 抽屉排序"
    );
    assert!(state.workspaces[0].prompt_panel.page_pending(10, 100));

    // 2. 800ms 静置自动保存（tick）也必须发出 SavePromptContent。
    state.effects.clear();
    let t0 = Instant::now();
    apply_editor(&mut state, EditorCommand::InsertText(" autosaved".into()));
    tick(&mut state, t0);
    tick(&mut state, t0 + AUTOSAVE_WAIT);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SavePromptContent { workspace, id: 10, page_id: 100, content, .. }
                if workspace == &key && content.ends_with(" autosaved")
        )),
        "800ms 自动保存必须发出 SavePromptContent"
    );

    // 3. 显式 commit_editing_prompt 也正常落库。
    state.effects.clear();
    apply_editor(&mut state, EditorCommand::InsertText(" final".into()));
    commit_editing_prompt(&mut state);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SavePromptContent { workspace, id: 10, page_id: 100, content, .. }
            if workspace == &key && content.ends_with(" final")
    )));
}

#[test]
fn remote_workspace_rename_delete_move_and_page_mutations_emit_effects() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);

    // 1. 重命名文件夹与条目。
    commit_prompt_rename(
        &mut state,
        RenameTarget::PromptFolder {
            workspace: 0,
            folder_id: 1,
        },
        "ops-renamed".into(),
    );
    commit_prompt_rename(
        &mut state,
        RenameTarget::PromptItem {
            workspace: 0,
            item_id: 10,
        },
        "deploy-renamed".into(),
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::RenameFolder { workspace, id: 1, name }
            if workspace == &key && name == "ops-renamed"
    )));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::RenamePrompt { workspace, id: 10, name }
            if workspace == &key && name == "deploy-renamed"
    )));

    // 2. 新建页、Fork 页、切页、Recent 切页、草稿升格后切页、跨模块指定页与删除页。
    assert!(edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();
    assert!(open_new_page(&mut state));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::CreatePage { workspace, id: 10, content, .. }
            if workspace == &key && content.is_empty()
    )));

    state.effects.clear();
    assert!(fork_prompt_page(
        &mut state,
        0,
        PromptEditing::Item(10),
        PromptPageId::Saved(100)
    ));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::CreatePage { workspace, id: 10, content, .. }
            if workspace == &key && content.contains("body 1")
    )));

    state.effects.clear();
    assert!(select_prompt_page(&mut state, PromptPageId::Saved(101)));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetActivePage { workspace, id: 10, page_id: 101 }
            if workspace == &key
    )));

    state.effects.clear();
    assert!(open_prompt_page(&mut state, 10, PromptPageId::Saved(100)));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetActivePage { workspace, id: 10, page_id: 100 }
            if workspace == &key
    )));

    state.effects.clear();
    assert!(open_prompt_item_page(&mut state, 0, 10, 101));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetActivePage { workspace, id: 10, page_id: 101 }
            if workspace == &key
    )));

    state.effects.clear();
    assert!(open_saved_draft(&mut state, 0, 10, 0));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetActivePage { workspace, id: 10, page_id: 100 }
            if workspace == &key
    )));

    state.effects.clear();
    assert!(perform_delete_page(
        &mut state,
        0,
        PromptEditing::Item(10),
        PromptPageId::Saved(101)
    ));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::DeletePage { workspace, id: 10, page_id: 101 }
            if workspace == &key
    )));

    // 3. 树重载失效 active_page_id 修复（apply_prompt_tree）。
    state.effects.clear();
    let broken_prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "deploy".into(),
        content: "p1".into(),
        active_page_id: Some(9999),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: "p1".into(),
            updated_at: 10,
            todo_binding: None,
        }],
    }];
    apply_prompt_tree(&mut state, 0, &key, vec![], broken_prompts);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetActivePage { workspace, id: 10, page_id: 100 }
            if workspace == &key
    )));

    // 4. 树拖拽移动：把根层条目 10 拖入根文件夹 1。
    seed_remote_tree(&mut state, &key);
    show_prompt_tree(&mut state);
    let rows = state.workspaces[0].prompt_panel.rows().to_vec();
    let item_row = rows
        .iter()
        .position(|r| {
            state.workspaces[0]
                .prompt_panel
                .tree
                .item_of_row(*r)
                .is_some_and(|item| item.id == 10)
        })
        .expect("item 10 row");
    let folder_row = rows
        .iter()
        .position(|r| {
            state.workspaces[0]
                .prompt_panel
                .tree
                .folder_of_row(*r)
                .is_some_and(|folder| folder.id == 1)
        })
        .expect("folder 1 row");
    state.effects.clear();
    begin_prompt_drag(&mut state, item_row);
    drag_prompt_to(&mut state, PromptDropHit::Row(folder_row));
    finish_prompt_drag(&mut state, PromptDropHit::Row(folder_row));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::MovePrompt { workspace, id: 10, folder_id: Some(1) }
            if workspace == &key
    )));

    // 4b. 拖拽文件夹到根目录必须发出 MoveFolder。
    let rows_after = state.workspaces[0].prompt_panel.rows().to_vec();
    let sub_folder_row = rows_after
        .iter()
        .position(|r| {
            state.workspaces[0]
                .prompt_panel
                .tree
                .folder_of_row(*r)
                .is_some_and(|folder| folder.id == 2)
        })
        .expect("folder 2 row");
    state.effects.clear();
    begin_prompt_drag(&mut state, sub_folder_row);
    drag_prompt_to(&mut state, PromptDropHit::Root);
    finish_prompt_drag(&mut state, PromptDropHit::Root);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::MoveFolder { workspace, id: 2, parent_id: None }
            if workspace == &key
    )));

    // 5. 删除条目与文件夹。
    state.effects.clear();
    delete_prompt_item(&mut state, 0, 12);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::DeletePrompt { workspace, id: 12 }
            if workspace == &key
    )));

    state.effects.clear();
    delete_prompt_folder(&mut state, 0, 1);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::DeleteFolder { workspace, id: 1 }
            if workspace == &key
    )));
}

#[test]
fn remote_workspace_todo_binding_and_background_sync_emit_effects() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);
    state.todo.set_today_date("2026-12-07");
    let _ = state.todo.select_date("2026-12-07");
    let mut todo = TodoRecord::new_on(
        "2026-12-07",
        "Check Windows service",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    todo.id = "todo-win-1".into();
    todo.workspace_key = key.to_string_lossy().into_owned();
    state.todo.replace(vec![todo.clone()]);

    // 1. 绑定 Todo 到远程工作区当前页：必须推送 SetPromptPageTodoBinding。
    assert!(edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-win-1".into())),
    ));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetPromptPageTodoBinding { workspace, prompt_id: 10, page_id: 100, binding: Some(PromptTodoBinding::Item(id)) }
            if workspace == &key && id == "todo-win-1"
    )));

    // 2. 切到另一个工作区使远程工作区进入停泊态，再变更 Todo 状态：后台同步必须推送 SavePromptContent。
    state.workspaces.push(Workspace::single_terminal(
        "local".into(),
        Some(PathBuf::from("/local-ws")),
    ));
    switch_workspace(&mut state, 1);
    state.effects.clear();

    let mut updated = todo;
    updated.status = TodoStatus::InProgress;
    state.todo.replace(vec![updated]);
    assert!(crate::app::update::prompt::todo_bind::sync_all_bound_pages_from_todos(&mut state));
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SavePromptContent { workspace, id: 10, page_id: 100, content, .. }
                if workspace == &key && content.contains("&&& add --end in_progress")
        )),
        "停泊态远程工作区收到 Todo 状态变更后必须推送 SavePromptContent"
    );
}

#[test]
fn remote_workspace_background_title_generation_tracks_reorder_and_persists() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);
    state.models = sample_title_models();

    assert!(edit_prompt_item(&mut state, 0, 10));
    let text = "&&& addTemplate --start\n{title: First}\n\n- Description: Deploy service\n/title\n&&& addTemplate --end";
    state.prompt.set_text(text);
    let cursor = text.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);
    assert!(state.prompt.slash_confirm());
    assert!(crate::app::update::flush_prompt_title_action(&mut state));

    let req = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::GeneratePromptBlockTitle {
                request_id,
                workspace_index,
                editing,
                page_id,
                block_start_line,
                original_title,
                ..
            } => Some((
                *request_id,
                *workspace_index,
                *editing,
                *page_id,
                *block_start_line,
                original_title.clone(),
            )),
            _ => None,
        })
        .expect("GeneratePromptBlockTitle emitted");

    // 切到树视图并把另一个本地工作区插入到 index 0，使远程工作区索引从 0 变为 1。
    commit_editing_prompt(&mut state);
    show_prompt_tree(&mut state);
    state.workspaces.insert(
        0,
        Workspace::single_terminal("local".into(), Some(PathBuf::from("/local-ws"))),
    );
    state.active_workspace = 0;
    state.effects.clear();

    let applied = crate::app::update::on_prompt_block_title_generated(
        &mut state,
        req.0,
        req.1,
        req.2,
        req.3,
        req.4,
        req.5.as_deref(),
        Some("Deploy Windows Box"),
    );
    assert!(applied, "重排后的远程工作区必须能命中并写回生成标题");
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SavePromptContent { workspace, id: 10, page_id: 100, content, .. }
                if workspace == &key && content.contains("{title: Deploy Windows Box}")
        )),
        "后台回写标题必须携带 remote://<host_id> 发出 SavePromptContent"
    );
}

#[test]
fn remote_workspace_parked_background_title_uses_parked_editor_and_handles_failure() {
    let (mut state, key) = remote_demo_state("windows-box", true);
    seed_remote_tree(&mut state, &key);
    state.models = sample_title_models();

    // 1. 在远程工作区触发 /title 后切换到本地工作区，使远程工作区停泊在 ws.prompt 中。
    assert!(edit_prompt_item(&mut state, 0, 10));
    let base = "&&& addTemplate --start\n{title: First}\n\n- Description: Deploy service\n\n&&& addTemplate --end";
    state.prompt.set_text(base);
    let insert_at = base.find("\n&&& addTemplate --end").expect("end");
    state.prompt.set_cursor_offset(insert_at);
    state.prompt.insert_str("/title");
    assert!(!state.prompt.is_saved());
    assert!(state.prompt.slash_confirm());
    assert!(crate::app::update::flush_prompt_title_action(&mut state));

    let req = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::GeneratePromptBlockTitle {
                request_id,
                workspace_index,
                editing,
                page_id,
                block_start_line,
                original_title,
                ..
            } => Some((
                *request_id,
                *workspace_index,
                *editing,
                *page_id,
                *block_start_line,
                original_title.clone(),
            )),
            _ => None,
        })
        .expect("GeneratePromptBlockTitle emitted");

    state.workspaces.push(Workspace::single_terminal(
        "local".into(),
        Some(PathBuf::from("/local-ws")),
    ));
    switch_workspace(&mut state, 1);
    let parked_id = state.workspaces[0]
        .prompt
        .as_ref()
        .expect("remote workspace parked")
        .editor
        .id();
    assert_ne!(parked_id, state.prompt.id());
    state.effects.clear();

    // 2. 后台标题生成失败（None）时：必须恢复原标题、使用停泊编辑器的 id/revision 发出 SavePromptContent，
    //    并在 mark_prompt_page_persisted 后将停泊编辑器标记为已保存。
    let applied = crate::app::update::on_prompt_block_title_generated(
        &mut state,
        req.0,
        req.1,
        req.2,
        req.3,
        req.4,
        req.5.as_deref(),
        None,
    );
    assert!(applied);
    let (saved_prompt_id, saved_revision, saved_content) = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::SavePromptContent {
                workspace,
                id: 10,
                page_id: 100,
                content,
                prompt,
                revision,
            } if workspace == &key => Some((*prompt, *revision, content.clone())),
            _ => None,
        })
        .expect("SavePromptContent with remote key emitted");
    assert_eq!(
        saved_prompt_id, parked_id,
        "必须携带停泊编辑器而非展示区编辑器 id"
    );
    assert!(
        saved_content.contains("{title: First}"),
        "失败回退应恢复原标题"
    );
    let parked_rev = state.workspaces[0]
        .prompt
        .as_ref()
        .expect("parked")
        .editor
        .revision();
    assert_eq!(saved_revision, parked_rev);
    assert!(
        state.workspaces[0]
            .prompt
            .as_ref()
            .expect("parked")
            .editor
            .text()
            .contains("{title: First}"),
        "停泊编辑器正文必须同步恢复原标题"
    );
    assert!(state.workspaces[0].prompt_panel.page_pending(10, 100));

    crate::app::update::mark_prompt_page_persisted(
        &mut state,
        10,
        100,
        &saved_content,
        saved_prompt_id,
        saved_revision,
    );
    assert!(
        !state.workspaces[0].prompt_panel.page_pending(10, 100),
        "写库确认后目标远程工作区的待保存标记必须清除"
    );
    assert!(
        state.workspaces[0]
            .prompt
            .as_ref()
            .expect("parked")
            .editor
            .is_saved()
    );
}

#[test]
fn unavailable_remote_workspace_remains_writable_and_pathless_local_remains_noop() {
    // 1. 已从 remote.json 删除主机的失效远程工作区（host_available == false）仍保持可读写。
    let (mut state, key) = remote_demo_state("deleted-host", false);
    seed_remote_tree(&mut state, &key);
    assert!(open_temp_prompt(&mut state));
    state.prompt.insert_str("archive note");
    save_prompt_now(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SaveDraft { workspace, .. } if workspace == &key
    )));

    assert!(edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();
    state.prompt.insert_str(" updated");
    commit_editing_prompt(&mut state);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SavePromptContent { workspace, id: 10, .. } if workspace == &key
    )));

    // 2. 无路径本地工作区（cwd: None && remote: None）仍静默跳过持久化。
    let mut pathless = AppState::demo();
    pathless.workspaces[0].cwd = None;
    pathless.workspaces[0].remote = None;
    pathless.workspaces[0].prompt_panel.mode = PromptMode::Editor;
    assert!(open_temp_prompt(&mut pathless));
    pathless.prompt.insert_str("should not persist");
    save_prompt_now(&mut pathless);
    pathless.effects.clear();
    commit_save_draft(&mut pathless);
    assert!(
        !pathless
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SaveDraft { .. })),
        "无路径本地工作区不得发出 SaveDraft"
    );
}
