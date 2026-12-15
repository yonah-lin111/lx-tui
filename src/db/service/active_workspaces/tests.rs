use std::path::PathBuf;

use super::*;
use crate::app::state::{AgentTitleOverride, AppState, PaneKind, Tab, Workspace};
use crate::app::update;
use crate::db::Database;
use crate::db::workspace_active::{
    PersistedActiveWorkspaces, PersistedGitGroupState, PersistedOpenWorkspace,
};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-tui-active-ws-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

#[test]
fn restore_active_workspaces_keeps_previous_active_when_startup_cwd_is_present_and_lazy_ptys() {
    let root = temp_dir("restore-existing-cwd");
    let ws1 = root.join("ws1");
    let ws2 = root.join("ws2");
    let gone = root.join("gone");
    let untrusted = root.join("untrusted");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::create_dir_all(&ws2).unwrap();
    std::fs::create_dir_all(&untrusted).unwrap();

    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&ws1, "ws1").unwrap();
    db.trust_workspace(&ws2, "ws2").unwrap();

    // Save 2-tab layout on background workspace ws2 so we verify layout restores without eager PTY.
    let mut bg_ws = Workspace::single_terminal("ws2".into(), Some(ws2.clone()));
    bg_ws.tabs.push(Tab::single_terminal());
    let bg_pane = bg_ws.tabs[0].root_pane().unwrap();
    {
        let pane = bg_ws.tabs[0].pane_mut(bg_pane).unwrap();
        pane.kind = PaneKind::Terminal;
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_title =
            Some((AgentKind::Codex, AgentTitleOverride::custom("BG Codex")));
        pane.terminal_agent_command = Some("codex".into());
    }
    db.save_workspace_layout(&ws2, &bg_ws.to_persisted_layout())
        .unwrap();

    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: ws1.clone(),
                name: "ws1".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: gone,
                name: "gone".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: untrusted,
                name: "untrusted".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: ws2.clone(),
                name: "ws2".into(),
                is_active: true,
                is_remote: false,
            },
        ],
        groups: vec![PersistedGitGroupState {
            repo_root: ws1.clone(),
            shown_git_worktrees: true,
            collapsed: true,
        }],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws1".into(), Some(ws1.clone()));
    state.workspaces[0].prompt = None;

    persistence.load_workspace_history(&mut state);
    assert!(persistence.restore_active_workspaces(&mut state));

    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.workspaces[0].cwd.as_deref(), Some(ws1.as_path()));
    assert_eq!(state.workspaces[1].cwd.as_deref(), Some(ws2.as_path()));
    assert!(state.workspaces[0].is_initial);
    assert!(!state.workspaces[1].is_initial);
    // Previous active was ws2 (index 1), even though startup cwd is ws1.
    assert_eq!(state.active_workspace, 1);
    assert!(state.workspaces[1].prompt.is_none());
    assert!(state.workspaces[0].prompt.is_some());
    // Active workspace has pty_active = true, background workspace stays lazy (pty_active = false).
    assert!(!state.workspaces[0].pty_active);
    assert!(state.workspaces[1].pty_active);
    assert_eq!(state.workspaces[1].tabs.len(), 2);
    assert_eq!(state.shown_git_worktrees, vec![ws1.clone()]);
    assert_eq!(state.collapsed_groups, vec![ws1.clone()]);

    // Now test the inverse: startup_cwd = ws1, previous active = ws1, so ws2 is background (pty_active = false).
    // Verify background restoring_agent does NOT expire or get polled until switched to!
    persistence
        .database()
        .expect("db")
        .save_active_workspaces(&PersistedActiveWorkspaces {
            open: vec![
                PersistedOpenWorkspace {
                    path: ws1.clone(),
                    name: "ws1".into(),
                    is_active: true,
                    is_remote: false,
                },
                PersistedOpenWorkspace {
                    path: ws2.clone(),
                    name: "ws2".into(),
                    is_active: false,
                    is_remote: false,
                },
            ],
            groups: vec![],
        })
        .unwrap();

    let mut state2 = AppState::demo();
    state2.workspaces[0] = Workspace::single_terminal("ws1".into(), Some(ws1));
    state2.workspaces[0].prompt = None;
    persistence.load_workspace_history(&mut state2);
    persistence.restore_active_workspaces(&mut state2);

    assert_eq!(state2.active_workspace, 0);
    assert!(state2.workspaces[0].pty_active);
    assert!(!state2.workspaces[1].pty_active);
    let restored_bg_pane = state2.workspaces[1].tabs[0].root_pane().unwrap();
    assert!(
        state2
            .pane_anywhere(restored_bg_pane)
            .unwrap()
            .restoring_agent
            .is_some()
    );
    assert!(!state2.all_active_pty_pane_ids().contains(&restored_bg_pane));
    assert!(update::next_deadline(&state2).is_none());

    // Switching to ws2 activates pty_active = true!
    update::switch_workspace(&mut state2, 1);
    assert!(state2.workspaces[1].pty_active);
    assert!(state2.all_active_pty_pane_ids().contains(&restored_bg_pane));
    assert!(update::next_deadline(&state2).is_some());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restore_active_workspaces_appends_and_activates_new_startup_cwd() {
    let root = temp_dir("restore-new-cwd");
    let ws1 = root.join("ws1");
    let ws2 = root.join("ws2");
    let startup_new = root.join("startup-new");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::create_dir_all(&ws2).unwrap();
    std::fs::create_dir_all(&startup_new).unwrap();

    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&ws1, "ws1").unwrap();
    db.trust_workspace(&ws2, "ws2").unwrap();
    db.trust_workspace(&startup_new, "startup-new").unwrap();
    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: ws1.clone(),
                name: "ws1".into(),
                is_active: true,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: ws2.clone(),
                name: "ws2".into(),
                is_active: false,
                is_remote: false,
            },
        ],
        groups: vec![],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] =
        Workspace::single_terminal("startup-new".into(), Some(startup_new.clone()));
    state.workspaces[0].prompt = None;

    persistence.load_workspace_history(&mut state);
    persistence.restore_active_workspaces(&mut state);

    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(
        state.workspaces[2].cwd.as_deref(),
        Some(startup_new.as_path())
    );
    assert!(state.workspaces[2].is_initial);
    assert_eq!(state.active_workspace, 2);
    assert!(state.workspaces[2].pty_active);
    assert!(!state.workspaces[0].pty_active);
    assert!(!state.workspaces[1].pty_active);

    // Next pump syncs the merged active workspace list to DB.
    persistence.pump(&mut state);
    let reloaded = persistence
        .database()
        .unwrap()
        .load_active_workspaces()
        .unwrap();
    assert_eq!(reloaded.open.len(), 3);
    assert_eq!(reloaded.open[2].path, startup_new);
    assert!(reloaded.open[2].is_active);
    assert!(!reloaded.open[0].is_active);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restore_active_workspaces_preserves_first_duplicate_layout_and_hidden_open_custom_name_and_mention_root()
 {
    let root = temp_dir("dup-and-hidden-open");
    let ws1 = root.join("ws1");
    let ws2 = root.join("ws2");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::create_dir_all(&ws2).unwrap();

    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&ws1, "Custom Alpha").unwrap();
    db.rename_workspace(&ws1, "Custom Alpha").unwrap();
    db.hide_workspace(&ws1).unwrap();
    db.trust_workspace(&ws2, "ws2").unwrap();

    // Save 2-tab layout on ws1.
    let mut primary = Workspace::single_terminal("Custom Alpha".into(), Some(ws1.clone()));
    primary.tabs.push(Tab::single_terminal());
    db.save_workspace_layout(&ws1, &primary.to_persisted_layout())
        .unwrap();

    // Persist ws1 opened twice in workspace_open.
    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: ws1.clone(),
                name: "Custom Alpha".into(),
                is_active: true,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: ws1.clone(),
                name: "Custom Alpha".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: ws2.clone(),
                name: "ws2".into(),
                is_active: false,
                is_remote: false,
            },
        ],
        groups: vec![],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws1".into(), Some(ws1.clone()));
    state.workspaces[0].prompt = None;

    persistence.load_workspace_history(&mut state);
    persistence.restore_active_workspaces(&mut state);

    // First duplicate restores its 2-tab layout; second stays single-tab without overwriting DB.
    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(state.workspaces[0].tabs.len(), 2);
    assert_eq!(state.workspaces[1].tabs.len(), 1);
    assert_eq!(state.workspaces[0].name, "Custom Alpha");
    assert!(state.workspaces[0].name_is_manual);
    state.prompt.insert_str("@");
    assert_eq!(
        state
            .prompt
            .take_mention_scan_request()
            .and_then(|req| req.local_root().cloned()),
        Some(ws1.clone())
    );

    // Deleting ws2 from history while still open in Active cascades workspace_open,
    // so next pump must rebuild ws2 in workspace_open and preserve its layout.
    state.workspaces[2].tabs.push(Tab::single_terminal());
    state.workspaces[2].layout_dirty = true;
    persistence.pump(&mut state);
    assert_eq!(
        persistence
            .database()
            .unwrap()
            .load_active_workspaces()
            .unwrap()
            .open
            .len(),
        3
    );

    state
        .effects
        .push(crate::app::effects::Effect::DeleteWorkspaceHistory { path: ws2.clone() });
    persistence.pump(&mut state);
    let after = persistence
        .database()
        .unwrap()
        .load_active_workspaces()
        .unwrap();
    assert_eq!(
        after.open.len(),
        3,
        "ws2 must be re-persisted in workspace_open"
    );
    assert_eq!(after.open[2].path, ws2);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restore_active_workspaces_syncs_todo_scope_to_restored_active_workspace() {
    use crate::app::state::todo::{TodoScope, TodoScopeMode};
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus, today_date};

    let root = temp_dir("restore-todo-scope-sync");
    let ws1 = root.join("ws1");
    let ws2 = root.join("ws2");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::create_dir_all(&ws2).unwrap();

    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&ws1, "ws1").unwrap();
    db.trust_workspace(&ws2, "ws2").unwrap();

    let today = today_date();
    let t_global = TodoRecord::new_on(&today, "global-task", TodoStatus::Todo, TodoPriority::P1, 0);
    let t_ws1 = TodoRecord::new_on(&today, "ws1-task", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws1.to_string_lossy().as_ref());
    let t_ws2 = TodoRecord::new_on(&today, "ws2-task", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws2.to_string_lossy().as_ref());
    for record in [&t_global, &t_ws1, &t_ws2] {
        db.save_todo(record).unwrap();
    }

    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: ws1.clone(),
                name: "ws1".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: ws2.clone(),
                name: "ws2".into(),
                is_active: true,
                is_remote: false,
            },
        ],
        groups: vec![],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws1".into(), Some(ws1.clone()));
    state.workspaces[0].prompt = None;

    // 模拟 main.rs 冷启动顺序：先 load_todos（对齐 startup_cwd = ws1），再 restore_active_workspaces。
    persistence.load_todos(&mut state);
    assert_eq!(state.todo.active_scope(), &TodoScope::Workspace(ws1));

    persistence.load_workspace_history(&mut state);
    assert!(persistence.restore_active_workspaces(&mut state));
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);
    assert_eq!(state.todo.active_scope(), &TodoScope::Workspace(ws2));
    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>(),
        vec!["ws2-task"]
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn standalone_lx_shutdown_never_overwrites_host_active_workspaces() {
    let root = temp_dir("standalone-isolation");
    let host_ws = root.join("host-repo");
    let nested_wt = root.join("other-worktree");
    std::fs::create_dir_all(&host_ws).unwrap();
    std::fs::create_dir_all(&nested_wt).unwrap();

    let db = Database::open(&root.join("lx.db")).expect("open db");
    let expected = PersistedActiveWorkspaces {
        open: vec![PersistedOpenWorkspace {
            path: host_ws.clone(),
            name: "host-repo".into(),
            is_active: true,
            is_remote: false,
        }],
        groups: vec![],
    };
    db.save_active_workspaces(&expected).unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut standalone = AppState::standalone_lx();
    standalone.workspaces[0] = Workspace::single_terminal("nested".into(), Some(nested_wt));

    persistence.shutdown(&mut standalone);

    let reloaded = persistence
        .database()
        .expect("db")
        .load_active_workspaces()
        .expect("load");
    assert_eq!(reloaded, expected);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restore_active_workspaces_restores_remote_workspaces_dedups_and_handles_missing_host() {
    use crate::app::state::todo::TodoScope;
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus, today_date};

    let root = temp_dir("restore-remote-active");
    let local = root.join("local");
    std::fs::create_dir_all(&local).unwrap();

    let remote_ok = PathBuf::from("remote://host-ok");
    let remote_missing = PathBuf::from("remote://host-deleted");

    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&local, "local").unwrap();
    db.record_workspace_open(&remote_ok, "root@10.0.0.10")
        .unwrap();
    db.rename_workspace(&remote_ok, "prod-api").unwrap();
    db.record_workspace_open(&remote_missing, "ops@10.0.0.99")
        .unwrap();

    // Seed Prompt + Todo for the missing-host remote workspace to ensure data remains intact.
    db.create_folder(&remote_missing, None, "runbooks").unwrap();
    let todo = TodoRecord::new_on(
        today_date(),
        "check deleted host backup",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key("remote://host-deleted");
    db.save_todo(&todo).unwrap();

    // Persist duplicate host-ok rows + local + host-deleted (active).
    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: local.clone(),
                name: "local".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: remote_ok.clone(),
                name: "prod-api".into(),
                is_active: false,
                is_remote: true,
            },
            PersistedOpenWorkspace {
                path: remote_ok.clone(),
                name: "duplicate-ignored".into(),
                is_active: false,
                is_remote: true,
            },
            PersistedOpenWorkspace {
                path: remote_missing.clone(),
                name: "ops@10.0.0.99".into(),
                is_active: true,
                is_remote: true,
            },
        ],
        groups: vec![],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "host-ok".into(),
            name: String::new(),
            os: None,
            ip: "10.0.0.10".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    state.workspaces[0] = Workspace::single_terminal("local".into(), Some(local.clone()));
    state.workspaces[0].prompt = None;

    persistence.load_todos(&mut state);
    persistence.load_workspace_history(&mut state);
    assert!(persistence.restore_active_workspaces(&mut state));

    // Duplicate remote host-ok was deduplicated -> 3 workspaces total.
    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(state.active_workspace, 2);

    // Background remote workspace stays lazy (pty_active = false), keeps manual name, host_available = true.
    let ws_ok = &state.workspaces[1];
    assert!(ws_ok.is_remote());
    assert!(ws_ok.is_remote_available());
    assert_eq!(ws_ok.name, "prod-api");
    assert!(ws_ok.name_is_manual);
    assert!(!ws_ok.pty_active);
    assert_eq!(ws_ok.cwd, None);

    // Active remote workspace with missing host restores with host_available = false and pty_active = true.
    let ws_missing = &state.workspaces[2];
    assert!(ws_missing.is_remote());
    assert!(!ws_missing.is_remote_available());
    assert_eq!(ws_missing.name, "ops@10.0.0.99");
    assert!(ws_missing.pty_active);

    // Prompt & Todo switched to remote://host-deleted and preserved its data.
    assert_eq!(state.prompt_root, None);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(remote_missing.clone())
    );
    assert_eq!(state.todo.items().len(), 1);
    assert_eq!(state.todo.items()[0].text, "check deleted host backup");

    persistence.pump(&mut state);
    assert_eq!(state.workspaces[2].prompt_panel.tree.folders().len(), 1);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restore_active_workspaces_dedup_remote_preserves_active_and_ignores_host_id_as_manual_name() {
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let root = temp_dir("restore-remote-dup-active-and-host-id");
    let local = root.join("local");
    std::fs::create_dir_all(&local).unwrap();

    let remote = PathBuf::from("remote://host-ok");
    let db = Database::open(&root.join("lx.db")).expect("db");
    db.trust_workspace(&local, "local").unwrap();
    // 模拟 ensure_workspace 以 host_id 作为默认名称落库（并非用户手动改名）。
    db.ensure_workspace(&remote).unwrap();

    // 同一 remote://host-ok 出现两次，且激活位落在第二条重复行上。
    db.save_active_workspaces(&PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: local.clone(),
                name: "local".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: remote.clone(),
                name: "host-ok".into(),
                is_active: false,
                is_remote: true,
            },
            PersistedOpenWorkspace {
                path: remote.clone(),
                name: "host-ok".into(),
                is_active: true,
                is_remote: true,
            },
        ],
        groups: vec![],
    })
    .unwrap();

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "host-ok".into(),
            name: "prod-box".into(),
            os: None,
            ip: "10.0.0.10".into(),
            username: "root".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    state.workspaces[0] = Workspace::single_terminal("local".into(), Some(local.clone()));
    state.workspaces[0].prompt = None;

    persistence.load_workspace_history(&mut state);
    assert!(persistence.restore_active_workspaces(&mut state));

    assert_eq!(state.workspaces.len(), 2);
    // 重复行携带的 is_active 必须回写到已去重保留的那条远程工作区（索引 1）。
    assert_eq!(state.active_workspace, 1);
    let ws_remote = &state.workspaces[1];
    assert!(ws_remote.is_remote());
    assert!(ws_remote.pty_active);
    // DB 中回退保存的 host_id 不得被误判为手动名称，应展示配置里的 display_target。
    assert_eq!(ws_remote.name, "prod-box");
    assert!(!ws_remote.name_is_manual);

    let _ = std::fs::remove_dir_all(&root);
}
