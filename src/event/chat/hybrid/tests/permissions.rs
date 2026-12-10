//! Hybrid 外部 Agent 权限审批桥接测试：三档沙箱策略、队列排队与 `AllowAllForSession` 排空。

use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};

use super::super::*;
use super::{HybridFixture, dispatch_test_event, run_op, setup_harness};
use crate::app::actions::LxInput;
use crate::app::update;
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    AcpPermissionDecision, AcpPermissionOption, AcpPermissionRequest, ERR_NOT_ACTIVE,
    ExternalAgentStatus, ExternalTranscriptItem, HybridOp, HybridOutcome,
};
use crate::chat::sandbox::SandboxApprovalDecision;
use crate::config::sandbox::{EscalationPolicy, SandboxMode};
use crate::event::chat::{approval, pump_chat_streams};

#[tokio::test]
async fn permission_bridge_handles_danger_readonly_and_workspace_write_approvals() {
    let fixture = HybridFixture::new("permissions");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);
    let pane = key.pane;

    // 1. DangerFullAccess 自动批准
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::DangerFullAccess);
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Danger perm".into(),
            task: "perm_write".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn danger");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };
    let waited = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait danger");
    match waited {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("perm_write=selected:allow_always")
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );

    // 2. ReadOnly 自动拒绝 edit 并自动放行 read
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode = Some(SandboxMode::ReadOnly);
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "perm_write".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send readonly write");
    let waited_ro_write = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait readonly write");
    match waited_ro_write {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("perm_write=selected:reject_once")
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .transcript
            .iter()
            .any(|item| matches!(item, ExternalTranscriptItem::Notice { text } if text.contains("ReadOnly")))
    );

    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "perm_read".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send readonly read");
    let waited_ro_read = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait readonly read");
    match waited_ro_read {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("perm_read=selected:allow_once")
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    // 3. WorkspaceWrite + Ask：推入 pane.lx.approvals 并经 approval::answer 回传给 ACP
    state.sandbox.escalation = EscalationPolicy::Ask;
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::WorkspaceWrite);
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id.clone(),
            message: "perm_two_writes".into(),
            interrupt: false,
        },
    )
    .await
    .expect("send workspace write");

    // 等待第一条审批入队。
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if !state
                .pane_anywhere(pane)
                .expect("pane")
                .lx
                .approvals
                .is_empty()
            {
                break;
            }
            if let Some(ev) = rx.recv().await {
                dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    })
    .await
    .expect("first approval arrived");

    let front = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .clone();
    assert!(front.call_id.starts_with("extperm:"));
    assert_eq!(
        front.request.source.as_deref(),
        Some("opencode · Danger perm")
    );
    assert!(
        !front
            .request
            .source
            .as_deref()
            .unwrap_or("")
            .contains(&agent_id)
    );
    // 用户在 UI 选中原生 `allow_always` 选项（第 2 项：Down + Enter）→ 第二条同类 `edit` 请求应自动放行！
    update::apply_lx_input(&mut state, LxInput::Down);
    update::apply_lx_input(&mut state, LxInput::Enter);
    pump_chat_streams(&mut state, &mut streams, &_tx, &persistence);

    let waited_ww = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait workspace write");
    match waited_ww {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("perm1=selected:allow_always;perm2=selected:allow_always")
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    // 确认关闭后 send 返回 ERR_NOT_ACTIVE。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Close {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("close");
    let inactive_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Send {
            target: agent_id,
            message: "normal".into(),
            interrupt: false,
        },
    )
    .await
    .expect_err("inactive send");
    assert_eq!(
        inactive_err,
        HostError::Failed {
            code: ERR_NOT_ACTIVE.to_string()
        }
    );

    let _ = approval::sweep_orphans(&mut state, &mut streams);
    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn permission_allow_all_and_denied_drain_and_relay_to_acp() {
    let fixture = HybridFixture::new("perm-allow-all");
    let (mut state, key, persistence, mut streams, tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;
    state.sandbox.escalation = EscalationPolicy::Ask;
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::WorkspaceWrite);

    // 注入一个存活 Running 句柄，用于校验权限队列与 AllowAllForSession / Denied。
    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = std::sync::Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );
    let (done_tx, _) = watch::channel(false);
    let (turn_flush_tx, _) = mpsc::unbounded_channel();
    let agent_id = "ext-perm-drain".to_string();
    streams.hybrid.runs.insert(
        agent_id.clone(),
        ExternalRunHandle {
            parent_pane: pane,
            parent_session: key.session.clone(),
            workspace: fixture.workspace().to_path_buf(),
            agent_id: agent_id.clone(),
            provider: "opencode".into(),
            acp_session_id: "ses_drain".into(),
            title: "Drain test".into(),
            cwd: fixture.workspace().to_string_lossy().into_owned(),
            model: None,
            status: ExternalAgentStatus::Running,
            started_at_ms: 100,
            completed_at_ms: None,
            turn_id: 1,
            client,
            turn_flush_tx,
            done: done_tx,
            transcript: Vec::new(),
            current_turn_text: String::new(),
            live_activity: None,
            last_report: None,
            error_message: None,
            available_models: Vec::new(),
            retry_count: 0,
            session_allowed_kinds: std::collections::HashSet::new(),
            interrupted_by_user: false,
            waiting_interaction: None,
            interaction_paused: watch::channel(false).0,
            idle_since: None,
            idle_seq: 0,
            pool_cwd: fixture.workspace().to_path_buf(),
            last_active_at_ms: 100,
            wait_result_delivered: false,
            queued_messages: std::collections::VecDeque::new(),
            pending_steers: std::collections::VecDeque::new(),
            active_tool_calls: std::collections::HashSet::new(),
            pending_cancel_replacement: None,
        },
    );

    let make_req = |rpc_id: i64, kind: &str| AcpPermissionRequest {
        rpc_id: serde_json::json!(rpc_id),
        session_id: "ses_drain".into(),
        tool_call_id: Some(format!("tc_{rpc_id}")),
        tool_title: format!("Tool {rpc_id}"),
        tool_kind: Some(kind.into()),
        description: None,
        command_preview: Some(format!("cmd-{rpc_id}")),
        diff_preview: None,
        raw_input: None,
        options: vec![
            AcpPermissionOption {
                option_id: "allow_once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            },
            AcpPermissionOption {
                option_id: "allow_always".into(),
                name: "Allow always".into(),
                kind: "allow_always".into(),
            },
            AcpPermissionOption {
                option_id: "reject_once".into(),
                name: "Reject once".into(),
                kind: "reject_once".into(),
            },
        ],
    };

    // 1. Denied 应返回 reject_once
    let (r_deny_tx, r_deny_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        make_req(1, "execute"),
        r_deny_tx,
    ));
    let deny_call_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .call_id
        .clone();
    assert!(approval::answer(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &deny_call_id,
        SandboxApprovalDecision::Denied,
    ));
    assert_eq!(
        r_deny_rx.await.expect("deny reply"),
        AcpPermissionDecision::Selected("reject_once".into())
    );

    // 2. 连续入队两条不同 kind 的审批，按 Shift+A (AllowAllForSession) 应全部放行并清空队列！
    let (r1_tx, r1_rx) = oneshot::channel();
    let (r2_tx, r2_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        make_req(2, "edit"),
        r1_tx,
    ));
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        make_req(3, "execute"),
        r2_tx,
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        2
    );

    update::apply_lx_input(&mut state, LxInput::Char('A'));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .sandbox_allow_all
    );
    pump_chat_streams(&mut state, &mut streams, &tx, &persistence);

    assert_eq!(
        r1_rx.await.expect("r1"),
        AcpPermissionDecision::Selected("allow_once".into())
    );
    assert_eq!(
        r2_rx.await.expect("r2"),
        AcpPermissionDecision::Selected("allow_once".into())
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
    assert!(streams.hybrid.approvals.is_empty());

    // 3. 验证 tool_calls::detail_of 对 ToolExecutionResult::Hybrid 生成 HybridToolDetailView。
    let outcome = HybridOutcome::Spawned {
        agent_id: agent_id.clone(),
        provider: "opencode".into(),
        title: "Check".into(),
        acp_session_id: "ses_drain".into(),
        cwd: "/ws".into(),
        model: None,
    };
    let detail = crate::event::chat::tool_calls::detail_of(
        &crate::chat::agent_loop::ToolOutcome::Executed(
            crate::chat::tools::ToolExecutionResult::Hybrid(Box::new(outcome)),
        ),
        None,
        Some(r#"{"action":"spawn","agent":"opencode","title":"Check","task":"run"}"#),
    );
    assert!(matches!(
        detail,
        Some(crate::app::state::ToolDetailView::Hybrid(ref v)) if v.action == "spawn" && v.provider.as_deref() == Some("opencode")
    ));

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn permission_asked_when_not_running_cancels_without_card_or_toast() {
    let fixture = HybridFixture::new("perm-stale-non-running");
    let (mut state, key, _persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;
    state.sandbox.escalation = EscalationPolicy::Ask;
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::WorkspaceWrite);
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(crate::app::state::TaskPage {
        tab: crate::app::state::TaskTab::Processes,
        ..Default::default()
    });

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = std::sync::Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );

    for (idx, status) in [ExternalAgentStatus::Idle, ExternalAgentStatus::Interrupted]
        .into_iter()
        .enumerate()
    {
        let agent_id = format!("ext-stale-perm-{idx}");
        let (done_tx, _) = watch::channel(true);
        let (turn_flush_tx, _) = mpsc::unbounded_channel();
        streams.hybrid.runs.insert(
            agent_id.clone(),
            ExternalRunHandle {
                parent_pane: pane,
                parent_session: key.session.clone(),
                workspace: fixture.workspace().to_path_buf(),
                agent_id: agent_id.clone(),
                provider: "opencode".into(),
                acp_session_id: format!("ses_stale_{idx}"),
                title: "Stale Perm".into(),
                cwd: fixture.workspace().to_string_lossy().into_owned(),
                model: None,
                status,
                started_at_ms: 100,
                completed_at_ms: None,
                turn_id: 1,
                client: std::sync::Arc::clone(&client),
                turn_flush_tx,
                done: done_tx,
                transcript: Vec::new(),
                current_turn_text: String::new(),
                live_activity: None,
                last_report: None,
                error_message: None,
                available_models: Vec::new(),
                retry_count: 0,
                session_allowed_kinds: std::collections::HashSet::new(),
                interrupted_by_user: false,
                waiting_interaction: None,
                interaction_paused: watch::channel(false).0,
                idle_since: None,
                idle_seq: 0,
                pool_cwd: fixture.workspace().to_path_buf(),
                last_active_at_ms: 100,
                wait_result_delivered: false,
                queued_messages: std::collections::VecDeque::new(),
                pending_steers: std::collections::VecDeque::new(),
                active_tool_calls: std::collections::HashSet::new(),
                pending_cancel_replacement: None,
            },
        );

        let (reply_tx, reply_rx) = oneshot::channel();
        let changed = permission::handle_permission_asked(
            &mut state,
            &mut streams,
            pane,
            &agent_id,
            AcpPermissionRequest {
                rpc_id: serde_json::json!(idx + 1),
                session_id: format!("ses_stale_{idx}"),
                tool_call_id: None,
                tool_title: "Edit file".into(),
                tool_kind: Some("edit".into()),
                description: None,
                command_preview: None,
                diff_preview: None,
                raw_input: None,
                options: vec![AcpPermissionOption {
                    option_id: "allow_once".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }],
            },
            reply_tx,
        );
        assert!(!changed);
        assert_eq!(
            reply_rx.await.expect("stale reply"),
            AcpPermissionDecision::Cancelled
        );
        let p = state.pane_anywhere(pane).expect("pane");
        assert!(p.lx.approvals.is_empty());
        assert!(p.lx.toast.is_none());
        assert!(streams.hybrid.approvals.is_empty());
        assert_eq!(
            streams
                .hybrid
                .runs
                .get(&agent_id)
                .and_then(|h| h.waiting_interaction),
            None
        );
    }

    shutdown_all_for_exit(&mut streams, None).await;
}
