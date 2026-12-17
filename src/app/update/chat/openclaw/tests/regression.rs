//! OpenClaw / Automation 评审修复回归测试（P0-1 / P1-5 / P1-6 / P1-7 / P2-6 / P2-7 / P2-8 / P2-9）。

use std::time::Instant;

use crate::app::actions::{LxInput, OverlayKey};
use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::{
    AppState, Direction, HistoryEntry, HistoryPanel, LxEntry, OpenClawTaskScope, PaneView,
    QueuedOpenClawMessage, RequestKey, RequestState, RewindAction, SlashCommand, SlashPanel,
    format_openclaw_session_id,
};
use crate::app::update::{
    apply_lx_input, apply_resume_session_edit_key, apply_slash_command, handle_openclaw_event,
    on_session_removed, open_resume_session_edit, resume_session, set_lx_entry, set_openclaw_agent,
};
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::{
    ChatTerminalOutcome, OpenClawApprovalRequest, OpenClawConnStatus, OpenClawDisconnectReason,
    OpenClawEvent, OpenClawHistoryMessage, OpenClawHistoryPage, OpenClawRpcResult,
    OpenClawSessionRow, OpenClawTaskRow,
};
use crate::ui::text;

use super::super::stop_openclaw_run;
use super::super::tests::{automation_state, local_event};

fn make_hist_msg(
    id: &str,
    entry_id: Option<&str>,
    role: &str,
    text: &str,
) -> OpenClawHistoryMessage {
    OpenClawHistoryMessage {
        id: id.into(),
        entry_id: entry_id.map(str::to_string),
        seq: Some(1),
        role: role.into(),
        timestamp_ms: Some(100),
        kind: role.into(),
        text: text.into(),
        thinking: None,
        tools: Vec::new(),
        attachments: Vec::new(),
        is_compaction: false,
        is_reset: false,
        model: None,
        provider: None,
        usage: None,
        duration_ms: None,
        agent_id: None,
    }
}

fn empty_page(session_key: &str) -> OpenClawHistoryPage {
    OpenClawHistoryPage {
        session_key: session_key.into(),
        messages: Vec::new(),
        in_flight_run: None,
        model: None,
        context_tokens: None,
        context_window: None,
        has_more: false,
    }
}

#[test]
fn p0_1_leaving_or_resetting_streaming_automation_session_resets_to_idle() {
    // 1. /new 时从 Streaming 归位 Idle
    let (mut state, pane) = automation_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(format_openclaw_session_id(
            LOCAL_GATEWAY_ID,
            "agent:main:s1",
        ));
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: format_openclaw_session_id(LOCAL_GATEWAY_ID, "agent:main:s1"),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
        target.lx.chat.status.streaming = true;
        target.lx.openclaw.active_run_id = Some("run-1".into());
    }
    assert!(apply_slash_command(&mut state, pane, SlashCommand::New));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.request, RequestState::Idle);
    assert!(!target.lx.chat.status.streaming);
    assert!(target.lx.openclaw.active_run_id.is_none());

    // 2. /agent 切换时从 Streaming 归位 Idle
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(format_openclaw_session_id(
            LOCAL_GATEWAY_ID,
            "agent:main:s2",
        ));
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: format_openclaw_session_id(LOCAL_GATEWAY_ID, "agent:main:s2"),
                generation: 2,
            },
            assistant_id: "a2".into(),
        };
        target.lx.chat.status.streaming = true;
        target.lx.openclaw.active_run_id = Some("run-2".into());
    }
    set_openclaw_agent(&mut state, pane, "lily".into());
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.request, RequestState::Idle);
    assert!(!target.lx.chat.status.streaming);
    assert!(target.lx.openclaw.active_run_id.is_none());

    // 3. 切到 Native 入口时同样归位 Idle
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(format_openclaw_session_id(
            LOCAL_GATEWAY_ID,
            "agent:lily:s3",
        ));
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: format_openclaw_session_id(LOCAL_GATEWAY_ID, "agent:lily:s3"),
                generation: 3,
            },
            assistant_id: "a3".into(),
        };
        target.lx.chat.status.streaming = true;
        target.lx.openclaw.active_run_id = Some("run-3".into());
    }
    set_lx_entry(&mut state, pane, LxEntry::Native);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.request, RequestState::Idle);
    assert!(!target.lx.chat.status.streaming);
    assert!(target.lx.openclaw.active_run_id.is_none());
}

