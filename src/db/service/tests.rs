//! 持久化服务单元测试：启动信任、效应执行与提示词树载入。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::app::effects::{Effect, PromptPageDraft};
use crate::app::prompt::PromptEditing;

/// 独立临时库路径。
pub(super) fn temp_db_path(label: &str) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("lx-tui-service-{label}-{nanos:x}-{sequence:x}"))
        .join("lx.db")
}

/// 独立工作区路径（不要求磁盘存在）。
pub(super) fn workspace_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("lx-tui-service-ws-{label}"))
}

/// demo 状态并把活动工作区 cwd 指向给定路径。
pub(super) fn state_with_cwd(cwd: &std::path::Path) -> AppState {
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(cwd.to_path_buf());
    state
}

/// 构造服务：数据库已信任该工作区。
pub(super) fn trusted_service(label: &str) -> (Persistence, AppState, PathBuf, PathBuf) {
    let db_path = temp_db_path(label);
    let cwd = workspace_path(label);
    let database = Database::open(&db_path).expect("db opens");
    database
        .trust_workspace(&cwd, "workspace")
        .expect("trust recorded");
    let state = state_with_cwd(&cwd);
    let service = Persistence::with_database(database);
    (service, state, cwd, db_path)
}

#[test]
fn is_trusted_reports_workspace_rows() {
    let db_path = temp_db_path("is-trusted");
    let cwd = workspace_path("is-trusted");
    let database = Database::open(&db_path).expect("db opens");
    let service = Persistence::with_database(database);
    assert!(!service.is_trusted(&cwd), "未登记路径不信任");
    assert!(service.trust_path(&cwd, "ws"), "登记成功");
    assert!(service.is_trusted(&cwd), "登记后信任");
}

#[test]
fn trust_path_records_workspace() {
    let (service, _state, _, _) = trusted_service("trust-path");
    let target = workspace_path("trust-path-new");
    assert!(service.trust_path(&target, "new"));
    assert!(
        service
            .db
            .as_ref()
            .expect("db")
            .is_trusted(&target)
            .expect("query"),
        "信任已写入"
    );
}

#[test]
fn check_trust_effect_creates_workspace_when_trusted() {
    let (mut service, mut state, _cwd, _) = trusted_service("check-trusted");
    let target = workspace_path("check-trusted-new");
    service
        .db
        .as_ref()
        .expect("db")
        .trust_workspace(&target, "new")
        .expect("trust");
    state.effects.push(Effect::CheckTrust {
        path: target.clone(),
        root: None,
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace {
            cwd: target.clone(),
        },
    });
    assert!(service.pump(&mut state));
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.workspaces[1].cwd.as_deref(), Some(target.as_path()));
}

#[test]
fn check_trust_effect_opens_dialog_when_untrusted() {
    let (mut service, mut state, _, _) = trusted_service("check-untrusted");
    let target = workspace_path("check-untrusted-new");
    state.effects.push(Effect::CheckTrust {
        path: target.clone(),
        // 非 git 路径的仓库根即自身。
        root: Some(target.clone()),
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace { cwd: target },
    });
    assert!(service.pump(&mut state));
    assert!(matches!(
        state.overlay,
        Some(crate::app::overlay::Overlay::TrustWorkspace(_))
    ));
    assert_eq!(state.workspaces.len(), 1);
}

#[test]
fn check_trust_effect_requests_root_resolution_for_unknown_worktree() {
    let (mut service, mut state, _, _) = trusted_service("check-resolve");
    let target = workspace_path("check-resolve-worktree");
    state.effects.push(Effect::CheckTrust {
        path: target.clone(),
        root: None,
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace {
            cwd: target.clone(),
        },
    });
    assert!(service.pump(&mut state));
    assert!(state.overlay.is_none(), "尚未解析出仓库根不弹浮层");
    assert!(matches!(
        state.trust_resolutions.as_slice(),
        [resolution] if resolution.path == target
    ));
    assert_eq!(state.workspaces.len(), 1, "未信任不创建");
}

#[test]
fn check_trust_effect_root_trusted_resumes_without_recording_worktree() {
    let (mut service, mut state, _, _) = trusted_service("check-root-trusted");
    let repo_root = workspace_path("check-root-trusted-repo");
    service
        .db
        .as_ref()
        .expect("db")
        .trust_workspace(&repo_root, "repo")
        .expect("trust root");
    let worktree = workspace_path("check-root-trusted-wt");
    state.effects.push(Effect::CheckTrust {
        path: worktree.clone(),
        root: Some(repo_root.clone()),
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace {
            cwd: worktree.clone(),
        },
    });
    assert!(service.pump(&mut state));
    assert_eq!(state.workspaces.len(), 2, "仓库根已信任直接续作");
    assert!(state.overlay.is_none(), "不弹信任浮层");
    let db = service.db.as_ref().expect("db");
    assert!(
        !db.is_trusted(&worktree).expect("query"),
        "worktree 路径不入库"
    );
    assert!(db.is_trusted(&repo_root).expect("query"), "只信任仓库根");
}

#[test]
fn check_trust_effect_untrusted_root_opens_dialog_with_root_target() {
    let (mut service, mut state, _, _) = trusted_service("check-root-untrusted");
    let repo_root = workspace_path("check-root-untrusted-repo");
    let worktree = workspace_path("check-root-untrusted-wt");
    state.effects.push(Effect::CheckTrust {
        path: worktree.clone(),
        root: Some(repo_root.clone()),
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace { cwd: worktree },
    });
    assert!(service.pump(&mut state));
    let Some(crate::app::overlay::Overlay::TrustWorkspace(trust)) = state.overlay.as_ref() else {
        panic!("trust dialog open");
    };
    assert_eq!(trust.path, repo_root, "浮层目标为仓库主 checkout");
    assert_eq!(state.workspaces.len(), 1, "未信任不创建");
}

