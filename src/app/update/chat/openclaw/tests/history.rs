//! OpenClaw 历史重载、`inFlightRun` 恢复与 `/rewind` / `/fork` 单元测试。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{RequestState, RewindAction, SlashCommand, SlashPanel};
use crate::app::update::{apply_lx_input, apply_slash_command, handle_openclaw_event};
use crate::openclaw::{
    ChatTerminalOutcome, OpenClawEvent, OpenClawHistoryMessage, OpenClawHistoryPage,
    OpenClawHistoryTool, OpenClawInFlightRun, OpenClawRpcResult, OpenClawSessionRow, OpenClawUsage,
};
use crate::ui::text;

use super::super::tests::{automation_state, local_event};

#[test]
fn resume_history_restores_in_flight_run_and_rewind_fork() {
    let (mut state, pane) = automation_state();
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        "openclaw:agent:lily:chat-9",
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, .. } if session_key == "agent:lily:chat-9"
    )));
    state.effects.clear();

    let page = OpenClawHistoryPage {
        session_key: "agent:lily:chat-9".into(),
        messages: vec![
            OpenClawHistoryMessage {
                id: "u1".into(),
                entry_id: Some("ent-u1".into()),
                seq: Some(1),
                role: "user".into(),
                timestamp_ms: Some(100),
                kind: "user".into(),
                text: "First question".into(),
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
            },
            OpenClawHistoryMessage {
                id: "a1".into(),
                entry_id: Some("ent-a1".into()),
                seq: Some(2),
                role: "assistant".into(),
                timestamp_ms: Some(200),
                kind: "assistant".into(),
                text: "First answer".into(),
                thinking: Some("Reasoning...".into()),
                tools: vec![OpenClawHistoryTool {
                    call_id: "c1".into(),
                    name: "read".into(),
                    args_json: Some(r#"{"path":"src/main.rs"}"#.into()),
                    result_text: Some("ok".into()),
                    is_error: false,
                }],
                attachments: Vec::new(),
                is_compaction: false,
                is_reset: false,
                model: Some("gemini-3.8-flash".into()),
                provider: Some("google".into()),
                usage: Some(OpenClawUsage {
                    input_tokens: 100,
                    output_tokens: 40,
                    cache_read_tokens: 20,
                    total_tokens: 140,
                }),
                duration_ms: Some(950),
                agent_id: Some("lily".into()),
            },
            OpenClawHistoryMessage {
                id: "u2".into(),
                entry_id: Some("ent-u2".into()),
                seq: Some(3),
                role: "user".into(),
                timestamp_ms: Some(300),
                kind: "user".into(),
                text: "Second question".into(),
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
            },
            OpenClawHistoryMessage {
                id: "a2".into(),
                entry_id: Some("ent-a2".into()),
                seq: Some(4),
                role: "assistant".into(),
                timestamp_ms: Some(400),
                kind: "assistant".into(),
                text: "Second answer".into(),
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
            },
        ],
        in_flight_run: Some(OpenClawInFlightRun {
            run_id: "run-live-1".into(),
            text: "Partial streaming...".into(),
            thinking: Some("Still thinking".into()),
            status: Some("Running tools...".into()),
            plan_explanation: Some("Plan".into()),
            plan_steps: vec![("Step 1".into(), "in_progress".into())],
        }),
        model: Some("google/gemini-3.8-flash".into()),
        context_tokens: Some(4200),
        context_window: Some(1_000_000),
        has_more: false,
    };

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
        Some("openclaw:local:agent:lily:chat-9")
    );
    assert!(matches!(
        target.lx.chat.request,
        RequestState::Streaming { .. }
    ));
    assert_eq!(
        target.lx.openclaw.active_run_id.as_deref(),
        Some("run-live-1")
    );
    assert_eq!(target.lx.chat.messages.len(), 5);
    assert!(target.lx.chat.plan.is_some());
    assert_eq!(
        target
            .lx
            .openclaw
            .message_meta
            .get("u1")
            .map(|m| m.entry_id.as_str()),
        Some("ent-u1")
    );

    // 结束运行中流以便测试 /rewind 与 /fork
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:lily:chat-9".into(),
            run_id: "run-live-1".into(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: None,
        })
    ));

    // /rewind 选中并确认，回填用户原文
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Rewind));
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("rewind target");
    assert!(super::super::session::confirm_openclaw_rewind(
        &mut state,
        pane,
        &selected,
        RewindAction::DeleteOnly,
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRewindSession { entry_id, refill_text, .. }
            if entry_id == "ent-u2" && refill_text == "Second question"
    )));
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionRewound {
                key: "agent:lily:chat-9".into(),
                entry_id: "ent-u2".into(),
            }
        ))
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "Second question"
    );
    // 模拟回退后的历史重载完成，再执行 /fork（加载期间 P2-5 守卫会拦截会话命令）。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = false;

    // /fork 并切换至新会话
    assert!(super::super::session::fork_openclaw_session(
        &mut state,
        pane,
        Some("u1".into()),
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawForkSession { entry_id: Some(eid), .. } if eid == "ent-u1"
    )));
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::SessionForked {
            pane: Some(pane),
            source_key: "agent:lily:chat-9".into(),
            new_key: "agent:lily:chat-9-fork".into(),
        }))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .as_deref(),
        Some("openclaw:local:agent:lily:chat-9-fork")
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, .. } if session_key == "agent:lily:chat-9-fork"
    )));
}

