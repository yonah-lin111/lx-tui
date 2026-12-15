use std::path::PathBuf;

use super::*;
use crate::app::overlay::{MenuCommand, Overlay, RenameTarget};
use crate::app::state::{FocusedContainer, WorkspaceGit};
use crate::app::trust::TrustTrigger;
use crate::app::update::{
    activate_menu, apply_overlay_key, begin_workspace_drag, begin_workspace_history_drag,
    drag_workspace_to, end_workspace_drag, end_workspace_history_drag, open_workspace_history_menu,
    open_workspace_menu,
};

fn plain_entry(name: &str, path: PathBuf, manual: bool) -> WorkspaceHistoryEntry {
    let exists = path.is_dir();
    WorkspaceHistoryEntry {
        name: name.into(),
        path,
        exists,
        name_is_manual: manual,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: None,
    }
}

fn git_meta(
    repo_root: &std::path::Path,
    checkout_path: &std::path::Path,
    is_linked: bool,
) -> WorkspaceGit {
    WorkspaceGit {
        repo_root: repo_root.to_path_buf(),
        checkout_path: checkout_path.to_path_buf(),
        is_linked,
        branch: Some(if is_linked { "feature/x" } else { "dev" }.into()),
        main_branch: Some("dev".into()),
    }
}

fn git_entry(name: &str, path: PathBuf, position: i64, git: WorkspaceGit) -> WorkspaceHistoryEntry {
    let exists = path.is_dir();
    WorkspaceHistoryEntry {
        name: name.into(),
        path,
        exists,
        name_is_manual: false,
        position,
        trusted: true,
        git: Some(git),
        remote_host_id: None,
    }
}

/// 构造「仓库父项 + linked 子项 + 独立工作区」三个活跃工作区与对应历史条目。
fn git_tree_fixture() -> (
    AppState,
    PathBuf,
    PathBuf,
    PathBuf,
    Vec<WorkspaceHistoryEntry>,
) {
    let repo = PathBuf::from("/tmp/lx-drag-repo");
    let child = repo.join(".worktrees").join("feat");
    let standalone = PathBuf::from("/tmp/lx-drag-standalone");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(git_meta(&repo, &repo, false));
    crate::app::update::create_workspace_with_cwd(&mut state, Some(child.clone()));
    state.workspaces[1].git = Some(git_meta(&repo, &child, true));
    crate::app::update::create_workspace_with_cwd(&mut state, Some(standalone.clone()));
    state.effects.clear();

    let entries = vec![
        git_entry("lx-tui", repo.clone(), 0, git_meta(&repo, &repo, false)),
        git_entry("feat", child.clone(), 1, git_meta(&repo, &child, true)),
        plain_entry("standalone", standalone.clone(), false),
    ];
    (state, repo, child, standalone, entries)
}

fn active_paths(state: &AppState) -> Vec<PathBuf> {
    state
        .workspaces
        .iter()
        .filter_map(|workspace| workspace.cwd.clone())
        .collect()
}

fn entry_paths(state: &AppState) -> Vec<PathBuf> {
    state
        .workspace_history
        .entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect()
}

#[test]
fn toggle_workspace_mode_switches_and_focuses_sidebar() {
    let mut state = AppState::demo();
    assert!(!workspace_history_mode(&state));

    assert!(toggle_workspace_mode(&mut state));
    assert!(workspace_history_mode(&state));
    assert_eq!(state.focus(), FocusedContainer::Sidebar);
    assert!(
        state
            .effects
            .iter()
            .any(|eff| matches!(eff, Effect::LoadWorkspaceHistory))
    );

    assert!(toggle_workspace_mode(&mut state));
    assert!(!workspace_history_mode(&state));
}

