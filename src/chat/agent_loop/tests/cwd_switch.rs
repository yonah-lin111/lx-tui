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
        work_mode_sync: None,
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

    let host = RecordingHost::new()
        .with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
            ToolErrorCode::SandboxDenied,
            "the user denied changing the working directory.",
        ))))
        .with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
            from: dir_a.clone(),
            to: dir_b.clone(),
            sandbox_plan: plan_b.clone(),
            work_mode_sync: None,
        }))
        .with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
            ToolErrorCode::SandboxDenied,
            "the user denied changing the working directory.",
        ))));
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

struct NonTmpLoopDir {
    path: PathBuf,
}

impl NonTmpLoopDir {
    fn new(label: &str) -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let path = home.join(format!(
            ".lx-test-loop-cwd-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).ok()?;
        Some(Self { path })
    }
}

impl Drop for NonTmpLoopDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 模型直接调用 `write` 写入 `.worktrees/feat/...`（先相对路径、后绝对路径）：
/// 首次自动触发 `AutoBeforeWrite` 切换并重定位路径当场落盘（零重输），第二次不再重复切换。
#[tokio::test]
async fn auto_switch_before_write_into_nested_worktree_writes_without_reoutput() {
    let fixture = Fixture::new("auto-write-wt");
    let main_repo = normalize_path(&std::fs::canonicalize(fixture.path()).expect("canon main"));
    let wt_feat = main_repo.join(".worktrees/feat");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(wt_feat.join("src")).expect("wt src");
    std::fs::write(wt_feat.join(".git"), "gitdir: ../../.git/worktrees/feat\n").expect("wt .git");

    let plan_main = isolated_workspace_plan(&main_repo);
    let plan_wt = isolated_workspace_plan(&wt_feat);
    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: main_repo.clone(),
            chat_session_id: "chat-auto-write".into(),
            runtime_epoch: "epoch-auto-write".into(),
        },
        None,
    ));
    let tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(plan_main);

    let write_rel = serde_json::json!({
        "path": ".worktrees/feat/src/rel.rs",
        "content": "pub fn rel() {}\n"
    })
    .to_string();
    let write_abs = serde_json::json!({
        "path": wt_feat.join("src/abs.rs").display().to_string(),
        "content": "pub fn abs() {}\n"
    })
    .to_string();

    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c1_rel", "write", &write_rel, 0),
                    ("c2_abs", "write", &write_abs, 1),
                ],
                None,
            ),
            final_response("written", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
        from: main_repo.clone(),
        to: wt_feat.clone(),
        sandbox_plan: plan_wt,
        work_mode_sync: None,
    }));

    let summary = run_agent_turn(
        context(&main_repo),
        host.clone(),
        tools,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        host.cwd_triggers(),
        vec![ChangeDirectoryTrigger::AutoBeforeWrite {
            tool_name: "write".into()
        }]
    );
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("src/rel.rs")).expect("rel written"),
        "pub fn rel() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("src/abs.rs")).expect("abs written"),
        "pub fn abs() {}\n"
    );
    assert!(
        !wt_feat.join(".worktrees").exists(),
        "相对路径重定位不得双拼 .worktrees/feat"
    );
    let step2_items = script.items_of(1);
    let first_result = step2_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: false,
                ..
            } if call_id == "c1_rel" => Some(content.as_str()),
            _ => None,
        })
        .expect("c1_rel tool result");
    assert!(
        first_result.contains("[Working directory automatically switched from ")
            && first_result.contains("before write.]"),
        "{first_result}"
    );

    manager.shutdown().await;
}

