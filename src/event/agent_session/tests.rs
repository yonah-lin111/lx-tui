//! 后台会话同步兜底守卫与单飞行状态复位测试。

use super::*;

#[test]
fn sync_completion_guard_resets_inflight_sync_and_preserves_baseline_on_unwind() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo".to_string(), AgentKind::OpenCode), 1_000);

    let mut tracker = AgentSessionTracker {
        inflight_sync: true,
        sync_generation: 7,
        last_seen_ts: initial.clone(),
        ..Default::default()
    };

    let guard = SyncCompletionGuard::new(tx, 7, initial.clone());
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _active_guard = guard;
        panic!("simulated background discovery panic");
    }));
    assert!(outcome.is_err(), "模拟后台任务异常 unwind");

    let event = rx.try_recv().expect("unwind 后必须回投兜底同步事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应回投 AgentSessionSynced 事件");
    };
    assert_eq!(generation, 7);
    assert!(updates.is_empty());
    assert_eq!(last_seen_ts, initial);

    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    assert!(
        !tracker.inflight_sync,
        "inflight_sync 必须复位，不得永久卡死"
    );
    assert_eq!(tracker.last_seen_ts, initial, "原始时间戳基线不得被污染");
    assert!(rx.try_recv().is_err(), "不得重复发送事件");
}

#[test]
fn sync_completion_guard_finish_sends_single_normal_event_without_duplicate_fallback() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo".to_string(), AgentKind::OpenCode), 1_000);
    let mut next = initial.clone();
    next.insert(("/repo".to_string(), AgentKind::OpenCode), 2_000);

    let guard = SyncCompletionGuard::new(tx, 3, initial);
    guard.finish(Vec::new(), next.clone());

    let event = rx.try_recv().expect("正常完成应发送一次事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应为 AgentSessionSynced");
    };
    assert_eq!(generation, 3);
    assert!(updates.is_empty());
    assert_eq!(last_seen_ts, next);
    assert!(
        rx.try_recv().is_err(),
        "finish 消费后 Drop 不得再补发兜底事件"
    );
}
