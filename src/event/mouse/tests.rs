use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::state::lx::OpenClawAgentPickerEntry;
use crate::app::state::{
    AppState, LxEntry, OpenClawAgentPanel, OpenClawAlert, OpenClawSendMode, OpenClawTaskPanel,
    OpenClawTaskScope, OpenClawTaskTab, QueuedOpenClawMessage, RequestKey, RequestState,
    SlashPanel,
};
use crate::app::update;
use crate::config::Config;
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile};
use crate::openclaw::{
    OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob, OpenClawDisconnectReason,
    OpenClawTaskRow,
};
use crate::tiling::{self, PaneId};
use crate::ui;

use super::super::session::Geometry;
use super::handle_mouse_event;

fn desktop_config() -> Config {
    Config {
        narrow_width: 80,
        ..Config::default()
    }
}

fn geometry(state: &AppState, config: &Config, screen: Rect) -> Geometry {
    if state.standalone_lx {
        let pane = state.standalone_pane_id();
        return Geometry {
            screen,
            rects: pane.map(|id| vec![(id, screen)]).unwrap_or_default(),
            view: ui::standalone::view(screen),
        };
    }
    let view = ui::layout::compute_with_panel(
        screen,
        config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    );
    let mut rects = if view.main_content.width == 0
        || view.main_content.height == 0
        || (!view.compact && state.prompt_left && state.panes_collapsed)
    {
        Vec::new()
    } else {
        tiling::pane_rects(
            &state.active_tab().layout,
            view.main_content,
            config.min_pane_width,
            config.min_pane_height,
        )
    };
    if !state.prompt_collapsed && view.right_panel.width > 0 {
        rects.push((state.prompt.id(), view.right_panel));
    }
    Geometry {
        screen,
        rects,
        view,
    }
}

fn mouse_event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn click_at(state: &mut AppState, geo: &Geometry, config: &Config, column: u16, row: u16) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(MouseEventKind::Down(MouseButton::Left), column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    dirty
}

fn move_to(state: &mut AppState, geo: &Geometry, config: &Config, column: u16, row: u16) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(MouseEventKind::Moved, column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    dirty
}

fn wheel_at(
    state: &mut AppState,
    geo: &Geometry,
    config: &Config,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(kind, column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    dirty
}

fn pane_inner(state: &AppState, geo: &Geometry, pane: PaneId) -> Rect {
    let (_, rect) = geo
        .rects
        .iter()
        .find(|(id, _)| *id == pane)
        .expect("pane rect");
    state.pane_inner(*rect)
}

fn automation_state() -> (AppState, PaneId) {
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
    }
    update::set_lx_entry(&mut state, pane, LxEntry::Automation);
    state.effects.clear();
    (state, pane)
}

fn find_point<F>(area: Rect, mut pred: F) -> (u16, u16)
where
    F: FnMut(u16, u16) -> bool,
{
    for row in area.y..area.bottom() {
        for col in area.x..area.right() {
            if pred(col, row) {
                return (col, row);
            }
        }
    }
    panic!("expected hit point inside {area:?}");
}

