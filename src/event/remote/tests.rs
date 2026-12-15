use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget, RemoteConnectDialog};
use crate::app::state::{
    AgentSessionBinding, AgentTitleOverride, AgentWorktreeBinding, AppState, PaneRemoteState,
    PaneRemoteStatus, PendingAgentLaunch,
};
use crate::app::toast::ToastKind;
use crate::config::remote::{ParsedRemoteAddr, RemoteHostConfig, RemoteSettings, save_remote_to};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::event::session;
use crate::remote::{RemoteConnectError, RemoteSshSession};
use crate::tiling::PaneId;

use super::{
    PaneSession, RemoteConnectManager, disconnect_remote_pane, handle_remote_connect_failed,
    handle_remote_connected, handle_remote_connected_with_config_path, handle_remote_session_exit,
};

fn temp_remote_config_path(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lx-tui-event-remote-{label}-{}-{seq}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir.join("remote.json")
}

fn dummy_remote_session(token: u64) -> (RemoteSshSession, Arc<AtomicBool>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let closed = Arc::new(AtomicBool::new(false));
    let task_closed = Arc::clone(&closed);
    let task = tokio::spawn(async move {
        while rx.recv().await.is_some() {}
        task_closed.store(true, Ordering::Release);
    });
    let session = RemoteSshSession::from_parts(tx, task, Arc::clone(&closed), (80, 24), token);
    (session, closed)
}

#[tokio::test]
async fn connect_failure_clears_connecting_and_preserves_local_pane() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut mgr = RemoteConnectManager::new();
    let cid = mgr.alloc_id();
    let task = tokio::spawn(async {});
    mgr.insert_with_id(pane, cid, task);

    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.10".into(),
        status: PaneRemoteStatus::Connecting { connect_id: cid },
        remote_cwd: None,
    });

    handle_remote_connect_failed(
        &mut state,
        &mut mgr,
        pane,
        cid,
        "ubuntu@192.168.1.10".into(),
        RemoteConnectError::AuthFailed,
    );

    let pane_state = state.pane_anywhere(pane).expect("pane");
    assert!(pane_state.remote.is_none());
    assert!(!pane_state.exited);
    let toast = state.toast.as_ref().expect("danger toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert!(toast.message.contains("authentication failed"));
}

#[tokio::test]
async fn connect_success_replaces_session_and_stale_connect_kills_late_session() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    // 1. 正常成功路径
    let cid = mgr.alloc_id();
    mgr.insert_with_id(pane, cid, tokio::spawn(async {}));
    let (session1, closed1) = dummy_remote_session(101);
    let addr = ParsedRemoteAddr {
        ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
        port: 22,
    };

    handle_remote_connected(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        pane,
        cid,
        "remote-1".into(),
        "ubuntu@192.168.1.10".into(),
        addr,
        None,
        session1,
    );

    assert!(sessions.get(&pane).is_some_and(PaneSession::is_remote));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .is_remote_connected()
    );
    assert!(!closed1.load(Ordering::Acquire));

    // 2. 过期 connect_id 回投必须立刻 kill 迟到会话，不能泄漏也不能覆盖当前会话
    let (late_session, late_closed) = dummy_remote_session(202);
    handle_remote_connected(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        pane,
        cid + 99,
        "remote-2".into(),
        "root@10.0.0.2".into(),
        addr,
        None,
        late_session,
    );
    assert!(late_closed.load(Ordering::Acquire));
    assert_eq!(sessions.get(&pane).map(PaneSession::token), Some(101));
}

