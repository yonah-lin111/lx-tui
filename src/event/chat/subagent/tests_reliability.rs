//! Phase 4 子代理可靠性、暂停等待唤醒信封、`wait_agent` 超时/早唤醒与死句柄清理单元测试。

use std::time::Duration;

use tokio::sync::mpsc;

use super::launch::SubagentFinishGuard;
use super::tests::*;
use super::*;
use crate::app::state::{AssistantStepView, RequestKey, RequestState, ToolCallView, ToolStatus};
use crate::chat::agent::{AgentRole, SubagentOp, SubagentOutcome, WaitMode};
use crate::chat::events::StopReason;
use crate::event::AppEvent;

async fn drive_wait_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    events: &mut mpsc::UnboundedReceiver<AppEvent>,
    reply_rx: &mut tokio::sync::oneshot::Receiver<Result<SubagentOutcome, HostError>>,
) -> Result<SubagentOutcome, HostError> {
    loop {
        tokio::select! {
            result = &mut *reply_rx => return result.expect("wait reply"),
            event = events.recv() => {
                let Some(event) = event else {
                    panic!("event channel closed before wait settled");
                };
                if let AppEvent::SubagentWaitReady {
                    key,
                    targets,
                    timed_out,
                    all,
                    mode,
                    timeout_ms,
                    auto_continue,
                    reply,
                } = event
                {
                    handle_subagent_wait_ready(
                        state,
                        streams,
                        persistence,
                        key,
                        targets,
                        timed_out,
                        all,
                        mode,
                        timeout_ms,
                        auto_continue,
                        reply,
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn subagent_finish_guard_emits_failed_on_drop_and_panic_but_silent_when_sent() {
    let key = RequestKey {
        pane: crate::tiling::PaneId::alloc(),
        session: "sess-panic-child".into(),
        generation: 3,
    };

    // 1. drop without mark_sent -> emits Finished(Failed("subagent task panicked"))
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let _guard = SubagentFinishGuard::new(key.clone(), tx);
    }
    let ev = rx.try_recv().expect("guard must emit Finished on drop");
    match ev {
        AppEvent::ChatNet(crate::event::chat::ChatNetEvent::Finished {
            key: ev_key,
            reason,
            ..
        }) => {
            assert_eq!(ev_key, key);
            assert_eq!(
                reason,
                StopReason::Failed {
                    code: "subagent task panicked".into()
                }
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // 2. panic inside tokio::spawn -> Drop unwinds and emits Finished(Failed)
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let key2 = key.clone();
    let join = tokio::spawn(async move {
        let _guard = SubagentFinishGuard::new(key2, tx2);
        panic!("simulated subagent panic");
    })
    .await;
    assert!(join.expect_err("task must panic").is_panic());
    let ev2 = rx2.try_recv().expect("panic unwind must emit Finished");
    assert!(matches!(
        ev2,
        AppEvent::ChatNet(crate::event::chat::ChatNetEvent::Finished {
            reason: StopReason::Failed { ref code },
            ..
        }) if code == "subagent task panicked"
    ));

    // 3. mark_sent -> silent on drop
    let (tx3, mut rx3) = mpsc::unbounded_channel();
    {
        let mut guard = SubagentFinishGuard::new(key, tx3);
        guard.mark_sent();
    }
    assert!(rx3.try_recv().is_err(), "marked guard must emit nothing");
}

#[tokio::test]
async fn cancel_for_session_with_dead_handle_marks_db_terminal_cancelled() {
    let (fixture, mut state, key, persistence, mut streams, parent) = setup_parent();
    let SubagentOutcome::Spawned { agent_id, .. } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-dead-spawn"),
        spawn_op(AgentRole::Explorer, "Dead handle", "task"),
    )
    .await
    .expect("spawn") else {
        panic!("expected spawned");
    };
    let child_session = child_of(&streams, &agent_id);
    let child_assistant = streams
        .subagents
        .get(&child_session)
        .expect("handle")
        .child_assistant_id
        .clone();

    // 丢弃或模拟死掉的 cancel 接收端（取消通道没有接收端时 send(true) 返回 Err）。
    let (dead_tx, dead_rx) = tokio::sync::watch::channel(false);
    drop(dead_rx);
    streams
        .subagents
        .get_mut(&child_session)
        .expect("handle")
        .cancel = dead_tx;

    let changed = lifecycle::cancel_for_session_with_state(
        &mut state,
        &mut streams,
        &persistence,
        &parent,
        Some(&agent_id),
        None,
    );
    assert!(changed, "死句柄落库结算应标记状态变化");
    assert!(!streams.subagents.contains_key(&child_session));

    let db = persistence.database().expect("db");
    let rec = db
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")
        .into_iter()
        .find(|r| r.agent_id == agent_id)
        .expect("record");
    assert_eq!(rec.status, STATUS_CANCELLED);
    let child_msgs = db
        .load_chat_session(fixture.workspace(), &child_session)
        .expect("load")
        .unwrap_or_default();
    let ast = child_msgs
        .iter()
        .find(|m| m.external_id == child_assistant)
        .expect("assistant msg");
    assert_ne!(ast.status, "streaming");
}

#[tokio::test]
async fn drain_reports_includes_still_running_siblings_only_when_active() {
    let (fixture, mut state, key, persistence, mut streams, parent) = setup_parent();
    let SubagentOutcome::Spawned {
        agent_id: first_id, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-drain-1"),
        spawn_op(AgentRole::Explorer, "First explorer", "scan part 1"),
    )
    .await
    .expect("spawn 1")
    else {
        panic!("expected spawned 1");
    };
    let SubagentOutcome::Spawned {
        agent_id: second_id,
        nickname: second_nick,
        ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-drain-2"),
        spawn_op(AgentRole::Executor, "Second executor", "fix part 2"),
    )
    .await
    .expect("spawn 2")
    else {
        panic!("expected spawned 2");
    };
    let first_session = child_of(&streams, &first_id);
    let second_session = child_of(&streams, &second_id);

    // 切主会话回 Idle，使第 1 个子代理失败时立即触发 drain_reports，而第 2 个仍在运行。
    {
        let pane = state.pane_mut_anywhere(key.pane).expect("pane");
        pane.lx.chat.request = RequestState::Idle;
        pane.lx.chat.status.streaming = false;
        pane.lx.chat.queue.clear();
    }
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &first_session,
        StopReason::Failed {
            code: "http 500".into(),
        },
    );

    let db = persistence.database().expect("db");
    let msgs = db
        .load_chat_session(fixture.workspace(), &parent)
        .expect("load")
        .unwrap_or_default();
    let first_envelope = msgs
        .iter()
        .filter(|m| m.role == "user")
        .flat_map(|m| m.parts.iter())
        .map(|p| p.content.as_str())
        .find(|text| text.contains("[local runtime] subagent reports:"))
        .expect("first report envelope");
    assert!(
        first_envelope.contains("Background subagents still running:"),
        "envelope must list running sibling:\n{first_envelope}"
    );
    let expected_nick = second_nick.unwrap_or_else(|| second_id.clone());
    assert!(
        first_envelope.contains(&expected_nick)
            && first_envelope.contains(&second_id)
            && first_envelope.contains("role=\"executor\"")
            && first_envelope.contains("status=\"running\"")
            && first_envelope.contains("Second executor"),
        "missing sibling details:\n{first_envelope}"
    );
    assert!(
        first_envelope.contains("do NOT call `wait_agent`")
            && first_envelope.contains("you will be woken automatically when they finish"),
        "missing pause-and-wait note:\n{first_envelope}"
    );

    // 切主会话再次回 Idle，第 2 个子代理完成 -> 无仍在运行的兄弟，不再包含 still_running 段。
    {
        let pane = state.pane_mut_anywhere(key.pane).expect("pane");
        pane.lx.chat.request = RequestState::Idle;
        pane.lx.chat.status.streaming = false;
        pane.lx.chat.queue.clear();
    }
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &second_session,
        StopReason::Complete,
    );
    let msgs_after = db
        .load_chat_session(fixture.workspace(), &parent)
        .expect("load after")
        .unwrap_or_default();
    let last_envelope = msgs_after
        .iter()
        .rev()
        .filter(|m| m.role == "user")
        .flat_map(|m| m.parts.iter())
        .map(|p| p.content.as_str())
        .find(|text| text.contains("[local runtime] subagent reports:"))
        .expect("second report envelope");
    assert!(
        !last_envelope.contains("Background subagents still running:"),
        "completed batch must omit still_running section:\n{last_envelope}"
    );
}

#[tokio::test]
async fn wait_all_respects_timeout_ms_and_tracks_running_progress() {
    let (_fixture, mut state, key, persistence, mut streams, _parent) = setup_parent();
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(events_tx);

    let SubagentOutcome::Spawned { agent_id, .. } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-wait-timeout"),
        spawn_op(AgentRole::Explorer, "Slow worker", "do work"),
    )
    .await
    .expect("spawn") else {
        panic!("expected spawned");
    };
    let child_session = child_of(&streams, &agent_id);
    // 模拟已执行 2 步工具调用（供进度快照采集）。
    if let Some(handle) = streams.subagents.get_mut(&child_session) {
        let ast_id = handle.child_assistant_id.clone();
        if let Some(msg) = handle.chat.messages.iter_mut().find(|m| m.id == ast_id) {
            msg.steps.push(AssistantStepView::Tool {
                position: 0,
                call: ToolCallView {
                    call_id: "t1".into(),
                    name: "read".into(),
                    position: 0,
                    arguments_json: "{}".into(),
                    status: ToolStatus::Completed,
                    summary: None,
                    error: None,
                    result_json: None,
                    detail: None,
                    model_output: None,
                },
            });
            msg.steps.push(AssistantStepView::Tool {
                position: 1,
                call: ToolCallView {
                    call_id: "t2".into(),
                    name: "search".into(),
                    position: 1,
                    arguments_json: "{}".into(),
                    status: ToolStatus::Running,
                    summary: None,
                    error: None,
                    result_json: None,
                    detail: None,
                    model_output: None,
                },
            });
        }
    }

    let progress = wait::collect_running_progress(
        &streams,
        std::slice::from_ref(&agent_id),
        crate::db::now_ms() + 100,
    );
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].tool_steps, 2);
    assert_eq!(progress[0].last_tool.as_deref(), Some("search"));
    assert!(progress[0].elapsed_ms >= 100);

    let (reply, mut reply_rx) = tokio::sync::oneshot::channel();
    handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key,
        Some("c-wait-timeout-call"),
        SubagentOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 40,
        },
        reply,
    );
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        drive_wait_ready(
            &mut state,
            &mut streams,
            &persistence,
            &mut events_rx,
            &mut reply_rx,
        ),
    )
    .await
    .expect("wait_for=all must return on real timeout_ms")
    .expect("wait outcome");

    let SubagentOutcome::Waited {
        timed_out, agents, ..
    } = outcome
    else {
        panic!("expected waited");
    };
    assert!(
        timed_out,
        "wait_for=all must return timed_out=true when deadline expires"
    );
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent_id, agent_id);
    assert_eq!(agents[0].status, STATUS_RUNNING);
}

