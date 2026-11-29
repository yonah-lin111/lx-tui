//! `change_directory` 工具在 `agent_loop` 中的串行调度、沙箱热更新与取消语义单测。

use std::sync::Arc;

use tokio::sync::Mutex;

use super::*;
use crate::chat::agent::{AgentRole, UNAVAILABLE_CODE};
use crate::chat::events::RequestPurpose;
use crate::chat::process::{ProcessManager, ProcessOwner};
use crate::chat::sandbox::{FileSystemAccessMode, FileSystemPath, SandboxPlan};
use crate::config::sandbox::{SandboxMode, SandboxSettings};
use crate::platform::sandbox::roots::normalize_path;

/// 构造仅允许 `root` 可写的 `workspace-write` 沙箱计划（剥离 `$TMPDIR` 与 `/tmp` 公共临时根，
/// 避免同在系统临时目录下的 `dir_a` 与 `dir_b` 互相命中）。
fn isolated_workspace_plan(root: &Path) -> SandboxPlan {
    let mut plan = SandboxPlan::for_turn(
        &SandboxSettings {
            mode: SandboxMode::WorkspaceWrite,
            ..SandboxSettings::default()
        },
        root,
    );
    plan.policy.entries.retain(|entry| {
        !(entry.access == FileSystemAccessMode::Write
            && matches!(&entry.path, FileSystemPath::Path(path) if path != root))
    });
    plan.writable_roots = plan.policy.writable_roots();
    plan
}

/// 非法参数（缺字段 / 空路径 / 未知字段 / 畸形 JSON）：绝不请求宿主，按工具错误结算并继续本轮。
#[tokio::test]
async fn change_directory_invalid_args_fail_without_calling_host() {
    let fixture = Fixture::new("cd-invalid-args");
    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c_missing", "change_directory", r#"{}"#, 0),
                    ("c_empty", "change_directory", r#"{"directory":"   "}"#, 1),
                    (
                        "c_unknown",
                        "change_directory",
                        r#"{"directory":"/tmp","extra":true}"#,
                        2,
                    ),
                    ("c_malformed", "change_directory", r#"{"directory":"#, 3),
                ],
                None,
            ),
            final_response("recovered", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        host.cwd_requests().is_empty(),
        "参数非法时不得向宿主发 ChangeDirectory 请求"
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c_missing".into()),
            HostTrace::Finish("c_missing".into(), false),
            HostTrace::Begin("c_empty".into()),
            HostTrace::Finish("c_empty".into(), false),
            HostTrace::Begin("c_unknown".into()),
            HostTrace::Finish("c_unknown".into(), false),
            HostTrace::Begin("c_malformed".into()),
            HostTrace::Finish("c_malformed".into(), false),
        ]
    );
    let items = script.items_of(1);
    for id in ["c_missing", "c_empty", "c_unknown", "c_malformed"] {
        assert!(
            items.iter().any(|item| matches!(
                item,
                ModelItem::ToolResult { call_id, is_error: true, .. } if call_id == id
            )),
            "调用 {id} 必须作为错误结果回传模型"
        );
    }
}

