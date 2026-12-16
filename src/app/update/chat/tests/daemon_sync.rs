//! 本地共享 Daemon SSE 事件扇出、多窗格同步与后台阻塞提醒单元测试。

use super::*;
use crate::daemon::{
    ActiveSessionsResponse, AttentionPrompt, DaemonClientEvent, DaemonEvent, EventEnvelope,
    LivePartSnapshot, LiveTurnSnapshot, SessionActivitySummary, SessionRunStatus,
    SessionSnapshotResponse,
};
use ratatui::layout::Direction;

#[test]
fn two_panes_on_same_session_receive_identical_deltas_and_settle_together() {
    let mut state = ready_state("shared");
    let pane_a = focus_pane(&state);
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane_a, Direction::Vertical)
        .expect("split");
    state.pane_mut_anywhere(pane_b).expect("b").view = crate::app::state::PaneView::Lx;
    state
        .pane_mut_anywhere(pane_a)
        .expect("a")
        .lx
        .chat
        .session_id = Some("sess-sync".into());
    state
        .pane_mut_anywhere(pane_b)
        .expect("b")
        .lx
        .chat
        .session_id = Some("sess-sync".into());

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 1_000,
                event: DaemonEvent::SessionExecutionStarted {
                    session_id: "sess-sync".into(),
                    workspace: "/ws".into(),
                    title: "Shared".into(),
                    generation: 1,
                    user_message_id: "u1".into(),
                    user_text: "hello".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    assistant_message_id: "a1".into(),
                    assistant_sequence: 1,
                    model: None,
                    started_at_ms: 1_000,
                    turn_context: None,
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 1_020,
                event: DaemonEvent::PartDelta {
                    session_id: "sess-sync".into(),
                    generation: 1,
                    assistant_message_id: "a1".into(),
                    position: 0,
                    kind: "text".into(),
                    delta: "live token stream".into(),
                    completed_at_ms: None,
                },
            },
        ]),
    ));

    for pane in [pane_a, pane_b] {
        let p = state.pane_anywhere(pane).expect("pane");
        assert!(p.lx.chat.request.is_busy());
        assert!(p.lx.chat.status.streaming);
        let asst =
            p.lx.chat
                .messages
                .iter()
                .find(|m| m.id == "a1")
                .expect("asst");
        let text: String = asst.text_parts().map(|pt| pt.content.as_str()).collect();
        assert_eq!(text, "live token stream");
    }

    // 结算事件同时把两个窗格收口回 Idle。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 3,
            timestamp_ms: 2_000,
            event: DaemonEvent::SessionExecutionSettled {
                session_id: "sess-sync".into(),
                generation: 1,
                assistant_message_id: "a1".into(),
                status: "complete".into(),
                stop_reason: Some("complete".into()),
                error_code: None,
                input_tokens: Some(100),
                output_tokens: Some(40),
                cache_read_tokens: None,
                duration_ms: None,
                cost_usd: None,
                revision: 2,
            },
        }]),
    ));
    assert!(state.daemon.active_sessions.is_empty());
    for pane in [pane_a, pane_b] {
        let p = state.pane_anywhere(pane).expect("pane");
        assert!(!p.lx.chat.request.is_busy());
        assert_eq!(p.lx.chat.revision, 2);
    }
}