#[test]
fn grant_trust_effect_persists_workspace() {
    let (mut service, mut state, _, _) = trusted_service("grant");
    let target = workspace_path("grant-new");
    state.effects.push(Effect::GrantTrust {
        path: target.clone(),
        name: "grant-new".into(),
    });
    service.pump(&mut state);
    assert!(
        service
            .db
            .as_ref()
            .expect("db")
            .is_trusted(&target)
            .expect("query")
    );
}

#[test]
fn create_folder_and_prompt_effects_reload_tree() {
    let (mut service, mut state, cwd, _) = trusted_service("tree-crud");
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "root".into(),
    });
    assert!(service.pump(&mut state));
    let folder_id = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    // 子文件夹允许；第三层被拒绝且不落库。
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: Some(folder_id),
        name: "sub".into(),
    });
    service.pump(&mut state);
    let sub_id = state.workspaces[0].prompt_panel.tree.folders()[1].id;
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: Some(sub_id),
        name: "deep".into(),
    });
    service.pump(&mut state);
    assert_eq!(state.workspaces[0].prompt_panel.tree.folders().len(), 2);

    // 新建提示词只从树视图发起：创建后停留在树视图并选中条目。
    crate::app::update::show_prompt_tree(&mut state);
    state.effects.push(Effect::CreatePrompt {
        workspace: cwd.clone(),
        folder_id: Some(folder_id),
        name: "draft".into(),
    });
    assert!(service.pump(&mut state));
    let item = &state.workspaces[0].prompt_panel.tree.items()[0];
    assert_eq!(item.name, "draft");
    assert_eq!(item.folder_id, Some(folder_id));
    assert_eq!(
        state.workspaces[0].prompt_panel.mode,
        crate::app::prompt::PromptMode::Tree,
        "新建提示词停留在树视图"
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.editing, None,
        "新建提示词不进入编辑视图"
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.selected_prompt_id(),
        Some(item.id),
        "新建提示词在列表中被选中"
    );
}

#[test]
fn save_and_status_effects_persist() {
    let (mut service, mut state, cwd, _) = trusted_service("save");
    state.effects.push(Effect::CreatePrompt {
        workspace: cwd.clone(),
        folder_id: None,
        name: "draft".into(),
    });
    service.pump(&mut state);
    let id = state.workspaces[0].prompt_panel.tree.items()[0].id;
    let page_id = state.workspaces[0].prompt_panel.tree.items()[0]
        .active_page
        .saved()
        .expect("page id");
    state.effects.push(Effect::SavePromptContent {
        workspace: cwd.clone(),
        id,
        page_id,
        content: "hello".into(),
        prompt: state.prompt.id(),
        revision: state.prompt.revision(),
    });
    service.pump(&mut state);
    let records = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&cwd)
        .expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content, "hello");
}

#[test]
fn delete_folder_effect_cascades_in_database() {
    let (mut service, mut state, cwd, _) = trusted_service("cascade");
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "root".into(),
    });
    service.pump(&mut state);
    let root = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: Some(root),
        name: "sub".into(),
    });
    state.effects.push(Effect::CreatePrompt {
        workspace: cwd.clone(),
        folder_id: Some(root),
        name: "draft".into(),
    });
    service.pump(&mut state);
    state.effects.push(Effect::DeleteFolder {
        workspace: cwd.clone(),
        id: root,
    });
    service.pump(&mut state);
    let db = service.db.as_ref().expect("db");
    assert!(db.list_folders(&cwd).expect("list").is_empty());
    assert!(db.list_prompts(&cwd).expect("list").is_empty());
}

#[test]
fn quit_shutdown_commits_editing_prompt() {
    let (mut service, mut state, cwd, _) = trusted_service("shutdown");
    state.effects.push(Effect::CreatePrompt {
        workspace: cwd.clone(),
        folder_id: None,
        name: "draft".into(),
    });
    service.pump(&mut state);
    let id = state.workspaces[0].prompt_panel.tree.items()[0].id;
    assert!(
        crate::app::update::edit_prompt_item(&mut state, 0, id),
        "显式进入编辑视图"
    );
    crate::app::update::apply_editor(
        &mut state,
        crate::app::actions::EditorCommand::InsertText("typed".into()),
    );
    assert_eq!(state.prompt.text(), "typed", "编辑写入显示中缓冲");
    service.shutdown(&mut state);
    let records = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&cwd)
        .expect("list");
    assert_eq!(records[0].content, "typed");
}

#[test]
fn tree_loads_on_demand_for_displayed_workspace() {
    let (mut service, mut state, cwd, _) = trusted_service("lazy-load");
    // 预置一条数据但不给面板加载标记。
    service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(&cwd, None, "existing", &[])
        .expect("seed");
    assert!(!state.workspaces[0].prompt_panel.loaded);
    service.pump(&mut state);
    assert!(state.workspaces[0].prompt_panel.loaded);
    assert_eq!(state.workspaces[0].prompt_panel.tree.items().len(), 1);
}

#[test]
fn referenced_folders_load_on_demand_and_survive_reload() {
    let (mut service, mut state, cwd, db_path) = trusted_service("referenced-load");
    // 预置两条记录但不给快照加载标记。
    service
        .db
        .as_ref()
        .expect("db")
        .add_referenced_folder(&cwd, "/tmp/one")
        .expect("seed");
    service
        .db
        .as_ref()
        .expect("db")
        .add_referenced_folder(&cwd, "/tmp/two")
        .expect("seed");
    assert!(!state.referenced.loaded);
    service.pump(&mut state);
    assert!(state.referenced.loaded);
    assert!(!state.referenced.failed);
    let paths: Vec<&str> = state
        .referenced
        .folders
        .iter()
        .map(|folder| folder.path.to_str().expect("utf8"))
        .collect();
    assert_eq!(paths, vec!["/tmp/one", "/tmp/two"], "按添加顺序");

    drop(service);
    let reader = Database::open(&db_path).expect("reader opens");
    assert_eq!(reader.list_referenced_folders(&cwd).expect("list").len(), 2);
}

