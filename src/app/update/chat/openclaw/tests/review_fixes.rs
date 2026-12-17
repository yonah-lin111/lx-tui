//! OpenClaw / Automation 评审修复回归测试（P1-2 / P1-3 / P1-4 / P2-3 / P2-4 / P2-5 / P2-12 / P3-3）。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::overlay::{OpenClawTasksDialog, Overlay};
use crate::app::state::{
    AppState, OpenClawTaskTab, SlashCommand, SlashPanel, format_openclaw_session_id,
};
use crate::app::toast::ToastKind;
use crate::app::update::{apply_lx_input, apply_slash_command, handle_openclaw_event};
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile};
use crate::openclaw::{
    OpenClawConnStatus, OpenClawDisconnectReason, OpenClawEvent, OpenClawRpcResult,
};
use crate::ui::text;

use super::super::tests::{automation_state, gw_event, local_event};

fn type_str(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn openclaw_toast_escalates_to_global_above_modal_and_stays_in_pane_without_modal() {
    let (mut state, pane) = automation_state();
    state.overlay = Some(Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        pane,
        OpenClawTaskTab::Tasks,
    )));
    super::super::show_openclaw_toast(&mut state, pane, ToastKind::Danger, "rpc failed");
    let global = state.toast.as_ref().expect("global toast");
    assert_eq!(global.message, "rpc failed");
    assert!(global.anchor.is_none(), "模态下必须升为全局顶部 toast");
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_none(),
        "模态打开时不得写入被遮挡的窗格 toast"
    );

    state.overlay = None;
    state.toast = None;
    super::super::show_openclaw_toast(&mut state, pane, ToastKind::Default, "pane toast");
    let pane_toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("pane toast");
    assert_eq!(pane_toast.message, "pane toast");
    assert!(state.toast.is_none());
}

#[test]
fn rpc_failure_without_bound_pane_falls_back_to_tasks_modal_source_and_focused_automation() {
    let (mut state, pane) = automation_state();
    state.overlay = Some(Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        pane,
        OpenClawTaskTab::Tasks,
    )));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane: None,
            op: "tasks.cancel".into(),
            session_key: None,
            attempt_id: None,
            message: "cancel failed".into(),
        }))
    ));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some("cancel failed"),
        "Tasks 模态跨主机失败必须回投到源窗格（经全局 toast 呈现）"
    );

    state.overlay = None;
    state.toast = None;
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane: None,
            op: "sessions.patch".into(),
            session_key: Some("agent:unbound:gone".into()),
            attempt_id: None,
            message: "patch failed".into(),
        }))
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == "patch failed"),
        "未绑定会话的失败必须回退到聚焦 Automation 窗格"
    );
}

#[test]
fn removed_gateway_is_excluded_from_ordering_and_reconciled_out_of_panes() {
    let (mut state, pane) = automation_state();
    state.openclaw_config = state.openclaw_config.clone().normalize();
    state.openclaw_config.gateways.push(OpenClawGatewayProfile {
        id: "lab-mac".into(),
        name: "Lab Mac mini".into(),
        enabled: true,
        gateway_url: "ws://192.168.1.50:18789".into(),
        auth_token: "tok".into(),
        device_token: String::new(),
        default_agent: "coder".into(),
        allow_empty_token: false,
    });
    state.openclaw.ensure_gateway("lab-mac").status = OpenClawConnStatus::Connected;
    crate::app::update::set_openclaw_target(&mut state, pane, "lab-mac", "coder");
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some(format_openclaw_session_id(
            "lab-mac",
            "agent:coder:remote-9",
        ));
    }

    assert!(
        state
            .openclaw
            .ordered_gateway_ids(&state.openclaw_config)
            .contains(&"lab-mac".to_string())
    );

    // 删除主机并模拟热重载后的 prune + reconcile。
    state
        .openclaw_config
        .gateways
        .retain(|profile| profile.id != "lab-mac");
    state
        .openclaw
        .prune_unconfigured_gateways(&state.openclaw_config);
    super::super::reconcile_removed_openclaw_gateways(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.openclaw.selected_gateway, LOCAL_GATEWAY_ID);
    assert_eq!(target.lx.openclaw.selected_agent, "main");
    assert!(
        target.lx.chat.session_id.is_none(),
        "绑定已删除主机的会话视图必须清空，不能回落成本机会话"
    );
    assert!(
        !state
            .openclaw
            .ordered_gateway_ids(&state.openclaw_config)
            .contains(&"lab-mac".to_string())
    );
    assert!(
        state.openclaw.gateway("lab-mac").is_none(),
        "已删除主机的运行态不得复活"
    );

    // 迟到的已删除主机事件必须被忽略，不得通过 ensure_gateway 复活。
    assert!(!handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                server_version: None,
                policy: Default::default(),
            }
        )
    ));
    assert!(state.openclaw.gateway("lab-mac").is_none());
}