#[test]
fn p1_5_pane_correlation_stale_run_id_and_committing_cancel_cleanup() {
    let (mut state, pane1) = automation_state();
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, Direction::Horizontal)
        .expect("split pane2");
    if let Some(p2) = state.pane_mut_anywhere(pane2) {
        p2.view = PaneView::Lx;
    }
    set_lx_entry(&mut state, pane2, LxEntry::Automation);
    state.effects.clear();

    // 两个窗格同时加载不同历史，不得互相串台
    assert!(resume_session(&mut state, pane1, "openclaw:agent:main:s-a"));
    assert!(resume_session(&mut state, pane2, "openclaw:agent:lily:s-b"));

    let mut page_a = empty_page("agent:main:s-a");
    page_a
        .messages
        .push(make_hist_msg("u-a", Some("e-a"), "user", "A"));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane1),
            silent: false,
            page: page_a,
        }))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane1)
            .expect("p1")
            .lx
            .chat
            .session_id
            .as_deref(),
        Some("openclaw:local:agent:main:s-a")
    );
    // pane2 仍在加载 s-b，不得被 s-a 劫持
    assert!(
        state
            .pane_anywhere(pane2)
            .expect("p2")
            .lx
            .chat
            .session_id
            .is_none()
    );
    assert!(
        state
            .pane_anywhere(pane2)
            .expect("p2")
            .lx
            .chat
            .loading_session
    );

    // pane1 当前运行 run-new，收到过期 run-old 的 Aborted 终态不得杀掉新流
    {
        let p1 = state.pane_mut_anywhere(pane1).expect("p1");
        p1.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: pane1,
                session: "openclaw:local:agent:main:s-a".into(),
                generation: 9,
            },
            assistant_id: "a-new".into(),
        };
        p1.lx.chat.status.streaming = true;
        p1.lx.openclaw.active_run_id = Some("run-new".into());
    }
    assert!(!handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:s-a".into(),
            run_id: "run-old".into(),
            outcome: ChatTerminalOutcome::Aborted,
            usage: None,
            final_text: None,
        })
    ));
    assert!(
        state
            .pane_anywhere(pane1)
            .expect("p1")
            .lx
            .chat
            .request
            .is_busy()
    );
    assert_eq!(
        state
            .pane_anywhere(pane1)
            .expect("p1")
            .lx
            .openclaw
            .active_run_id
            .as_deref(),
        Some("run-new")
    );

    // Committing 阶段取消会清 queued 并复位 pending_create_session，迟到 SessionCreated 不得劫持窗格
    {
        let p2 = state.pane_mut_anywhere(pane2).expect("p2");
        p2.lx.chat.loading_session = false;
        p2.lx.openclaw.pending_load_session_key = None;
        p2.lx.openclaw.pending_create_session = true;
        p2.lx.openclaw.pending_create_attempt_id = Some(1);
        p2.lx.openclaw.pending_create_prompt = Some(("first".into(), Vec::new()));
        p2.lx.openclaw.queued.push_back(QueuedOpenClawMessage {
            id: 1,
            text: "queued-1".into(),
            attachments: Vec::new(),
            created_at_ms: 100,
        });
        p2.lx.chat.request = RequestState::Committing {
            generation: 1,
            draft: "first".into(),
            record_history: true,
        };
        p2.lx.chat.status.streaming = true;
    }
    assert!(stop_openclaw_run(&mut state, pane2));
    {
        let p2 = state.pane_anywhere(pane2).expect("p2");
        assert_eq!(p2.lx.chat.request, RequestState::Idle);
        assert!(!p2.lx.openclaw.pending_create_session);
        assert!(p2.lx.openclaw.queued.is_empty());
    }
    let _ = handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                attempt_id: 1,
                pane: Some(pane2),
                key: "agent:main:late-sess".into(),
                session: None,
            },
        )),
    );
    assert!(
        state
            .pane_anywhere(pane2)
            .expect("p2")
            .lx
            .chat
            .session_id
            .is_none(),
        "已取消的 SessionCreated 回执不得劫持窗格"
    );
}