#[tokio::test]
async fn disconnect_and_remote_exit_release_session_and_reset_pane() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    let (session, closed) = dummy_remote_session(55);
    sessions.insert(pane, PaneSession::Remote(session));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.10".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });

    assert!(disconnect_remote_pane(
        &mut state,
        &mut sessions,
        &mut mgr,
        pane
    ));
    assert!(closed.load(Ordering::Acquire));
    assert!(!sessions.contains_key(&pane));
    assert!(state.pane_anywhere(pane).expect("pane").remote.is_none());

    // 远端自然退出也会释放远程会话、清空 remote 状态并自动重起本地 shell
    let (session2, closed2) = dummy_remote_session(77);
    sessions.insert(pane, PaneSession::Remote(session2));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.10".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(handle_remote_session_exit(
        &mut state,
        &mut sessions,
        &mut mgr,
        &tx,
        None,
        pane,
        77
    ));
    assert!(closed2.load(Ordering::Acquire));
    assert!(state.pane_anywhere(pane).expect("pane").remote.is_none());
    // 已自动拉起新的本地 PTY（非 Remote）。
    assert!(sessions.get(&pane).is_some_and(|s| !s.is_remote()));
    for (_, mut s) in sessions.drain() {
        s.terminate(true);
    }
}

#[tokio::test]
async fn manager_prune_and_abort_all_cancel_inflight_tasks() {
    let mut mgr = RemoteConnectManager::new();
    let p1 = PaneId::alloc();
    let p2 = PaneId::alloc();

    let dropped1 = Arc::new(AtomicBool::new(false));
    let dropped2 = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(tokio::sync::Notify::new());

    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let d1 = Arc::clone(&dropped1);
    let r1 = Arc::clone(&ready);
    let t1 = tokio::spawn(async move {
        let _g = Guard(d1);
        r1.notify_one();
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    });
    ready.notified().await;
    let c1 = mgr.alloc_id();
    mgr.insert_with_id(p1, c1, t1);

    let d2 = Arc::clone(&dropped2);
    let r2 = Arc::clone(&ready);
    let t2 = tokio::spawn(async move {
        let _g = Guard(d2);
        r2.notify_one();
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    });
    ready.notified().await;
    let c2 = mgr.alloc_id();
    mgr.insert_with_id(p2, c2, t2);

    let mut live = HashSet::new();
    live.insert(p2);
    mgr.prune_to_live_panes(&live);
    assert_eq!(mgr.abort_all(), 1);

    for _ in 0..10 {
        if dropped1.load(Ordering::Acquire) && dropped2.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(dropped1.load(Ordering::Acquire));
    assert!(dropped2.load(Ordering::Acquire));
}

#[tokio::test]
async fn handle_remote_connected_clears_local_agent_selection_and_stale_pane_menu() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    {
        let pane_state = state.pane_mut_anywhere(pane).expect("pane");
        pane_state.cwd = Some(PathBuf::from("/tmp/local"));
        pane_state.cwd_label = Some("local".into());
        pane_state.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: Some("working".into()),
        });
        pane_state.terminal_agent_title =
            Some((AgentKind::Claude, AgentTitleOverride::custom("custom")));
        pane_state.pending_launch = Some(PendingAgentLaunch {
            command: "claude".into(),
            at: Instant::now() + Duration::from_secs(5),
        });
        pane_state.terminal_agent_command = Some("claude".into());
        pane_state.restoring_agent =
            Some((AgentKind::Claude, Instant::now() + Duration::from_secs(5)));
        pane_state.terminal_agent_exited = true;
        pane_state.terminal_agent_session = Some((
            AgentKind::Claude,
            AgentSessionBinding {
                session_id: "sess-1".into(),
                title: Some("t".into()),
                manual: false,
            },
        ));
        pane_state.terminal_agent_worktree = Some((
            AgentKind::Claude,
            AgentWorktreeBinding {
                path: PathBuf::from("/tmp/wt"),
                branch: Some("feat".into()),
                manual: false,
            },
        ));
        pane_state.terminal_agent_cwd = Some(PathBuf::from("/tmp/agent"));
        pane_state.terminal_session_cwd = Some(PathBuf::from("/tmp/session"));
        pane_state.terminal_agent_pid = Some(12345);
        pane_state.terminal_in_shell = true;
    }
    state.agent_last_working_at.insert(pane, Instant::now());
    state.terminal_selection = Some(pane);
    state.terminal_scroll_drag = Some((pane, 2));
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (4, 4),
        target: OverlayTarget::Pane {
            workspace: 0,
            tab: 0,
            pane,
        },
        commands: vec![MenuCommand::CopyPath],
        selected: 0,
        confirming: false,
        scroll: None,
    }));

    let cid = mgr.alloc_id();
    mgr.insert_with_id(pane, cid, tokio::spawn(async {}));
    let (session, _closed) = dummy_remote_session(303);
    let addr = ParsedRemoteAddr {
        ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
        port: 22,
    };

    handle_remote_connected(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        pane,
        cid,
        "remote-1".into(),
        "ubuntu@192.168.1.20".into(),
        addr,
        None,
        session,
    );

    let pane_state = state.pane_anywhere(pane).expect("pane");
    assert!(pane_state.is_remote_connected());
    assert!(pane_state.cwd.is_none());
    assert!(pane_state.cwd_label.is_none());
    assert!(pane_state.agent.is_none());
    assert!(pane_state.terminal_agent_title.is_none());
    assert!(pane_state.pending_launch.is_none());
    assert!(pane_state.terminal_agent_command.is_none());
    assert!(pane_state.restoring_agent.is_none());
    assert!(!pane_state.terminal_agent_exited);
    assert!(pane_state.terminal_agent_session.is_none());
    assert!(pane_state.terminal_agent_worktree.is_none());
    assert!(pane_state.terminal_agent_cwd.is_none());
    assert!(pane_state.terminal_session_cwd.is_none());
    assert!(pane_state.terminal_agent_pid.is_none());
    assert!(!pane_state.terminal_in_shell);
    assert!(!state.agent_last_working_at.contains_key(&pane));
    assert!(state.terminal_selection.is_none());
    assert!(state.terminal_scroll_drag.is_none());
    assert!(state.overlay.is_none());
}

