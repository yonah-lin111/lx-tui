//! OpenClaw 多主机连接路由、分组 `/agent` 切换、跨主机 `/resume` 与远程附件失败回滚单元测试。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{
    AppState, Direction, LxEntry, PaneView, RequestState, SlashCommand, SlashPanel,
    format_openclaw_session_id,
};
use crate::app::toast::ToastKind;
use crate::app::update::{
    apply_lx_input, apply_slash_command, handle_openclaw_event, on_openclaw_remote_attachment_note,
    on_openclaw_remote_attachment_rejected, set_lx_entry,
};
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile};
use crate::openclaw::{
    ChatTerminalOutcome, OpenClawAgentInfo, OpenClawConnStatus, OpenClawDisconnectReason,
    OpenClawEvent, OpenClawHistoryMessage, OpenClawHistoryPage, OpenClawRpcResult,
    OpenClawSessionRow,
};
use crate::tiling::PaneId;
use crate::ui::text;

use super::super::tests::gw_event;

fn dual_host_state() -> (AppState, PaneId) {
    let mut state = AppState::demo_lx();
    state.openclaw_config.gateways = vec![
        OpenClawGatewayProfile {
            id: LOCAL_GATEWAY_ID.into(),
            name: "Local".into(),
            enabled: true,
            gateway_url: "ws://127.0.0.1:18789".into(),
            auth_token: "tok-local".into(),
            device_token: String::new(),
            default_agent: "main".into(),
            allow_empty_token: false,
        },
        OpenClawGatewayProfile {
            id: "lab-mac".into(),
            name: "Lab Mac mini".into(),
            enabled: true,
            gateway_url: "ws://192.168.1.50:18789".into(),
            auth_token: "tok-lab".into(),
            device_token: String::new(),
            default_agent: "coder".into(),
            allow_empty_token: false,
        },
    ];
    {
        let local = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        local.status = OpenClawConnStatus::Connected;
        local.agents = vec![OpenClawAgentInfo {
            id: "main".into(),
            name: "Main".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: true,
        }];
    }
    {
        let lab = state.openclaw.ensure_gateway("lab-mac");
        lab.status = OpenClawConnStatus::Connected;
        lab.agents = vec![
            OpenClawAgentInfo {
                id: "coder".into(),
                name: "Coder".into(),
                model: Some("anthropic/claude-4.5".into()),
                is_default: true,
            },
            OpenClawAgentInfo {
                id: "reviewer".into(),
                name: "Reviewer".into(),
                model: None,
                is_default: false,
            },
        ];
    }
    let pane = state.active_tab().layout.focus();
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    state.effects.clear();
    (state, pane)
}

fn type_str(state: &mut AppState, s: &str) {
    for ch in s.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn dual_host_identical_session_keys_have_zero_cross_talk() {
    let (mut state, pane_local) = dual_host_state();
    let pane_lab = state
        .active_tab_mut()
        .split_pane(pane_local, Direction::Horizontal)
        .expect("split pane");
    if let Some(p) = state.pane_mut_anywhere(pane_lab) {
        p.view = PaneView::Lx;
    }
    set_lx_entry(&mut state, pane_lab, LxEntry::Automation);
    crate::app::update::set_openclaw_target(&mut state, pane_lab, "lab-mac", "coder");
    state.effects.clear();

    // 两个窗格分别绑定不同主机的同名 sessionKey: `agent:main:main`
    if let Some(p) = state.pane_mut_anywhere(pane_local) {
        p.lx.chat.session_id = Some(format_openclaw_session_id(
            LOCAL_GATEWAY_ID,
            "agent:main:main",
        ));
    }
    if let Some(p) = state.pane_mut_anywhere(pane_lab) {
        p.lx.chat.session_id = Some(format_openclaw_session_id("lab-mac", "agent:main:main"));
    }

    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            LOCAL_GATEWAY_ID,
            OpenClawEvent::ChatDelta {
                session_key: "agent:main:main".into(),
                run_id: "r-local".into(),
                seq: 1,
                delta_text: "From local host".into(),
                replace: false,
                phase_status: None,
            }
        )
    ));
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::ChatDelta {
                session_key: "agent:main:main".into(),
                run_id: "r-lab".into(),
                seq: 1,
                delta_text: "From lab host".into(),
                replace: false,
                phase_status: None,
            }
        )
    ));

    let local_msgs = &state
        .pane_anywhere(pane_local)
        .expect("p1")
        .lx
        .chat
        .messages;
    let lab_msgs = &state.pane_anywhere(pane_lab).expect("p2").lx.chat.messages;
    assert_eq!(local_msgs.len(), 1);
    assert_eq!(local_msgs[0].text(), "From local host");
    assert_eq!(lab_msgs.len(), 1);
    assert_eq!(lab_msgs[0].text(), "From lab host");

    // 仅 lab-mac 结束不影响 local 的流状态
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::ChatTerminal {
                session_key: "agent:main:main".into(),
                run_id: "r-lab".into(),
                outcome: ChatTerminalOutcome::Final,
                usage: None,
                final_text: None,
            }
        )
    ));
    assert!(
        state
            .pane_anywhere(pane_local)
            .expect("p1")
            .lx
            .chat
            .request
            .is_busy()
    );
    assert!(
        !state
            .pane_anywhere(pane_lab)
            .expect("p2")
            .lx
            .chat
            .request
            .is_busy()
    );
}

