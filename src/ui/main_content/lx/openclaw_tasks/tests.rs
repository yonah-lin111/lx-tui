//! OpenClaw / Automation 模式渲染与命中单测：
//! 欢迎页断连引导卡与已连接态无 Agent 切换条、输入框权限标签显隐、
//! 状态栏心跳指示器、运行中发送策略徽标与排队条、3 标签 `/tasks` 面板、顶部跨模式提醒横幅与 `/agent` / 队列面板。

use std::time::{Duration, Instant};

use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::*;
use crate::app::state::{
    AppState, Lx, LxEntry, OpenClawAgentPanel, OpenClawAlert, OpenClawQueuePanel,
    OpenClawRuntimeState, OpenClawSendMode, OpenClawTaskPanel, OpenClawTaskScope, OpenClawTaskTab,
    QueuedOpenClawMessage, RequestKey, RequestState, SlashPanel,
};
use crate::config::openclaw::OpenClawSettings;
use crate::config::sandbox::SandboxMode;
use crate::openclaw::{
    OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob, OpenClawCronRunRow,
    OpenClawDisconnectReason, OpenClawSessionRow, OpenClawTaskRow,
};
use crate::tiling::PaneId;
use crate::ui::main_content::lx::{
    OpenClawGuideAction, OpenClawUiContext, PaneCache, brand, entry_hit, entry_hit_with_openclaw,
    layout_with_openclaw, openclaw_guide_hit, openclaw_queue_strip_hit, openclaw_send_mode_hit,
    render_with_openclaw, status,
};

const NOW_MS: i64 = 1_000_000;

fn buffer_text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sample_agents() -> Vec<OpenClawAgentInfo> {
    vec![
        OpenClawAgentInfo {
            id: "main".into(),
            name: "main".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: true,
        },
        OpenClawAgentInfo {
            id: "lily".into(),
            name: "Lily".into(),
            model: Some("google/gemini-3.8-flash".into()),
            is_default: false,
        },
        OpenClawAgentInfo {
            id: "lucy".into(),
            name: "Lucy".into(),
            model: None,
            is_default: false,
        },
        OpenClawAgentInfo {
            id: "amy".into(),
            name: "Amy".into(),
            model: None,
            is_default: false,
        },
    ]
}

fn connected_runtime() -> OpenClawRuntimeState {
    OpenClawRuntimeState {
        status: OpenClawConnStatus::Connected,
        agents: sample_agents(),
        ..Default::default()
    }
}

fn automation_lx() -> Lx {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Automation;
    lx
}

fn busy_request() -> RequestState {
    RequestState::Streaming {
        key: RequestKey {
            pane: PaneId::alloc(),
            session: "openclaw:agent:main:main".into(),
            generation: 1,
        },
        assistant_id: "m1".into(),
    }
}

#[test]
fn welcome_screen_connected_automation_omits_agent_bar_while_disconnected_keeps_guide() {
    let area = Rect::new(0, 0, 100, 30);
    let mut lx = automation_lx();
    lx.openclaw.selected_agent = "lily".into();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };

    assert!(
        layout_with_openclaw(area, &lx, Some(ctx))
            .inventory
            .is_none(),
        "connected Automation welcome view should not reserve an inventory/agent bar"
    );

    let mut buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let text = buffer_text(&buf);
    assert!(!text.contains("Lucy"), "{text}");
    assert!(!text.contains("Amy"), "{text}");

    let rt_off = OpenClawRuntimeState {
        status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
        ..Default::default()
    };
    let ctx_off = OpenClawUiContext {
        runtime: &rt_off,
        config: &cfg,
        now_ms: NOW_MS,
    };
    assert!(
        layout_with_openclaw(area, &lx, Some(ctx_off))
            .inventory
            .is_some(),
        "disconnected Automation welcome view should keep guide card inventory"
    );
}

