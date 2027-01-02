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
                    model_switch: None,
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
fn background_attention_updates_status_without_toast_or_overwrite() {
    let mut state = ready_state("bg");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-fg".into());

    // 预置无关 toast：后台等待事件不得覆盖或清空已有提示。
    crate::app::update::show_lx_toast(
        &mut state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            "keep existing toast",
            Some(pane),
            std::time::Instant::now(),
        ),
    );

    let ev_approval = EventEnvelope {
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
    let ev_ask = EventEnvelope {
        seq: 11,
        timestamp_ms: 5_100,
        event: DaemonEvent::AttentionRaised {
            session_id: "sess-bg-2".into(),
            workspace: "/ws".into(),
            title: "Ask session".into(),
            request_id: "req-100".into(),
            prompt: AttentionPrompt::AskUser {
                questions: vec![crate::chat::tools::AskQuestion {
                    id: "q1".into(),
                    header: "Scope".into(),
                    question: "Continue?".into(),
                    options: vec![],
                    multi_select: false,
                }],
                required: vec![true],
                source: None,
                question: "Continue?".into(),
                options: vec![],
                allow_custom: true,
            },
        },
    };
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![ev_approval.clone(), ev_ask])
    ));
    assert_eq!(
        state.daemon.status_for("sess-bg"),
        Some(SessionRunStatus::NeedsApproval)
    );
    assert_eq!(
        state.daemon.status_for("sess-bg-2"),
        Some(SessionRunStatus::NeedsInput)
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some("keep existing toast"),
        "后台等待事件不得覆盖现有无关 toast"
    );
    assert!(state.toast.is_none());

    // 空槽下重复事件与异步提问事件均不新增任何 toast。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    let ev_dup = EventEnvelope {
        seq: 12,
        ..ev_approval
    };
    let ev_async_add = EventEnvelope {
        seq: 13,
        timestamp_ms: 5_200,
        event: DaemonEvent::AsyncAskAdded {
            session_id: "sess-fg".into(),
            generation: 1,
            call_id: "async-1".into(),
            questions: vec![crate::chat::tools::AskQuestion {
                id: "q2".into(),
                header: "Async".into(),
                question: "Pick one".into(),
                options: vec![],
                multi_select: false,
            }],
        },
    };
    let ev_async_resolved = EventEnvelope {
        seq: 14,
        timestamp_ms: 5_300,
        event: DaemonEvent::AsyncAskResolved {
            session_id: "sess-fg".into(),
            call_id: "async-1".into(),
            answers: None,
            notes: std::collections::BTreeMap::new(),
            overall_note: None,
        },
    };
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![ev_dup, ev_async_add, ev_async_resolved]),
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
    assert!(state.toast.is_none());

    // 批复消解后恢复为 Running，同样不弹 toast。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 15,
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
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
    assert!(state.toast.is_none());
}

