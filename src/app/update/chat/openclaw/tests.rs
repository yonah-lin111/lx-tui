//! OpenClaw / Automation 模式纯状态机与更新逻辑单元测试。

use std::collections::BTreeMap;

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::prompt::MentionTab;
use crate::app::state::{
    AppState, LxEntry, OpenClawSendMode, SlashCommand, SlashEntry, SlashPanel, ToolStatus,
    format_openclaw_session_id, is_openclaw_session, is_protected_main_session,
};
use crate::app::update::{
    apply_lx_input, apply_slash_command, delete_session, handle_openclaw_event, rename_session,
    set_lx_entry, set_openclaw_agent,
};
use crate::chat::events::PartKind;
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::{
    ChatTerminalOutcome, GatewayOpenClawEvent, OpenClawAgentInfo, OpenClawApprovalRequest,
    OpenClawConnStatus, OpenClawEvent, OpenClawMcpServerInfo, OpenClawModelInfo,
    OpenClawQuestionItem, OpenClawQuestionOption, OpenClawQuestionRequest, OpenClawRpcResult,
    OpenClawSessionRow, OpenClawSkillInfo, OpenClawUsage, ToolPhase,
};
use crate::tiling::PaneId;
use crate::ui::text;

pub(super) fn gw_event(gateway_id: &str, event: OpenClawEvent) -> GatewayOpenClawEvent {
    GatewayOpenClawEvent {
        gateway_id: gateway_id.to_string(),
        event,
    }
}

pub(super) fn local_event(event: OpenClawEvent) -> GatewayOpenClawEvent {
    gw_event(LOCAL_GATEWAY_ID, event)
}

pub(super) fn automation_state() -> (AppState, PaneId) {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.status = OpenClawConnStatus::Connected;
        gw.agents = vec![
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
        gw.models = vec![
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
    }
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

    // `@` 面板仅开放 4 个 Tab（Files / RefDir / Skills / Mcp，不含 Subagents 与 Remote）。
    let tabs = target.lx.mention_tabs();
    assert_eq!(tabs, &MentionTab::OPENCLAW_ALL);

    // 绑定 OpenClaw 会话后切换到 Native / AiWeb 必须隔离清空。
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
    let _ = handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                attempt_id: 1,
                pane: Some(pane),
                key: "agent:main:s1".into(),
                session: None,
            },
        )),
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
        Effect::OpenClawRefreshMentionCatalog { gateway_id, agent_id: Some(a) }
            if gateway_id == LOCAL_GATEWAY_ID && a == "lily"
    )));
}