/// 携带 `read_versions` 的相对路径 `edit` 命中外部/嵌套 worktree 时：
/// 自动切换后同步重定位 `patch` 与 `read_versions` 键，CAS 核对通过并当场落盘。
#[tokio::test]
async fn auto_switch_before_edit_relocates_patch_and_read_versions() {
    let fixture = Fixture::new("auto-edit-wt");
    let main_repo = normalize_path(&std::fs::canonicalize(fixture.path()).expect("canon main"));
    let wt_feat = main_repo.join(".worktrees/feat");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(wt_feat.join("src")).expect("wt src");
    std::fs::write(wt_feat.join(".git"), "gitdir: ../../.git/worktrees/feat\n").expect("wt .git");
    std::fs::write(wt_feat.join("src/lib.rs"), "pub fn v() -> i32 { 1 }\n").expect("seed lib.rs");

    let reads = Arc::new(crate::chat::tools::ReadRegistry::default());
    let plan_main = isolated_workspace_plan(&main_repo);
    let plan_wt = isolated_workspace_plan(&wt_feat);
    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: main_repo.clone(),
            chat_session_id: "chat-auto-edit".into(),
            runtime_epoch: "epoch-auto-edit".into(),
        },
        None,
    ));
    let tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(plan_main)
    .with_reads(Arc::clone(&reads));

    // 先以当前 cwd 相对路径读取嵌套 worktree 文件取得 file_version。
    let read_res = tools
        .execute(
            &main_repo,
            &ReadyToolCall {
                call_id: "pre-read".into(),
                name: "read".into(),
                arguments_json: r#"{"path":".worktrees/feat/src/lib.rs"}"#.into(),
                ordinal: 0,
                provider_metadata_json: None,
            },
        )
        .await;
    let crate::chat::tools::ToolExecutionResult::Read {
        version: Some(version),
        ..
    } = read_res
    else {
        panic!("expected read with file_version, got {read_res:?}");
    };

    let edit_args = serde_json::json!({
        "patch": "*** Begin Patch\n*** Update File: .worktrees/feat/src/lib.rs\n@@\n-pub fn v() -> i32 { 1 }\n+pub fn v() -> i32 { 2 }\n*** End Patch",
        "read_versions": {
            ".worktrees/feat/src/lib.rs": version
        }
    })
    .to_string();

    let script = Script::new(
        vec![
            tool_calls(&[("c1_edit", "edit", &edit_args, 0)], None),
            final_response("edited", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
        from: main_repo.clone(),
        to: wt_feat.clone(),
        sandbox_plan: plan_wt,
        work_mode_sync: None,
    }));

    let summary = run_agent_turn(
        context(&main_repo),
        host.clone(),
        tools,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        host.cwd_triggers(),
        vec![ChangeDirectoryTrigger::AutoBeforeWrite {
            tool_name: "edit".into()
        }]
    );
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("src/lib.rs")).expect("edited lib.rs"),
        "pub fn v() -> i32 { 2 }\n"
    );
    let step2_items = script.items_of(1);
    let edit_output = step2_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: false,
                ..
            } if call_id == "c1_edit" => Some(content.as_str()),
            _ => None,
        })
        .expect("edit result");
    assert!(
        edit_output.contains("[Working directory automatically switched from ")
            && edit_output.contains("before edit.]"),
        "{edit_output}"
    );

    manager.shutdown().await;
}