#[test]
fn work_mode_updated_toasts_only_on_real_mode_change() {
    let mut state = ready_state("wm-toast");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-wm".into());

    // 1. Build -> Plan：真实模式切换，在目标窗格弹一次提示。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-wm".into(),
                work_mode: crate::chat::work_mode::WorkMode::Plan,
                work_mode_epoch: 2,
                bound_docs: vec![],
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::work_mode::LX_WORK_MODE_ENTERED_PLAN)
    );
    assert!(state.toast.is_none());

    // 2. 同模式重绑文档 / 打开审批面板 / 同 epoch 回声均不弹新提示。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    let req = crate::chat::work_mode::BuildReviewRequest::new(
        "sess-wm".into(),
        "rev-1".into(),
        3,
        "Plan".into(),
        crate::chat::work_mode::ReviewBody::Proposal {
            text: "steps".into(),
        },
    );
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 2,
                timestamp_ms: 1_100,
                event: DaemonEvent::WorkModeUpdated {
                    session_id: "sess-wm".into(),
                    work_mode: crate::chat::work_mode::WorkMode::Plan,
                    work_mode_epoch: 3,
                    bound_docs: vec!["docs/plan.md".into()],
                    pending_build_review: None,
                    open_review_panel: false,
                    authoritative: false,
                },
            },
            EventEnvelope {
                seq: 3,
                timestamp_ms: 1_200,
                event: DaemonEvent::WorkModeUpdated {
                    session_id: "sess-wm".into(),
                    work_mode: crate::chat::work_mode::WorkMode::Plan,
                    work_mode_epoch: 3,
                    bound_docs: vec!["docs/plan.md".into()],
                    pending_build_review: Some(req),
                    open_review_panel: true,
                    authoritative: false,
                },
            },
        ]),
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(crate::app::state::SlashPanel::BuildReview(_))
    ));

    // 3. Plan -> Build：真实切换，弹一次 Build 提示。
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 4,
            timestamp_ms: 1_300,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-wm".into(),
                work_mode: crate::chat::work_mode::WorkMode::Build,
                work_mode_epoch: 4,
                bound_docs: vec![],
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::work_mode::LX_WORK_MODE_RETURNED_BUILD_EMPTY)
    );
    assert!(state.toast.is_none());

    // 4. 过期 epoch（2 < 4）直接丢弃，不切模式也不弹提示。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 5,
            timestamp_ms: 1_400,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-wm".into(),
                work_mode: crate::chat::work_mode::WorkMode::Plan,
                work_mode_epoch: 2,
                bound_docs: vec![],
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        crate::chat::work_mode::WorkMode::Build
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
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
                    model_switch: None,
                    is_steered: false,
                    title: "Live".into(),
                    model: None,
                    started_at_ms: 1_000,
                    phase_label: "Working...".into(),
                    output_tokens: 42,
                    context_tokens: Some(1_200),
                    context_usage: None,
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
                    work_mode: crate::chat::work_mode::WorkMode::Build,
                    work_mode_epoch: 0,
                    plan_bound_docs: Vec::new(),
                    pending_build_review: None,
                    trim_notices: Vec::new(),
                }),
                pending_async_asks: Vec::new(),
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
            model_switch: None,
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
                    model_switch: None,
                    is_steered: false,
                    title: "这个agent项目有什么功能".into(),
                    model: None,
                    started_at_ms: 900,
                    phase_label: "Working...".into(),
                    output_tokens: 10,
                    context_tokens: None,
                    context_usage: None,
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
                    work_mode: crate::chat::work_mode::WorkMode::Build,
                    work_mode_epoch: 0,
                    plan_bound_docs: Vec::new(),
                    pending_build_review: None,
                    trim_notices: Vec::new(),
                }),
                pending_async_asks: Vec::new(),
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
                        name: "update_todo".into(),
                        position: 1,
                        arguments_json:
                            r#"{"plan":[{"step":"Create demo","status":"in_progress"}]}"#.into(),
                        status: "completed".into(),
                        summary_json: None,
                        error: None,
                        result_json: Some(
                            r#"{"tool":"update_todo","plan":[{"step":"Create demo","status":"in_progress"}]}"#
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
                context_usage: None,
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
                context_usage: None,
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
                    model_switch: None,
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
            model_switch: None,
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
            model_switch: None,
        },
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(matches!(target.lx.chat.request, RequestState::Idle));
    assert!(!target.lx.chat.status.streaming);
}

#[test]
fn steer_submit_failed_while_streaming_downgrades_slot_and_cancel_failed_warns() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = crate::app::state::PaneView::Lx;
        target.lx.chat.session_id = Some("sess-steer-fail".into());
        target.lx.chat.request = RequestState::Streaming {
            key: crate::app::state::RequestKey {
                pane,
                session: "sess-steer-fail".into(),
                generation: 1,
            },
            assistant_id: "asst-1".into(),
        };
        target
            .lx
            .chat
            .pending_steers
            .push(crate::app::state::lx::chat::PendingSteer {
                text: "queued text".into(),
                attachments: Vec::new(),
                model_images: Vec::new(),
                model: crate::db::chat::ModelSnapshot {
                    provider: "p".into(),
                    model: "m".into(),
                    variant: None,
                },
            });
        target
            .lx
            .chat
            .daemon_steer_ids
            .push(Some("steer-lost".into()));
    }
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SteerSubmitFailed {
            pane,
            session_id: "sess-steer-fail".into(),
            steer_id: "steer-lost".into(),
        },
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.daemon_steer_ids,
        vec![None],
        "流式期提交失败必须将对应槽位降级为 None，避免后续 Esc 误发取消"
    );

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SteerCancelFailed {
            pane,
            session_id: "sess-steer-fail".into(),
            steer_id: "steer-other".into(),
            error: "connection reset".into(),
        },
    ));
    let toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("warning toast");
    assert!(toast.message.contains("connection reset"));
}

