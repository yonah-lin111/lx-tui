//! `change_directory` 工具与手动 `/cd` 的事件层端到端测试：
//! 后台路径解析、Git sibling worktree 免批、D3 授权审批、沙箱热替换、取消与 `/btw` 拒绝。

use std::process::Command;
use std::sync::Arc;

use tokio::sync::{Mutex, mpsc, oneshot, watch};

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::PaneView;
use crate::app::toast::ToastKind;
use crate::chat::agent_loop::{
    AgentTools, ChangeDirectoryHostOutcome, ChangeDirectoryTrigger, TurnExecution,
};
use crate::chat::events::RequestPurpose;
use crate::chat::process::{ProcessManager, ProcessOwner};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxPlan};
use crate::chat::tools::ToolErrorCode;
use crate::chat::tools::cwd::{abbreviate_home, canonical_or_self};
use crate::config::sandbox::{EscalationPolicy, SandboxMode, SandboxSettings};
use crate::db::chat::CwdSwitchSource;
use crate::db::sandbox::{SandboxRuleKind, SessionSandboxRule};

fn spawn_test_executor(
    workspace: &Path,
    session_id: &str,
    sandbox: SandboxPlan,
) -> (Arc<ProcessManager>, AgentTools) {
    let processes = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: workspace.to_path_buf(),
            chat_session_id: session_id.to_string(),
            runtime_epoch: "epoch-cd-test".into(),
        },
        None,
    ));
    let executor = AgentTools::new(
        Arc::clone(&processes),
        Arc::new(Mutex::new(TurnExecution::default())),
    )
    .with_sandbox(sandbox);
    (processes, executor)
}

fn empty_chat_request() -> ChatRequest {
    ChatRequest {
        turns: Vec::new(),
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: None,
        tools: std::sync::Arc::new(crate::chat::tools::turn_tools(
            crate::chat::agent::ToolSurface::Main,
            &crate::mcp::McpToolSnapshot::default(),
        )),
        cache: Default::default(),
    }
}

/// 驱动一轮包含 `change_directory` 的真实 `AgentTools` + `EventHost` 轮次；
/// `on_approval` 可选地在审批面板入队时模拟用户裁决（Enter / Esc / 取消）。
async fn run_cd_turn<F>(
    state: &mut AppState,
    key: &RequestKey,
    persistence: &mut Persistence,
    streams: &mut ChatStreams,
    initial_cwd: &Path,
    executor: AgentTools,
    transport: &FakeTransport,
    mut on_approval: F,
) -> TurnSummary
where
    F: FnMut(&mut AppState, &mut ChatStreams, &mpsc::UnboundedSender<AppEvent>, &mut Persistence),
{
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    transport.attach(sender.clone(), key.clone());
    streams.set_event_sender(sender.clone());
    streams.set_visible_panes(&[(key.pane, Rect::new(0, 0, 80, 24))]);
    streams.db_workspaces.insert(
        key.clone(),
        state.chat_session_key_for_pane(key.pane).expect("ws key"),
    );

    let (cancel_tx, cancel) = watch::channel(false);
    streams.cancels.insert(key.clone(), cancel_tx);

    let prepared = prepare_turn(empty_chat_request(), initial_cwd.to_path_buf());
    let mut driver = Box::pin(host::drive_with(
        prepared.context,
        host::EventHost {
            key: key.clone(),
            sender: sender.clone(),
        },
        executor,
        transport.stream_one(),
        cancel,
    ));

    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            tokio::select! {
                summary = &mut driver => break summary,
                Some(event) = receiver.recv() => {
                    match event {
                        AppEvent::AgentHost(host_event) => {
                            let is_begin = matches!(&host_event, AgentHostEvent::BeginTool { .. });
                            let is_finish_cd = matches!(
                                &host_event,
                                AgentHostEvent::FinishToolChangeDirectory { .. }
                            );
                            handle_agent_host_event(state, streams, persistence, host_event);
                            if is_begin {
                                flush_pending_tool_begins(state, streams, persistence);
                            }
                            if is_finish_cd
                                && !state
                                    .pane_anywhere(key.pane)
                                    .expect("pane")
                                    .lx
                                    .approvals
                                    .is_empty()
                            {
                                on_approval(state, streams, &sender, persistence);
                            }
                        }
                        AppEvent::ChatNet(net_event) => {
                            handle_net_event(state, streams, persistence, net_event);
                        }
                        _ => {}
                    }
                }
            }
        }
    })
    .await
    .expect("change_directory turn must finish within timeout")
}