#[test]
fn alert_banner_open_dismiss_and_hover_work_in_workspace_and_standalone() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    update::set_lx_entry(&mut state, pane, LxEntry::Native);
    state.effects.clear();
    let now = Instant::now();
    state.openclaw_alert = Some(OpenClawAlert {
        id: 1,
        title: "Break".into(),
        body: "Stand up and stretch".into(),
        session_key: Some("agent:lily:remind-1".into()),
        agent_id: Some("lily".into()),
        created_at: now,
        expires_at: now + Duration::from_secs(12),
        hovered: false,
    });

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let alert_rect = ui::openclaw_alert_rect(geo.screen, &state).expect("alert rect");

    // 悬停进入横幅 -> hovered = true，计时到期也不会自动关闭
    assert!(move_to(
        &mut state,
        &geo,
        &config,
        alert_rect.x + 1,
        alert_rect.y + 1
    ));
    assert!(state.openclaw_alert.as_ref().expect("alert").hovered);
    assert!(!update::tick_openclaw_alert(
        &mut state,
        now + Duration::from_secs(60)
    ));
    assert!(state.openclaw_alert.is_some());

    // 点击横幅主体（非按钮区域）被吞掉，不穿透到下层窗格或清掉 alert
    let body_pt = find_point(alert_rect, |col, row| {
        ui::openclaw_alert_hit(geo.screen, &state, col, row).is_none()
    });
    assert!(!click_at(&mut state, &geo, &config, body_pt.0, body_pt.1));
    assert!(state.openclaw_alert.is_some());

    // 悬停移出横幅 -> hovered = false
    assert!(move_to(
        &mut state,
        &geo,
        &config,
        0,
        geo.screen.bottom() - 1
    ));
    assert!(!state.openclaw_alert.as_ref().expect("alert").hovered);

    // 点击 [Open] -> 切到 Automation 并加载目标会话
    let open_pt = find_point(geo.screen, |col, row| {
        ui::openclaw_alert_hit(geo.screen, &state, col, row) == Some(ui::OpenClawAlertAction::Open)
    });
    assert!(click_at(&mut state, &geo, &config, open_pt.0, open_pt.1));
    assert!(state.openclaw_alert.is_none());
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.entry, LxEntry::Automation);
    assert!(target.lx.chat.loading_session);
    assert_eq!(
        target.lx.openclaw.pending_load_session_key.as_deref(),
        Some("agent:lily:remind-1")
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory { session_key, .. } if session_key == "agent:lily:remind-1"
    )));

    // 独立窗口模式下点击 [Dismiss] -> 关闭横幅
    let mut standalone = AppState::standalone_lx();
    standalone.openclaw_alert = Some(OpenClawAlert {
        id: 2,
        title: "Ping".into(),
        body: "Task done".into(),
        session_key: Some("agent:main:s2".into()),
        agent_id: Some("main".into()),
        created_at: now,
        expires_at: now + Duration::from_secs(12),
        hovered: false,
    });
    let s_geo = geometry(&standalone, &config, Rect::new(0, 0, 100, 30));
    let dismiss_pt = find_point(s_geo.screen, |col, row| {
        ui::openclaw_alert_hit(s_geo.screen, &standalone, col, row)
            == Some(ui::OpenClawAlertAction::Dismiss)
    });
    assert!(click_at(
        &mut standalone,
        &s_geo,
        &config,
        dismiss_pt.0,
        dismiss_pt.1
    ));
    assert!(standalone.openclaw_alert.is_none());
}

#[test]
fn welcome_screen_guide_buttons_emit_corresponding_effects() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 36));
    let inner = pane_inner(&state, &geo, pane);

    let auto_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_guide_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawGuideAction::AutoDetect)
        })
    };
    assert!(click_at(&mut state, &geo, &config, auto_pt.0, auto_pt.1));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawAutoDetect { gateway_id, pane: p }
            if gateway_id == LOCAL_GATEWAY_ID && *p == pane
    )));

    let settings_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_guide_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawGuideAction::OpenSettings)
        })
    };
    state.effects.clear();
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        settings_pt.0,
        settings_pt.1
    ));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenOpenClawSettings))
    );

    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::GatewayUnreachable {
            url: "ws://127.0.0.1:18789".into(),
            detail: "conn refused".into(),
        });
    state.effects.clear();
    let retry_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_guide_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawGuideAction::Retry)
        })
    };
    assert!(click_at(&mut state, &geo, &config, retry_pt.0, retry_pt.1));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawReconnect { gateway_id } if gateway_id == LOCAL_GATEWAY_ID
    )));
}

#[test]
fn status_indicator_click_opens_tasks_when_connected_and_settings_when_offline() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    let ind_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_status_indicator_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            )
        })
    };
    assert!(click_at(&mut state, &geo, &config, ind_pt.0, ind_pt.1));
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::OpenClawTask(_))
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshTasksAndCron { gateway_id } if gateway_id == LOCAL_GATEWAY_ID
    )));

    // 断开连接时点击底栏指示器 -> 打开 OpenClaw 设置页
    state.pane_mut_anywhere(pane).expect("pane").lx.slash = None;
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured);
    state.effects.clear();
    let offline_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_status_indicator_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            )
        })
    };
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        offline_pt.0,
        offline_pt.1
    ));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenOpenClawSettings))
    );
}

#[test]
fn inflight_send_mode_pill_click_cycles_modes() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "openclaw:agent:main:s1".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
    }
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    let mode_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_send_mode_hit(inner, lx, col, row)
        })
    };
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Steer
    );

    assert!(click_at(&mut state, &geo, &config, mode_pt.0, mode_pt.1));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Queue
    );

    assert!(click_at(&mut state, &geo, &config, mode_pt.0, mode_pt.1));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Interrupt
    );

    assert!(click_at(&mut state, &geo, &config, mode_pt.0, mode_pt.1));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .openclaw
            .send_mode,
        OpenClawSendMode::Steer
    );
}

