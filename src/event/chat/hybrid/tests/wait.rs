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

#[tokio::test]
async fn wait_all_filters_delivered_idle_and_reincludes_on_send_or_undelivered_terminal() {
    let fixture = HybridFixture::new("wait-filter-lifecycle");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. spawn 首轮完成但尚未 wait：空 targets wait 应纳入并交付首轮结果。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Filter worker".into(),
            task: "normal".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };

    // 放任首轮在后台跑完进入 Idle（此时尚未调用 wait，wait_result_delivered == false）。
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while streams.hybrid.runs.get(&agent_id).map(|h| h.status) != Some(ExternalAgentStatus::Idle)
        && tokio::time::Instant::now() < deadline
    {
        if let Some(ev) = rx.recv().await {
            dispatch_test_event(&mut state, &mut streams, &persistence, ev);
        }
    }
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.status),
        Some(ExternalAgentStatus::Idle)
    );
    assert!(
        !streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .wait_result_delivered
    );
    assert!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&agent_id)
            .expect("ui run")
            .wait_pending_delivery
    );

    // 首次空 targets wait 必须立即领取该未交付的 Idle 结果，随后标记已交付。
    let first_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("first wait");
    match first_wait {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, agent_id);
            assert_eq!(agents[0].status, "idle");
            assert_eq!(agents[0].report.as_deref(), Some("report: task complete"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .wait_result_delivered
    );
    assert!(
        !state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&agent_id)
            .expect("ui run")
            .wait_pending_delivery
    );

    // 2. 交付后二次空 targets wait 必须过滤该旧 Idle 实例并返回空列表。
    let second_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("second wait");
    assert!(matches!(
        second_wait,
        HybridOutcome::Waited {
            timed_out: false,
            ref agents,
            ..
        } if agents.is_empty()
    ));

    // 显式指定 targets 仍可随时查询已交付的旧实例。
    let explicit_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("explicit wait");
    assert!(matches!(
        explicit_wait,
        HybridOutcome::Waited { ref agents, .. }
            if agents.len() == 1 && agents[0].agent_id == agent_id
    ));

    // 3. close 后仅 resume 到 Idle（未 send）：空 targets wait 仍不纳入。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Close {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("close");
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Resume {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("resume");
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("resumed handle")
            .wait_result_delivered
    );
    let wait_after_resume = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait after resume");
    assert!(matches!(
        wait_after_resume,
        HybridOutcome::Waited { ref agents, .. } if agents.is_empty()
    ));

    // 4. resume 后调用 send 启动新轮次：空 targets wait 立即重新纳入并拿到新报告，再次 wait 又过滤。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "followup:woken".into(),
        },
    )
    .await
    .expect("send after resume");
    let wait_after_send = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait after send");
    match wait_after_send {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, agent_id);
            assert_eq!(
                agents[0].report.as_deref(),
                Some("loaded=ses_mock_1:ack=woken")
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    let wait_after_send_again = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait after send again");
    assert!(matches!(
        wait_after_send_again,
        HybridOutcome::Waited { ref agents, .. } if agents.is_empty()
    ));

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn wait_all_delivers_failed_and_interrupted_once_then_filters_them() {
    let fixture = HybridFixture::new("wait-filter-terminal");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 启动一个运行中实例并用用户停止产生 Interrupted 终态：首次空 targets wait 交付一次，二次过滤。
    let spawned_stop = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Stop target".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned {
        agent_id: stopped_id,
        ..
    } = spawned_stop
    else {
        panic!("expected Spawned");
    };
    assert!(handle_stop_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        Some(&stopped_id),
    ));
    assert!(
        streams
            .hybrid
            .undelivered_terminal_runs
            .contains_key(&stopped_id)
    );
    assert!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&stopped_id)
            .expect("stopped ui run")
            .wait_pending_delivery
    );

    let wait_stopped = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait stopped");
    match wait_stopped {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, stopped_id);
            assert_eq!(agents[0].status, "stopped");
            assert!(agents[0].stopped_by_user);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        !streams
            .hybrid
            .undelivered_terminal_runs
            .contains_key(&stopped_id)
    );
    assert!(
        !state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&stopped_id)
            .expect("stopped ui run")
            .wait_pending_delivery
    );

    // 再次空 targets wait 返回空；显式 targets 仍能查到历史记录。
    let wait_empty = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait empty after stopped delivered");
    assert!(matches!(
        wait_empty,
        HybridOutcome::Waited { ref agents, .. } if agents.is_empty()
    ));
    let wait_explicit_stopped = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![stopped_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("explicit wait stopped");
    assert!(matches!(
        wait_explicit_stopped,
        HybridOutcome::Waited { ref agents, .. }
            if agents.len() == 1 && agents[0].agent_id == stopped_id
    ));

    // 2. 启动实例并模拟 TurnFinished(Err) 落入 Failed 终态：同样交付一次后过滤。
    let spawned_fail = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Fail target".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn fail");
    let HybridOutcome::Spawned {
        agent_id: failed_id,
        ..
    } = spawned_fail
    else {
        panic!("expected Spawned");
    };
    let fail_turn_id = streams
        .hybrid
        .runs
        .get(&failed_id)
        .expect("fail handle")
        .turn_id;
    assert!(handle_acp_event(
        &mut state,
        &mut streams,
        &persistence,
        HybridAcpEvent::TurnFinished {
            pane: key.pane,
            parent_session: key.session.clone(),
            agent_id: failed_id.clone(),
            turn_id: fail_turn_id,
            result: Err("boom".into()),
        },
    ));
    assert!(
        streams
            .hybrid
            .undelivered_terminal_runs
            .contains_key(&failed_id)
    );

    // 重新加载外部实例列表时，未交付终态视图必须保持 wait_pending_delivery = true。
    assert!(handle_load_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
    ));
    assert!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&failed_id)
            .expect("failed ui run")
            .wait_pending_delivery
    );
    assert!(
        !state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(&stopped_id)
            .expect("already delivered ui run")
            .wait_pending_delivery
    );

    let wait_failed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait failed");
    match wait_failed {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, failed_id);
            assert_eq!(agents[0].status, "failed");
            assert_eq!(agents[0].error.as_deref(), Some("boom"));
        }
        other => panic!("unexpected {other:?}"),
    }
    let wait_failed_again = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait failed again");
    assert!(matches!(
        wait_failed_again,
        HybridOutcome::Waited { ref agents, .. } if agents.is_empty()
    ));

    // 3. Running 实例超时返回时不得误标已交付，后续 wait 仍能继续等待直至完成。
    let spawned_slow = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Timeout target".into(),
            task: "slow:0.25".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn slow");
    let HybridOutcome::Spawned {
        agent_id: slow_id, ..
    } = spawned_slow
    else {
        panic!("expected Spawned");
    };
    let wait_timeout = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 40,
        },
    )
    .await
    .expect("wait timeout");
    assert!(matches!(
        wait_timeout,
        HybridOutcome::Waited { timed_out: true, ref agents, .. }
            if agents.len() == 1 && agents[0].agent_id == slow_id && agents[0].status == "running"
    ));
    let wait_finish = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait finish");
    assert!(matches!(
        wait_finish,
        HybridOutcome::Waited { timed_out: false, ref agents, .. }
            if agents.len() == 1 && agents[0].agent_id == slow_id && agents[0].status == "idle"
    ));

    shutdown_all_for_exit(&mut streams, None).await;
}