#[test]
fn offline_send_preserves_draft_and_shows_toast() {
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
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

    // /new：仅清空视图并解绑会话，不立即向 OpenClaw 创建远端对话
    assert!(apply_slash_command(&mut state, pane, SlashCommand::New));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawCreateSession { .. })),
        "/new 不得立即触发 OpenClawCreateSession"
    );
    let after_new = state.pane_anywhere(pane).expect("pane");
    assert!(after_new.lx.chat.session_id.is_none());
    assert!(!after_new.lx.openclaw.pending_create_session);

    // /new 后先用 /model 切模型，再发首条消息 -> 此时才触发 OpenClawCreateSession；
    // SessionCreated 回执后自动 patch 选定模型并续发消息
    assert!(super::finish_openclaw_model_selection(
        &mut state,
        pane,
        crate::config::ai::ModelSelection {
            provider: "anthropic".into(),
            model: "anthropic/claude-4.5".into(),
            variant: None,
        },
    ));
    assert!(
        state.effects.is_empty(),
        "未绑定会话前切模型只暂存 model_override"
    );
    type_str(&mut state, "hello lazy create");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCreateSession { gateway_id, pane: p, agent_id, .. }
            if gateway_id == LOCAL_GATEWAY_ID && *p == pane && agent_id == "main"
    )));
    state.effects.clear();

    // SessionCreated 绑定会话，补发暂存的 model_override，并自动续发首条消息
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                attempt_id: 1,
                pane: Some(pane),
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
            }
        ))
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawPatchSession { session_key, model: Some(m), .. }
            if session_key == "agent:main:work-1" && m == "anthropic/claude-4.5"
    )));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { session_key, message, .. }
            if session_key == "agent:main:work-1" && message == "hello lazy create"
    )));
    // 结束首轮流式，恢复空闲后再测 /rename /delete /reset /compact
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:work-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: Some("ok".into()),
        })
    ));
    state.effects.clear();
    let sid = format_openclaw_session_id(LOCAL_GATEWAY_ID, "agent:main:work-1");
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
fn streaming_projection_delta_thinking_tool_plan_and_terminal() {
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
                key: "agent:main:stream-1".into(),
                session: None,
            }
        ))
    ));

    // Thinking -> Tool -> Plan -> Delta -> Replace -> Final
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ThinkingDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            delta: "Analyzing...".into(),
            snapshot: None,
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ToolEvent {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            call_id: "tc1".into(),
            name: "read".into(),
            phase: ToolPhase::Start,
            args: Some(serde_json::json!({"path": "Cargo.toml"})),
            result_text: None,
            is_error: false,
            duration_ms: None,
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ToolEvent {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            call_id: "tc1".into(),
            name: "read".into(),
            phase: ToolPhase::Result,
            args: None,
            result_text: Some("[package]".into()),
            is_error: false,
            duration_ms: Some(12),
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::PlanUpdated {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            explanation: Some("Check Cargo".into()),
            steps: vec![("Read Cargo.toml".into(), "completed".into())],
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            seq: 1,
            delta_text: "Hello ".into(),
            replace: false,
            phase_status: None,
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatDelta {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            seq: 2,
            delta_text: "Hello world!".into(),
            replace: true,
            phase_status: None,
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:stream-1".into(),
            run_id: "r1".into(),
            outcome: ChatTerminalOutcome::Final,
            usage: Some(OpenClawUsage {
                input_tokens: 120,
                output_tokens: 45,
                cache_read_tokens: 10,
                total_tokens: 165,
            }),
            final_text: None,
        })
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
                key: "agent:main:q1".into(),
                session: None,
            }
        ))
    ));

    // 空闲态同样支持 Shift+Tab (`PrevStep`) 循环，普通 Tab 不再切换发送策略。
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
        OpenClawSendMode::Steer
    );
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Queue
    );
    apply_lx_input(&mut state, LxInput::PrevStep);
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Steer
    );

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

    // 运行中 Shift+Tab (`PrevStep`) 循环：Steer -> Queue -> Interrupt -> Steer，Tab 不切换。
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Steer
    );
    apply_lx_input(&mut state, LxInput::PrevStep);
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

    // Shift+Tab 切到 Interrupt；非空输入下 Alt+↑ (RecallQueued) 也能拉回队尾
    apply_lx_input(&mut state, LxInput::PrevStep);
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
    apply_lx_input(&mut state, LxInput::RecallQueued);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "queued second edited"
    );

    // 第一轮 Final 后 FIFO 出队 "queued first"
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:q1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: None,
        })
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
    apply_lx_input(&mut state, LxInput::PrevStep); // -> Steer
    apply_lx_input(&mut state, LxInput::PrevStep); // -> Queue
    type_str(&mut state, "keep on error");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:q1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Error {
                message: "boom".into(),
                kind: None,
            },
            usage: None,
            final_text: None,
        })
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
fn automation_slash_commands_only_expose_core_12_and_passthrough_others() {
    use crate::app::state::lx::slash::{AUTOMATION_COMMANDS, openclaw_command_entries};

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
                key: "agent:main:cmd-1".into(),
                session: None,
            }
        ))
    ));

    // 纯状态 API 只返回 12 项核心 TUI 命令，不含 Gateway 动态命令，也不包含 `/models`
    let expected_cmds: Vec<SlashEntry> = AUTOMATION_COMMANDS
        .into_iter()
        .map(SlashEntry::Command)
        .collect();
    assert_eq!(openclaw_command_entries(""), expected_cmds);
    assert!(openclaw_command_entries("models").is_empty());

    // 输入 `/`：仅展示 12 项核心命令，不含 `/connect`/`/mcp` 或 `/daily-report`/`/tts`
    type_str(&mut state, "/");
    let Some(SlashPanel::Commands { items, .. }) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected commands panel");
    };
    assert_eq!(items.as_slice(), expected_cmds.as_slice());
    assert!(!items.iter().any(|i| matches!(
        i,
        SlashEntry::Command(SlashCommand::Connect | SlashCommand::Mcp)
    )));

    // `/models` 不在 `/` 结果里
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    type_str(&mut state, "/models");
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.slash.is_none(),
        "/models 不得命中命令候选面板"
    );

    // 清空后手动输入 `/status` 并回车：直接透传 Gateway
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    type_str(&mut state, "/status");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, .. } if message == "/status"
    )));

    // 未知 `/custom_cmd arg` 同样直接透传，不报 unknown command
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:cmd-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: None,
        })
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
                key: "agent:main:app-1".into(),
                session: None,
            }
        ))
    ));

    // Approval 请求与批准回投
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ApprovalRequested(OpenClawApprovalRequest {
            id: "oc-apr-42".into(),
            session_key: Some("agent:main:app-1".into()),
            agent_id: Some("main".into()),
            command: "rm -rf build".into(),
            cwd: Some("/tmp".into()),
            reason: Some("Clean".into()),
            expires_at_ms: None,
        }))
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1
    );
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResolveApproval { id, decision, .. } if id == "oc-apr-42" && decision == "allow-once"
    )));
    state.effects.clear();

    // Ask 提问请求与答案回投
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::QuestionRequested(OpenClawQuestionRequest {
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
        }))
    ));
    assert!(state.pane_anywhere(pane).expect("pane").lx.ask.is_some());
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResolveQuestion { id, answers, .. }
            if id == "oc-q-99" && *answers == serde_json::json!({ "env": ["dev"] })
    )));
    assert!(BTreeMap::<String, Vec<String>>::new().is_empty());
}