#[test]
fn search_filtering_and_navigation_in_workspace_history() {
    let mut state = AppState::demo();
    let existing_dir = std::env::temp_dir();
    let missing_dir = PathBuf::from("/tmp/lx-nonexistent-history-dir-999999");
    apply_workspace_history(
        &mut state,
        vec![
            plain_entry("Alpha Project", existing_dir, true),
            plain_entry("Missing Project", missing_dir, true),
        ],
    );
    assert_eq!(state.workspace_history.entries.len(), 2);
    assert!(state.workspace_history.entries[0].exists);
    assert!(!state.workspace_history.entries[1].exists);

    show_workspace_history(&mut state);
    assert_eq!(state.workspace_history.filtered_indices(), vec![0, 1]);

    // Down / Up 移动选中项。
    assert!(move_workspace_history_selection(&mut state, 1, 5));
    assert_eq!(state.workspace_history.selected, 1);
    assert!(move_workspace_history_selection(&mut state, -1, 5));
    assert_eq!(state.workspace_history.selected, 0);

    // 搜索过滤（不区分大小写，匹配名称和路径）。
    for ch in "missing".chars() {
        apply_workspace_history_key(&mut state, OverlayKey::Char(ch), 5);
    }
    assert_eq!(state.workspace_history.filtered_indices(), vec![1]);
    assert_eq!(state.workspace_history.selected, 0);

    // 清空搜索恢复全部条目。
    assert!(clear_workspace_history_search(&mut state, 5));
    assert_eq!(state.workspace_history.filtered_indices(), vec![0, 1]);

    // Esc 退出历史模式。
    assert!(apply_workspace_history_key(&mut state, OverlayKey::Esc, 5));
    assert!(!workspace_history_mode(&state));
}

#[test]
fn git_tree_grouping_collapse_and_opening_linked_worktree_auto_opens_main_parent() {
    let mut state = AppState::demo();
    let repo_root = std::env::temp_dir();
    let wt_path = std::env::temp_dir().join(".");
    apply_workspace_history(
        &mut state,
        vec![
            WorkspaceHistoryEntry {
                name: "lx-tui".into(),
                path: repo_root.clone(),
                exists: true,
                name_is_manual: false,
                position: 0,
                trusted: true,
                git: Some(WorkspaceGit {
                    repo_root: repo_root.clone(),
                    checkout_path: repo_root.clone(),
                    is_linked: false,
                    branch: Some("dev".into()),
                    main_branch: Some("dev".into()),
                }),
                remote_host_id: None,
            },
            WorkspaceHistoryEntry {
                name: "workspace-history-list".into(),
                path: wt_path.clone(),
                exists: true,
                name_is_manual: false,
                position: 1,
                trusted: true,
                git: Some(WorkspaceGit {
                    repo_root: repo_root.clone(),
                    checkout_path: wt_path.clone(),
                    is_linked: true,
                    branch: Some("feature/workspace-history-list".into()),
                    main_branch: Some("dev".into()),
                }),
                remote_host_id: None,
            },
        ],
    );

    let rows = state.workspace_history.visible_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].parent && !rows[0].collapsed);
    assert!(rows[1].child && rows[1].last_child);
    assert_eq!(
        state.workspace_history.entries[0].display_label(rows[0].child),
        "lx-tui"
    );
    assert_eq!(
        state.workspace_history.entries[1].display_label(rows[1].child),
        "feature/workspace-history-list"
    );

    // 点击父节点折叠/展开子工作区。
    assert!(toggle_workspace_history_group(&mut state, 0));
    let collapsed_rows = state.workspace_history.visible_rows();
    assert_eq!(collapsed_rows.len(), 1);
    assert!(collapsed_rows[0].parent && collapsed_rows[0].collapsed);

    assert!(toggle_workspace_history_group(&mut state, 0));
    assert_eq!(state.workspace_history.visible_rows().len(), 2);
}