#[test]
fn daemon_async_ask_survives_turn_settle_and_resolves_across_events_and_snapshot() {
    use crate::chat::tools::ask::{AskOption, AskQuestion};
    use crate::daemon::protocol::PendingAsyncAskSnapshot;

    let mut state = ready_state("async-daemon");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-async".into());
        target.lx.chat.request = RequestState::Streaming {
            key: crate::app::state::RequestKey {
                pane,
                session: "sess-async".into(),
                generation: 1,
            },
            assistant_id: "a-1".into(),
        };
    }

    let questions = vec![AskQuestion {
        id: "q1".into(),
        header: "Layout".into(),
        question: "Which layout?".into(),
        multi_select: false,
        options: vec![AskOption {
            label: "Split".into(),
            description: String::new(),
            preview: None,
        }],
    }];

    // 1. Daemon SSE AsyncAskAdded 推送到窗格。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::AsyncAskAdded {
                session_id: "sess-async".into(),
                generation: 1,
                call_id: "call-a1".into(),
                questions: questions.clone(),
            },
        }]),
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.async_asks.len(),
        1
    );

    // 2. 本轮正常结算 SessionExecutionSettled 不得清空未答异步题。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 2_000,
            event: DaemonEvent::SessionExecutionSettled {
                session_id: "sess-async".into(),
                generation: 1,
                assistant_message_id: "a-1".into(),
                status: "complete".into(),
                stop_reason: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                cost_usd: None,
                revision: 1,
            },
        }]),
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.async_asks.len(),
        1,
        "轮次结算后未答异步题必须保留"
    );

    // 3. AsyncAskResolved 消解待答题。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 3,
            timestamp_ms: 3_000,
            event: DaemonEvent::AsyncAskResolved {
                session_id: "sess-async".into(),
                call_id: "call-a1".into(),
                answers: None,
                notes: std::collections::BTreeMap::new(),
                overall_note: None,
            },
        }]),
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .async_asks
            .is_empty()
    );

    // 4. 空闲会话重连快照（live: None）仍可水合 pending_async_asks。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SessionSnapshot {
            pane: Some(pane),
            snapshot: Box::new(SessionSnapshotResponse {
                snapshot_seq: 4,
                session_id: "sess-async".into(),
                live: None,
                pending_async_asks: vec![PendingAsyncAskSnapshot {
                    call_id: "call-a2".into(),
                    generation: 2,
                    questions: questions.clone(),
                }],
            }),
        },
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .async_asks
            .front()
            .map(|a| a.call_id.as_str()),
        Some("call-a2")
    );

    // 5. AsyncAskAnswerFailed 放回队首并弹窗格内提示。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::AsyncAskAnswerFailed {
            pane,
            session_id: "sess-async".into(),
            call_id: "call-a3".into(),
            questions,
        },
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.async_asks.front().map(|a| a.call_id.as_str()),
        Some("call-a3")
    );
    assert!(target.lx.toast.is_some());
}

#[test]
fn daemon_session_cost_changed_schedules_deduplicated_refresh_while_streaming() {
    use crate::app::effects::Effect;

    let mut state = ready_state("live-cost");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-live-cost".into());
        target.lx.chat.status.streaming = true;
    }

    // D1: 轮次仍在流式运行（未收到 SessionExecutionSettled）时收到 SessionCostChanged -> 立即入队 RefreshSessionCost。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1000,
            event: DaemonEvent::SessionCostChanged {
                session_id: "sess-live-cost".into(),
            },
        }]),
    ));
    let refresh_count = state
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::RefreshSessionCost { session_id } if session_id == "sess-live-cost"))
        .count();
    assert_eq!(refresh_count, 1);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LoadChatSession { .. })),
        "实时费用刷新不得触发整段历史重载"
    );

    // D3/D4/P3-3: 同一会话重复通知合并去重，不堆积重复查询且不再触发多余重绘。
    assert!(!on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 1005,
            event: DaemonEvent::SessionCostChanged {
                session_id: "sess-live-cost".into(),
            },
        }]),
    ));
    let refresh_count_after = state
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::RefreshSessionCost { session_id } if session_id == "sess-live-cost"))
        .count();
    assert_eq!(refresh_count_after, 1);

    // D5: 未绑定到任何打开窗格的无关会话不触发刷新。
    assert!(!on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 3,
            timestamp_ms: 1010,
            event: DaemonEvent::SessionCostChanged {
                session_id: "sess-unrelated".into(),
            },
        }]),
    ));

    // P1-2 (D7): SSE 重连 Connected 时，对未做完整重载的已绑定原生会话补刷费用。
    state.effects.clear();
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Connected {
            version_drift: false,
            active: ActiveSessionsResponse {
                seq: 3,
                sessions: Vec::new(),
            },
        },
    ));
    assert!(
        state.effects.iter().any(
            |e| matches!(e, Effect::RefreshSessionCost { session_id } if session_id == "sess-live-cost")
        ),
        "reconnect must queue RefreshSessionCost for bound native session: {:?}",
        state.effects
    );
}