#[test]
fn background_attention_raises_pane_toast_once_and_updates_status() {
    let mut state = ready_state("bg");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-fg".into());

    let ev = EventEnvelope {
        seq: 10,
        timestamp_ms: 5_000,
        event: DaemonEvent::AttentionRaised {
            session_id: "sess-bg".into(),
            workspace: "/ws".into(),
            title: "Deploy checks".into(),
            request_id: "req-99".into(),
            prompt: AttentionPrompt::SandboxApproval {
                command_preview: "cargo publish".into(),
                reason: "network".into(),
                cwd: "/ws".into(),
            },
        },
    };
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![ev.clone()])
    ));
    assert_eq!(
        state.daemon.status_for("sess-bg"),
        Some(SessionRunStatus::NeedsApproval)
    );
    let toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("background attention must show pane toast");
    assert!(toast.message.contains("Deploy checks"));
    assert!(toast.message.contains("needs approval"));

    // 清掉 toast 后，相同 request_id 不得重复提醒。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    let ev_dup = EventEnvelope { seq: 11, ..ev };
    on_daemon_client_event(&mut state, DaemonClientEvent::Events(vec![ev_dup]));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_none(),
        "同一 request_id 不得重复弹 toast"
    );

    // 批复消解后恢复为 Running。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 12,
            timestamp_ms: 5_500,
            event: DaemonEvent::AttentionResolved {
                session_id: "sess-bg".into(),
                request_id: "req-99".into(),
            },
        }]),
    );
    assert_eq!(
        state.daemon.status_for("sess-bg"),
        Some(SessionRunStatus::Running)
    );
}

#[test]
fn connected_event_hydrates_active_and_requests_snapshot_for_bound_pane() {
    let mut state = ready_state("hydrate");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-live".into());
    state.effects.clear();

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Connected {
            version_drift: true,
            active: ActiveSessionsResponse {
                seq: 5,
                sessions: vec![SessionActivitySummary {
                    session_id: "sess-live".into(),
                    workspace: "/ws".into(),
                    title: "Live".into(),
                    status: SessionRunStatus::Running,
                    generation: 2,
                    started_at_ms: 1_000,
                    phase_label: "Working...".into(),
                }],
            },
        }
    ));
    assert!(state.daemon.connected);
    assert!(state.daemon.version_drift);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::RequestDaemonSessionSnapshot { pane: Some(p), session_id }
            if *p == pane && session_id == "sess-live"
    )));

    // 回投快照直接把窗格还原到 Streaming + 已产出内容。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SessionSnapshot {
            pane: Some(pane),
            snapshot: Box::new(SessionSnapshotResponse {
                snapshot_seq: 6,
                session_id: "sess-live".into(),
                live: Some(LiveTurnSnapshot {
                    session_id: "sess-live".into(),
                    workspace: "/ws".into(),
                    generation: 2,
                    assistant_message_id: "a-live".into(),
                    assistant_sequence: 1,
                    user_message_id: "u-live".into(),
                    user_text: "go".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    turn_context: None,
                    is_steered: false,
                    title: "Live".into(),
                    model: None,
                    started_at_ms: 1_000,
                    phase_label: "Working...".into(),
                    output_tokens: 42,
                    context_tokens: Some(1_200),
                    parts: vec![LivePartSnapshot {
                        position: 0,
                        kind: "text".into(),
                        content: "partial output".into(),
                        started_at_ms: Some(1_010),
                        ended_at_ms: Some(1_020),
                        completed_at_ms: None,
                    }],
                    tools: vec![],
                    context_injections: Vec::new(),
                    pending_attentions: Default::default(),
                }),
            }),
        }
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.chat.request.is_busy());
    assert_eq!(target.lx.chat.messages.len(), 2);
    assert_eq!(
        target.lx.chat.messages[1]
            .text_parts()
            .next()
            .expect("part")
            .content,
        "partial output"
    );
}

#[test]
fn turn_submitted_binds_session_clears_draft_and_requests_snapshot() {
    let mut state = ready_state("submit");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.input = "hello world".into();
        target.lx.chat.request = RequestState::Committing {
            generation: 1,
            draft: "hello world".into(),
            record_history: true,
        };
    }
    state.effects.clear();

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 1,
            session_id: "sess-new".into(),
            daemon_generation: 7,
            user_message_id: "u-7".into(),
            user_text: "hello world".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "asst-7".into(),
            assistant_sequence: 1,
            title: "hello world".into(),
            record_history: true,
            turn_context: None,
        }
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.session_id.as_deref(), Some("sess-new"));
    assert_eq!(target.lx.chat.session_title.as_deref(), Some("hello world"));
    assert!(target.lx.input.is_empty(), "提交成功后应清空草稿");
    assert!(target.lx.chat.request.is_busy());
    assert_eq!(target.lx.chat.messages.len(), 2);
    assert_eq!(
        target.lx.chat.messages[0].role, "user",
        "用户消息必须在助手消息上方"
    );
    assert_eq!(target.lx.chat.messages[1].role, "assistant");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::RequestDaemonSessionSnapshot { pane: Some(p), session_id }
            if *p == pane && session_id == "sess-new"
    )));
}