#[test]
fn add_referenced_folder_effect_persists_and_refreshes_menu() {
    let (mut service, mut state, cwd, db_path) = trusted_service("referenced-add");
    // 打开输入弹窗并提交一个真实存在的目录（写库前无需扫描）。
    let dir = workspace_path("referenced-add-dir");
    std::fs::create_dir_all(&dir).expect("dir");
    assert!(crate::app::update::open_referenced_folder_input(
        &mut state,
        (3, 4)
    ));
    state.effects.push(Effect::AddReferencedFolder {
        workspace: cwd.clone(),
        path: dir.to_string_lossy().into_owned(),
        anchor: (3, 4),
    });
    assert!(service.pump(&mut state));
    assert_eq!(state.referenced.folders.len(), 1);
    assert!(
        matches!(
            state.overlay,
            Some(crate::app::overlay::Overlay::ReferencedFolderMenu(_))
        ),
        "写成功后重开菜单"
    );
    drop(service);
    let reader = Database::open(&db_path).expect("reader opens");
    let records = reader.list_referenced_folders(&cwd).expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].path, dir.to_string_lossy());
}

#[test]
fn delete_referenced_folder_effect_removes_record_only() {
    let (mut service, mut state, cwd, db_path) = trusted_service("referenced-delete");
    let id = service
        .db
        .as_ref()
        .expect("db")
        .add_referenced_folder(&cwd, "/tmp/keep-me")
        .expect("seed");
    service.pump(&mut state);
    assert_eq!(state.referenced.folders.len(), 1);
    state.effects.push(Effect::DeleteReferencedFolder {
        workspace: cwd.clone(),
        id,
    });
    assert!(service.pump(&mut state));
    assert!(state.referenced.folders.is_empty());
    drop(service);
    let reader = Database::open(&db_path).expect("reader opens");
    assert!(
        reader
            .list_referenced_folders(&cwd)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn referenced_snapshot_tracks_prompt_key_and_marks_unavailable_without_db() {
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(workspace_path("referenced-nodb"));
    // 无数据库：标记不可用（不伪装成空表已持久化）。
    let mut service = Persistence {
        db: None,
        path: None,
        cached_layouts: HashMap::new(),
    };
    assert!(service.pump(&mut state));
    assert!(state.referenced.loaded);
    assert!(state.referenced.failed);
}

#[test]
fn save_draft_effect_persists_content_binds_editor_and_removes_temp() {
    let (mut service, mut state, cwd, db_path) = trusted_service("save-draft");
    let Some(PromptEditing::Temp(temp_id)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound by default");
    };
    state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .expect("temp exists")
        .active_page_mut()
        .expect("temp has page")
        .content = "draft body".into();
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "New prompt".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "draft body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let panel = &state.workspaces[0].prompt_panel;
    assert!(panel.temp(temp_id).is_none(), "保存成功后移除已升格的 temp");
    let item = &panel.tree.items()[0];
    assert_eq!(item.active_content(), "draft body");
    assert_eq!(item.folder_id, None);
    assert_eq!(panel.editing, Some(PromptEditing::Item(item.id)));
    drop(service);
    let reader = Database::open(&db_path).expect("reader opens");
    let records = reader.list_prompts(&cwd).expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content, "draft body");
}

#[test]
fn create_folder_from_picker_refreshes_entries_and_save_draft_uses_it() {
    let (mut service, mut state, cwd, _) = trusted_service("save-draft-folder");
    service.pump(&mut state);
    let Some(PromptEditing::Temp(temp_id)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound by default");
    };
    state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .expect("temp exists")
        .active_page_mut()
        .expect("temp has page")
        .content = "body".into();
    // 选择器打开时建文件夹：服务刷新条目并选中新文件夹。
    crate::app::update::open_save_draft(&mut state);
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "saved folder".into(),
    });
    assert!(service.pump(&mut state));
    let Some(Overlay::SaveDraft(dialog)) = &state.overlay else {
        panic!("picker restored");
    };
    assert!(matches!(
        &dialog.entries[dialog.selected],
        crate::app::overlay::SaveDraftEntry::Folder { name, .. } if name == "saved folder"
    ));
    let folder_id = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    // 保存草稿到该文件夹。
    state.overlay = None;
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: Some(folder_id),
        name: "New prompt".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(panel.tree.folders().len(), 1);
    let item = &panel.tree.items()[0];
    assert_eq!(item.folder_id, Some(folder_id));
    assert_eq!(item.active_content(), "body");
    assert!(panel.temp(temp_id).is_none());
}

#[test]
fn save_draft_effect_moves_temp_into_tree() {
    let (mut service, mut state, cwd, _) = trusted_service("draft-move");
    let Some(PromptEditing::Temp(temp_id)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound by default");
    };
    {
        let temp = state.workspaces[0]
            .prompt_panel
            .temp_mut(temp_id)
            .expect("temp exists");
        temp.active_page_mut().expect("temp has page").content = "draft body".into();
    }
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "New prompt".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "draft body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let item = &state.workspaces[0].prompt_panel.tree.items()[0];
    assert_eq!(item.active_content(), "draft body");
    let prompts = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&cwd)
        .expect("list");
    assert_eq!(prompts[0].content, "draft body");
}

#[test]
fn save_prompt_content_confirms_revision_and_clears_pending() {
    let (mut service, mut state, cwd, _) = trusted_service("save-confirm");
    service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(&cwd, None, "p", &[("Page 1".into(), "old".into())])
        .expect("seed");
    service.pump(&mut state);
    let id = state.workspaces[0].prompt_panel.tree.items()[0].id;
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    state.prompt.insert_str(" edited");
    let revision = state.prompt.revision();
    let prompt = state.prompt.id();
    let page_id = state.workspaces[0].prompt_panel.tree.items()[0]
        .active_page
        .saved()
        .expect("page id");
    state.effects.push(Effect::SavePromptContent {
        workspace: cwd.clone(),
        id,
        page_id,
        content: "old edited".into(),
        prompt,
        revision,
    });
    assert!(service.pump(&mut state));
    assert!(state.prompt.is_saved(), "成功回执确认对应修订");
    assert!(!state.workspaces[0].prompt_panel.page_pending(id, page_id));
    let prompts = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&cwd)
        .expect("list");
    assert_eq!(prompts[0].content, "old edited");
}

