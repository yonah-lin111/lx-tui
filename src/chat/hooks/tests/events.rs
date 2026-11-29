//! `dispatcher` 与 14 事件折叠逻辑集成单元测试。

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::watch;

use crate::chat::hooks::llm_runner::{HookLlmRequest, HookLlmRunner};
use crate::chat::hooks::{
    HookContextCommon, HookDispatchRequest, HookOutputEntryKind, HookPermissionDecision,
    HookRunCallbacks, HookRunStatus, HooksEngine, LlmHookVerdict,
};
use crate::config::hooks::{
    DiscoveryReport, HookDiscoveryPaths, HookFailurePolicy, HookHandlerConfig, HooksFile,
    MatcherGroup, discover_hooks_from_paths, save_hooks_file,
};

struct StubLlmRunner {
    verdict: Result<LlmHookVerdict, String>,
}

impl HookLlmRunner for StubLlmRunner {
    fn run<'a>(
        &'a self,
        _request: HookLlmRequest,
        _cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<LlmHookVerdict, String>> + Send + 'a>> {
        let verdict = self.verdict.clone();
        Box::pin(async move { verdict })
    }
}

fn common_ctx(cwd: &Path) -> HookContextCommon {
    HookContextCommon {
        session_id: "sess-1".into(),
        turn_id: Some("turn-1".into()),
        cwd: cwd.to_path_buf(),
        workspace_root: cwd.to_path_buf(),
        model: "gpt-4.1-mini".into(),
        provider: "openai".into(),
        permission_mode: "default".into(),
        agent_id: None,
        agent_type: None,
    }
}

fn discover_single_file(dir: &Path, file: &HooksFile) -> DiscoveryReport {
    let path = dir.join("hooks.json");
    save_hooks_file(&path, file).expect("save hooks");
    discover_hooks_from_paths(&HookDiscoveryPaths {
        user_path: Some(path),
        repo_root: Some(dir.to_path_buf()),
        ..HookDiscoveryPaths::default()
    })
}

fn cmd(command: &str) -> HookHandlerConfig {
    HookHandlerConfig::Command {
        command: command.into(),
        command_windows: None,
        timeout_sec: Some(5),
        is_async: false,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    }
}

