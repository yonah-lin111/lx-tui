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
            interrupt: false,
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

#[tokio::test]
async fn drain_external_reports_auto_wakes_idle_parent_and_lists_running_siblings() {
    let fixture = HybridFixture::new("drain-external-auto-wake");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 启动两个外部代理：一个长跑（hold），一个很快完成（normal）。
    let slow_spawn = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Hold sibling".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned {
        agent_id: hold_id, ..
    } = slow_spawn
    else {
        panic!("expected Spawned");
    };

    let fast_spawn = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Fast worker".into(),
            task: "normal".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn fast");
    let HybridOutcome::Spawned {
        agent_id: fast_id, ..
    } = fast_spawn
    else {
        panic!("expected Spawned");
    };

    // 2. 将父窗格置为 Idle（模拟主 Agent 派发后结束本轮暂停等待）并确保有默认模型可供续轮。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }
    state.models.settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "openai".into(),
        model: "gpt-4o".into(),
        variant: None,
    });
    state
        .models
        .settings
        .enabled_providers
        .push("openai".into());
    state.models.settings.providers.insert(
        "openai".into(),
        crate::config::ai::ProviderConfig {
            id: "openai".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.openai.com/v1".into(),
            },
            models: std::iter::once((
                "gpt-4o".into(),
                crate::config::ai::ModelConfig {
                    id: "gpt-4o".into(),
                    name: "GPT-4o".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: Default::default(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );

    // 3. 等待 fast_id 完成：handle_turn_finished 应自动触发 drain_external_reports 唤醒父回合。
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while streams.hybrid.runs.get(&fast_id).map(|h| h.status) != Some(ExternalAgentStatus::Idle)
        && tokio::time::Instant::now() < deadline
    {
        if let Some(ev) = rx.recv().await {
            dispatch_test_event(&mut state, &mut streams, &persistence, ev);
        }
    }

    assert!(
        streams
            .hybrid
            .runs
            .get(&fast_id)
            .expect("fast handle")
            .wait_result_delivered,
        "自动唤醒投递后必须标记 wait_result_delivered = true"
    );
    let target = state.pane_anywhere(key.pane).expect("pane");
    assert!(
        matches!(
            target.lx.chat.request,
            crate::app::state::RequestState::Streaming { .. }
        ),
        "父窗格应被自动唤醒进入 Streaming"
    );
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .expect("auto report user message");
    let envelope: String = report_msg
        .text_parts()
        .map(|p| p.content.as_str())
        .collect();
    assert!(
        envelope.contains(&format!(
            "<background-result kind=\"external\" id=\"{fast_id}\""
        )),
        "信封应包含已完成外部代理报告: {envelope}"
    );
    assert!(
        envelope.contains("Background work still running:") && envelope.contains(&hold_id),
        "信封应附带仍在运行的兄弟外部代理清单: {envelope}"
    );

    // 4. 二次 drain 必须幂等返回 false（绝不重复唤醒）。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }
    assert!(
        !crate::event::chat::hybrid::settle::drain_external_reports(
            &mut state,
            &mut streams,
            &persistence,
            key.pane,
        ),
        "已交付的报告不得重复触发自动唤醒"
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn wait_all_wakes_early_when_one_target_fails() {
    let fixture = HybridFixture::new("wait-all-early-fail");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 启动两个长跑外部代理：hold_a 与 hold_b。
    let spawn_a = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Worker A".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn A");
    let HybridOutcome::Spawned { agent_id: id_a, .. } = spawn_a else {
        panic!("expected Spawned");
    };

    let spawn_b = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Worker B".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn B");
    let HybridOutcome::Spawned { agent_id: id_b, .. } = spawn_b else {
        panic!("expected Spawned");
    };

    // 发起 WaitMode::All（长超时 10s），随后立即模拟 A 失败：必须提前唤醒而非等满 10s。
    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    crate::event::chat::hybrid::wait::wait(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        vec![id_a.clone(), id_b.clone()],
        WaitMode::All,
        10_000,
        reply_tx,
    );

    let turn_a = streams.hybrid.runs.get(&id_a).expect("handle A").turn_id;
    assert!(handle_acp_event(
        &mut state,
        &mut streams,
        &persistence,
        HybridAcpEvent::TurnFinished {
            pane: key.pane,
            parent_session: key.session.clone(),
            agent_id: id_a.clone(),
            turn_id: turn_a,
            result: Err("worker A crashed".into()),
        },
    ));

    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(2);
    let outcome = loop {
        if let Ok(res) = reply_rx.try_recv() {
            break res.expect("wait outcome");
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "WaitMode::All 遇到单目标失败必须在 2s 内提前唤醒"
        );
        if let Some(ev) = tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .ok()
            .flatten()
        {
            dispatch_test_event(&mut state, &mut streams, &persistence, ev);
        }
    };

    match outcome {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out, "单目标失败提前唤醒不应标记为 timed_out");
            assert!(
                agents
                    .iter()
                    .any(|a| a.agent_id == id_a && a.status == "failed"),
                "应回报 A 已失败: {agents:?}"
            );
            assert!(
                agents
                    .iter()
                    .any(|a| a.agent_id == id_b && a.status == "running"),
                "B 仍在运行中: {agents:?}"
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    shutdown_all_for_exit(&mut streams, None).await;
}