#[test]
fn input_permission_label_renders_only_in_native_entry_for_welcome_and_chat() {
    let area = Rect::new(0, 0, 90, 28);
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };
    let label = SandboxMode::WorkspaceWrite.short_label();

    for loading_session in [false, true] {
        let mut native = Lx::new();
        native.entry = LxEntry::Native;
        native.chat.loading_session = loading_session;
        let mut native_buf = Buffer::empty(area);
        let _ = render_with_openclaw(
            area,
            &mut native_buf,
            &native,
            true,
            None,
            &mut PaneCache::default(),
            SandboxMode::WorkspaceWrite,
            Some(ctx),
        );
        let native_text = buffer_text(&native_buf);
        assert!(
            native_text.contains(label),
            "Native (loading_session={loading_session}) should render {label:?} in:\n{native_text}"
        );

        let mut auto = automation_lx();
        auto.chat.loading_session = loading_session;
        let mut auto_buf = Buffer::empty(area);
        let _ = render_with_openclaw(
            area,
            &mut auto_buf,
            &auto,
            true,
            None,
            &mut PaneCache::default(),
            SandboxMode::WorkspaceWrite,
            Some(ctx),
        );
        let auto_text = buffer_text(&auto_buf);
        assert!(
            !auto_text.contains(label),
            "Automation (loading_session={loading_session}) must hide {label:?} in:\n{auto_text}"
        );
    }
}

#[test]
fn welcome_screen_disconnected_renders_friendly_guides_and_button_hits() {
    let area = Rect::new(0, 0, 90, 32);
    let lx = automation_lx();
    let cfg = OpenClawSettings::default();

    let cases = [
        (
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
            "not configured yet",
            vec![
                OpenClawGuideAction::AutoDetect,
                OpenClawGuideAction::OpenSettings,
            ],
        ),
        (
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::GatewayUnreachable {
                url: "ws://127.0.0.1:18789".into(),
                detail: "connection refused".into(),
            }),
            "openclaw gateway start",
            vec![
                OpenClawGuideAction::Retry,
                OpenClawGuideAction::OpenSettings,
            ],
        ),
        (
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::AuthFailed {
                code: "unauthorized".into(),
                message: "bad token".into(),
            }),
            "authentication failed",
            vec![
                OpenClawGuideAction::AutoDetect,
                OpenClawGuideAction::OpenSettings,
            ],
        ),
        (
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
            "integration is disabled",
            vec![OpenClawGuideAction::OpenSettings],
        ),
    ];

    for (conn_status, expected_snippet, expected_actions) in cases {
        let rt = OpenClawRuntimeState {
            status: conn_status.clone(),
            ..Default::default()
        };
        let ctx = OpenClawUiContext {
            runtime: &rt,
            config: &cfg,
            now_ms: NOW_MS,
        };
        let mut buf = Buffer::empty(area);
        let _ = render_with_openclaw(
            area,
            &mut buf,
            &lx,
            true,
            None,
            &mut PaneCache::default(),
            SandboxMode::WorkspaceWrite,
            Some(ctx),
        );
        let text = buffer_text(&buf);
        assert!(
            text.contains(expected_snippet),
            "missing {expected_snippet:?} in:\n{text}"
        );

        let inv = layout_with_openclaw(area, &lx, Some(ctx))
            .inventory
            .expect("guide card");
        let (_, hits) = brand::place_openclaw_guide(inv, &rt.status);
        let actual_actions: Vec<OpenClawGuideAction> = hits.iter().map(|h| h.action).collect();
        assert_eq!(actual_actions, expected_actions);
        for hit in &hits {
            assert_eq!(
                openclaw_guide_hit(area, &lx, &rt, &cfg, hit.rect.x, hit.rect.y),
                Some(hit.action)
            );
        }
    }
}

