//! OpenClaw / Automation 模式纯状态机与更新逻辑单元测试。

use std::collections::BTreeMap;

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::prompt::MentionTab;
use crate::app::state::{
    AppState, LxEntry, OpenClawSendMode, RequestState, RewindAction, SlashCommand, SlashEntry,
    SlashPanel, ToolStatus, format_openclaw_session_id, is_openclaw_session,
    is_protected_main_session,
};
use crate::app::update::{
    apply_lx_input, apply_slash_command, delete_session, handle_openclaw_event, rename_session,
    set_lx_entry, set_openclaw_agent,
};
use crate::chat::events::PartKind;
use crate::openclaw::{
    ChatTerminalOutcome, OpenClawAgentInfo, OpenClawApprovalRequest, OpenClawCommandInfo,
    OpenClawCommandSource, OpenClawConnStatus, OpenClawEvent, OpenClawHistoryMessage,
    OpenClawHistoryPage, OpenClawHistoryTool, OpenClawInFlightRun, OpenClawModelInfo,
    OpenClawQuestionItem, OpenClawQuestionOption, OpenClawQuestionRequest, OpenClawRpcResult,
    OpenClawSessionRow, OpenClawUsage, ToolPhase,
};
use crate::tiling::PaneId;
use crate::ui::text;

pub(super) fn automation_state() -> (AppState, PaneId) {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    state.openclaw.status = OpenClawConnStatus::Connected;
    state.openclaw.agents = vec![
        OpenClawAgentInfo {
            id: "main".into(),
            name: "Main".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: true,
        },
        OpenClawAgentInfo {
            id: "lily".into(),
            name: "Lily".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: false,
        },
    ];
    state.openclaw.models = vec![
        OpenClawModelInfo {
            id: "google/gemini-3.8-flash".into(),
            provider: Some("google".into()),
            label: "Gemini 3.8 Flash".into(),
            context_window: Some(1_000_000),
            reasoning: true,
        },
        OpenClawModelInfo {
            id: "anthropic/claude-4.5".into(),
            provider: Some("anthropic".into()),
            label: "Claude 4.5".into(),
            context_window: Some(200_000),
            reasoning: true,
        },
    ];
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    state.effects.clear();
    (state, pane)
}

fn type_str(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn entry_switching_isolation_and_shell_mention_rules() {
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

    // `!` 在 Automation 模式不得进入本地 Shell 模式。
    type_str(&mut state, "!ls");
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.shell_mode(), "Automation 禁止本地 Shell 模式");
    assert_eq!(target.lx.input, "!ls");

    // `@` 面板仅开放 Files 和 RefDir。
    let tabs = target.lx.mention_tabs();
    assert_eq!(tabs, &[MentionTab::Files, MentionTab::RefDir]);

    // 绑定 OpenClaw 会话后切换到 Native / AiWeb 必须隔离清空。
    let _ = handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:s1".into(),
            session: None,
        }),
    );
    assert!(is_openclaw_session(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .as_deref()
            .expect("session_id")
    ));

    set_lx_entry(&mut state, pane, LxEntry::Native);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .is_none(),
        "切回 Native 必须清空 Automation 会话"
    );

    set_lx_entry(&mut state, pane, LxEntry::Automation);
    set_openclaw_agent(&mut state, pane, "lily".into());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "lily"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshCommands { agent_id: Some(a), .. } if a == "lily"
    )));
}

#[test]
fn offline_send_preserves_draft_and_shows_toast() {
    let (mut state, pane) = automation_state();
    state.openclaw.status =
        OpenClawConnStatus::Disconnected(crate::openclaw::OpenClawDisconnectReason::NotConfigured);
    type_str(&mut state, "hello offline");
    apply_lx_input(&mut state, LxInput::Enter);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "hello offline", "离线时保留草稿");
    assert!(
        target
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::OPENCLAW_OFFLINE_DRAFT_KEPT)
    );
    assert!(state.effects.is_empty());
}