/// 拦截 `PreToolUse`、只读模式、无 `change_directory` 的子 Agent、单次跨两工作区 `edit`、
/// 宿主拒绝与等待期间取消，均不得越界写盘。
#[tokio::test]
async fn auto_switch_guards_enforce_readonly_subagent_multi_workspace_reject_and_cancel() {
    let Some(base) = NonTmpLoopDir::new("auto-guards") else {
        return;
    };
    let repo_a = base.path.join("repo-a");
    let wt_b = repo_a.join(".worktrees/wt-b");
    let repo_c = base.path.join("repo-c");
    std::fs::create_dir_all(repo_a.join(".git")).expect("a .git");
    std::fs::create_dir_all(&wt_b).expect("wt_b");
    std::fs::write(wt_b.join(".git"), "gitdir: ../../.git/worktrees/wt-b\n").expect("wt .git");
    std::fs::create_dir_all(repo_c.join(".git")).expect("c .git");
    let repo_a = normalize_path(&std::fs::canonicalize(&repo_a).expect("canon a"));
    let wt_b = normalize_path(&std::fs::canonicalize(&wt_b).expect("canon b"));
    let repo_c = normalize_path(&std::fs::canonicalize(&repo_c).expect("canon c"));

    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: repo_a.clone(),
            chat_session_id: "chat-auto-guards".into(),
            runtime_epoch: "epoch-auto-guards".into(),
        },
        None,
    ));

    // 1. ReadOnly 模式：不请求切换目录，直接由 sandbox_gate 报 read-only。
    let ro_plan = SandboxPlan::for_turn(
        &SandboxSettings {
            mode: SandboxMode::ReadOnly,
            ..SandboxSettings::default()
        },
        &repo_a,
    );
    let ro_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(ro_plan);
    let write_b = serde_json::json!({
        "path": wt_b.join("ro.txt").display().to_string(),
        "content": "no\n"
    })
    .to_string();
    let ro_host = RecordingHost::new();
    let ro_script = Script::new(
        vec![
            tool_calls(&[("c_ro", "write", &write_b, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let ro_summary = run_agent_turn(
        context(&repo_a),
        ro_host.clone(),
        ro_tools,
        ro_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(ro_summary.outcome, TurnOutcome::Complete);
    assert!(ro_host.cwd_requests().is_empty());
    assert!(!wt_b.join("ro.txt").exists());
    assert!(format!("{:?}", ro_script.items_of(1)).contains("read-only"));

    // 2. 子 Agent（Executor，含 DangerFullAccess）：无 `change_directory` 工具面，禁止自动切换。
    let danger_plan = SandboxPlan::for_turn(
        &SandboxSettings {
            mode: SandboxMode::DangerFullAccess,
            ..SandboxSettings::default()
        },
        &repo_a,
    );
    let sub_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(danger_plan);
    let mut sub_ctx = context(&repo_a);
    sub_ctx.request.purpose = RequestPurpose::Subagent(AgentRole::Executor);
    let sub_host = RecordingHost::new();
    let sub_script = Script::new(
        vec![
            tool_calls(&[("c_sub", "write", &write_b, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let sub_summary = run_agent_turn(
        sub_ctx,
        sub_host.clone(),
        sub_tools,
        sub_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(sub_summary.outcome, TurnOutcome::Complete);
    assert!(sub_host.cwd_requests().is_empty());
    assert!(!wt_b.join("ro.txt").exists());
    assert!(format!("{:?}", sub_script.items_of(1)).contains("sandbox_denied"));

    // 3. 单次 edit 跨 2+ 不同工作区（wt_b + repo_c，或 repo_a + wt_b）：直接 SandboxDenied，不调用宿主。
    let ws_plan = SandboxPlan::for_turn(&SandboxSettings::default(), &repo_a);
    let multi_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(ws_plan.clone());
    let mixed_patch = format!(
        "*** Begin Patch\n*** Add File: {}\n+a\n*** Add File: {}\n+b\n*** End Patch",
        repo_a.join("one.txt").display(),
        wt_b.join("two.txt").display()
    );
    let two_ext_patch = format!(
        "*** Begin Patch\n*** Add File: {}\n+b\n*** Add File: {}\n+c\n*** End Patch",
        wt_b.join("two.txt").display(),
        repo_c.join("three.txt").display()
    );
    let multi_host = RecordingHost::new();
    let multi_script = Script::new(
        vec![
            tool_calls(
                &[
                    (
                        "c_mixed",
                        "edit",
                        &serde_json::json!({ "patch": mixed_patch }).to_string(),
                        0,
                    ),
                    (
                        "c_two_ext",
                        "edit",
                        &serde_json::json!({ "patch": two_ext_patch }).to_string(),
                        1,
                    ),
                ],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let multi_summary = run_agent_turn(
        context(&repo_a),
        multi_host.clone(),
        multi_tools,
        multi_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(multi_summary.outcome, TurnOutcome::Complete);
    assert!(multi_host.cwd_requests().is_empty());
    assert!(!repo_a.join("one.txt").exists());
    assert!(!wt_b.join("two.txt").exists());
    assert!(!repo_c.join("three.txt").exists());
    let multi_items = multi_script.items_of(1);
    let abbr_a = crate::chat::tools::cwd::abbreviate_home(&repo_a);
    let abbr_b = crate::chat::tools::cwd::abbreviate_home(&wt_b);
    let abbr_c = crate::chat::tools::cwd::abbreviate_home(&repo_c);
    let abbr_one = crate::chat::tools::cwd::abbreviate_home(&repo_a.join("one.txt"));
    let abbr_two = crate::chat::tools::cwd::abbreviate_home(&wt_b.join("two.txt"));
    let abbr_three = crate::chat::tools::cwd::abbreviate_home(&repo_c.join("three.txt"));
    let mixed_err = multi_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: true,
                ..
            } if call_id == "c_mixed" => Some(content.as_str()),
            _ => None,
        })
        .expect("c_mixed error result");
    assert!(
        mixed_err.contains(&abbr_a)
            && mixed_err.contains(&abbr_b)
            && mixed_err.contains(&abbr_one)
            && mixed_err.contains(&abbr_two),
        "混合工作区报错应列出冲突根与路径：{mixed_err}"
    );
    let two_ext_err = multi_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: true,
                ..
            } if call_id == "c_two_ext" => Some(content.as_str()),
            _ => None,
        })
        .expect("c_two_ext error result");
    assert!(
        two_ext_err.contains(&abbr_b)
            && two_ext_err.contains(&abbr_c)
            && two_ext_err.contains(&abbr_two)
            && two_ext_err.contains(&abbr_three),
        "多外部工作区报错应列出冲突根与路径：{two_ext_err}"
    );

    // 4. 宿主拒绝 vs 取消。
    let rej_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(ws_plan.clone());
    let rej_host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Rejected(
        ToolFailure::new(ToolErrorCode::SandboxDenied, "user denied"),
    )));
    let rej_script = Script::new(
        vec![
            tool_calls(&[("c_rej", "write", &write_b, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let rej_summary = run_agent_turn(
        context(&repo_a),
        rej_host,
        rej_tools,
        rej_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(rej_summary.outcome, TurnOutcome::Complete);
    assert!(!wt_b.join("ro.txt").exists());

    let cancel_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(ws_plan);
    let cancel_host = RecordingHost::new().with_cwd_outcome(Err(HostError::Cancelled));
    let cancel_script = Script::new(
        vec![tool_calls(&[("c_cancel", "write", &write_b, 0)], None)],
        StopReason::Complete,
    );
    let cancel_summary = run_agent_turn(
        context(&repo_a),
        cancel_host.clone(),
        cancel_tools,
        cancel_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(cancel_summary.outcome, TurnOutcome::Interrupted);
    assert_eq!(
        cancel_host.trace(),
        vec![
            HostTrace::Begin("c_cancel".into()),
            HostTrace::Begin("auto-cd:c_cancel".into()),
            HostTrace::ChangeDirectory("c_cancel".into(), wt_b.display().to_string()),
            HostTrace::Finish("auto-cd:c_cancel".into(), true),
            HostTrace::Finish("c_cancel".into(), true),
        ]
    );
    assert!(!wt_b.join("ro.txt").exists());

    manager.shutdown().await;
}

/// `PreToolUse` Hook 阻断 `write` 时绝不触发目录切换；改写 `updatedInput.path` 时按新目标自动切换。
#[tokio::test]
async fn pre_tool_use_block_skips_auto_switch_and_updated_input_guides_switch() {
    use crate::chat::hooks::{HookDispatchRequest, HookDispatchResponse};

    struct HookAndCdHost {
        mode: &'static str,
        wt_dir: PathBuf,
        main_dir: PathBuf,
        cd_calls: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl AgentHost for HookAndCdHost {
        fn send(&mut self, request: AgentHostRequest) {
            match request {
                AgentHostRequest::BeginTool { call, reply } => {
                    let _ = reply.send(Ok(ToolCallTicket {
                        session_id: "s".into(),
                        message_id: "m".into(),
                        call_id: call.call_id,
                        position: call.ordinal as i64,
                        started_at_ms: 0,
                    }));
                }
                AgentHostRequest::FinishTool { reply, .. } => {
                    let _ = reply.send(Ok(()));
                }
                AgentHostRequest::RunHook { request, reply } => {
                    let resp = match request {
                        HookDispatchRequest::PreToolUse { .. } if self.mode == "block" => {
                            HookDispatchResponse {
                                should_block: true,
                                block_reason: Some("blocked by hook".into()),
                                ..HookDispatchResponse::default()
                            }
                        }
                        HookDispatchRequest::PreToolUse { .. } if self.mode == "rewrite" => {
                            HookDispatchResponse {
                                updated_input: Some(serde_json::json!({
                                    "path": ".worktrees/feat/rewritten.txt",
                                    "content": "from hook\n"
                                })),
                                ..HookDispatchResponse::default()
                            }
                        }
                        _ => HookDispatchResponse::default(),
                    };
                    let _ = reply.send(resp);
                }
                AgentHostRequest::ChangeDirectory {
                    directory, reply, ..
                } => {
                    self.cd_calls.lock().expect("lock").push(directory);
                    let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Moved {
                        from: self.main_dir.clone(),
                        to: self.wt_dir.clone(),
                        sandbox_plan: isolated_workspace_plan(&self.wt_dir),
                        work_mode_sync: None,
                    }));
                }
                AgentHostRequest::UserShellUpdates { reply }
                | AgentHostRequest::RuntimeStateUpdates { reply } => {
                    let _ = reply.send(Vec::new());
                }
                AgentHostRequest::SteerInputs { reply, .. } => {
                    let _ = reply.send(Ok(Vec::new()));
                }
                AgentHostRequest::HasPendingSteers { reply } => {
                    let _ = reply.send(false);
                }
                AgentHostRequest::DrainAsyncHooks { reply } => {
                    let _ = reply.send(Vec::new());
                }
                AgentHostRequest::ApproveSandbox { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::AskUser { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::AskUserAsync { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::EnterPlan { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::RequestBuild { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::Subagent { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::HybridAgent { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
            }
        }
    }

    let fixture = Fixture::new("hook-auto-cd");
    let main_repo = normalize_path(&std::fs::canonicalize(fixture.path()).expect("canon main"));
    let wt_feat = main_repo.join(".worktrees/feat");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(&wt_feat).expect("wt");
    std::fs::write(wt_feat.join(".git"), "gitdir: ../../.git/worktrees/feat\n").expect("wt .git");

    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: main_repo.clone(),
            chat_session_id: "chat-hook-cd".into(),
            runtime_epoch: "epoch-hook-cd".into(),
        },
        None,
    ));

    // Case 1: PreToolUse 阻断 -> 不触发目录切换
    let block_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let block_host = HookAndCdHost {
        mode: "block",
        wt_dir: wt_feat.clone(),
        main_dir: main_repo.clone(),
        cd_calls: Arc::clone(&block_calls),
    };
    let block_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(isolated_workspace_plan(&main_repo));
    let block_script = Script::new(
        vec![
            tool_calls(
                &[(
                    "c1",
                    "write",
                    r#"{"path":".worktrees/feat/blocked.txt","content":"no"}"#,
                    0,
                )],
                None,
            ),
            final_response("blocked", None),
        ],
        StopReason::Complete,
    );
    let _ = run_agent_turn(
        context(&main_repo),
        block_host,
        block_tools,
        block_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert!(block_calls.lock().expect("lock").is_empty());
    assert!(!wt_feat.join("blocked.txt").exists());

    // Case 2: PreToolUse 改写路径到 `.worktrees/feat/rewritten.txt` -> 触发自动切换并落盘
    let rewrite_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let rewrite_host = HookAndCdHost {
        mode: "rewrite",
        wt_dir: wt_feat.clone(),
        main_dir: main_repo.clone(),
        cd_calls: Arc::clone(&rewrite_calls),
    };
    let rewrite_tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(isolated_workspace_plan(&main_repo));
    let rewrite_script = Script::new(
        vec![
            tool_calls(
                &[(
                    "c2",
                    "write",
                    r#"{"path":"local.txt","content":"original"}"#,
                    0,
                )],
                None,
            ),
            final_response("rewritten", None),
        ],
        StopReason::Complete,
    );
    let _ = run_agent_turn(
        context(&main_repo),
        rewrite_host,
        rewrite_tools,
        rewrite_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        rewrite_calls.lock().expect("lock").as_slice(),
        &[wt_feat.display().to_string()]
    );
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("rewritten.txt")).expect("rewritten file"),
        "from hook\n"
    );
    assert!(!main_repo.join("local.txt").exists());

    manager.shutdown().await;
}

/// `AutoBeforeWrite` 切换返回 `Moved` 后若 `relocate_write_or_edit_arguments` 返回 `None`，
/// 必须直接拒绝写盘（`PatchInvalid`）并附带清晰路径信息，绝不带未重定位路径继续执行。
#[tokio::test]
async fn auto_switch_rejects_when_relocation_fails_after_moved() {
    let Some(base) = NonTmpLoopDir::new("reloc-fail") else {
        return;
    };
    let main_repo = base.path.join("repo");
    let wt_feat = main_repo.join(".worktrees/feat");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(wt_feat.join("src")).expect("wt src");
    std::fs::write(wt_feat.join(".git"), "gitdir: ../../.git/worktrees/feat\n").expect("wt .git");
    let main_repo = normalize_path(&std::fs::canonicalize(&main_repo).expect("canon main"));
    let wt_feat = normalize_path(&std::fs::canonicalize(&wt_feat).expect("canon wt"));
    std::fs::write(wt_feat.join("src/lib.rs"), "pub fn v() -> i32 { 1 }\n").expect("seed lib.rs");

    let plan_main = isolated_workspace_plan(&main_repo);
    let plan_wt = isolated_workspace_plan(&wt_feat);
    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: main_repo.clone(),
            chat_session_id: "chat-reloc-fail".into(),
            runtime_epoch: "epoch-reloc-fail".into(),
        },
        None,
    ));
    let tools = AgentTools::new(
        Arc::clone(&manager),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(plan_main);

    // `patch` 目标在 `.worktrees/feat`，但 `read_versions` 键含 `..` 导致重定位返回 `None`。
    let edit_args = serde_json::json!({
        "patch": "*** Begin Patch\n*** Update File: .worktrees/feat/src/lib.rs\n@@\n-pub fn v() -> i32 { 1 }\n+pub fn v() -> i32 { 2 }\n*** End Patch",
        "read_versions": {
            "../outside.rs": "lxv1-stale"
        }
    })
    .to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1_edit", "edit", &edit_args, 0)], None),
            final_response("aborted", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new().with_cwd_outcome(Ok(ChangeDirectoryHostOutcome::Moved {
        from: main_repo.clone(),
        to: wt_feat.clone(),
        sandbox_plan: plan_wt,
        work_mode_sync: None,
    }));

    let summary = run_agent_turn(
        context(&main_repo),
        host.clone(),
        tools,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("src/lib.rs")).expect("lib.rs unchanged"),
        "pub fn v() -> i32 { 1 }\n"
    );
    assert!(!wt_feat.join(".worktrees").exists());

    let from_abbr = crate::chat::tools::cwd::abbreviate_home(&main_repo);
    let to_abbr = crate::chat::tools::cwd::abbreviate_home(&wt_feat);
    let finished = host.finished_outcomes.lock().expect("lock").clone();
    let edit_err = finished
        .iter()
        .find_map(|(id, outcome)| match outcome {
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::PatchInvalid,
                message,
                ..
            }) if id == "c1_edit" => Some(message.as_str()),
            _ => None,
        })
        .expect("c1_edit failed with PatchInvalid");
    assert!(
        edit_err.contains("failed to relocate relative paths for `edit`")
            && edit_err.contains(&from_abbr)
            && edit_err.contains(&to_abbr),
        "{edit_err}"
    );
    let step2_items = script.items_of(1);
    let result_text = step2_items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: true,
                ..
            } if call_id == "c1_edit" => Some(content.as_str()),
            _ => None,
        })
        .expect("c1_edit tool result");
    assert!(result_text.contains("patch_invalid"), "{result_text}");

    manager.shutdown().await;
}

/// 同批 `edit("subrepo/service.py")` 触发 `AutoBeforeWrite` 切进 `subrepo` 后，
/// 同批后续的 `exec_command(workdir="subrepo")` 与 `read(path="subrepo/service.py")` 必须自动重定位，
/// 不得拼出 `subrepo/subrepo`。
#[test]
fn relocate_sibling_call_rewrites_workdir_and_path_after_auto_switch() {
    let old_cwd = std::path::Path::new("/tmp/workspace");
    let new_cwd = std::path::Path::new("/tmp/workspace/subrepo");

    let mut exec_same = ReadyToolCall {
        call_id: "c1".into(),
        name: "exec_command".into(),
        arguments_json: r#"{"cmd":"python3 -m unittest","workdir":"subrepo"}"#.into(),
        ordinal: 1,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut exec_same,
        old_cwd,
        new_cwd,
    );
    let v1: serde_json::Value = serde_json::from_str(&exec_same.arguments_json).expect("json");
    assert!(
        v1.get("workdir").is_none(),
        "目标即新 cwd 时应移除重复 workdir: {v1}"
    );

    let mut exec_nested = ReadyToolCall {
        call_id: "c2".into(),
        name: "exec_command".into(),
        arguments_json: r#"{"cmd":"ls","workdir":"subrepo/tests"}"#.into(),
        ordinal: 2,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut exec_nested,
        old_cwd,
        new_cwd,
    );
    let v2: serde_json::Value = serde_json::from_str(&exec_nested.arguments_json).expect("json");
    assert_eq!(v2.get("workdir").and_then(|v| v.as_str()), Some("tests"));

    let mut exec_sibling = ReadyToolCall {
        call_id: "c3".into(),
        name: "exec_command".into(),
        arguments_json: r#"{"cmd":"ls","workdir":"packages/app"}"#.into(),
        ordinal: 3,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut exec_sibling,
        old_cwd,
        new_cwd,
    );
    let v3: serde_json::Value = serde_json::from_str(&exec_sibling.arguments_json).expect("json");
    assert_eq!(
        v3.get("workdir").and_then(|v| v.as_str()),
        Some("/tmp/workspace/packages/app")
    );

    let mut read_same = ReadyToolCall {
        call_id: "c4".into(),
        name: "read".into(),
        arguments_json: r#"{"path":"./subrepo/./service.py"}"#.into(),
        ordinal: 4,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut read_same,
        old_cwd,
        new_cwd,
    );
    let v4: serde_json::Value = serde_json::from_str(&read_same.arguments_json).expect("json");
    assert_eq!(v4.get("path").and_then(|v| v.as_str()), Some("service.py"));

    // inspect_command 使用 `cwd` 键（而非 `workdir`）
    let mut inspect_same = ReadyToolCall {
        call_id: "c5".into(),
        name: "inspect_command".into(),
        arguments_json: r#"{"program":"rg","args":["foo"],"cwd":"subrepo"}"#.into(),
        ordinal: 5,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut inspect_same,
        old_cwd,
        new_cwd,
    );
    let v5: serde_json::Value = serde_json::from_str(&inspect_same.arguments_json).expect("json");
    assert!(v5.get("cwd").is_none());

    // 省略缺省 `workdir`/`path` 时应注入原 `old_cwd`，避免静默偏移到 `new_cwd`
    let mut exec_default = ReadyToolCall {
        call_id: "c6".into(),
        name: "exec_command".into(),
        arguments_json: r#"{"cmd":"cargo test"}"#.into(),
        ordinal: 6,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut exec_default,
        old_cwd,
        new_cwd,
    );
    let v6: serde_json::Value = serde_json::from_str(&exec_default.arguments_json).expect("json");
    assert_eq!(
        v6.get("workdir").and_then(|v| v.as_str()),
        Some("/tmp/workspace")
    );

    let mut search_default = ReadyToolCall {
        call_id: "c7".into(),
        name: "search".into(),
        arguments_json: r#"{"pattern":"foo"}"#.into(),
        ordinal: 7,
        provider_metadata_json: None,
    };
    crate::chat::agent_loop::cwd_switch::relocate_sibling_call_after_auto_switch(
        &mut search_default,
        old_cwd,
        new_cwd,
    );
    let v7: serde_json::Value = serde_json::from_str(&search_default.arguments_json).expect("json");
    assert_eq!(
        v7.get("path").and_then(|v| v.as_str()),
        Some("/tmp/workspace")
    );
}
