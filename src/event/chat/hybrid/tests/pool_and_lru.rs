//! Hybrid 共享 ACP 进程池多路复用与全局 Idle LRU 上限回归测试。

use std::sync::Arc;
use std::time::Duration;

use crate::chat::agent::WaitMode;
use crate::chat::hybrid::{ExternalAgentStatus, HybridOp, HybridOutcome};

use super::super::{MAX_IDLE_EXTERNAL_AGENTS, shutdown_all_for_exit};
use super::{HybridFixture, run_op, setup_harness};

#[tokio::test]
async fn same_provider_and_cwd_reuses_single_acp_process_and_isolates_events() {
    let fixture = HybridFixture::new("pool-reuse-isolation");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 同一 (provider, cwd) 连续 spawn 两个实例，验证复用同一底层 ACP 进程但会话独立。
    let spawned_a = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Task A".into(),
            task: "followup:alpha".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn A");
    let HybridOutcome::Spawned {
        agent_id: id_a,
        acp_session_id: sid_a,
        ..
    } = spawned_a
    else {
        panic!("expected Spawned A");
    };

    let spawned_b = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Task B".into(),
            task: "followup:beta".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn B");
    let HybridOutcome::Spawned {
        agent_id: id_b,
        acp_session_id: sid_b,
        ..
    } = spawned_b
    else {
        panic!("expected Spawned B");
    };

    assert_ne!(sid_a, sid_b, "pooled sessions must have distinct sessionId");

    let waited = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![id_a.clone(), id_b.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait both");
    let HybridOutcome::Waited { agents, .. } = waited else {
        panic!("expected Waited");
    };
    let report_a = agents
        .iter()
        .find(|a| a.agent_id == id_a)
        .and_then(|a| a.report.as_deref());
    let report_b = agents
        .iter()
        .find(|a| a.agent_id == id_b)
        .and_then(|a| a.report.as_deref());
    assert_eq!(report_a, Some("ack=alpha"));
    assert_eq!(report_b, Some("ack=beta"));

    let (client_a, client_b, shared_pid) = {
        let ha = streams.hybrid.runs.get(&id_a).expect("handle A");
        let hb = streams.hybrid.runs.get(&id_b).expect("handle B");
        (
            Arc::clone(&ha.client),
            Arc::clone(&hb.client),
            ha.client.pid().expect("shared pid"),
        )
    };
    assert!(
        Arc::ptr_eq(&client_a, &client_b),
        "same (provider, cwd) must share one AcpClient process"
    );
    assert_eq!(client_a.lease_count(), 2);

    // 2. 关闭 A 后，共享 ACP 进程必须保持存活，B 仍可正常继续执行后续轮次。
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Close { target: id_a },
    )
    .await
    .expect("close A");

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        client_b.is_alive() && crate::platform::process_group_has_members(shared_pid),
        "closing one pooled session must keep shared ACP process alive for sibling"
    );

    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: id_b.clone(),
            message: "followup:beta2".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send B2");
    let waited_b = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![id_b.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait B2");
    let HybridOutcome::Waited { agents, .. } = waited_b else {
        panic!("expected Waited B2");
    };
    assert_eq!(agents[0].report.as_deref(), Some("ack=beta2"));

    // 3. 关闭最后一个会话 B 后，共享进程租约归零并干净退出。
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Close { target: id_b },
    )
    .await
    .expect("close B");

    for _ in 0..80 {
        if !crate::platform::process_group_has_members(shared_pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(shared_pid),
        "shared ACP process must exit once last pooled session closes"
    );
}

