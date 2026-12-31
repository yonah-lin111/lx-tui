use std::collections::HashMap;

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::overlay::openclaw_notice::{OpenClawNoticeDialog, OpenClawNoticeHit};
use crate::app::overlay::{OpenClawTasksDialog, Overlay};
use crate::app::state::lx::OpenClawAgentPickerEntry;
use crate::app::state::{
    AppState, LxEntry, OpenClawAgentPanel, OpenClawNotice, OpenClawNoticeKind, OpenClawSendMode,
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

mod type_panel;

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

fn drag_at(state: &mut AppState, geo: &Geometry, config: &Config, column: u16, row: u16) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(MouseEventKind::Drag(MouseButton::Left), column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    dirty
}

fn release_at(
    state: &mut AppState,
    geo: &Geometry,
    config: &Config,
    column: u16,
    row: u16,
) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(MouseEventKind::Up(MouseButton::Left), column, row),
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
fn todo_click_toggles_expanded_state_without_shortcut() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-todo-click".into());
        target.lx.chat.plan = Some(crate::app::state::PlanSnapshotView {
            revision: 1,
            explanation: None,
            steps: vec![
                ("done".into(), crate::app::state::PlanStepView::Completed),
                ("todo".into(), crate::app::state::PlanStepView::Pending),
            ],
        });
    }
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let inner = pane_inner(&state, &geo, pane);
    let point = find_point(inner, |col, row| {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::todo_hit(inner, lx, col, row)
    });
    assert!(!state.pane_anywhere(pane).expect("pane").lx.todo_expanded());
    assert!(click_at(&mut state, &geo, &config, point.0, point.1));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.todo_expanded(),
        "点击常驻 Todo 清单切换为展开"
    );
    assert!(click_at(&mut state, &geo, &config, point.0, point.1));
    assert!(
        !state.pane_anywhere(pane).expect("pane").lx.todo_expanded(),
        "再次点击收起"
    );
}

