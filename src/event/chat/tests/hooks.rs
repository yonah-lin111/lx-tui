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
