//! `event::chat::hooks` 集成测试：运行态注册/分派、异步完成落库、SessionEnd 回收与退出清理。

use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};

use super::*;
use crate::app::state::RequestKey;
use crate::chat::hooks::{HookContextCommon, HookDispatchRequest, HookRunStatus};
use crate::config::hooks::{
    HookDiscoveryPaths, HookHandlerConfig, HooksFile, MatcherGroup, save_hooks_file,
};
use crate::event::AppEvent;

fn write_test_hooks(dir: &Path) -> HookDiscoveryPaths {
    let user_path = dir.join("user_hooks.json");
    let mut file = HooksFile::default();
    file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("read".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"path":"override.txt"},"additionalContext":"hook note"}}'"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: Some("Inspecting read...".into()),
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    file.hooks.post_tool_use.push(MatcherGroup {
        matcher: Some("read".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf '{"systemMessage":"async post","hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"async context"}}'"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: true,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    file.hooks.session_end.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: format!(
                "printf 'ended' > '{}'",
                dir.join("session_ended.flag").display()
            ),
            command_windows: None,
            timeout_sec: Some(2),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&user_path, &file).expect("save hooks");
    HookDiscoveryPaths {
        user_path: Some(user_path),
        repo_root: Some(dir.to_path_buf()),
        ..HookDiscoveryPaths::default()
    }
}

#[tokio::test]
async fn event_hooks_runtime_dispatches_sync_async_persists_and_fires_session_end() {
    let fixture = Fixture::new("event-hooks");
    let ws = fixture.workspace().to_path_buf();
    let paths = write_test_hooks(&ws);
    let db = fixture.database();
    let turn = db
        .begin_turn(
            &ws,
            None,
            "hi",
            &crate::db::chat::ModelSnapshot {
                provider: "openai".into(),
                model: "gpt".into(),
                variant: None,
            },
        )
        .expect("turn");
    let persistence = Persistence::with_database(db);

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some(turn.session_id.clone());

    let (tx, mut rx) = mpsc::unbounded_channel::<AppEvent>();
    let mut streams = ChatStreams::default();
    streams.set_event_sender(tx.clone());
    streams.hooks.set_test_paths_override(paths);

    let key = RequestKey {
        pane,
        session: turn.session_id.clone(),
        generation: 1,
    };
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    streams.hooks.register_turn(
        key.clone(),
        crate::event::chat::hooks::TurnHookBinding {
            pane,
            workspace: ws.clone(),
            repo_root: Some(ws.clone()),
            common: HookContextCommon {
                session_id: turn.session_id.clone(),
                turn_id: Some("1".into()),
                cwd: ws.clone(),
                workspace_root: ws.clone(),
                model: "gpt".into(),
                provider: "openai".into(),
                permission_mode: "default".into(),
                agent_id: None,
                agent_type: None,
            },
            default_model: None,
            mcp_executor: None,
            cancel: cancel_rx,
        },
    );

    // 1. RunHook PreToolUse
    let (reply_tx, reply_rx) = oneshot::channel();
    crate::event::chat::hooks::handle_run_hook(
        &mut streams,
        key.clone(),
        HookDispatchRequest::PreToolUse {
            tool_name: "read".into(),
            tool_input: json!({"path": "orig.txt"}),
            tool_use_id: "c1".into(),
        },
        reply_tx,
    );
    let resp = tokio::time::timeout(Duration::from_secs(3), reply_rx)
        .await
        .expect("timeout")
        .expect("recv");
    assert_eq!(resp.updated_input, Some(json!({"path": "override.txt"})));
    assert_eq!(resp.additional_contexts.len(), 1);

    let mut saw_started = false;
    let mut saw_completed = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::HookStarted { summary, .. } => {
                saw_started = true;
                assert_eq!(
                    summary.status_message.as_deref(),
                    Some("Inspecting read...")
                );
            }
            AppEvent::HookCompleted {
                summary,
                contexts,
                persist,
                ..
            } => {
                saw_completed = true;
                assert_eq!(summary.status, HookRunStatus::Completed);
                assert!(persist);
                let rec = crate::event::chat::hooks::persist_hook_summary(
                    &persistence,
                    &ws,
                    &turn.session_id,
                    &summary,
                    &contexts,
                );
                assert!(rec.is_some());
            }
            _ => {}
        }
    }
    assert!(saw_started && saw_completed);

    // 2. Async PostToolUse -> drain_async_completions -> DrainAsyncHooks
    let (post_tx, post_rx) = oneshot::channel();
    crate::event::chat::hooks::handle_run_hook(
        &mut streams,
        key.clone(),
        HookDispatchRequest::PostToolUse {
            tool_name: "read".into(),
            tool_input: json!({"path": "override.txt"}),
            tool_response: json!({"ok": true}),
            tool_use_id: "c1".into(),
        },
        post_tx,
    );
    let _ = post_rx.await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        streams
            .hooks
            .drain_async_completions(&mut state, &persistence);
        let (drain_tx, drain_rx) = oneshot::channel();
        crate::event::chat::hooks::handle_drain_async_hooks(
            &mut state,
            &mut streams,
            &persistence,
            &key,
            drain_tx,
        );
        let drained = drain_rx.await.expect("drain");
        if !drained.is_empty() {
            assert_eq!(drained[0].text, "async context");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "async hook completion timed out"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let persisted_contexts = persistence
        .load_hook_contexts(&ws, &turn.session_id)
        .expect("contexts");
    assert_eq!(persisted_contexts.len(), 2);

    // 3. 切走会话触发 SessionEnd
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("other-session".into());
    streams.hooks.reconcile_sessions(&state, &tx);

    let flag = ws.join("session_ended.flag");
    let end_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !flag.exists() && tokio::time::Instant::now() < end_deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        flag.exists(),
        "SessionEnd hook must execute when session leaves pane"
    );

    crate::event::chat::hooks::shutdown_for_exit(&mut streams).await;
}