#[test]
fn p1_6_history_has_more_blocks_earliest_delete_and_final_silently_hydrates_meta() {
    // 1. history_has_more = true 时首条可见用户消息 /rewind 不得整会话删除，走 entry_id 局部回退
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    let mut page = empty_page("agent:lily:long-1");
    page.has_more = true;
    page.messages = vec![
        make_hist_msg("u81", Some("ent-u81"), "user", "Turn 81"),
        make_hist_msg("a81", Some("ent-a81"), "assistant", "Reply 81"),
    ];
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page,
        }))
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .history_has_more
    );
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Rewind));
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("rewind target");
    state.effects.clear();
    assert!(super::super::session::confirm_openclaw_rewind(
        &mut state,
        pane,
        &selected,
        RewindAction::DeleteOnly,
    ));
    assert!(
        !state.effects.iter().any(|e| matches!(
            e,
            Effect::OpenClawDeleteSession { .. } | Effect::OpenClawResetSession { .. }
        )),
        "history_has_more == true 严禁删除/重置整会话"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRewindSession { entry_id, .. } if entry_id == "ent-u81"
    )));

    // 2. ChatTerminal(Final) 发射 silent: true 历史同步，静默回填实时消息的 entry_id
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .pending_create_session = true;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .pending_create_attempt_id = Some(1);
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                attempt_id: 1,
                pane: Some(pane),
                key: "agent:main:live-1".into(),
                session: None,
            }
        ))
    ));
    for ch in "Hello live".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    state.effects.clear();

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:live-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: Some("Hi back".into()),
        })
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            pane: p,
            session_key,
            silent: true,
            ..
        } if *p == pane && session_key == "agent:main:live-1"
    )));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .loading_session
    );

    let local_user_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.role == "user")
        .expect("user msg")
        .id
        .clone();
    let mut silent_page = empty_page("agent:main:live-1");
    silent_page.messages = vec![
        make_hist_msg("gw-u1", Some("ent-gw-u1"), "user", "Hello live"),
        make_hist_msg("gw-a1", Some("ent-gw-a1"), "assistant", "Hi back"),
    ];
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: true,
            page: silent_page,
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.chat.loading_session);
    assert_eq!(
        target
            .lx
            .openclaw
            .message_meta
            .get(&local_user_id)
            .map(|m| m.entry_id.as_str()),
        Some("ent-gw-u1")
    );
}

