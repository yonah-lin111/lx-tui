//! `DiskConfigWatcher` 远程主机配置文件（`config/remote.json`）变更检测与热重载测试。

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use super::tests::{TempConfigDir, TestHarness, empty_state};
use super::*;
use crate::app::overlay::{NewWorkspaceTab, Overlay, RemoteConnectDialog};
use crate::app::state::{Workspace, WorkspaceHistoryEntry, WorkspaceRemote};

#[test]
fn reload_all_and_sync_if_changed_reload_remote_config_and_keep_previous_on_malformed() {
    let dir = TempConfigDir::new("remote-hosts");
    let cfg = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw1".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &cfg)
        .expect("save remote.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    let initial = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(initial.remote);
    assert_eq!(state.remote_config, cfg);

    let updated = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-2".into(),
            name: String::new(),
            os: None,
            ip: "10.0.0.8:2222".into(),
            username: "dev".into(),
            password: "pw2".into(),
            host_key_fingerprint: Some("SHA256:abc".into()),
            ..Default::default()
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &updated)
        .expect("save updated remote.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.remote);
    assert_eq!(state.remote_config, updated);

    fs::write(dir.paths.remote.as_ref().expect("remote"), "{broken json")
        .expect("write broken json");
    let bad = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!bad.remote);
    assert_eq!(state.remote_config, updated);
}

#[test]
fn remote_config_reload_syncs_open_workspaces_history_and_new_workspace_dialog() {
    let dir = TempConfigDir::new("remote-workspace-sync");
    let cfg = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw1".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &cfg)
        .expect("save remote.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    state.workspaces.push(Workspace::single_remote(
        "ubuntu@192.168.1.20".into(),
        WorkspaceRemote {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            scope_key: PathBuf::from("remote://remote-1"),
            host_available: true,
        },
    ));
    state.workspace_history.entries = vec![WorkspaceHistoryEntry {
        name: "ubuntu@192.168.1.20".into(),
        path: PathBuf::from("remote://remote-1"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some("remote-1".into()),
    }];
    update::open_new_workspace_dialog(&mut state);
    update::switch_new_workspace_tab(&mut state, NewWorkspaceTab::Remote);

    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 删除主机：已开工作区与历史条目同时标为不可用，弹窗列表即时清空。
    crate::config::remote::save_remote_to(
        dir.paths.remote.as_ref().expect("remote"),
        &crate::config::remote::RemoteSettings::default(),
    )
    .expect("save empty remote.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.remote);
    assert!(!state.workspaces[1].is_remote_available());
    assert!(!state.workspace_history.entries[0].exists);
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("expected NewWorkspace overlay");
    };
    assert!(dialog.remote_rows.is_empty());

    // 恢复主机并更换 IP：自动恢复可用并更新默认展示名。
    let restored = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "10.10.0.5:2222".into(),
            username: "admin".into(),
            password: "pw2".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &restored)
        .expect("save restored remote.json");
    let report2 = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report2.remote);
    assert!(state.workspaces[1].is_remote_available());
    assert_eq!(state.workspaces[1].name, "admin@10.10.0.5:2222");
    assert!(state.workspace_history.entries[0].exists);
    assert_eq!(
        state.workspace_history.entries[0].name,
        "admin@10.10.0.5:2222"
    );
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("expected NewWorkspace overlay");
    };
    assert_eq!(dialog.remote_rows.len(), 1);
    assert!(dialog.remote_rows[0].opened);
}

#[test]
fn unchanged_remote_reload_preserves_dialog_drag_and_click_state() {
    let dir = TempConfigDir::new("remote-unchanged-dialog");
    let cfg = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: "prod".into(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw1".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &cfg)
        .expect("save remote.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    state.remote_config = cfg.clone();

    let clicked_at = Instant::now();
    update::open_new_workspace_dialog(&mut state);
    update::switch_new_workspace_tab(&mut state, NewWorkspaceTab::Remote);
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() {
        dialog.remote_scroll_drag = Some(3);
        dialog.remote_last_click = Some((0, clicked_at));
    }

    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    let report = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(
        !report.remote,
        "unchanged remote.json must not report reload"
    );
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("expected NewWorkspace overlay");
    };
    assert_eq!(dialog.remote_scroll_drag, Some(3));
    assert_eq!(dialog.remote_last_click, Some((0, clicked_at)));

    // 同样验证 RemoteConnectDialog 在未变化时不丢失滚动拖拽与双击现场。
    let pane = state.active_tab().layout.focus();
    let mut rc = RemoteConnectDialog::new(0, 0, pane, &state.remote_config, None);
    rc.scroll_drag = Some(5);
    rc.last_click = Some((0, clicked_at));
    state.overlay = Some(Overlay::RemoteConnect(rc));

    let report2 = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!report2.remote);
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        panic!("expected RemoteConnect overlay");
    };
    assert_eq!(dialog.scroll_drag, Some(5));
    assert_eq!(dialog.last_click, Some((0, clicked_at)));
}