#[test]
fn save_prompt_content_failure_keeps_dirty_and_pending() {
    let (mut service, mut state, cwd, _) = trusted_service("save-failure");
    state.prompt.insert_str("body");
    assert!(!state.prompt.is_saved());
    let prompt = state.prompt.id();
    let revision = state.prompt.revision();
    // 指向不存在的条目：数据库写入失败。
    state.effects.push(Effect::SavePromptContent {
        workspace: cwd.clone(),
        id: 999,
        page_id: 999,
        content: "body".into(),
        prompt,
        revision,
    });
    service.pump(&mut state);
    assert!(!state.prompt.is_saved(), "失败保留脏状态等待重试");
    assert!(state.toast.is_some(), "失败给出可见反馈");
    assert_eq!(
        state.toast.as_ref().and_then(|toast| toast.anchor),
        Some(prompt),
        "Prompt 保存失败 toast 必须锚定在右侧面板容器内"
    );
}

#[test]
fn copy_to_clipboard_effect_routes_toast_by_anchor_container() {
    let (mut service, mut state, _, _) = trusted_service("copy-anchor");
    let pane = state.active_tab().layout.focus();

    // 1. 终端窗格复制（anchor = Some(pane)）：落入 state.toast 并携带该窗格锚点。
    state.pane_mut_anywhere(pane).expect("pane").view = crate::app::state::PaneView::Terminal;
    state.effects.push(Effect::CopyToClipboard {
        text: "/tmp/terminal".into(),
        anchor: Some(pane),
    });
    assert!(service.pump(&mut state));
    assert_eq!(
        state.toast.as_ref().and_then(|toast| toast.anchor),
        Some(pane),
        "终端窗格复制 toast 锚定到该窗格"
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_none(),
        "终端窗格复制不写 lx.toast"
    );

    // 2. lx 窗格复制（anchor = Some(pane)）：落入该窗格专属的 pane.lx.toast，不占全局槽。
    state.toast = None;
    state.pane_mut_anywhere(pane).expect("pane").view = crate::app::state::PaneView::Lx;
    state.effects.push(Effect::CopyToClipboard {
        text: "sess-123".into(),
        anchor: Some(pane),
    });
    assert!(service.pump(&mut state));
    assert!(state.toast.is_none(), "lx 窗格复制不占全局 state.toast");
    let lx_toast = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.toast.as_ref())
        .expect("lx 窗格内弹出复制 toast");
    assert_eq!(lx_toast.anchor, Some(pane));
    assert_eq!(
        lx_toast.title.as_deref(),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );

    // 3. 右侧面板复制（anchor = Some(state.prompt.id())）：落入带右侧面板锚点的 state.toast。
    let prompt_id = state.prompt.id();
    state.effects.push(Effect::CopyToClipboard {
        text: "prompt content".into(),
        anchor: Some(prompt_id),
    });
    assert!(service.pump(&mut state));
    assert_eq!(
        state.toast.as_ref().and_then(|toast| toast.anchor),
        Some(prompt_id),
        "右侧面板复制 toast 锚定到右侧面板"
    );

    // 4. 左侧工作区栏复制（anchor = None）：落入全局屏幕顶部居中 state.toast。
    state.effects.push(Effect::CopyToClipboard {
        text: "/tmp/workspace".into(),
        anchor: None,
    });
    assert!(service.pump(&mut state));
    assert_eq!(
        state.toast.as_ref().and_then(|toast| toast.anchor),
        None,
        "左侧栏复制走全局 toast（anchor = None）"
    );
}