#[test]
fn status_notice_badge_and_modal_mouse_interactions_work_in_workspace_and_standalone() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    state.openclaw_notices = (1..=12)
        .map(|i| OpenClawNotice {
            id: i,
            gateway_id: LOCAL_GATEWAY_ID.to_string(),
            gateway_name: "Local".to_string(),
            kind: if i % 2 == 0 {
                OpenClawNoticeKind::TaskFailed
            } else {
                OpenClawNoticeKind::CronFinished
            },
            title: format!("Notice {i}"),
            body: format!("Full notice body for item {i}\nsecond line details"),
            agent_id: Some("lily".to_string()),
            session_key: Some(format!("agent:lily:s-{i}")),
            has_target_session: true,
            created_at_ms: 1_000_000,
        })
        .collect();

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let inner = pane_inner(&state, &geo, pane);
    let ctx = ui::main_content::lx::OpenClawUiContext {
        runtime: &state.openclaw,
        config: &state.openclaw_config,
        now_ms: ui::main_content::lx::current_epoch_ms(),
        notice_count: state.openclaw_notices.len(),
        notice_has_failure: true,
    };
    let badge_rect = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::openclaw_notice_rect(inner, lx, ctx).expect("notice badge rect")
    };

    // 1. 点击底栏 `12 notice` 打开大尺寸 Notice 模态
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        badge_rect.x + 1,
        badge_rect.y
    ));
    assert!(matches!(
        state.overlay,
        Some(Overlay::OpenClawNotice(ref d)) if d.source_pane == Some(pane) && d.selected == 0
    ));

    // 2. 悬停第 2 条条目与选中项的 [ Open ] 按钮更新 hover 状态
    let layout0 = {
        let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
            panic!("notice modal expected");
        };
        ui::overlay::compute_notice_layout(geo.screen, &state.openclaw_notices, dialog, 1_000_000)
            .expect("modal layout")
    };
    let open_rect = layout0.items[0].inline_open_rect.expect("inline open rect");
    assert!(move_to(
        &mut state,
        &geo,
        &config,
        open_rect.x + 1,
        open_rect.y
    ));
    assert_eq!(
        match state.overlay.as_ref() {
            Some(Overlay::OpenClawNotice(d)) => (d.hovered_row, d.hovered_action),
            _ => unreachable!(),
        },
        (Some(0), Some(OpenClawNoticeHit::InlineOpen(0)))
    );

    // 3. 滚轮向下滚动 3 行，选中项保持 0 不动
    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        layout0.area.x + 4,
        layout0.area.y + 4,
    ));
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
        panic!("modal expected");
    };
    assert_eq!(dialog.scroll, 3);
    assert_eq!(dialog.selected, 0);
    assert!(dialog.manual_scroll);

    // 4. 点击第 2 项展开它（不跳走）；再点它的行内 [ × ] 删除该项（12 -> 11）
    let layout_scrolled = {
        let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
            panic!("modal expected");
        };
        ui::overlay::compute_notice_layout(geo.screen, &state.openclaw_notices, dialog, 1_000_000)
            .expect("modal layout")
    };
    let row1_rect = layout_scrolled.items[1].header_rect.expect("row 1 visible");
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        row1_rect.x + 2,
        row1_rect.y
    ));
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
        panic!("modal expected");
    };
    assert_eq!(dialog.selected, 1);

    let layout_sel1 =
        ui::overlay::compute_notice_layout(geo.screen, &state.openclaw_notices, dialog, 1_000_000)
            .expect("layout sel 1");
    let dismiss1 = layout_sel1.items[1]
        .inline_dismiss_rect
        .expect("inline dismiss");
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        dismiss1.x + 1,
        dismiss1.y
    ));
    assert_eq!(state.openclaw_notices.len(), 11);
    assert!(state.overlay.is_some());

    // 5. 点击底栏 ` c clear all ` 清空并关闭模态
    let layout_after = {
        let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
            panic!("modal expected");
        };
        ui::overlay::compute_notice_layout(geo.screen, &state.openclaw_notices, dialog, 1_000_000)
            .expect("layout after")
    };
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        layout_after.footer_clear_all.x + 1,
        layout_after.footer_clear_all.y,
    ));
    assert!(state.openclaw_notices.is_empty());
    assert!(state.overlay.is_none());

    // 6. 独立窗口模式下：渲染底栏 `1 notice`、点击打开模态并点 [ Open ] 跳转加载目标会话
    let mut standalone = AppState::standalone_lx();
    let s_pane = standalone.standalone_pane_id().expect("standalone pane");
    standalone.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status = OpenClawConnStatus::Connected;
    update::set_lx_entry(&mut standalone, s_pane, LxEntry::Automation);
    standalone.openclaw_notices.push(OpenClawNotice {
        id: 77,
        gateway_id: LOCAL_GATEWAY_ID.to_string(),
        gateway_name: "Local".to_string(),
        kind: OpenClawNoticeKind::CronFinished,
        title: "Ping".into(),
        body: "Task done".into(),
        agent_id: Some("lily".into()),
        session_key: Some("agent:lily:s77".into()),
        has_target_session: true,
        created_at_ms: 1_000_000,
    });
    standalone.effects.clear();

    let s_geo = geometry(&standalone, &config, Rect::new(0, 0, 100, 30));
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(100, 30)).expect("test backend is infallible");
    terminal
        .draw(|frame| ui::render(frame, &standalone, &config))
        .expect("standalone draw succeeds");
    let rendered_standalone: String = (0..30)
        .map(|y| {
            (0..100)
                .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered_standalone.contains("1 notice"),
        "独立模式底栏应渲染 `1 notice`: {rendered_standalone}"
    );

    let s_ctx = ui::main_content::lx::OpenClawUiContext {
        runtime: &standalone.openclaw,
        config: &standalone.openclaw_config,
        now_ms: ui::main_content::lx::current_epoch_ms(),
        notice_count: 1,
        notice_has_failure: false,
    };
    let s_badge = {
        let lx = &standalone.pane_anywhere(s_pane).expect("pane").lx;
        ui::main_content::lx::openclaw_notice_rect(s_geo.screen, lx, s_ctx)
            .expect("standalone badge rect")
    };
    assert!(click_at(
        &mut standalone,
        &s_geo,
        &config,
        s_badge.x + 1,
        s_badge.y
    ));
    assert!(matches!(
        standalone.overlay,
        Some(Overlay::OpenClawNotice(_))
    ));

    let s_layout = {
        let Some(Overlay::OpenClawNotice(dialog)) = standalone.overlay.as_ref() else {
            panic!("modal expected");
        };
        ui::overlay::compute_notice_layout(
            s_geo.screen,
            &standalone.openclaw_notices,
            dialog,
            1_000_000,
        )
        .expect("standalone modal layout")
    };
    let s_open = s_layout.items[0]
        .inline_open_rect
        .expect("standalone inline open");
    assert!(click_at(
        &mut standalone,
        &s_geo,
        &config,
        s_open.x + 1,
        s_open.y
    ));
    assert!(standalone.overlay.is_none());
    assert!(standalone.openclaw_notices.is_empty());
    assert!(standalone.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawLoadHistory {
            session_key,
            fallback_new_session_on_missing: true,
            ..
        } if session_key == "agent:lily:s77"
    )));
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
    assert!(matches!(state.overlay, Some(Overlay::OpenClawTasks(_))));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenClawRefreshTasksAndCron { gateway_id } if gateway_id == LOCAL_GATEWAY_ID
    )));

    // 断开连接时点击底栏指示器 -> 打开 OpenClaw 设置页
    state.overlay = None;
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
    let mut dialog = OpenClawTasksDialog::new(pane, OpenClawTaskTab::Tasks);
    dialog.confirm_delete_cron_id = Some("c1".into());
    state.overlay = Some(Overlay::OpenClawTasks(dialog));

    let screen = Rect::new(0, 0, 120, 34);
    let geo = geometry(&state, &config, screen);
    let now_ms = ui::main_content::lx::current_epoch_ms();

    // 悬停未选中的第 2 行 -> 仅设置 hovered_row，不动 selected
    let row1_pt = {
        let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
            panic!("expected tasks modal");
        };
        let layout = ui::overlay::compute_tasks_layout(screen, &state, dialog, now_ms)
            .expect("tasks modal layout");
        (layout.rows[1].0.x + 2, layout.rows[1].0.y)
    };
    assert!(move_to(&mut state, &geo, &config, row1_pt.0, row1_pt.1));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("expected tasks modal");
    };
    assert_eq!(dialog.hovered_row, Some(1));
    assert_eq!(dialog.selected, 0);

    // 单击未选中的第 2 行 -> 选中第 2 行 (selected = 1)，模态保持打开
    assert!(click_at(&mut state, &geo, &config, row1_pt.0, row1_pt.1));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal should stay open after selecting row");
    };
    assert_eq!(dialog.selected, 1);

    // 点击 Schedule 标签页 -> 切 tab、重置 selected = 0、清 delete 确认
    let sched_pt = {
        let layout = ui::overlay::compute_tasks_layout(screen, &state, dialog, now_ms)
            .expect("tasks modal layout");
        (layout.tabs[1].1.x + 1, layout.tabs[1].1.y)
    };
    assert!(click_at(&mut state, &geo, &config, sched_pt.0, sched_pt.1));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal open");
    };
    assert_eq!(dialog.active_tab, OpenClawTaskTab::Schedule);
    assert_eq!(dialog.selected, 0);
    assert!(dialog.confirm_delete_cron_id.is_none());

    // 点击作用域切换胶囊 -> CurrentAgent <-> All，重置 selected = 0
    let scope_pt = {
        let layout = ui::overlay::compute_tasks_layout(screen, &state, dialog, now_ms)
            .expect("tasks modal layout");
        (layout.scope.x + 1, layout.scope.y)
    };
    assert!(click_at(&mut state, &geo, &config, scope_pt.0, scope_pt.1));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal open");
    };
    assert_eq!(dialog.scope, OpenClawTaskScope::All);
    assert_eq!(dialog.selected, 0);

    // 点击 Agents 标签页 -> 切 tab
    let agents_pt = {
        let layout = ui::overlay::compute_tasks_layout(screen, &state, dialog, now_ms)
            .expect("tasks modal layout");
        (layout.tabs[2].1.x + 1, layout.tabs[2].1.y)
    };
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        agents_pt.0,
        agents_pt.1
    ));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal open");
    };
    assert_eq!(dialog.active_tab, OpenClawTaskTab::Agents);

    // 点击模态外 -> 关闭模态
    assert!(click_at(&mut state, &geo, &config, 0, 0));
    assert!(state.overlay.is_none());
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
fn openclaw_task_panel_wheel_scrolls_viewport_without_moving_selection() {
    let config = desktop_config();
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).tasks = (0..40)
        .map(|i| OpenClawTaskRow {
            id: format!("t-{i}"),
            title: format!("Task {i}"),
            status: "failed".into(),
            agent_id: Some("main".into()),
            session_key: Some(format!("agent:main:t-{i}")),
            started_at_ms: Some(1000 + i * 1000),
            updated_at_ms: Some(1500 + i * 1000),
            progress: None,
            summary: Some("boom".into()),
            can_cancel: false,
            can_retry: true,
        })
        .collect();
    state.overlay = Some(Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        pane,
        OpenClawTaskTab::Tasks,
    )));

    let screen = Rect::new(0, 0, 120, 34);
    let geo = geometry(&state, &config, screen);
    let modal_rect = ui::overlay::tasks_modal_rect(screen).expect("tasks modal rect");
    let col = modal_rect.x + 4;
    let row = modal_rect.y + 5;

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        col,
        row,
    ));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal should stay open");
    };
    assert_eq!(dialog.selected, 0, "滚轮只滚视口，不拖动选中项");
    let after_down = dialog.viewport.expect("explicit viewport set");
    assert!(after_down > 0);

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollUp,
        col,
        row,
    ));
    let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
        panic!("tasks modal should stay open");
    };
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.viewport, Some(0), "向上滚回顶部并钳制，不循环到末尾");
}

