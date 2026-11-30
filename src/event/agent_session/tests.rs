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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_v6_real_spawn_blocking_panic_resets_tracker_and_restores_next_deadline() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo/live".to_string(), AgentKind::OpenCode), 5_000);

    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
    }

    let mut tracker = AgentSessionTracker {
        inflight_sync: true,
        sync_generation: 11,
        last_seen_ts: initial.clone(),
        ..Default::default()
    };
    assert!(
        tracker.next_deadline(&state).is_none(),
        "inflight_sync=true 时调度器暂停下一次轮询"
    );

    // 真实在 Tokio 阻塞线程池上触发 panic，验证跨线程 unwind 仍经 Drop 回投事件并恢复调度。
    let guard = SyncCompletionGuard::new(tx, 11, initial.clone());
    let handle = tokio::task::spawn_blocking(move || {
        let _active = guard;
        panic!("real blocking worker panic");
    });
    assert!(handle.await.is_err(), "spawn_blocking 任务应以 panic 结束");

    let event = rx.recv().await.expect("跨线程 unwind 必须回投同步事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应收到 AgentSessionSynced");
    };
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    assert!(
        !tracker.inflight_sync,
        "跨线程 panic 后 inflight_sync 必须复位"
    );
    assert_eq!(tracker.last_seen_ts, initial);
    assert!(
        tracker.next_deadline(&state).is_some(),
        "复位后调度器必须恢复下一次自动同步"
    );
}