/// 仓库主 checkout 工作区的 git 元数据。
fn main_git(repo_root: &std::path::Path) -> crate::app::state::WorkspaceGit {
    crate::app::state::WorkspaceGit {
        repo_root: repo_root.to_path_buf(),
        checkout_path: repo_root.to_path_buf(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    }
}

/// linked worktree 工作区的 git 元数据。
fn linked_git(
    repo_root: &std::path::Path,
    checkout: &std::path::Path,
) -> crate::app::state::WorkspaceGit {
    crate::app::state::WorkspaceGit {
        repo_root: repo_root.to_path_buf(),
        checkout_path: checkout.to_path_buf(),
        is_linked: true,
        branch: Some("feature/x".into()),
        main_branch: Some("main".into()),
    }
}

/// 追加一个 linked worktree 工作区条目并返回索引。
fn push_linked(
    state: &mut AppState,
    repo_root: &std::path::Path,
    worktree: &std::path::Path,
) -> usize {
    let mut workspace = crate::app::state::Workspace::single_terminal(
        "feat".to_string(),
        Some(worktree.to_path_buf()),
    );
    workspace.git = Some(linked_git(repo_root, worktree));
    state.workspaces.push(workspace);
    state.workspaces.len() - 1
}

#[test]
fn prompt_effects_keyed_by_repo_root_share_tree_across_worktree() {
    let (mut service, mut state, repo_root, _) = trusted_service("share-tree");
    let worktree = workspace_path("share-tree-wt");
    state.active_workspace_mut().git = Some(main_git(&repo_root));
    push_linked(&mut state, &repo_root, &worktree);
    // 在 worktree 条目中新建提示词：持久化键必须是仓库根。
    state.effects.push(Effect::CreatePrompt {
        workspace: worktree.clone(),
        folder_id: None,
        name: "shared".into(),
    });
    assert!(service.pump(&mut state));
    let db = service.db.as_ref().expect("db");
    assert_eq!(
        db.list_prompts(&repo_root).expect("list root").len(),
        1,
        "提示词挂在仓库根名下"
    );
    assert!(
        db.list_prompts(&worktree).expect("list wt").is_empty(),
        "worktree 路径无独立提示词"
    );
    assert!(
        !db.is_trusted(&worktree).expect("query"),
        "worktree 路径不入库"
    );
    // 两个条目的面板共享同一棵树（内容与 id 一致）。
    let main_items = state.workspaces[0].prompt_panel.tree.items();
    let linked_items = state.workspaces[1].prompt_panel.tree.items();
    assert_eq!(main_items.len(), 1);
    assert_eq!(linked_items.len(), 1);
    assert_eq!(main_items[0].id, linked_items[0].id);
    assert_eq!(main_items[0].name, "shared");
}

#[test]
fn save_prompt_content_syncs_all_sharing_panels() {
    let (mut service, mut state, repo_root, _) = trusted_service("share-save");
    let worktree = workspace_path("share-save-wt");
    state.active_workspace_mut().git = Some(main_git(&repo_root));
    push_linked(&mut state, &repo_root, &worktree);
    state.effects.push(Effect::CreatePrompt {
        workspace: worktree.clone(),
        folder_id: None,
        name: "shared".into(),
    });
    service.pump(&mut state);
    let id = state.workspaces[1].prompt_panel.tree.items()[0].id;
    let page_id = state.workspaces[1].prompt_panel.tree.items()[0]
        .active_page
        .saved()
        .expect("page id");
    state.effects.push(Effect::SavePromptContent {
        workspace: worktree.clone(),
        id,
        page_id,
        content: "typed".into(),
        prompt: crate::tiling::PaneId::alloc(),
        revision: 1,
    });
    service.pump(&mut state);
    for workspace in &state.workspaces {
        assert_eq!(
            workspace
                .prompt_panel
                .tree
                .item(id)
                .expect("item in every sharing panel")
                .active_content(),
            "typed"
        );
    }
}

#[test]
fn ensure_tree_loaded_reloads_when_git_metadata_switches_key() {
    let (mut service, mut state, repo_root, _) = trusted_service("share-rekey");
    let worktree = workspace_path("share-rekey-wt");
    // git 元数据未到：以 cwd 为键载入空树。
    state.active_workspace_mut().cwd = Some(worktree.clone());
    service.pump(&mut state);
    assert!(state.workspaces[0].prompt_panel.loaded);
    assert!(state.workspaces[0].prompt_panel.tree.items().is_empty());
    // 仓库根下已有提示词；元数据到达后键切到仓库根，面板自动重载。
    service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(&repo_root, None, "existing", &[])
        .expect("seed");
    state.active_workspace_mut().git = Some(linked_git(&repo_root, &worktree));
    service.pump(&mut state);
    assert_eq!(state.workspaces[0].prompt_panel.tree.items().len(), 1);
    assert_eq!(
        state.workspaces[0].prompt_panel.loaded_key.as_deref(),
        Some(repo_root.as_path())
    );
}

// ===== 分页：当前页持久化、共享面板同步与逐页保存回报 =====

/// 预置一个两页正式条目并载入共享两侧面板。
fn seed_paged_prompt(
    service: &mut Persistence,
    state: &mut AppState,
    repo_root: &std::path::Path,
    worktree: &std::path::Path,
) -> i64 {
    state.active_workspace_mut().git = Some(main_git(repo_root));
    push_linked(state, repo_root, worktree);
    let id = service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(
            repo_root,
            None,
            "paged",
            &[
                ("Page 1".into(), "alpha".into()),
                ("Page 2".into(), "beta".into()),
            ],
        )
        .expect("seed prompt");
    service.pump(state);
    id
}

#[test]
fn page_switch_effect_persists_active_and_syncs_shared_panels() {
    let (mut service, mut state, repo_root, _) = trusted_service("page-switch");
    let worktree = workspace_path("page-switch-wt");
    let id = seed_paged_prompt(&mut service, &mut state, &repo_root, &worktree);
    let pages: Vec<_> = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .expect("item")
        .pages
        .iter()
        .map(|page| page.id)
        .collect();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    assert_eq!(state.prompt.text(), "alpha");
    assert!(crate::app::update::select_prompt_page(&mut state, pages[1]));
    assert_eq!(state.prompt.text(), "beta", "切页立即载入目标正文");
    service.pump(&mut state);
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    assert_eq!(record.active_page_id, pages[1].saved(), "当前页落库");
    for workspace in &state.workspaces {
        let item = workspace.prompt_panel.tree.item(id).expect("shared item");
        assert_eq!(item.active_page, pages[1], "共享面板同步当前页");
        assert_eq!(item.active_content(), "beta");
    }
    assert_eq!(state.prompt.text(), "beta", "重载后编辑缓冲保持目标页");
}

#[test]
fn parked_shared_workspace_buffer_follows_page_switch_and_fork() {
    let (mut service, mut state, repo_root, _) = trusted_service("parked-sync");
    let worktree = workspace_path("parked-sync-wt");
    let id = seed_paged_prompt(&mut service, &mut state, &repo_root, &worktree);
    let pages: Vec<_> = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .expect("item")
        .pages
        .iter()
        .map(|page| page.id)
        .collect();

    // 工作区 1（linked worktree）打开同一条目后切走：缓冲停泊在 Workspace.prompt。
    crate::app::update::switch_workspace(&mut state, 1);
    assert!(crate::app::update::edit_prompt_item(&mut state, 1, id));
    assert_eq!(state.prompt.text(), "alpha");
    crate::app::update::switch_workspace(&mut state, 0);
    let parked_text = |state: &AppState| {
        state.workspaces[1]
            .prompt
            .as_ref()
            .expect("parked draft")
            .editor
            .text()
            .to_string()
    };
    assert_eq!(parked_text(&state), "alpha", "切走后停泊缓冲保留旧页正文");

    // 工作区 0（主 checkout）绑定同一条目并保存新正文：停泊缓冲跟随保存回执。
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    state.prompt.insert_str("!");
    crate::app::update::commit_editing_prompt(&mut state);
    service.pump(&mut state);
    assert_eq!(parked_text(&state), "alpha!", "保存回执同步同键停泊缓冲");
    assert!(
        state.workspaces[1]
            .prompt
            .as_ref()
            .expect("parked draft")
            .editor
            .is_saved(),
        "同步后停泊缓冲回到已保存态"
    );

    // 工作区 0 切页：停泊缓冲跟随新的当前页正文。
    assert!(crate::app::update::select_prompt_page(&mut state, pages[1]));
    assert_eq!(state.prompt.text(), "beta");
    service.pump(&mut state);
    assert_eq!(parked_text(&state), "beta", "切页同步同键停泊缓冲");

    // 工作区 0 Fork 第一页：停泊缓冲跟随新当前页。
    assert!(crate::app::update::fork_prompt_page(
        &mut state,
        0,
        PromptEditing::Item(id),
        pages[0],
    ));
    service.pump(&mut state);
    let forked = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .expect("item")
        .active_page;
    let forked_content = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .and_then(|item| item.page(forked))
        .map(|page| page.content.clone())
        .expect("forked page");
    assert_eq!(forked_content, "alpha!", "Fork 复制源页正文");
    assert_eq!(state.prompt.text(), forked_content);
    assert_eq!(parked_text(&state), forked_content, "Fork 新页同步停泊缓冲");

    // 0 -> 1 -> 0 往返：不得把旧页正文覆盖进新当前页。
    crate::app::update::switch_workspace(&mut state, 1);
    assert_eq!(
        state.prompt.text(),
        forked_content,
        "切回工作区 1 显示新页正文"
    );
    crate::app::update::switch_workspace(&mut state, 0);
    service.pump(&mut state);
    assert_eq!(state.prompt.text(), forked_content);
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    let forked_id = forked.saved().expect("saved page");
    assert_eq!(
        record
            .pages
            .iter()
            .find(|page| page.id == forked_id)
            .expect("forked page")
            .content,
        forked_content,
        "往返后新页正文未被旧页覆盖"
    );
    assert_eq!(record.active_page_id, Some(forked_id));
}

#[test]
fn create_page_effect_appends_and_activates_in_editor() {
    let (mut service, mut state, repo_root, _) = trusted_service("page-create-effect");
    let worktree = workspace_path("page-create-effect-wt");
    let id = seed_paged_prompt(&mut service, &mut state, &repo_root, &worktree);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    assert!(crate::app::update::open_new_page(&mut state));
    service.pump(&mut state);
    let panel = &state.workspaces[0].prompt_panel;
    let item = panel.tree.item(id).expect("item");
    assert_eq!(item.pages.len(), 3, "新页追加末尾");
    assert_eq!(item.pages[2].name, "Page 3", "下一个未使用的默认页名");
    assert_eq!(item.active_page, item.pages[2].id, "新页立即成为当前页");
    assert_eq!(state.prompt.text(), "", "新页正文为空");
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    assert_eq!(record.pages.len(), 3);
    assert_eq!(record.active_page_id, item.pages[2].id.saved());
}

#[test]
fn delete_page_effect_rebinds_editor_to_next_page() {
    let (mut service, mut state, repo_root, _) = trusted_service("page-delete-effect");
    let worktree = workspace_path("page-delete-effect-wt");
    let id = seed_paged_prompt(&mut service, &mut state, &repo_root, &worktree);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    let first_page = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .unwrap()
        .pages[0]
        .id;
    assert!(crate::app::update::perform_delete_page(
        &mut state,
        0,
        crate::app::prompt::PromptEditing::Item(id),
        first_page,
    ));
    service.pump(&mut state);
    let panel = &state.workspaces[0].prompt_panel;
    let item = panel.tree.item(id).expect("item");
    assert_eq!(item.pages.len(), 1);
    assert_eq!(item.pages[0].name, "Page 2");
    assert_eq!(state.prompt.text(), "beta", "删除当前页后显示原下一页");
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    assert_eq!(record.pages.len(), 1);
    assert_eq!(record.pages[0].name, "Page 2");
}

#[test]
fn page_save_ack_only_confirms_matching_page_and_revision() {
    let (mut service, mut state, repo_root, _) = trusted_service("page-ack");
    let worktree = workspace_path("page-ack-wt");
    let id = seed_paged_prompt(&mut service, &mut state, &repo_root, &worktree);
    let pages: Vec<_> = state.workspaces[0]
        .prompt_panel
        .tree
        .item(id)
        .expect("item")
        .pages
        .iter()
        .map(|page| page.id)
        .collect();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    // 第一页编辑后切到第二页：旧页保存与当前页效应一并执行。
    state.prompt.insert_str("!");
    assert!(crate::app::update::select_prompt_page(&mut state, pages[1]));
    service.pump(&mut state);
    assert_eq!(state.prompt.text(), "beta");
    // 第二页继续编辑：旧页的迟到回报不得把新页保存点误标为已保存。
    state.prompt.insert_str("?");
    assert!(!state.prompt.is_saved());
    let page_id = pages[0].saved().expect("saved page");
    state.effects.push(Effect::SavePromptContent {
        workspace: repo_root.clone(),
        id,
        page_id,
        content: "alpha!".into(),
        prompt: state.prompt.id(),
        revision: state.prompt.revision(),
    });
    service.pump(&mut state);
    assert!(!state.prompt.is_saved(), "旧页回报不确认新页保存点");
    assert_eq!(state.prompt.text(), "beta?", "新页缓冲不受旧页回报影响");
    assert!(!state.workspaces[0].prompt_panel.page_pending(id, page_id));
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(id)
            .expect("item")
            .page(pages[0])
            .expect("page")
            .content,
        "alpha!",
        "旧页正文仍按回报落内存"
    );
}