#[test]
fn queue_strip_click_opens_queue_panel_and_item_click_recalls() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.openclaw.queued.push_back(QueuedOpenClawMessage {
            id: 1,
            text: "follow up question".into(),
            attachments: Vec::new(),
            created_at_ms: 100,
        });
    }
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    let strip_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_queue_strip_hit(inner, lx, col, row)
        })
    };
    assert!(click_at(&mut state, &geo, &config, strip_pt.0, strip_pt.1));
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::OpenClawQueue(_))
    ));

    // 点击排队面板条目 -> 拉回输入框重编并关闭浮层
    let item_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::slash_item_at(inner, lx, col, row) == Some(0)
        })
    };
    assert!(click_at(&mut state, &geo, &config, item_pt.0, item_pt.1));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert!(target.lx.openclaw.queued.is_empty());
    assert_eq!(target.lx.input, "follow up question");
}

#[test]
fn openclaw_task_panel_tabs_scope_and_row_clicks() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    {
        let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.tasks = vec![
            OpenClawTaskRow {
                id: "t1".into(),
                title: "Build index".into(),
                status: "running".into(),
                agent_id: Some("main".into()),
                session_key: Some("agent:main:t1".into()),
                started_at_ms: Some(1000),
                updated_at_ms: None,
                progress: Some("50%".into()),
                summary: None,
                can_cancel: true,
                can_retry: false,
            },
            OpenClawTaskRow {
                id: "t2".into(),
                title: "Run tests".into(),
                status: "completed".into(),
                agent_id: Some("main".into()),
                session_key: Some("agent:main:t2".into()),
                started_at_ms: Some(2000),
                updated_at_ms: None,
                progress: None,
                summary: Some("ok".into()),
                can_cancel: false,
                can_retry: false,
            },
        ];
        gw.cron_jobs = vec![
            OpenClawCronJob {
                id: "c1".into(),
                name: "Nightly".into(),
                agent_id: Some("main".into()),
                session_key: None,
                enabled: true,
                schedule_label: "0 0 * * *".into(),
                next_run_at_ms: None,
                last_run_at_ms: None,
                last_status: None,
                last_summary: None,
            },
            OpenClawCronJob {
                id: "c2".into(),
                name: "Lily sync".into(),
                agent_id: Some("lily".into()),
                session_key: None,
                enabled: true,
                schedule_label: "0 * * * *".into(),
                next_run_at_ms: None,
                last_run_at_ms: None,
                last_status: None,
                last_summary: None,
            },
        ];
    }
    state.pane_mut_anywhere(pane).expect("pane").lx.slash =
        Some(SlashPanel::OpenClawTask(Box::new(OpenClawTaskPanel {
            active_tab: OpenClawTaskTab::Tasks,
            scope: OpenClawTaskScope::CurrentAgent,
            selected: 0,
            confirm_delete_cron_id: Some("c1".into()),
            ..Default::default()
        })));

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    // 单击未选中的第 2 行 -> 选中第 2 行 (selected = 1)
    let row1_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_task_panel_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawTaskHit::Row(1))
        })
    };
    assert!(click_at(&mut state, &geo, &config, row1_pt.0, row1_pt.1));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel should stay open after selecting row");
    };
    assert_eq!(panel.selected, 1);

    // 点击 Schedule 标签页 -> 切 tab、重置 selected = 0、清 delete 确认
    let sched_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_task_panel_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawTaskHit::Tab(
                OpenClawTaskTab::Schedule,
            ))
        })
    };
    assert!(click_at(&mut state, &geo, &config, sched_pt.0, sched_pt.1));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel open");
    };
    assert_eq!(panel.active_tab, OpenClawTaskTab::Schedule);
    assert_eq!(panel.selected, 0);
    assert!(panel.confirm_delete_cron_id.is_none());

    // 点击作用域切换胶囊 -> CurrentAgent <-> All，重置 selected = 0
    let scope_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_task_panel_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawTaskHit::ToggleScope)
        })
    };
    assert!(click_at(&mut state, &geo, &config, scope_pt.0, scope_pt.1));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel open");
    };
    assert_eq!(panel.scope, OpenClawTaskScope::All);
    assert_eq!(panel.selected, 0);

    // 点击 Agents 标签页 -> 切 tab
    let agents_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_task_panel_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawTaskHit::Tab(
                OpenClawTaskTab::Agents,
            ))
        })
    };
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        agents_pt.0,
        agents_pt.1
    ));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel open");
    };
    assert_eq!(panel.active_tab, OpenClawTaskTab::Agents);
}