#[test]
fn first_send_clamps_title_and_ignores_bloated_derived_title() {
    use unicode_width::UnicodeWidthStr;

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
            }
        ))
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
        local_event(OpenClawEvent::SessionChanged {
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
        })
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
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:title-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: None,
        })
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
fn chat_final_renders_gateway_injected_reply_without_prior_deltas() {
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
                key: "agent:main:cmd-reply".into(),
                session: None,
            }
        ))
    ));

    // 无任何前置 ChatDelta，Gateway 直接推送单条 chat final 文本（如 /models google、/status、/help）
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:cmd-reply".into(),
            run_id: "run-gw-1".into(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: Some("Providers:\n- google (1)".into()),
        })
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.chat.request.is_busy());
    let msg = target.lx.chat.messages.last().expect("assistant msg");
    assert_eq!(msg.role, "assistant");
    assert_eq!(msg.status, "complete");
    assert_eq!(msg.text(), "Providers:\n- google (1)");
}

#[test]
fn only_model_opens_picker_and_models_passes_through() {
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
                key: "agent:main:models-1".into(),
                session: None,
            }
        ))
    ));
    state.effects.clear();

    // 1. `/model` 打开交互模型选择器且不发给 Gateway
    type_str(&mut state, "/model");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::Model(_))
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawSend { .. })),
        "/model 不得发送给 Gateway"
    );

    // 2. 裸 `/models` 不再拦截为模型选择器，直接透传给 Gateway
    apply_lx_input(&mut state, LxInput::Escape);
    state.effects.clear();
    type_str(&mut state, "/models");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        !matches!(
            state.pane_anywhere(pane).expect("pane").lx.slash,
            Some(SlashPanel::Model(_))
        ),
        "裸 /models 不得打开模型选择器"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, .. } if message == "/models"
    )));

    // 3. 带参数的 `/models google` 同样透传 Gateway
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::ChatTerminal {
            session_key: "agent:main:models-1".into(),
            run_id: String::new(),
            outcome: ChatTerminalOutcome::Final,
            usage: None,
            final_text: None,
        })
    ));
    state.effects.clear();
    type_str(&mut state, "/models google");
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawSend { message, .. } if message == "/models google"
    )));
}