#[tokio::test]
async fn handle_remote_connected_tofu_conflict_kills_new_session_and_keeps_existing_session() {
    let path = temp_remote_config_path("tofu-conflict");
    let settings = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw".into(),
            host_key_fingerprint: Some("SHA256:expected-existing-key".into()),
            ..Default::default()
        }],
    };
    save_remote_to(&path, &settings).expect("write remote config");

    let mut state = AppState::demo();
    state.remote_config = settings;
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    // 原有会话保持不动，模拟当前窗格正处于 Connecting 态。
    let (existing_session, existing_closed) = dummy_remote_session(11);
    sessions.insert(pane, PaneSession::Remote(existing_session));
    let cid = mgr.alloc_id();
    mgr.insert_with_id(pane, cid, tokio::spawn(async {}));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connecting { connect_id: cid },
        remote_cwd: None,
    });

    let (new_session, new_closed) = dummy_remote_session(22);
    let addr = ParsedRemoteAddr {
        ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
        port: 22,
    };

    handle_remote_connected_with_config_path(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        Some(&path),
        pane,
        cid,
        "remote-1".into(),
        "ubuntu@192.168.1.20".into(),
        addr,
        Some("SHA256:observed-different-key".into()),
        new_session,
    );

    assert!(new_closed.load(Ordering::Acquire));
    assert!(!existing_closed.load(Ordering::Acquire));
    assert_eq!(sessions.get(&pane).map(PaneSession::token), Some(11));
    assert!(state.pane_anywhere(pane).expect("pane").remote.is_none());
    let toast = state.toast.as_ref().expect("host key mismatch toast");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert!(toast.message.contains("host key changed"));

    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn handle_remote_session_exit_cancels_inflight_switch_clears_selection_and_closes_menu() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    let (session, closed) = dummy_remote_session(88);
    sessions.insert(pane, PaneSession::Remote(session));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    let switch_cid = mgr.alloc_id();
    mgr.insert_with_id(
        pane,
        switch_cid,
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }),
    );
    state.terminal_selection = Some(pane);
    state.terminal_scroll_drag = Some((pane, 3));
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (4, 4),
        target: OverlayTarget::Pane {
            workspace: 0,
            tab: 0,
            pane,
        },
        commands: vec![MenuCommand::DisconnectRemote],
        selected: 0,
        confirming: false,
        scroll: None,
    }));

    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(handle_remote_session_exit(
        &mut state,
        &mut sessions,
        &mut mgr,
        &tx,
        None,
        pane,
        88
    ));

    assert!(closed.load(Ordering::Acquire));
    assert!(mgr.is_empty());
    assert!(state.terminal_selection.is_none());
    assert!(state.terminal_scroll_drag.is_none());
    assert!(state.overlay.is_none());
    for (_, mut s) in sessions.drain() {
        s.terminate(true);
    }
}