/// 回归：即使旧版顺序或先到 `PartDelta` 后到 `SessionSnapshot`（先有 assistant 后补 user），
/// 用户消息也必须严格排在助手消息上方，且正文开始时自动关闭前面的开放思考块。
#[test]
fn late_user_message_in_snapshot_always_orders_before_assistant_and_closes_thinking() {
    let mut state = ready_state("order");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-ord".into());

    // 1. 先收到 assistant 的思考与正文增量（此时尚无 user 消息）。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 1_000,
                event: DaemonEvent::PartDelta {
                    session_id: "sess-ord".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    position: 0,
                    kind: "reasoning".into(),
                    delta: "plan".into(),
                    completed_at_ms: None,
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 1_100,
                event: DaemonEvent::PartDelta {
                    session_id: "sess-ord".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    position: 1,
                    kind: "text".into(),
                    delta: "answer".into(),
                    completed_at_ms: None,
                },
            },
        ]),
    );
    {
        let asst = &state.pane_anywhere(pane).expect("pane").lx.chat.messages[0];
        let reasoning = asst.reasoning_parts().next().expect("reasoning");
        assert!(
            reasoning.completed_at_ms.is_some(),
            "正文开始后前面的开放思考块必须自动封闭"
        );
    }

    // 2. 随后快照到达补回 user_message_id：user 必须插到 index 0，assistant 仍在 index 1。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SessionSnapshot {
            pane: Some(pane),
            snapshot: Box::new(SessionSnapshotResponse {
                snapshot_seq: 2,
                session_id: "sess-ord".into(),
                live: Some(LiveTurnSnapshot {
                    session_id: "sess-ord".into(),
                    workspace: "/ws".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    assistant_sequence: 1,
                    user_message_id: "u-1".into(),
                    user_text: "这个agent项目有什么功能".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    turn_context: None,
                    is_steered: false,
                    title: "这个agent项目有什么功能".into(),
                    model: None,
                    started_at_ms: 900,
                    phase_label: "Working...".into(),
                    output_tokens: 10,
                    context_tokens: None,
                    parts: vec![
                        LivePartSnapshot {
                            position: 0,
                            kind: "reasoning".into(),
                            content: "plan".into(),
                            started_at_ms: Some(1_000),
                            ended_at_ms: Some(1_050),
                            completed_at_ms: Some(1_050),
                        },
                        LivePartSnapshot {
                            position: 1,
                            kind: "text".into(),
                            content: "answer".into(),
                            started_at_ms: Some(1_100),
                            ended_at_ms: Some(1_100),
                            completed_at_ms: None,
                        },
                    ],
                    tools: vec![],
                    context_injections: Vec::new(),
                    pending_attentions: Default::default(),
                }),
            }),
        },
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.messages.len(), 2);
    assert_eq!(target.lx.chat.messages[0].role, "user");
    assert_eq!(target.lx.chat.messages[0].id, "u-1");
    assert_eq!(target.lx.chat.messages[1].role, "assistant");
    assert_eq!(target.lx.chat.messages[1].id, "a-1");
    assert_eq!(
        target.lx.chat.session_title.as_deref(),
        Some("这个agent项目有什么功能")
    );
}