#[test]
fn status_bar_renders_heartbeat_indicator_and_records_hit_rect() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = automation_lx();
    lx.openclaw.selected_agent = "lily".into();
    lx.openclaw.model_override = Some("google/gemini-3.8-flash".into());
    let cfg = OpenClawSettings::default();

    // 1. 已连接 + 2 running + cron 8m。
    let mut rt = connected_runtime();
    rt.tasks = vec![
        OpenClawTaskRow {
            id: "t1".into(),
            title: "Build".into(),
            status: "running".into(),
            agent_id: Some("lily".into()),
            session_key: None,
            summary: None,
            progress: None,
            started_at_ms: Some(NOW_MS - 5_000),
            updated_at_ms: None,
            can_cancel: true,
            can_retry: false,
        },
        OpenClawTaskRow {
            id: "t2".into(),
            title: "Lint".into(),
            status: "running".into(),
            agent_id: Some("main".into()),
            session_key: None,
            summary: None,
            progress: None,
            started_at_ms: Some(NOW_MS - 2_000),
            updated_at_ms: None,
            can_cancel: true,
            can_retry: false,
        },
    ];
    rt.cron_jobs = vec![OpenClawCronJob {
        id: "c1".into(),
        name: "Drink water".into(),
        schedule_label: "every 1h".into(),
        enabled: true,
        agent_id: Some("lily".into()),
        session_key: None,
        next_run_at_ms: Some(NOW_MS + 8 * 60_000),
        last_run_at_ms: None,
        last_status: None,
        last_summary: None,
    }];
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };
    let bar = Rect::new(1, area.bottom() - 1, area.width - 2, 1);
    let lay = status::layout_openclaw(bar, &lx, ctx);
    assert!(!lay.openclaw_indicator.is_empty());

    let mut buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let row_str: String = (bar.x..bar.right())
        .map(|x| buf[(x, bar.y)].symbol())
        .collect();
    assert!(row_str.contains("Lily"), "{row_str}");
    assert!(row_str.contains("google/gemini-3.8-flash"), "{row_str}");
    assert!(row_str.contains("● 2 running · cron 8m"), "{row_str}");
    assert_eq!(buf[(lay.openclaw_indicator.x, bar.y)].fg, Color::Green);
    assert!(
        crate::ui::main_content::lx::openclaw_hit::openclaw_status_indicator_hit_with_ctx(
            area,
            &lx,
            ctx,
            lay.openclaw_indicator.x,
            bar.y
        )
    );

    // 2. 离线态。
    rt.status = OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::GatewayUnreachable {
        url: "ws://127.0.0.1:18789".into(),
        detail: "refused".into(),
    });
    let ctx_off = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };
    let mut buf_off = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_off,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx_off),
    );
    let off_str: String = (bar.x..bar.right())
        .map(|x| buf_off[(x, bar.y)].symbol())
        .collect();
    assert!(off_str.contains("○ OpenClaw offline"), "{off_str}");
}

#[test]
fn input_send_mode_pill_and_queue_strip_render_and_hit_test() {
    let area = Rect::new(0, 0, 80, 20);
    let mut lx = automation_lx();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };

    // 空闲态：底边框保持干净，无模式徽标。
    let mut idle_buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut idle_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let idle_text = buffer_text(&idle_buf);
    assert!(!idle_text.contains("Steer [Tab]"));
    assert!(!idle_text.contains("Queue"));
    assert!(!idle_text.contains("Interrupt"));

    // 运行态：三种发送策略 + 排队预览条。
    lx.chat.request = busy_request();
    lx.openclaw.queued.push_back(QueuedOpenClawMessage {
        id: 1,
        text: "first queued prompt".into(),
        attachments: Vec::new(),
        created_at_ms: NOW_MS,
    });
    lx.openclaw.queued.push_back(QueuedOpenClawMessage {
        id: 2,
        text: "second queued prompt".into(),
        attachments: Vec::new(),
        created_at_ms: NOW_MS,
    });

    for (mode, expected_badge) in [
        (OpenClawSendMode::Steer, "Steer [Tab]"),
        (OpenClawSendMode::Queue, "Queue (2) [Tab]"),
        (OpenClawSendMode::Interrupt, "Interrupt [Tab]"),
    ] {
        lx.openclaw.send_mode = mode;
        let mut buf = Buffer::empty(area);
        let _ = render_with_openclaw(
            area,
            &mut buf,
            &lx,
            true,
            None,
            &mut PaneCache::default(),
            SandboxMode::WorkspaceWrite,
            Some(ctx),
        );
        let text = buffer_text(&buf);
        assert!(
            text.contains(expected_badge),
            "missing {expected_badge} in:\n{text}"
        );
        assert!(text.contains("[queue #1]"), "{text}");
        assert!(text.contains("↑ edit · click list"), "{text}");

        let input_r = layout_with_openclaw(area, &lx, Some(ctx))
            .input
            .expect("input");
        assert!(openclaw_send_mode_hit(
            area,
            &lx,
            input_r.right() - 3,
            input_r.bottom() - 1
        ));
        let strip_r = layout_with_openclaw(area, &lx, Some(ctx))
            .pending
            .expect("queue strip");
        assert!(openclaw_queue_strip_hit(
            area,
            &lx,
            strip_r.x + 2,
            strip_r.y
        ));
    }
}