#[tokio::test]
async fn wait_all_wakes_early_when_one_target_fails_while_sibling_keeps_running() {
    let (_fixture, mut state, key, persistence, mut streams, _parent) = setup_parent();
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(events_tx);

    let SubagentOutcome::Spawned {
        agent_id: fail_id, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-ef-1"),
        spawn_op(AgentRole::Explorer, "Failing child", "fail fast"),
    )
    .await
    .expect("spawn fail")
    else {
        panic!("expected spawned");
    };
    let SubagentOutcome::Spawned {
        agent_id: slow_id, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-ef-2"),
        spawn_op(AgentRole::Explorer, "Running sibling", "keep running"),
    )
    .await
    .expect("spawn slow")
    else {
        panic!("expected spawned");
    };
    let fail_session = child_of(&streams, &fail_id);

    let (reply, mut reply_rx) = tokio::sync::oneshot::channel();
    handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("c-ef-wait"),
        SubagentOp::Wait {
            targets: vec![fail_id.clone(), slow_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 60_000,
        },
        reply,
    );

    // 只让第一个子代理失败，第二个继续运行。
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &fail_session,
        StopReason::Failed {
            code: "http 429".into(),
        },
    );

    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        drive_wait_ready(
            &mut state,
            &mut streams,
            &persistence,
            &mut events_rx,
            &mut reply_rx,
        ),
    )
    .await
    .expect("wait_for=all must wake immediately when one target fails")
    .expect("wait outcome");

    let SubagentOutcome::Waited {
        timed_out, agents, ..
    } = outcome
    else {
        panic!("expected waited");
    };
    assert!(!timed_out, "early-fail wakeup must not report timed_out");
    assert_eq!(agents.len(), 2);
    let failed_view = agents.iter().find(|a| a.agent_id == fail_id).expect("fail");
    assert_eq!(failed_view.status, STATUS_FAILED);
    assert!(failed_view.report.is_some());
    let running_view = agents
        .iter()
        .find(|a| a.agent_id == slow_id)
        .expect("running");
    assert_eq!(running_view.status, STATUS_RUNNING);
    assert_eq!(running_view.report, None);
}

