//! OpenClaw 3 标签 `/tasks` 面板、全模式焦点感知 Notice 队列与跨主机跳转单元测试。

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::{
    AppState, LxEntry, MAX_OPENCLAW_NOTICES, OpenClawNoticeKind, OpenClawTaskScope,
    OpenClawTaskTab, SlashCommand,
};
use crate::app::toast::ToastKind;
use crate::app::update::{
    apply_overlay_key, apply_slash_command, clear_all_notices, dismiss_notice_by_id,
    handle_openclaw_event, open_notice_by_id, open_openclaw_notice_modal, set_lx_entry,
};
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile};
use crate::openclaw::{
    GatewayOpenClawEvent, OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob,
    OpenClawDisconnectReason, OpenClawEvent, OpenClawHistoryPage, OpenClawRpcResult,
    OpenClawTaskRow,
};
use crate::ui::text;

use super::super::tests::{automation_state, local_event};

#[test]
fn focus_aware_notice_routing_queues_across_modes_and_dedups_active_session() {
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
                key: "agent:main:active-1".into(),
                session: None,
            }
        ))
    ));
    state.effects.clear();

    // 1. 应用在焦 + 正停在目标会话内 -> 静默同步历史，不入 Notice 队列
    state.app_focused = true;
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "job-1".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("Drink water now!".into()),
            job_name: Some("Hydration".into()),
            session_key: Some("agent:main:active-1".into()),
            next_run_at_ms: None,
        })
    ));
    assert!(state.openclaw_notices.is_empty(), "同会话不入 Notice 队列");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, silent: false, .. } if session_key == "agent:main:active-1"
    )));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SendDesktopNotification { .. }))
    );

    // 2. 外层多窗格工作区宿主（standalone_lx = false）在焦 + 切到 Native 模式 -> 记未读且入队 Notice（最新在前）
    set_lx_entry(&mut state, pane, LxEntry::Native);
    state.effects.clear();
    let full_multiline_body = "  Line 1: first line\nLine 2: second line with details  ";
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "job-host".into(),
            action: "finished".into(),
            status: Some("timeout".into()),
            summary: Some(full_multiline_body.into()),
            job_name: Some("HostCron".into()),
            session_key: Some("agent:lily:host-1".into()),
            next_run_at_ms: None,
        })
    ));
    assert_eq!(state.openclaw_notices.len(), 1, "工作区模式同样收纳 Notice");
    let notice0 = &state.openclaw_notices[0];
    assert_eq!(notice0.kind, OpenClawNoticeKind::CronFailed);
    assert_eq!(notice0.gateway_id, LOCAL_GATEWAY_ID);
    assert_eq!(notice0.gateway_name, "Local");
    assert_eq!(notice0.title, "HostCron");
    assert_eq!(
        notice0.body, full_multiline_body,
        "完整原文不得做截断或去空白"
    );
    assert!(notice0.has_target_session);
    assert_eq!(notice0.session_key.as_deref(), Some("agent:lily:host-1"));
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:lily:host-1"),
        Some(&1)
    );

    // 3. 独立单窗口 lx（standalone_lx = true）在焦 -> 同样头插队列并保留历史条目
    state.standalone_lx = true;
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "job-2".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("Stand up and stretch!".into()),
            job_name: Some("Break".into()),
            session_key: Some("agent:lily:remind-2".into()),
            next_run_at_ms: None,
        })
    ));
    assert_eq!(state.openclaw_notices.len(), 2);
    assert_eq!(state.openclaw_notices[0].title, "Break");
    assert_eq!(
        state.openclaw_notices[0].kind,
        OpenClawNoticeKind::CronFinished
    );
    assert_eq!(state.openclaw_notices[1].title, "HostCron");
    let break_id = state.openclaw_notices[0].id;

    // 打开该 Notice -> 移除并减数、切回 Automation、加载目标会话、清除未读
    assert!(open_notice_by_id(&mut state, Some(pane), break_id));
    assert_eq!(state.openclaw_notices.len(), 1);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.entry,
        LxEntry::Automation
    );
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:lily:remind-2"),
        None,
        "打开后清除未读"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            session_key,
            silent: false,
            fallback_new_session_on_missing: true,
            ..
        } if session_key == "agent:lily:remind-2"
    )));
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
            pane: Some(pane),
            silent: false,
            page: OpenClawHistoryPage {
                session_key: "agent:lily:remind-2".into(),
                messages: Vec::new(),
                in_flight_run: None,
                model: None,
                context_tokens: None,
                context_window: None,
                has_more: false,
            },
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
        Some("openclaw:local:agent:lily:remind-2")
    );

    // 4. 普通聊天回复（session.message）无论是否失焦都不得入队或发 OS 通知
    state.app_focused = false;
    state.effects.clear();
    let count_before_msg = state.openclaw_notices.len();
    assert!(!handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::SessionMessage {
            session_key: "agent:amy:bg-3".into(),
            agent_id: Some("amy".into()),
            role: "assistant".into(),
            preview_text: "Build finished".into(),
            message_id: Some("m-bg".into()),
            sender_is_owner: false,
        })
    ));
    assert_eq!(state.openclaw_notices.len(), count_before_msg);
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:amy:bg-3"),
        None
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SendDesktopNotification { .. })),
        "普通聊天回复不得触发桌面通知"
    );

    // 5. TaskEvent 仅在首次进入终态时触发提醒（失焦同时发 OS 通知与入队 Notice；重复终态去重）
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::TaskEvent {
            action: "upserted".into(),
            task_id: None,
            task: Some(OpenClawTaskRow {
                id: "t-bg-1".into(),
                title: "Nightly build".into(),
                status: "running".into(),
                agent_id: Some("amy".into()),
                session_key: Some("agent:amy:bg-3".into()),
                summary: None,
                progress: Some("10%".into()),
                started_at_ms: Some(100),
                updated_at_ms: Some(150),
                can_cancel: true,
                can_retry: false,
            }),
        })
    ));
    assert!(state.effects.is_empty(), "非终态任务不得触发提醒");
    assert_eq!(state.openclaw_notices.len(), 1);

    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::TaskEvent {
            action: "upserted".into(),
            task_id: None,
            task: Some(OpenClawTaskRow {
                id: "t-bg-1".into(),
                title: "Nightly build".into(),
                status: "completed".into(),
                agent_id: Some("amy".into()),
                session_key: Some("agent:amy:bg-3".into()),
                summary: Some("All checks passed".into()),
                progress: None,
                started_at_ms: Some(100),
                updated_at_ms: Some(300),
                can_cancel: false,
                can_retry: false,
            }),
        })
    ));
    assert_eq!(state.openclaw_notices.len(), 2);
    assert_eq!(
        state.openclaw_notices[0].kind,
        OpenClawNoticeKind::TaskCompleted
    );
    assert_eq!(state.openclaw_notices[0].body, "All checks passed");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SendDesktopNotification { body, .. } if body == "All checks passed"
    )));

    // 重复相同终态不得再次入队
    state.app_focused = true;
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::TaskEvent {
            action: "upserted".into(),
            task_id: None,
            task: Some(OpenClawTaskRow {
                id: "t-bg-1".into(),
                title: "Nightly build".into(),
                status: "completed".into(),
                agent_id: Some("amy".into()),
                session_key: Some("agent:amy:bg-3".into()),
                summary: Some("All checks passed".into()),
                progress: None,
                started_at_ms: Some(100),
                updated_at_ms: Some(301),
                can_cancel: false,
                can_retry: false,
            }),
        })
    ));
    assert_eq!(state.openclaw_notices.len(), 2, "重复终态不得重复入队");

    // 无 session_key 的失败任务标记 has_target_session = false
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::TaskEvent {
            action: "upserted".into(),
            task_id: None,
            task: Some(OpenClawTaskRow {
                id: "t-bg-2".into(),
                title: "Sync".into(),
                status: "failed".into(),
                agent_id: Some("amy".into()),
                session_key: None,
                summary: Some("Model idle timeout".into()),
                progress: None,
                started_at_ms: Some(100),
                updated_at_ms: Some(400),
                can_cancel: false,
                can_retry: true,
            }),
        })
    ));
    assert_eq!(state.openclaw_notices.len(), 3);
    let newest = &state.openclaw_notices[0];
    assert_eq!(newest.kind, OpenClawNoticeKind::TaskFailed);
    assert_eq!(newest.body, "Model idle timeout");
    assert!(!newest.has_target_session);
}

