//! Hybrid 外部 ACP Elicitation（Form + URL）、原生权限选项与 `wait` 超时冻结测试。

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};

use super::super::*;
use super::{HybridFixture, dispatch_test_event, run_op, setup_harness};
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{
    ApprovalAction, ExternalApprovalKind, ExternalUrlDecision, ExternalWaitingKind, TaskPage,
    TaskTab,
};
use crate::app::update;
use crate::chat::agent::WaitMode;
use crate::chat::hybrid::acp::elicitation::parse_elicitation_form;
use crate::chat::hybrid::acp::{AcpElicitationDecision, AcpElicitationMode, AcpElicitationRequest};
use crate::chat::hybrid::{
    AcpPermissionDecision, AcpPermissionOption, AcpPermissionRequest, ExternalAgentStatus,
    ExternalTranscriptItem, HybridOp, HybridOutcome,
};
use crate::config::sandbox::{EscalationPolicy, SandboxMode};
use crate::event::AppEvent;
use crate::event::chat::{ask, pump_chat_streams};

fn seed_running_handle(
    fixture: &HybridFixture,
    streams: &mut ChatStreams,
    pane: crate::tiling::PaneId,
    session_id: &str,
    agent_id: &str,
    title: &str,
    client: Arc<crate::chat::hybrid::AcpClient>,
) {
    let (done_tx, _) = watch::channel(false);
    let (paused_tx, _) = watch::channel(false);
    let (turn_flush_tx, _) = mpsc::unbounded_channel();
    streams.hybrid.runs.insert(
        agent_id.to_string(),
        ExternalRunHandle {
            parent_pane: pane,
            parent_session: session_id.to_string(),
            workspace: fixture.workspace().to_path_buf(),
            agent_id: agent_id.to_string(),
            provider: "opencode".into(),
            acp_session_id: format!("ses_{agent_id}"),
            title: title.to_string(),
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
            interaction_paused: paused_tx,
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
}

#[tokio::test]
async fn form_elicitation_end_to_end_answers_and_updates_waiting_state() {
    let fixture = HybridFixture::new("elicit-form-e2e");
    let (mut state, key, persistence, mut streams, tx, mut rx) = setup_harness(&fixture);
    let pane = key.pane;

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Form Worker".into(),
            task: "elicit_form".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn form worker");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if state
                .pane_anywhere(pane)
                .is_some_and(|p| p.lx.ask.is_some())
            {
                break;
            }
            if let Some(ev) = rx.recv().await {
                dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    })
    .await
    .expect("form ask arrived");

    let target = state.pane_anywhere(pane).expect("pane");
    let ask_panel = target.lx.ask.as_ref().expect("active ask");
    assert!(
        ask_panel
            .call_id
            .starts_with(elicitation::EXTERNAL_ASK_PREFIX)
    );
    assert_eq!(ask_panel.source.as_deref(), Some("opencode · Form Worker"));
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.waiting_interaction),
        Some(ExternalWaitingKind::Question)
    );
    assert_eq!(
        target
            .lx
            .external_agents
            .by_agent(&agent_id)
            .and_then(|r| r.waiting_interaction),
        Some(ExternalWaitingKind::Question)
    );

    // 主对话未运行时 sweep_orphans 绝不能误清存活的外部 ask。
    assert!(!ask::sweep_orphans(&mut state, &mut streams));
    assert!(state.pane_anywhere(pane).expect("pane").lx.ask.is_some());

    // 用户选择第一项 "Staging" 并回车提交 -> 触发 Effect::AnswerAsk -> 回传 accept + content。
    update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.pane_anywhere(pane).expect("pane").lx.ask.is_none());
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));

    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.waiting_interaction),
        None
    );

    let waited = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait ok");
    match waited {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(
                agents[0].report.as_deref(),
                Some("elicit_form=accept:{\"env\": \"staging\"}")
            );
            assert_eq!(agents[0].status, "idle");
        }
        other => panic!("unexpected {other:?}"),
    }

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn form_elicitation_cancel_and_agent_close_send_cancel_and_clear_ui() {
    let fixture = HybridFixture::new("elicit-form-cancel");
    let (mut state, key, persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );

    let agent_a = "ext-cancel-a".to_string();
    let agent_b = "ext-cancel-b".to_string();
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &agent_a,
        "Cancel A",
        Arc::clone(&client),
    );
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &agent_b,
        "Cancel B",
        Arc::clone(&client),
    );

    let make_form_req = |rpc_id: i64| {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "note": { "type": "string", "title": "Note" }
            }
        });
        let form = parse_elicitation_form("Provide note", &schema).expect("form");
        AcpElicitationRequest {
            rpc_id: serde_json::json!(rpc_id),
            session_id: Some("ses".into()),
            tool_call_id: None,
            mode: AcpElicitationMode::Form {
                message: "Provide note".into(),
                requested_schema: schema,
                form,
            },
        }
    };

    let (reply_a_tx, reply_a_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_a,
        make_form_req(1),
        reply_a_tx,
    ));
    let (reply_b_tx, reply_b_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_b,
        make_form_req(2),
        reply_b_tx,
    ));

    let p = state.pane_anywhere(pane).expect("pane");
    assert_eq!(p.lx.ask_total_count(), 2);
    let active_key = p.lx.ask.as_ref().expect("active").key.clone();
    assert!(elicitation::try_cancel_external_ask_by_key(
        &mut state,
        &mut streams,
        &active_key,
    ));
    assert_eq!(
        reply_a_rx.await.expect("cancel a"),
        AcpElicitationDecision::Cancel
    );
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_a)
            .and_then(|h| h.waiting_interaction),
        None
    );

    // 排队中的 agent_b 提升为活动 ask。
    let p2 = state.pane_anywhere(pane).expect("pane");
    assert_eq!(p2.lx.ask_total_count(), 1);
    assert_eq!(
        p2.lx.ask.as_ref().and_then(|a| a.source.as_deref()),
        Some("opencode · Cancel B")
    );

    // 关闭 agent_b 应立即发送 Cancel 并摘除活动 ask，绝不留孤儿面板。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut mpsc::unbounded_channel().1,
        HybridOp::Close {
            target: agent_b.clone(),
        },
    )
    .await
    .expect("close b");
    assert_eq!(
        reply_b_rx.await.expect("cancel b"),
        AcpElicitationDecision::Cancel
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.ask.is_none());

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn url_elicitation_accept_decline_cancel_and_completed_notice() {
    let fixture = HybridFixture::new("elicit-url");
    let (mut state, key, persistence, mut streams, tx, mut rx) = setup_harness(&fixture);
    let pane = key.pane;

    // 1. 端到端 Accept：触发 Effect::OpenBrowser + 回传 accept + ElicitationCompleted 记入 transcript。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "URL Worker".into(),
            task: "elicit_url".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn url worker");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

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
    .expect("url approval arrived");

    let front = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .clone();
    assert!(front.call_id.starts_with(elicitation::EXTERNAL_URL_PREFIX));
    assert_eq!(
        front.request.source.as_deref(),
        Some("opencode · URL Worker")
    );
    assert!(matches!(
        front.external,
        Some(ExternalApprovalKind::Url { ref host, .. }) if host == "auth.example.com"
    ));

    // 默认选中第一项 "Open in browser"，按 Enter 触发 AnswerExternalUrl(Accept)。
    update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenBrowser { url } if url == "https://auth.example.com/authorize?code=123"
    )));
    state
        .effects
        .retain(|e| !matches!(e, Effect::OpenBrowser { .. }));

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
    .expect("wait url");
    match waited {
        HybridOutcome::Waited { agents, .. } => {
            assert_eq!(agents[0].report.as_deref(), Some("elicit_url=accept"));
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
            .any(|item| matches!(
                item,
                ExternalTranscriptItem::Notice { text } if text.contains("oauth-login-1")
            ))
    );

    // 2. Decline 与 Cancel 分支验证。
    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );
    let url_agent = "ext-url-states".to_string();
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &url_agent,
        "URL States",
        client,
    );

    let make_url_req = |rpc_id: i64| AcpElicitationRequest {
        rpc_id: serde_json::json!(rpc_id),
        session_id: Some("ses".into()),
        tool_call_id: None,
        mode: AcpElicitationMode::Url {
            elicitation_id: format!("el_{rpc_id}"),
            url: "https://example.org/auth".into(),
            host: "example.org".into(),
            message: "Confirm login".into(),
        },
    };

    let (dec_tx, dec_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &url_agent,
        make_url_req(1),
        dec_tx,
    ));
    let cid1 = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .call_id
        .clone();
    assert!(elicitation::try_answer_external_url(
        &mut state,
        &mut streams,
        pane,
        &cid1,
        ExternalUrlDecision::Decline,
    ));
    assert_eq!(
        dec_rx.await.expect("decline"),
        AcpElicitationDecision::Decline
    );

    let (can_tx, can_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &url_agent,
        make_url_req(2),
        can_tx,
    ));
    let cid2 = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .call_id
        .clone();
    assert!(elicitation::try_answer_external_url(
        &mut state,
        &mut streams,
        pane,
        &cid2,
        ExternalUrlDecision::Cancel,
    ));
    assert_eq!(
        can_rx.await.expect("cancel"),
        AcpElicitationDecision::Cancel
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn background_non_external_task_tab_shows_pane_local_toast() {
    let fixture = HybridFixture::new("elicit-bg-toast");
    let (mut state, key, _persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;
    state.sandbox.escalation = EscalationPolicy::Ask;
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::WorkspaceWrite);

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );
    let agent_id = "ext-bg-toast".to_string();
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &agent_id,
        "BG Worker",
        client,
    );

    // 停留在 Processes 标签页 -> 权限与提问到达时均应弹窗格内英文 toast。
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(TaskPage {
        tab: TaskTab::Processes,
        ..Default::default()
    });

    let (perm_tx, _perm_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpPermissionRequest {
            rpc_id: serde_json::json!(10),
            session_id: "ses".into(),
            tool_call_id: None,
            tool_title: "Run cargo test".into(),
            tool_kind: Some("execute".into()),
            description: Some("Run tests".into()),
            command_preview: Some("cargo test".into()),
            diff_preview: None,
            raw_input: None,
            options: vec![AcpPermissionOption {
                option_id: "allow_once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            }],
        },
        perm_tx,
    ));
    let toast_msg = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("toast")
        .message
        .clone();
    assert_eq!(
        toast_msg,
        crate::ui::text::lx_external_needs_approval("opencode · BG Worker")
    );

    // 清空 toast 后发 Form 提问，同样触发 needs_answer toast。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    let schema =
        serde_json::json!({ "type": "object", "properties": { "q": { "type": "string" } } });
    let form = parse_elicitation_form("Question", &schema).expect("form");
    let (ask_tx, _ask_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpElicitationRequest {
            rpc_id: serde_json::json!(11),
            session_id: Some("ses".into()),
            tool_call_id: None,
            mode: AcpElicitationMode::Form {
                message: "Question".into(),
                requested_schema: schema,
                form,
            },
        },
        ask_tx,
    ));
    let toast_msg2 = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("toast2")
        .message
        .clone();
    assert_eq!(
        toast_msg2,
        crate::ui::text::lx_external_needs_answer("opencode · BG Worker")
    );

    // 切换到 External 标签页后不再弹后台 toast。
    let p = state.pane_mut_anywhere(pane).expect("pane");
    p.lx.toast = None;
    p.lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..Default::default()
    });
    let (ask_tx2, _ask_rx2) = oneshot::channel();
    let schema2 =
        serde_json::json!({ "type": "object", "properties": { "q": { "type": "string" } } });
    let form2 = parse_elicitation_form("Question 2", &schema2).expect("form2");
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpElicitationRequest {
            rpc_id: serde_json::json!(12),
            session_id: Some("ses".into()),
            tool_call_id: None,
            mode: AcpElicitationMode::Form {
                message: "Question 2".into(),
                requested_schema: schema2,
                form: form2,
            },
        },
        ask_tx2,
    ));
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn native_permission_options_preserve_option_id_and_allow_all_skips_url() {
    let fixture = HybridFixture::new("native-perm-opts");
    let (mut state, key, persistence, mut streams, tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;
    state.sandbox.escalation = EscalationPolicy::Ask;
    state.pane_mut_anywhere(pane).expect("pane").lx.sandbox_mode =
        Some(SandboxMode::WorkspaceWrite);

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );
    let agent_id = "ext-native-perm".to_string();
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &agent_id,
        "Native Perm",
        client,
    );

    // 1. 原生 option_id（如 "custom_always_42"）原样回传，且 allow_always 写入 session_allowed_kinds。
    let (p1_tx, p1_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpPermissionRequest {
            rpc_id: serde_json::json!(101),
            session_id: "ses".into(),
            tool_call_id: None,
            tool_title: "Write foo.rs".into(),
            tool_kind: Some("edit".into()),
            description: Some("Apply patch".into()),
            command_preview: None,
            diff_preview: Some("+line".into()),
            raw_input: None,
            options: vec![
                AcpPermissionOption {
                    option_id: "custom_once_1".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                },
                AcpPermissionOption {
                    option_id: "custom_always_42".into(),
                    name: "Always allow edit".into(),
                    kind: "allow_always".into(),
                },
                AcpPermissionOption {
                    option_id: "custom_reject".into(),
                    name: "Deny".into(),
                    kind: "reject_once".into(),
                },
            ],
        },
        p1_tx,
    ));

    let front = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front");
    assert_eq!(
        front.request.source.as_deref(),
        Some("opencode · Native Perm")
    );
    let opts = front.options();
    assert_eq!(opts.len(), 4);
    assert_eq!(
        opts[1].action,
        ApprovalAction::ExternalOption {
            option_id: "custom_always_42".into(),
            kind: "allow_always".into(),
        }
    );
    assert_eq!(opts[2].action, ApprovalAction::AllowAllForSession);

    // 选中第二项 (allow_always) 并确认。
    update::apply_lx_input(&mut state, LxInput::Down);
    update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));
    assert_eq!(
        p1_rx.await.expect("p1"),
        AcpPermissionDecision::Selected("custom_always_42".into())
    );
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("handle")
            .session_allowed_kinds
            .contains("edit")
    );

    // 2. 队列同时存在 extperm: 与 exturl: 时，开启 sandbox_allow_all 后放行首条 extperm:
    //    只会连带放行剩余 extperm:，绝不触碰 exturl:（保留在队列与 url_elicitations 中）！
    let (p2_tx, p2_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpPermissionRequest {
            rpc_id: serde_json::json!(102),
            session_id: "ses".into(),
            tool_call_id: None,
            tool_title: "Run shell 1".into(),
            tool_kind: Some("execute".into()),
            description: None,
            command_preview: Some("ls".into()),
            diff_preview: None,
            raw_input: None,
            options: vec![
                AcpPermissionOption {
                    option_id: "exec_once_1".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                },
                AcpPermissionOption {
                    option_id: "exec_deny_1".into(),
                    name: "Deny".into(),
                    kind: "reject_once".into(),
                },
            ],
        },
        p2_tx,
    ));
    let (url_tx, mut url_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpElicitationRequest {
            rpc_id: serde_json::json!(103),
            session_id: Some("ses".into()),
            tool_call_id: None,
            mode: AcpElicitationMode::Url {
                elicitation_id: "u103".into(),
                url: "https://example.com/oauth".into(),
                host: "example.com".into(),
                message: "Open link".into(),
            },
        },
        url_tx,
    ));
    let (p3_tx, p3_rx) = oneshot::channel();
    assert!(permission::handle_permission_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpPermissionRequest {
            rpc_id: serde_json::json!(104),
            session_id: "ses".into(),
            tool_call_id: None,
            tool_title: "Run shell 2".into(),
            tool_kind: Some("execute".into()),
            description: None,
            command_preview: Some("pwd".into()),
            diff_preview: None,
            raw_input: None,
            options: vec![
                AcpPermissionOption {
                    option_id: "exec_once_2".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                },
                AcpPermissionOption {
                    option_id: "exec_deny_2".into(),
                    name: "Deny".into(),
                    kind: "reject_once".into(),
                },
            ],
        },
        p3_tx,
    ));

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .sandbox_allow_all = true;
    let first_call_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .front()
        .expect("front")
        .call_id
        .clone();
    state.effects.push(Effect::AnswerExternalApproval {
        key: RequestKey {
            pane,
            session: format!("ext:{agent_id}"),
            generation: 0,
        },
        call_id: first_call_id,
        option_id: "exec_once_1".into(),
        kind: "allow_once".into(),
    });
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &tx,
        &persistence
    ));
    assert_eq!(
        p2_rx.await.expect("p2"),
        AcpPermissionDecision::Selected("exec_once_1".into())
    );
    assert_eq!(
        p3_rx.await.expect("p3"),
        AcpPermissionDecision::Selected("exec_once_2".into())
    );
    // URL 确认绝不能被 AllowAllForSession 放行，必须仍停留在队列与 url_elicitations 中！
    assert!(url_rx.try_recv().is_err());
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .front()
            .expect("url front")
            .call_id
            .starts_with(elicitation::EXTERNAL_URL_PREFIX)
    );
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.waiting_interaction),
        Some(ExternalWaitingKind::Question)
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn wait_timeout_pauses_while_waiting_interaction_and_resumes_after_resolution() {
    let fixture = HybridFixture::new("wait-pause");
    let (mut state, key, persistence, mut streams, tx, mut rx) = setup_harness(&fixture);
    let pane = key.pane;

    // 使用真实子进程启动 `elicit_form`，在提问挂起期间用短超时（120ms）调用 wait，
    // 暂停超过 180ms 后作答，确认 wait 冻结倒计时且最终 timed_out == false！
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Pause Worker".into(),
            task: "elicit_form".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn pause worker");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if state
                .pane_anywhere(pane)
                .is_some_and(|p| p.lx.ask.is_some())
            {
                break;
            }
            if let Some(ev) = rx.recv().await {
                dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    })
    .await
    .expect("form ask arrived");

    let (wait_reply_tx, mut wait_reply_rx) = oneshot::channel();
    handle_hybrid_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        "call-wait-pause",
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 120,
        },
        wait_reply_tx,
    );

    // 超过 120ms 的等待时间（200ms），期间一直处于 waiting_interaction 暂停态，wait 不应超时！
    let pause_deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        if let Ok(res) = wait_reply_rx.try_recv() {
            panic!("wait should stay paused during interaction, got {res:?}");
        }
        tokio::select! {
            _ = tokio::time::sleep_until(pause_deadline) => break,
            Some(ev) = rx.recv() => {
                dispatch_test_event(&mut state, &mut streams, &persistence, ev);
            }
        }
    }
    assert!(wait_reply_rx.try_recv().is_err());

    // 现在作答并推进事件，wait 恢复后应在任务结束时返回 timed_out == false！
    let mut answers = BTreeMap::new();
    answers.insert("env".to_string(), vec!["Production".to_string()]);
    let call_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_ref()
        .expect("ask")
        .call_id
        .clone();
    assert!(elicitation::try_answer_external_ask(
        &mut state,
        &mut streams,
        pane,
        &call_id,
        &answers,
    ));
    let _ = pump_chat_streams(&mut state, &mut streams, &tx, &persistence);

    let waited = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(res) = wait_reply_rx.try_recv() {
                return res;
            }
            tokio::select! {
                res = &mut wait_reply_rx => return res.expect("wait reply closed"),
                Some(ev) = rx.recv() => {
                    dispatch_test_event(&mut state, &mut streams, &persistence, ev);
                }
            }
        }
    })
    .await
    .expect("wait finished")
    .expect("wait ok");

    match waited {
        HybridOutcome::Waited {
            timed_out, agents, ..
        } => {
            assert!(!timed_out);
            assert_eq!(agents.len(), 1);
            assert_eq!(
                agents[0].report.as_deref(),
                Some("elicit_form=accept:{\"env\": \"prod\"}")
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    let _ = AppEvent::HybridAcp;
    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn elicitation_asked_when_not_running_cancels_without_card_or_toast() {
    let fixture = HybridFixture::new("elicit-stale-non-running");
    let (mut state, key, _persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(TaskPage {
        tab: TaskTab::Processes,
        ..Default::default()
    });

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );

    for (idx, status) in [ExternalAgentStatus::Idle, ExternalAgentStatus::Interrupted]
        .into_iter()
        .enumerate()
    {
        let agent_id = format!("ext-stale-elicit-{idx}");
        seed_running_handle(
            &fixture,
            &mut streams,
            pane,
            &key.session,
            &agent_id,
            "Stale Elicit",
            Arc::clone(&client),
        );
        streams
            .hybrid
            .runs
            .get_mut(&agent_id)
            .expect("handle")
            .status = status;

        let schema =
            serde_json::json!({ "type": "object", "properties": { "q": { "type": "string" } } });
        let form = parse_elicitation_form("Question", &schema).expect("form");
        let (reply_tx, reply_rx) = oneshot::channel();
        let changed = elicitation::handle_elicitation_asked(
            &mut state,
            &mut streams,
            pane,
            &agent_id,
            AcpElicitationRequest {
                rpc_id: serde_json::json!(idx + 1),
                session_id: Some("ses".into()),
                tool_call_id: None,
                mode: AcpElicitationMode::Form {
                    message: "Question".into(),
                    requested_schema: schema,
                    form,
                },
            },
            reply_tx,
        );
        assert!(!changed);
        assert_eq!(
            reply_rx.await.expect("stale reply"),
            AcpElicitationDecision::Cancel
        );
        let p = state.pane_anywhere(pane).expect("pane");
        assert!(p.lx.ask.is_none());
        assert!(p.lx.approvals.is_empty());
        assert!(p.lx.toast.is_none());
        assert!(streams.hybrid.elicitations.is_empty());
    }

    shutdown_all_for_exit(&mut streams, None).await;
}

#[tokio::test]
async fn elicitation_completed_clears_stale_pending_url_card_and_waiting_state() {
    let fixture = HybridFixture::new("elicit-complete-cleanup");
    let (mut state, key, _persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let pane = key.pane;

    let (acp_tx, _acp_rx) = mpsc::unbounded_channel();
    let script_str = fixture.script_path.to_string_lossy().into_owned();
    let client = Arc::new(
        crate::chat::hybrid::AcpClient::spawn(&script_str, &["acp"], fixture.workspace(), acp_tx)
            .await
            .expect("spawn client"),
    );

    let agent_id = "ext-url-complete".to_string();
    seed_running_handle(
        &fixture,
        &mut streams,
        pane,
        &key.session,
        &agent_id,
        "URL Complete",
        client,
    );

    let (reply_tx, reply_rx) = oneshot::channel();
    assert!(elicitation::handle_elicitation_asked(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        AcpElicitationRequest {
            rpc_id: serde_json::json!(77),
            session_id: Some("ses".into()),
            tool_call_id: None,
            mode: AcpElicitationMode::Url {
                elicitation_id: "oauth_complete_1".into(),
                url: "https://example.com/login".into(),
                host: "example.com".into(),
                message: "Sign in".into(),
            },
        },
        reply_tx,
    ));

    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1
    );
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.waiting_interaction),
        Some(ExternalWaitingKind::Question)
    );

    assert!(elicitation::handle_elicitation_completed(
        &mut state,
        &mut streams,
        pane,
        &agent_id,
        "oauth_complete_1",
    ));

    assert_eq!(
        reply_rx.await.expect("cancelled stale url"),
        AcpElicitationDecision::Cancel
    );
    assert!(streams.hybrid.url_elicitations.is_empty());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
    assert_eq!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .and_then(|h| h.waiting_interaction),
        None
    );

    shutdown_all_for_exit(&mut streams, None).await;
}
