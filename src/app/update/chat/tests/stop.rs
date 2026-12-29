//! 停止面板与双 Esc 待命测试。

use super::super::stop as stop_panel;
use super::*;
use crate::app::state::{
    QueuedSubmission, SlashPanel, StopAction, StopAvailability, StopPanel, SubagentRun,
};
use crate::app::update::pane::apply_lx_input;
use crate::chat::agent::AgentRole;

/// 最小 subagent run：running + 指定排队数。
fn agent_run(agent_id: &str, running: bool, queued: usize) -> SubagentRun {
    let mut run = SubagentRun::from_record(&crate::db::chat::SubagentRecord {
        agent_id: agent_id.into(),
        nickname: Some(agent_id.into()),
        agent_path: format!("/root/{agent_id}"),
        child_session_id: format!("child-{agent_id}"),
        parent_session_id: "sess-stop".into(),
        spawn_message_id: None,
        role: AgentRole::Executor,
        model_provider: "p".into(),
        model_id: "m".into(),
        model_variant: None,
        title: "task".into(),
        status: if running { "running" } else { "idle" }.into(),
        created_at_ms: 1,
        completed_at_ms: None,
        report_json: None,
        report_delivered: false,
    });
    run.queued_count = queued;
    run
}

fn open_stop_panel(state: &mut AppState, pane: PaneId, availability: StopAvailability) {
    state.pane_mut_anywhere(pane).unwrap().lx.slash =
        Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
}

#[test]
fn first_escape_arms_and_second_opens_panel_without_stopping() {
    let (mut state, pane, _key) = streaming_state("sess-stop-panel");
    // 已产出非空正文的轮次：第二次 Esc 仍打开停止面板而非走未答快速撤回。
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(assistant) = target.lx.chat.messages.last_mut()
    {
        assistant
            .steps
            .push(crate::app::state::AssistantStepView::Part {
                position: 0,
                part: crate::app::state::ChatPartView {
                    kind: crate::chat::events::PartKind::Text,
                    content: "Working on it...".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            });
    }
    state.effects.clear();
    assert!(escape_stop(&mut state, pane), "首次 Esc 待命");
    assert!(state.effects.is_empty(), "首次 Esc 不停止");
    assert!(escape_stop(&mut state, pane), "二次 Esc 打开面板");
    let target = state.pane_anywhere(pane).unwrap();
    assert!(
        matches!(
            target.lx.slash,
            Some(SlashPanel::Stop(ref panel)) if panel.active_action() == StopAction::All
        ),
        "第二次 Esc 只打开面板，默认 Stop all"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. })),
        "打开面板本身不得发停止效应"
    );
}

/// ask 面板期间不能打开停止面板：它既不可见也不接收按键，还会在作答后
/// 突然变成可执行的全局面板。双击 Esc 保持 ask 的“直接取消整轮”语义。
#[test]
fn double_escape_with_pending_ask_stops_the_turn_without_a_hidden_panel() {
    let (mut state, pane, key) = streaming_state("sess-ask-stop");
    state.pane_mut_anywhere(pane).unwrap().lx.ask = Some(crate::app::state::AskState::new(
        key,
        "call-1".into(),
        Vec::new(),
    ));
    state.effects.clear();
    assert!(escape_stop(&mut state, pane), "首次 Esc 待命");
    assert!(escape_stop(&mut state, pane), "二次 Esc 取消整轮");
    let target = state.pane_anywhere(pane).unwrap();
    assert!(target.lx.slash.is_none(), "不得留下隐藏的停止面板");
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. })),
        "ask 期间二次 Esc 直接停主轮"
    );
}

#[test]
fn escape_stays_idle_when_nothing_to_stop() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(!escape_stop(&mut state, pane), "空闲不进入停止待命");
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .stop_armed_at
            .is_none()
    );
}

