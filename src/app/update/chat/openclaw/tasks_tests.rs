//! OpenClaw 3 标签 `/tasks` 面板与焦点感知通知路由单元测试。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{LxEntry, OpenClawTaskScope, OpenClawTaskTab, SlashCommand, SlashPanel};
use crate::app::update::{
    apply_lx_input, apply_slash_command, handle_openclaw_event, jump_to_openclaw_alert,
    set_lx_entry,
};
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::{
    OpenClawCronJob, OpenClawEvent, OpenClawHistoryPage, OpenClawRpcResult, OpenClawTaskRow,
};

use super::tests::{automation_state, local_event};

#[test]
fn focus_aware_notification_routing_and_jump() {
    let (mut state, pane) = automation_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .openclaw
        .pending_create_session = true;
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::RpcResult(
            OpenClawRpcResult::SessionCreated {
                pane: Some(pane),
                key: "agent:main:active-1".into(),
                session: None,
            }
        ))
    ));
    state.effects.clear();

    // 1. 应用在焦 + 正停在目标会话内 -> 静默同步历史，不弹顶部横幅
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
    assert!(state.openclaw_alert.is_none(), "同会话不弹横幅");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SendDesktopNotification { .. }))
    );

    // 2. 外层多窗格工作区宿主（standalone_lx = false）在焦 + 切到 Native 模式 -> 记未读，但不弹跨窗格横幅
    set_lx_entry(&mut state, pane, LxEntry::Native);
    state.effects.clear();
    assert!(handle_openclaw_event(
        &mut state,
        local_event(OpenClawEvent::CronEvent {
            job_id: "job-host".into(),
            action: "finished".into(),
            status: Some("ok".into()),
            summary: Some("Quiet in host".into()),
            job_name: Some("HostCron".into()),
            session_key: Some("agent:lily:host-1".into()),
            next_run_at_ms: None,
        })
    ));
    assert!(
        state.openclaw_alert.is_none(),
        "外层 lx-tui 宿主禁止弹出跨窗格 OpenClawAlert"
    );
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:lily:host-1"),
        Some(&1)
    );

    // 3. 独立单窗口 lx（standalone_lx = true）在焦 -> 弹顶部应用内提醒横幅 + 记未读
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
    let alert = state.openclaw_alert.as_ref().expect("in-app alert");
    assert_eq!(alert.title, "Break");
    assert_eq!(alert.body, "Stand up and stretch!");
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:lily:remind-2"),
        Some(&1)
    );

    // 一键跳转回 Automation 并加载目标会话
    assert!(jump_to_openclaw_alert(&mut state));
    assert!(state.openclaw_alert.is_none());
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
        "跳转后清除未读"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, silent: false, .. } if session_key == "agent:lily:remind-2"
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

    // 4. 普通聊天回复（session.message）无论是否失焦都不得弹横幅或 OS 通知
    state.app_focused = false;
    state.effects.clear();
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
    assert!(state.openclaw_alert.is_none());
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

    // 5. TaskEvent 仅在首次进入终态时触发提醒（失焦走 OS 通知，standalone 在焦弹横幅，重复终态去重）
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
    assert_eq!(
        state
            .openclaw
            .gateway(LOCAL_GATEWAY_ID)
            .expect("gw")
            .unread_sessions
            .get("agent:amy:bg-3"),
        Some(&1)
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SendDesktopNotification { body, .. } if body == "All checks passed"
    )));

    // 重复相同终态不得再次弹出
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
    assert!(state.openclaw_alert.is_none(), "重复终态不得重复提醒");

    // standalone_lx 下新失败任务进入终态弹出横幅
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
                session_key: Some("agent:amy:bg-4".into()),
                summary: Some("Network error".into()),
                progress: None,
                started_at_ms: Some(100),
                updated_at_ms: Some(400),
                can_cancel: false,
                can_retry: true,
            }),
        })
    ));
    let task_alert = state
        .openclaw_alert
        .as_ref()
        .expect("standalone task alert");
    assert_eq!(task_alert.body, "Network error");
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
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::OpenClawTask(_))
    ));

    // 默认 Tasks 标签 + CurrentAgent (main) 作用域 -> 按 c 取消 t-main
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Char('c'));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawCancelTask { gateway_id, task_id }
            if gateway_id == LOCAL_GATEWAY_ID && task_id == "t-main"
    )));

    // 按 a 切换到 All OpenClaw，选中第 2 项 t-lily-fail，按 r 重试、按 d 清除
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Char('a'));
    let Some(SlashPanel::OpenClawTask(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected tasks panel");
    };
    assert_eq!(panel.scope, OpenClawTaskScope::All);
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::Char('r'));
    apply_lx_input(&mut state, LxInput::Char('d'));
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

    // Tab 切到 Schedule 标签：Enter 立即触发、Space 启停、h 展开历史、d 二次确认删除
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Tab);
    let Some(SlashPanel::OpenClawTask(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected tasks panel");
    };
    assert_eq!(panel.active_tab, OpenClawTaskTab::Schedule);

    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Char(' '));
    apply_lx_input(&mut state, LxInput::Char('h'));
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
    apply_lx_input(&mut state, LxInput::Char('d'));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenClawRemoveCron { .. }))
    );
    apply_lx_input(&mut state, LxInput::Char('d'));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRemoveCron { gateway_id, job_id }
            if gateway_id == LOCAL_GATEWAY_ID && job_id == "cron-1"
    )));

    // Tab 切到 Agents 标签，Enter 切换到对应 Agent
    apply_lx_input(&mut state, LxInput::Tab);
    let Some(SlashPanel::OpenClawTask(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
    else {
        panic!("expected tasks panel");
    };
    assert_eq!(panel.active_tab, OpenClawTaskTab::Agents);
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .selected_agent,
        "lily"
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
}