#[tokio::test]
async fn tool_change_directory_within_workspace_auto_allows_and_updates_same_turn_cwd() {
    let fixture = Fixture::new("cd-auto-sub");
    let sub_dir = fixture.workspace().join("packages/app");
    std::fs::create_dir_all(&sub_dir).expect("create sub dir");
    let canonical_sub = canonical_or_self(&sub_dir);

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), fixture.workspace()),
    );
    let observer = executor.clone();

    let cd_args = serde_json::json!({ "directory": "packages/app" }).to_string();
    let write_args = serde_json::json!({
        "path": "hello.txt",
        "content": "inside subdir\n"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(
                &[
                    ("call-cd-1", "change_directory", &cd_args, 0),
                    ("call-write-1", "write", &write_args, 1),
                ],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |_, _, _, _| panic!("workspace subdir must not prompt for approval"),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(sub_dir.join("hello.txt")).expect("written in sub"),
        "inside subdir\n"
    );

    // DB 与应用状态均已同步到新目录，且免批切换不写入 approved_external_dirs。
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        Some(canonical_sub.clone())
    );
    let switches = persistence.cwd_switches(fixture.workspace(), &session_id);
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert_eq!(switches[0].to_cwd, canonical_sub.to_string_lossy());

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_sub.clone()));
    assert_eq!(
        pane.lx.cwd_switch.mention_cwd, None,
        "Agent 工具 change_directory 不得修改 mention_cwd"
    );
    assert!(pane.lx.cwd_switch.approved_external_dirs.is_empty());
    assert_eq!(pane.lx.chat.project_root, Some(canonical_sub.clone()));
    assert_eq!(
        state.session_cwd_for_pane(key.pane),
        Some(canonical_sub.clone())
    );
    assert_eq!(
        update::lx_mention_root_for_pane(&state, key.pane),
        Some(fixture.workspace().to_path_buf()),
        "Agent 工具 change_directory 后 `@` 面板扫描根必须保持启动目录"
    );
    assert_eq!(
        pane.lx.mention().root(),
        Some(fixture.workspace()),
        "输入框 `@` 候选根保持启动目录"
    );
    assert!(
        observer
            .sandbox_plan()
            .expect("plan")
            .writable_roots
            .iter()
            .any(|root| root == &canonical_sub)
    );

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_auto_allows_sibling_git_worktree() {
    let fixture = Fixture::new("cd-git-wt");
    let main_repo = fixture.workspace();
    let wt_sibling = fixture.root.join("wt-sibling");

    let run_git = |cwd: &Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(main_repo, &["init"]);
    run_git(main_repo, &["config", "user.email", "test@example.com"]);
    run_git(main_repo, &["config", "user.name", "Test"]);
    std::fs::write(main_repo.join("README.md"), "init\n").expect("seed readme");
    run_git(main_repo, &["add", "README.md"]);
    run_git(main_repo, &["commit", "-m", "init"]);
    run_git(
        main_repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/sibling",
            wt_sibling.to_str().expect("utf8 path"),
        ],
    );
    let canonical_wt = canonical_or_self(&wt_sibling);

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        main_repo,
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), main_repo),
    );
    let cd_args = serde_json::json!({
        "directory": wt_sibling.to_string_lossy()
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("call-wt", "change_directory", &cd_args, 0)], None),
            final_response("in sibling worktree", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        main_repo,
        executor,
        &transport,
        |_, _, _, _| panic!("sibling git worktree must be auto-allowed without approval"),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .cwd_switch
            .active_cwd,
        Some(canonical_wt.clone())
    );
    assert_eq!(
        persistence.session_cwd(main_repo, &session_id),
        Some(canonical_wt)
    );

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_unchanged_and_missing_target_continue_without_switching() {
    let fixture = Fixture::new("cd-unchanged-err");
    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), fixture.workspace()),
    );
    let transport = FakeTransport::new(
        vec![
            tool_calls(
                &[
                    ("c1-same", "change_directory", r#"{"directory":"."}"#, 0),
                    (
                        "c2-missing",
                        "change_directory",
                        r#"{"directory":"./missing-dir"}"#,
                        1,
                    ),
                ],
                None,
            ),
            final_response("handled", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |_, _, _, _| panic!("unchanged/missing paths must not open approval"),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        None
    );
    assert!(
        persistence
            .cwd_switches(fixture.workspace(), &session_id)
            .is_empty()
    );
    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].status, "completed");
    assert_eq!(rows[1].status, "failed");

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_external_rejected_under_escalation_never() {
    let fixture = Fixture::new("cd-never");
    let ext_dir = fixture.root.join("external");
    std::fs::create_dir_all(&ext_dir).expect("create external");

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    state.sandbox.escalation = EscalationPolicy::Never;
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let cd_args = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
        "reason": "inspect external repo"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("c-never", "change_directory", &cd_args, 0)], None),
            final_response("denied", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |_, _, _, _| panic!("escalation=never must reject immediately without opening approval"),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows[0].status, "failed");
    assert!(
        rows[0]
            .error_text
            .as_deref()
            .is_some_and(|text| text.contains("escalation=never")),
        "{:?}",
        rows[0].error_text
    );
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        None
    );

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_external_approval_caches_dir_rebuilds_sandbox_and_syncs_panes() {
    let fixture = Fixture::new("cd-approve");
    let ext_dir = fixture.root.join("external-repo");
    std::fs::create_dir_all(&ext_dir).expect("create external");
    let canonical_ext = canonical_or_self(&ext_dir);
    let canonical_ws = canonical_or_self(fixture.workspace());

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    // 再分一个绑定同会话的窗格，验证审批通过后双窗格同步。
    let pane2 = state
        .active_tab_mut()
        .split_pane(key.pane, crate::app::state::Direction::Horizontal)
        .expect("split");
    if let Some(p2) = state.pane_mut_anywhere(pane2) {
        p2.view = PaneView::Lx;
        p2.lx.chat.session_id = Some(session_id.clone());
    }
    state.active_tab_mut().layout.focus_pane(key.pane);
    // 给会话加一条自定义沙箱规则，验证重建 SandboxPlan 时会保留会话规则。
    persistence
        .database()
        .expect("db")
        .insert_sandbox_rule(
            fixture.workspace(),
            &session_id,
            &SessionSandboxRule {
                kind: SandboxRuleKind::Exact,
                tokens: vec!["pwd".into()],
            },
        )
        .expect("insert rule");

    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let observer = executor.clone();

    let cd_ext = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
        "reason": "read external module"
    })
    .to_string();
    let cd_back = serde_json::json!({
        "directory": canonical_ws.to_string_lossy(),
    })
    .to_string();
    let cd_ext_again = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
    })
    .to_string();

    let transport = FakeTransport::new(
        vec![
            tool_calls(
                &[
                    ("c1-ext", "change_directory", &cd_ext, 0),
                    ("c2-back", "change_directory", &cd_back, 1),
                    // 回到曾批准过的外部目录：同一会话内应自动放行，不再弹窗。
                    ("c3-ext-again", "change_directory", &cd_ext_again, 2),
                ],
                None,
            ),
            final_response("all switched", None),
        ],
        StopReason::Complete,
    );

    let mut approval_count = 0usize;
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |state, streams, sender, persistence| {
            approval_count += 1;
            let front = state
                .pane_anywhere(key.pane)
                .expect("pane")
                .lx
                .approvals
                .front()
                .expect("approval");
            assert_eq!(front.request.kind, SandboxApprovalKind::ChangeDirectory);
            assert_eq!(
                front.request.from_cwd.as_deref(),
                Some(abbreviate_home(fixture.workspace()).as_str())
            );
            assert_eq!(front.request.cwd, abbreviate_home(&canonical_ext));
            assert_eq!(front.request.justification, "read external module");

            crate::app::update::apply_lx_input(state, LxInput::Enter);
            persistence.pump(state);
            pump_chat_streams(state, streams, sender, persistence);
        },
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(approval_count, 1, "同一外部目录再次切入不得二次弹窗");

    for pid in [key.pane, pane2] {
        let pane = state.pane_anywhere(pid).expect("pane");
        assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_ext.clone()));
        assert_eq!(
            pane.lx.cwd_switch.approved_external_dirs,
            vec![canonical_ext.clone()]
        );
    }

    let rebuilt = observer.sandbox_plan().expect("rebuilt sandbox");
    assert_eq!(rebuilt.mode, SandboxMode::WorkspaceWrite);
    assert!(rebuilt.writable_roots.contains(&canonical_ext));
    assert_eq!(rebuilt.approved_exact, vec![vec!["pwd".to_string()]]);

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_external_denied_keeps_cwd_and_fails_tool() {
    let fixture = Fixture::new("cd-deny");
    let ext_dir = fixture.root.join("external-deny");
    std::fs::create_dir_all(&ext_dir).expect("create external");

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let cd_ext = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("c1-deny", "change_directory", &cd_ext, 0)], None),
            final_response("stayed put", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |state, streams, sender, persistence| {
            crate::app::update::apply_lx_input(state, LxInput::Escape);
            persistence.pump(state);
            pump_chat_streams(state, streams, sender, persistence);
        },
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, None);
    assert!(pane.lx.cwd_switch.approved_external_dirs.is_empty());
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        None
    );
    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows[0].status, "failed");
    assert!(
        rows[0]
            .error_text
            .as_deref()
            .is_some_and(|text| text.contains("denied"))
    );

    processes.shutdown().await;
}