#[test]
fn lazy_create_clears_input_and_isolates_stale_attempts() {
    let (mut state, pane) = automation_state();
    type_str(&mut state, "first draft");
    apply_lx_input(&mut state, LxInput::Enter);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.input.is_empty(), "懒创建必须立即清空输入框");
    let attempt_id = target
        .lx
        .openclaw
        .pending_create_attempt_id
        .expect("attempt id");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCreateSession { attempt_id: id, .. } if *id == attempt_id
    )));

    // 迟到的旧 attempt 成功回执不得劫持当前创建流程。
    let _ = handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                pane: Some(pane),
                key: "agent:main:stale".into(),
                session: None,
                attempt_id: attempt_id + 1,
            },
        )),
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.chat.session_id.is_none());
    assert!(target.lx.openclaw.pending_create_session);

    // 旧 attempt 的失败回执同样不得清空当前 pending prompt。
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane: Some(pane),
            op: "sessions.create".into(),
            session_key: None,
            attempt_id: Some(attempt_id + 1),
            message: "stale failure".into(),
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.openclaw.pending_create_session);
    assert!(target.lx.openclaw.pending_create_prompt.is_some());

    // 当前 attempt 的失败回执才恢复草稿并退出 Committing。
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane: Some(pane),
            op: "sessions.create".into(),
            session_key: None,
            attempt_id: Some(attempt_id),
            message: "create failed".into(),
        }))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.openclaw.pending_create_session);
    assert_eq!(target.lx.input, "first draft");
}

#[test]
fn resume_host_panel_uses_live_connection_state_and_refreshes_on_connection_changed() {
    let (mut state, pane) = automation_state();
    state.openclaw_config = state.openclaw_config.clone().normalize();
    state.openclaw_config.gateways.push(OpenClawGatewayProfile {
        id: "lab-mac".into(),
        name: "Lab Mac mini".into(),
        enabled: true,
        gateway_url: "ws://192.168.1.50:18789".into(),
        auth_token: "tok".into(),
        device_token: String::new(),
        default_agent: "coder".into(),
        allow_empty_token: false,
    });
    state.openclaw.ensure_gateway("lab-mac").status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NetworkError {
            detail: "offline".into(),
        });
    assert!(super::super::session::open_openclaw_resume_hosts(
        &mut state, pane, None
    ));
    {
        let Some(SlashPanel::OpenClawResumeHost(panel)) =
            state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
        else {
            panic!("expected resume host panel");
        };
        let entry = panel
            .entries
            .iter()
            .find(|entry| entry.gateway_id == "lab-mac")
            .expect("lab entry");
        assert!(!entry.connected);
    }

    // 主机在面板打开后连上：ConnectionChanged 必须刷新快照。
    state.openclaw.ensure_gateway("lab-mac").status = OpenClawConnStatus::Connected;
    assert!(handle_openclaw_event(
        &mut state,
        gw_event(
            "lab-mac",
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                server_version: None,
                policy: Default::default(),
            }
        )
    ));
    {
        let Some(SlashPanel::OpenClawResumeHost(panel)) =
            state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
        else {
            panic!("expected resume host panel");
        };
        let entry = panel
            .entries
            .iter()
            .find(|entry| entry.gateway_id == "lab-mac")
            .expect("lab entry");
        assert!(entry.connected, "ConnectionChanged 必须实时刷新 connected");
        assert_eq!(entry.status_tag, text::OPENCLAW_HOST_STATUS_CONNECTED);
    }
    {
        let Some(SlashPanel::OpenClawResumeHost(panel)) = state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .slash
            .as_mut()
        else {
            panic!("expected resume host panel");
        };
        let entry = panel
            .entries
            .iter_mut()
            .find(|entry| entry.gateway_id == "lab-mac")
            .expect("lab entry");
        entry.connected = false; // 模拟 UI 尚未消费刷新时的过期快照
        entry.status_tag = text::OPENCLAW_HOST_STATUS_OFFLINE;
        let lab_index = panel
            .filtered
            .iter()
            .position(|index| {
                panel
                    .entries
                    .get(*index)
                    .is_some_and(|e| e.gateway_id == "lab-mac")
            })
            .expect("lab filtered index");
        panel.window = crate::app::state::PanelWindow::new(lab_index);
    }
    assert!(
        super::super::super::slash::apply_slash_enter(&mut state, pane),
        "实时已连接时回车必须放行"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawListSessions { gateway_id, .. } if gateway_id == "lab-mac"
    )));
}

