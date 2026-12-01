use std::time::{Duration, Instant};

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::state::{AppState, PaneKind, PaneRemoteState, PaneRemoteStatus, PaneView};
use crate::app::update::{
    activate_menu, apply_overlay_key, apply_overlay_paste, clear_remote_connect_query,
    open_pane_menu, open_remote_connect_dialog, remote_connect_double_click,
    set_remote_connect_selection,
};
use crate::config::remote::{RemoteHostConfig, RemoteSettings};
use crate::tiling::PaneId;

fn sample_settings() -> RemoteSettings {
    RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "remote-1".into(),
                ip: "192.168.1.20".into(),
                username: "ubuntu".into(),
                password: "pw1".into(),
                host_key_fingerprint: None,
            },
            RemoteHostConfig {
                id: "remote-2".into(),
                ip: "192.168.211.135".into(),
                username: "admin".into(),
                password: "pw2".into(),
                host_key_fingerprint: None,
            },
            RemoteHostConfig {
                id: "remote-3".into(),
                ip: "10.0.0.8:2222".into(),
                username: "dev".into(),
                password: "pw3".into(),
                host_key_fingerprint: None,
            },
        ],
    }
}

#[test]
fn open_dialog_snapshots_hosts_and_highlights_connected_host() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-2".into(),
        display_target: "admin@192.168.211.135".into(),
        status: PaneRemoteStatus::Connected,
    });

    open_remote_connect_dialog(&mut state, 0, 0, pane);
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        panic!("expected RemoteConnect overlay");
    };
    assert_eq!(dialog.rows.len(), 3);
    assert_eq!(dialog.selected, 1);
    assert!(dialog.rows[1].connected);
    assert_eq!(dialog.rows[2].port, 2222);
}

#[test]
fn search_filter_clear_and_enter_emit_connect_effect() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);

    // 粘贴过滤词 `211` 仅命中 remote-2。
    assert!(apply_overlay_paste(&mut state, "211"));
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        panic!("expected dialog");
    };
    assert_eq!(dialog.filtered_indices(), vec![1]);
    assert_eq!(
        dialog.selected_host().map(|h| h.id.as_str()),
        Some("remote-2")
    );

    // Clear 清空搜索词并保持弹窗打开。
    assert!(clear_remote_connect_query(&mut state));
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open after clear");
    };
    assert_eq!(dialog.filtered_indices(), vec![0, 1, 2]);
    assert_eq!(dialog.selected, 0);

    // 下移选中 remote-3（向下 2 次），回车发起连接。
    apply_overlay_key(&mut state, OverlayKey::Down);
    apply_overlay_key(&mut state, OverlayKey::Down);
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(
        state.effects,
        vec![Effect::ConnectRemoteHost {
            pane,
            host_id: "remote-3".into(),
        }]
    );
}

#[test]
fn enter_with_empty_or_unmatched_list_keeps_dialog_open() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);

    apply_overlay_paste(&mut state, "not-found-ip");
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(matches!(state.overlay, Some(Overlay::RemoteConnect(_))));
    assert!(state.effects.is_empty());

    // Esc 关闭弹窗。
    apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
}

#[test]
fn double_click_window_detects_same_row_and_resets() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);

    let now = Instant::now();
    assert!(set_remote_connect_selection(&mut state, 1));
    assert!(!remote_connect_double_click(&mut state, 1, now));
    assert!(remote_connect_double_click(
        &mut state,
        1,
        now + Duration::from_millis(120)
    ));
    // 三击不再立即触发双击。
    assert!(!remote_connect_double_click(
        &mut state,
        1,
        now + Duration::from_millis(180)
    ));
}

#[test]
fn commit_for_missing_pane_closes_dialog_without_effect() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);
    if let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() {
        dialog.pane = PaneId::alloc();
    }
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert!(state.effects.is_empty());
}