#[tokio::test]
async fn tool_change_directory_cancelled_during_approval_and_stale_key_rejected() {
    // 1. 审批挂起期间触发取消：必须唤醒 loop 为 Interrupted，工具落 Cancelled。
    let fixture = Fixture::new("cd-cancel-approval");
    let ext_dir = fixture.root.join("external-cancel");
    std::fs::create_dir_all(&ext_dir).expect("create external");

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let cd_ext = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![tool_calls(
            &[("c1-cancel", "change_directory", &cd_ext, 0)],
            None,
        )],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |state, streams, _, _| {
            streams.cancel(&key);
            crate::event::chat::approval::cancel(state, streams, &key);
        },
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows[0].status, "cancelled");

    // 2. 过期 generation：直接返回 Err(HostError::Cancelled)。
    let mut stale_key = key.clone();
    stale_key.generation += 99;
    let (tx, rx) = oneshot::channel();
    handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        AgentHostEvent::ChangeDirectory {
            key: stale_key.clone(),
            call_id: "c-stale".into(),
            current_cwd: fixture.workspace().to_path_buf(),
            directory: ".".into(),
            reason: None,
            trigger: ChangeDirectoryTrigger::ExplicitTool,
            reply: tx,
        },
    );
    assert!(matches!(
        rx.await.expect("reply"),
        Err(HostError::Cancelled)
    ));

    let (tx, rx) = oneshot::channel();
    handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        AgentHostEvent::FinishToolChangeDirectory {
            key: stale_key.clone(),
            call_id: "c-stale-fin".into(),
            current_cwd: fixture.workspace().to_path_buf(),
            resolved: Ok(ext_dir.clone()),
            reason: None,
            siblings: Vec::new(),
            trigger: ChangeDirectoryTrigger::ExplicitTool,
            reply: tx,
        },
    );
    assert!(matches!(
        rx.await.expect("reply"),
        Err(HostError::Cancelled)
    ));

    let (tx, rx) = oneshot::channel();
    handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        AgentHostEvent::CompleteApprovedChangeDirectory {
            key: stale_key,
            current_cwd: fixture.workspace().to_path_buf(),
            target: ext_dir.clone(),
            approved_by_user: true,
            trigger: ChangeDirectoryTrigger::ExplicitTool,
            reply: tx,
        },
    );
    assert!(matches!(
        rx.await.expect("reply"),
        Err(HostError::Cancelled)
    ));

    // 3. DB 不可用时 commit_tool_move 返回 Err(HostError::Failed) 且不污染窗格已批准目录。
    let (live_cancel_tx, _live_cancel_rx) = watch::channel(false);
    streams.cancels.insert(key.clone(), live_cancel_tx);
    let (tx, rx) = oneshot::channel();
    handle_agent_host_event(
        &mut state,
        &mut streams,
        &Persistence::without_database(),
        AgentHostEvent::CompleteApprovedChangeDirectory {
            key: key.clone(),
            current_cwd: fixture.workspace().to_path_buf(),
            target: ext_dir,
            approved_by_user: true,
            trigger: ChangeDirectoryTrigger::ExplicitTool,
            reply: tx,
        },
    );
    assert!(matches!(
        rx.await.expect("reply"),
        Err(HostError::Failed { .. })
    ));
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert!(pane.lx.cwd_switch.approved_external_dirs.is_empty());
    assert_eq!(pane.lx.cwd_switch.active_cwd, None);

    processes.shutdown().await;
}

