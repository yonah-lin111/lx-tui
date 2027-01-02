//! OpenClaw / Automation 模式渲染与命中单测：
//! 欢迎页断连引导卡与已连接态无 Agent 切换条、输入框权限标签显隐、
//! 状态栏心跳指示器与 `n notice` 徽标、运行中发送策略徽标与排队条、3 标签 `/tasks` 面板与 `/agent` / 队列面板。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::app::state::lx::OpenClawAgentPickerEntry;
use crate::app::state::{
    Lx, LxEntry, OpenClawAgentPanel, OpenClawQueuePanel, OpenClawRuntimeState, OpenClawSendMode,
    QueuedOpenClawMessage, RequestKey, RequestState, SlashPanel,
};
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile, OpenClawSettings};
use crate::config::sandbox::SandboxMode;
use crate::openclaw::{
    OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob, OpenClawDisconnectReason,
    OpenClawTaskRow,
};
use crate::tiling::PaneId;
use crate::ui::main_content::lx::{
    OpenClawGuideAction, OpenClawUiContext, PaneCache, brand, entry_hit_with_openclaw,
    layout_with_openclaw, openclaw_agent_pill_hit_with_ctx, openclaw_guide_hit,
    openclaw_notice_hit_with_ctx, openclaw_notice_rect, openclaw_queue_strip_hit,
    openclaw_send_mode_hit, openclaw_status_indicator_hit_with_ctx, render_with_openclaw,
    slash_item_at, status,
};
use crate::ui::text;

const NOW_MS: i64 = 1_000_000;

fn oc_ctx<'a>(
    runtime: &'a OpenClawRuntimeState,
    config: &'a OpenClawSettings,
) -> OpenClawUiContext<'a> {
    OpenClawUiContext {
        runtime,
        config,
        now_ms: NOW_MS,
        notice_count: 0,
        notice_has_failure: false,
    }
}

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
    let mut rt = OpenClawRuntimeState::default();
    let gw = rt.ensure_gateway(LOCAL_GATEWAY_ID);
    gw.status = OpenClawConnStatus::Connected;
    gw.agents = sample_agents();
    rt
}