#[test]
fn notice_queue_caps_at_50_shifts_open_dialog_and_respects_in_app_toggle() {
    let (mut state, _) = automation_state();
    state.openclaw_config.in_app_alerts = false;
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "j0".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("ignored".into()),
            job_name: Some("Disabled".into()),
            session_key: None,
            next_run_at_ms: None,
        })
    ));
    assert!(state.openclaw_notices.is_empty());

    state.openclaw_config.in_app_alerts = true;
    for i in 1..=55 {
        assert!(handle_openclaw_event(
            &mut state,
            local_event(OpenClawEvent::CronEvent {
                job_id: format!("j-{i}"),
                action: "finished".into(),
                status: Some("ok".into()),
                summary: Some(format!("body-{i}")),
                job_name: Some(format!("job-{i}")),
                session_key: None,
                next_run_at_ms: None,
            })
        ));
    }
    assert_eq!(state.openclaw_notices.len(), MAX_OPENCLAW_NOTICES);
    assert_eq!(state.openclaw_notices[0].title, "job-55");
    assert_eq!(state.openclaw_notices[49].title, "job-6");

    // 模态打开且高亮第 2 项时新通知到达 -> 高亮下标顺移保持指向原条目
    assert!(open_openclaw_notice_modal(&mut state, None));
    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() {
        dialog.selected = 2;
    }
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "j-56".into(),
            action: "finished".into(),
            status: Some("error".into()),
            summary: Some("failed run".into()),
            job_name: Some("job-56".into()),
            session_key: None,
            next_run_at_ms: None,
        })
    ));
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
        panic!("expected notice modal");
    };
    assert_eq!(dialog.selected, 3);
    assert_eq!(state.openclaw_notices[3].title, "job-53");
}