/// 宿主返回 `Moved` 后立即切换 `context.cwd()` 与 `executor.sandbox_plan()`：
/// 同轮后续相对路径 `write` 落到新目录，而对旧目录的 `write` 被新沙箱拒绝。
#[tokio::test]
async fn change_directory_moved_swaps_cwd_and_sandbox_plan_within_same_turn() {
    let fixture_a = Fixture::new("cd-moved-a");
    let fixture_b = Fixture::new("cd-moved-b");
    let dir_a = normalize_path(&std::fs::canonicalize(fixture_a.path()).expect("canonical a"));
    let dir_b = normalize_path(&std::fs::canonicalize(fixture_b.path()).expect("canonical b"));

    let plan_a = isolated_workspace_plan(&dir_a);
    let plan_b = isolated_workspace_plan(&dir_b);

    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: dir_a.clone(),
            chat_session_id: "chat-cd-moved".into(),
            runtime_epoch: "epoch-cd-moved".into(),
        },
        None,
    ));
    let tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(plan_a);
    let tools_observer = tools.clone();

    let write_before = serde_json::json!({
        "path": "before.txt",
        "content": "in dir_a\n"
    })
    .to_string();
    let blocked_new_before_cd = serde_json::json!({
        "path": dir_b.join("early.txt").display().to_string(),
        "content": "must fail before cd\n"
    })
    .to_string();
    let cd_args = serde_json::json!({
        "directory": dir_b.display().to_string(),
        "reason": "switch to dir_b"
    })
    .to_string();
    let write_after = serde_json::json!({
        "path": "after.txt",
        "content": "in dir_b\n"
    })
    .to_string();
    let blocked_old = serde_json::json!({
        "path": dir_a.join("blocked.txt").display().to_string(),
        "content": "must fail\n"
    })
    .to_string();
    let read_after = serde_json::json!({ "path": "after.txt" }).to_string();

    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c0_before", "write", &write_before, 0),
                    ("c1_early_b", "write", &blocked_new_before_cd, 1),
                    ("c2_cd", "change_directory", &cd_args, 2),
                    ("c3_after", "write", &write_after, 3),
                    ("c4_old", "write", &blocked_old, 4),
                ],
                None,
            ),
            tool_calls(&[("c5_read", "read", &read_after, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );

    let host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
        from: dir_a.clone(),
        to: dir_b.clone(),
        sandbox_plan: plan_b.clone(),
    }));

    let summary = run_agent_turn(
        context(&dir_a),
        host.clone(),
        tools,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(tools_observer.sandbox_plan(), Some(plan_b));
    assert_eq!(
        host.cwd_requests(),
        vec![(
            "c2_cd".to_string(),
            dir_a.clone(),
            dir_b.display().to_string(),
            Some("switch to dir_b".to_string()),
        )]
    );

    // 切换前的相对写入落入旧目录；切换前写新目录被旧沙箱拒绝；切换后的相对写入落入新目录；切换后对旧目录写入被新沙箱拒绝。
    assert_eq!(fixture_a.read("before.txt"), "in dir_a\n");
    assert!(!fixture_b.exists("early.txt"));
    assert_eq!(fixture_b.read("after.txt"), "in dir_b\n");
    assert!(
        !fixture_a.exists("blocked.txt"),
        "切换后旧工作区不得再允许写入"
    );

    let finished = host.finished_outcomes.lock().expect("lock").clone();
    assert!(matches!(
        &finished[1],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::SandboxDenied,
                ..
            })
        ) if id == "c1_early_b"
    ));
    assert!(matches!(
        &finished[2],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::ChangeDirectory {
                from,
                to,
                changed: true,
                reason: Some(reason),
            })
        ) if id == "c2_cd" && from == &dir_a && to == &dir_b && reason == "switch to dir_b"
    ));
    assert!(matches!(
        &finished[4],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::SandboxDenied,
                ..
            })
        ) if id == "c4_old"
    ));

    // 第二步模型采样里的相对 read 必须解析到新目录 dir_b。
    let step2_items = script.items_of(2);
    let read_content = step2_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: false,
                ..
            } if call_id == "c5_read" => Some(content.as_str()),
            _ => None,
        })
        .expect("read result after cwd switch");
    assert!(read_content.contains("in dir_b"), "{read_content}");

    manager.shutdown().await;
}

/// `Unchanged`、`Rejected` 与非致命 `HostError::Failed` 均按工具结果结算并继续本轮，不改写 cwd。
#[tokio::test]
async fn change_directory_unchanged_rejected_and_host_failed_continue_turn() {
    let fixture = Fixture::new("cd-nonfatal");
    let current = fixture.path().to_path_buf();
    let read_args = serde_json::json!({ "path": "check.txt" }).to_string();
    std::fs::write(current.join("check.txt"), "still here\n").expect("seed check.txt");

    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c1_same", "change_directory", r#"{"directory":"."}"#, 0),
                    (
                        "c2_reject",
                        "change_directory",
                        r#"{"directory":"/nope"}"#,
                        1,
                    ),
                    ("c3_err", "change_directory", r#"{"directory":"/down"}"#, 2),
                    ("c4_read", "read", &read_args, 3),
                ],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new()
        .with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Unchanged {
            directory: current.clone(),
        }))
        .with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
            ToolErrorCode::NotFound,
            "directory does not exist",
        ))))
        .with_cwd_outcome(Err(HostError::Failed {
            code: "change_directory_unavailable".into(),
        }));

    let summary = run_agent_turn(
        context(&current),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let finished = host.finished_outcomes.lock().expect("lock").clone();
    assert!(matches!(
        &finished[0],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::ChangeDirectory {
                from,
                to,
                changed: false,
                reason: None,
            })
        ) if id == "c1_same" && from == &current && to == &current
    ));
    assert!(matches!(
        &finished[1],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::NotFound,
                ..
            })
        ) if id == "c2_reject"
    ));
    assert!(matches!(
        &finished[2],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::Io,
                message,
                ..
            })
        ) if id == "c3_err" && message == "change_directory_unavailable"
    ));

    let items = script.items_of(1);
    let read_result = items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: false,
                ..
            } if call_id == "c4_read" => Some(content.as_str()),
            _ => None,
        })
        .expect("read after unchanged/rejected cd");
    assert!(read_result.contains("still here"), "{read_result}");
}