#[test]
fn reloaded_history_preserves_agent_model_footer_usage_and_no_fake_thinking_ms() {
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    let page = OpenClawHistoryPage {
        session_key: "agent:lily:hist-1".into(),
        messages: vec![
            OpenClawHistoryMessage {
                id: "u1".into(),
                entry_id: Some("ent-u1".into()),
                seq: Some(1),
                role: "user".into(),
                timestamp_ms: Some(100),
                kind: "user".into(),
                text: "Explain this".into(),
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
            },
            OpenClawHistoryMessage {
                id: "a1".into(),
                entry_id: Some("ent-a1".into()),
                seq: Some(2),
                role: "assistant".into(),
                timestamp_ms: Some(200),
                kind: "assistant".into(),
                text: "Here is the explanation.".into(),
                thinking: Some("Deep thought".into()),
                tools: Vec::new(),
                attachments: Vec::new(),
                is_compaction: false,
                is_reset: false,
                model: Some("claude-4.5".into()),
                provider: Some("anthropic".into()),
                usage: Some(OpenClawUsage {
                    input_tokens: 512,
                    output_tokens: 128,
                    cache_read_tokens: 64,
                    total_tokens: 640,
                }),
                duration_ms: Some(2300),
                agent_id: Some("lily".into()),
            },
        ],
        in_flight_run: None,
        model: Some("google/gemini-3.8-flash".into()),
        context_tokens: Some(640),
        context_window: Some(200_000),
        has_more: false,
    };

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page,
        }))
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    let assistant = &target.lx.chat.messages[1];
    assert_eq!(
        assistant.model_label.as_deref(),
        Some("Lily · anthropic/claude-4.5")
    );
    assert_eq!(assistant.input_tokens, Some(512));
    assert_eq!(assistant.output_tokens, Some(128));
    assert_eq!(assistant.cache_read_tokens, Some(64));
    assert_eq!(assistant.turn_output_tokens, Some(128));
    assert_eq!(assistant.duration_ms, Some(2300));

    let reasoning = assistant.reasoning_parts().next().expect("reasoning part");
    assert_eq!(reasoning.started_at_ms, None);
    assert_eq!(reasoning.ended_at_ms, None);
    assert_eq!(reasoning.completed_at_ms, Some(200));
}