#[test]
fn automation_mention_panel_isolates_openclaw_skills_mcp_and_hides_subagents() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();

    // 先在 Native 模式写入原生 Skills / MCP / Subagents 角色
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .set_mention_skills(vec![crate::skills::SkillEntry {
                name: "native-only-skill".into(),
                description: "Native skill".into(),
                path: "/tmp/native-only-skill/SKILL.md".into(),
                scope: crate::skills::SkillScope::User,
                source: crate::skills::SkillSource::Lx,
                enabled: true,
                shadowed_by: None,
            }]);
        target
            .lx
            .set_mention_mcp_servers(vec![crate::app::prompt::McpMentionEntry::new(
                "native-mcp",
                "stdio",
            )]);
        target.lx.set_mention_subagent_roles(
            crate::config::subagents::SubagentsSection::default().all_roles(),
        );
    }

    // 切到 Automation 并连接 OpenClaw
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status = OpenClawConnStatus::Connected;
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    state.effects.clear();

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CatalogLoaded {
            agents: vec![
                OpenClawAgentInfo {
                    id: "main".into(),
                    name: "Main".into(),
                    model: Some("google/gemini-3.8-flash".into()),
                    is_default: true,
                },
                OpenClawAgentInfo {
                    id: "lily".into(),
                    name: "Lily".into(),
                    model: Some("anthropic/claude-4.5".into()),
                    is_default: false,
                },
            ],
            models: Vec::new(),
            sessions: Vec::new(),
            tasks: Vec::new(),
            cron_jobs: Vec::new(),
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::SkillsLoaded {
            agent_id: "main".into(),
            skills: vec![OpenClawSkillInfo {
                name: "ego-browser".into(),
                description: "Browser automation".into(),
                file_path: Some("/home/.openclaw/skills/ego-browser/SKILL.md".into()),
                source: Some("openclaw".into()),
                eligible: true,
                disabled: false,
            }],
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::SkillsLoaded {
            agent_id: "lily".into(),
            skills: vec![OpenClawSkillInfo {
                name: "lily-research".into(),
                description: "Lily research".into(),
                file_path: Some("/home/.openclaw/skills/lily-research/SKILL.md".into()),
                source: Some("openclaw".into()),
                eligible: true,
                disabled: false,
            }],
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::McpServersLoaded {
            agent_id: None,
            from_config: true,
            servers: vec![OpenClawMcpServerInfo {
                name: "github".into(),
                detail: "MCP server".into(),
                transport: Some("stdio".into()),
                enabled: true,
            }],
        })
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::McpServersLoaded {
            agent_id: Some("main".into()),
            from_config: false,
            servers: vec![OpenClawMcpServerInfo {
                name: "github".into(),
                detail: "12 tools".into(),
                transport: None,
                enabled: true,
            }],
        })
    ));

    // Automation `@` 面板仅开放 4 个 Tab（不含 Subagents），且严禁混入原生数据
    type_str(&mut state, "@");
    assert!(
        !state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .mention_set_tab(MentionTab::Subagents),
        "Automation 模式禁止切到 Subagents Tab"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.mention_tabs(), &MentionTab::OPENCLAW_ALL);
    assert!(target.lx.mention().filtered_subagents().is_empty());
    let skill_names: Vec<&str> = target
        .lx
        .mention()
        .filtered_skills()
        .into_iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(skill_names, vec!["ego-browser"]);
    let mcp_entries: Vec<(&str, &str)> = target
        .lx
        .mention()
        .filtered_mcp_servers()
        .into_iter()
        .map(|s| (s.name.as_str(), s.detail.as_str()))
        .collect();
    assert_eq!(mcp_entries, vec![("github", "12 tools")]);

    // 切换 Agent 到 lily：发射 OpenClawRefreshMentionCatalog 并切换 Skills 到 lily
    state.effects.clear();
    set_openclaw_agent(&mut state, pane, "lily".into());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshMentionCatalog { gateway_id, agent_id: Some(a) }
            if gateway_id == LOCAL_GATEWAY_ID && a == "lily"
    )));
    let lily_skills: Vec<&str> = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .mention()
        .filtered_skills()
        .into_iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(lily_skills, vec!["lily-research"]);

    // 切回 Native：恢复全部 5 个 Tab 且原生 Skills / MCP / Subagents 角色完好无损
    set_lx_entry(&mut state, pane, LxEntry::Native);
    let native_target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(native_target.lx.mention_tabs(), &MentionTab::ALL);
    let native_skills: Vec<&str> = native_target
        .lx
        .mention()
        .filtered_skills()
        .into_iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(native_skills, vec!["native-only-skill"]);
    let native_mcp: Vec<&str> = native_target
        .lx
        .mention()
        .filtered_mcp_servers()
        .into_iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(native_mcp, vec!["native-mcp"]);
    let native_roles: Vec<String> = native_target
        .lx
        .mention()
        .filtered_subagents()
        .into_iter()
        .map(|item| item.reference_target())
        .collect();
    assert_eq!(
        native_roles,
        vec!["explorer", "executor", "monitor", "reviewer"]
    );
}

#[test]
fn outgoing_message_rewrites_refer_skill_and_mcp_while_keeping_local_chips() {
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
                key: "agent:main:mentions-1".into(),
                session: None,
            }
        ))
    ));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::SkillsLoaded {
            agent_id: "main".into(),
            skills: vec![OpenClawSkillInfo {
                name: "ego-browser".into(),
                description: "Browser".into(),
                file_path: Some("/home/.openclaw/skills/ego-browser/SKILL.md".into()),
                source: Some("openclaw".into()),
                eligible: true,
                disabled: false,
            }],
        })
    ));
    state.effects.clear();

    let raw_prompt = "Use @[refer-skill](/home/.openclaw/skills/ego-browser/SKILL.md) with @[refer-mcp](github) and @[refer-subagent](lily) on @[refer-file](src/main.rs)";
    type_str(&mut state, raw_prompt);
    apply_lx_input(&mut state, LxInput::Enter);

    // 本地用户消息保留原始 @[refer-*] 芯片语法
    let target = state.pane_anywhere(pane).expect("pane");
    let user_msg = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.role == "user")
        .expect("user message");
    assert_eq!(user_msg.text(), raw_prompt);

    // 发送到 Gateway 的 message 仅翻译 skill/mcp，其余本地芯片（含 file/subagent）保持原样
    let sent = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::OpenClawSend { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .expect("OpenClawSend effect");
    assert_eq!(
        sent,
        "Use skill \"ego-browser\" (/home/.openclaw/skills/ego-browser/SKILL.md) with MCP server \"github\" and @[refer-subagent](lily) on @[refer-file](src/main.rs)"
    );
}
mod history;
mod multi_host;
mod regression;
mod review_fixes;
mod tasks;