#[tokio::test]
async fn handle_remote_connect_failed_ignores_closed_pane_without_toast() {
    let mut state = AppState::demo();
    let missing = PaneId::alloc();
    let mut mgr = RemoteConnectManager::new();
    let cid = mgr.alloc_id();
    mgr.insert_with_id(missing, cid, tokio::spawn(async {}));

    handle_remote_connect_failed(
        &mut state,
        &mut mgr,
        missing,
        cid,
        "ubuntu@192.168.1.20".into(),
        RemoteConnectError::Timeout,
    );

    assert!(mgr.is_empty());
    assert!(state.toast.is_none());
}

#[tokio::test]
async fn disconnect_clears_stale_remote_state_when_no_remote_session() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });

    assert!(!disconnect_remote_pane(
        &mut state,
        &mut sessions,
        &mut mgr,
        pane
    ));
    assert!(state.pane_anywhere(pane).expect("pane").remote.is_none());
}

#[tokio::test]
async fn restart_pane_pty_clears_remote_state_and_cancels_inflight_connect() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();

    let cid = mgr.alloc_id();
    mgr.insert_with_id(
        pane,
        cid,
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }),
    );
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connecting { connect_id: cid },
        remote_cwd: None,
    });
    state.effects.push(Effect::RestartPanePty { pane });

    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(session::apply_pty_effects_with_tracker(
        &mut state,
        &mut sessions,
        &tx,
        None,
        None,
        Some(&mut mgr),
    ));
    assert!(mgr.is_empty());
    assert!(state.pane_anywhere(pane).expect("pane").remote.is_none());
    for (_, mut s) in sessions.drain() {
        s.terminate(true);
    }
}

#[tokio::test]
async fn flush_pending_agent_launches_skips_remote_connected_pane() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();

    let (session, _closed) = dummy_remote_session(99);
    sessions.insert(pane, PaneSession::Remote(session));
    let now = Instant::now();
    {
        let pane_state = state.pane_mut_anywhere(pane).expect("pane");
        pane_state.remote = Some(PaneRemoteState {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            status: PaneRemoteStatus::Connected,
            remote_cwd: None,
        });
        pane_state.pending_launch = Some(PendingAgentLaunch {
            command: "claude".into(),
            at: now - Duration::from_secs(1),
        });
    }

    assert!(!session::flush_pending_agent_launches_at(
        &mut state,
        &mut sessions,
        now
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .pending_launch
            .is_some()
    );
}

#[test]
fn tiny_screen_click_closes_remote_connect_dialog() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.overlay = Some(Overlay::RemoteConnect(RemoteConnectDialog::new(
        0,
        0,
        pane,
        &RemoteSettings::default(),
        None,
    )));
    let _ = crate::event::handle_overlay_click(&mut state, Rect::new(0, 0, 2, 2), 0, 0);
    assert!(state.overlay.is_none());
}