#[tokio::test]
async fn global_idle_cap_evicts_oldest_idle_lru_and_preserves_resumability() {
    let fixture = HybridFixture::new("idle-lru-cap");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 顺序启动 MAX_IDLE_EXTERNAL_AGENTS + 1（5 个）实例并逐个完成进入 Idle。
    let total = MAX_IDLE_EXTERNAL_AGENTS + 1;
    let mut ids = Vec::with_capacity(total);
    let mut first_last_active = 0i64;
    for idx in 0..total {
        let spawned = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key,
            &mut rx,
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: format!("Idle #{idx}"),
                task: format!("followup:step-{idx}"),
                model: None,
                cwd: None,
            },
        )
        .await
        .expect("spawn");
        let HybridOutcome::Spawned { agent_id, .. } = spawned else {
            panic!("expected Spawned");
        };
        let _ = run_op(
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
        .expect("wait");
        if idx == 0 {
            first_last_active = streams
                .hybrid
                .runs
                .get(&agent_id)
                .expect("first handle")
                .last_active_at_ms;
        }
        ids.push(agent_id);
        // 轻微间隔确保 idle_since 严格单调递增。
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // 内存中存活 Idle 数不得超过 MAX_IDLE_EXTERNAL_AGENTS，最早的 ids[0] 已被 LRU 淘汰。
    let live_idle_count = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.status == ExternalAgentStatus::Idle)
        .count();
    assert_eq!(live_idle_count, MAX_IDLE_EXTERNAL_AGENTS);
    assert!(
        !streams.hybrid.runs.contains_key(&ids[0]),
        "oldest idle agent must be evicted by LRU"
    );
    for id in &ids[1..] {
        assert!(
            streams.hybrid.runs.contains_key(id),
            "newer idle agent {id} must stay resident"
        );
    }

    // 被淘汰的 ids[0] 在 UI 与 DB 中均已落为 completed 并冻结时间。
    let evicted_ui = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .external_agents
        .by_agent(&ids[0])
        .expect("evicted ui view");
    assert_eq!(evicted_ui.status, ExternalAgentStatus::Completed);
    assert_eq!(evicted_ui.completed_at_ms, Some(first_last_active));

    let evicted_db = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &ids[0])
        .expect("db")
        .expect("evicted record");
    assert_eq!(evicted_db.status, "completed");
    assert_eq!(evicted_db.completed_at_ms, Some(first_last_active));

    // 被淘汰的 ids[0] 仍可通过 resume 恢复（恢复后再次触发 LRU，淘汰次旧的 ids[1]）。
    let resumed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Resume {
            target: ids[0].clone(),
        },
    )
    .await
    .expect("resume evicted");
    assert!(matches!(
        resumed,
        HybridOutcome::Resumed { status, .. } if status == "idle"
    ));
    assert!(streams.hybrid.runs.contains_key(&ids[0]));
    assert!(
        !streams.hybrid.runs.contains_key(&ids[1]),
        "resuming evicted agent must trigger LRU eviction of next-oldest idle agent"
    );

    shutdown_all_for_exit(&mut streams, Some(&persistence)).await;
}