#[test]
fn notice_open_handles_cross_host_missing_session_fallback_new_session_offline_and_no_lx_pane() {
    let (mut state, pane) = automation_state();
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
    {
        let lab = state.openclaw.ensure_gateway("lab-mac");
        lab.status = OpenClawConnStatus::Connected;
        lab.agents = vec![OpenClawAgentInfo {
            id: "coder".into(),
            name: "Coder".into(),
            model: Some("anthropic/claude-4.5".into()),
            is_default: true,
        }];
    }

    // 1. 远端带会话通知：切主机+Agent 并带 fallback_new_session_on_missing: true 加载历史；
    //    若远端返回会话不存在，回执自动降级新建会话并弹窗格提示。
    assert!(handle_openclaw_event(
        &mut state,
        GatewayOpenClawEvent {
            gateway_id: "lab-mac".into(),
            event: OpenClawEvent::CronEvent {
                job_id: "remote-1".into(),
                action: "finished".into(),
                status: Some("ok".into()),
                summary: Some("Remote cron summary".into()),
                job_name: Some("Nightly Sync".into()),
                session_key: Some("agent:coder:cron-99".into()),
                next_run_at_ms: None,
            },
        }
    ));
    assert_eq!(state.openclaw_notices[0].gateway_name, "Lab Mac mini");
    assert!(open_openclaw_notice_modal(&mut state, Some(pane)));
    let id1 = state.openclaw_notices[0].id;
    state.effects.clear();
    assert!(open_notice_by_id(&mut state, Some(pane), id1));
    assert!(state.overlay.is_none());
    assert!(state.openclaw_notices.is_empty());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_gateway,
        "lab-mac"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "coder"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            gateway_id,
            session_key,
            fallback_new_session_on_missing: true,
            ..
        } if gateway_id == "lab-mac" && session_key == "agent:coder:cron-99"
    )));

    // 模拟远端返回 session not found -> 降级为空白新会话视图（发消息时再建）并弹 Warning Toast
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        GatewayOpenClawEvent {
            gateway_id: "lab-mac".into(),
            event: OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                attempt_id: None,
                pane: Some(pane),
                op: "chat.history".into(),
                session_key: Some("agent:coder:cron-99".into()),
                message: "unknown session".into(),
            }),
        }
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawCreateSession { .. }))
    );
    let after_missing = state.pane_anywhere(pane).expect("pane");
    assert_eq!(after_missing.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(after_missing.lx.openclaw.selected_agent, "coder");
    assert!(after_missing.lx.chat.session_id.is_none());
    assert_eq!(
        after_missing.lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::OPENCLAW_MISSING_SESSION_NEW)
    );

    // 2. 无会话错误通知 (has_target_session == false)：跳过历史加载，切到该主机 Agent 的空白新会话视图（不立即建远端会话）
    assert!(handle_openclaw_event(
        &mut state,
        GatewayOpenClawEvent {
            gateway_id: "lab-mac".into(),
            event: OpenClawEvent::CronEvent {
                job_id: "remote-2".into(),
                action: "finished".into(),
                status: Some("failed".into()),
                summary: Some("Model idle timeout".into()),
                job_name: Some("Broken Job".into()),
                session_key: None,
                next_run_at_ms: None,
            },
        }
    ));
    let id2 = state.openclaw_notices[0].id;
    assert!(!state.openclaw_notices[0].has_target_session);
    state.effects.clear();
    assert!(open_notice_by_id(&mut state, Some(pane), id2));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawCreateSession { .. }))
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawLoadHistory { .. }))
    );
    let after_err_open = state.pane_anywhere(pane).expect("pane");
    assert_eq!(after_err_open.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(after_err_open.lx.openclaw.selected_agent, "coder");
    assert!(after_err_open.lx.chat.session_id.is_none());

    // 3. 目标主机已离线：仍切换窗格的 selected_gateway & selected_agent 并弹 per-pane Warning Toast
    state.openclaw.ensure_gateway("lab-mac").status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NetworkError {
            detail: "offline".into(),
        });
    assert!(handle_openclaw_event(
        &mut state,
        GatewayOpenClawEvent {
            gateway_id: "lab-mac".into(),
            event: OpenClawEvent::CronEvent {
                job_id: "remote-3".into(),
                action: "finished".into(),
                status: Some("ok".into()),
                summary: Some("Finished before disconnect".into()),
                job_name: Some("Offline Host Job".into()),
                session_key: Some("agent:coder:cron-3".into()),
                next_run_at_ms: None,
            },
        }
    ));
    let id3 = state.openclaw_notices[0].id;
    crate::app::update::set_openclaw_target(&mut state, pane, LOCAL_GATEWAY_ID, "main");
    state.effects.clear();
    assert!(open_notice_by_id(&mut state, Some(pane), id3));
    let expected_offline = text::openclaw_notice_host_unavailable(
        "Lab Mac mini",
        state.openclaw.status_for("lab-mac"),
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.openclaw.selected_gateway, "lab-mac");
    assert_eq!(target.lx.openclaw.selected_agent, "coder");
    assert!(!target.lx.chat.loading_session);
    assert_eq!(
        target
            .lx
            .toast
            .as_ref()
            .map(|t| (t.kind, t.message.as_str())),
        Some((ToastKind::Warning, expected_offline.as_str()))
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawLoadHistory { .. }))
    );

    // 4. 工作区无任何 lx 窗格：移除 Notice、关闭模态并弹全局 Warning Toast
    let mut term_only = AppState::demo();
    term_only.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status = OpenClawConnStatus::Connected;
    assert!(handle_openclaw_event(
        &mut term_only,
        local_event(OpenClawEvent::CronEvent {
            job_id: "j-term".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("Done".into()),
            job_name: Some("Term".into()),
            session_key: Some("agent:main:s1".into()),
            next_run_at_ms: None,
        })
    ));
    let id_term = term_only.openclaw_notices[0].id;
    assert!(open_openclaw_notice_modal(&mut term_only, None));
    assert!(open_notice_by_id(&mut term_only, None, id_term));
    assert!(term_only.overlay.is_none());
    assert!(term_only.openclaw_notices.is_empty());
    assert_eq!(
        term_only
            .toast
            .as_ref()
            .map(|t| (t.kind, t.message.as_str())),
        Some((ToastKind::Warning, text::OPENCLAW_ALERT_NO_LX_PANE))
    );
}