#[test]
fn b11_late_settled_for_old_assistant_preserves_new_turn_and_asks() {
    use crate::app::effects::Effect;
    use crate::app::state::{AskState, RequestKey, RequestState};
    use crate::chat::tools::AskQuestion;

    let mut state = ready_state("b11-late-settled");
    let pane = focus_pane(&state);
    state.daemon.active_sessions.insert(
        "sess-b11".into(),
        SessionActivitySummary {
            session_id: "sess-b11".into(),
            workspace: "/tmp/ws".into(),
            title: "t".into(),
            generation: 2,
            status: SessionRunStatus::Running,
            phase_label: "Thinking".into(),
            started_at_ms: 2000,
        },
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let req_key = RequestKey {
            pane,
            session: "sess-b11".into(),
            generation: 2,
        };
        target.lx.chat.session_id = Some("sess-b11".into());
        target.lx.chat.request = RequestState::Streaming {
            key: req_key.clone(),
            assistant_id: "a-new".into(),
        };
        target.lx.chat.status.streaming = true;
        target.lx.ask = Some(AskState::new(
            req_key,
            "ask-new".into(),
            vec![AskQuestion {
                id: "q1".into(),
                question: "Confirm?".into(),
                header: "Confirm".into(),
                options: Vec::new(),
                multi_select: false,
            }],
        ));
    }
    state.effects.clear();

    // 迟到的旧 assistant 终态（generation=1, assistant_message_id="a-old"）到达。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 5,
            timestamp_ms: 2100,
            event: DaemonEvent::SessionExecutionSettled {
                session_id: "sess-b11".into(),
                generation: 1,
                assistant_message_id: "a-old".into(),
                status: "complete".into(),
                stop_reason: Some("complete".into()),
                error_code: None,
                input_tokens: Some(500),
                output_tokens: Some(100),
                cache_read_tokens: None,
                duration_ms: Some(120),
                cost_usd: None,
                revision: 2,
            },
        }]),
    ));

    assert!(
        state.daemon.active_sessions.contains_key("sess-b11"),
        "B-11: 旧终态不得移除更新代次的 active_sessions"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        matches!(&target.lx.chat.request, RequestState::Streaming { assistant_id, .. } if assistant_id == "a-new"),
        "B-11: 旧终态不得把新轮次改回 Idle"
    );
    assert!(
        target.lx.ask.is_some(),
        "B-11: 旧终态不得清理新轮次的待答 ask"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LoadChatSession { .. })),
        "B-11: 旧终态不得触发对账重载"
    );
}