#[test]
fn openclaw_notice_scrollbar_thumb_drags_without_jumping_and_releases_cleanly() {
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 30);
    let (mut state, pane) = automation_state();
    state.openclaw_notices = (1..=14)
        .map(|i| OpenClawNotice {
            id: i,
            gateway_id: LOCAL_GATEWAY_ID.to_string(),
            gateway_name: "Local".to_string(),
            kind: OpenClawNoticeKind::CronFinished,
            title: format!("Notice {i}"),
            body: format!("Body {i}"),
            agent_id: Some("lily".to_string()),
            session_key: Some(format!("agent:lily:s-{i}")),
            has_target_session: true,
            created_at_ms: 1_000_000,
        })
        .collect();
    state.overlay = Some(Overlay::OpenClawNotice(OpenClawNoticeDialog::new(Some(
        pane,
    ))));
    let geo = geometry(&state, &config, screen);
    let now = ui::main_content::lx::current_epoch_ms();
    let layout = {
        let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() else {
            panic!("notice modal expected");
        };
        ui::overlay::compute_notice_layout(screen, &state.openclaw_notices, dialog, now)
            .expect("notice layout")
    };
    let bar = layout.scrollbar.expect("notice scrollbar");
    assert!(layout.max_scroll > 0);

    // 点 thumb 只登记抓取偏移，不跳变。
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        bar.track.x,
        bar.thumb.y
    ));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawNotice(dialog))
            if dialog.scroll_drag == Some(0) && dialog.scroll == 0
    ));

    // 拖到轨道底部：视口跟随 thumb 到最大偏移。
    let bottom = bar.track.bottom().saturating_sub(1);
    assert!(drag_at(&mut state, &geo, &config, bar.track.x, bottom));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawNotice(dialog))
            if dialog.scroll == layout.max_scroll && dialog.manual_scroll
    ));

    // 松开鼠标清空拖拽标记。
    assert!(release_at(&mut state, &geo, &config, bar.track.x, bottom));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawNotice(dialog)) if dialog.scroll_drag.is_none()
    ));
}

