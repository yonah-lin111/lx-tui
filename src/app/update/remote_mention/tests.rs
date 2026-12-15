//! Remote 工作区 `@` 上下文同步、Pin 隔离与 `feed_pane` OSC cwd 回写单测。

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use crate::app::actions::EditorCommand;
use crate::app::markdown::MentionEntry;
use crate::app::prompt::{MentionScanRequest, RemoteMentionStatus};
use crate::app::state::{
    AppState, PaneRemoteState, PaneRemoteStatus, Workspace, WorkspaceRemote, remote_workspace_key,
};
use crate::app::update::{
    apply_editor, apply_remote_mention_entries, feed_pane, focus_prompt,
    resolve_remote_mention_pane, switch_workspace, sync_mention_root, toggle_prompt_pin,
};
use crate::config::remote::{ParsedRemoteAddr, RemoteHostConfig, RemoteOs, RemoteSettings};

fn remote_state_with_win_box() -> AppState {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/local/ws"));
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "win-1".into(),
            name: "win-box".into(),
            os: Some(RemoteOs::Windows),
            ip: "192.168.210.61".into(),
            username: "Lenovo".into(),
            password: "secret".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let remote_ws = Workspace::single_remote(
        "win-box".into(),
        WorkspaceRemote {
            host_id: "win-1".into(),
            display_target: "win-box".into(),
            scope_key: remote_workspace_key("win-1"),
            host_available: true,
        },
    );
    state.workspaces.push(remote_ws);
    state
}

fn connect_remote_ws_pane(
    state: &mut AppState,
    ws_idx: usize,
    cwd: Option<&str>,
) -> crate::tiling::PaneId {
    let tab_idx = state.workspaces[ws_idx].active_tab;
    let pane_id = state.workspaces[ws_idx].tabs[tab_idx].layout.focus();
    let pane = state.pane_mut_anywhere(pane_id).expect("pane");
    pane.remote = Some(PaneRemoteState {
        host_id: "win-1".into(),
        display_target: "win-box".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: cwd.map(str::to_string),
    });
    pane_id
}

#[test]
fn local_workspace_with_temporary_remote_pane_keeps_local_mention_root() {
    let mut state = remote_state_with_win_box();
    // 在本地工作区（ws 0）窗格上临时挂载 Connected 远程终端。
    let local_pane = connect_remote_ws_pane(&mut state, 0, Some("D:/project"));

    focus_prompt(&mut state);
    assert!(resolve_remote_mention_pane(&state).is_none());
    assert_eq!(state.prompt.remote_mention_status(), None);

    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let req = state
        .prompt
        .take_mention_scan_request()
        .expect("local workspace still scans local root");
    assert_eq!(req.local_root(), Some(&PathBuf::from("/local/ws")));

    // 临时远程窗格仍然享有 OSC 9;9 remote_cwd 追踪。
    feed_pane(&mut state, local_pane, b"\x1b]9;9;D:\\other\x07");
    assert_eq!(
        state.pane_anywhere(local_pane).expect("pane").remote_cwd(),
        Some("D:/other")
    );
}

#[test]
fn remote_workspace_tracks_osc_cwd_and_respects_prompt_pin() {
    let mut state = remote_state_with_win_box();
    let remote_pane = connect_remote_ws_pane(&mut state, 1, None);
    switch_workspace(&mut state, 1);

    // 钉住 Remote 工作区，然后切回本地工作区：Prompt `@` 必须继续面向 Remote！
    toggle_prompt_pin(&mut state);
    switch_workspace(&mut state, 0);
    assert_eq!(state.prompt_workspace(), 1);

    focus_prompt(&mut state);
    assert_eq!(
        state.prompt.remote_mention_status(),
        Some(RemoteMentionStatus::Connected)
    );
    assert_eq!(resolve_remote_mention_pane(&state), Some(remote_pane));

    // 远程终端通过 PowerShell OSC 9;9 上报切换到 D:/project。
    feed_pane(&mut state, remote_pane, b"\x1b]9;9;D:\\project\x07");
    assert_eq!(
        state.pane_anywhere(remote_pane).expect("pane").remote_cwd(),
        Some("D:/project")
    );

    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let MentionScanRequest::Remote {
        generation,
        host_id,
        os,
        base_dir,
        mount_prefix,
        max_depth,
    } = state
        .prompt
        .take_mention_scan_request()
        .expect("remote scan request")
    else {
        panic!("expected remote scan request");
    };
    assert_eq!(host_id, "win-1");
    assert_eq!(os, Some(RemoteOs::Windows));
    assert_eq!(base_dir.as_deref(), Some("D:/project"));
    assert_eq!(mount_prefix, "");
    assert_eq!(max_depth, 3);

    let prompt_id = state.prompt.id();
    apply_remote_mention_entries(
        &mut state,
        prompt_id,
        generation,
        "",
        Some("D:/project".into()),
        false,
        Ok(vec![MentionEntry {
            path: "src/main.rs".into(),
            is_directory: false,
        }]),
    );
    assert_eq!(
        state.prompt.mention().expect("panel open").items()[0].path,
        "src/main.rs"
    );

    // P1-2: 若远端工作区窗格被切连到另一台主机（host_id 不匹配），绝不作为当前工作区 `@` 扫描源。
    if let Some(pane) = state.pane_mut_anywhere(remote_pane) {
        pane.remote = Some(PaneRemoteState {
            host_id: "other-host".into(),
            display_target: "other".into(),
            status: PaneRemoteStatus::Connected,
            remote_cwd: Some("/srv/other".into()),
        });
    }
    sync_mention_root(&mut state);
    assert_eq!(resolve_remote_mention_pane(&state), None);
    assert_eq!(
        state.prompt.remote_mention_status(),
        Some(RemoteMentionStatus::Disconnected)
    );

    // 主机配置被移除后，同步上下文应进入 HostUnavailable。
    let _ = ParsedRemoteAddr {
        ip: IpAddr::V4(Ipv4Addr::new(192, 168, 210, 61)),
        port: 22,
    };
    state.remote_config.hosts.clear();
    sync_mention_root(&mut state);
    assert_eq!(
        state.prompt.remote_mention_status(),
        Some(RemoteMentionStatus::HostUnavailable)
    );
}