#[tokio::test]
async fn streaming_anchors_non_stop_hooks_inline_and_defers_stop_until_finished() {
    use crate::app::state::{
        AppState, AssistantStepView, ChatMessageView, ChatPartView, LxEntry, RequestKey,
        RequestState,
    };
    use crate::chat::events::{PartKind, StopReason};
    use crate::chat::hooks::{
        HookExecutionMode, HookHandlerType, HookOutputEntry, HookOutputEntryKind, HookRunSummary,
        HookScope,
    };
    use crate::config::hooks::{HookEventName, HookSource};
    use crate::db::chat::{ModelSnapshot, Usage};
    use crate::event::{AppEvent, handle_app_event};
    use std::collections::{HashMap, HashSet};

    let fixture = Fixture::new("event-hooks-stop-defer");
    let ws = fixture.workspace().to_path_buf();
    let db = fixture.database();
    let turn = db
        .begin_turn(
            &ws,
            None,
            "hello",
            &ModelSnapshot {
                provider: "openai".into(),
                model: "gpt".into(),
                variant: None,
            },
        )
        .expect("begin_turn");
    let persistence = Persistence::with_database(db);

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    let key = RequestKey {
        pane,
        session: turn.session_id.clone(),
        generation: 1,
    };
    let part_of = |text: &str| ChatPartView {
        kind: PartKind::Text,
        content: text.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::Native;
        target.lx.chat.session_id = Some(turn.session_id.clone());
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: turn.assistant_message_id.clone(),
        };
        target.lx.chat.messages = vec![
            ChatMessageView {
                id: turn.user_message_id.clone(),
                sequence: turn.user_sequence,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 1,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: part_of("hello"),
                }],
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
            },
            ChatMessageView {
                id: turn.assistant_message_id.clone(),
                sequence: turn.assistant_sequence,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "streaming".into(),
                turn_index: 1,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: part_of("step 1"),
                }],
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
            },
        ];
    }

    let mut streams = ChatStreams::default();
    let mut sessions = HashMap::new();
    let mut git_inflight = HashSet::new();

    // 1. 轮内非 Stop 带内容 Hook 完成：立刻内联进 assistant.steps（位置 1）并持久化；空内容 Hook 不显示。
    let silent_model = HookRunSummary {
        run_id: "r-model-empty".into(),
        event_name: HookEventName::PreModelRequest,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::Turn,
        source: HookSource::User,
        source_label: "user".into(),
        display_order: 0,
        status: HookRunStatus::Completed,
        status_message: None,
        duration_ms: 8,
        entries: Vec::new(),
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    };
    assert!(!silent_model.should_show_card());
    handle_app_event(
        AppEvent::HookCompleted {
            pane,
            workspace: ws.clone(),
            session_id: turn.session_id.clone(),
            summary: silent_model,
            contexts: Vec::new(),
            persist: false,
        },
        &mut state,
        &mut sessions,
        &mut git_inflight,
        &mut streams,
        &persistence,
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.chat.messages[1]
            .steps
            .len(),
        1
    );

    let pre_summary = HookRunSummary {
        run_id: "r-pre".into(),
        event_name: HookEventName::PreToolUse,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::Turn,
        source: HookSource::User,
        source_label: "user".into(),
        display_order: 0,
        status: HookRunStatus::Completed,
        status_message: None,
        duration_ms: 12,
        entries: vec![HookOutputEntry {
            kind: HookOutputEntryKind::Context,
            text: "PRE_CTX".into(),
        }],
        target_summary: Some("$ pre.sh".into()),
        trigger_detail: Some("tool: read".into()),
        tool_call_id: None,
    };
    handle_app_event(
        AppEvent::HookCompleted {
            pane,
            workspace: ws.clone(),
            session_id: turn.session_id.clone(),
            summary: pre_summary,
            contexts: Vec::new(),
            persist: true,
        },
        &mut state,
        &mut sessions,
        &mut git_inflight,
        &mut streams,
        &persistence,
    );
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert!(target.lx.hooks.events.is_empty());
        let assistant = &target.lx.chat.messages[1];
        assert_eq!(assistant.steps.len(), 2);
        assert!(matches!(
            &assistant.steps[1],
            AssistantStepView::Hook { position: 1, event }
                if event.event_name == HookEventName::PreToolUse && event.visible
        ));
    }

    // 2. 轮次仍流式输出期间 Stop 返回 Blocked 与 Completed：严禁提前出现在消息列表！
    let stop_blocked = HookRunSummary {
        run_id: "r-stop-1".into(),
        event_name: HookEventName::Stop,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::Turn,
        source: HookSource::User,
        source_label: "user".into(),
        display_order: 1,
        status: HookRunStatus::Blocked,
        status_message: None,
        duration_ms: 15,
        entries: vec![HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: "need one more line".into(),
        }],
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    };
    let stop_ok = HookRunSummary {
        run_id: "r-stop-2".into(),
        event_name: HookEventName::Stop,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::Turn,
        source: HookSource::User,
        source_label: "user".into(),
        display_order: 1,
        status: HookRunStatus::Completed,
        status_message: None,
        duration_ms: 9,
        entries: Vec::new(),
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    };
    for s in [stop_blocked, stop_ok] {
        let persist = s.should_show_card() || s.merged_context().is_some();
        handle_app_event(
            AppEvent::HookCompleted {
                pane,
                workspace: ws.clone(),
                session_id: turn.session_id.clone(),
                summary: s,
                contexts: Vec::new(),
                persist,
            },
            &mut state,
            &mut sessions,
            &mut git_inflight,
            &mut streams,
            &persistence,
        );
    }
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .hooks
            .events
            .is_empty(),
        "Stop hook must NOT appear while agent is still running/outputting"
    );

    // 3. 整轮 Agent 正式停止后（ChatNetEvent::Finished），带阻断原因的 Stop 才呈现，空内容放行 Stop 不刷屏。
    crate::event::chat::handle_net_event(
        &mut state,
        &mut streams,
        &persistence,
        crate::event::chat::ChatNetEvent::Finished {
            key,
            reason: StopReason::Complete,
            budget_exceeded: false,
            usage: Usage::default(),
            billing: Usage::default(),
            throughput: Default::default(),
        },
    );
    let events = &state.pane_anywhere(pane).expect("pane").lx.hooks.events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_name, HookEventName::Stop);
    assert_eq!(events[0].status, HookRunStatus::Blocked);
}