/// 宿主返回 `HostError::Cancelled` 时，当前调用按 `Cancelled` 结算，剩余未开始调用全部退单，整轮 `Interrupted`。
#[tokio::test]
async fn change_directory_cancelled_interrupts_turn_and_settles_remaining_calls() {
    let fixture = Fixture::new("cd-cancel");
    let second_args = r#"{"path":"never.txt","content":"x"}"#;
    let script = Script::new(
        vec![tool_calls(
            &[
                ("c1_cd", "change_directory", r#"{"directory":"/tmp"}"#, 0),
                ("c2_write", "write", second_args, 1),
            ],
            None,
        )],
        StopReason::Complete,
    );
    let host = RecordingHost::new().with_cwd_outcome(Err(HostError::Cancelled));
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();

    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1_cd".into()),
            HostTrace::ChangeDirectory("c1_cd".into(), "/tmp".into()),
            HostTrace::Finish("c1_cd".into(), true),
            HostTrace::Begin("c2_write".into()),
            HostTrace::Finish("c2_write".into(), true),
        ]
    );
    assert_eq!(script.request_count(), 1, "取消后不得再次采样");
    assert!(
        executed.lock().expect("lock").is_empty(),
        "未开始的 write 不得执行"
    );
    assert!(!fixture.exists("never.txt"));
}

/// 受限子 agent 工具面（如 Explorer）幻觉出 `change_directory` 时，执行前直接拒绝且不呼叫宿主。
#[tokio::test]
async fn change_directory_is_rejected_outside_allowed_tool_surface() {
    let fixture = Fixture::new("cd-subagent-blocked");
    let script = Script::new(
        vec![
            tool_calls(
                &[("c1_cd", "change_directory", r#"{"directory":"/tmp"}"#, 0)],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let mut ctx = context(fixture.path());
    ctx.request.purpose = RequestPurpose::Subagent(AgentRole::Explorer);

    let summary = run_agent_turn(
        ctx,
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(host.cwd_requests().is_empty());
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains(UNAVAILABLE_CODE), "{items}");
}

/// `danger-full-access` 模式下在不同工作目录写入也必须先调 `change_directory`。
#[tokio::test]
async fn danger_full_access_requires_change_directory_before_writing_other_directory() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let unique = format!(
        ".lx-test-danger-cd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let base = home.join(unique);
    let dir_a = base.join("a");
    let dir_b = base.join("b");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    let dir_a = normalize_path(&std::fs::canonicalize(&dir_a).expect("canon a"));
    let dir_b = normalize_path(&std::fs::canonicalize(&dir_b).expect("canon b"));

    let plan_a = SandboxPlan::for_turn(
        &SandboxSettings {
            mode: SandboxMode::DangerFullAccess,
            ..SandboxSettings::default()
        },
        &dir_a,
    );
    let plan_b = SandboxPlan::for_turn(
        &SandboxSettings {
            mode: SandboxMode::DangerFullAccess,
            ..SandboxSettings::default()
        },
        &dir_b,
    );

    let early_b = serde_json::json!({
        "path": dir_b.join("out.txt").to_string_lossy(),
        "content": "blocked\n",
    })
    .to_string();
    let cd_b = serde_json::json!({
        "directory": dir_b.to_string_lossy(),
        "reason": "move to b",
    })
    .to_string();
    let after_b = serde_json::json!({
        "path": "out.txt",
        "content": "allowed\n",
    })
    .to_string();
    let back_to_a = serde_json::json!({
        "path": dir_a.join("old.txt").to_string_lossy(),
        "content": "blocked\n",
    })
    .to_string();

    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c0_early_b", "write", &early_b, 0),
                    ("c1_cd", "change_directory", &cd_b, 1),
                    ("c2_after_b", "write", &after_b, 2),
                    ("c3_old_a", "write", &back_to_a, 3),
                ],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );

    let host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
        from: dir_a.clone(),
        to: dir_b.clone(),
        sandbox_plan: plan_b.clone(),
    }));
    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: dir_a.clone(),
            chat_session_id: "chat-danger-cd".into(),
            runtime_epoch: "epoch-danger-cd".into(),
        },
        None,
    ));
    let tools = AgentTools::new(manager, Arc::new(Mutex::new(TurnExecution::default())))
        .with_sandbox(plan_a);
    let summary = run_agent_turn(
        context(&dir_a),
        host,
        tools,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(dir_b.join("out.txt")).expect("written after cd"),
        "allowed\n"
    );
    assert!(
        !dir_a.join("old.txt").exists(),
        "切走后旧目录在 danger-full-access 下同样不得直接写入"
    );
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains("sandbox_denied"), "{items}");

    let _ = std::fs::remove_dir_all(&base);
}