#[test]
fn session_crud_and_main_protection() {
    let (mut state, pane) = automation_state();

    // /new
    assert!(apply_slash_command(&mut state, pane, SlashCommand::New));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCreateSession { pane: p, agent_id } if *p == pane && agent_id == "main"
    )));
    state.effects.clear();

    // SessionCreated 绑定会话
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:work-1".into(),
            session: Some(OpenClawSessionRow {
                key: "agent:main:work-1".into(),
                session_id: None,
                agent_id: Some("main".into()),
                label: Some("Work 1".into()),
                derived_title: None,
                last_message: None,
                updated_at_ms: Some(1000),
                has_active_run: false,
                active_run_ids: Vec::new(),
                spawned_by: None,
                model: None,
            }),
        })
    ));
    let sid = format_openclaw_session_id("agent:main:work-1");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .as_deref(),
        Some(sid.as_str())
    );

    // /rename
    assert!(rename_session(&mut state, pane, &sid, "Renamed Work"));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawPatchSession { session_key, label: Some(l), .. }
            if session_key == "agent:main:work-1" && l == "Renamed Work"
    )));
    state.effects.clear();

    // /delete 受保护的 main 主会话：拒绝并弹 Toast
    assert!(is_protected_main_session("agent:main:main"));
    assert!(delete_session(&mut state, pane, "openclaw:agent:main:main"));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawDeleteSession { .. })),
        "受保护主会话不得发 delete RPC"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::OPENCLAW_MAIN_SESSION_PROTECTED)
    );

    // /delete 普通会话
    assert!(delete_session(&mut state, pane, &sid));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawDeleteSession { session_key, .. } if session_key == "agent:main:work-1"
    )));
    state.effects.clear();

    // /reset & /compact
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Reset));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResetSession { session_key, .. } if session_key == "agent:main:work-1"
    )));
    state.effects.clear();

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Compact));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCompactSession { session_key, .. } if session_key == "agent:main:work-1"
    )));
}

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
        OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { page })
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:agent:lily:chat-9")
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
        OpenClawEvent::ChatTerminal {
            session_key: "agent:lily:chat-9".into(),
            run_id: "run-live-1".into(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
        }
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
    assert!(super::session::confirm_openclaw_rewind(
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionRewound {
            key: "agent:lily:chat-9".into(),
            entry_id: "ent-u2".into(),
        })
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "Second question"
    );

    // /fork 并切换至新会话
    assert!(super::session::fork_openclaw_session(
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionForked {
            source_key: "agent:lily:chat-9".into(),
            new_key: "agent:lily:chat-9-fork".into(),
        })
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .as_deref(),
        Some("openclaw:agent:lily:chat-9-fork")
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, .. } if session_key == "agent:lily:chat-9-fork"
    )));
}

#[test]
fn streaming_projection_delta_thinking_tool_plan_and_terminal() {
    let (mut state, pane) = automation_state();
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:stream-1".into(),
            session: None,
        })
    ));

    // Thinking -> Tool -> Plan -> Delta -> Replace -> Final
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ThinkingDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            delta: "Analyzing...".into(),
            snapshot: None,
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ToolEvent {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            call_id: "tc1".into(),
            name: "read".into(),
            phase: ToolPhase::Start,
            args: Some(serde_json::json!({"path": "Cargo.toml"})),
            result_text: None,
            is_error: false,
            duration_ms: None,
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ToolEvent {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            call_id: "tc1".into(),
            name: "read".into(),
            phase: ToolPhase::Result,
            args: None,
            result_text: Some("[package]".into()),
            is_error: false,
            duration_ms: Some(12),
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::PlanUpdated {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            explanation: Some("Check Cargo".into()),
            steps: vec![("Read Cargo.toml".into(), "completed".into())],
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            seq: 1,
            delta_text: "Hello ".into(),
            replace: false,
            phase_status: None,
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            seq: 2,
            delta_text: "Hello world!".into(),
            replace: true,
            phase_status: None,
        }
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatTerminal {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            outcome: ChatTerminalOutcome::Final,
            usage: Some(OpenClawUsage {
                input_tokens: 120,
                output_tokens: 45,
                cache_read_tokens: 10,
                total_tokens: 165,
            }),
        }
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.chat.request.is_busy());
    let msg = target.lx.chat.messages.last().expect("assistant msg");
    assert_eq!(msg.status, "complete");
    assert_eq!(msg.text(), "Hello world!");
    assert_eq!(
        msg.reasoning_parts().next().map(|p| p.content.as_str()),
        Some("Analyzing...")
    );
    assert_eq!(msg.tool("tc1").expect("tool").status, ToolStatus::Completed);
    assert_eq!(msg.input_tokens, Some(120));
    assert_eq!(msg.output_tokens, Some(45));
    assert!(
        msg.steps
            .iter()
            .any(|s| matches!(s, crate::app::state::AssistantStepView::Part { part, .. } if part.kind == PartKind::Text))
    );
}