fn picker_entries(
    gateway_id: &str,
    gateway_name: &str,
    is_local: bool,
    agents: Vec<OpenClawAgentInfo>,
) -> Vec<OpenClawAgentPickerEntry> {
    agents
        .into_iter()
        .map(|agent| OpenClawAgentPickerEntry {
            gateway_id: gateway_id.to_string(),
            gateway_name: gateway_name.to_string(),
            is_local,
            agent,
        })
        .collect()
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
    let ctx = oc_ctx(&rt, &cfg);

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

    let mut rt_off = OpenClawRuntimeState::default();
    rt_off.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured);
    let ctx_off = oc_ctx(&rt_off, &cfg);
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
    let ctx = oc_ctx(&rt, &cfg);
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
        let mut rt = OpenClawRuntimeState::default();
        rt.ensure_gateway(LOCAL_GATEWAY_ID).status = conn_status.clone();
        let ctx = oc_ctx(&rt, &cfg);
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
        let (_, hits) = brand::place_openclaw_guide(inv, rt.status_for(LOCAL_GATEWAY_ID));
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
    {
        let gw = rt.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.tasks = vec![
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
        gw.cron_jobs = vec![OpenClawCronJob {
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
    }
    let ctx = oc_ctx(&rt, &cfg);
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
    rt.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::GatewayUnreachable {
            url: "ws://127.0.0.1:18789".into(),
            detail: "refused".into(),
        });
    let ctx_off = oc_ctx(&rt, &cfg);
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
    let ctx = oc_ctx(&rt, &cfg);

    // 空闲态：底边框始终显示默认 `Send: Steer`，不含快捷键提示且可点击。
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
    assert!(idle_text.contains("Send: Steer"), "{idle_text}");
    assert!(!idle_text.contains("[Tab]"), "{idle_text}");
    assert!(!idle_text.contains("Shift+Tab"), "{idle_text}");
    let idle_input_r = layout_with_openclaw(area, &lx, Some(ctx))
        .input
        .expect("idle input");
    assert!(openclaw_send_mode_hit(
        area,
        &lx,
        idle_input_r.right() - 3,
        idle_input_r.bottom() - 1
    ));

    // 窄宽降级：放不下 `Send: Steer` 时仅保留纯模式名 `Steer`。
    let narrow_area = Rect::new(0, 0, 12, 16);
    let mut narrow_buf = Buffer::empty(narrow_area);
    let _ = render_with_openclaw(
        narrow_area,
        &mut narrow_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let narrow_text = buffer_text(&narrow_buf);
    assert!(narrow_text.contains("Steer"), "{narrow_text}");
    assert!(!narrow_text.contains("Send: Steer"), "{narrow_text}");

    // 运行态：三种发送策略（不含快捷键提示）+ 排队预览条。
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
        (OpenClawSendMode::Steer, "Send: Steer"),
        (OpenClawSendMode::Queue, "Send: Queue (2)"),
        (OpenClawSendMode::Interrupt, "Send: Interrupt"),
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
        assert!(!text.contains("[Tab]"), "{text}");
        assert!(!text.contains("Shift+Tab"), "{text}");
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
fn status_bar_notice_badge_renders_styles_degrades_and_hit_tests() {
    let area = Rect::new(0, 0, 90, 16);
    let mut lx = automation_lx();
    lx.openclaw.selected_agent = "lily".into();
    lx.openclaw.model_override = Some("google/gemini-3.8-flash".into());
    lx.chat.status.context_limit = Some(100_000);
    lx.chat.status.input_tokens = Some(25_000);
    let cfg = OpenClawSettings::default();
    let mut rt = connected_runtime();
    rt.ensure_gateway(LOCAL_GATEWAY_ID).cron_jobs = vec![OpenClawCronJob {
        id: "c1".into(),
        name: "Brief".into(),
        schedule_label: "0 * * * *".into(),
        enabled: true,
        agent_id: Some("lily".into()),
        session_key: None,
        next_run_at_ms: Some(NOW_MS + 8 * 60_000),
        last_run_at_ms: None,
        last_status: None,
        last_summary: None,
    }];

    let bar = Rect::new(1, area.bottom() - 1, area.width - 2, 1);

    // 1. 0 条通知：完全隐藏，不占宽度且不可命中。
    let ctx_zero = oc_ctx(&rt, &cfg);
    let lay_zero = status::layout_openclaw(bar, &lx, ctx_zero);
    assert!(lay_zero.openclaw_notice.is_empty());
    assert!(openclaw_notice_rect(area, &lx, ctx_zero).is_none());
    assert!(!openclaw_notice_hit_with_ctx(
        area, &lx, ctx_zero, bar.x, bar.y
    ));

    // 2. 3 条普通通知（无失败）：Cyan BOLD，`3 notice · ● OpenClaw · cron 8m`，精确命中。
    let ctx_ok = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
        notice_count: 3,
        notice_has_failure: false,
    };
    let lay_ok = status::layout_openclaw(bar, &lx, ctx_ok);
    assert!(!lay_ok.openclaw_notice.is_empty());
    assert_eq!(
        lay_ok.openclaw_notice.right() + 3,
        lay_ok.openclaw_indicator.x,
        "notice 左侧紧接 ` · ` 再到指示器"
    );
    let mut buf_ok = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_ok,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx_ok),
    );
    let row_ok: String = (bar.x..bar.right())
        .map(|x| buf_ok[(x, bar.y)].symbol())
        .collect();
    assert!(
        row_ok.contains("3 notice · ● OpenClaw · cron 8m"),
        "{row_ok}"
    );
    assert_eq!(buf_ok[(lay_ok.openclaw_notice.x, bar.y)].fg, Color::Cyan);
    assert!(
        buf_ok[(lay_ok.openclaw_notice.x, bar.y)]
            .modifier
            .contains(Modifier::BOLD)
    );
    // 分隔点用 muted（DIM）。
    assert!(
        buf_ok[(lay_ok.openclaw_notice.right() + 1, bar.y)]
            .modifier
            .contains(Modifier::DIM)
    );

    let n_rect = openclaw_notice_rect(area, &lx, ctx_ok).expect("notice rect");
    assert_eq!(n_rect, lay_ok.openclaw_notice);
    assert!(openclaw_notice_hit_with_ctx(
        area, &lx, ctx_ok, n_rect.x, n_rect.y
    ));
    assert!(!openclaw_status_indicator_hit_with_ctx(
        area, &lx, ctx_ok, n_rect.x, n_rect.y
    ));
    assert!(openclaw_status_indicator_hit_with_ctx(
        area,
        &lx,
        ctx_ok,
        lay_ok.openclaw_indicator.x,
        bar.y
    ));
    assert!(!openclaw_notice_hit_with_ctx(
        area,
        &lx,
        ctx_ok,
        lay_ok.openclaw_indicator.x,
        bar.y
    ));

    // 3. 含失败通知（1 条）：Yellow BOLD + `1 notice`。
    let ctx_fail = OpenClawUiContext {
        runtime: &rt,
        config: &cfg,
        now_ms: NOW_MS,
        notice_count: 1,
        notice_has_failure: true,
    };
    let mut buf_fail = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut buf_fail,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx_fail),
    );
    let lay_fail = status::layout_openclaw(bar, &lx, ctx_fail);
    let row_fail: String = (bar.x..bar.right())
        .map(|x| buf_fail[(x, bar.y)].symbol())
        .collect();
    assert!(row_fail.contains("1 notice · ● OpenClaw"), "{row_fail}");
    assert_eq!(
        buf_fail[(lay_fail.openclaw_notice.x, bar.y)].fg,
        Color::Yellow
    );
    assert!(
        buf_fail[(lay_fail.openclaw_notice.x, bar.y)]
            .modifier
            .contains(Modifier::BOLD)
    );

    // 4. 窄宽度优先保留 `n notice` 与指示器圆点（先丢 Context/Model、再缩短 OpenClaw 后缀）。
    let narrow = Rect::new(0, 0, 26, 1);
    let mut narrow_buf = Buffer::empty(narrow);
    status::render_with_openclaw(&mut narrow_buf, narrow, &lx, Some(ctx_ok));
    let narrow_line = buffer_text(&narrow_buf);
    assert!(
        narrow_line.contains("3 notice"),
        "窄宽度下必须完整保留 `3 notice`: {narrow_line:?}"
    );
    assert!(
        narrow_line.contains("●"),
        "窄宽度下必须保留状态圆点: {narrow_line:?}"
    );
    assert!(
        !narrow_line.contains("cron 8m"),
        "窄宽度优先缩短 OpenClaw 后缀: {narrow_line:?}"
    );
}