#[test]
fn double_click_opens_existing_or_shows_toast_on_missing_directory() {
    let mut state = AppState::demo();
    let dir_a = std::env::temp_dir();
    let missing = PathBuf::from("/tmp/lx-nonexistent-history-dir-888888");
    apply_workspace_history(
        &mut state,
        vec![
            plain_entry("TempWS", dir_a.clone(), true),
            plain_entry("GoneWS", missing, true),
        ],
    );
    show_workspace_history(&mut state);

    // 双击第 1 行（路径不存在）：弹 Danger Toast 并留在历史列表模式。
    let now = Instant::now();
    assert!(!workspace_history_row_double_click(&mut state, 1, now));
    assert!(workspace_history_row_double_click(
        &mut state,
        1,
        now + Duration::from_millis(100)
    ));
    assert!(open_workspace_history_row(&mut state, 1));
    assert!(
        workspace_history_mode(&state),
        "路径不存在时保持在历史列表视图"
    );
    let toast = state.toast.as_ref().expect("danger toast shown");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, text::TOAST_DIRECTORY_NOT_FOUND);

    // 双击第 0 行（路径存在且尚未在 state.workspaces 打开）：新建并激活该工作区，退回活跃列表。
    let now2 = now + Duration::from_secs(1);
    assert!(!workspace_history_row_double_click(&mut state, 0, now2));
    assert!(workspace_history_row_double_click(
        &mut state,
        0,
        now2 + Duration::from_millis(120)
    ));
    assert!(open_workspace_history_row(&mut state, 0));
    assert!(!workspace_history_mode(&state));
    assert_eq!(
        state.active_workspace().cwd.as_deref(),
        Some(dir_a.as_path())
    );
    assert_eq!(state.active_workspace().name, "TempWS");
    let count_after_first_open = state.workspaces.len();

    // 再次进入历史列表打开同一个已打开的路径：只切换过去，不重复创建。
    show_workspace_history(&mut state);
    assert!(open_workspace_history_row(&mut state, 0));
    assert!(!workspace_history_mode(&state));
    assert_eq!(state.workspaces.len(), count_after_first_open);
}

#[test]
fn rename_syncs_between_active_workspace_and_history_list() {
    let mut state = AppState::demo();
    let path = PathBuf::from("/tmp/lx-rename-sync-test");
    state.workspaces[0].cwd = Some(path.clone());
    apply_workspace_history(
        &mut state,
        vec![plain_entry("OldName", path.clone(), false)],
    );

    // 从历史列表重命名：同步更新活跃工作区名称并登记 RenameWorkspace 效应。
    show_workspace_history(&mut state);
    open_workspace_history_menu(&mut state, 0, (4, 4));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = 1;
    }
    activate_menu(&mut state);
    let Some(Overlay::Rename(rename)) = state.overlay.as_mut() else {
        panic!("rename overlay expected");
    };
    assert_eq!(rename.target, RenameTarget::WorkspaceHistory(0));
    rename.input.clear();
    rename.input.insert_str("NewHistoryName");
    state.effects.clear();
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert_eq!(state.workspace_history.entries[0].name, "NewHistoryName");
    assert!(state.workspace_history.entries[0].name_is_manual);
    assert_eq!(state.workspaces[0].name, "NewHistoryName");
    assert!(state.workspaces[0].name_is_manual);
    assert_eq!(
        state.effects,
        vec![Effect::RenameWorkspace {
            path: path.clone(),
            name: "NewHistoryName".into(),
        }]
    );

    // 从活跃列表重命名：同步更新历史列表条目名称并登记 RenameWorkspace 效应。
    exit_workspace_history(&mut state);
    open_workspace_menu(&mut state, 0, (4, 4));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = menu
            .commands
            .iter()
            .position(|cmd| *cmd == MenuCommand::RenameWorkspace)
            .unwrap_or(0);
    }
    activate_menu(&mut state);
    if let Some(Overlay::Rename(rename)) = state.overlay.as_mut() {
        rename.input.clear();
        rename.input.insert_str("ActiveRenamed");
    }
    state.effects.clear();
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert_eq!(state.workspaces[0].name, "ActiveRenamed");
    assert_eq!(state.workspace_history.entries[0].name, "ActiveRenamed");
    assert_eq!(
        state.effects,
        vec![Effect::RenameWorkspace {
            path,
            name: "ActiveRenamed".into(),
        }]
    );
}