#[test]
fn steer_queue_interrupt_cycling_recall_and_fifo_dequeue() {
    let (mut state, pane) = automation_state();
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:q1".into(),
            session: None,
        })
    ));

    // 首轮发送进入 Streaming
    type_str(&mut state, "turn 1");
    apply_lx_input(&mut state, LxInput::Enter);
    state.effects.clear();
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .request
            .is_busy()
    );

    // 运行中 Tab 循环：Steer -> Queue -> Interrupt -> Steer
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Steer
    );
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Queue
    );

    // Queue 模式发送两条消息，客户端排队不立即发 RPC
    type_str(&mut state, "queued first");
    apply_lx_input(&mut state, LxInput::Enter);
    type_str(&mut state, "queued second");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.is_empty(), "Queue 模式运行中不得立即发送");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .queued
            .len(),
        2
    );

    // 空输入按 ↑ 拉回最新一条排队消息重新编辑
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "queued second"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .queued
            .len(),
        1
    );

    // 重新修改并排队，然后切到 Interrupt 再试 Alt+↑ 拉回
    type_str(&mut state, " edited");
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .queued
            .len(),
        2
    );

    // Tab 切到 Interrupt；非空输入下 Alt+↑ (SelectPrevTool) 也能拉回队尾
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Interrupt
    );
    type_str(&mut state, "draft");
    apply_lx_input(&mut state, LxInput::SelectPrevTool);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "queued second edited"
    );

    // 第一轮 Final 后 FIFO 出队 "queued first"
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatTerminal {
            session_key: "agent:main:q1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
        }
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, queue_mode: None, .. } if message == "queued first"
    )));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .queued
            .is_empty()
    );

    // 若遇到 Error 终态，剩余队列暂停自动出队并保留
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Tab); // -> Steer
    apply_lx_input(&mut state, LxInput::Tab); // -> Queue
    type_str(&mut state, "keep on error");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatTerminal {
            session_key: "agent:main:q1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Error {
                message: "boom".into(),
                kind: None,
            },
            usage: None,
        }
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawSend { .. }))
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .queued
            .len(),
        1
    );
}

#[test]
fn dynamic_slash_commands_merge_dedup_select_and_passthrough() {
    let (mut state, pane) = automation_state();
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:cmd-1".into(),
            session: None,
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::CommandsLoaded {
            agent_id: "main".into(),
            commands: vec![
                // 与 TUI 内置 `/new` 同名，应被去重
                OpenClawCommandInfo {
                    name: "new".into(),
                    aliases: Vec::new(),
                    description: "duplicate new".into(),
                    source: OpenClawCommandSource::Native,
                    accepts_args: false,
                    argument_hint: None,
                },
                OpenClawCommandInfo {
                    name: "status".into(),
                    aliases: Vec::new(),
                    description: "Show status".into(),
                    source: OpenClawCommandSource::Native,
                    accepts_args: false,
                    argument_hint: None,
                },
                OpenClawCommandInfo {
                    name: "daily-report".into(),
                    aliases: Vec::new(),
                    description: "Generate report".into(),
                    source: OpenClawCommandSource::Skill,
                    accepts_args: true,
                    argument_hint: Some("[topic]".into()),
                },
            ],
        }
    ));

    // 输入 `/`：隐藏 Native 专属 `/connect`/`/mcp`，合并去重后包含动态命令
    type_str(&mut state, "/");
    let Some(SlashPanel::Commands { items, .. }) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected commands panel");
    };
    assert!(!items.iter().any(|i| matches!(
        i,
        SlashEntry::Command(SlashCommand::Connect | SlashCommand::Mcp)
    )));
    assert_eq!(
        items
            .iter()
            .filter(|i| match i {
                SlashEntry::Command(c) => c.name() == "new",
                SlashEntry::OpenClawDynamic(d) => d.name == "new",
                _ => false,
            })
            .count(),
        1,
        "同名 /new 必须去重"
    );
    assert!(items.iter().any(|i| matches!(
        i,
        SlashEntry::OpenClawDynamic(d) if d.name == "daily-report" && d.source == OpenClawCommandSource::Skill
    )));

    // 过滤选中带参数的 skill 命令：回填 `/daily-report `
    type_str(&mut state, "daily");
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "/daily-report "
    );

    // 清空后选中无参 `/status`：直接发送
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    type_str(&mut state, "/status");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, .. } if message == "/status"
    )));

    // 未知 `/custom_cmd arg` 直接透传，不报 unknown command
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatTerminal {
            session_key: "agent:main:cmd-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
        }
    ));
    state.effects.clear();
    type_str(&mut state, "/custom_cmd arg");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, .. } if message == "/custom_cmd arg"
    )));
}

