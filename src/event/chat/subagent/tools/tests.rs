//! 子轮工具握手测试：验证 `finish_child_tool` 同步回填影子 `handle.chat` 的终态、摘要、结果体与错误原因。

use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::app::state::ToolStatus;
use crate::chat::agent::{AgentRole, SubagentOp, SubagentOutcome};
use crate::chat::tools::{ToolErrorCode, ToolFailure};
use crate::event::AppEvent;
use crate::event::chat::tests::{Fixture, streaming_state};

#[tokio::test]
async fn finish_child_tool_backfills_shadow_chat_result_and_handles_cancel() {
    let fixture = Fixture::new("child-tool-shadow");
    let (mut state, key, persistence, _session) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    streams
        .db_workspaces
        .insert(key.clone(), fixture.workspace().to_path_buf());
    let (tx, rx) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(tx);
    std::mem::forget(rx);
    let (ptx, prx) = mpsc::unbounded_channel::<crate::chat::process::ProcessUiEvent>();
    streams.set_process_sender(ptx);
    std::mem::forget(prx);

    let (spawn_tx, spawn_rx) = oneshot::channel();
    super::super::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-spawn"),
        SubagentOp::Spawn {
            role: AgentRole::Explorer,
            title: "Probe".into(),
            task_name: None,
            task: "check files".into(),
            items: Vec::new(),
            fork_context: false,
            fork_turns: None,
            max_tokens: None,
            model: None,
            reasoning_effort: None,
            thoroughness: None,
        },
        spawn_tx,
    );
    let SubagentOutcome::Spawned { agent_id, .. } = spawn_rx.await.expect("ok").expect("spawned")
    else {
        panic!("expected spawned");
    };
    let child_session = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .expect("child handle")
        .child_session_id
        .clone();
    let child_key = RequestKey {
        pane: key.pane,
        session: child_session.clone(),
        generation: key.generation,
    };

    // 1. 畸形参数早期占位（end_tool_input 已标 Failed 且 result_json 为空）在 finish_child_tool 后
    // 必须把真实 result_json 与详因同步回填进影子 handle.chat，而不能传 None/None 跳过。
    {
        let handle = streams.subagents.get_mut(&child_session).expect("handle");
        handle.chat.start_tool_input("c_bad", "read", 0);
        handle.chat.end_tool_input("c_bad", "{bad");
    }
    let (begin_tx, begin_rx) = oneshot::channel();
    begin_child_tool(
        &mut state,
        &mut streams,
        &persistence,
        child_key.clone(),
        ReadyToolCall {
            call_id: "c_bad".into(),
            name: "read".into(),
            arguments_json: "{}".into(),
            ordinal: 0,
            provider_metadata_json: None,
        },
        begin_tx,
    );
    let ticket_bad = begin_rx.await.expect("ack").expect("ticket");

    let detailed = "Malformed JSON in tool arguments for `read`: EOF";
    let failure =
        ToolFailure::new(ToolErrorCode::InvalidArguments, detailed).into_result(Vec::new());
    let (finish_tx, finish_rx) = oneshot::channel();
    finish_child_tool(
        &mut state,
        &mut streams,
        &persistence,
        child_key.clone(),
        &ticket_bad,
        ToolOutcome::Executed(failure),
        Some("error".into()),
        finish_tx,
    );
    finish_rx.await.expect("ack").expect("finish ok");

    let shadow_bad = streams
        .subagents
        .get(&child_session)
        .expect("handle")
        .chat
        .messages
        .iter()
        .rev()
        .find_map(|msg| msg.tool("c_bad"))
        .expect("shadow c_bad");
    assert_eq!(shadow_bad.status, ToolStatus::Failed);
    assert_eq!(shadow_bad.arguments_json, "{}");
    assert_eq!(shadow_bad.error.as_deref(), Some(detailed));
    assert!(
        shadow_bad
            .result_json
            .as_deref()
            .is_some_and(|json| json.contains("invalid_arguments")),
        "影子 handle.chat 必须回填真实 result_json: {:?}",
        shadow_bad.result_json
    );

    // 2. 早期占位被取消时，finish_child_tool(Cancelled) 同步将影子 handle.chat 推进到 Cancelled。
    {
        let handle = streams.subagents.get_mut(&child_session).expect("handle");
        handle.chat.start_tool_input("c_cancel", "read", 1);
        handle.chat.end_tool_input("c_cancel", "[1,2]");
    }
    let (begin_tx, begin_rx) = oneshot::channel();
    begin_child_tool(
        &mut state,
        &mut streams,
        &persistence,
        child_key.clone(),
        ReadyToolCall {
            call_id: "c_cancel".into(),
            name: "read".into(),
            arguments_json: "{}".into(),
            ordinal: 1,
            provider_metadata_json: None,
        },
        begin_tx,
    );
    let ticket_cancel = begin_rx.await.expect("ack").expect("ticket");
    let (finish_tx, finish_rx) = oneshot::channel();
    finish_child_tool(
        &mut state,
        &mut streams,
        &persistence,
        child_key,
        &ticket_cancel,
        ToolOutcome::Cancelled,
        None,
        finish_tx,
    );
    finish_rx.await.expect("ack").expect("finish cancel ok");

    let shadow_cancel = streams
        .subagents
        .get(&child_session)
        .expect("handle")
        .chat
        .messages
        .iter()
        .rev()
        .find_map(|msg| msg.tool("c_cancel"))
        .expect("shadow c_cancel");
    assert_eq!(shadow_cancel.status, ToolStatus::Cancelled);
    assert_eq!(shadow_cancel.arguments_json, "{}");
    assert_eq!(shadow_cancel.error, None);
    assert!(shadow_cancel.summary.is_none());
}