#[test]
fn three_tab_tasks_panel_renders_tabs_scope_and_inline_confirm() {
    let area = Rect::new(0, 0, 96, 28);
    let mut lx = automation_lx();
    lx.openclaw.selected_agent = "lily".into();

    let mut rt = connected_runtime();
    rt.tasks = vec![OpenClawTaskRow {
        id: "t1".into(),
        title: "Refactor protocol".into(),
        status: "running".into(),
        agent_id: Some("lily".into()),
        session_key: Some("agent:lily:main".into()),
        summary: None,
        progress: Some("step 2/4".into()),
        started_at_ms: Some(NOW_MS - 15_000),
        updated_at_ms: None,
        can_cancel: true,
        can_retry: false,
    }];
    rt.cron_jobs = vec![OpenClawCronJob {
        id: "c1".into(),
        name: "Water reminder".into(),
        schedule_label: "0 * * * *".into(),
        enabled: true,
        agent_id: Some("lily".into()),
        session_key: None,
        next_run_at_ms: Some(NOW_MS + 12 * 60_000),
        last_run_at_ms: None,
        last_status: Some("ok".into()),
        last_summary: Some("Drink water".into()),
    }];
    rt.cron_runs.insert(
        "c1".into(),
        vec![OpenClawCronRunRow {
            id: "r1".into(),
            started_at_ms: Some(NOW_MS - 60_000),
            finished_at_ms: Some(NOW_MS - 59_000),
            status: "ok".into(),
            summary: Some("sent reminder".into()),
        }],
    );
    rt.sessions.push(OpenClawSessionRow {
        key: "agent:lily:sub1".into(),
        session_id: Some("s1".into()),
        agent_id: Some("lily".into()),
        label: Some("worker-1".into()),
        derived_title: None,
        last_message: None,
        updated_at_ms: None,
        has_active_run: true,
        active_run_ids: vec!["run1".into()],
        spawned_by: Some("agent:lily:main".into()),
        model: None,
    });

    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };

    // Tab 1: Tasks
    lx.slash = Some(SlashPanel::OpenClawTask(Box::new(OpenClawTaskPanel {
        active_tab: OpenClawTaskTab::Tasks,
        scope: OpenClawTaskScope::CurrentAgent,
        ..Default::default()
    })));
    let mut buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let text = buffer_text(&buf);
    assert!(text.contains("[Tasks (1)]"), "{text}");
    assert!(text.contains("[Schedule (1)]"), "{text}");
    assert!(text.contains("[Agents (1)]"), "{text}");
    assert!(text.contains("[Current: lily]"), "{text}");
    assert!(text.contains("Refactor protocol"), "{text}");
    assert!(text.contains("15s"), "{text}");

    let hits = draw_panel(area, &mut Buffer::empty(area), &lx, &rt, &cfg, NOW_MS).expect("hits");
    assert_eq!(
        panel_hit(
            area,
            &lx,
            &rt,
            &cfg,
            NOW_MS,
            hits.tabs[1].1.x,
            hits.tabs[1].1.y
        ),
        Some(OpenClawTaskHit::Tab(OpenClawTaskTab::Schedule))
    );
    assert_eq!(
        panel_hit(area, &lx, &rt, &cfg, NOW_MS, hits.scope.x, hits.scope.y),
        Some(OpenClawTaskHit::ToggleScope)
    );
    assert_eq!(
        panel_hit(
            area,
            &lx,
            &rt,
            &cfg,
            NOW_MS,
            hits.rows[0].0.x + 1,
            hits.rows[0].0.y
        ),
        Some(OpenClawTaskHit::Row(0))
    );

    // Tab 2: Schedule + expanded runs + inline delete confirmation
    lx.slash = Some(SlashPanel::OpenClawTask(Box::new(OpenClawTaskPanel {
        active_tab: OpenClawTaskTab::Schedule,
        scope: OpenClawTaskScope::All,
        expanded_cron_job_id: Some("c1".into()),
        confirm_delete_cron_id: Some("c1".into()),
        ..Default::default()
    })));
    let mut buf_sched = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_sched,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let sched_text = buffer_text(&buf_sched);
    assert!(sched_text.contains("[All OpenClaw]"), "{sched_text}");
    assert!(sched_text.contains("Water reminder"), "{sched_text}");
    assert!(
        sched_text.contains("Press d again to delete"),
        "{sched_text}"
    );
    assert!(sched_text.contains("sent reminder"), "{sched_text}");

    // Tab 3: Agents + spawned subagent
    lx.slash = Some(SlashPanel::OpenClawTask(Box::new(OpenClawTaskPanel {
        active_tab: OpenClawTaskTab::Agents,
        scope: OpenClawTaskScope::All,
        ..Default::default()
    })));
    let mut buf_agents = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_agents,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let agents_text = buffer_text(&buf_agents);
    assert!(agents_text.contains("[Agents (4)]"), "{agents_text}");
    assert!(agents_text.contains("Working (1)"), "{agents_text}");
    assert!(agents_text.contains("subagent worker-1"), "{agents_text}");
}