#[test]
fn creating_workspace_in_history_mode_records_and_selects_without_opening() {
    let mut state = AppState::demo();
    let initial_ws_count = state.workspaces.len();
    let target_dir = std::env::temp_dir();
    apply_workspace_history(
        &mut state,
        vec![plain_entry(
            "OldEntry",
            PathBuf::from("/tmp/lx-old-entry"),
            true,
        )],
    );
    show_workspace_history(&mut state);
    state.workspace_history.search.insert_str("old");
    assert_eq!(state.workspace_history.selected, 0);

    // 在历史列表模式下打开新建工作区弹窗并提交路径（首个弹窗内二次确认：第 1 次回车进入待确认态，第 2 次回车直接确认，不再弹出 TrustWorkspace）。
    crate::app::update::open_new_workspace_dialog(&mut state);
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() {
        dialog.input.insert_str(&target_dir.to_string_lossy());
    }
    state.effects.clear();
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(
        matches!(state.overlay, Some(Overlay::NewWorkspace(_))),
        "第 1 次回车保持在首个弹窗内进行二次确认"
    );
    assert!(state.workspace_history.new_workspace_confirming);

    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none(), "第 2 次回车完成确认并关闭弹窗");
    assert!(!state.workspace_history.new_workspace_confirming);

    // 保持停留在历史列表模式，不直接向活跃工作区列表添加/打开新工作区。
    assert!(
        workspace_history_mode(&state),
        "在 ws list 中新建后保持停留在历史列表"
    );
    assert_eq!(
        state.workspaces.len(),
        initial_ws_count,
        "不直接打开新建工作区"
    );
    assert!(
        state.workspace_history.search.text().is_empty(),
        "新建后自动清空搜索过滤以展示新条目"
    );
    let (_, selected_entry) = state
        .workspace_history
        .entry_at_visible_row(state.workspace_history.selected)
        .expect("selected entry");
    let canon_target = std::fs::canonicalize(&target_dir).unwrap_or(target_dir);
    assert_eq!(selected_entry.path, canon_target);
    assert!(
        state.effects.iter().any(
            |eff| matches!(eff, Effect::RecordWorkspace { path, .. } if *path == canon_target)
        )
    );
}

#[test]
fn apply_workspace_history_reorders_open_workspaces_to_match() {
    let (mut state, repo, child, standalone, entries) = git_tree_fixture();
    // 活跃列表构造顺序为 [父项, 子项, 独立项]；先把激活项切到子项，验证索引重映射。
    crate::app::update::switch_workspace(&mut state, 1);
    let active_path = state.active_workspace().cwd.clone();
    apply_workspace_history(&mut state, entries);

    // 历史顺序为 [父项, 子项, 独立项]，活跃列表已一致。
    assert_eq!(
        active_paths(&state),
        vec![repo.clone(), child.clone(), standalone]
    );
    assert_eq!(
        state.active_workspace().cwd.as_deref(),
        active_path.as_deref(),
        "激活项随重排指向同一工作区"
    );
}

#[test]
fn history_drag_moves_group_block_and_syncs_active_order() {
    let (mut state, repo, child, standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);
    show_workspace_history(&mut state);

    // 拖拽独立项到仓库组之前。
    assert!(begin_workspace_history_drag(&mut state, 2));
    assert_eq!(state.workspace_history.drag, Some(2));
    assert!(!state.workspace_history.dragging);
    assert!(drag_workspace_history_to(&mut state, 0));
    assert!(state.workspace_history.dragging);
    assert_eq!(
        entry_paths(&state),
        vec![standalone.clone(), repo.clone(), child.clone()]
    );
    assert_eq!(
        active_paths(&state),
        vec![standalone.clone(), repo.clone(), child.clone()],
        "活跃列表同步为历史顺序"
    );
    assert_eq!(state.workspace_history.drag, Some(0));

    state.effects.clear();
    end_workspace_history_drag(&mut state);
    assert_eq!(state.workspace_history.drag, None);
    assert!(!state.workspace_history.dragging);
    let Some(Effect::SaveWorkspaceOrder { entries }) = state.effects.first() else {
        panic!("拖拽结束后必须持久化全局顺序: {:?}", state.effects);
    };
    let paths: Vec<&std::path::Path> = entries.iter().map(|(path, _)| path.as_path()).collect();
    assert_eq!(
        paths,
        vec![standalone.as_path(), repo.as_path(), child.as_path()]
    );
}

