//! `external`（`hybrid_agent`）运行时专项验证测试（对应 `verification.md` V8–V10）：
//!
//! - V8：外部代理 `Failed` 终态通过 `undelivered_terminal_runs` 自动唤醒空闲父会话且仅投递一次；
//! - V9：存在显式 `PendingExternalWait` 时自动唤醒主动让路；历史会话重载（`handle_load_external_agents`）严格静默；
//! - V10：`hybrid::wait` 响应 `user_stop` 提前唤醒，且跨池兄弟运行清单准确纳入运行中外部代理、排除已停止实例。

use super::*;

fn configure_default_model(state: &mut AppState) {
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
}

/// V8：外部代理 `Failed` 终态自动唤醒空闲父会话（从 `undelivered_terminal_runs` + DB 拼装报告），消费后幂等不重复唤醒。
#[tokio::test]
async fn v8_external_failure_auto_wakes_idle_parent_and_delivers_once() {
    let fixture = HybridFixture::new("v8-ext-fail-wake");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);
    configure_default_model(&mut state);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Build check".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };
    let turn_id = streams.hybrid.runs.get(&agent_id).expect("handle").turn_id;

    // 父会话回到 Idle（主 Agent 派发后暂停等待）。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }

    // 触发外部代理失败：应自动通过 drain_external_reports 唤醒父会话并消费 undelivered_terminal_runs。
    assert!(handle_acp_event(
        &mut state,
        &mut streams,
        &persistence,
        HybridAcpEvent::TurnFinished {
            pane: key.pane,
            parent_session: key.session.clone(),
            agent_id: agent_id.clone(),
            turn_id,
            result: Err("cargo build failed with exit 1".into()),
        },
    ));

    assert!(
        !streams
            .hybrid
            .undelivered_terminal_runs
            .contains_key(&agent_id),
        "自动唤醒消费后必须从 undelivered_terminal_runs 摘除"
    );
    let target = state.pane_anywhere(key.pane).expect("pane");
    assert!(
        matches!(
            target.lx.chat.request,
            crate::app::state::RequestState::Streaming { .. }
        ),
        "外部代理失败后空闲父会话必须自动进入 Streaming"
    );
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .expect("auto wake report message");
    let envelope: String = report_msg
        .text_parts()
        .map(|p| p.content.as_str())
        .collect();
    assert!(
        envelope.contains(&format!(
            "<background-result kind=\"external\" id=\"{agent_id}\" state=\"failed\" provider=\"opencode\""
        )) && envelope.contains("description=\"Build check\""),
        "报告信封应包含 failed 状态与元信息: {envelope}"
    );
    assert!(
        envelope.contains("cargo build failed with exit 1"),
        "报告信封应包含失败原因: {envelope}"
    );

    // 再次回到 Idle 并手动 drain：不得重复投递。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }
    assert!(
        !super::settle::drain_external_reports(&mut state, &mut streams, &persistence, key.pane),
        "已消费的失败报告不得重复唤醒"
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

/// V9：存在显式 `PendingExternalWait` 时自动唤醒让路；重启加载历史 `external_runs` 严格静默。
#[tokio::test]
async fn v9_external_auto_wake_defers_to_explicit_wait_and_history_reload_is_silent() {
    let fixture = HybridFixture::new("v9-ext-defer-silent");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);
    configure_default_model(&mut state);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Wait target".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };

    // 1. 挂起显式 wait，并将父窗格设为 Idle：此时即使有未交付结果，drain_external_reports 必须让路返回 false。
    let (reply_tx, mut reply_rx) = oneshot::channel();
    crate::event::chat::hybrid::wait::wait(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        vec![agent_id.clone()],
        WaitMode::All,
        5_000,
        reply_tx,
    );
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }
    assert!(
        !super::settle::drain_external_reports(&mut state, &mut streams, &persistence, key.pane),
        "存在活跃 PendingExternalWait 时自动唤醒必须让路"
    );

    // 结束该代理，确认显式 wait 正常拿到结果。
    let turn_id = streams.hybrid.runs.get(&agent_id).expect("handle").turn_id;
    assert!(handle_acp_event(
        &mut state,
        &mut streams,
        &persistence,
        HybridAcpEvent::TurnFinished {
            pane: key.pane,
            parent_session: key.session.clone(),
            agent_id: agent_id.clone(),
            turn_id,
            result: Ok("end_turn".into()),
        },
    ));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let wait_res = loop {
        if let Ok(res) = reply_rx.try_recv() {
            break res.expect("wait ok");
        }
        assert!(tokio::time::Instant::now() < deadline);
        if let Some(ev) = tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .ok()
            .flatten()
        {
            dispatch_test_event(&mut state, &mut streams, &persistence, ev);
        }
    };
    assert!(matches!(
        wait_res,
        HybridOutcome::Waited { timed_out: false, ref agents, .. }
            if agents.len() == 1 && agents[0].agent_id == agent_id
    ));

    // 2. 模拟重启进程：全新 ChatStreams + AppState 加载历史 external_runs，必须严格静默，不触发自动唤醒。
    let mut fresh_state = AppState::demo_lx();
    configure_default_model(&mut fresh_state);
    fresh_state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    let fresh_pane = fresh_state.active_tab().layout.focus();
    {
        let target = fresh_state.pane_mut_anywhere(fresh_pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.chat.request = crate::app::state::RequestState::Idle;
    }
    let mut fresh_streams = ChatStreams::default();
    assert!(handle_load_external_agents(
        &mut fresh_state,
        &mut fresh_streams,
        &persistence,
        fresh_pane,
        &key.session,
    ));
    assert!(fresh_streams.hybrid.undelivered_terminal_runs.is_empty());
    assert!(
        !super::settle::drain_external_reports(
            &mut fresh_state,
            &mut fresh_streams,
            &persistence,
            fresh_pane,
        ),
        "重启加载历史 external_runs 必须严格静默，绝不自动唤醒"
    );
    assert!(matches!(
        fresh_state
            .pane_anywhere(fresh_pane)
            .expect("pane")
            .lx
            .chat
            .request,
        crate::app::state::RequestState::Idle
    ));

    shutdown_all_for_exit(&mut streams, None).await;
}