#[test]
fn p1_7_resume_failure_keeps_old_session_and_success_clears_transients() {
    let (mut state, pane) = automation_state();
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.chat.session_id = Some("openclaw:agent:main:old".into());
        p.lx.chat.set_session_title(Some("Old title".into()));
        p.lx.openclaw.model_override = Some("anthropic/claude-4.5".into());
        p.lx.openclaw.active_run_id = Some("run-old-busy".into());
        p.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "openclaw:agent:main:old".into(),
                generation: 1,
            },
            assistant_id: "a-old".into(),
        };
        p.lx.chat.status.streaming = true;
        p.lx.openclaw.queued.push_back(QueuedOpenClawMessage {
            id: 1,
            text: "stale queued".into(),
            attachments: Vec::new(),
            created_at_ms: 1,
        });
    }

    // 1. /resume 中止当前忙碌流；若随后失败（RpcFailed chat.history）仍完整保留旧会话/Agent/标题
    assert!(resume_session(
        &mut state,
        pane,
        "openclaw:agent:lily:new-1"
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawAbort { pane: p, session_key, .. } if *p == pane && session_key == "agent:main:old"
    )));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.chat.request,
        RequestState::Idle
    );
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            attempt_id: None,
            pane: Some(pane),
            op: "chat.history".into(),
            session_key: Some("agent:lily:new-1".into()),
            message: "network timeout".into(),
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.chat.loading_session);
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:agent:main:old")
    );
    assert_eq!(target.lx.openclaw.selected_agent, "main");
    assert_eq!(target.lx.chat.session_title.as_deref(), Some("Old title"));
    assert!(target.lx.openclaw.pending_load_session_key.is_none());

    // 2. /resume 成功切到无 title 无 model 覆盖的新会话：清理旧 title/model_override/queued
    assert!(resume_session(
        &mut state,
        pane,
        "openclaw:agent:lily:new-2"
    ));
    let page = empty_page("agent:lily:new-2");
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page,
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:local:agent:lily:new-2")
    );
    assert_eq!(target.lx.openclaw.selected_agent, "lily");
    assert!(target.lx.chat.session_title.is_none());
    assert!(target.lx.openclaw.model_override.is_none());
    assert!(target.lx.openclaw.queued.is_empty());
}

#[test]
fn p2_6_tasks_panel_clamps_on_shrink_and_keyboard_a_resets_window() {
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).tasks = (0..3)
        .map(|idx| OpenClawTaskRow {
            id: format!("t-{idx}"),
            title: format!("Task {idx}"),
            status: "running".into(),
            agent_id: Some("main".into()),
            session_key: None,
            summary: None,
            progress: None,
            started_at_ms: None,
            updated_at_ms: None,
            can_cancel: true,
            can_retry: false,
        })
        .collect();
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Tasks));
    if let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_mut() {
        dialog.selected = 2;
        dialog.viewport = Some(1);
        dialog.expanded_cron_job_id = Some("cron-1".into());
    }

    // 列表收缩为 1 项后自动钳制 selected
    let first_task = state.openclaw.gateway(LOCAL_GATEWAY_ID).expect("gw").tasks[0].clone();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::TasksLoaded {
            tasks: vec![first_task],
        }))
    ));
    let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.selected, 0);

    // 按 `a` 切换 scope 时同步复位 viewport 与 expanded_cron_job_id
    if let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_mut() {
        dialog.viewport = Some(1);
        dialog.expanded_cron_job_id = Some("cron-1".into());
    }
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('a')
    ));
    let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.scope, OpenClawTaskScope::All);
    assert_eq!(dialog.viewport, None);
    assert!(dialog.expanded_cron_job_id.is_none());
}