#[test]
fn live_tool_projection_derives_rich_detail_for_ask_and_plan() {
    let mut state = ready_state("tool-detail");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-tools".into());

    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 1_000,
                event: DaemonEvent::ToolUpdated {
                    session_id: "sess-tools".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    tool: crate::daemon::protocol::LiveToolSnapshot {
                        call_id: "c-ask".into(),
                        name: "ask".into(),
                        position: 0,
                        arguments_json:
                            r#"{"questions":[{"id":"q1","header":"Demo","question":"Pick one?","options":[{"label":"A","description":"opt A"}]}]}"#
                                .into(),
                        status: "completed".into(),
                        summary_json: None,
                        error: None,
                        result_json: Some(
                            r#"{"tool":"ask","questions":[{"id":"q1","header":"Demo","question":"Pick one?","answers":["A"]}]}"#
                                .into(),
                        ),
                    },
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 1_100,
                event: DaemonEvent::ToolUpdated {
                    session_id: "sess-tools".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    tool: crate::daemon::protocol::LiveToolSnapshot {
                        call_id: "c-plan".into(),
                        name: "update_plan".into(),
                        position: 1,
                        arguments_json:
                            r#"{"plan":[{"step":"Create demo","status":"in_progress"}]}"#.into(),
                        status: "completed".into(),
                        summary_json: None,
                        error: None,
                        result_json: Some(
                            r#"{"tool":"update_plan","plan":[{"step":"Create demo","status":"in_progress"}]}"#
                                .into(),
                        ),
                    },
                },
            },
        ]),
    );

    let asst = &state.pane_anywhere(pane).expect("pane").lx.chat.messages[0];
    let ask_call = asst.steps[0].tool().expect("ask tool");
    assert!(
        matches!(
            ask_call.detail.as_deref(),
            Some(crate::app::state::ToolDetailView::Ask(_))
        ),
        "live Ask 工具必须派生 AskDetailView，不能回退成裸 JSON"
    );
    let plan_call = asst.steps[1].tool().expect("plan tool");
    assert!(
        matches!(
            plan_call.detail.as_deref(),
            Some(crate::app::state::ToolDetailView::Plan(_))
        ),
        "live Plan 工具必须派生 PlanSnapshotView，不能回退成裸 JSON"
    );
}

#[test]
fn subagent_updated_event_refreshes_agents_list_and_reloads_loaded_child() {
    let mut state = ready_state("subagent-sync");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-parent".into());
        let mut run =
            crate::app::state::SubagentRun::from_record(&crate::db::chat::SubagentRecord {
                agent_id: "agent-turing".into(),
                parent_session_id: "sess-parent".into(),
                spawn_message_id: None,
                child_session_id: "sess-child-1".into(),
                nickname: Some("Turing".into()),
                agent_path: "/root/turing".into(),
                role: crate::chat::agent::AgentRole::Explorer,
                title: "Audit demo".into(),
                model_provider: "p".into(),
                model_id: "m".into(),
                model_variant: None,
                status: "running".into(),
                created_at_ms: 1_000,
                completed_at_ms: None,
                report_json: None,
                report_delivered: false,
            });
        run.loaded = true;
        target.lx.agents.runs.push(run);
    }
    state.effects.clear();

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 2_000,
            event: DaemonEvent::SubagentUpdated {
                parent_session_id: "sess-parent".into(),
                child_session_id: "sess-child-1".into(),
            },
        }]),
    ));

    let run = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .agents
        .by_agent("agent-turing")
        .expect("run");
    assert!(!run.loaded, "收到 SubagentUpdated 后应允许重载子会话内容");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::ListSubagents { pane: p, parent_session }
            if *p == pane && parent_session == "sess-parent"
    )));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::LoadSubagentSession { pane: p, agent_id, child_session }
            if *p == pane && agent_id == "agent-turing" && child_session == "sess-child-1"
    )));
}

