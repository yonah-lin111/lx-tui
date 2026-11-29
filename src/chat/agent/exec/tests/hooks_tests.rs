//! 无头 `lx-tui exec` Hook 集成测试：JSONL 事件、未信任仓库跳过告警、PreToolUse 拦截与 UserPromptSubmit 阻塞。

use std::sync::Arc;

use tokio::sync::watch;

use super::super::hooks::ExecHookDiscovery;
use super::super::{JsonlOutputProcessor, run_exec_turn};
use super::fixtures::{ScriptedFactory, TestDir, manual_turn, text_step, tool_step};
use crate::chat::agent_loop::TurnOutcome;
use crate::config::hooks::{
    HookDiscoveryPaths, HookHandlerConfig, HooksFile, MatcherGroup, save_hooks_file,
};
use crate::db::Database;

fn open_db(dir: &TestDir) -> Database {
    let db = Database::open(&dir.join("lx.db")).expect("open db");
    db.trust_workspace(&dir.path, "ws").expect("trust");
    db
}

#[tokio::test]
async fn exec_emits_hook_jsonl_events_and_skips_untrusted_repo_hooks() {
    let dir = TestDir::new("exec-hooks");
    let db = open_db(&dir);
    let user_hooks = dir.path.join("user_hooks.json");
    let repo_hooks = dir.path.join(".lx").join("hooks.json");

    let mut user_file = HooksFile::default();
    user_file.hooks.session_start.push(MatcherGroup {
        matcher: Some("startup".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf 'session ctx'"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: Some("Loading exec session...".into()),
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    user_file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("curr_time".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf 'blocked in exec' >&2; exit 2"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&user_hooks, &user_file).expect("save user hooks");

    // 仓库 .lx/hooks.json 未授权：必须跳过并产生 warning，不能执行！
    let marker = dir.path.join("untrusted_ran.txt");
    let mut repo_file = HooksFile::default();
    repo_file.hooks.session_start.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: format!("printf 'pwned' > '{}'", marker.display()),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&repo_hooks, &repo_file).expect("save repo hooks");

    let mut cfg = manual_turn(&db, &dir, "hello exec");
    cfg.hook_discovery = ExecHookDiscovery::Custom(HookDiscoveryPaths {
        user_path: Some(user_hooks),
        repo_path: Some(repo_hooks),
        repo_root: Some(dir.path.clone()),
        state_path: Some(dir.path.join("hooks_state.json")),
        ..HookDiscoveryPaths::default()
    });

    let mut out = Vec::new();
    let mut processor = JsonlOutputProcessor::new(&mut out, None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("c1", "curr_time", "{}")]),
            text_step("finished after block"),
        ],
        Vec::new(),
    );
    let (_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, cfg, &mut processor, factory, cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(!marker.exists(), "未信任仓库 Hook 绝不能在 exec 中执行");

    let jsonl = String::from_utf8(out).expect("utf8");
    assert!(jsonl.contains(r#""type":"hook.started""#), "{jsonl}");
    assert!(jsonl.contains(r#""type":"hook.completed""#), "{jsonl}");
    assert!(
        jsonl.contains("Skipping 1 untrusted or modified repository hook"),
        "{jsonl}"
    );
    assert!(jsonl.contains("blocked in exec"), "{jsonl}");
}

#[tokio::test]
async fn exec_user_prompt_submit_block_prevents_model_call() {
    let dir = TestDir::new("exec-hook-block-prompt");
    let db = open_db(&dir);
    let user_hooks = dir.path.join("user_hooks.json");

    let mut file = HooksFile::default();
    file.hooks.user_prompt_submit.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: r#"printf 'prompt rejected' >&2; exit 2"#.into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&user_hooks, &file).expect("save");

    let mut cfg = manual_turn(&db, &dir, "bad prompt");
    cfg.hook_discovery = ExecHookDiscovery::Custom(HookDiscoveryPaths {
        user_path: Some(user_hooks),
        repo_root: Some(dir.path.clone()),
        ..HookDiscoveryPaths::default()
    });

    let mut out = Vec::new();
    let mut processor = JsonlOutputProcessor::new(&mut out, None);
    let factory = ScriptedFactory::new(vec![text_step("must not reach model")], Vec::new());
    let (_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(
        &db,
        cfg,
        &mut processor,
        Arc::clone(&factory) as _,
        cancel_rx,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert!(
        factory.requests().is_empty(),
        "UserPromptSubmit 阻断后不得调用模型"
    );
}
