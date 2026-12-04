//! Hybrid 外部 Agent 等待（`all` / `any` / 超时 / Esc 取消）与停止清理效应测试。

use std::time::Duration;

use tokio::sync::{oneshot, watch};

use super::super::*;
use super::{HybridFixture, dispatch_test_event, run_op, setup_harness};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{HybridOp, HybridOutcome};
use crate::event::chat::pump_chat_streams;

#[tokio::test]
async fn wait_timeout_and_parent_cancel_abort_immediately() {
    let fixture = HybridFixture::new("wait-cancel");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Slow worker".into(),
            task: "slow:1.5".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn slow");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    // 短超时应返回 timed_out = true 且保持 running。
    let timed_out_res = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 80,
        },
    )
    .await
    .expect("wait timeout ok");
    match timed_out_res {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(timed_out);
            assert_eq!(agents[0].status, "running");
        }
        other => panic!("unexpected {other:?}"),
    }

    // 父轮 Esc 取消信号应立即中止 wait 并返回 HostError::Cancelled，而不杀掉外部子进程。
    let (cancel_tx, _cancel_rx) = watch::channel(false);
    streams.cancels.insert(key.clone(), cancel_tx.clone());
    let (wait_reply_tx, mut wait_reply_rx) = oneshot::channel();
    handle_hybrid_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        "call-wait-cancel",
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 10_000,
        },
        wait_reply_tx,
    );
    let _ = cancel_tx.send(true);
    let wait_err = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(res) = wait_reply_rx.try_recv() {
                return res;
            }
            if let Some(ev) = rx.recv().await {
                dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    })
    .await
    .expect("cancel wait should resolve immediately");
    assert_eq!(wait_err, Err(HostError::Cancelled));
    assert!(streams.hybrid.runs.contains_key(&agent_id));

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn wait_any_returns_on_first_completion_and_stop_cancel_effects_kill_children() {
    let fixture = HybridFixture::new("wait-any-stop-cancel");
    let (mut state, key, persistence, mut streams, tx, mut rx) = setup_harness(&fixture);

    // 启动两个运行中外部实例：一个 50ms 完成，一个 2s 慢任务。
    let fast = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Fast".into(),
            task: "slow:0.05".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn fast");
    let fast_id = match fast {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    let slow = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Slow".into(),
            task: "slow:2.0".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn slow");
    let slow_id = match slow {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    // WaitMode::Any 必须在 fast 完成时立刻返回（无需等待 2.0s 的 slow）。
    let waited_any = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![fast_id.clone(), slow_id.clone()],
            mode: WaitMode::Any,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait any");
    match waited_any {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 2);
            assert_eq!(agents[0].status, "idle");
            assert_eq!(agents[0].report.as_deref(), Some("slow finished"));
            assert_eq!(agents[1].status, "running");
        }
        other => panic!("unexpected {other:?}"),
    }

    // 通过 Effect::StopExternalAgents 停止仍在运行的 slow 实例并校验进程组被收割。
    let slow_pid = streams
        .hybrid
        .runs
        .get(&slow_id)
        .and_then(|h| h.client.pid())
        .expect("slow pid");
    state
        .effects
        .push(crate::app::effects::Effect::StopExternalAgents {
            pane: key.pane,
            session_id: key.session.clone(),
            agent_id: Some(slow_id.clone()),
        });
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));
    assert!(!streams.hybrid.runs.contains_key(&slow_id));
    let fast_pid = streams
        .hybrid
        .runs
        .get(&fast_id)
        .and_then(|h| h.client.pid())
        .expect("fast pid");
    if slow_pid != fast_pid {
        for _ in 0..40 {
            if !crate::platform::process_group_has_members(slow_pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!crate::platform::process_group_has_members(slow_pid));
    } else {
        // fast 与 slow 复用同一共享 ACP 子进程：仅停止 slow 时进程必须为 fast 保持存活。
        assert!(crate::platform::process_group_has_members(fast_pid));
    }
    let slow_db = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &slow_id)
        .expect("db")
        .expect("record");
    assert_eq!(slow_db.status, "interrupted");

    // 通过 Effect::CancelExternalAgents 清理剩余 idle 实例（fast），共享进程租约归零后应干净退出。
    state
        .effects
        .push(crate::app::effects::Effect::CancelExternalAgents {
            pane: Some(key.pane),
            session_id: key.session.clone(),
            agent_id: None,
        });
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));
    assert!(streams.hybrid.runs.is_empty());
    for _ in 0..40 {
        if !crate::platform::process_group_has_members(fast_pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!crate::platform::process_group_has_members(fast_pid));
    let fast_db = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &fast_id)
        .expect("db")
        .expect("record");
    assert_eq!(fast_db.status, "cancelled");
}
