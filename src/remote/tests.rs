use std::net::{IpAddr, Ipv4Addr};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use tokio::sync::mpsc;

use crate::config::remote::ParsedRemoteAddr;

use super::client::HostKeyState;
use super::{RemoteCommand, RemoteConnectTarget, RemoteSshSession};

#[test]
fn connect_target_debug_redacts_password() {
    let target = RemoteConnectTarget {
        addr: ParsedRemoteAddr {
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 22,
        },
        username: "ubuntu".into(),
        password: "VerySecretPassword!".into(),
        expected_fingerprint: None,
        cols: 80,
        rows: 24,
    };
    let rendered = format!("{target:?}");
    assert!(!rendered.contains("VerySecretPassword!"));
    assert!(rendered.contains("[REDACTED]"));
}

#[test]
fn host_key_state_enforces_tofu_match_and_mismatch() {
    // 1. 首次连接学习指纹
    let mut first = HostKeyState::new(None);
    assert!(first.verify_observed("SHA256:aaa".into()));
    assert_eq!(first.learned_fingerprint().as_deref(), Some("SHA256:aaa"));
    assert!(first.take_mismatch().is_none());

    // 2. 已有指纹且一致：放行，不重复学习
    let mut matched = HostKeyState::new(Some("SHA256:aaa".into()));
    assert!(matched.verify_observed("SHA256:aaa".into()));
    assert!(matched.learned_fingerprint().is_none());
    assert!(matched.take_mismatch().is_none());

    // 3. 已有指纹但不一致：拒绝并记录偏差
    let mut changed = HostKeyState::new(Some("SHA256:aaa".into()));
    assert!(!changed.verify_observed("SHA256:bbb".into()));
    assert!(changed.learned_fingerprint().is_none());
    assert_eq!(
        changed.take_mismatch(),
        Some(("SHA256:aaa".into(), "SHA256:bbb".into()))
    );
}

#[tokio::test]
async fn session_write_resize_dedupe_and_shutdown_release_task() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let closed = Arc::new(AtomicBool::new(false));
    let task_closed = Arc::clone(&closed);
    let task = tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            if cmd == RemoteCommand::Disconnect {
                break;
            }
        }
        task_closed.store(true, Ordering::Release);
    });

    let mut session = RemoteSshSession::from_parts(tx, task, Arc::clone(&closed), (80, 24), 42);
    assert_eq!(session.token(), 42);
    session.write(b"ls\n").expect("write succeeds");
    // 同尺寸 resize 不发送命令，变化尺寸发送命令
    session.resize(80, 24).expect("same size no-op");
    session.resize(120, 40).expect("new size forwarded");

    session.shutdown().await;
    assert!(closed.load(Ordering::Acquire));
    assert!(session.is_task_finished());
    assert!(session.write(b"after").is_err());
}

#[tokio::test]
async fn session_drop_aborts_hung_task_and_sets_closed() {
    let (tx, mut rx) = mpsc::unbounded_channel::<RemoteCommand>();
    let closed = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_ref = Arc::clone(&cancelled);

    struct DropGuard(Arc<AtomicBool>);
    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let started_tx = Arc::clone(&started);
    let task = tokio::spawn(async move {
        let _guard = DropGuard(cancelled_ref);
        started_tx.notify_one();
        // 刻意忽略断开信号，模拟远端网络卡死
        while let Some(_cmd) = rx.recv().await {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });

    started.notified().await;
    let session = RemoteSshSession::from_parts(tx, task, Arc::clone(&closed), (80, 24), 7);
    drop(session);
    // 让 Tokio 调度器执行被 abort 任务的 Drop 清理
    for _ in 0..10 {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(closed.load(Ordering::Acquire));
    assert!(cancelled.load(Ordering::Acquire));
}