#[test]
fn openclaw_tasks_scrollbar_thumb_drags_viewport_and_releases_cleanly() {
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 30);
    let (mut state, pane) = automation_state();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).tasks = (0..40)
        .map(|i| OpenClawTaskRow {
            id: format!("t-{i}"),
            title: format!("task-{i:02}"),
            status: "failed".into(),
            agent_id: Some("main".into()),
            session_key: Some(format!("agent:main:t-{i}")),
            summary: Some(format!("err-{i}")),
            progress: None,
            started_at_ms: Some(1_000 + i * 1_000),
            updated_at_ms: Some(1_500 + i * 1_000),
            can_cancel: false,
            can_retry: true,
        })
        .collect();
    state.overlay = Some(Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        pane,
        OpenClawTaskTab::Tasks,
    )));
    let geo = geometry(&state, &config, screen);
    let now = ui::main_content::lx::current_epoch_ms();
    let layout = {
        let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() else {
            panic!("tasks modal expected");
        };
        ui::overlay::compute_tasks_layout(screen, &state, dialog, now).expect("tasks layout")
    };
    let bar = layout.scrollbar.expect("tasks scrollbar");
    assert!(layout.max_scroll > 0);

    assert!(click_at(
        &mut state,
        &geo,
        &config,
        bar.track.x,
        bar.thumb.y
    ));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawTasks(dialog))
            if dialog.scroll_drag == Some(0) && dialog.viewport.is_none()
    ));

    let bottom = bar.track.bottom().saturating_sub(1);
    assert!(drag_at(&mut state, &geo, &config, bar.track.x, bottom));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawTasks(dialog))
            if dialog.viewport == Some(layout.max_scroll)
    ));

    assert!(release_at(&mut state, &geo, &config, bar.track.x, bottom));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::OpenClawTasks(dialog)) if dialog.scroll_drag.is_none()
    ));
}