#[test]
fn b13_reconcile_remaps_thinking_toggled_by_stable_identity_and_clears_shifted_selection() {
    use crate::app::effects::LoadChatIntent;
    use crate::app::state::lx::chat::ChatPartView as MessagePartView;
    use crate::app::state::{AssistantStepView, ChatMessageView};
    use crate::app::update::chat::on_session_loaded_with_intent;
    use crate::chat::PartKind;
    use crate::db::chat::{ChatMessage, ChatPart, TurnStats};

    let mut state = ready_state("b13-remap");
    let pane = focus_pane(&state);
    let expected_gen = {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-b13".into());
        target.lx.chat.follow_bottom = false;
        target.lx.chat.history_scroll = 5;
        target.lx.chat.messages = vec![ChatMessageView {
            sequence: 1,
            id: "a-1".into(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: vec![
                AssistantStepView::Part {
                    position: 0,
                    part: MessagePartView {
                        kind: PartKind::Reasoning,
                        content: "think 1".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                },
                AssistantStepView::Part {
                    position: 1,
                    part: MessagePartView {
                        kind: PartKind::Text,
                        content: "answer".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                },
            ],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        }];
        target.lx.chat.thinking_toggled = vec![(0, 0, true)];
        target.lx.chat.generation_counter
    };
    crate::app::update::begin_lx_selection(&mut state, pane, 1, 0);

    // 对账在上方插入了一条消息 u-0，原 a-1 的数组下标从 0 变为 1。
    let db_messages = vec![
        ChatMessage {
            sequence: 0,
            external_id: "u-0".into(),
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 0,
            model_provider: None,
            model_id: None,
            variant: None,
            stop_reason: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            created_at_ms: 100,
            completed_at_ms: Some(100),
            turn_stats: TurnStats::default(),
            turn_context: None,
            user_shell: None,
            subagent_reports: None,
            parts: vec![ChatPart {
                position: 0,
                kind: "text".into(),
                content: "inserted above".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            tools: Vec::new(),
            attachments: Vec::new(),
            context_injections: Vec::new(),
            context_input_estimate: None,
        },
        ChatMessage {
            sequence: 1,
            external_id: "a-1".into(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            model_provider: None,
            model_id: None,
            variant: None,
            stop_reason: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            created_at_ms: 101,
            completed_at_ms: Some(102),
            turn_stats: TurnStats::default(),
            turn_context: None,
            user_shell: None,
            subagent_reports: None,
            parts: vec![
                ChatPart {
                    position: 0,
                    kind: "reasoning".into(),
                    content: "think 1".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
                ChatPart {
                    position: 1,
                    kind: "text".into(),
                    content: "answer".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            ],
            tools: Vec::new(),
            attachments: Vec::new(),
            context_injections: Vec::new(),
            context_input_estimate: None,
        },
    ];

    assert!(on_session_loaded_with_intent(
        &mut state,
        pane,
        "sess-b13",
        &db_messages,
        &[],
        1,
        None,
        &LoadChatIntent::Reconcile {
            expected_generation: expected_gen,
            min_revision: None,
        },
    ));

    let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
    assert!(!chat.follow_bottom, "B-13: 对账不得重置离底状态");
    assert_eq!(
        chat.thinking_toggled,
        vec![(1, 0, true)],
        "B-13: thinking_toggled 必须随稳定身份重映射到新下标 1，不误挂到新插入的下标 0"
    );
    assert!(
        state.lx_selection.is_none(),
        "B-13: 前缀位移时必须清理旧选区，避免错位高亮"
    );
}

#[test]
fn context_feedback_snapshot_updates_same_total_breakdown_and_clears_stale_on_legacy_frame() {
    use crate::db::chat::{ContextInputEstimate, ContextUsageView};

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-ctx".into());

    let est_a = ContextInputEstimate::v1(40, 20, 10, 15, 10, 5, 8, false);
    let usage_a = ContextUsageView {
        input: Some(100),
        output: Some(8),
        estimate: Some(est_a),
    };
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::ContextUsageUpdated {
                session_id: "sess-ctx".into(),
                generation: 1,
                context_tokens: 108,
                context_usage: Some(usage_a),
            },
        }]),
    ));
    let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
    assert_eq!(chat.context_tokens, Some(108));
    assert_eq!(chat.context_usage, usage_a);

    // 相同总数 108 但输入/输出与分项变化：必须刷新而非被等值去重吞掉。
    let est_b = ContextInputEstimate::v1(40, 20, 0, 25, 10, 5, 6, true);
    let usage_b = ContextUsageView {
        input: Some(106),
        output: Some(2),
        estimate: Some(est_b),
    };
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 2_000,
            event: DaemonEvent::ContextUsageUpdated {
                session_id: "sess-ctx".into(),
                generation: 1,
                context_tokens: 108,
                context_usage: Some(usage_b),
            },
        }]),
    ));
    let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
    assert_eq!(chat.context_usage, usage_b);

    // 旧协议帧缺少 context_usage：必须清掉旧估算，不能拼新总数与旧内容。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 3,
            timestamp_ms: 3_000,
            event: DaemonEvent::ContextUsageUpdated {
                session_id: "sess-ctx".into(),
                generation: 1,
                context_tokens: 200,
                context_usage: None,
            },
        }]),
    ));
    let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
    assert_eq!(chat.context_tokens, Some(200));
    assert_eq!(chat.context_usage.estimate, None);
    assert_eq!(chat.context_usage.input, Some(200));
}