/// V10：`hybrid::wait` 响应 `user_stop` 提前唤醒，且跨池兄弟运行清单准确包含运行中外部代理并排除已停止代理。
#[tokio::test]
async fn v10_external_wait_wakes_on_user_stop_and_sibling_list_tracks_running_external() {
    let fixture = HybridFixture::new("v10-ext-stop-siblings");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawn_a = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Alpha worker".into(),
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
            title: "Beta worker".into(),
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

    // 1. 跨池运行兄弟清单应同时包含 A 与 B。
    let siblings_both = super::settle::collect_running_external_siblings(&streams, &key.session);
    assert_eq!(siblings_both.len(), 2);
    assert!(siblings_both.iter().any(|line| line.contains(&id_a)));
    assert!(siblings_both.iter().any(|line| line.contains(&id_b)));

    // 2. 对 A 发起 10s 长等待，随后用户主动停止 A：wait 必须立即唤醒而非等满 10s。
    let (reply_tx, mut reply_rx) = oneshot::channel();
    crate::event::chat::hybrid::wait::wait(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        vec![id_a.clone()],
        WaitMode::All,
        10_000,
        reply_tx,
    );

    assert!(handle_stop_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
        Some(&id_a),
    ));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let outcome = loop {
        if let Ok(res) = reply_rx.try_recv() {
            break res.expect("wait outcome");
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "用户停止目标后 hybrid::wait 必须在 2s 内立即唤醒"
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
            assert!(!timed_out, "user_stop 提前唤醒不应记为 timed_out");
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].agent_id, id_a);
            assert!(agents[0].stopped_by_user, "应标记 stopped_by_user=true");
        }
        other => panic!("unexpected {other:?}"),
    }

    // 3. A 停止后，跨池运行兄弟清单只保留仍在运行的 B，不再包含已停止的 A。
    let siblings_after = super::settle::collect_running_external_siblings(&streams, &key.session);
    assert_eq!(siblings_after.len(), 1);
    assert!(siblings_after[0].contains(&id_b));
    assert!(!siblings_after[0].contains(&id_a));

    shutdown_all_for_exit(&mut streams, None).await;
}