#[test]
fn slash_panel_renders_agents_and_queue_items() {
    let area = Rect::new(0, 0, 90, 24);
    let mut lx = automation_lx();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = oc_ctx(&rt, &cfg);

    // 1. `/agent` 面板显示分组头、点、名称、模型与 [active]。
    lx.slash = Some(SlashPanel::OpenClawAgent(Box::new(
        OpenClawAgentPanel::new(
            picker_entries(LOCAL_GATEWAY_ID, "Local", true, sample_agents()),
            Some((LOCAL_GATEWAY_ID.into(), "lily".into())),
        ),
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
    assert!(agent_text.contains("── Local ──"), "{agent_text}");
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
    let ctx = oc_ctx(&rt, &cfg);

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
        assert_eq!(
            entry_hit_with_openclaw(area, &lx, None, rect.x + 1, rect.y),
            None
        );
    }
    assert_eq!(
        entry_hit_with_openclaw(area, &lx, Some(ctx), area.x, area.y),
        None
    );
}

#[test]
fn multi_host_status_pill_grouped_agent_headers_and_pairing_guide_render() {
    let cfg = OpenClawSettings {
        enabled: true,
        default_gateway: LOCAL_GATEWAY_ID.into(),
        gateways: vec![
            OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.into(),
                name: "Local".into(),
                enabled: true,
                gateway_url: "ws://127.0.0.1:18789".into(),
                auth_token: "t1".into(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: false,
            },
            OpenClawGatewayProfile {
                id: "lab-mac".into(),
                name: "Lab Mac mini".into(),
                enabled: true,
                gateway_url: "ws://192.168.1.50:18789".into(),
                auth_token: "t2".into(),
                device_token: String::new(),
                default_agent: "coder".into(),
                allow_empty_token: false,
            },
        ],
        ..OpenClawSettings::default()
    };

    let mut rt = connected_runtime();
    {
        let lab = rt.ensure_gateway("lab-mac");
        lab.status = OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired {
            request_id: Some("req-42".into()),
            device_id: "dev-abc".into(),
            message: "pairing required".into(),
        });
    }

    // 1. PairingRequired 欢迎引导卡渲染 Request ID 与审批命令及 Retry/Open Settings 按钮命中
    let area = Rect::new(0, 0, 96, 32);
    let mut lx = automation_lx();
    lx.openclaw.selected_gateway = "lab-mac".into();
    lx.openclaw.selected_agent = "coder".into();
    let ctx = oc_ctx(&rt, &cfg);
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
    let rendered = buffer_text(&buf);
    assert!(rendered.contains("Device pairing required"), "{rendered}");
    assert!(rendered.contains("Request ID: req-42"), "{rendered}");
    assert!(
        rendered.contains("openclaw devices approve req-42"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Lab Mac mini / coder"),
        "bottom bar must show Host / Agent pill: {rendered}"
    );

    let inv = layout_with_openclaw(area, &lx, Some(ctx))
        .inventory
        .expect("pairing guide");
    let (_, guide_hits) = brand::place_openclaw_guide(inv, rt.status_for("lab-mac"));
    assert_eq!(guide_hits.len(), 2);
    assert_eq!(
        openclaw_guide_hit(
            area,
            &lx,
            &rt,
            &cfg,
            guide_hits[0].rect.x,
            guide_hits[0].rect.y
        ),
        Some(OpenClawGuideAction::Retry)
    );

    // 底栏左侧 `Host / Agent` 胶囊命中测试与窄宽截断主机名保 Agent 名
    let bar = Rect::new(1, area.bottom() - 1, area.width - 2, 1);
    let pill_lay = status::layout_openclaw(bar, &lx, ctx);
    assert!(!pill_lay.openclaw_agent_pill.is_empty());
    assert!(openclaw_agent_pill_hit_with_ctx(
        area,
        &lx,
        ctx,
        pill_lay.openclaw_agent_pill.x,
        bar.y
    ));

    let narrow_bar = Rect::new(0, 0, 34, 1);
    let mut narrow_buf = Buffer::empty(narrow_bar);
    status::render_with_openclaw(&mut narrow_buf, narrow_bar, &lx, Some(ctx));
    let narrow_line = buffer_text(&narrow_buf);
    assert!(
        narrow_line.contains("coder"),
        "narrow bar must keep agent name: {narrow_line}"
    );

    // 2. 多主机分组 `/agent` 面板：组头不可点（None），Agent 行映射回 filtered 索引
    let mut entries = picker_entries(LOCAL_GATEWAY_ID, "Local", true, sample_agents());
    entries.extend(picker_entries(
        "lab-mac",
        "Lab Mac mini",
        false,
        vec![OpenClawAgentInfo {
            id: "coder".into(),
            name: "Coder".into(),
            model: Some("anthropic/claude-4.5".into()),
            is_default: true,
        }],
    ));
    lx.slash = Some(SlashPanel::OpenClawAgent(Box::new(
        OpenClawAgentPanel::new(entries, Some(("lab-mac".into(), "coder".into()))),
    )));
    let mut group_buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut group_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let group_text = buffer_text(&group_buf);
    assert!(group_text.contains("── Local ──"), "{group_text}");
    assert!(group_text.contains("── Lab Mac mini ──"), "{group_text}");
    assert!(group_text.contains("● Coder"), "{group_text}");

    let panel_lay = crate::ui::main_content::lx::slash_layout(area, &lx).expect("slash layout");
    // 第 0 行是 `── Local ──` 组头，点击不得选中条目；第 1 行是第 0 个 filtered 项
    assert_eq!(
        slash_item_at(area, &lx, panel_lay.content.x + 2, panel_lay.content.y),
        None
    );
    assert_eq!(
        slash_item_at(area, &lx, panel_lay.content.x + 2, panel_lay.content.y + 1),
        Some(0)
    );
}

#[test]
fn resume_host_selector_renders_address_status_and_stage2_uses_esc_back() {
    use crate::app::state::{
        HistoryEntry, HistoryPanel, OpenClawResumeHostEntry, OpenClawResumeHostPanel,
    };

    let area = Rect::new(0, 0, 88, 22);
    let mut lx = automation_lx();
    let rt = connected_runtime();
    let cfg = OpenClawSettings::default();
    let ctx = oc_ctx(&rt, &cfg);

    // 第一级：OpenClaw 主机选择面板（显示主机名 + IP:Port + 右侧连接状态，支持点击命中）
    lx.slash = Some(SlashPanel::OpenClawResumeHost(Box::new(
        OpenClawResumeHostPanel::new(
            vec![
                OpenClawResumeHostEntry {
                    gateway_id: LOCAL_GATEWAY_ID.into(),
                    name: "Local".into(),
                    address: "127.0.0.1:18789".into(),
                    status_tag: "connected",
                    connected: true,
                },
                OpenClawResumeHostEntry {
                    gateway_id: "yonah-deploy".into(),
                    name: "Yonah deploy".into(),
                    address: "192.168.210.219:18789".into(),
                    status_tag: "pairing",
                    connected: false,
                },
            ],
            Some(LOCAL_GATEWAY_ID.into()),
            None,
        ),
    )));
    let mut stage1_buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut stage1_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let stage1_text = buffer_text(&stage1_buf);
    assert!(stage1_text.contains("OpenClaw"), "{stage1_text}");
    assert!(stage1_text.contains("Local"), "{stage1_text}");
    assert!(stage1_text.contains("127.0.0.1:18789"), "{stage1_text}");
    assert!(stage1_text.contains("connected"), "{stage1_text}");
    assert!(stage1_text.contains("Yonah deploy"), "{stage1_text}");
    assert!(
        stage1_text.contains("192.168.210.219:18789"),
        "{stage1_text}"
    );
    assert!(stage1_text.contains("pairing"), "{stage1_text}");

    let lay = crate::ui::main_content::lx::slash_layout(area, &lx).expect("stage1 layout");
    assert_eq!(
        slash_item_at(area, &lx, lay.content.x + 2, lay.content.y),
        Some(0)
    );
    assert_eq!(
        slash_item_at(area, &lx, lay.content.x + 2, lay.content.y + 1),
        Some(1)
    );

    // 第二级：Automation /resume 会话列表底栏显示 esc back，且标题不含主机名
    let mut history = HistoryPanel {
        entries: vec![HistoryEntry {
            session_id: "openclaw:yonah-deploy:agent:atlas:s1".into(),
            title: "atlas: Remote check".into(),
            status: "idle".into(),
            entry_mode: None,
            updated_at_ms: NOW_MS - 60_000,
            is_favorite: false,
            favorited_at_ms: None,
            live_status: None,
        }],
        loading: false,
        current: None,
        now_ms: NOW_MS,
        ..Default::default()
    };
    history.refilter("");
    lx.slash = Some(SlashPanel::History(Box::new(history)));

    let mut stage2_buf = Buffer::empty(area);
    let _ = render_with_openclaw(
        area,
        &mut stage2_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        SandboxMode::WorkspaceWrite,
        Some(ctx),
    );
    let stage2_text = buffer_text(&stage2_buf);
    assert!(stage2_text.contains("Resume"), "{stage2_text}");
    assert!(stage2_text.contains("atlas: Remote check"), "{stage2_text}");
    assert!(!stage2_text.contains("Yonah deploy"), "{stage2_text}");
    assert!(stage2_text.contains("esc back"), "{stage2_text}");
}

#[test]
fn connecting_status_omits_welcome_guide_card_and_matches_connected_layout() {
    let area = Rect::new(0, 0, 90, 26);
    let lx = automation_lx();
    let cfg = OpenClawSettings::default();

    let mut connecting_rt = OpenClawRuntimeState::default();
    connecting_rt.ensure_gateway(LOCAL_GATEWAY_ID).status = OpenClawConnStatus::Connecting;
    let connected_rt = connected_runtime();

    let lay_connecting = layout_with_openclaw(area, &lx, Some(oc_ctx(&connecting_rt, &cfg)));
    let lay_connected = layout_with_openclaw(area, &lx, Some(oc_ctx(&connected_rt, &cfg)));

    assert!(
        lay_connecting.inventory.is_none(),
        "Connecting 瞬态握手期间不得弹出欢迎页引导卡"
    );
    assert_eq!(
        lay_connecting.entries, lay_connected.entries,
        "Connecting -> Connected 切换期间欢迎页入口位置不得跳变"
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
        Some(oc_ctx(&connecting_rt, &cfg)),
    );
    let rendered = buffer_text(&buf);
    assert!(
        rendered.contains(text::OPENCLAW_STATUS_CONNECTING),
        "底栏仍应显示 Connecting... 状态提示:\n{rendered}"
    );
    assert!(!rendered.contains("integration is disabled"), "{rendered}");
    assert!(!rendered.contains("not configured yet"), "{rendered}");
}
