use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{NewWorkspaceTab, Overlay};
use crate::app::state::AppState;
use crate::app::state::todo::TodoScope;
use crate::app::update::{
    apply_overlay_key, apply_overlay_paste, clear_new_workspace_input, open_new_workspace_dialog,
    switch_new_workspace_tab, sync_remote_workspaces_with_config,
};
use crate::config::remote::{RemoteHostConfig, RemoteSettings};

fn state_with_remote_hosts() -> AppState {
    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "h1".into(),
                name: String::new(),
                os: None,
                ip: "192.168.1.10".into(),
                username: "root".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
                ..Default::default()
            },
            RemoteHostConfig {
                id: "h2".into(),
                name: String::new(),
                os: None,
                ip: "10.0.0.8:2222".into(),
                username: "deploy".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
                ..Default::default()
            },
        ],
    };
    state
}

#[test]
fn new_workspace_dialog_switches_tabs_via_tab_and_empty_arrows() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    apply_overlay_key(&mut state, OverlayKey::Tab);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Remote
    ));

    // 输入为空时 ← 切回 Local。
    apply_overlay_key(&mut state, OverlayKey::Left);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    // 输入非空时 ← / → 仅移动光标，不切 Tab。
    apply_overlay_key(&mut state, OverlayKey::Char('a'));
    apply_overlay_key(&mut state, OverlayKey::Right);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    assert!(switch_new_workspace_tab(
        &mut state,
        NewWorkspaceTab::Remote
    ));
    assert!(apply_overlay_paste(&mut state, "deploy"));
    let Some(Overlay::NewWorkspace(d)) = state.overlay.as_ref() else {
        panic!("dialog open");
    };
    assert_eq!(d.remote_query.text(), "deploy");
    assert_eq!(d.filtered_remote_indices(), vec![1]);
    assert!(clear_new_workspace_input(&mut state));
    let Some(Overlay::NewWorkspace(d)) = state.overlay.as_ref() else {
        panic!("dialog open");
    };
    assert_eq!(d.remote_query.text(), "");
}

#[test]
fn new_workspace_remote_tab_creates_once_and_switches_on_reselect() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Down); // 高亮 h2 (deploy@10.0.0.8:2222)
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    let ws = &state.workspaces[1];
    assert!(ws.is_remote());
    assert!(ws.is_remote_available());
    assert_eq!(ws.name, "deploy@10.0.0.8:2222");
    assert_eq!(ws.cwd, None);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace("remote://h2".into())
    );
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RecordWorkspace { path, name }
            if path == std::path::Path::new("remote://h2") && name == "deploy@10.0.0.8:2222"
    )));
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RestoreWorkspaceLayout { path }
            if path == std::path::Path::new("remote://h2")
    )));

    // 切回本地工作区 0，再重选 h2：直接切换激活，不创建第 3 个工作区。
    crate::app::update::switch_workspace(&mut state, 0);
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Down);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
}

#[test]
fn sync_remote_workspaces_with_config_updates_target_and_availability() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Enter); // 创建 h1 (root@192.168.1.10)

    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.99:2200".into(),
            username: "admin".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    assert!(sync_remote_workspaces_with_config(&mut state));
    assert_eq!(state.workspaces[1].name, "admin@192.168.1.99:2200");
    assert!(state.workspaces[1].is_remote_available());

    // 主机被删除 -> 标为不可用，保留历史名。
    state.remote_config = RemoteSettings::default();
    assert!(sync_remote_workspaces_with_config(&mut state));
    assert!(!state.workspaces[1].is_remote_available());
    assert_eq!(state.workspaces[1].name, "admin@192.168.1.99:2200");
}