#[test]
fn subagent_only_opens_stop_panel_and_disables_main() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .agents
        .runs
        .push(agent_run("curie", true, 0));
    assert!(escape_stop(&mut state, pane));
    assert!(escape_stop(&mut state, pane));
    let target = state.pane_anywhere(pane).unwrap();
    let Some(SlashPanel::Stop(panel)) = target.lx.slash.as_ref() else {
        panic!("应打开停止面板");
    };
    assert!(!panel.enabled(StopAction::Main));
    assert!(panel.enabled(StopAction::Subagents));
}

#[test]
fn queued_idle_agent_counts_as_stoppable() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .agents
        .runs
        .push(agent_run("curie", false, 2));
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.agents.stoppable_count(), 1);
    assert!(StopAvailability::from_lx(&target.lx).any());
}

#[test]
fn stop_all_emits_main_subagent_and_shell_effects() {
    let (mut state, pane, _key) = streaming_state("sess-stop-all");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.agents.runs.push(agent_run("curie", true, 0));
        target
            .lx
            .chat
            .pending_shells
            .push(crate::app::state::PendingShell {
                generation: 1,
                revision: 0,
                command: "sleep 1".into(),
                session: Some("sess-stop-all".into()),
            });
    }
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            main: true,
            subagents: 1,
            external_agents: 0,
            shells: 1,
            processes: 0,
        },
    );
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. }))
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::StopSubagentsByUser { agent_id: None, .. }
    )));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::CancelUserShells {
            scope: crate::app::effects::UserShellStopScope::All,
            ..
        }
    )));
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "执行后关闭面板"
    );
}

#[test]
fn stop_all_without_subagents_skips_the_subagent_effect() {
    let (mut state, pane, _key) = streaming_state("sess-stop-main-only");
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            main: true,
            subagents: 0,
            external_agents: 0,
            shells: 0,
            processes: 0,
        },
    );
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::StopSubagentsByUser { .. }
        )),
        "没有 subagent 时不得触发 Nothing to stop 的空停止"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. }))
    );
}

#[test]
fn stop_shells_keeps_chat_queue() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.queue.push(QueuedSubmission::Chat {
            draft: "keep".into(),
        });
        target.lx.chat.queue.push(QueuedSubmission::Shell {
            full_text: "drop".into(),
            cwd: "/tmp".into(),
        });
        target
            .lx
            .chat
            .pending_shells
            .push(crate::app::state::PendingShell {
                generation: 1,
                revision: 0,
                command: "drop".into(),
                session: None,
            });
    }
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            shells: 1,
            ..StopAvailability::default()
        },
    );
    if let Some(SlashPanel::Stop(panel)) = state.pane_mut_anywhere(pane).unwrap().lx.slash.as_mut()
    {
        panel.window.active = 4;
    }
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.chat.queue.len(), 1);
    assert!(matches!(
        target.lx.chat.queue.first(),
        Some(QueuedSubmission::Chat { .. })
    ));
    assert!(target.lx.chat.pending_shells.is_empty());
}

#[test]
fn stop_shells_stops_managed_processes_when_no_user_shell() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state.pane_mut_anywhere(pane).unwrap().lx.background_tasks = 2;
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            processes: 2,
            ..StopAvailability::default()
        },
    );
    if let Some(SlashPanel::Stop(panel)) = state.pane_mut_anywhere(pane).unwrap().lx.slash.as_mut()
    {
        panel.window.active = 4;
    }
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::StopAllSessionProcesses { pane: effect_pane }
            if *effect_pane == pane
    )));
}

#[test]
fn stop_main_only_stops_response() {
    let (mut state, pane, _key) = streaming_state("sess-stop-main");
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            main: true,
            ..StopAvailability::default()
        },
    );
    if let Some(SlashPanel::Stop(panel)) = state.pane_mut_anywhere(pane).unwrap().lx.slash.as_mut()
    {
        panel.window.active = 1;
    }
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. }))
    );
    assert!(!state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::StopSubagentsByUser { .. }
    )));
}