struct ManualCdEnv<'a> {
    streams: &'a mut ChatStreams,
    sender: &'a mpsc::UnboundedSender<AppEvent>,
    receiver: &'a mut mpsc::UnboundedReceiver<AppEvent>,
    persistence: &'a Persistence,
}

impl ManualCdEnv<'_> {
    async fn submit(&mut self, state: &mut AppState, pane: PaneId, input: &str) -> bool {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.replace_input(input);
        }
        assert!(update::try_send(state, pane));
        pump_chat_streams(state, self.streams, self.sender, self.persistence);
        let AppEvent::AgentHost(host_event) =
            tokio::time::timeout(Duration::from_secs(5), self.receiver.recv())
                .await
                .expect("timeout")
                .expect("event")
        else {
            panic!("expected AgentHost event");
        };
        handle_agent_host_event(state, self.streams, self.persistence, host_event)
    }
}

#[tokio::test]
async fn manual_cd_flows_cover_session_draft_unchanged_error_and_stale() {
    let fixture = Fixture::new("manual-cd");
    let dir_a = fixture.root.join("repo-a");
    let dir_b = fixture.root.join("repo-b");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    let canonical_a = canonical_or_self(&dir_a);
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_ws = canonical_or_self(fixture.workspace());

    let (mut state, key, persistence, session_id) = streaming_state(&fixture);
    // 把会话置回 Idle，并拆分第二个同会话窗格测试多窗格广播。
    if let Some(pane) = state.pane_mut_anywhere(key.pane) {
        pane.lx.chat.request = RequestState::Idle;
    }
    let pane2 = state
        .active_tab_mut()
        .split_pane(key.pane, crate::app::state::Direction::Horizontal)
        .expect("split");
    if let Some(p2) = state.pane_mut_anywhere(pane2) {
        p2.view = PaneView::Lx;
        p2.lx.chat.session_id = Some(session_id.clone());
    }
    state.active_tab_mut().layout.focus_pane(key.pane);

    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender.clone());
    let mut env = ManualCdEnv {
        streams: &mut streams,
        sender: &sender,
        receiver: &mut receiver,
        persistence: &persistence,
    };

    // 1. 有效路径：用户手动 `/cd <dir_a>`，经 Effect -> spawn_blocking -> FinishManualCd 完成。
    let cd_a = format!("/cd {}", dir_a.display());
    assert!(env.submit(&mut state, key.pane, &cd_a).await);

    let p1 = state.pane_anywhere(key.pane).expect("p1");
    assert!(p1.lx.input.is_empty(), "成功切换后清空输入框");
    assert_eq!(p1.lx.cwd_switch.active_cwd, Some(canonical_a.clone()));
    assert_eq!(
        p1.lx.cwd_switch.approved_external_dirs,
        vec![canonical_a.clone()]
    );
    assert_eq!(
        p1.lx.toast.as_ref().map(|t| (t.kind, t.message.as_str())),
        Some((
            ToastKind::Default,
            text::cwd_switched_toast(&abbreviate_home(&canonical_a)).as_str()
        ))
    );
    let switches = persistence.cwd_switches(fixture.workspace(), &session_id);
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].source, CwdSwitchSource::User);
    assert!(
        switches[0]
            .injected_prompt
            .contains("Working directory switched")
    );
    assert_eq!(
        state
            .pane_anywhere(pane2)
            .expect("p2")
            .lx
            .cwd_switch
            .active_cwd,
        Some(canonical_a.clone())
    );

    // 2. 目标与当前目录相同：清空输入并弹 Warning Toast（不追加切换记录）。
    assert!(env.submit(&mut state, key.pane, "/cd .").await);
    let p1 = state.pane_anywhere(key.pane).expect("p1");
    assert!(p1.lx.input.is_empty());
    assert_eq!(
        p1.lx.toast.as_ref().map(|t| (t.kind, t.message.as_str())),
        Some((
            ToastKind::Warning,
            text::cwd_already_in_toast(&abbreviate_home(&canonical_a)).as_str()
        ))
    );
    assert_eq!(
        persistence
            .cwd_switches(fixture.workspace(), &session_id)
            .len(),
        1
    );

    // 3. 无效路径：保留用户输入方便修正，弹 Danger Toast。
    let bad_input = "/cd ./does-not-exist-anywhere";
    assert!(env.submit(&mut state, key.pane, bad_input).await);
    let p1 = state.pane_anywhere(key.pane).expect("p1");
    assert_eq!(p1.lx.input, bad_input, "失败必须保留输入方便用户修改");
    assert_eq!(
        p1.lx.toast.as_ref().map(|t| t.kind),
        Some(ToastKind::Danger)
    );

    // 4. 空参 `/cd ` 在已切离启动目录时重置回启动目录（active_cwd 归一为 None）。
    assert!(env.submit(&mut state, key.pane, "/cd ").await);
    let p1 = state.pane_anywhere(key.pane).expect("p1");
    assert_eq!(p1.lx.cwd_switch.active_cwd, None);
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        Some(canonical_ws)
    );

    // 5. 解析期间会话切换（session_id 变化）：迟到回执静默丢弃。
    assert!(!handle_agent_host_event(
        &mut state,
        env.streams,
        &persistence,
        AgentHostEvent::FinishManualCd {
            pane: key.pane,
            session_id: Some("old-session-id".into()),
            workspace: Some(fixture.workspace().to_path_buf()),
            startup_cwd: Some(fixture.workspace().to_path_buf()),
            current_cwd: fixture.workspace().to_path_buf(),
            raw_path: dir_b.display().to_string(),
            draft_revision: 0,
            resolved: Ok(canonical_b.clone()),
        }
    ));
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("p1")
            .lx
            .cwd_switch
            .active_cwd,
        None
    );

    // 6. 草稿态（session_id == None）切目录：仅更新内存与 mention_root，不写 DB。
    let mut draft_state = AppState::demo_lx();
    draft_state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    let draft_pane = draft_state.active_tab().layout.focus();
    let cd_b = format!("/cd {}", dir_b.display());
    assert!(env.submit(&mut draft_state, draft_pane, &cd_b).await);
    let dp = draft_state.pane_anywhere(draft_pane).expect("draft pane");
    assert!(dp.lx.input.is_empty());
    assert_eq!(dp.lx.cwd_switch.active_cwd, Some(canonical_b.clone()));
    assert_eq!(
        dp.lx.cwd_switch.approved_external_dirs,
        vec![canonical_b.clone()]
    );
    assert_eq!(
        update::lx_mention_root_for_pane(&draft_state, draft_pane),
        Some(canonical_b)
    );
}