#[test]
fn rewind_on_earliest_turn_deletes_normal_session_and_resets_main_session() {
    // 1. 普通会话首轮 /rewind -> 发射 OpenClawDeleteSession，回执后清空会话并回填草稿
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    let normal_page = OpenClawHistoryPage {
        session_key: "agent:lily:temp-1".into(),
        messages: vec![
            OpenClawHistoryMessage {
                id: "u1".into(),
                entry_id: Some("ent-u1".into()),
                seq: Some(1),
                role: "user".into(),
                timestamp_ms: Some(100),
                kind: "user".into(),
                text: "Start fresh".into(),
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
            },
            OpenClawHistoryMessage {
                id: "a1".into(),
                entry_id: Some("ent-a1".into()),
                seq: Some(2),
                role: "assistant".into(),
                timestamp_ms: Some(200),
                kind: "assistant".into(),
                text: "Ready".into(),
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
            },
        ],
        in_flight_run: None,
        model: None,
        context_tokens: None,
        context_window: None,
        has_more: false,
    };
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page: normal_page,
        }))
    ));
    state.effects.clear();

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Rewind));
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("rewind target");
    assert!(super::super::session::confirm_openclaw_rewind(
        &mut state,
        pane,
        &selected,
        RewindAction::DeleteOnly,
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawDeleteSession { session_key, .. } if session_key == "agent:lily:temp-1"
    )));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawRewindSession { .. }))
    );

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionDeleted {
                key: "agent:lily:temp-1".into(),
            }
        ))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.chat.session_id.is_none());
    assert!(target.lx.chat.messages.is_empty());
    assert_eq!(target.lx.input, "Start fresh");
    assert!(
        target
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::OPENCLAW_SESSION_REWOUND)
    );

    // 2. 受保护主会话 agent:lucy:main 首轮 /rewind -> 发射 OpenClawResetSession，回执后清空消息并回填草稿
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    let main_page = OpenClawHistoryPage {
        session_key: "agent:lucy:main".into(),
        messages: vec![
            OpenClawHistoryMessage {
                id: "u1".into(),
                entry_id: Some("ent-u1".into()),
                seq: Some(1),
                role: "user".into(),
                timestamp_ms: Some(100),
                kind: "user".into(),
                text: "Main prompt".into(),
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
            },
            OpenClawHistoryMessage {
                id: "a1".into(),
                entry_id: Some("ent-a1".into()),
                seq: Some(2),
                role: "assistant".into(),
                timestamp_ms: Some(200),
                kind: "assistant".into(),
                text: "Main reply".into(),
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
            },
        ],
        in_flight_run: None,
        model: None,
        context_tokens: None,
        context_window: None,
        has_more: false,
    };
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page: main_page,
        }))
    ));
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    state.effects.clear();

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Rewind));
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("rewind target");
    assert!(super::super::session::confirm_openclaw_rewind(
        &mut state,
        pane,
        &selected,
        RewindAction::DeleteOnly,
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResetSession { session_key, .. } if session_key == "agent:lucy:main"
    )));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawDeleteSession { .. }))
    );

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::SessionReset {
            key: "agent:lucy:main".into(),
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:local:agent:lucy:main")
    );
    assert!(target.lx.chat.messages.is_empty());
    assert_eq!(target.lx.input, "Main prompt");
    assert!(
        target
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::OPENCLAW_SESSION_REWOUND)
    );
}