#[test]
fn expired_panel_target_reports_nothing_to_stop() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            main: true,
            ..StopAvailability::default()
        },
    );
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(state.effects.is_empty(), "目标已消失不产生停止效应");
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .toast
            .as_ref()
            .is_some_and(|toast| toast.message == text::LX_NOTHING_TO_STOP)
    );
}

#[test]
fn stop_panel_escape_closes_without_clearing_draft() {
    let mut state = ready_state("keep me");
    let pane = focus_pane(&state);
    open_stop_panel(
        &mut state,
        pane,
        StopAvailability {
            main: true,
            ..StopAvailability::default()
        },
    );
    apply_lx_input(&mut state, crate::app::actions::LxInput::Escape);
    let target = state.pane_anywhere(pane).unwrap();
    assert!(target.lx.slash.is_none());
    assert_eq!(target.lx.input, "keep me");
}

fn make_msg(
    id: &str,
    sequence: i64,
    role: &str,
    status: &str,
    parts: Vec<(crate::chat::events::PartKind, &str)>,
) -> crate::app::state::ChatMessageView {
    crate::app::state::ChatMessageView {
        id: id.into(),
        sequence,
        kind: "chat".into(),
        role: role.into(),
        status: status.into(),
        turn_index: 0,
        shell: None,
        steps: parts
            .into_iter()
            .enumerate()
            .map(
                |(i, (kind, content))| crate::app::state::AssistantStepView::Part {
                    position: i as i64,
                    part: crate::app::state::ChatPartView {
                        kind,
                        content: content.into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                },
            )
            .collect(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

#[test]
fn double_esc_unanswered_direct_turn_cancels_without_stop_panel_and_dispatches_take_back() {
    let (mut state, pane, key) = streaming_state("sess-tb-local");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.input.clear();
        target.lx.chat.revision = 4;
        target.lx.chat.messages = vec![
            make_msg(
                "u1",
                1,
                "user",
                "complete",
                vec![(crate::chat::events::PartKind::Text, "draft prompt")],
            ),
            make_msg(
                "a1",
                2,
                "assistant",
                "streaming",
                vec![
                    // 纯思考 + 空白文本仍算未答
                    (
                        crate::chat::events::PartKind::Reasoning,
                        "thinking deeply...",
                    ),
                    (crate::chat::events::PartKind::Text, "   \n "),
                ],
            ),
        ];
        target.lx.chat.request = crate::app::state::RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
        target.lx.chat.direct_turn_candidate =
            Some(crate::app::state::lx::chat::DirectTurnCandidate {
                local_generation: key.generation,
                frozen_draft: "draft prompt".into(),
                frozen_spans: Default::default(),
                session_id: Some("sess-tb-local".into()),
                user_message_id: Some("u1".into()),
                assistant_message_id: Some("a1".into()),
                daemon_generation: None,
            });
    }
    state.effects.clear();

    // 第一次 Esc 待命；第二次 Esc 直接定向取消且不开停止面板。
    assert!(stop_panel::escape_stop(&mut state, pane));
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_none());
    assert!(stop_panel::escape_stop(&mut state, pane));
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "未答直接轮双击 Esc 不得打开 Stop 面板"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .pending_take_back
            .is_some()
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::CancelChatStream { key: k } if *k == key
    )));

    // 收到 Cancelled finish ack 后，派发受保护的 TakeBackUnansweredTurn 效应。
    state.effects.clear();
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request =
        crate::app::state::RequestState::Finishing {
            key: key.clone(),
            reason: crate::chat::events::StopReason::Cancelled,
        };
    assert!(crate::app::update::chat::steer::on_finish_ack(
        &mut state, &key, true
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::TakeBackUnansweredTurn {
            session_id,
            user_message_id,
            assistant_message_id,
            frozen_draft,
            ..
        } if session_id == "sess-tb-local"
            && user_message_id == "u1"
            && assistant_message_id == "a1"
            && frozen_draft == "draft prompt"
    )));
}

