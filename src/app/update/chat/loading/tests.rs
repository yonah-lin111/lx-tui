use super::*;
use crate::app::state::lx::AskState;
use crate::app::state::{ExternalAgentRunView, RequestKey, RequestState, external_chat};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::chat::tools::ask::{AskOption, AskQuestion};

fn external_run(agent_id: &str, status: ExternalAgentStatus) -> ExternalAgentRunView {
    ExternalAgentRunView {
        agent_id: agent_id.into(),
        provider: "claude".into(),
        acp_session_id: format!("acp-{agent_id}"),
        title: "explore".into(),
        cwd: "/tmp/work".into(),
        model: None,
        status,
        started_at_ms: 1_000,
        completed_at_ms: (!status.is_active()).then_some(2_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: external_chat(agent_id, &[], status),
        available_models: Vec::new(),
        waiting_interaction: None,
    }
}

#[test]
fn advance_lx_loading_advances_when_only_external_agent_is_running() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        assert!(!target.lx.chat.status.streaming);
        assert!(matches!(target.lx.chat.request, RequestState::Idle));
        target
            .lx
            .external_agents
            .runs
            .push(external_run("ext-1", ExternalAgentStatus::Running));
        assert_eq!(target.lx.external_agents.running_count(), 1);
    }

    assert!(state.has_streaming_lx());
    assert!(advance_lx_loading(&mut state));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.loading_frame, 1);
    assert_eq!(target.lx.external_agents.runs[0].chat.loading_frame, 1);

    // 外部 ACP agent 完成后停止推进 loading 帧。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.external_agents.runs[0].status = ExternalAgentStatus::Completed;
    }
    assert!(!state.has_streaming_lx());
    assert!(!advance_lx_loading(&mut state));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .loading_frame,
        1
    );
}

#[test]
fn advance_lx_loading_keeps_external_agent_animating_while_asking() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .external_agents
            .runs
            .push(external_run("ext-1", ExternalAgentStatus::Running));
        target.lx.ask = Some(AskState::new(
            RequestKey {
                pane,
                session: "s1".into(),
                generation: 1,
            },
            "call-ask".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Choice".into(),
                question: "Pick one?".into(),
                multi_select: false,
                options: vec![AskOption {
                    label: "A".into(),
                    description: "Option A".into(),
                    preview: None,
                }],
            }],
        ));
    }

    assert!(advance_lx_loading(&mut state));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.loading_frame, 1);
    assert_eq!(target.lx.external_agents.runs[0].chat.loading_frame, 1);
}