#[test]
fn grouped_agent_picker_fuzzy_filters_and_switches_host_atomically() {
    let (mut state, pane) = dual_host_state();
    // 预设一段现有草稿，Esc 未输入过滤词时保留；输入过滤词再 Enter 后清空搜索词并一步切换。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "keep draft".into();
    assert!(crate::app::update::open_agent_picker(&mut state, pane));
    let Some(SlashPanel::OpenClawAgent(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected OpenClawAgent panel");
    };
    assert_eq!(panel.all_entries.len(), 3);
    assert_eq!(panel.all_entries[0].gateway_id, LOCAL_GATEWAY_ID);
    assert_eq!(panel.all_entries[1].gateway_id, "lab-mac");
    assert_eq!(panel.all_entries[2].gateway_id, "lab-mac");

    // Esc（query 为空）保留既有草稿
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert_eq!(target.lx.input, "keep draft");

    // 重新通过 `/agent` 打开，按主机名或 Agent 名模糊过滤
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Agent));
    type_str(&mut state, "lab coder");
    let Some(SlashPanel::OpenClawAgent(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected OpenClawAgent panel");
    };
    assert_eq!(panel.filtered.len(), 1);
    let active = panel.active_entry().expect("active entry");
    assert_eq!(active.gateway_id, "lab-mac");
    assert_eq!(active.agent.id, "coder");

    // 回车一步切换 `(gateway_id, agent_id)` 并刷新该主机 Mention 目录
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Enter);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert_eq!(target.lx.input, "");
    assert_eq!(target.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(target.lx.openclaw.selected_agent, "coder");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshMentionCatalog { gateway_id, agent_id: Some(a) }
            if gateway_id == "lab-mac" && a == "coder"
    )));
}

#[test]
fn device_token_issued_updates_config_and_emits_persist_effect() {
    let (mut state, _) = dual_host_state();
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::DeviceTokenIssued {
                device_token: "dt-lab-secret-123".into(),
            }
        )
    ));
    assert_eq!(
        state
            .openclaw_config
            .gateway("lab-mac")
            .expect("lab profile")
            .device_token,
        "dt-lab-secret-123"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::PersistOpenClawDeviceToken { gateway_id, device_token }
            if gateway_id == "lab-mac" && device_token == "dt-lab-secret-123"
    )));

    // 重复投递相同 device_token 时不重复写盘
    state.effects.clear();
    assert!(!handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::DeviceTokenIssued {
                device_token: "dt-lab-secret-123".into(),
            }
        )
    ));
    assert!(state.effects.is_empty());
}