#[test]
fn double_esc_with_nonblank_text_falls_back_to_stop_panel() {
    let (mut state, pane, key) = streaming_state("sess-tb-answered");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.input.clear();
        target.lx.chat.messages = vec![make_msg(
            "a1",
            2,
            "assistant",
            "streaming",
            vec![(crate::chat::events::PartKind::Text, "Starting analysis...")],
        )];
        target.lx.chat.request = crate::app::state::RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
        target.lx.chat.direct_turn_candidate =
            Some(crate::app::state::lx::chat::DirectTurnCandidate {
                local_generation: key.generation,
                frozen_draft: "draft".into(),
                frozen_spans: Default::default(),
                session_id: Some("sess-tb-answered".into()),
                user_message_id: Some("u1".into()),
                assistant_message_id: Some("a1".into()),
                daemon_generation: None,
            });
    }
    assert!(stop_panel::escape_stop(&mut state, pane));
    assert!(stop_panel::escape_stop(&mut state, pane));
    assert!(matches!(
        state.pane_anywhere(pane).unwrap().lx.slash,
        Some(SlashPanel::Stop(_))
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .pending_take_back
            .is_none()
    );
}

#[test]
fn daemon_take_back_requires_both_ack_and_settled_and_rejects_false_ack() {
    let (mut state, pane, key) = streaming_state("sess-tb-daemon");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.input.clear();
        target.lx.chat.session_id = Some("sess-tb-daemon".into());
        target.lx.chat.revision = 7;
        target.lx.chat.pending_take_back = Some(crate::app::state::lx::chat::PendingTakeBack {
            local_generation: key.generation,
            session_id: Some("sess-tb-daemon".into()),
            user_message_id: Some("u1".into()),
            assistant_message_id: Some("a1".into()),
            daemon_generation: Some(9),
            expected_revision: Some(7),
            frozen_draft: "hello".into(),
            frozen_spans: Default::default(),
            cancel_acked: false,
            settled_interrupted: true,
        });
    }
    state.effects.clear();
    // 取消拒绝（accepted=false）：清空意图，绝不派发删除事务。
    assert!(stop_panel::on_daemon_take_back_cancel_ack(
        &mut state,
        pane,
        "sess-tb-daemon",
        9,
        false
    ));
    assert!(state.effects.is_empty());
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .pending_take_back
            .is_none()
    );

    // 取消接受（accepted=true）且已 settled：派发 TakeBackUnansweredTurn。
    let chat = &mut state.pane_mut_anywhere(pane).unwrap().lx.chat;
    if !chat.messages.iter().any(|m| m.id == "a1") {
        chat.messages.push(ChatMessageView {
            sequence: 2,
            id: "a1".into(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "interrupted".into(),
            turn_index: 0,
            shell: None,
            steps: Vec::new(),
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
        });
    }
    chat.pending_take_back = Some(crate::app::state::lx::chat::PendingTakeBack {
        local_generation: key.generation,
        session_id: Some("sess-tb-daemon".into()),
        user_message_id: Some("u1".into()),
        assistant_message_id: Some("a1".into()),
        daemon_generation: Some(9),
        expected_revision: Some(7),
        frozen_draft: "hello".into(),
        frozen_spans: Default::default(),
        cancel_acked: false,
        settled_interrupted: true,
    });
    assert!(stop_panel::on_daemon_take_back_cancel_ack(
        &mut state,
        pane,
        "sess-tb-daemon",
        9,
        true
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::TakeBackUnansweredTurn {
            session_id,
            user_message_id,
            assistant_message_id,
            ..
        } if session_id == "sess-tb-daemon" && user_message_id == "u1" && assistant_message_id == "a1"
    )));
}