#[tokio::test]
async fn close_agent_immediately_marks_cancelled_in_list_and_shuts_down_child_processes() {
    let (fixture, mut state, key, persistence, mut streams, _parent) = setup_parent();

    let SubagentOutcome::Spawned { agent_id, .. } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-close-spawn"),
        spawn_op(AgentRole::Monitor, "Sleep worker", "sleep 30"),
    )
    .await
    .expect("spawn") else {
        panic!("expected spawned");
    };
    let child_session = child_of(&streams, &agent_id);

    // 在子会话的 ProcessManager 里挂一个真实长耗时子进程（模拟 write_stdin 正在等待 sleep 30）。
    let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
    let manager = streams
        .runtimes
        .get_or_create(fixture.workspace().to_path_buf(), &child_session, ui_tx)
        .manager()
        .clone();
    let exec_result = manager
        .exec(
            crate::chat::process::ExecArgs {
                cmd: "sleep 30".into(),
                workdir: None,
                shell: None,
                yield_time_ms: 50,
                max_output_tokens: 500,
                tty: false,
                login: false,
                background: true,
                timeout_ms: None,
            },
            fixture.workspace(),
            "c-child-sleep",
        )
        .await
        .expect("spawn sleep process");
    assert_eq!(manager.running_count(), 1);
    let proc_id = exec_result.session_id;

    // 调用 close_agent：即使子句柄尚未完成 finish_subagent_with_billing，list_agents 也必须立刻不再显示 running。
    let closed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-close-now"),
        SubagentOp::Close {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("close");
    assert!(matches!(closed, SubagentOutcome::Closed { .. }));

    let listed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-list-after-close"),
        SubagentOp::List {
            path_prefix: None,
            include_private: false,
        },
    )
    .await
    .expect("list");
    let SubagentOutcome::Listed { agents } = listed else {
        panic!("expected listed");
    };
    let target = agents
        .iter()
        .find(|item| item.agent_id == agent_id)
        .expect("closed agent in list");
    assert_eq!(
        target.status, STATUS_CANCELLED,
        "list_agents must immediately project cancelled after close_agent"
    );

    // 子代理的后台 sleep 30 进程必须在短时间内被立即终止（不再等到 30 秒自然结束）。
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while manager.running_count() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        manager.running_count(),
        0,
        "child ProcessManager process {proc_id} must be terminated immediately on close_agent"
    );
}

