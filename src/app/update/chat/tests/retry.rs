//! 流式重试状态更新测试：主会话流与子 agent / BTW 共享增量路径。

use super::*;
use crate::app::state::lx::agent::{SubagentRun, seed_chat};
use crate::chat::agent::AgentRole;
use crate::chat::events::ModelStepStop;

fn retrying(attempt: u32, max_attempts: u32, code: &str, delay_ms: u64) -> ChatDelta {
    ChatDelta::Retrying {
        attempt,
        max_attempts,
        code: code.into(),
        delay_ms,
    }
}

#[test]
fn stream_retrying_sets_and_content_or_finish_clears_retry_status() {
    let mut state = ready_state("问");
    let pane = focus_pane(&state);
    try_send(&mut state, pane);
    let generation = match &state.pane_anywhere(pane).expect("pane").lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        _ => panic!("committing"),
    };
    on_turn_committed(&mut state, pane, generation, &committed("sess-1"));
    let key = RequestKey {
        pane,
        session: "sess-1".into(),
        generation,
    };

    assert!(on_stream_delta(
        &mut state,
        &key,
        &[retrying(1, 5, "timeout", 500)]
    ));
    let retry = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .retry
        .as_ref()
        .expect("retry set");
    assert_eq!(retry.attempt, 1);
    assert_eq!(retry.max_attempts, 5);
    assert_eq!(retry.code, "timeout");
    assert_eq!(retry.delay_ms, 500);

    // Receiving real content clears retry.
    assert!(on_stream_delta(
        &mut state,
        &key,
        &[ChatDelta::Part(PartDelta {
            kind: PartKind::Text,
            text: "hello".into(),
            metadata: None,
        })]
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .retry
            .is_none()
    );

    // Setting retry again, then clearing via ResponseFinished (even without open reasoning/tools).
    assert!(on_stream_delta(
        &mut state,
        &key,
        &[retrying(2, 5, "http 429", 30_000)]
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .retry
            .is_some()
    );
    assert!(on_stream_delta(
        &mut state,
        &key,
        &[ChatDelta::ResponseFinished {
            stop: ModelStepStop::Final,
        }]
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .retry
            .is_none()
    );

    // Setting retry again, then clearing on stream failure/completion.
    assert!(on_stream_delta(
        &mut state,
        &key,
        &[retrying(3, 5, "http 502", 4_000)]
    ));
    assert!(on_stream_finished(
        &mut state,
        &key,
        &StopReason::Failed {
            code: "http 502".into(),
        },
        Usage::default(),
        Usage::default(),
        Default::default(),
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .retry
            .is_none()
    );
}

#[test]
fn subagent_and_btw_apply_deltas_set_and_clear_retry_status() {
    let mut state = AppState::demo_lx();
    let pane = focus_pane(&state);
    let key = RequestKey {
        pane,
        session: "sess-child".into(),
        generation: 1,
    };
    let mut run = SubagentRun::from_record(&crate::db::chat::SubagentRecord {
        agent_id: "sub-1".into(),
        nickname: None,
        agent_path: "/root/agent".into(),
        child_session_id: "sess-child".into(),
        parent_session_id: "sess-parent".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: "running".into(),
        title: "investigate".into(),
        created_at_ms: 1_000,
        completed_at_ms: None,
        report_json: None,
        report_delivered: false,
    });
    seed_chat(&mut run, key, "msg-child");
    assert!(on_subagent_started(&mut state, pane, run));

    assert!(on_subagent_delta(
        &mut state,
        "sess-child",
        &[retrying(1, 3, "timeout", 3_000)]
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .by_session("sess-child")
            .expect("run")
            .chat
            .retry
            .as_ref()
            .map(|r| (r.attempt, r.max_attempts, r.code.as_str(), r.delay_ms)),
        Some((1, 3, "timeout", 3_000))
    );

    assert!(on_subagent_delta(
        &mut state,
        "sess-child",
        &[ChatDelta::ToolInputStarted {
            call_id: "call-1".into(),
            name: "read".into(),
            ordinal: 0,
        }]
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .by_session("sess-child")
            .expect("run")
            .chat
            .retry
            .is_none()
    );

    assert!(on_subagent_delta(
        &mut state,
        "sess-child",
        &[retrying(2, 3, "http 429", 5_000)]
    ));
    assert!(on_subagent_finished(
        &mut state,
        "sess-child",
        "failed",
        None,
        Usage::default(),
        Default::default(),
        None,
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .by_session("sess-child")
            .expect("run")
            .chat
            .retry
            .is_none()
    );
}