#[tokio::test]
async fn remote_workspace_pane_failures_exits_and_disconnect_stay_disconnected_without_local_shell()
{
    use crate::app::state::{Workspace, WorkspaceRemote};

    let mut state = AppState::demo();
    state.workspaces[0].pty_active = false;
    let mut remote_ws = Workspace::single_remote(
        "ubuntu@192.168.1.20".into(),
        WorkspaceRemote {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            scope_key: PathBuf::from("remote://remote-1"),
            host_available: true,
        },
    );
    remote_ws.pty_active = true;
    let pane = remote_ws.root_pane().expect("remote pane");
    state.workspaces.push(remote_ws);
    state.active_workspace = 1;

    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();
    let (tx, _rx) = mpsc::unbounded_channel();

    // 1. 缺失主机配置：落入 Disconnected（不回落本机、不无限重连）。
    super::start_remote_connect(&mut state, &mut mgr, &tx, pane, "remote-1");
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .is_remote_disconnected()
    );
    state.effects.clear();
    session::reconcile_sessions_with_host(&mut state, &mut sessions, &tx, None);
    assert!(sessions.is_empty());
    assert!(state.effects.is_empty());

    // 2. 连接失败（AuthFailed）：落入 Disconnected。
    let cid = mgr.alloc_id();
    mgr.insert_with_id(pane, cid, tokio::spawn(async {}));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connecting { connect_id: cid },
        remote_cwd: None,
    });
    handle_remote_connect_failed(
        &mut state,
        &mut mgr,
        pane,
        cid,
        "ubuntu@192.168.1.20".into(),
        RemoteConnectError::AuthFailed,
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .is_remote_disconnected()
    );

    // 3. TOFU 指纹冲突：落入 Disconnected。
    let config_path = temp_remote_config_path("remote-ws-tofu-conflict");
    save_remote_to(
        &config_path,
        &RemoteSettings {
            hosts: vec![RemoteHostConfig {
                id: "remote-1".into(),
                name: String::new(),
                os: None,
                ip: "192.168.1.20".into(),
                username: "ubuntu".into(),
                password: "pw".into(),
                host_key_fingerprint: Some("SHA256:expected".into()),
                ..Default::default()
            }],
        },
    )
    .expect("save");
    let cid2 = mgr.alloc_id();
    mgr.insert_with_id(pane, cid2, tokio::spawn(async {}));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connecting { connect_id: cid2 },
        remote_cwd: None,
    });
    let (session_conflict, closed_conflict) = dummy_remote_session(55);
    handle_remote_connected_with_config_path(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        Some(&config_path),
        pane,
        cid2,
        "remote-1".into(),
        "ubuntu@192.168.1.20".into(),
        ParsedRemoteAddr {
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
            port: 22,
        },
        Some("SHA256:other".into()),
        session_conflict,
    );
    tokio::task::yield_now().await;
    assert!(closed_conflict.load(Ordering::Acquire));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .is_remote_disconnected()
    );

    // 4. 远端自然退出：保留最后屏幕输出、置 Disconnected、绝不启动本地 shell。
    let (remote_sess, remote_closed) = dummy_remote_session(77);
    sessions.insert(pane, PaneSession::Remote(remote_sess));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal
        .feed(b"last-remote-line\r\n");
    assert!(handle_remote_session_exit(
        &mut state,
        &mut sessions,
        &mut mgr,
        &tx,
        None,
        pane,
        77,
    ));
    tokio::task::yield_now().await;
    assert!(remote_closed.load(Ordering::Acquire));
    assert!(sessions.is_empty());
    let p = state.pane_anywhere(pane).expect("pane");
    assert!(p.is_remote_disconnected());
    assert!(
        p.terminal
            .tail_lines(24)
            .join("\n")
            .contains("last-remote-line")
    );

    // 5. 手动 DisconnectRemote：返回 false（不触发 reconcile），留在 Disconnected。
    let (remote_sess2, _) = dummy_remote_session(88);
    sessions.insert(pane, PaneSession::Remote(remote_sess2));
    state.pane_mut_anywhere(pane).expect("pane").remote = Some(PaneRemoteState {
        host_id: "remote-1".into(),
        display_target: "ubuntu@192.168.1.20".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    assert!(!disconnect_remote_pane(
        &mut state,
        &mut sessions,
        &mut mgr,
        pane
    ));
    assert!(sessions.is_empty());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .is_remote_disconnected()
    );
}