#[test]
fn save_draft_carries_all_temp_pages_to_formal_item() {
    let (mut service, mut state, repo_root, _) = trusted_service("draft-pages");
    state.prompt.insert_str("first");
    assert!(crate::app::update::open_new_page(&mut state));
    state.prompt.insert_str("second");
    crate::app::update::save_prompt_now(&mut state);
    crate::app::update::apply_overlay_key(&mut state, crate::app::actions::OverlayKey::Enter);
    service.pump(&mut state);
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    assert_eq!(record.pages.len(), 2, "临时两页一并入库");
    assert_eq!(record.pages[0].content, "first");
    assert_eq!(record.pages[1].content, "second");
    assert_eq!(
        record.active_page_id,
        Some(record.pages[1].id),
        "当前页随保存带入正式条目"
    );
    assert_eq!(state.prompt.text(), "second", "绑定视图显示保存时页");
}

#[test]
fn key_change_settles_current_page_before_reload() {
    let (mut service, mut state, cwd, _) = trusted_service("key-settle");
    let repo_root = workspace_path("key-settle-repo");
    let id = service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(&cwd, None, "local", &[("Page 1".into(), "body".into())])
        .expect("seed");
    service.pump(&mut state);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, id));
    state.prompt.insert_str(" edited");
    state.effects.clear();
    // git 元数据晚到：归属键从 cwd 切到仓库根，重载前先结算旧树的当前页。
    state.active_workspace_mut().git = Some(main_git(&repo_root));
    service.pump(&mut state);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SavePromptContent { id: effect_id, content, .. }
                if *effect_id == id && content == "body edited"
        )),
        "归属键变化前先结算旧页: {:?}",
        state.effects
    );
    service.pump(&mut state);
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&cwd)
        .expect("list")
        .into_iter()
        .find(|record| record.id == id)
        .expect("record");
    assert_eq!(record.pages[0].content, "body edited");
}