#[tokio::test]
async fn btw_rejects_change_directory_host_request() {
    let fixture = Fixture::new("cd-btw-reject");
    let (mut state, mut key, persistence, _) = streaming_state(&fixture);
    key.session = "btw-child-1".into();
    let mut streams = ChatStreams::default();
    streams.btw.sessions.insert(key.session.clone());

    let (tx, rx) = oneshot::channel();
    assert!(handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        AgentHostEvent::ChangeDirectory {
            key,
            call_id: "c-btw".into(),
            current_cwd: fixture.workspace().to_path_buf(),
            directory: ".".into(),
            reason: None,
            trigger: ChangeDirectoryTrigger::ExplicitTool,
            reply: tx,
        }
    ));
    match rx.await.expect("reply").expect("outcome") {
        ChangeDirectoryHostOutcome::Rejected(failure) => {
            assert_eq!(failure.code, ToolErrorCode::PermissionDenied);
            assert!(failure.message.contains("btw"));
        }
        other => panic!("expected Rejected, got {other:?}"),
    }
}

#[tokio::test]
async fn manual_cd_draft_revision_mismatch_preserves_new_input_and_shell_mode() {
    let fixture = Fixture::new("manual-cd-rev");
    let dir_a = fixture.root.join("repo-a");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    let canonical_a = canonical_or_self(&dir_a);

    let (mut state, key, persistence, session_id) = streaming_state(&fixture);
    if let Some(pane) = state.pane_mut_anywhere(key.pane) {
        pane.lx.chat.request = RequestState::Idle;
    }
    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender.clone());

    // 1. 正常切换路径在途时用户切入 `!` shell 并输入新命令：必须保留 `!pwd` 不被清空。
    let cd_a = format!("/cd {}", dir_a.display());
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.replace_input(&cd_a);
    }
    assert!(update::try_send(&mut state, key.pane));
    pump_chat_streams(&mut state, &mut streams, &sender, &persistence);
    let AppEvent::AgentHost(host_event) =
        tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("timeout")
            .expect("event")
    else {
        panic!("expected AgentHost::FinishManualCd");
    };

    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.clear();
    }
    for ch in "!pwd".chars() {
        update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert!(handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        host_event
    ));
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert!(pane.lx.shell_mode(), "shell 模式必须保留");
    assert_eq!(pane.lx.input, "pwd", "新输入命令不得被迟到的 /cd 清空");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_a.clone()));
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        Some(canonical_a)
    );

    // 2. 目标与当前目录相同时若用户已改动草稿，同样保留新草稿。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.clear();
        target.lx.replace_input("/cd .");
    }
    assert!(update::try_send(&mut state, key.pane));
    pump_chat_streams(&mut state, &mut streams, &sender, &persistence);
    let AppEvent::AgentHost(same_event) =
        tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("timeout")
            .expect("event")
    else {
        panic!("expected AgentHost::FinishManualCd");
    };
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.replace_input("next question");
    }
    assert!(handle_agent_host_event(
        &mut state,
        &mut streams,
        &persistence,
        same_event
    ));
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.input, "next question");
    assert_eq!(
        pane.lx.toast.as_ref().map(|t| t.kind),
        Some(ToastKind::Warning)
    );
}