#[test]
fn context_usage_updated_refreshes_first_turn_status_and_tracks_latest_step() {
    let mut state = ready_state("ctx-live");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-first".into());

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::ContextUsageUpdated {
                session_id: "sess-first".into(),
                generation: 1,
                context_tokens: 4_200,
            },
        }]),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.context_tokens, Some(4_200));
    assert_eq!(target.lx.chat.status.input_tokens, Some(4_200));

    // 多步工具循环期间按最新步骤上下文占用自动刷新，不跨步累加。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 1_500,
            event: DaemonEvent::ContextUsageUpdated {
                session_id: "sess-first".into(),
                generation: 1,
                context_tokens: 9_800,
            },
        }]),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.context_tokens, Some(9_800));
    assert_eq!(target.lx.chat.status.input_tokens, Some(9_800));
}

#[test]
fn session_execution_settled_recomputes_context_tokens_immediately() {
    let mut state = ready_state("ctx-settled");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-settled".into());

    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 1_000,
                event: DaemonEvent::SessionExecutionStarted {
                    session_id: "sess-settled".into(),
                    workspace: "/ws".into(),
                    title: "First Q".into(),
                    generation: 1,
                    user_message_id: "u-1".into(),
                    user_text: "hello".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    assistant_message_id: "a-1".into(),
                    assistant_sequence: 1,
                    model: None,
                    started_at_ms: 1_000,
                    turn_context: None,
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 2_000,
                event: DaemonEvent::SessionExecutionSettled {
                    session_id: "sess-settled".into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    status: "complete".into(),
                    stop_reason: Some("complete".into()),
                    error_code: None,
                    input_tokens: Some(3_000),
                    output_tokens: Some(500),
                    cache_read_tokens: None,
                    duration_ms: None,
                    cost_usd: None,
                    revision: 2,
                },
            },
        ]),
    );

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.context_tokens,
        Some(3_500),
        "结算事件应立即重算 context_tokens，不依赖后续 LoadChatSession"
    );
    assert_eq!(target.lx.chat.status.input_tokens, Some(3_500));
}

#[test]
fn in_process_stream_finished_refreshes_status_immediately() {
    use crate::app::state::RequestKey;
    use crate::chat::events::StopReason;
    use crate::db::chat::Usage;

    let mut state = ready_state("ctx-inproc");
    let pane = focus_pane(&state);
    let key = RequestKey {
        pane,
        session: "sess-inproc".into(),
        generation: 1,
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-inproc".into());
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a-1".into(),
        };
        target.lx.chat.messages.push(ChatMessageView {
            id: "a-1".into(),
            sequence: 1,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: 0,
            shell: None,
            steps: vec![],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: vec![],
            attachments: vec![],
            turn_context: None,
        });
    }

    assert!(crate::app::update::chat::on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage {
            input: Some(2_400),
            output: Some(300),
            ..Default::default()
        },
        Usage::default(),
        Default::default(),
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.context_tokens, Some(2_700));
    assert_eq!(
        target.lx.chat.status.input_tokens,
        Some(2_700),
        "进程内终态收到 usage 后应立即刷新状态栏，不拖到 on_finish_ack"
    );
}

#[test]
fn external_agent_updated_queues_deduped_load_external_agents_effect() {
    let mut state = ready_state("ext-live");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-ext".into());
    state.effects.clear();

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 1_000,
                event: DaemonEvent::ExternalAgentUpdated {
                    parent_session_id: "sess-ext".into(),
                    agent_id: "ext-1".into(),
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 1_100,
                event: DaemonEvent::ExternalAgentUpdated {
                    parent_session_id: "sess-ext".into(),
                    agent_id: "ext-1".into(),
                },
            },
        ]),
    ));

    let load_count = state
        .effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                crate::app::effects::Effect::LoadExternalAgents { pane: p, session_id }
                    if *p == pane && session_id == "sess-ext"
            )
        })
        .count();
    assert_eq!(
        load_count, 1,
        "连续 ExternalAgentUpdated 应去重只入队一次 LoadExternalAgents"
    );
}