#[test]
fn cross_host_resume_selects_host_first_omits_host_prefix_and_switches_atomically() {
    let (mut state, pane) = dual_host_state();
    // 再加一台离线已启用主机与一台已禁用主机，验证第一级展示规则与离线拦截
    state.openclaw_config.gateways.push(OpenClawGatewayProfile {
        id: "offline-box".into(),
        name: "Offline Box".into(),
        enabled: true,
        gateway_url: "ws://192.168.1.99:18789".into(),
        auth_token: "tok".into(),
        device_token: String::new(),
        default_agent: String::new(),
        allow_empty_token: false,
    });
    state.openclaw_config.gateways.push(OpenClawGatewayProfile {
        id: "disabled-box".into(),
        name: "Disabled Box".into(),
        enabled: false,
        gateway_url: "ws://192.168.1.100:18789".into(),
        auth_token: "tok".into(),
        device_token: String::new(),
        default_agent: String::new(),
        allow_empty_token: false,
    });
    state.openclaw.ensure_gateway("offline-box").status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired {
            request_id: Some("req-1".into()),
            device_id: "dev-1".into(),
            message: "pairing".into(),
        });

    // 1. `/resume` 打开第一级 OpenClaw 选择面板：列出全部已启用主机（跳过 disabled），带 IP:Port 与状态
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Resume));
    assert!(state.effects.is_empty());
    let Some(SlashPanel::OpenClawResumeHost(host_panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected OpenClawResumeHost panel");
    };
    assert_eq!(host_panel.entries.len(), 3);
    assert_eq!(host_panel.entries[0].gateway_id, LOCAL_GATEWAY_ID);
    assert_eq!(host_panel.entries[0].address, "127.0.0.1:18789");
    assert_eq!(host_panel.entries[0].status_tag, "connected");
    assert_eq!(host_panel.entries[1].gateway_id, "lab-mac");
    assert_eq!(host_panel.entries[1].address, "192.168.1.50:18789");
    assert_eq!(host_panel.entries[1].status_tag, "connected");
    assert_eq!(host_panel.entries[2].gateway_id, "offline-box");
    assert_eq!(host_panel.entries[2].address, "192.168.1.99:18789");
    assert_eq!(host_panel.entries[2].status_tag, "pairing");

    // 2. 输入 IP 片段模糊过滤出 pairing 主机并回车 -> 保留在第一级并弹出窗格内警告 toast
    for ch in "1.99".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::OpenClawResumeHost(_))
    ));
    assert!(state.effects.is_empty());
    let toast_msg = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .map(|t| t.message.clone())
        .unwrap_or_default();
    assert!(toast_msg.contains("192.168.1.99:18789"), "{toast_msg}");
    assert!(toast_msg.contains("pairing"), "{toast_msg}");

    // 3. 改按 IP 过滤出 lab-mac（192.168.1.50）并回车 -> 进入第二级 History 且仅查询 lab-mac
    for _ in 0..4 {
        apply_lx_input(&mut state, LxInput::Backspace);
    }
    for ch in "1.50".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.pane_anywhere(pane).expect("pane").lx.input.is_empty());
    assert_eq!(state.effects.len(), 1);
    assert!(matches!(
        &state.effects[0],
        Effect::OpenClawListSessions { gateway_id, pane: p, agent_id: None }
            if gateway_id == "lab-mac" && *p == pane
    ));
    state.effects.clear();

    // 4. 来自其它主机（local）的 SessionsListed 不得污染当前 lab-mac 会话列表
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            LOCAL_GATEWAY_ID,
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionsListed {
                pane: Some(pane),
                sessions: vec![OpenClawSessionRow {
                    key: "agent:main:s-local".into(),
                    session_id: None,
                    agent_id: Some("main".into()),
                    label: Some("Local task".into()),
                    derived_title: None,
                    last_message: None,
                    updated_at_ms: Some(1_000),
                    has_active_run: false,
                    active_run_ids: Vec::new(),
                    spawned_by: None,
                    model: None,
                }],
            })
        )
    ));
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::History(ref h)) if h.loading && h.entries.is_empty()
    ));

    // 5. 收到 lab-mac 回执 -> 结束 loading，标题不含 OpenClaw 主机名，仅保留 `<agent_id>: <title>`
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionsListed {
                pane: Some(pane),
                sessions: vec![OpenClawSessionRow {
                    key: "agent:coder:s-lab".into(),
                    session_id: None,
                    agent_id: Some("coder".into()),
                    label: Some("Remote build".into()),
                    derived_title: None,
                    last_message: None,
                    updated_at_ms: Some(2_000),
                    has_active_run: false,
                    active_run_ids: Vec::new(),
                    spawned_by: None,
                    model: None,
                }],
            })
        )
    ));
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected history panel");
    };
    assert!(!panel.loading);
    assert_eq!(panel.entries.len(), 1);
    assert_eq!(
        panel.entries[0].session_id,
        "openclaw:lab-mac:agent:coder:s-lab"
    );
    assert_eq!(panel.entries[0].title, "coder: Remote build");
    assert!(!panel.entries[0].title.contains("Lab Mac mini"));

    // 6. 第二级按 Esc 退回第一级 OpenClaw 主机面板并高亮刚才查看的 lab-mac；第一级再按 Esc 关闭面板
    apply_lx_input(&mut state, LxInput::Escape);
    let Some(SlashPanel::OpenClawResumeHost(back_panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected Esc from History to return to OpenClawResumeHost");
    };
    assert_eq!(
        back_panel.active_entry().map(|e| e.gateway_id.as_str()),
        Some("lab-mac")
    );
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());

    // 7. 再次 `/resume` -> 选 lab-mac -> 回执 -> 选中会话回车，原子切换到 (lab-mac, coder)
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Resume));
    apply_lx_input(&mut state, LxInput::Down); // local -> lab-mac
    apply_lx_input(&mut state, LxInput::Enter);
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionsListed {
                pane: Some(pane),
                sessions: vec![OpenClawSessionRow {
                    key: "agent:coder:s-lab".into(),
                    session_id: None,
                    agent_id: Some("coder".into()),
                    label: Some("Remote build".into()),
                    derived_title: None,
                    last_message: None,
                    updated_at_ms: Some(2_000),
                    has_active_run: false,
                    active_run_ids: Vec::new(),
                    spawned_by: None,
                    model: None,
                }],
            })
        )
    ));

    // 选中 lab-mac 会话回车 -> 原子挂起，HistoryLoaded 成功后切换到 (lab-mac, coder)
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_gateway,
        LOCAL_GATEWAY_ID
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { gateway_id, session_key, .. }
            if gateway_id == "lab-mac" && session_key == "agent:coder:s-lab"
    )));

    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
                pane: Some(pane),
                silent: false,
                page: OpenClawHistoryPage {
                    session_key: "agent:coder:s-lab".into(),
                    messages: vec![OpenClawHistoryMessage {
                        id: "u1".into(),
                        entry_id: Some("e1".into()),
                        seq: Some(1),
                        role: "user".into(),
                        timestamp_ms: Some(100),
                        kind: "user".into(),
                        text: "Build remotely".into(),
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
                },
            })
        )
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(target.lx.openclaw.selected_agent, "coder");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some("openclaw:lab-mac:agent:coder:s-lab")
    );

    // 验证 Notice/缺省会话回退新建会话 (`pending_load_fallback_create = true` + not found)
    state.effects.clear();
    crate::app::update::chat::openclaw_tasks::open_session_in_automation_pane(
        &mut state,
        pane,
        "lab-mac",
        "agent:reviewer:gone",
        Some("reviewer"),
        true,
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            gateway_id,
            session_key,
            fallback_new_session_on_missing: true,
            ..
        } if gateway_id == "lab-mac" && session_key == "agent:reviewer:gone"
    )));
    state.effects.clear();

    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                attempt_id: None,
                pane: Some(pane),
                op: "chat.history".into(),
                session_key: Some("agent:reviewer:gone".into()),
                message: "Session not found".into(),
            })
        )
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(target.lx.openclaw.selected_agent, "reviewer");
    assert!(target.lx.chat.session_id.is_none());
    assert!(!target.lx.openclaw.pending_create_session);
    assert!(
        target
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == text::OPENCLAW_MISSING_SESSION_NEW)
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawCreateSession { .. })),
        "缺失会话降级只切到空白新会话视图，发消息时再建远端会话"
    );

    // 真正发送首条消息时才在 lab-mac / reviewer 下触发 OpenClawCreateSession
    for ch in "start fresh".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCreateSession { gateway_id, pane: p, agent_id, .. }
            if gateway_id == "lab-mac" && *p == pane && agent_id == "reviewer"
    )));
}