#[test]
fn session_loading_blocks_reset_compact_fork_and_model_commands() {
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;

    for command in [
        SlashCommand::Reset,
        SlashCommand::Compact,
        SlashCommand::Fork,
        SlashCommand::Model,
    ] {
        assert!(apply_slash_command(&mut state, pane, command));
    }
    assert!(!state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawResetSession { .. }
            | Effect::OpenClawCompactSession { .. }
            | Effect::OpenClawForkSession { .. }
            | Effect::OpenClawPatchSession { .. }
    )));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.slash.is_none()
            || matches!(
                state.pane_anywhere(pane).expect("pane").lx.slash.as_ref(),
                Some(SlashPanel::Commands { .. })
            ),
        "加载中不得打开 /model 或 /fork 二级面板"
    );
}

#[test]
fn deleted_session_event_refills_pending_delete_draft_once() {
    let (mut state, pane) = automation_state();
    let session_key = "agent:main:to-delete";
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some(format_openclaw_session_id(LOCAL_GATEWAY_ID, session_key));
        target.lx.openclaw.pending_delete_refill =
            Some((session_key.to_string(), "rewind me".into()));
    }
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::SessionChanged {
            session_key: session_key.into(),
            reason: Some("deleted".into()),
            row: None,
            deleted: true,
        })
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "rewind me");
    assert!(target.lx.chat.session_id.is_none());
    assert!(target.lx.openclaw.pending_delete_refill.is_none());
}

#[test]
fn modal_overlay_prevents_notice_from_being_swallowed_as_active_view() {
    let (mut state, pane) = automation_state();
    state.app_focused = true;
    state.focused = crate::app::state::FocusedContainer::Panes;
    let session_key = "agent:main:active-notice";
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some(format_openclaw_session_id(LOCAL_GATEWAY_ID, session_key));
    }
    state.overlay = Some(Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        pane,
        OpenClawTaskTab::Tasks,
    )));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "job-modal".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("finished under modal".into()),
            job_name: Some("Modal Job".into()),
            session_key: Some(session_key.into()),
            next_run_at_ms: None,
        })
    ));
    assert_eq!(
        state.openclaw_notices.len(),
        1,
        "模态遮挡会话时不得静默吞掉 Notice"
    );
}

#[test]
fn shift_tab_does_not_cycle_send_mode_while_input_panel_is_open() {
    let (mut state, pane) = automation_state();
    type_str(&mut state, "/");
    let before = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .send_mode;
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_some());
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        before,
        "斜杠面板打开时 Shift+Tab 不得穿透切换 Send Mode"
    );

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
    }
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        before.next()
    );
}

#[test]
fn empty_device_token_event_clears_memory_and_queues_disk_clear() {
    let (mut state, _pane) = automation_state();
    state.openclaw_config = state.openclaw_config.clone().normalize();
    if let Some(profile) = state.openclaw_config.gateway_mut(LOCAL_GATEWAY_ID) {
        profile.device_token = "stale-token".into();
    }
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::DeviceTokenIssued {
            device_token: String::new(),
        })
    ));
    assert!(
        state
            .openclaw_config
            .gateway(LOCAL_GATEWAY_ID)
            .is_some_and(|profile| profile.device_token.is_empty())
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::PersistOpenClawDeviceToken { gateway_id, device_token }
            if gateway_id == LOCAL_GATEWAY_ID && device_token.is_empty()
    )));
}