#[test]
fn active_drag_syncs_history_entries_and_persists() {
    let (mut state, repo, child, standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);

    // 把独立项拖到最前。
    begin_workspace_drag(&mut state, 2);
    assert!(drag_workspace_to(&mut state, 0));
    assert_eq!(
        active_paths(&state),
        vec![standalone.clone(), repo.clone(), child.clone()]
    );

    state.effects.clear();
    end_workspace_drag(&mut state);
    assert_eq!(
        entry_paths(&state),
        vec![standalone.clone(), repo.clone(), child.clone()],
        "松开时历史条目同步为活跃顺序"
    );
    assert!(
        matches!(
            state.effects.as_slice(),
            [Effect::SaveWorkspaceOrder { entries }]
                if entries.iter().map(|(path, _)| path.as_path()).collect::<Vec<_>>()
                    == vec![standalone.as_path(), repo.as_path(), child.as_path()]
        ),
        "活跃列表拖拽结束后必须持久化全局顺序: {:?}",
        state.effects
    );
}

#[test]
fn history_drag_moves_whole_git_group_when_child_is_dragged() {
    let (mut state, repo, child, standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);
    show_workspace_history(&mut state);

    // 拖拽子项（可见行 1）：整组（父项 + 子项）一起移到最后。
    assert!(begin_workspace_history_drag(&mut state, 1));
    assert!(drag_workspace_history_to(&mut state, 2));
    assert_eq!(
        entry_paths(&state),
        vec![standalone.clone(), repo.clone(), child.clone()]
    );
    assert_eq!(
        state.workspace_history.drag,
        Some(2),
        "拖动索引跟随组内被拖子项的新位置"
    );
}

#[test]
fn history_drag_is_ignored_while_search_filters_rows() {
    let (mut state, _repo, _child, _standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);
    show_workspace_history(&mut state);
    state.workspace_history.search.insert_str("standalone");

    assert!(!begin_workspace_history_drag(&mut state, 0));
    assert_eq!(state.workspace_history.drag, None);
}