#[tokio::test]
async fn concurrent_spawns_single_flight_share_one_acp_process_and_crash_broadcasts_all() {
    let fixture = HybridFixture::new("pool-single-flight-and-crash");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 同一事件循环内同步发起 3 路并发 spawn（覆盖 AcpClientPool::acquire 单飞锁）。
    let mut reply_rxs = Vec::new();
    for (idx, task) in ["followup:one", "followup:two", "hold"]
        .into_iter()
        .enumerate()
    {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        let _ = super::super::handle_hybrid_op_with_call(
            &mut state,
            &mut streams,
            &persistence,
            key.clone(),
            &format!("call_sf_{idx}"),
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: format!("Concurrent {idx}"),
                task: task.into(),
                model: None,
                cwd: None,
            },
            reply_tx,
        );
        reply_rxs.push(reply_rx);
    }

    let mut agent_ids = Vec::new();
    for reply_rx in reply_rxs {
        let outcome = tokio::time::timeout(Duration::from_secs(10), async {
            let mut reply_rx = reply_rx;
            loop {
                tokio::select! {
                    res = &mut reply_rx => break res.expect("reply").expect("spawn ok"),
                    ev = rx.recv() => {
                        if let Some(crate::event::AppEvent::HybridAcp(ev)) = ev {
                            super::super::handle_acp_event(&mut state, &mut streams, &persistence, ev);
                        }
                    }
                }
            }
        })
        .await
        .expect("concurrent spawn timeout");
        let HybridOutcome::Spawned { agent_id, .. } = outcome else {
            panic!("expected Spawned");
        };
        agent_ids.push(agent_id);
    }

    // 等待前两个进入 Idle，第 3 个保持 Running（hold）。
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_ids[0].clone(), agent_ids[1].clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait two idle");

    let c0 = Arc::clone(&streams.hybrid.runs.get(&agent_ids[0]).expect("h0").client);
    let c1 = Arc::clone(&streams.hybrid.runs.get(&agent_ids[1]).expect("h1").client);
    let c2 = Arc::clone(&streams.hybrid.runs.get(&agent_ids[2]).expect("h2").client);
    assert!(Arc::ptr_eq(&c0, &c1) && Arc::ptr_eq(&c0, &c2));
    assert_eq!(c0.lease_count(), 3);
    let shared_pid = c0.pid().expect("shared pid");

    // 2. 强杀共享 ACP 进程：Running 与 Idle 兄弟会话都必须收到 ProcessExited 并结算为 Failed。
    crate::platform::force_kill_process_group_pid(shared_pid);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !streams.hybrid.runs.is_empty() && tokio::time::Instant::now() < deadline {
        tokio::select! {
            ev = rx.recv() => {
                if let Some(crate::event::AppEvent::HybridAcp(ev)) = ev {
                    super::super::handle_acp_event(&mut state, &mut streams, &persistence, ev);
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    assert!(
        streams.hybrid.runs.is_empty(),
        "all sibling sessions on crashed shared ACP process must be finalized"
    );
    assert!(!c0.is_alive());
    for id in &agent_ids {
        let view = state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .by_agent(id)
            .expect("view");
        assert_eq!(view.status, ExternalAgentStatus::Failed);
    }
}

#[tokio::test]
async fn global_idle_cap_evicts_across_multiple_parent_sessions() {
    let fixture = HybridFixture::new("idle-lru-cross-session");
    let (mut state, key_a, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 创建第二个独立的父会话（模拟两个 Hybrid 并行）。
    let db = persistence.database().expect("db");
    let snap = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let turn_b = db
        .begin_turn(fixture.workspace(), None, "hybrid session B", &snap)
        .expect("begin session B");
    let key_b = crate::app::state::RequestKey {
        pane: key_a.pane,
        session: turn_b.session_id,
        generation: key_a.generation,
    };
    streams
        .db_workspaces
        .insert(key_b.clone(), fixture.workspace().to_path_buf());

    // 会话 A 产生 3 个 Idle，再由会话 B 产生 3 个 Idle（全局共 6 > 4）：应跨会话淘汰会话 A 最旧的 2 个。
    let mut ids_a = Vec::new();
    for idx in 0..3 {
        let spawned = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key_a,
            &mut rx,
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: format!("A-{idx}"),
                task: format!("followup:a{idx}"),
                model: None,
                cwd: None,
            },
        )
        .await
        .expect("spawn A");
        let HybridOutcome::Spawned { agent_id, .. } = spawned else {
            panic!("expected Spawned");
        };
        let _ = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key_a,
            &mut rx,
            HybridOp::Wait {
                targets: vec![agent_id.clone()],
                mode: WaitMode::All,
                timeout_ms: 5_000,
            },
        )
        .await
        .expect("wait A");
        ids_a.push(agent_id);
    }

    let mut ids_b = Vec::new();
    for idx in 0..3 {
        let spawned = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key_b,
            &mut rx,
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: format!("B-{idx}"),
                task: format!("followup:b{idx}"),
                model: None,
                cwd: None,
            },
        )
        .await
        .expect("spawn B");
        let HybridOutcome::Spawned { agent_id, .. } = spawned else {
            panic!("expected Spawned");
        };
        let _ = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key_b,
            &mut rx,
            HybridOp::Wait {
                targets: vec![agent_id.clone()],
                mode: WaitMode::All,
                timeout_ms: 5_000,
            },
        )
        .await
        .expect("wait B");
        ids_b.push(agent_id);
    }

    assert_eq!(streams.hybrid.runs.len(), MAX_IDLE_EXTERNAL_AGENTS);
    assert!(!streams.hybrid.runs.contains_key(&ids_a[0]));
    assert!(!streams.hybrid.runs.contains_key(&ids_a[1]));
    assert!(streams.hybrid.runs.contains_key(&ids_a[2]));
    for id in &ids_b {
        assert!(streams.hybrid.runs.contains_key(id));
    }

    shutdown_all_for_exit(&mut streams, Some(&persistence)).await;
}