#[tokio::test]
async fn cancel_for_session_does_not_cancel_same_agent_path_in_other_root_session() {
    let (_fixture, mut state, key, persistence, mut streams, parent) = setup_parent();
    let SubagentOutcome::Spawned {
        agent_id: agent_a, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-iso-a"),
        spawn_op(AgentRole::Explorer, "Session A", "task"),
    )
    .await
    .expect("spawn a")
    else {
        panic!("expected spawned");
    };
    let SubagentOutcome::Spawned {
        agent_id: agent_b, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("c-iso-b"),
        spawn_op(AgentRole::Explorer, "Session B", "task"),
    )
    .await
    .expect("spawn b")
    else {
        panic!("expected spawned");
    };
    let child_a = child_of(&streams, &agent_a);
    let child_b = child_of(&streams, &agent_b);
    let (cancel_a, rx_a) = tokio::sync::watch::channel(false);
    let (cancel_b, rx_b) = tokio::sync::watch::channel(false);
    {
        let handle_a = streams.subagents.get_mut(&child_a).expect("a");
        handle_a.cancel = cancel_a;
        handle_a.agent_path = "/root/turing".into();
    }
    {
        // 将 B 移到另一棵独立 root_session 下且复用同名 `/root/turing`。
        let handle_b = streams.subagents.get_mut(&child_b).expect("b");
        handle_b.root_session = "root-other".into();
        handle_b.parent.session = "root-other".into();
        handle_b.agent_path = "/root/turing".into();
        handle_b.cancel = cancel_b;
        handle_b.closed_without_report = false;
    }

    assert!(lifecycle::cancel_for_session(
        &mut streams,
        &parent,
        Some(&agent_a),
        Some("/root/turing"),
    ));
    assert!(
        *rx_a.borrow(),
        "target session's /root/turing must be cancelled"
    );
    assert!(
        !*rx_b.borrow(),
        "other root session's /root/turing must NOT be cancelled"
    );
    assert!(
        !streams.subagents[&child_b].closed_without_report,
        "other root session's handle must not be marked closed_without_report"
    );
}