#[test]
fn remote_pane_menu_shows_disconnect_and_hides_local_path_commands() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/ws"));
    let pane = state.active_tab().layout.focus();
    let pane_state = state.pane_mut_anywhere(pane).expect("pane");
    pane_state.cwd = Some(std::path::PathBuf::from("/tmp/other"));
    pane_state.remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
    });

    open_pane_menu(&mut state, pane, (4, 4));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected pane menu");
    };
    assert!(menu.commands.contains(&MenuCommand::RemoteTerminal));
    assert!(menu.commands.contains(&MenuCommand::DisconnectRemote));
    assert!(!menu.commands.contains(&MenuCommand::SwitchToWorkspaceCwd));
    assert!(
        !menu
            .commands
            .contains(&MenuCommand::SyncWorkspaceToTerminalCwd)
    );
    assert!(!menu.commands.contains(&MenuCommand::CopyPath));

    // 行内二次确认 DisconnectRemote。
    let idx = menu
        .commands
        .iter()
        .position(|cmd| *cmd == MenuCommand::DisconnectRemote)
        .expect("disconnect command");
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = idx;
    }
    activate_menu(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if m.confirming
    ));
    assert!(state.effects.is_empty());

    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.effects, vec![Effect::DisconnectRemoteHost { pane }]);
}

#[test]
fn non_terminal_or_lx_pane_hides_remote_menu_and_blocks_dialog_and_commit() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();

    // Lx 视图窗格右键菜单不应展示 RemoteTerminal，且不能打开弹窗。
    state.pane_mut_anywhere(pane).expect("pane").view = PaneView::Lx;
    open_pane_menu(&mut state, pane, (4, 4));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected pane menu");
    };
    assert!(!menu.commands.contains(&MenuCommand::RemoteTerminal));
    state.overlay = None;

    open_remote_connect_dialog(&mut state, 0, 0, pane);
    assert!(state.overlay.is_none());

    // 打开弹窗后若窗格切换为非终端，提交时关闭弹窗且不发射连接效应。
    state.pane_mut_anywhere(pane).expect("pane").view = PaneView::Terminal;
    open_remote_connect_dialog(&mut state, 0, 0, pane);
    assert!(matches!(state.overlay, Some(Overlay::RemoteConnect(_))));
    state.pane_mut_anywhere(pane).expect("pane").kind = PaneKind::Placeholder;
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert!(state.effects.is_empty());
}

#[test]
fn stale_pane_menu_local_actions_bail_out_when_pane_becomes_remote_connected() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/ws"));
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").cwd = Some(std::path::PathBuf::from("/tmp/other"));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
    });

    // 模拟连接前打开的陈旧菜单包含本地路径命令：激活时必须全部静默跳过。
    for (command, confirming) in [
        (MenuCommand::SwitchToWorkspaceCwd, false),
        (MenuCommand::SyncWorkspaceToTerminalCwd, true),
        (MenuCommand::CopyPath, false),
    ] {
        state.overlay = Some(Overlay::Menu(Menu {
            anchor: (4, 4),
            target: OverlayTarget::Pane {
                workspace: 0,
                tab: 0,
                pane,
            },
            commands: vec![command],
            selected: 0,
            confirming,
            scroll: None,
        }));
        let written = activate_menu(&mut state);
        assert!(written.is_none(), "{command:?} must not write cd to remote");
        assert!(
            state.effects.is_empty(),
            "{command:?} must not emit local effect on remote pane"
        );
    }
}

#[test]
fn refresh_hosts_preserves_query_clamps_selection_viewport_and_clears_last_click() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);

    assert!(apply_overlay_paste(&mut state, "192"));
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        panic!("expected dialog");
    };
    dialog.selected = 1;
    dialog.viewport = Some(1);
    dialog.scroll_drag = Some(2);
    dialog.last_click = Some((1, Instant::now()));

    let shrunk = RemoteSettings {
        hosts: vec![sample_settings().hosts[0].clone()],
    };
    dialog.refresh_hosts(&shrunk, Some("remote-1"));
    assert_eq!(dialog.query.text(), "192");
    assert_eq!(dialog.filtered_indices(), vec![0]);
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.viewport, Some(0));
    assert!(dialog.scroll_drag.is_none());
    assert!(dialog.last_click.is_none());
    assert!(dialog.rows[0].connected);

    dialog.refresh_hosts(&RemoteSettings::default(), None);
    assert_eq!(dialog.query.text(), "192");
    assert!(dialog.filtered_indices().is_empty());
    assert_eq!(dialog.selected, 0);
    assert!(dialog.viewport.is_none());
}

#[test]
fn scroll_and_set_viewport_ignore_zero_visible() {
    let mut state = AppState::demo();
    state.remote_config = sample_settings();
    let pane = state.active_tab().layout.focus();
    open_remote_connect_dialog(&mut state, 0, 0, pane);

    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        panic!("expected dialog");
    };
    assert!(!dialog.scroll_viewport(1, 0, 0));
    assert!(!dialog.set_viewport(2, 0));
    assert!(dialog.viewport.is_none());
}