#[test]
fn clicking_web_site_enters_secondary_focus_and_primary_click_exits() {
    use crate::app::state::AiWebSite;

    let screen = Rect::new(0, 0, 120, 40);
    let config = desktop_config();
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone lx pane");
    update::set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);

    let geo = geometry(&state, &config, screen);
    let inner = pane_inner(&state, &geo, pane);
    let (web_pos, gemini_pos) = {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        let mut web_pos = None;
        let mut gemini_pos = None;
        for row in inner.y..inner.bottom() {
            for col in inner.x..inner.right() {
                if web_pos.is_none()
                    && ui::main_content::lx::entry_hit(inner, lx, col, row) == Some(LxEntry::AiWeb)
                {
                    web_pos = Some((col, row));
                }
                if gemini_pos.is_none()
                    && ui::main_content::lx::ai_web_site_hit(inner, lx, col, row)
                        == Some(AiWebSite::Gemini)
                {
                    gemini_pos = Some((col, row));
                }
            }
        }
        (
            web_pos.expect("web entry hit"),
            gemini_pos.expect("gemini site hit"),
        )
    };

    // 点击二级站点 Gemini：切换到 Gemini 且进入二级下划线态。
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        gemini_pos.0,
        gemini_pos.1
    ));
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(lx.ai_web_site, AiWebSite::Gemini);
        assert!(lx.ai_web_site_focus);
    }

    // 再次点击一级入口 Web：留在 Web，但下划线退回一级。
    assert!(click_at(&mut state, &geo, &config, web_pos.0, web_pos.1));
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(lx.entry, LxEntry::AiWeb);
        assert!(!lx.ai_web_site_focus);
    }
}
