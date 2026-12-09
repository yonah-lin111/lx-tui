//! Hybrid 外部 Agent 生命周期测试：`spawn` / `send` / `interrupt` / `close` / `resume` / 并发限额。

use std::time::Duration;

use super::super::*;
use super::{HybridFixture, drain_events_briefly, run_op, setup_harness};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    ERR_LIMIT_REACHED, ERR_NOT_FOUND, ERR_NOT_INSTALLED, ERR_UNKNOWN_PROVIDER,
    ExternalAgentCatalogEntry, ExternalAgentStatus, HybridOp, HybridOutcome,
    MAX_CONCURRENT_EXTERNAL_AGENTS,
};

#[tokio::test]
async fn spawn_stream_wait_send_interrupt_close_and_resume_full_lifecycle() {
    let fixture = HybridFixture::new("full-lifecycle");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. spawn -> streaming thought/tool/text -> wait(all) -> report & SQLite persistence
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Inspect project".into(),
            task: "normal".into(),
            model: Some("openai/gpt-5".into()),
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned {
            agent_id,
            provider,
            acp_session_id,
            ..
        } => {
            assert_eq!(provider, "opencode");
            assert!(acp_session_id.starts_with("ses_mock_"));
            agent_id
        }
        other => panic!("expected Spawned, got {other:?}"),
    };

    let waited = run_op(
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
    .expect("wait ok");
    match waited {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, agent_id);
            assert_eq!(agents[0].status, "idle");
            assert_eq!(agents[0].report.as_deref(), Some("report: task complete"));
        }
        other => panic!("expected Waited, got {other:?}"),
    }

    let db_run = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query db")
        .expect("db record exists");
    assert_eq!(db_run.status, "idle");
    assert_eq!(db_run.last_report.as_deref(), Some("report: task complete"));
    assert!(db_run.transcript_json.contains("analyzing task"));
    assert!(db_run.transcript_json.contains("Read Cargo.toml"));

    // 2. send follow-up turn on idle instance
    let sent = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "followup:round2".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send ok");
    assert!(matches!(
        sent,
        HybridOutcome::InputSent { status, .. } if status == "running"
    ));
    let waited_2 = run_op(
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
    .expect("wait round 2");
    match waited_2 {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(agents[0].status, "idle");
            assert_eq!(agents[0].report.as_deref(), Some("ack=round2"));
        }
        other => panic!("expected Waited, got {other:?}"),
    }

    // 3. interrupt mid-turn cancels prompt and leaves idle
    let sent_hold = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "hold".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send hold");
    assert!(matches!(sent_hold, HybridOutcome::InputSent { .. }));
    drain_events_briefly(&mut state, &mut streams, &persistence, &mut rx, 80).await;

    let interrupted = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Interrupt {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("interrupt ok");
    match interrupted {
        HybridOutcome::Interrupted {
            previous_status,
            status,
            ..
        } => {
            assert_eq!(previous_status, "running");
            assert_eq!(status, "idle");
        }
        other => panic!("expected Interrupted, got {other:?}"),
    }
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.status),
        Some(ExternalAgentStatus::Idle)
    );

    // 4. close shuts down child process & updates DB to cancelled
    let pid_before_close = streams
        .hybrid
        .runs
        .get(&agent_id)
        .and_then(|h| h.client.pid())
        .expect("live pid");
    let closed = run_op(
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
    .expect("close ok");
    assert!(matches!(closed, HybridOutcome::Closed { .. }));
    assert!(!streams.hybrid.runs.contains_key(&agent_id));
    for _ in 0..40 {
        if !crate::platform::process_group_has_members(pid_before_close) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!crate::platform::process_group_has_members(
        pid_before_close
    ));
    let db_closed = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("db")
        .expect("record");
    assert_eq!(db_closed.status, "cancelled");

    // 5. resume after clearing in-memory handle reloads from DB and calls ACP session/load
    streams.hybrid.runs.clear();
    let resumed = run_op(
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
    .expect("resume ok");
    assert!(matches!(
        resumed,
        HybridOutcome::Resumed { status, .. } if status == "idle"
    ));
    assert!(fixture.markers().contains("load:ses_mock_1"));

    let after_resume_send = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "followup:after_resume".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send after resume");
    assert!(matches!(after_resume_send, HybridOutcome::InputSent { .. }));
    let after_resume_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait after resume");
    match after_resume_wait {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("loaded=ses_mock_1:ack=after_resume")
            );
        }
        other => panic!("expected Waited, got {other:?}"),
    }

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn concurrency_limit_rejects_fifth_spawn_and_validates_providers() {
    let fixture = HybridFixture::new("limit");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 未知 provider 与未安装 provider 均应精确报错。
    let unknown_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "nope-agent".into(),
            title: "t".into(),
            task: "normal".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect_err("unknown provider");
    assert_eq!(
        unknown_err,
        HostError::Failed {
            code: ERR_UNKNOWN_PROVIDER.to_string()
        }
    );

    streams.hybrid.catalog_override = Some(vec![ExternalAgentCatalogEntry {
        id: "opencode".into(),
        display_name: "OpenCode".into(),
        description: "missing".into(),
        installed: false,
        cli_installed: false,
        requires_adapter: false,
        command: None,
        binary_path: None,
        default_model: None,
        has_configured_default: false,
        available_models: Vec::new(),
        model_variants: std::collections::BTreeMap::new(),
    }]);
    let missing_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "t".into(),
            task: "normal".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect_err("not installed");
    assert_eq!(
        missing_err,
        HostError::Failed {
            code: ERR_NOT_INSTALLED.to_string()
        }
    );
    streams.hybrid.catalog_override = Some(fixture.mock_catalog());

    for i in 0..MAX_CONCURRENT_EXTERNAL_AGENTS {
        let res = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key,
            &mut rx,
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: format!("Worker {i}"),
                task: "hold".into(),
                model: None,
                cwd: None,
            },
        )
        .await;
        assert!(res.is_ok(), "spawn #{i} should succeed: {res:?}");
    }

    let fifth_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Fifth".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect_err("5th spawn must be rejected");
    assert_eq!(
        fifth_err,
        HostError::Failed {
            code: ERR_LIMIT_REACHED.to_string()
        }
    );

    // 验证运行中发 send 返回 ERR_BUSY，未知 target 返回 ERR_NOT_FOUND。
    let first_id = streams.hybrid.runs.keys().next().expect("has run").clone();
    let queued = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: first_id,
            message: "normal".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send while running queues follow-up");
    assert!(matches!(
        queued,
        HybridOutcome::InputSent { status, .. } if status == "queued"
    ));
    let not_found_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: "ext-missing".into(),
            message: "normal".into(),
            interrupt: false,
        },
    )
    .await
    .expect_err("missing target");
    assert_eq!(
        not_found_err,
        HostError::Failed {
            code: ERR_NOT_FOUND.to_string()
        }
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[test]
fn cancel_external_agents_filters_pending_spawns_and_resumes_by_pane() {
    let fixture = HybridFixture::new("cancel-pane-scope");
    let (mut state, key, persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane_a = key.pane;
    let pane_b = crate::tiling::PaneId::alloc();

    streams
        .hybrid
        .pending_spawns
        .insert("ext-spawn-a".into(), (pane_a, key.session.clone()));
    streams
        .hybrid
        .pending_spawns
        .insert("ext-spawn-b".into(), (pane_b, key.session.clone()));
    streams
        .hybrid
        .pending_resumes
        .insert("ext-resume-a".into(), (pane_a, key.session.clone()));
    streams
        .hybrid
        .pending_resumes
        .insert("ext-resume-b".into(), (pane_b, key.session.clone()));

    assert!(handle_cancel_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        Some(pane_a),
        &key.session,
        None,
    ));
    assert!(!streams.hybrid.pending_spawns.contains_key("ext-spawn-a"));
    assert!(streams.hybrid.pending_spawns.contains_key("ext-spawn-b"));
    assert!(!streams.hybrid.pending_resumes.contains_key("ext-resume-a"));
    assert!(streams.hybrid.pending_resumes.contains_key("ext-resume-b"));

    // `pane = None` 清理会话全部残留。
    assert!(handle_cancel_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        None,
        &key.session,
        None,
    ));
    assert!(streams.hybrid.pending_spawns.is_empty());
    assert!(streams.hybrid.pending_resumes.is_empty());
}