#[tokio::test]
async fn handle_remote_connected_resolves_latest_display_target_and_syncs_after_tofu_save() {
    use crate::app::state::{Workspace, WorkspaceRemote};

    let path = temp_remote_config_path("tofu-save-sync");
    // 磁盘配置已由外部更新为自定义名 `prod-box`，内存旧快照仍为 `ubuntu@192.168.1.20`。
    let disk_settings = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "remote-1".into(),
            name: "prod-box".into(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    save_remote_to(&path, &disk_settings).expect("write disk remote config");

    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let remote_ws = Workspace::single_remote(
        "ubuntu@192.168.1.20".into(),
        WorkspaceRemote {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            scope_key: PathBuf::from("remote://remote-1"),
            host_available: true,
        },
    );
    let pane = remote_ws.root_pane().expect("remote pane");
    state.workspaces.push(remote_ws);
    state.active_workspace = 1;

    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
    let mut mgr = RemoteConnectManager::new();
    let cid = mgr.alloc_id();
    mgr.insert_with_id(pane, cid, tokio::spawn(async {}));

    let (session, _closed) = dummy_remote_session(404);
    let addr = ParsedRemoteAddr {
        ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)),
        port: 22,
    };
    handle_remote_connected_with_config_path(
        &mut state,
        &mut sessions,
        &mut mgr,
        None,
        Some(&path),
        pane,
        cid,
        "remote-1".into(),
        "ubuntu@192.168.1.20".into(),
        addr,
        Some("SHA256:learned-key".into()),
        session,
    );

    // TOFU 回写 `Saved(updated)` 同步了工作区与窗格最新 `display_target`，Toast 也显示最新名称。
    assert_eq!(state.workspaces[1].name, "prod-box");
    assert_eq!(
        state.workspaces[1]
            .remote
            .as_ref()
            .map(|r| r.display_target.as_str()),
        Some("prod-box")
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.remote.as_ref())
            .map(|r| r.display_target.as_str()),
        Some("prod-box")
    );
    let toast = state.toast.as_ref().expect("connected toast");
    assert!(toast.message.contains("prod-box"), "{}", toast.message);

    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn start_remote_connect_early_error_cancels_inflight_and_preserves_workspace_display_target()
{
    use crate::app::state::{Workspace, WorkspaceRemote};

    let mut state = AppState::demo();
    let remote_ws = Workspace::single_remote(
        "lab-box".into(),
        WorkspaceRemote {
            host_id: "remote-1".into(),
            display_target: "lab-box".into(),
            scope_key: PathBuf::from("remote://remote-1"),
            host_available: true,
        },
    );
    let pane = remote_ws.root_pane().expect("remote pane");
    state.workspaces.push(remote_ws);
    state.active_workspace = 1;

    let mut mgr = RemoteConnectManager::new();
    let (tx, _rx) = mpsc::unbounded_channel();

    // 1. 缺失配置早退：取消旧在途连接，且在 pane.remote == None 时回退 WorkspaceRemote.display_target（非内部 host_id）。
    let old_cid = mgr.alloc_id();
    mgr.insert_with_id(
        pane,
        old_cid,
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }),
    );
    super::start_remote_connect(&mut state, &mut mgr, &tx, pane, "remote-1");
    assert!(
        mgr.is_empty(),
        "missing host config must cancel older inflight connect"
    );
    let remote = state
        .pane_anywhere(pane)
        .and_then(|p| p.remote.as_ref())
        .expect("disconnected remote state");
    assert_eq!(remote.display_target, "lab-box");
    assert!(matches!(
        remote.status,
        PaneRemoteStatus::Disconnected { .. }
    ));

    // 2. 地址非法早退：同样必须取消旧在途连接。
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "remote-1".into(),
            name: "lab-box".into(),
            os: None,
            ip: "not-an-ip".into(),
            username: "ubuntu".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let old_cid2 = mgr.alloc_id();
    mgr.insert_with_id(
        pane,
        old_cid2,
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }),
    );
    super::start_remote_connect(&mut state, &mut mgr, &tx, pane, "remote-1");
    assert!(
        mgr.is_empty(),
        "invalid remote address must cancel older inflight connect"
    );

    // 3. mark_remote_workspace_pane_disconnected 在 pane.remote == None 时也优先使用 WorkspaceRemote.display_target。
    state.pane_mut_anywhere(pane).expect("pane").remote = None;
    super::mark_remote_workspace_pane_disconnected(&mut state, pane, None);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.remote.as_ref())
            .map(|r| r.display_target.as_str()),
        Some("lab-box")
    );
}