#[test]
fn p2_7_resume_filtered_removal_and_openclaw_rename_prefix_handling() {
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).sessions = vec![OpenClawSessionRow {
        key: "agent:amy:chat-1".into(),
        session_id: None,
        agent_id: Some("amy".into()),
        label: Some("Deploy app".into()),
        derived_title: None,
        last_message: None,
        updated_at_ms: Some(100),
        has_active_run: false,
        active_run_ids: Vec::new(),
        spawned_by: None,
        model: None,
    }];
    let mut panel = HistoryPanel {
        entries: vec![
            HistoryEntry {
                session_id: "openclaw:agent:amy:chat-1".into(),
                title: "amy: Deploy app".into(),
                status: "idle".into(),
                entry_mode: None,
                updated_at_ms: 100,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
            HistoryEntry {
                session_id: "openclaw:agent:amy:chat-2".into(),
                title: "amy: Deploy worker".into(),
                status: "idle".into(),
                entry_mode: None,
                updated_at_ms: 90,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
        ],
        ..Default::default()
    };
    panel.refilter("Deploy");
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.chat.session_id = Some("openclaw:agent:amy:chat-1".into());
        p.lx.slash = Some(SlashPanel::History(Box::new(panel)));
    }

    // 1. 打开改名弹窗时剥离 `<agent_id>: ` 前缀；提交新名后 /resume 保留前缀，session_title 保持纯净
    assert!(open_resume_session_edit(&mut state, pane));
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        panic!("expected rename overlay");
    };
    assert_eq!(edit.input.text(), "Deploy app");

    // 改为 "Ship prod"
    for _ in 0.."Deploy app".len() {
        apply_resume_session_edit_key(&mut state, OverlayKey::Backspace);
    }
    for ch in "Ship prod".chars() {
        apply_resume_session_edit_key(&mut state, OverlayKey::Char(ch));
    }
    apply_resume_session_edit_key(&mut state, OverlayKey::Enter);

    let p = state.pane_anywhere(pane).expect("pane");
    assert_eq!(p.lx.chat.session_title.as_deref(), Some("Ship prod"));
    let Some(SlashPanel::History(panel)) = p.lx.slash.as_ref() else {
        panic!("expected history panel");
    };
    assert_eq!(panel.entries[0].title, "amy: Ship prod");

    // 2. 删除第二项后重算 filtered，不越界
    assert!(on_session_removed(
        &mut state,
        pane,
        "openclaw:agent:amy:chat-2"
    ));
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected history panel");
    };
    assert_eq!(panel.entries.len(), 1);
    assert_eq!(panel.filtered.len(), 0);
}

#[test]
fn p2_8_and_p2_9_strict_approval_matching_rewind_armed_cleanup_and_has_any_automation_pane() {
    let (mut state, pane) = automation_state();
    assert!(state.has_any_automation_pane());
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("openclaw:agent:main:current".into());
        target.lx.rewind.armed_at = Some(Instant::now());
    }

    // 1. 带明确 session_key 的 ApprovalRequested 找不到对应窗格时不得劫持其它正在聊天的窗格
    assert!(!handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ApprovalRequested(OpenClawApprovalRequest {
            id: "apr-other".into(),
            session_key: Some("agent:lily:other-session".into()),
            agent_id: Some("lily".into()),
            command: "ls".into(),
            cwd: None,
            reason: None,
            expires_at_ms: None,
        }))
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );

    // 2. 双 Esc 在无可用消息时失败会清理 armed_at
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_none(),
        "open_openclaw_rewind 失败后必须清理 armed_at"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::LX_REWIND_FAILED)
    );

    // 3. 切走 Automation 后 has_any_automation_pane() 返回 false
    set_lx_entry(&mut state, pane, LxEntry::Native);
    assert!(!state.has_any_automation_pane());
}

#[test]
fn switching_to_automation_marks_parked_enabled_gateways_connecting_without_flashing_guide() {
    let mut state = AppState::demo_lx();
    state.openclaw_config.enabled = true;
    state.openclaw_config.background_connect = false;
    let pane = state.active_tab().layout.focus();

    // 1. 首次启动未初始化（回退 NotConfigured）-> 切入 Automation 立刻进入 Connecting
    assert_eq!(
        state.openclaw.status_for(LOCAL_GATEWAY_ID),
        &OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured)
    );
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    assert_eq!(
        state.openclaw.status_for(LOCAL_GATEWAY_ID),
        &OpenClawConnStatus::Connecting
    );

    // 2. 离开 Automation 休眠（Disabled）后再切回 Automation -> 同样立刻进入 Connecting
    set_lx_entry(&mut state, pane, LxEntry::Native);
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled);
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    assert_eq!(
        state.openclaw.status_for(LOCAL_GATEWAY_ID),
        &OpenClawConnStatus::Connecting
    );

    // 3. 若配置本身关闭了 OpenClaw 总开关 -> 保持 Disabled，不伪装成 Connecting
    set_lx_entry(&mut state, pane, LxEntry::Native);
    state.openclaw_config.enabled = false;
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled);
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    assert_eq!(
        state.openclaw.status_for(LOCAL_GATEWAY_ID),
        &OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled)
    );
}
