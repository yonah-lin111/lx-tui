use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use tokio::sync::mpsc;

use crate::app::state::{AppState, PaneRemoteState, PaneRemoteStatus};
use crate::app::toast::ToastKind;
use crate::config::remote::ParsedRemoteAddr;
use crate::remote::{RemoteConnectError, RemoteSshSession};
use crate::tiling::PaneId;

use super::{
    PaneSession, RemoteConnectManager, disconnect_remote_pane, handle_remote_connect_failed,
    handle_remote_connected, handle_remote_session_exit,
};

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
    });
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(handle_remote_session_exit(
        &mut state,
        &mut sessions,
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