#[tokio::test]
async fn tool_change_directory_rejects_when_target_deleted_during_approval_wait() {
    let fixture = Fixture::new("cd-deleted-approval");
    let ext_dir = fixture.root.join("ephemeral-ext");
    std::fs::create_dir_all(&ext_dir).expect("create external");

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let observer = executor.clone();
    let cd_ext = serde_json::json!({
        "directory": ext_dir.to_string_lossy(),
        "reason": "inspect ephemeral dir"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("c1-gone", "change_directory", &cd_ext, 0)], None),
            final_response("directory vanished", None),
        ],
        StopReason::Complete,
    );

    let ext_for_delete = ext_dir.clone();
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        move |state, streams, sender, persistence| {
            std::fs::remove_dir_all(&ext_for_delete).expect("delete target during approval wait");
            crate::app::update::apply_lx_input(state, LxInput::Enter);
            persistence.pump(state);
            pump_chat_streams(state, streams, sender, persistence);
        },
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "failed");
    assert!(
        rows[0]
            .error_text
            .as_deref()
            .is_some_and(|text| text.contains("does not exist")),
        "unexpected error_text: {:?}",
        rows[0].error_text
    );
    assert!(
        rows[0]
            .result_json
            .as_deref()
            .is_some_and(|json| json.contains("not_found")),
        "unexpected result_json: {:?}",
        rows[0].result_json
    );
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        None
    );
    assert!(
        persistence
            .cwd_switches(fixture.workspace(), &session_id)
            .is_empty()
    );
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, None);
    assert!(pane.lx.cwd_switch.approved_external_dirs.is_empty());
    assert!(
        !observer
            .sandbox_plan()
            .expect("plan")
            .writable_roots
            .contains(&ext_dir)
    );

    processes.shutdown().await;
}

mod auto_before_write;
mod mention_decouple;