/// S4: `WorkModeUpdated` 与 `LiveTurnSnapshot` 投影在同 epoch 模式冲突时不盲目覆盖、
/// 无变化的空 pending 刷新不关闭手动打开的面板、已收起同单不重弹、高 epoch 合法切换只提示一次。
#[test]
fn s4_work_mode_sync_guards_conflicts_manual_panels_and_dismissed_reviews() {
    use crate::app::effects::Effect;
    use crate::app::state::SlashPanel;
    use crate::app::state::lx::work_mode::BuildReviewPanel;
    use crate::chat::work_mode::{BuildReviewRequest, ReviewBody, WorkMode};

    let mut state = ready_state("s4-wm");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-s4".into());
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 2;
        target.lx.slash = Some(SlashPanel::BuildReview(Box::new(
            BuildReviewPanel::for_plan_context_with_usage(&[], None),
        )));
    }
    state.effects.clear();

    // 1. 同 epoch 同模式、pending 为 None 的刷新不得关闭手动打开的上下文面板。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-s4".into(),
                work_mode: WorkMode::Plan,
                work_mode_epoch: 2,
                bound_docs: Vec::new(),
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    ));
    assert!(
        matches!(
            state.pane_anywhere(pane).expect("pane").lx.slash,
            Some(SlashPanel::BuildReview(_))
        ),
        "S4: 同 epoch 空 pending 刷新不得关闭手动打开的讨论/空 Plan 面板"
    );

    // 2. 同 epoch 但模式冲突（Build vs Plan）：不得盲目覆盖为 Build，必须触发权威同步。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 1_010,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-s4".into(),
                work_mode: WorkMode::Build,
                work_mode_epoch: 2,
                bound_docs: Vec::new(),
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan,
        "S4: 同 epoch 模式冲突不得盲目覆盖"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::NotifyDaemonWorkModeSync { session_id } if session_id == "sess-s4"
    )));

    // 2b. 收到 Daemon 经 SQLite 权威重读返回的 `authoritative: true` 回执时，同 epoch 冲突必须收敛且不再循环。
    state.effects.clear();
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 3,
            timestamp_ms: 1_015,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-s4".into(),
                work_mode: WorkMode::Build,
                work_mode_epoch: 2,
                bound_docs: Vec::new(),
                pending_build_review: None,
                open_review_panel: false,
                authoritative: true,
            },
        }]),
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Build,
        "P1-1: authoritative=true 回执必须直接收敛同 epoch 冲突"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::NotifyDaemonWorkModeSync { .. })),
        "P1-1: 收敛后不得继续循环派发 NotifyDaemonWorkModeSync"
    );
    // 恢复为 Plan 继续后续场景 3 验证。
    state.pane_mut_anywhere(pane).expect("pane").lx.work_mode = WorkMode::Plan;

    // 3. 已收起的同一待审请求在重复 WorkModeUpdated 时不得重弹面板。
    let rev1 = BuildReviewRequest::new(
        "sess-s4".into(),
        "rev-s4-1".into(),
        2,
        "Plan".into(),
        ReviewBody::Proposal {
            text: "body".into(),
        },
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.slash = None;
        target.lx.dismissed_build_review_id = Some("rev-s4-1".into());
    }
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 4,
            timestamp_ms: 1_020,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-s4".into(),
                work_mode: WorkMode::Plan,
                work_mode_epoch: 2,
                bound_docs: Vec::new(),
                pending_build_review: Some(rev1),
                open_review_panel: true,
                authoritative: false,
            },
        }]),
    ));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.slash.is_none(),
        "S4: 已收起同单不得因重复广播重弹"
    );

    // 4. 更高 epoch 的合法远端 Build 切换：生效并关闭面板、窗格内提示一次。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 5,
            timestamp_ms: 1_030,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-s4".into(),
                work_mode: WorkMode::Build,
                work_mode_epoch: 3,
                bound_docs: Vec::new(),
                pending_build_review: None,
                open_review_panel: false,
                authoritative: false,
            },
        }]),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert_eq!(target.lx.work_mode_epoch, 3);
    assert!(target.lx.toast.is_some());
}