#[test]
fn approval_and_ask_roundtrip_effects() {
    let (mut state, pane) = automation_state();
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:app-1".into(),
            session: None,
        })
    ));

    // Approval 请求与批准回投
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ApprovalRequested(OpenClawApprovalRequest {
            id: "oc-apr-42".into(),
            session_key: Some("agent:main:app-1".into()),
            agent_id: Some("main".into()),
            command: "rm -rf build".into(),
            cwd: Some("/tmp".into()),
            reason: Some("Clean".into()),
            expires_at_ms: None,
        })
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1
    );
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResolveApproval { id, decision } if id == "oc-apr-42" && decision == "allow-once"
    )));
    state.effects.clear();

    // Ask 提问请求与答案回投
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::QuestionRequested(OpenClawQuestionRequest {
            id: "oc-q-99".into(),
            session_key: Some("agent:main:app-1".into()),
            agent_id: Some("main".into()),
            questions: vec![OpenClawQuestionItem {
                id: "env".into(),
                header: "Env".into(),
                question: "Which env?".into(),
                multi_select: false,
                options: vec![
                    OpenClawQuestionOption {
                        label: "dev".into(),
                        description: "Dev".into(),
                    },
                    OpenClawQuestionOption {
                        label: "prod".into(),
                        description: "Prod".into(),
                    },
                ],
            }],
        })
    ));
    assert!(state.pane_anywhere(pane).expect("pane").lx.ask.is_some());
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResolveQuestion { id, answers }
            if id == "oc-q-99" && *answers == serde_json::json!({ "env": ["dev"] })
    )));
    assert!(BTreeMap::<String, Vec<String>>::new().is_empty());
}

#[test]
fn first_send_clamps_title_and_ignores_bloated_derived_title() {
    use unicode_width::UnicodeWidthStr;

    let (mut state, pane) = automation_state();
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
            key: "agent:main:title-1".into(),
            session: Some(OpenClawSessionRow {
                key: "agent:main:title-1".into(),
                session_id: None,
                agent_id: Some("main".into()),
                label: None,
                derived_title: None,
                last_message: None,
                updated_at_ms: Some(100),
                has_active_run: false,
                active_run_ids: Vec::new(),
                spawned_by: None,
                model: None,
            }),
        })
    ));
    state.effects.clear();

    // 首次发送超长多行提示词：标题截断至 <= 24 显示列，并仅发射一次 OpenClawPatchSession
    type_str(
        &mut state,
        "Please summarize this very long engineering prompt",
    );
    apply_lx_input(&mut state, LxInput::Enter);

    let title = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_title
        .clone()
        .expect("session title");
    assert!(title.width() <= 24, "title `{title}` exceeds 24 cols");
    assert!(title.ends_with('…'));
    let patch_count = state
        .effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::OpenClawPatchSession {
                    session_key,
                    label: Some(_),
                    model: None,
                    ..
                } if session_key == "agent:main:title-1"
            )
        })
        .count();
    assert_eq!(patch_count, 1);

    // 服务端推送长 derived_title（无显式 label）不得覆盖已有简洁标题
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::SessionChanged {
            session_key: "agent:main:title-1".into(),
            reason: None,
            deleted: false,
            row: Some(OpenClawSessionRow {
                key: "agent:main:title-1".into(),
                session_id: None,
                agent_id: Some("main".into()),
                label: None,
                derived_title: Some(
                    "An excessively verbose derived title returned by gateway".into()
                ),
                last_message: None,
                updated_at_ms: Some(200),
                has_active_run: false,
                active_run_ids: Vec::new(),
                spawned_by: None,
                model: None,
            }),
        }
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_title
            .as_deref(),
        Some(title.as_str())
    );

    // 结束首轮后再发第二条消息，不得再次发送 OpenClawPatchSession
    assert!(handle_openclaw_event(
        &mut state,
        OpenClawEvent::ChatTerminal {
            session_key: "agent:main:title-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
        }
    ));
    state.effects.clear();
    type_str(&mut state, "Follow-up prompt");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawPatchSession { .. })),
        "第二轮发送不得重复发 OpenClawPatchSession"
    );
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { page })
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { page: normal_page })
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
    assert!(super::session::confirm_openclaw_rewind(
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionDeleted {
            key: "agent:lily:temp-1".into(),
        })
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { page: main_page })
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
    assert!(super::session::confirm_openclaw_rewind(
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
        OpenClawEvent::RpcResult(OpenClawRpcResult::SessionReset {
            key: "agent:lucy:main".into(),
        })
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:agent:lucy:main")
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