#[test]
fn notice_modal_keyboard_navigation_dismiss_and_clear_all() {
    let (mut state, pane) = automation_state();
    for i in 1..=3 {
        assert!(handle_openclaw_event(
            &mut state,
            local_event(OpenClawEvent::CronEvent {
                job_id: format!("j-{i}"),
                action: "finished".into(),
                status: Some("ok".into()),
                summary: Some(format!("Body {i}")),
                job_name: Some(format!("Notice {i}")),
                session_key: Some(format!("agent:main:s-{i}")),
                next_run_at_ms: None,
            })
        ));
    }
    assert!(open_openclaw_notice_modal(&mut state, Some(pane)));

    // 列表顺序：[Notice 3, Notice 2, Notice 1]
    apply_overlay_key(&mut state, OverlayKey::Down);
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
        panic!("expected dialog");
    };
    assert_eq!(dialog.selected, 1);

    // 单条删除 Notice 2 -> 剩 [Notice 3, Notice 1]
    apply_overlay_key(&mut state, OverlayKey::Remove);
    assert_eq!(state.openclaw_notices.len(), 2);
    assert_eq!(state.openclaw_notices[0].title, "Notice 3");
    assert_eq!(state.openclaw_notices[1].title, "Notice 1");
    assert!(state.overlay.is_some());

    // Enter 打开当前选中的 Notice 1 并关闭模态
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert_eq!(state.openclaw_notices.len(), 1);
    assert_eq!(state.openclaw_notices[0].title, "Notice 3");

    // 重开后按 c 清空全部并自动关窗
    assert!(open_openclaw_notice_modal(&mut state, Some(pane)));
    apply_overlay_key(&mut state, OverlayKey::Char('c'));
    assert!(state.openclaw_notices.is_empty());
    assert!(state.overlay.is_none());

    // 直接 API：单删到最后一条也自动关窗
    let id_last = {
        assert!(handle_openclaw_event(
            &mut state,
            local_event(OpenClawEvent::CronEvent {
                job_id: "j-last".into(),
                action: "finished".into(),
                status: Some("ok".into()),
                summary: Some("Last".into()),
                job_name: Some("Last".into()),
                session_key: None,
                next_run_at_ms: None,
            })
        ));
        state.openclaw_notices[0].id
    };
    assert!(open_openclaw_notice_modal(&mut state, Some(pane)));
    assert!(dismiss_notice_by_id(&mut state, id_last));
    assert!(state.openclaw_notices.is_empty());
    assert!(state.overlay.is_none());
    assert!(!clear_all_notices(&mut state));
}