// ===== 全局 prompt 历史：效应出箱与启动载入 =====

#[test]
fn record_prompt_history_effect_persists_and_trims() {
    let db_path = temp_db_path("history-effect");
    let database = Database::open(&db_path).expect("db opens");
    let mut service = Persistence::with_database(database);
    let mut state = AppState::demo();
    for text in ["alpha", "beta"] {
        state.effects.push(Effect::RecordPromptHistory {
            text: text.to_string(),
        });
        service.pump(&mut state);
    }
    // 直接查库确认落盘。
    let reopened = Database::open(&db_path).expect("reopen");
    assert_eq!(
        reopened.load_prompt_history(100).expect("load"),
        vec!["alpha", "beta"]
    );
}

#[test]
fn record_prompt_history_failure_does_not_panic() {
    // 空文本在 DB 层被拒（InvalidDraft）：效应出箱只记日志，不影响其它状态。
    let db_path = temp_db_path("history-failure");
    let database = Database::open(&db_path).expect("db opens");
    let mut service = Persistence::with_database(database);
    let mut state = AppState::demo();
    state.effects.push(Effect::RecordPromptHistory {
        text: "   ".to_string(),
    });
    service.pump(&mut state);
    let reopened = Database::open(&db_path).expect("reopen");
    assert!(
        reopened.load_prompt_history(100).expect("load").is_empty(),
        "空白文本不落库"
    );
}

#[test]
fn load_prompt_history_fills_state_from_database() {
    let db_path = temp_db_path("history-load");
    let database = Database::open(&db_path).expect("db opens");
    database
        .record_prompt_history("older", 100)
        .expect("record");
    database
        .record_prompt_history("newer", 100)
        .expect("record");
    let service = Persistence::with_database(database);
    let mut state = AppState::demo();
    service.load_prompt_history(&mut state);
    assert_eq!(
        state.prompt_history.entries(),
        &["older".to_string(), "newer".to_string()],
        "启动载入保持旧→新顺序"
    );
}

#[test]
fn load_prompt_history_without_database_keeps_empty() {
    let service = Persistence {
        db: None,
        path: None,
        cached_layouts: HashMap::new(),
    };
    let mut state = AppState::demo();
    service.load_prompt_history(&mut state);
    assert!(state.prompt_history.is_empty(), "降级模式历史为空");
}

#[test]
fn move_prompt_missing_reports_generic_failure() {
    let (mut service, mut state, cwd, _) = trusted_service("move-missing");
    state.effects.push(Effect::MovePrompt {
        workspace: cwd.clone(),
        id: 999,
        folder_id: None,
    });
    service.pump(&mut state);
    let toast = state.toast.as_ref().expect("失败给出反馈");
    assert_eq!(toast.message, text::TOAST_PROMPT_MOVE_FAILED);
}

#[test]
fn move_folder_depth_rejection_reports_precise_reason() {
    let (mut service, mut state, cwd, _) = trusted_service("move-depth");
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "root".into(),
    });
    service.pump(&mut state);
    let root = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: Some(root),
        name: "sub".into(),
    });
    service.pump(&mut state);
    let sub = state.workspaces[0].prompt_panel.tree.folders()[1].id;
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "other".into(),
    });
    service.pump(&mut state);
    let other = state.workspaces[0].prompt_panel.tree.folders()[2].id;

    // 根层文件夹移入子文件夹：DB 层判定为第 3 层。
    state.effects.push(Effect::MoveFolder {
        workspace: cwd.clone(),
        id: other,
        parent_id: Some(sub),
    });
    service.pump(&mut state);
    let toast = state.toast.as_ref().expect("失败给出反馈");
    assert_eq!(toast.message, text::TOAST_PROMPT_MOVE_DEPTH);
}