#[test]
fn daemon_turn_submitted_cancels_in_memory_pending_preview_rounds() {
    use crate::chat::tools::preview::{GrillMeQuestion, GrillMeRoundPayload, PreviewPayload};
    use crate::db::preview::PreviewStatus;

    let mut state = ready_state("preview-daemon-cancel");
    let pane = focus_pane(&state);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Round 1".into(),
        questions: vec![GrillMeQuestion {
            id: "Q1".into(),
            title: "T".into(),
            body: "B".into(),
            recommended: "R".into(),
            example: None,
            options: Vec::new(),
        }],
    });
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-prev".into());
        target.lx.chat.request = RequestState::Committing {
            generation: 1,
            draft: "who are you".into(),
            record_history: true,
        };
        target
            .lx
            .preview
            .push_pending("call-prev-1".into(), 1, payload);
        assert!(target.lx.preview.has_pending());
    }

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 1,
            session_id: "sess-prev".into(),
            daemon_generation: 1,
            user_message_id: "u-bypass".into(),
            user_text: "who are you".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "a-bypass".into(),
            assistant_sequence: 2,
            title: "Title".into(),
            record_history: true,
            turn_context: None,
        },
    ));

    let preview = &state.pane_anywhere(pane).expect("pane").lx.preview;
    assert!(!preview.has_pending());
    assert_eq!(preview.rounds[0].status, PreviewStatus::Cancelled);
    assert!(preview.rounds[0].collapsed);
}

#[test]
fn daemon_session_execution_started_cancels_pending_preview_on_terminal_hosted_lx_native_pane() {
    use crate::app::state::PaneView;
    use crate::chat::tools::preview::{GrillMeQuestion, GrillMeRoundPayload, PreviewPayload};
    use crate::db::preview::PreviewStatus;

    let mut state = ready_state("preview-terminal-lx-native-cancel");
    let pane = focus_pane(&state);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Round 1".into(),
        questions: vec![GrillMeQuestion {
            id: "Q1".into(),
            title: "T".into(),
            body: "B".into(),
            recommended: "R".into(),
            example: None,
            options: Vec::new(),
        }],
    });
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        // 模拟外层 TUI 中终端托管的嵌套 `lx-native` (`lxc`) 窗格：view 是 Terminal，通过 OSC 777 绑定会话。
        target.view = PaneView::Terminal;
        target.lx.chat.session_id = None;
        target.terminal_agent_session = Some((
            crate::detect::AgentKind::Lx,
            crate::app::state::AgentSessionBinding {
                session_id: "sess-native".into(),
                title: None,
                manual: false,
            },
        ));
        assert_eq!(target.effective_lx_session_id(), Some("sess-native"));
        target
            .lx
            .preview
            .push_pending("call-native-1".into(), 1, payload);
        assert!(target.lx.preview.has_pending());
    }

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::SessionExecutionStarted {
                session_id: "sess-native".into(),
                workspace: "/tmp/ws".into(),
                title: "Native Session".into(),
                generation: 2,
                user_message_id: "u-bypass".into(),
                user_text: "who are you".into(),
                user_attachments: Vec::new(),
                subagent_report_json: None,
                assistant_message_id: "a-bypass".into(),
                assistant_sequence: 2,
                model: None,
                started_at_ms: 1_000,
                turn_context: None,
            },
        }]),
    ));

    let preview = &state.pane_anywhere(pane).expect("pane").lx.preview;
    assert!(
        !preview.has_pending(),
        "终端托管的 lx-native 窗格收到普通消息的 SessionExecutionStarted 时必须同步作废挂起 Preview"
    );
    assert_eq!(preview.rounds[0].status, PreviewStatus::Cancelled);
    assert!(preview.rounds[0].collapsed);
}