/// V11：外部代理 `Running` 期间调用 `send(interrupt=false)` 入队等待，当前轮结束后自动弹出续跑。
#[tokio::test]
async fn v11_external_send_while_running_queues_and_auto_continues() {
    let fixture = HybridFixture::new("v11-ext-send-queue");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Queue worker".into(),
            task: "slow:0.2".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn slow");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };

    // 运行中发送追问（interrupt=false）：立即返回 queued，不报 external_agent_busy。
    let queued = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "followup:after_queue".into(),
            interrupt: false,
        },
    )
    .await
    .expect("queued send");
    assert!(matches!(
        queued,
        HybridOutcome::InputSent { ref status, .. } if status == "queued"
    ));

    // 等待全部轮次完成：首轮结束后必须自动消费队列并产出第二轮报告 `ack=after_queue`。
    let waited = run_op(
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
    .expect("wait after queued send");
    match waited {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].status, "idle");
            assert_eq!(agents[0].report.as_deref(), Some("ack=after_queue"));
        }
        other => panic!("unexpected {other:?}"),
    }

    shutdown_all_for_exit(&mut streams, None).await;
}

/// V12：外部代理 `Running` 期间调用 `send(interrupt=true)` 立即取消当前轮并改向执行新指令。
#[tokio::test]
async fn v12_external_send_with_interrupt_redirects_running_agent_immediately() {
    let fixture = HybridFixture::new("v12-ext-send-interrupt");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Redirect worker".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };
    // 等待 `hold` 轮次真正进入外部 ACP 执行（收到首条 chunk），再发 `session/cancel` 避免通知早于 `session/prompt` 到达。
    while let Some(ev) = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .ok()
        .flatten()
    {
        dispatch_test_event(&mut state, &mut streams, &persistence, ev);
        if streams
            .hybrid
            .runs
            .get(&agent_id)
            .is_some_and(|h| !h.current_turn_text.is_empty())
        {
            break;
        }
    }

    // 运行中调用 send(interrupt=true)：立即打断 hold 轮次并改向执行 `followup:redirected`。
    let redirected = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "followup:redirected".into(),
            interrupt: true,
        },
    )
    .await
    .expect("interrupt send");
    assert!(matches!(
        redirected,
        HybridOutcome::InputSent { ref status, .. } if status == "running"
    ));

    let waited = run_op(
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
    .expect("wait redirected");
    match waited {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].status, "idle");
            let report = agents[0].report.as_deref().unwrap_or("");
            assert!(
                report.contains("ack=redirected"),
                "打断改向后的新轮输出应包含 ack=redirected: {report:?}"
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    shutdown_all_for_exit(&mut streams, None).await;
}