#[test]
fn remote_attachment_rejected_rolls_back_optimistic_turn_and_restores_draft() {
    let (mut state, pane) = dual_host_state();
    crate::app::update::set_openclaw_target(&mut state, pane, "lab-mac", "coder");
    assert!(super::super::session::new_openclaw_session(
        &mut state, pane
    ));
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
        gw_event(
            "lab-mac",
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated {
                attempt_id: 1,
                pane: Some(pane),
                key: "agent:coder:remote-1".into(),
                session: None,
            })
        )
    ));
    state.effects.clear();

    let draft = "Inspect @[refer-file](/tmp/too-big.bin)";
    type_str(&mut state, draft);
    apply_lx_input(&mut state, LxInput::Enter);

    // 乐观消息已入队且输入清空
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .messages
            .len(),
        2
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.input.is_empty());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .request
            .is_busy()
    );

    // 远程附件被拦截回滚：清掉乐观 user/assistant 消息、恢复草稿、回到 Idle 并弹 Danger Toast
    assert!(on_openclaw_remote_attachment_rejected(
        &mut state,
        pane,
        draft.to_string(),
        "too-big.bin exceeds remote limit".to_string(),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.chat.messages.is_empty(), "乐观消息必须回滚");
    assert_eq!(target.lx.chat.request, RequestState::Idle);
    assert!(!target.lx.chat.status.streaming);
    assert_eq!(target.lx.input, draft, "原草稿必须无损还原");
    assert!(target.lx.toast.as_ref().is_some_and(|t| {
        t.kind == ToastKind::Danger && t.message.contains("exceeds remote limit")
    }));

    // 远程附件自动压缩通知 Toast
    assert!(on_openclaw_remote_attachment_note(
        &mut state,
        pane,
        "Compressed 1 oversized image for remote send".to_string(),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.toast.as_ref().is_some_and(|t| {
        t.kind == ToastKind::Default && t.message.contains("Compressed 1 oversized image")
    }));
}