#[test]
fn openclaw_agent_picker_click_selects_agent() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    let agents: Vec<OpenClawAgentPickerEntry> = state
        .openclaw
        .gateway(LOCAL_GATEWAY_ID)
        .expect("gw")
        .agents
        .iter()
        .cloned()
        .map(|agent| OpenClawAgentPickerEntry {
            gateway_id: LOCAL_GATEWAY_ID.into(),
            gateway_name: "Local".into(),
            is_local: true,
            agent,
        })
        .collect();
    state.pane_mut_anywhere(pane).expect("pane").lx.slash =
        Some(SlashPanel::OpenClawAgent(Box::new(
            OpenClawAgentPanel::new(agents, Some((LOCAL_GATEWAY_ID.into(), "main".into()))),
        )));
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    let lily_item_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::slash_item_at(inner, lx, col, row) == Some(1)
        })
    };
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        lily_item_pt.0,
        lily_item_pt.1
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert_eq!(target.lx.openclaw.selected_agent, "lily");
}

#[test]
fn openclaw_agent_pill_click_toggles_grouped_picker_and_remote_retry_targets_gateway() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    state.openclaw_config.gateways.push(OpenClawGatewayProfile {
        id: "lab-mac".into(),
        name: "Lab Mac mini".into(),
        enabled: true,
        gateway_url: "ws://192.168.1.50:18789".into(),
        auth_token: "tok-lab".into(),
        device_token: String::new(),
        default_agent: "coder".into(),
        allow_empty_token: false,
    });
    {
        let lab = state.openclaw.ensure_gateway("lab-mac");
        lab.status = OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired {
            request_id: Some("req-99".into()),
            device_id: "dev-99".into(),
            message: "pairing required".into(),
        });
    }

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);

    // 1. 单击底栏左侧 Host / Agent 胶囊 -> 打开 /agent 分组面板，再单击收起
    let pill_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_agent_pill_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            )
        })
    };
    assert!(click_at(&mut state, &geo, &config, pill_pt.0, pill_pt.1));
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::OpenClawAgent(_))
    ));
    assert!(click_at(&mut state, &geo, &config, pill_pt.0, pill_pt.1));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());

    // 2. 切到未配对的 lab-mac 窗格并点击引导卡 Retry -> 发射该主机的 OpenClawReconnect
    update::set_openclaw_target(&mut state, pane, "lab-mac", "coder");
    state.effects.clear();
    let retry_pt = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        find_point(inner, |col, row| {
            ui::main_content::lx::openclaw_guide_hit(
                inner,
                lx,
                &state.openclaw,
                &state.openclaw_config,
                col,
                row,
            ) == Some(ui::main_content::lx::OpenClawGuideAction::Retry)
        })
    };
    assert!(click_at(&mut state, &geo, &config, retry_pt.0, retry_pt.1));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawReconnect { gateway_id } if gateway_id == "lab-mac"
    )));
}

#[test]
fn openclaw_task_panel_wheel_moves_selection_without_swallowing() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).tasks = vec![
        OpenClawTaskRow {
            id: "t1".into(),
            title: "Build index".into(),
            status: "running".into(),
            agent_id: Some("main".into()),
            session_key: Some("agent:main:t1".into()),
            started_at_ms: Some(1000),
            updated_at_ms: None,
            progress: Some("50%".into()),
            summary: None,
            can_cancel: true,
            can_retry: false,
        },
        OpenClawTaskRow {
            id: "t2".into(),
            title: "Run tests".into(),
            status: "completed".into(),
            agent_id: Some("main".into()),
            session_key: Some("agent:main:t2".into()),
            started_at_ms: Some(2000),
            updated_at_ms: None,
            progress: None,
            summary: Some("ok".into()),
            can_cancel: false,
            can_retry: false,
        },
        OpenClawTaskRow {
            id: "t3".into(),
            title: "Deploy release".into(),
            status: "queued".into(),
            agent_id: Some("main".into()),
            session_key: Some("agent:main:t3".into()),
            started_at_ms: Some(3000),
            updated_at_ms: None,
            progress: None,
            summary: None,
            can_cancel: true,
            can_retry: false,
        },
    ];
    state.pane_mut_anywhere(pane).expect("pane").lx.slash =
        Some(SlashPanel::OpenClawTask(Box::new(OpenClawTaskPanel {
            active_tab: OpenClawTaskTab::Tasks,
            scope: OpenClawTaskScope::CurrentAgent,
            selected: 0,
            ..Default::default()
        })));

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);
    let panel_rect = ui::main_content::lx::openclaw_tasks::panel_rect(
        inner,
        &state.pane_anywhere(pane).expect("pane").lx,
    )
    .expect("task panel rect");
    let col = panel_rect.x + 2;
    let row = panel_rect.y + 3;

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        col,
        row,
    ));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel should stay open");
    };
    assert_eq!(panel.selected, 1);

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        col,
        row,
    ));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel should stay open");
    };
    assert_eq!(panel.selected, 2);

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollUp,
        col,
        row,
    ));
    let Some(SlashPanel::OpenClawTask(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash
    else {
        panic!("task panel should stay open");
    };
    assert_eq!(panel.selected, 1);
}