#[test]
fn move_folder_with_children_reports_nested_reason() {
    let (mut service, mut state, cwd, _) = trusted_service("move-nested");
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "parent".into(),
    });
    service.pump(&mut state);
    let parent = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: Some(parent),
        name: "child".into(),
    });
    service.pump(&mut state);
    state.effects.push(Effect::CreateFolder {
        workspace: cwd.clone(),
        parent_id: None,
        name: "other".into(),
    });
    service.pump(&mut state);
    let other = state.workspaces[0].prompt_panel.tree.folders()[2].id;

    state.effects.push(Effect::MoveFolder {
        workspace: cwd.clone(),
        id: parent,
        parent_id: Some(other),
    });
    service.pump(&mut state);
    let toast = state.toast.as_ref().expect("失败给出反馈");
    assert_eq!(toast.message, text::TOAST_PROMPT_MOVE_NESTED);
}

#[test]
fn deleting_last_open_workspace_keeps_hidden_trusted_row() {
    let (mut service, mut state, cwd, _) = trusted_service("delete-open-last");
    service
        .database()
        .expect("db")
        .record_workspace_open(&cwd, "workspace")
        .expect("record");
    state.effects.clear();
    state
        .effects
        .push(Effect::DeleteWorkspaceHistory { path: cwd.clone() });

    service.pump(&mut state);

    let db = service.database().expect("db");
    assert!(
        db.is_trusted(&cwd).expect("trust query"),
        "仍打开的最后工作区必须保留已信任行"
    );
    assert!(
        db.hidden_workspace_paths().expect("hidden").contains(&cwd),
        "保留行必须隐藏，避免历史列表立刻复活"
    );
    assert!(
        db.list_workspace_history_entries()
            .expect("entries")
            .iter()
            .all(|entry| entry.path != cwd),
        "隐藏行不应出现在历史列表"
    );
}

#[test]
fn record_workspace_unhides_previously_hidden_path() {
    let (mut service, mut state, cwd, _) = trusted_service("unhide-record");
    service
        .database()
        .expect("db")
        .hide_workspace(&cwd)
        .expect("hide");
    state.effects.clear();
    state.effects.push(Effect::RecordWorkspace {
        path: cwd.clone(),
        name: "workspace".into(),
    });

    service.pump(&mut state);

    assert!(
        !service
            .database()
            .expect("db")
            .hidden_workspace_paths()
            .expect("hidden")
            .contains(&cwd),
        "显式登记必须解除隐藏，否则重新打开后历史列表仍看不到"
    );
}

/// 面板追问属于聊天效应：持久化泵必须原样留给事件层，否则 resume/入队永远不会发生。
#[test]
fn pump_defers_panel_subagent_input_to_the_chat_layer() {
    let (mut service, mut state, _, _) = trusted_service("pump-subagent-input");
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::SendSubagentUserInput {
        pane,
        session_id: "sess".into(),
        agent_id: "sub".into(),
        text: "hi".into(),
        notify_parent: false,
    });
    service.pump(&mut state);
    assert!(
        matches!(
            state.effects.as_slice(),
            [Effect::SendSubagentUserInput { pane: queued, session_id, agent_id, text, .. }]
                if *queued == pane && session_id == "sess" && agent_id == "sub" && text == "hi"
        ),
        "面板追问必须留给事件层执行：{:?}",
        state.effects
    );
}

/// 面板 steer 同样属于聊天效应，持久化泵不得吞掉。
#[test]
fn pump_defers_subagent_steer_to_the_chat_layer() {
    let (mut service, mut state, _, _) = trusted_service("pump-subagent-steer");
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::SteerSubagent {
        pane,
        agent_id: "sub".into(),
        text: "steer".into(),
        notify_parent: false,
    });
    service.pump(&mut state);
    assert!(
        matches!(
            state.effects.as_slice(),
            [Effect::SteerSubagent { pane: queued, agent_id, text, .. }]
                if *queued == pane && agent_id == "sub" && text == "steer"
        ),
        "steer 必须留给事件层执行：{:?}",
        state.effects
    );
}

#[test]
fn save_draft_and_binding_effect_persist_prompt_todo_bindings() {
    let (mut service, mut state, cwd, db_path) = trusted_service("save-draft-todo-binding");
    let binding = crate::db::PromptTodoBinding::Item("todo-draft-1".into());
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "Bound draft".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "body".into(),
            todo_binding: Some(binding.clone()),
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let item = &state.workspaces[0].prompt_panel.tree.items()[0];
    assert_eq!(item.pages[0].todo_binding, Some(binding.clone()));

    let page_id = item.pages[0].id.saved().expect("saved page id");
    let new_binding = crate::db::PromptTodoBinding::Group("tgrp-2".into());
    state.effects.push(Effect::SetPromptPageTodoBinding {
        workspace: cwd.clone(),
        prompt_id: item.id,
        page_id,
        binding: Some(new_binding.clone()),
    });
    service.pump(&mut state);
    drop(service);

    let reader = Database::open(&db_path).expect("reopen");
    let records = reader.list_prompts(&cwd).expect("list");
    assert_eq!(records[0].pages[0].todo_binding, Some(new_binding));
}

/// `Agents /report`、用户停止 subagent 与停止受管进程都只有事件层能做，持久化泵不得吞掉。
#[test]
fn pump_defers_report_stop_and_process_effects_to_the_event_loop() {
    let (mut service, mut state, _, _) = trusted_service("pump-report-stop");
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::SendSubagentReport {
        pane,
        session_id: "sess".into(),
        agent_id: "sub".into(),
        note: "note".into(),
    });
    state.effects.push(Effect::StopSubagentsByUser {
        session_id: "sess".into(),
        agent_id: None,
    });
    state.effects.push(Effect::StopAllSessionProcesses { pane });
    service.pump(&mut state);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::SendSubagentReport { agent_id, note, .. }
                if agent_id == "sub" && note == "note"
        )),
        "报告效应必须留给事件层：{:?}",
        state.effects
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::StopSubagentsByUser { agent_id: None, .. })),
        "用户停止 subagent 必须留给事件层：{:?}",
        state.effects
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::StopAllSessionProcesses { .. })),
        "停止受管进程必须留给事件层：{:?}",
        state.effects
    );
}
