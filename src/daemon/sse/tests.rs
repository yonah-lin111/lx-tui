//! 单元测试；仅测试构建编译。
use super::*;
use crate::daemon::protocol::{ClientTurnEnv, SessionRunStatus};
use crate::daemon::server::{DaemonServerConfig, start_server};

#[test]
fn fold_event_batch_merges_adjacent_part_deltas_and_replays_after_snapshot_seq() {
    let mk = |seq: u64, delta: &str, completed: Option<i64>| EventEnvelope {
        seq,
        timestamp_ms: 1000 + seq as i64,
        event: DaemonEvent::PartDelta {
            session_id: "s1".into(),
            generation: 1,
            assistant_message_id: "a1".into(),
            position: 0,
            kind: "text".into(),
            delta: delta.into(),
            completed_at_ms: completed,
        },
    };
    let replayed = replay_after_snapshot(
        2,
        vec![
            mk(1, "old", None),
            mk(2, "snap", None),
            mk(3, "hel", None),
            mk(4, "lo", Some(1004)),
            mk(5, " next", None),
        ],
    );
    // seq 1, 2 被丢弃；seq 3+4 合并为 "hello"；seq 4 已 completed 所以 seq 5 独立成帧。
    assert_eq!(replayed.len(), 2);
    match &replayed[0].event {
        DaemonEvent::PartDelta {
            delta,
            completed_at_ms,
            ..
        } => {
            assert_eq!(delta, "hello");
            assert_eq!(*completed_at_ms, Some(1004));
        }
        other => panic!("unexpected: {other:?}"),
    }
    assert_eq!(replayed[0].seq, 4);
    assert_eq!(replayed[1].seq, 5);
}

#[tokio::test]
async fn sse_subscriber_hydrates_active_and_receives_live_deltas() {
    let root = std::env::temp_dir().join(format!("lx-daemon-sse-sub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    let cfg = DaemonServerConfig {
        db_path: root.join("lx.db"),
        daemon_dir: root.join("daemon"),
        idle_timeout: Duration::from_secs(60),
        heartbeat_interval: Duration::from_secs(15),
        supervisor_tick: Duration::from_millis(50),
        attach_engine: false,
    };
    let running = start_server(cfg.clone())
        .await
        .expect("start")
        .expect("lock");
    let (_s, _c, _st) = running
        .coordinator
        .begin_run_with_reports(
            "sess-live".into(),
            "/ws".into(),
            "Live".into(),
            "u1".into(),
            "go".into(),
            Vec::new(),
            None,
            None,
            None,
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            Default::default(),
            false,
        )
        .expect("begin");

    let client =
        DaemonClient::with_service(cfg.db_path.clone(), running.info.clone()).expect("client");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let handle = spawn_sse_subscriber(client, tx, stop_rx);

    // 应先收到 Connected(active=[sess-live])。
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("connected")
        .expect("event");
    match first {
        DaemonClientEvent::Connected { active, .. } => {
            assert_eq!(active.sessions.len(), 1);
            assert_eq!(active.sessions[0].session_id, "sess-live");
            assert_eq!(active.sessions[0].status, SessionRunStatus::Running);
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    // 服务端连续推 2 个 PartDelta：客户端 10ms 批次折叠并收到合并结果。
    running
        .coordinator
        .apply_part_delta("sess-live", 0, "text", "foo ".into(), None);
    running
        .coordinator
        .apply_part_delta("sess-live", 0, "text", "bar".into(), None);

    let batch_ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("delta")
        .expect("event");
    match batch_ev {
        DaemonClientEvent::Events(list) => {
            let text: String = list
                .iter()
                .filter_map(|e| match &e.event {
                    DaemonEvent::PartDelta { delta, .. } => Some(delta.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(text, "foo bar");
        }
        other => panic!("expected Events, got {other:?}"),
    }

    let _ = stop_tx.send(true);
    let _ = handle.await;
    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sse_subscriber_detects_version_drift_with_cached_service() {
    let root = std::env::temp_dir().join(format!("lx-daemon-sse-drift-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    let cfg = DaemonServerConfig {
        db_path: root.join("lx.db"),
        daemon_dir: root.join("daemon"),
        idle_timeout: Duration::from_secs(60),
        heartbeat_interval: Duration::from_secs(15),
        supervisor_tick: Duration::from_millis(50),
        attach_engine: false,
    };
    let running = start_server(cfg.clone())
        .await
        .expect("start")
        .expect("lock");
    let mut stale_info = running.info.clone();
    stale_info.binary_fingerprint = "stale-different-fingerprint".into();

    let client = DaemonClient::with_service(cfg.db_path.clone(), stale_info).expect("client");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let handle = spawn_sse_subscriber(client, tx, stop_rx);

    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("connected")
        .expect("event");
    match first {
        DaemonClientEvent::Connected { version_drift, .. } => {
            assert!(
                version_drift,
                "cached ServiceInfo with mismatched binary_fingerprint must report version_drift"
            );
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    let _ = stop_tx.send(true);
    let _ = handle.await;
    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}