#[test]
fn preview_attention_raised_projects_round_without_showing_any_toast() {
    use crate::app::state::PaneView;
    use crate::chat::tools::preview::{GrillMeQuestion, GrillMeRoundPayload, PreviewPayload};
    use crate::daemon::protocol::AttentionPrompt;

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        // 即使当前窗格是终端托管的 `lx-native`（非 `PaneView::Lx`），`preview` 也不得弹 toast。
        target.view = PaneView::Terminal;
        target.terminal_agent_session = Some((
            crate::detect::AgentKind::Lx,
            crate::app::state::AgentSessionBinding {
                session_id: "sess-prev-no-toast".into(),
                title: None,
                manual: false,
            },
        ));
    }

    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Architecture".into(),
        questions: vec![GrillMeQuestion {
            id: "Q1".into(),
            title: "Storage".into(),
            body: "Which storage?".into(),
            recommended: "SQLite".into(),
            example: None,
            options: Vec::new(),
        }],
    });
    let payload_json = serde_json::to_string(&payload).expect("json");

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::AttentionRaised {
                session_id: "sess-prev-no-toast".into(),
                workspace: "/tmp/ws".into(),
                title: "Grill Session".into(),
                request_id: "call-prev-1".into(),
                prompt: AttentionPrompt::Preview {
                    round_index: 1,
                    payload_json,
                },
            },
        }]),
    ));

    assert!(
        state.toast.is_none(),
        "preview 工具生成内容后不得触发全局 toast"
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_none(),
        "preview 工具生成内容后不得触发窗格内 toast"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .preview
            .has_pending(),
        "preview 轮次本身仍应正常投影到右侧 Preview 状态"
    );
}

#[test]
fn daemon_turn_submitted_and_execution_started_render_user_attachments_and_reset_turn_state_immediately()
 {
    use crate::app::state::PaneView;
    use crate::db::chat::{MessageAttachmentKind, MessageAttachmentMeta};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-att".into());
        target.lx.chat.turn_elapsed_ms = Some(12_345);
        target.lx.chat.main_stopped = true;
        target.lx.chat.request = RequestState::Committing {
            generation: 1,
            draft: "check @[refer-skill](lx-grill) and @[refer-file](AGENTS.md)".into(),
            record_history: true,
        };
    }

    let attachments = vec![
        MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: MessageAttachmentKind::Skill,
            label: "lx-grill".into(),
            marker_start: Some(6),
            marker_end: Some(30),
            source_path: Some("lx-grill".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: MessageAttachmentKind::File,
            label: "AGENTS.md".into(),
            marker_start: Some(35),
            marker_end: Some(60),
            source_path: Some("AGENTS.md".into()),
            mime: None,
            width: None,
            height: None,
        },
    ];

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 1,
            session_id: "sess-att".into(),
            daemon_generation: 2,
            user_message_id: "u-att-1".into(),
            user_text: "check @[refer-skill](lx-grill) and @[refer-file](AGENTS.md)".into(),
            user_attachments: attachments.clone(),
            assistant_message_id: "a-att-1".into(),
            assistant_sequence: 1,
            title: "Attach test".into(),
            record_history: true,
            turn_context: None,
        },
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.turn_elapsed_ms, None);
    assert!(!target.lx.chat.main_stopped);
    let user_msg = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.id == "u-att-1")
        .expect("user message");
    assert_eq!(
        user_msg.attachments, attachments,
        "TurnSubmitted 必须立即挂载 @ 引用附件，不能等 agent 回答结束重载库"
    );
}

#[test]
fn late_turn_submitted_after_idle_does_not_wedge_pane_into_streaming() {
    use crate::app::state::PaneView;

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-race".into());
        // 模拟 SSE `SessionExecutionSettled` 已先行把窗格置回 Idle。
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.status.streaming = false;
    }

    assert!(!on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 1,
            session_id: "sess-race".into(),
            daemon_generation: 2,
            user_message_id: "u-race".into(),
            user_text: "fast turn".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "a-race".into(),
            assistant_sequence: 1,
            title: "Race".into(),
            record_history: true,
            turn_context: None,
        },
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(matches!(target.lx.chat.request, RequestState::Idle));
    assert!(!target.lx.chat.status.streaming);
}