#[tokio::test]
async fn stop_external_agents_by_user_marks_stopped_by_user_in_list_and_snapshot() {
    let fixture = HybridFixture::new("user-stop-final");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 启动一个外部实例并等待进入运行态（或完成一轮）。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Long external task".into(),
            task: "do work".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected outcome: {other:?}"),
    };

    // 2. 用户手动停止该外部实例：必须记入 `user_stopped` 并终止句柄。
    assert!(handle_stop_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        Some(&agent_id),
    ));
    assert!(streams.hybrid.user_stopped.contains(&agent_id));
    assert!(!streams.hybrid.runs.contains_key(&agent_id));

    // 3. `list` 与 `<external_agents>` 上下文快照必须呈现 `status=stopped` + `stopped_by_user=true`，
    // 与原生子 agent 的手动停止契约完全一致，防止模型自动重试。
    let listed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::List,
    )
    .await
    .expect("list ok");
    let HybridOutcome::Listed { agents } = listed else {
        panic!("expected Listed");
    };
    let item = agents
        .iter()
        .find(|item| item.agent_id == agent_id)
        .expect("stopped agent present in list");
    assert_eq!(item.status, "stopped");
    assert!(item.stopped_by_user);

    let snapshot = super::snapshot::known_external_lines(
        &streams,
        persistence.database(),
        Some(fixture.workspace()),
        &key.session,
    )
    .expect("snapshot line");
    assert!(
        snapshot.contains("status=stopped stopped_by_user=true"),
        "{snapshot}"
    );
}

