//! 单元测试；仅测试构建编译。
use super::*;

#[tokio::test]
async fn fanout_delivers_in_order_and_evicts_slow_subscriber() {
    let feed = EventFeed::with_capacity(2);
    let (mut fast, connected_fast) = feed.subscribe(42, "v1");
    let (mut slow, _connected_slow) = feed.subscribe(42, "v1");
    assert_eq!(feed.subscriber_count(), 2);

    let parsed = decode_sse_data(connected_fast.trim()).expect("connected frame");
    assert!(matches!(
        parsed.event,
        DaemonEvent::ServerConnected {
            daemon_pid: 42,
            current_seq: 0,
            ..
        }
    ));

    // 连续发布 3 条：容量为 2 的 slow 不消费会被踢出，fast 及时消费全部收到。
    let s1 = feed.publish(DaemonEvent::SessionDeleted {
        session_id: "s1".into(),
        workspace: "/w".into(),
    });
    let f1 = fast.recv().await.expect("f1");
    assert_eq!(decode_sse_data(f1.trim()).expect("d1").seq, s1);

    let s2 = feed.publish(DaemonEvent::SessionDeleted {
        session_id: "s2".into(),
        workspace: "/w".into(),
    });
    let f2 = fast.recv().await.expect("f2");
    assert_eq!(decode_sse_data(f2.trim()).expect("d2").seq, s2);

    let s3 = feed.publish(DaemonEvent::SessionDeleted {
        session_id: "s3".into(),
        workspace: "/w".into(),
    });
    let f3 = fast.recv().await.expect("f3");
    assert_eq!(decode_sse_data(f3.trim()).expect("d3").seq, s3);

    // slow 在第 3 条满队时被移除，读完缓冲的 2 条后立即收到 EOF (None)。
    assert_eq!(feed.subscriber_count(), 1);
    assert!(slow.recv().await.is_some());
    assert!(slow.recv().await.is_some());
    assert!(slow.recv().await.is_none());

    drop(fast);
    assert_eq!(feed.subscriber_count(), 0);
}

#[test]
fn sanitized_client_env_strips_terminal_private_vars() {
    let env = super::super::protocol::capture_sanitized_client_env();
    assert!(!env.contains_key("TMUX_PANE"));
    assert!(!env.contains_key("LX_TUI_PANE"));
}
