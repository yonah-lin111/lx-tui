//! TUI 子 agent `failed` 轮次（零产出、含工具与部分正文、纯空白）重放事件层测试。

use super::subagent::{fixture_with_parent, spawn_explorer};
use super::*;
use crate::chat::agent::AgentRole;
use crate::db::chat::{ChatPart, TurnOutcome};

#[tokio::test]
async fn failed_turn_is_replayed_with_turn_failed_marker_and_followup_envelope() {
    let (fixture, mut state, key, persistence, mut streams, _parent) = fixture_with_parent();
    let agent_id =
        spawn_explorer(&mut state, &mut streams, &persistence, &key, "initial scan").await;
    let child_session = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .expect("handle")
        .child_session_id
        .clone();
    crate::event::chat::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane: key.pane,
            session: child_session.clone(),
            generation: key.generation,
        },
        StopReason::Failed {
            code: "timeout".into(),
        },
        Usage::default(),
    );

    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let mcp = crate::mcp::McpToolSnapshot::default();
    let current = [crate::db::chat::PersistedInputItem::Text {
        text: "continue from previous scan".into(),
    }];
    let ctx = crate::event::chat::subagent::assemble_child_context(
        persistence.database().expect("db"),
        fixture.workspace(),
        &key.session,
        &agent_id,
        &child_session,
        "",
        AgentRole::Explorer,
        crate::event::chat::subagent::ChildPromptContext {
            system_prompt_override: None,
            model_identity: None,
            environment: "<environment_context/>",
            instructions: None,
            skills: None,
            mcp: &mcp,
        },
        fixture.workspace(),
        &model,
        None,
        Some(200_000),
        Some(4096),
        true,
        &current,
        &state.subagents_config,
        crate::event::chat::subagent::ChildTurnLimits {
            depth: 1,
            max_depth: 2,
            max_tokens: None,
            explorer_thoroughness: None,
        },
    )
    .expect("assemble child context");
    let items = ctx.items();
    let expected_marker = crate::chat::agent::format_turn_failed_marker(Some("timeout"));
    assert!(
        !items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(s) if s.trim().is_empty())),
        "failed turn without text must not emit empty AssistantText block: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == "initial scan")),
        "failed turn user task must be preserved: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == &expected_marker)),
        "failed turn must carry <turn_failed reason=\"timeout\">: {items:?}"
    );
}

#[tokio::test]
async fn failed_turn_with_completed_tool_partial_text_and_running_tool_replays_cleanly() {
    let (fixture, mut state, key, persistence, mut streams, _parent) = fixture_with_parent();
    let agent_id = spawn_explorer(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        "scan Cargo.toml",
    )
    .await;
    let handle = streams
        .subagents
        .values()
        .find(|h| h.agent_id == agent_id)
        .expect("handle");
    let child_session = handle.child_session_id.clone();
    let child_assistant = handle.child_assistant_id.clone();
    let db = persistence.database().expect("db");

    // 1 个已完成工具 + 1 个未终态 running 工具 + 部分正文 + 特殊字符错误码。
    let ok_ticket = db
        .begin_tool_call(
            fixture.workspace(),
            &child_session,
            &child_assistant,
            "child-read-ok",
            "read",
            r#"{"path":"Cargo.toml"}"#,
        )
        .expect("begin ok tool");
    db.mark_tool_running(fixture.workspace(), &ok_ticket)
        .expect("mark running");
    db.finish_tool_call(
        fixture.workspace(),
        &ok_ticket,
        &ToolCallResult {
            status: ToolTerminalStatus::Completed,
            result_json: Some(r#"{"tool":"read","content":"name = lx-tui"}"#.into()),
            error_text: None,
            model_output: Some("CHILD_CARGO_TOML_OK".into()),
        },
    )
    .expect("finish ok tool");

    let stale_ticket = db
        .begin_tool_call(
            fixture.workspace(),
            &child_session,
            &child_assistant,
            "child-read-running",
            "read",
            r#"{"path":"NEVER_REPLAY_CHILD.rs"}"#,
        )
        .expect("begin running tool");
    db.mark_tool_running(fixture.workspace(), &stale_ticket)
        .expect("mark stale running");

    db.finish_subagent_turn(
        fixture.workspace(),
        &agent_id,
        &child_assistant,
        &[ChatPart {
            position: 10,
            kind: "text".into(),
            content: "CHILD_PARTIAL_ANALYSIS".into(),
            provider_metadata_json: None,
            started_at_ms: Some(1),
            ended_at_ms: Some(2),
            completed_at_ms: Some(2),
        }],
        &TurnOutcome::Failed {
            error_code: "rate_limit <429> & \"retry\"".into(),
        },
        Usage::default(),
        Default::default(),
        Default::default(),
        None,
    )
    .expect("finish failed subagent turn");

    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let mcp = crate::mcp::McpToolSnapshot::default();
    let current = [crate::db::chat::PersistedInputItem::Text {
        text: "continue without re-reading Cargo.toml".into(),
    }];
    let ctx = crate::event::chat::subagent::assemble_child_context(
        db,
        fixture.workspace(),
        &key.session,
        &agent_id,
        &child_session,
        "",
        AgentRole::Explorer,
        crate::event::chat::subagent::ChildPromptContext {
            system_prompt_override: None,
            model_identity: None,
            environment: "<environment_context/>",
            instructions: None,
            skills: None,
            mcp: &mcp,
        },
        fixture.workspace(),
        &model,
        None,
        Some(200_000),
        Some(4096),
        true,
        &current,
        &state.subagents_config,
        crate::event::chat::subagent::ChildTurnLimits {
            depth: 1,
            max_depth: 2,
            max_tokens: None,
            explorer_thoroughness: None,
        },
    )
    .expect("assemble child context");
    let items = ctx.items();
    assert!(
        items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantToolCall { call_id, .. } if call_id == "child-read-ok"
        )),
        "completed tool call must be replayed"
    );
    assert!(
        items.iter().any(|item| matches!(
            item,
            ModelItem::ToolResult { call_id, content, .. }
                if call_id == "child-read-ok" && content.contains("CHILD_CARGO_TOML_OK")
        )),
        "completed tool result must be replayed"
    );
    assert!(
        !items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantToolCall { call_id, .. } if call_id == "child-read-running"
        )),
        "non-terminal running tool must be excluded"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(text) if text == "CHILD_PARTIAL_ANALYSIS")),
        "partial text before failure must be preserved"
    );
    assert!(
        items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text)
                if text.contains("<turn_failed reason=\"rate_limit &lt;429&gt; &amp; &quot;retry&quot;\">")
        )),
        "XML-escaped <turn_failed> marker must be injected: {items:?}"
    );
}