/// V14：已连接 Daemon 的 TUI 客户端调用 `handle_load_external_agents` 时，本地 `runs` 为空不得把 Daemon
/// 正在运行的 `external` 记录误改写为 `interrupted`。
#[tokio::test]
async fn v14_daemon_connected_client_load_external_agents_does_not_interrupt_live_run() {
    let fixture = HybridFixture::new("v14-daemon-client-no-interrupt");
    let (mut daemon_state, key, persistence, mut daemon_streams, _tx, mut rx) =
        setup_harness(&fixture);

    // 1. Daemon 侧 spawn 一个运行中外部代理并落库 `running`。
    let spawned = run_op(
        &mut daemon_state,
        &mut daemon_streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Daemon live worker".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };

    // 2. 模拟已连接 Daemon 的 TUI 瘦客户端（本地 ChatStreams 无该句柄，但 state.daemon.connected == true）。
    let mut client_state = AppState::demo_lx();
    client_state.daemon.connected = true;
    client_state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    let client_pane = client_state.active_tab().layout.focus();
    {
        let target = client_state.pane_mut_anywhere(client_pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target.lx.chat.session_id = Some(key.session.clone());
    }
    let mut client_streams = ChatStreams::default();

    assert!(handle_load_external_agents(
        &mut client_state,
        &mut client_streams,
        &persistence,
        client_pane,
        &key.session,
    ));

    // 客户端视图与 SQLite DB 必须都保持 `running`，绝不能被客户端误标为 `interrupted`！
    let ui_run = client_state
        .pane_anywhere(client_pane)
        .expect("pane")
        .lx
        .external_agents
        .by_agent(&agent_id)
        .expect("client ui run");
    assert_eq!(ui_run.status, ExternalAgentStatus::Running);

    let db_rec = persistence
        .database()
        .expect("db")
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query")
        .expect("record");
    assert_eq!(
        db_rec.status, "running",
        "已连接 Daemon 的客户端加载列表绝不能把 DB 中的 running 行改写为 interrupted"
    );

    shutdown_all_for_exit(&mut daemon_streams, None).await;
}

/// V15：
/// 1. `lifecycle::interrupt` 必须清空 `queued_messages`；
/// 2. 启用 Daemon 桥接但 SSE 暂未连上（`enabled=true, connected=false`）时不得误中断运行中 external；
/// 3. `Database::recover_all_stale_external_runs` 在 Daemon 启动恢复时可将遗留 `running` 统一收口为 `interrupted`。
#[tokio::test]
async fn v15_interrupt_clears_queue_and_daemon_enabled_guard_with_startup_recovery() {
    let fixture = HybridFixture::new("v15-interrupt-queue-and-recovery");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Queue clear worker".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn hold");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };

    // 1. 运行中入队一条 follow-up，然后显式 interrupt：队列必须被清空。
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "stale queued step".into(),
            interrupt: false,
        },
    )
    .await
    .expect("queue follow-up");
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .queued_messages
            .len(),
        1
    );

    let _ = run_op(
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
    .expect("interrupt");
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .queued_messages
            .is_empty(),
        "interrupt 后 queued_messages 必须清空，防止后续 send 完成后意外执行旧队列"
    );

    // 2. 模拟 TUI 客户端启用了 Daemon 桥接但 SSE 短暂断线（enabled=true, connected=false）。
    let db = persistence.database().expect("db");
    db.update_external_run_state(
        fixture.workspace(),
        &agent_id,
        "running",
        None,
        None,
        None,
        None,
    )
    .expect("set running");
    let mut client_state = AppState::demo_lx();
    client_state.daemon.enabled = true;
    client_state.daemon.connected = false;
    client_state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    let client_pane = client_state.active_tab().layout.focus();
    {
        let target = client_state.pane_mut_anywhere(client_pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target.lx.chat.session_id = Some(key.session.clone());
    }
    let mut client_streams = ChatStreams::default();
    assert!(handle_load_external_agents(
        &mut client_state,
        &mut client_streams,
        &persistence,
        client_pane,
        &key.session,
    ));
    let still_running = db
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query")
        .expect("record");
    assert_eq!(
        still_running.status, "running",
        "daemon.enabled == true 时即使 SSE 短暂断线也不得误恢复"
    );

    // 3. Daemon 重启时全库恢复将遗留 running 统一标为 interrupted。
    let recovered = db.recover_all_stale_external_runs().expect("recover all");
    assert!(recovered >= 1);
    let after = db
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query")
        .expect("record");
    assert_eq!(after.status, "interrupted");

    shutdown_all_for_exit(&mut streams, None).await;
}