#[tokio::test]
async fn p0_1_set_model_with_effort_and_config_update_preserves_and_resets_effort() {
    let fixture = HybridFixture::new("p0-1-effort");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. spawn 并通过 `config_update_effort` 接收带 `effort=high` 的 `config_option_update`。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Effort worker".into(),
            task: "config_update_effort".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    run_op(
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
    .expect("wait ok");

    // `parse_model_config` 必须合并 `effort`，不会覆盖丢失 `#high`。
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.model.as_deref()),
        Some("anthropic/claude-sonnet-4#high")
    );

    // 2. `available_models` 只有裸模型 ID，`SetModel("openai/gpt-5#medium")` 必须放行并生效。
    let switched = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::SetModel {
            target: agent_id.clone(),
            model: "openai/gpt-5#medium".into(),
        },
    )
    .await
    .expect("set_model with effort must succeed");
    assert!(matches!(
        switched,
        HybridOutcome::ModelChanged { ref model, .. } if model == "openai/gpt-5#medium"
    ));
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.model.as_deref()),
        Some("openai/gpt-5#medium")
    );

    // 3. UI 侧 `handle_set_external_agent_model` 同样必须接受 `#effort`。
    handle_set_external_agent_model(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        &agent_id,
        "anthropic/claude-sonnet-4#low",
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if streams
                .hybrid
                .runs
                .get(&agent_id)
                .and_then(|h| h.model.as_deref())
                == Some("anthropic/claude-sonnet-4#low")
            {
                break;
            }
            if let Some(ev) = rx.recv().await {
                super::dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    })
    .await
    .expect("ui model switch timed out");

    // 4. 切回裸模型时自动补发 `effort=default` 复位思考等级。
    let reset = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::SetModel {
            target: agent_id.clone(),
            model: "openai/gpt-5".into(),
        },
    )
    .await
    .expect("reset effort to bare model");
    assert!(matches!(
        reset,
        HybridOutcome::ModelChanged { ref model, .. } if model == "openai/gpt-5"
    ));
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.model.as_deref()),
        Some("openai/gpt-5")
    );
    assert!(fixture.markers().contains("set_effort:default"));

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn p0_2_interrupt_idle_instance_does_not_mark_stopped_by_user() {
    let fixture = HybridFixture::new("p0-2-interrupt");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Interruptible".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };
    drain_events_briefly(&mut state, &mut streams, &persistence, &mut rx, 80).await;

    let interrupted = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Interrupt {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("interrupt ok");
    assert!(matches!(
        interrupted,
        HybridOutcome::Interrupted { ref status, .. } if status == "idle"
    ));
    assert!(!streams.hybrid.user_stopped.contains(&agent_id));

    let listed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::List,
    )
    .await
    .expect("list ok");
    let HybridOutcome::Listed { agents } = listed else {
        panic!("expected Listed");
    };
    let item = agents
        .iter()
        .find(|item| item.agent_id == agent_id)
        .expect("interrupted agent listed");
    assert_eq!(item.status, "idle");
    assert!(!item.stopped_by_user);

    let waited = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("wait ok");
    let HybridOutcome::Waited { agents, .. } = waited else {
        panic!("expected Waited");
    };
    assert_eq!(agents[0].status, "idle");
    assert!(!agents[0].stopped_by_user);

    let snapshot = super::snapshot::known_external_lines(
        &streams,
        persistence.database(),
        Some(fixture.workspace()),
        &key.session,
    )
    .expect("snapshot line");
    assert!(snapshot.contains("status=idle"), "{snapshot}");
    assert!(!snapshot.contains("stopped_by_user=true"), "{snapshot}");

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn p1_2_rejected_model_on_spawn_and_resume_records_actual_remote_model() {
    let fixture = HybridFixture::new("p1-2-rejected-model");
    fixture.set_remote_default_model("openai/gpt-5");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. spawn 请求被远端拒绝的 `reject/model`，实际保持远端默认 `openai/gpt-5`。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Rejected model worker".into(),
            task: "normal".into(),
            model: Some("reject/model".into()),
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let (agent_id, spawn_model) = match spawned {
        HybridOutcome::Spawned {
            agent_id, model, ..
        } => (agent_id, model),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(spawn_model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.model.as_deref()),
        Some("openai/gpt-5")
    );
    let db_after_spawn = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("db")
        .expect("record");
    assert_eq!(db_after_spawn.model.as_deref(), Some("openai/gpt-5"));

    // 2. close 后把 DB 记录伪造为被拒绝模型，resume 时同样必须回退到远端实际模型。
    run_op(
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
    .expect("wait ok");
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
    .expect("close ok");
    persistence
        .database()
        .expect("db")
        .update_external_run_model(fixture.workspace(), &agent_id, "reject/model")
        .expect("seed bogus db model");

    let resumed = run_op(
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
    .expect("resume ok");
    let resume_model = match resumed {
        HybridOutcome::Resumed { model, .. } => model,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(resume_model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.model.as_deref()),
        Some("openai/gpt-5")
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn p1_4_wait_all_includes_user_stopped_and_snapshot_prioritizes_stopped() {
    let fixture = HybridFixture::new("p1-4-wait-stopped");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let live = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Live worker".into(),
            task: "normal".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn live");
    let live_id = match live {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };
    let stopped = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Stopped worker".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn stopped");
    let stopped_id = match stopped {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![live_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait live");

    assert!(handle_stop_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        Some(&stopped_id),
    ));

    // `live_id` 已在前面通过显式 `wait` 交付结果，空 `targets` `wait` 应过滤它，
    // 同时必须返回刚被用户停止、尚未交付的 `stopped_id`。
    let waited = run_op(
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
    .expect("wait all");
    let HybridOutcome::Waited { agents, .. } = waited else {
        panic!("expected Waited");
    };
    assert!(
        !agents.iter().any(|a| a.agent_id == live_id),
        "already-delivered idle agent must be filtered out of empty-target wait"
    );
    let stopped_item = agents
        .iter()
        .find(|a| a.agent_id == stopped_id)
        .expect("undelivered stopped agent must be included in empty-target wait");
    assert_eq!(stopped_item.status, "stopped");
    assert!(stopped_item.stopped_by_user);

    // 注入 10 条更新时间的 completed 记录：`<external_agents>` 截断至 8 条时仍必须保留 `stopped` 高优先级项。
    let db = persistence.database().expect("db");
    for i in 0..10 {
        db.upsert_external_run(
            fixture.workspace(),
            &crate::db::chat::ExternalRunRecord {
                agent_id: format!("ext-completed-{i:02}"),
                workspace_id: String::new(),
                parent_session_id: key.session.clone(),
                provider: "opencode".into(),
                acp_session_id: format!("ses_done_{i}"),
                title: format!("Completed {i}"),
                cwd: "/ws".into(),
                model: None,
                status: "completed".into(),
                last_report: None,
                error_message: None,
                transcript_json: "[]".into(),
                created_at_ms: i64::MAX - 100 + i,
                updated_at_ms: i64::MAX - 100 + i,
                completed_at_ms: Some(i64::MAX - 100 + i),
            },
        )
        .expect("seed completed");
    }
    let snapshot = super::snapshot::known_external_lines(
        &streams,
        Some(db),
        Some(fixture.workspace()),
        &key.session,
    )
    .expect("snapshot");
    assert!(
        snapshot.contains(&format!(
            "id={stopped_id} provider=opencode status=stopped stopped_by_user=true"
        )),
        "{snapshot}"
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn p2_5_pending_spawn_stop_cancel_priority_and_retry_count_reset() {
    let fixture = HybridFixture::new("p2-5-fixes");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 停止未落库 `pending_spawns` 不得向 `user_stopped` 泄漏幽灵 ID。
    streams
        .hybrid
        .pending_spawns
        .insert("ext-pending-1".into(), (key.pane, key.session.clone()));
    assert!(handle_stop_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        Some("ext-pending-1"),
    ));
    assert!(!streams.hybrid.pending_spawns.contains_key("ext-pending-1"));
    assert!(!streams.hybrid.user_stopped.contains("ext-pending-1"));

    // 2. 已取消的 `spawn`/`resume` 即使后台返回 `Err`，也必须回执 `HostError::Cancelled`。
    let (spawn_reply_tx, spawn_reply_rx) = tokio::sync::oneshot::channel();
    super::super::spawn_resume::handle_spawn_ready(
        &mut state,
        &mut streams,
        &persistence,
        SpawnReadyPayload {
            pane: key.pane,
            parent_session: key.session.clone(),
            workspace: fixture.workspace().to_path_buf(),
            agent_id: "ext-cancelled-spawn".into(),
            provider: "opencode".into(),
            title: "Cancelled".into(),
            task: "normal".into(),
            cwd: fixture.workspace().to_string_lossy().into_owned(),
            model: None,
            created_at_ms: 1,
            outcome: Err("late failure".into()),
            reply: spawn_reply_tx,
        },
    );
    assert_eq!(
        spawn_reply_rx.await.expect("spawn reply"),
        Err(HostError::Cancelled)
    );

    let (resume_reply_tx, resume_reply_rx) = tokio::sync::oneshot::channel();
    super::super::spawn_resume::handle_resume_ready(
        &mut state,
        &mut streams,
        &persistence,
        ResumeReadyPayload {
            pane: key.pane,
            parent_session: key.session.clone(),
            workspace: fixture.workspace().to_path_buf(),
            record: crate::db::chat::ExternalRunRecord {
                agent_id: "ext-cancelled-resume".into(),
                workspace_id: String::new(),
                parent_session_id: key.session.clone(),
                provider: "opencode".into(),
                acp_session_id: "ses_c".into(),
                title: "Cancelled".into(),
                cwd: "/ws".into(),
                model: None,
                status: "idle".into(),
                last_report: None,
                error_message: None,
                transcript_json: "[]".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                completed_at_ms: None,
            },
            outcome: Err("late resume error".into()),
            pool_cwd: fixture.workspace().to_path_buf(),
            reply: resume_reply_tx,
        },
    );
    assert_eq!(
        resume_reply_rx.await.expect("resume reply"),
        Err(HostError::Cancelled)
    );

    // 3. 流进展事件与 `interrupt` 必须清零 `retry_count`。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Retry reset".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };
    drain_events_briefly(&mut state, &mut streams, &persistence, &mut rx, 80).await;

    let retry = || crate::chat::hybrid::AcpEvent::RetryNotice {
        session_id: "ses".into(),
        message: "rate limit".into(),
        attempt: None,
        next_ms: None,
    };
    super::super::stream::handle_stream_event(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        &agent_id,
        retry(),
    );
    super::super::stream::handle_stream_event(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        &agent_id,
        retry(),
    );
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
        Some(2)
    );
    super::super::stream::handle_stream_event(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        &agent_id,
        crate::chat::hybrid::AcpEvent::ThoughtChunk {
            session_id: "ses".into(),
            text: "thinking".into(),
        },
    );
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
        Some(0)
    );

    for ev in [
        crate::chat::hybrid::AcpEvent::TextChunk {
            session_id: "ses".into(),
            text: "hello".into(),
        },
        crate::chat::hybrid::AcpEvent::ToolCallStart {
            session_id: "ses".into(),
            tool_call_id: "tc1".into(),
            title: "Read".into(),
            kind: Some("read".into()),
            status: "in_progress".into(),
        },
        crate::chat::hybrid::AcpEvent::ToolCallUpdate {
            session_id: "ses".into(),
            tool_call_id: "tc1".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            output: Some("ok".into()),
        },
    ] {
        super::super::stream::handle_stream_event(
            &mut state,
            &mut streams,
            &persistence,
            key.pane,
            &key.session,
            &agent_id,
            retry(),
        );
        assert_eq!(
            streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
            Some(1)
        );
        super::super::stream::handle_stream_event(
            &mut state,
            &mut streams,
            &persistence,
            key.pane,
            &key.session,
            &agent_id,
            ev,
        );
        assert_eq!(
            streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
            Some(0)
        );
    }

    super::super::stream::handle_stream_event(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        &agent_id,
        retry(),
    );
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
        Some(1)
    );
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Interrupt {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("interrupt ok");
    assert_eq!(
        streams.hybrid.runs.get(&agent_id).map(|h| h.retry_count),
        Some(0)
    );

    shutdown_all_for_exit(&mut streams, None).await;
}