#[test]
fn tasks_panel_three_tabs_scope_and_actions() {
    let (mut state, pane) = automation_state();
    {
        let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.tasks = vec![
            OpenClawTaskRow {
                id: "t-main".into(),
                title: "Run tests".into(),
                status: "running".into(),
                agent_id: Some("main".into()),
                session_key: Some("agent:main:s1".into()),
                summary: None,
                progress: Some("50%".into()),
                started_at_ms: Some(100),
                updated_at_ms: Some(200),
                can_cancel: true,
                can_retry: false,
            },
            OpenClawTaskRow {
                id: "t-lily-fail".into(),
                title: "Deploy".into(),
                status: "failed".into(),
                agent_id: Some("lily".into()),
                session_key: Some("agent:lily:s2".into()),
                summary: Some("timeout".into()),
                progress: None,
                started_at_ms: Some(100),
                updated_at_ms: Some(200),
                can_cancel: false,
                can_retry: true,
            },
        ];
        gw.cron_jobs = vec![OpenClawCronJob {
            id: "cron-1".into(),
            name: "Water".into(),
            schedule_label: "every 30m".into(),
            enabled: true,
            agent_id: Some("main".into()),
            session_key: Some("agent:main:s1".into()),
            next_run_at_ms: Some(500_000),
            last_run_at_ms: None,
            last_status: None,
            last_summary: None,
        }];
    }

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Tasks));
    assert!(matches!(
        state.overlay,
        Some(crate::app::overlay::Overlay::OpenClawTasks(_))
    ));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());

    // 默认 Tasks 标签 + CurrentAgent (main) 作用域 -> 按 c 取消 t-main
    state.effects.clear();
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('c')
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCancelTask { gateway_id, task_id }
            if gateway_id == LOCAL_GATEWAY_ID && task_id == "t-main"
    )));

    // 按 a 切换到 All OpenClaw，选中第 2 项 t-lily-fail，按 r 重试、按 d 清除
    state.effects.clear();
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('a')
    ));
    let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.scope, OpenClawTaskScope::All);
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Down
    ));
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('r')
    ));
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('d')
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRetryTask { gateway_id, task_id }
            if gateway_id == LOCAL_GATEWAY_ID && task_id == "t-lily-fail"
    )));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawDismissTask { gateway_id, task_id }
            if gateway_id == LOCAL_GATEWAY_ID && task_id == "t-lily-fail"
    )));

    // Right/Tab 切到 Schedule 标签：Enter 立即触发、Space 启停、h 展开历史、d 二次确认删除
    state.effects.clear();
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Right
    ));
    let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.active_tab, OpenClawTaskTab::Schedule);

    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Enter
    ));
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char(' ')
    ));
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('h')
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRunCronNow { gateway_id, job_id }
            if gateway_id == LOCAL_GATEWAY_ID && job_id == "cron-1"
    )));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawToggleCron { gateway_id, job_id, enabled: false }
            if gateway_id == LOCAL_GATEWAY_ID && job_id == "cron-1"
    )));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadCronRuns { gateway_id, job_id }
            if gateway_id == LOCAL_GATEWAY_ID && job_id == "cron-1"
    )));

    // 第一次 d 只进入二次确认，第二次 d 才真正删除
    state.effects.clear();
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('d')
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawRemoveCron { .. }))
    );
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Char('d')
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRemoveCron { gateway_id, job_id }
            if gateway_id == LOCAL_GATEWAY_ID && job_id == "cron-1"
    )));

    // Right/Tab 切到 Agents 标签，Enter 切换到对应 Agent 并关闭模态
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Right
    ));
    let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.active_tab, OpenClawTaskTab::Agents);
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Down
    ));
    assert!(crate::app::update::apply_openclaw_tasks_key(
        &mut state,
        crate::app::actions::OverlayKey::Enter
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "lily"
    );
    assert!(state.overlay.is_none());
}