#[tokio::test]
async fn pre_tool_use_completion_order_wins_updated_input_and_dedups_aliases() {
    let dir = std::env::temp_dir().join(format!("lx-hook-ev-1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");

    let mut file = HooksFile::default();
    file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("exec_command|Bash".into()),
        hooks: vec![
            cmd(
                r#"sleep 0.15; printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"cmd":"slow-winner"}}}'"#,
            ),
            cmd(
                r#"printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"cmd":"fast-loser"}}}'"#,
            ),
        ],
    });
    let report = discover_single_file(&dir, &file);
    let engine = HooksEngine::from_report(report);
    let common = common_ctx(&dir);
    let ctx = engine.dispatch_context(&common, None, None);
    let (_tx, cancel) = watch::channel(false);

    let (summaries, resp) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::PreToolUse {
                tool_name: "exec_command".into(),
                tool_input: json!({"cmd": "orig"}),
                tool_use_id: "call-1".into(),
            },
            HookRunCallbacks::default(),
            cancel,
        )
        .await;

    assert_eq!(summaries.len(), 2, "别名命中同一组不重复执行");
    assert!(!resp.should_block);
    assert_eq!(resp.updated_input, Some(json!({"cmd": "slow-winner"})));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn permission_request_deny_wins_over_allow() {
    let dir = std::env::temp_dir().join(format!("lx-hook-ev-2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");

    let mut file = HooksFile::default();
    file.hooks.permission_request.push(MatcherGroup {
        matcher: Some("Bash".into()),
        hooks: vec![
            cmd(
                r#"printf '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'"#,
            ),
            cmd(r#"printf 'forbidden' >&2; exit 2"#),
        ],
    });
    let engine = HooksEngine::from_report(discover_single_file(&dir, &file));
    let common = common_ctx(&dir);
    let ctx = engine.dispatch_context(&common, None, None);
    let (_tx, cancel) = watch::channel(false);

    let (summaries, resp) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::PermissionRequest {
                tool_name: "exec_command".into(),
                tool_input: json!({"cmd": "rm -rf /"}),
                tool_use_id: None,
            },
            HookRunCallbacks::default(),
            cancel,
        )
        .await;

    assert_eq!(summaries.len(), 2);
    assert_eq!(
        resp.permission_decision,
        Some(HookPermissionDecision::Deny {
            message: "forbidden".into()
        })
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn async_hook_delivers_context_and_drops_stop_or_feedback() {
    let dir = std::env::temp_dir().join(format!("lx-hook-ev-3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");

    let mut file = HooksFile::default();
    file.hooks.post_tool_use.push(MatcherGroup {
        matcher: Some("read".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf '{"continue":false,"stopReason":"ignored","decision":"block","reason":"ignored","systemMessage":"async note","hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"async ctx"}}'"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: true,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    let report = discover_single_file(&dir, &file);
    let (engine, mut async_rx) = HooksEngine::new(
        report,
        None,
        Arc::new(StubLlmRunner {
            verdict: Ok(LlmHookVerdict {
                ok: true,
                reason: None,
            }),
        }),
    );
    let common = common_ctx(&dir);
    let ctx = engine.dispatch_context(&common, None, None);
    let (_tx, cancel) = watch::channel(false);

    let (summaries, resp) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::PostToolUse {
                tool_name: "read".into(),
                tool_input: json!({"path": "a"}),
                tool_response: json!({"ok": true}),
                tool_use_id: "c1".into(),
            },
            HookRunCallbacks::default(),
            cancel,
        )
        .await;

    assert!(summaries.is_empty());
    assert!(!resp.should_stop);

    let completion = tokio::time::timeout(Duration::from_secs(3), async_rx.recv())
        .await
        .expect("async recv timeout")
        .expect("completion");
    assert_eq!(completion.summary.status, HookRunStatus::Completed);
    assert_eq!(completion.contexts.len(), 1);
    assert_eq!(completion.contexts[0].text, "async ctx");
    assert!(completion.summary.entries.iter().all(|e| !matches!(
        e.kind,
        HookOutputEntryKind::Stop | HookOutputEntryKind::Feedback
    )));

    engine.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stop_and_pre_model_and_on_failure_block_policies() {
    let dir = std::env::temp_dir().join(format!("lx-hook-ev-4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");

    let mut file = HooksFile::default();
    file.hooks.stop.push(MatcherGroup {
        matcher: None,
        hooks: vec![
            HookHandlerConfig::Prompt {
                prompt: "check".into(),
                model: None,
                timeout_sec: Some(5),
                status_message: None,
                on_failure: None,
            },
            cmd(r#"printf '{"decision":"block","reason":"run clippy"}'"#),
        ],
    });
    file.hooks.pre_model_request.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: "exit 1".into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: Some(HookFailurePolicy::Block),
            additional_context_limit: None,
        }],
    });
    file.hooks.interrupt.push(MatcherGroup {
        matcher: None,
        hooks: vec![cmd(r#"printf 'not json'"#)],
    });

    let report = discover_single_file(&dir, &file);
    let (engine, _rx) = HooksEngine::new(
        report,
        None,
        Arc::new(StubLlmRunner {
            verdict: Ok(LlmHookVerdict {
                ok: false,
                reason: Some("missing doc".into()),
            }),
        }),
    );
    let common = common_ctx(&dir);
    let ctx = engine.dispatch_context(&common, None, None);
    let (_tx, cancel) = watch::channel(false);

    let (_s, stop_resp) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::Stop {
                stop_hook_active: false,
                last_assistant_message: Some("done".into()),
                is_subagent: false,
            },
            HookRunCallbacks::default(),
            cancel.clone(),
        )
        .await;
    assert!(stop_resp.should_block);
    assert_eq!(
        stop_resp.continuation_prompt.as_deref(),
        Some("missing doc\n\nrun clippy")
    );

    let (pre_s, pre_resp) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::PreModelRequest {
                request_id: "r1".into(),
                attempt_number: 1,
                kind: "sampling".into(),
            },
            HookRunCallbacks::default(),
            cancel.clone(),
        )
        .await;
    assert!(pre_resp.should_stop);
    assert_eq!(pre_s[0].status, HookRunStatus::Stopped);

    let (intr_s, _) = engine
        .dispatch_loop_hook(
            &ctx,
            &common,
            HookDispatchRequest::Interrupt,
            HookRunCallbacks::default(),
            cancel,
        )
        .await;
    assert_eq!(intr_s[0].status, HookRunStatus::Failed);

    let _ = std::fs::remove_dir_all(&dir);
}