#[test]
fn sync_remote_config_writes_db_rename_updates_all_panes_and_refreshes_move_todo() {
    use std::path::PathBuf;

    use crate::app::state::{PaneRemoteState, PaneRemoteStatus, WorkspaceHistoryEntry};
    use crate::app::update::{
        create_remote_workspace, open_move_todo_dialog, sync_remote_workspaces_with_config,
    };

    let mut state = state_with_remote_hosts();
    // 历史列表里包含未打开的 h2（旧默认名）与已打开的 h1。
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "root@192.168.1.10".into(),
            path: PathBuf::from("remote://h1"),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: Some("h1".into()),
        },
        WorkspaceHistoryEntry {
            name: "deploy@10.0.0.8:2222".into(),
            path: PathBuf::from("remote://h2"),
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: Some("h2".into()),
        },
    ];
    assert!(create_remote_workspace(&mut state, "h1"));
    // 在本地工作区（ws 0）窗格上也挂载通过 Remote terminal 连接到 h2 的状态。
    let local_pane = state.workspaces[0].tabs[0].layout.focus();
    state
        .pane_mut_anywhere(local_pane)
        .expect("local pane")
        .remote = Some(PaneRemoteState {
        host_id: "h2".into(),
        display_target: "deploy@10.0.0.8:2222".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    let remote_pane = state.workspaces[1].tabs[0].layout.focus();
    state
        .pane_mut_anywhere(remote_pane)
        .expect("remote pane")
        .remote = Some(PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@192.168.1.10".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });

    // 打开 MoveTodo 弹窗观察目标名热刷新。
    let record =
        crate::db::todo::TodoRecord::new("check remote", crate::db::todo::TodoStatus::Todo, 0)
            .with_workspace_key(crate::app::state::todo::GLOBAL_WORKSPACE_KEY);
    let todo_id = record.id.clone();
    crate::app::update::apply_todo_list(&mut state, vec![record]);
    assert!(open_move_todo_dialog(&mut state, todo_id));

    state.effects.clear();
    state.remote_config.hosts[0].name = "Prod-One".into();
    state.remote_config.hosts[1].name = "Staging-Two".into();
    assert!(sync_remote_workspaces_with_config(&mut state));

    // 已打开工作区 h1 与未打开历史 h2 各自产出 1 次 RenameWorkspace（不重复）。
    let h1_renames: Vec<&str> = state
        .effects
        .iter()
        .filter_map(|eff| match eff {
            Effect::RenameWorkspace { path, name }
                if path == std::path::Path::new("remote://h1") =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(h1_renames, vec!["Prod-One"]);
    let h2_renames: Vec<&str> = state
        .effects
        .iter()
        .filter_map(|eff| match eff {
            Effect::RenameWorkspace { path, name }
                if path == std::path::Path::new("remote://h2") =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(h2_renames, vec!["Staging-Two"]);

    // 所有窗格（含本地工作区里的远程连接窗格）的 display_target 均已刷新。
    assert_eq!(
        state
            .pane_anywhere(local_pane)
            .and_then(|p| p.remote.as_ref())
            .map(|r| r.display_target.as_str()),
        Some("Staging-Two")
    );
    assert_eq!(
        state
            .pane_anywhere(remote_pane)
            .and_then(|p| p.remote.as_ref())
            .map(|r| r.display_target.as_str()),
        Some("Prod-One")
    );

    // MoveTodo 目标列表已同步更新为新 display_target。
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
        panic!("expected MoveTodo overlay");
    };
    assert!(dialog.targets.iter().any(|t| t.label == "Prod-One"));
    assert!(dialog.targets.iter().any(|t| t.label == "Staging-Two"));
}

#[test]
fn create_remote_workspace_uses_host_id_fallback_and_aligns_history_order() {
    use std::path::PathBuf;

    use crate::app::state::WorkspaceHistoryEntry;
    use crate::app::update::create_remote_workspace;

    let mut state = state_with_remote_hosts();
    let local_cwd = state.workspaces[0].cwd.clone().expect("demo cwd");
    // 历史中 h1 排在本地工作区之前，且 remote_host_id 为 None（需从 remote://h1 解析）。
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "Pinned Custom".into(),
            path: PathBuf::from("remote://h1"),
            exists: true,
            name_is_manual: true,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "demo".into(),
            path: local_cwd,
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
    ];

    assert!(create_remote_workspace(&mut state, "h1"));
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 0, "应立即按历史顺序对齐到第 0 位");
    assert_eq!(state.workspaces[0].name, "Pinned Custom");
    assert!(state.workspaces[0].name_is_manual);
}

#[test]
fn remote_workspace_guards_referenced_key_mcp_roots_agents_and_scope_label() {
    use std::path::PathBuf;

    use crate::app::state::WorkspaceHistoryEntry;
    use crate::app::update::create_remote_workspace;
    use crate::app::update::new_agent::open_new_agent_dialog;
    use crate::app::update::selection::stop_active_selection_drags;
    use crate::app::update::todo::todo_scope_label;
    use crate::app::update::workspace::{close_workspace, create_agent_tab_with_launch_command};

    let mut state = state_with_remote_hosts();
    assert!(create_remote_workspace(&mut state, "h1"));
    assert_eq!(state.active_workspace, 1);

    // P1-4: remote workspace 不应透出 referenced_key。
    assert_eq!(state.referenced_key(), None);

    // P1-5: remote workspace 禁止创建 Agent 标签与打开 NewAgent 弹窗。
    assert_eq!(
        create_agent_tab_with_launch_command(&mut state, 1, "claude", "claude --resume"),
        None
    );
    assert_eq!(state.workspaces[1].tabs.len(), 1);
    open_new_agent_dialog(&mut state, 1);
    assert!(state.overlay.is_none());

    // P1-4: close_workspace 构造 ReconcileMcpRoots 时过滤 remote workspace。
    assert!(create_remote_workspace(&mut state, "h2"));
    state.effects.clear();
    close_workspace(&mut state, 2);
    let reconcile_roots = state
        .effects
        .iter()
        .find_map(|eff| match eff {
            Effect::ReconcileMcpRoots { active_roots } => Some(active_roots.clone()),
            _ => None,
        })
        .expect("expected ReconcileMcpRoots");
    assert!(
        reconcile_roots
            .iter()
            .all(|root| !crate::app::state::is_remote_workspace_key(root)),
        "MCP roots 不得包含 remote:// 逻辑键: {reconcile_roots:?}"
    );

    // P3-5: clear_new_workspace_input 在 Local 空态且未确认时返回 false；确认态返回 true。
    open_new_workspace_dialog(&mut state);
    assert!(!clear_new_workspace_input(&mut state));
    state.workspace_history.new_workspace_confirming = true;
    assert!(clear_new_workspace_input(&mut state));
    assert!(!state.workspace_history.new_workspace_confirming);

    // P3-5: stop_active_selection_drags 清理 NewWorkspace 的 remote_scroll_drag。
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() {
        dialog.remote_scroll_drag = Some(2);
    }
    stop_active_selection_drags(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref dialog)) if dialog.remote_scroll_drag.is_none()
    ));

    // P3-5: 空名远程历史条目在 todo_scope_label 中回退 remote_scope_label。
    state.workspace_history.entries = vec![WorkspaceHistoryEntry {
        name: " ".into(),
        path: PathBuf::from("remote://h2"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some("h2".into()),
    }];
    assert_eq!(
        todo_scope_label(&state, &TodoScope::Workspace(PathBuf::from("remote://h2"))),
        "deploy@10.0.0.8:2222"
    );
}
