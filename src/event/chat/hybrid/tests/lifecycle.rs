//! Hybrid 外部 Agent 生命周期测试：`spawn` / `send` / `interrupt` / `close` / `resume` / 并发限额。

use std::time::Duration;

use super::super::*;
use super::{HybridFixture, drain_events_briefly, run_op, setup_harness};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    ERR_BUSY, ERR_LIMIT_REACHED, ERR_NOT_FOUND, ERR_NOT_INSTALLED, ERR_UNKNOWN_PROVIDER,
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

    shutdown_all_for_exit(&mut streams).await;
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
    let busy_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: first_id,
            message: "normal".into(),
        },
    )
    .await
    .expect_err("send while running");
    assert_eq!(
        busy_err,
        HostError::Failed {
            code: ERR_BUSY.to_string()
        }
    );
    let not_found_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: "ext-missing".into(),
            message: "normal".into(),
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

    shutdown_all_for_exit(&mut streams).await;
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