#[test]
fn untrusted_history_entry_requests_trust_instead_of_opening() {
    let mut state = AppState::demo();
    let dir = std::env::temp_dir().join(format!("lx-history-trust-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let mut entry = plain_entry("untrusted", dir.clone(), true);
    entry.trusted = false;
    apply_workspace_history(&mut state, vec![entry]);
    let before = state.workspaces.len();
    state.effects.clear();

    assert!(open_workspace_history_entry(&mut state, 0));
    assert_eq!(state.workspaces.len(), before, "信任检查前不得创建工作区");
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::CheckTrust {
                path,
                trigger: TrustTrigger::OpenWorkspaceHistory { .. },
                ..
            } if *path == dir
        )),
        "未信任条目必须先走 CheckTrust: {:?}",
        state.effects
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opening_already_open_history_entry_returns_focus_to_panes() {
    let mut state = AppState::demo();
    let cwd = state.active_workspace().cwd.clone().expect("demo cwd");
    let entry = plain_entry("demo", cwd, true);
    apply_workspace_history(&mut state, vec![entry]);
    show_workspace_history(&mut state);
    assert_eq!(state.focus(), FocusedContainer::Sidebar);

    assert!(open_workspace_history_entry(&mut state, 0));
    assert_eq!(state.workspace_history.mode, WorkspaceMode::Active);
    assert_eq!(state.focus(), FocusedContainer::Panes);
}

#[test]
fn opening_new_history_entry_initializes_lx_status() {
    let mut state = AppState::demo();
    let mut settings = crate::config::ai::AiSettings::empty();
    settings.enabled_providers = vec!["p".into()];
    settings.providers.insert(
        "p".into(),
        crate::config::ai::ProviderConfig {
            id: "p".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                crate::config::ai::ModelConfig {
                    id: "m".into(),
                    name: "Model M".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    state.models = crate::app::state::ModelsSnapshot { settings };

    let dir = std::env::temp_dir().join(format!("lx-history-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    apply_workspace_history(
        &mut state,
        vec![plain_entry("history-model", dir.clone(), true)],
    );
    show_workspace_history(&mut state);
    assert!(open_workspace_history_entry(&mut state, 0));

    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "历史列表新建并激活工作区后必须立即解析模型"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_worktree_count_reports_only_group_parent_children() {
    let (mut state, repo, child, standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);
    let parent = state
        .workspace_history
        .entries
        .iter()
        .position(|entry| entry.path == repo)
        .expect("parent");
    let child_index = state
        .workspace_history
        .entries
        .iter()
        .position(|entry| entry.path == child)
        .expect("child");
    let standalone_index = state
        .workspace_history
        .entries
        .iter()
        .position(|entry| entry.path == standalone)
        .expect("standalone");

    assert_eq!(state.workspace_history.delete_worktree_count(parent), 1);
    assert_eq!(
        state.workspace_history.delete_worktree_count(child_index),
        0
    );
    assert_eq!(
        state
            .workspace_history
            .delete_worktree_count(standalone_index),
        0
    );
}

#[test]
fn clamp_limits_history_scroll_to_viewport() {
    use crate::app::state::WorkspaceHistoryPanel;

    let mut panel = WorkspaceHistoryPanel::new();
    panel.entries = (0..20)
        .map(|index| {
            plain_entry(
                &format!("ws-{index}"),
                PathBuf::from(format!("/tmp/ws-{index}")),
                false,
            )
        })
        .collect();
    panel.scroll = 18;
    assert!(panel.clamp(5));
    assert_eq!(
        panel.scroll, 15,
        "滚动上限必须是 total - viewport，而非 total - 1"
    );
}

#[test]
fn history_sync_keeps_unmatched_active_workspace_in_its_slot() {
    let base = std::env::temp_dir().join(format!("lx-history-slot-{}", std::process::id()));
    let a = base.join("a");
    let b = base.join("b");
    let x = base.join("x");
    for dir in [&a, &b, &x] {
        std::fs::create_dir_all(dir).expect("create dir");
    }
    let a = std::fs::canonicalize(&a).expect("canon a");
    let b = std::fs::canonicalize(&b).expect("canon b");
    let x = std::fs::canonicalize(&x).expect("canon x");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(a.clone());
    crate::app::update::create_workspace_with_cwd(&mut state, Some(b.clone()));
    crate::app::update::create_workspace_with_cwd(&mut state, Some(x.clone()));
    state.workspaces.swap(1, 2);
    state.effects.clear();

    apply_workspace_history(
        &mut state,
        vec![
            plain_entry("a", a.clone(), false),
            plain_entry("b", b.clone(), false),
        ],
    );

    assert_eq!(
        state
            .workspaces
            .iter()
            .map(|workspace| workspace.cwd.clone())
            .collect::<Vec<_>>(),
        vec![Some(a), Some(x), Some(b)],
        "未出现在历史中的工作区应保持原槽位，而不是被挤到末尾"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn history_drag_inside_same_block_does_not_persist_order() {
    let (mut state, _repo, _child, _standalone, entries) = git_tree_fixture();
    apply_workspace_history(&mut state, entries);
    show_workspace_history(&mut state);
    assert!(begin_workspace_history_drag(&mut state, 0));
    assert!(!drag_workspace_history_to(&mut state, 0));
    assert!(state.workspace_history.dragging, "指针移动后仍显示拖动反显");
    assert!(!state.workspace_history.drag_moved);
    state.effects.clear();
    end_workspace_history_drag(&mut state);
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SaveWorkspaceOrder { .. })),
        "未改变顺序时松开不得写库"
    );
}

#[test]
fn remote_history_entry_opens_renames_and_syncs_order_with_active() {
    use crate::app::overlay::{Overlay, Rename, RenameTarget};
    use crate::app::update::apply_overlay_key;
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: String::new(),
            os: None,
            ip: "10.0.0.10".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let remote_entry = WorkspaceHistoryEntry {
        name: "root@10.0.0.10".into(),
        path: PathBuf::from("remote://h1"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some("h1".into()),
    };
    let local_cwd = state.workspaces[0].cwd.clone().expect("demo cwd");
    let local_entry = plain_entry("demo", local_cwd, true);

    apply_workspace_history(&mut state, vec![local_entry, remote_entry]);
    assert!(state.workspace_history.entries[1].exists);

    // 从 History 打开远程工作区：不走 is_dir() / CheckTrust，直接创建并切入。
    show_workspace_history(&mut state);
    assert!(open_workspace_history_entry(&mut state, 1));
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    assert!(state.workspaces[1].is_remote());
    assert_eq!(state.workspace_history.mode, WorkspaceMode::Active);

    // 在 Active 中重命名远程工作区：同步 History 与 RenameWorkspace 效应。
    state.effects.clear();
    state.overlay = Some(Overlay::Rename(Rename {
        target: RenameTarget::Workspace(1),
        input: crate::app::overlay::TextInput::new("prod-box"),
    }));
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces[1].name, "prod-box");
    assert_eq!(state.workspace_history.entries[1].name, "prod-box");
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RenameWorkspace { path, name }
            if path == std::path::Path::new("remote://h1") && name == "prod-box"
    )));

    // 拖拽 Active 顺序将远程工作区移到首位并回写 History。
    begin_workspace_drag(&mut state, 1);
    assert!(drag_workspace_to(&mut state, 0));
    end_workspace_drag(&mut state);
    assert_eq!(
        state.workspace_history.entries[0].path,
        PathBuf::from("remote://h1")
    );
}

#[test]
fn apply_workspace_history_remote_excludes_target_addr_and_keeps_missing_host_non_manual() {
    use crate::app::state::{Workspace, WorkspaceRemote};
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: "Prod Box".into(),
            os: None,
            ip: "10.0.0.10".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    state.workspaces.push(Workspace::single_remote(
        "Prod Box".into(),
        WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "Prod Box".into(),
            scope_key: PathBuf::from("remote://h1"),
            host_available: true,
        },
    ));
    state.workspaces.push(Workspace::single_remote(
        "temp-missing".into(),
        WorkspaceRemote {
            host_id: "h2".into(),
            display_target: "temp-missing".into(),
            scope_key: PathBuf::from("remote://h2"),
            host_available: false,
        },
    ));

    // h1 在 DB 中存的是旧 target_addr (root@10.0.0.10)：不得误判为 manual，应同步为 Prod Box 且不覆盖打开的工作区。
    let h1_entry = WorkspaceHistoryEntry {
        name: "root@10.0.0.10".into(),
        path: PathBuf::from("remote://h1"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: None,
    };
    // h2 暂时缺失配置：不得强制置 name_is_manual = true，也不得锁死打开的工作区。
    let h2_entry = WorkspaceHistoryEntry {
        name: "old@10.0.0.20".into(),
        path: PathBuf::from("remote://h2"),
        exists: false,
        name_is_manual: false,
        position: 1,
        trusted: true,
        git: None,
        remote_host_id: Some("h2".into()),
    };
    apply_workspace_history(&mut state, vec![h1_entry, h2_entry]);

    assert_eq!(state.workspace_history.entries[0].name, "Prod Box");
    assert!(!state.workspace_history.entries[0].name_is_manual);
    assert_eq!(state.workspaces[1].name, "Prod Box");
    assert!(!state.workspaces[1].name_is_manual);

    assert!(!state.workspace_history.entries[1].exists);
    assert!(!state.workspace_history.entries[1].name_is_manual);
    assert_eq!(state.workspaces[2].name, "temp-missing");
    assert!(!state.workspaces[2].name_is_manual);

    // 重新加回 h2 配置后，非 manual 历史与工作区名应自动同步为新 display_target。
    state.remote_config.hosts.push(RemoteHostConfig {
        id: "h2".into(),
        name: "Restored Host".into(),
        os: None,
        ip: "10.0.0.20".into(),
        username: "old".into(),
        password: "pw".into(),
        host_key_fingerprint: None,
        ..Default::default()
    });
    assert!(crate::app::update::sync_remote_workspaces_with_config(
        &mut state
    ));
    assert!(state.workspace_history.entries[1].exists);
    assert_eq!(state.workspace_history.entries[1].name, "Restored Host");
    assert_eq!(state.workspaces[2].name, "Restored Host");

    // 真正的自定义重命名（不等于 display_target / target_addr / host.id）仍应识别为 manual 并回填工作区。
    let manual_entry = WorkspaceHistoryEntry {
        name: "My Custom Label".into(),
        path: PathBuf::from("remote://h1"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some("h1".into()),
    };
    apply_workspace_history(&mut state, vec![manual_entry]);
    assert!(state.workspace_history.entries[0].name_is_manual);
    assert_eq!(state.workspaces[1].name, "My Custom Label");
    assert!(state.workspaces[1].name_is_manual);
}

#[test]
fn show_workspace_history_refreshes_remote_availability_and_selects_active_remote() {
    use crate::app::state::{Workspace, WorkspaceRemote};
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: "Alpha".into(),
            os: None,
            ip: "10.0.0.1".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    state.workspaces.push(Workspace::single_remote(
        "Alpha".into(),
        WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "Alpha".into(),
            scope_key: PathBuf::from("remote://h1"),
            host_available: true,
        },
    ));
    state.active_workspace = 1;

    let local_cwd = state.workspaces[0].cwd.clone().expect("demo cwd");
    state.workspace_history.entries = vec![
        plain_entry("demo", local_cwd, true),
        WorkspaceHistoryEntry {
            name: "stale@10.0.0.1".into(),
            path: PathBuf::from("remote://h1"),
            exists: false,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: Some("h1".into()),
        },
        WorkspaceHistoryEntry {
            name: "gone@10.0.0.2".into(),
            path: PathBuf::from("remote://h2"),
            exists: true,
            name_is_manual: false,
            position: 2,
            trusted: true,
            git: None,
            remote_host_id: Some("h2".into()),
        },
    ];

    show_workspace_history(&mut state);
    assert!(state.workspace_history.entries[1].exists);
    assert_eq!(state.workspace_history.entries[1].name, "Alpha");
    assert!(!state.workspace_history.entries[2].exists);
    assert_eq!(state.workspace_history.selected, 1);
}

#[test]
fn open_remote_workspace_from_history_falls_back_to_host_id_and_records_synced_name() {
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut state = AppState::demo();
    let empty_orphan = WorkspaceHistoryEntry {
        name: "   ".into(),
        path: PathBuf::from("remote://orphan-1"),
        exists: false,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: None,
    };
    state.workspace_history.entries = vec![empty_orphan];
    state.effects.clear();
    assert!(open_workspace_history_entry(&mut state, 0));
    assert_eq!(state.workspaces[1].name, "orphan-1");
    assert_eq!(
        state.workspaces[1]
            .remote
            .as_ref()
            .map(|r| r.display_target.as_str()),
        Some("orphan-1")
    );
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RecordWorkspace { path, name }
            if path == std::path::Path::new("remote://orphan-1") && name == "orphan-1"
    )));

    // 非 manual 条目名称滞后时，RecordWorkspace 应写入同步后的 display_target。
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: "NewName".into(),
            os: None,
            ip: "10.0.0.5".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    state.workspace_history.entries.push(WorkspaceHistoryEntry {
        name: "root@10.0.0.5".into(),
        path: PathBuf::from("remote://h1"),
        exists: true,
        name_is_manual: false,
        position: 1,
        trusted: true,
        git: None,
        remote_host_id: Some("h1".into()),
    });
    state.effects.clear();
    assert!(open_workspace_history_entry(&mut state, 1));
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RecordWorkspace { path, name }
            if path == std::path::Path::new("remote://h1") && name == "NewName"
    )));
}