#[test]
fn unified_resume_lists_all_agents_and_switches_agent_cleanly() {
    let (mut state, pane) = automation_state();
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "main"
    );

    // 1. `/resume` 先打开第一级 OpenClaw 主机选择面板（即使单主机也经此步，展示 IP:Port 与状态），回车后请求 sessions.list
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Resume));
    assert!(
        state.effects.is_empty(),
        "第一级主机面板尚未发 sessions.list"
    );
    let Some(SlashPanel::OpenClawResumeHost(host_panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected OpenClawResumeHost panel");
    };
    assert_eq!(host_panel.entries.len(), 1);
    assert_eq!(host_panel.entries[0].address, "127.0.0.1:18789");
    assert_eq!(host_panel.entries[0].status_tag, "connected");

    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawListSessions { pane: p, agent_id: None, .. } if *p == pane
    )));
    state.effects.clear();

    // 2. SessionsListed 返回跨 Agent（main 与 amy）会话，HistoryEntry 标题带 `<agent_id>: <title>` 且可搜索
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionsListed {
                pane: Some(pane),
                sessions: vec![
                    OpenClawSessionRow {
                        key: "agent:main:work-1".into(),
                        session_id: None,
                        agent_id: Some("main".into()),
                        label: Some("Fix login".into()),
                        derived_title: None,
                        last_message: None,
                        updated_at_ms: Some(2_000),
                        has_active_run: false,
                        active_run_ids: Vec::new(),
                        spawned_by: None,
                        model: None,
                    },
                    OpenClawSessionRow {
                        key: "agent:amy:dashboard:123".into(),
                        session_id: None,
                        agent_id: None,
                        label: None,
                        derived_title: Some("Deploy dashboard".into()),
                        last_message: None,
                        updated_at_ms: Some(3_000),
                        has_active_run: false,
                        active_run_ids: Vec::new(),
                        spawned_by: None,
                        model: None,
                    },
                    OpenClawSessionRow {
                        key: "agent:amy:already-prefixed".into(),
                        session_id: None,
                        agent_id: Some("amy".into()),
                        label: Some("amy: Existing prefix".into()),
                        derived_title: None,
                        last_message: None,
                        updated_at_ms: Some(1_000),
                        has_active_run: false,
                        active_run_ids: Vec::new(),
                        spawned_by: None,
                        model: None,
                    },
                ],
            }
        ))
    ));

    let Some(SlashPanel::History(mut panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected history panel");
    };
    let titles: Vec<&str> = panel.entries.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(
        titles,
        vec![
            "main: Fix login",
            "amy: Deploy dashboard",
            "amy: Existing prefix",
        ]
    );
    panel.refilter("amy");
    let filtered_amy: Vec<&str> = panel
        .visible()
        .into_iter()
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(
        filtered_amy,
        vec!["amy: Deploy dashboard", "amy: Existing prefix"]
    );
    panel.refilter("login");
    let filtered_kw: Vec<&str> = panel
        .visible()
        .into_iter()
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(filtered_kw, vec!["main: Fix login"]);

    // 3. 在 main 下恢复 `openclaw:agent:amy:dashboard:123`：先挂起加载目标，待 HistoryLoaded 成功再原子提交 Agent 与标题
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        "openclaw:agent:amy:dashboard:123",
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "main"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .pending_load_session_key
            .as_deref(),
        Some("agent:amy:dashboard:123")
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .pending_load_agent_id
            .as_deref(),
        Some("amy")
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            pane: p,
            session_key,
            agent_id: Some(a),
            silent: false,
            ..
        } if *p == pane && session_key == "agent:amy:dashboard:123" && a == "amy"
    )));

    // 4. HistoryLoaded 回执后原子切换 selected_agent 为 amy 并刷新目录；pane.lx.chat.session_title 保持干净 `<title>`
    let page = OpenClawHistoryPage {
        session_key: "agent:amy:dashboard:123".into(),
        messages: vec![OpenClawHistoryMessage {
            id: "u1".into(),
            entry_id: Some("ent-u1".into()),
            seq: Some(1),
            role: "user".into(),
            timestamp_ms: Some(100),
            kind: "user".into(),
            text: "Deploy dashboard".into(),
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
        }],
        in_flight_run: None,
        model: None,
        context_tokens: None,
        context_window: None,
        has_more: false,
    };
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page,
        }))
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshMentionCatalog { agent_id: Some(a), .. } if a == "amy"
    )));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.openclaw.selected_agent, "amy");
    assert_eq!(
        target.lx.chat.session_title.as_deref(),
        Some("Deploy dashboard")
    );
}