#[test]
fn top_alert_banner_renders_across_workspace_modes_and_handles_button_hits() {
    let mut state = AppState::demo();
    let now = Instant::now();
    state.openclaw_alert = Some(OpenClawAlert {
        id: 1,
        title: "Water reminder".into(),
        body: "Time to drink a glass of water!".into(),
        session_key: Some("agent:lily:main".into()),
        agent_id: Some("lily".into()),
        created_at: now,
        expires_at: now + Duration::from_secs(12),
        hovered: false,
    });

    // 工作区终端主视图下也必须清晰渲染顶部横幅。
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    terminal
        .draw(|frame| crate::ui::render(frame, &state, &config))
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let text = buffer_text(buf);
    assert!(text.contains("◆ Water reminder"), "{text}");
    assert!(text.contains("Time to drink a glass of water!"), "{text}");
    assert!(text.contains("[ ↵ Open ]"), "{text}");
    assert!(text.contains("[ × ]"), "{text}");

    let screen = Rect::new(0, 0, 100, 24);
    let lay =
        alert_layout(screen, state.openclaw_alert.as_ref().expect("alert")).expect("alert layout");
    assert_eq!(
        openclaw_alert_hit(screen, &state, lay.open_button.x, lay.open_button.y),
        Some(OpenClawAlertAction::Open)
    );
    assert_eq!(
        openclaw_alert_hit(screen, &state, lay.dismiss_button.x, lay.dismiss_button.y),
        Some(OpenClawAlertAction::Dismiss)
    );
    assert_eq!(openclaw_alert_hit(screen, &state, 0, 0), None);
}

#[test]
fn slash_panel_renders_agents_and_queue_items() {
    let area = Rect::new(0, 0, 90, 24);
    let mut lx = automation_lx();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };

    // 1. `/agent` 面板显示点、名称、模型与 [active]。
    lx.slash = Some(SlashPanel::OpenClawAgent(Box::new(
        OpenClawAgentPanel::new(sample_agents(), "lily"),
    )));
    let mut buf_agent = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_agent,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let agent_text = buffer_text(&buf_agent);
    assert!(agent_text.contains("● Lily"), "{agent_text}");
    assert!(agent_text.contains("[active]"), "{agent_text}");
    assert!(
        agent_text.contains("google/gemini-3.8-flash"),
        "{agent_text}"
    );

    // 3. `OpenClawQueue` 面板显示序号、预览与提示底栏。
    lx.slash = Some(SlashPanel::OpenClawQueue(Box::new(
        OpenClawQueuePanel::new(vec![QueuedOpenClawMessage {
            id: 1,
            text: "queued task alpha".into(),
            attachments: Vec::new(),
            created_at_ms: NOW_MS,
        }]),
    )));
    let mut buf_queue = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_queue,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let queue_text = buffer_text(&buf_queue);
    assert!(queue_text.contains("#1"), "{queue_text}");
    assert!(queue_text.contains("queued task alpha"), "{queue_text}");
    assert!(
        queue_text.contains(text::OPENCLAW_QUEUE_PANEL_FOOTER),
        "{queue_text}"
    );
}

#[test]
fn entry_hit_with_openclaw_tracks_rendered_tabs_on_short_connected_automation_pane() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = automation_lx();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
    };

    let lay = layout_with_openclaw(area, &lx, Some(ctx));
    assert_eq!(lay.entries.len(), LxEntry::ALL.len());

    let mut buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let text = buffer_text(&buf);
    for (entry, rect) in &lay.entries {
        let label = crate::ui::text::lx_entry_label(*entry);
        let row_text: String = (rect.x..rect.right())
            .map(|x| buf[(x, rect.y)].symbol())
            .collect();
        assert_eq!(row_text, label, "rendered label mismatch in:\n{text}");
        assert_eq!(
            entry_hit_with_openclaw(area, &lx, Some(ctx), rect.x + 1, rect.y),
            Some(*entry)
        );
        // 缺少 OpenClaw 上下文时会按未连接引导卡预留高度上移入口行，导致同坐标无法命中。
        assert_eq!(entry_hit(area, &lx, rect.x + 1, rect.y), None);
    }
    assert_eq!(
        entry_hit_with_openclaw(area, &lx, Some(ctx), area.x, area.y),
        None
    );
}
