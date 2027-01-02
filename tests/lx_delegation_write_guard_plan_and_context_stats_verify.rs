//! 独立端到端验证套件：覆盖 `lx` 上下文统计首轮显示与自动更新、`update_plan`/`ask`/流式工具等待态渲染、
//! 写前智能识别（A2）、以及 `hybrid_agent` 委派与等待指引对齐。
//!
//! - V1：Daemon 实时 `ContextUsageUpdated` + 中途挂载 `LiveTurnSnapshot.context_tokens` + `TestBackend` 状态栏渲染；
//! - V2：缺失/零 `context_limit` 降级显示与 `SessionExecutionSettled` 立即重算（即使 `LoadChatSession` 未执行）；
//! - V3：`update_plan` 等待态 + 快照组等待态 + `ask` 等待态 + `web_search`/`spawn_agent`/`hybrid_agent` 流式裸 JSON 屏蔽（整屏 `TestBackend` 渲染）；
//! - V4：写前智能识别（`edit`/`apply_patch` 未读直改、已读外部篡改 CAS 拦截、`write` 空文件/`search`/`seed_known_path` 放行、未接触非空文件拦截与 `path:1-20` 选择器防护）；
//! - V5：`hybrid_agent` 工具规格与 `HybridOutcome` 英文自动唤醒文案对齐。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use lx_tui::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, LxEntry, ModelsSnapshot,
    PlanSnapshotView, PlanStepView, RequestState, ToolCallView, ToolDetailView, ToolStatus,
};
use lx_tui::app::update;
use lx_tui::chat::events::PartKind;
use lx_tui::chat::hybrid::{HybridOutcome, hybrid_agent_spec};
use lx_tui::chat::tools::{ReadRegistry, ToolContext, ToolErrorCode, ToolExecutionResult, execute};
use lx_tui::config::ai::{
    AiSettings, ModelConfig, ModelLimit, ModelSelection, ProviderConfig, ProviderOptions,
    ProviderTransport,
};
use lx_tui::daemon::{
    ClientTurnEnv, DaemonClientEvent, DaemonEvent, EventEnvelope, EventFeed, SessionCoordinator,
    SessionSnapshotResponse,
};
use lx_tui::ui;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lx-verify-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::canonicalize(&dir).unwrap_or(dir)
}

fn models_snapshot(limit: Option<ModelLimit>) -> ModelsSnapshot {
    let mut settings = AiSettings::default();
    settings.enabled_providers.push("p".into());
    settings.providers.insert(
        "p".into(),
        ProviderConfig {
            id: "p".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "Provider".into(),
            options: ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                ModelConfig {
                    id: "m".into(),
                    name: "TestModel".into(),
                    transport: None,
                    limit,
                    modalities: None,
                    variants: Default::default(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    ModelsSnapshot { settings }
}

fn render_screen_text(state: &mut AppState, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let config = lx_tui::config::Config::default();
    terminal
        .draw(|frame| ui::render(frame, state, &config))
        .expect("draw ui");
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

async fn drain_sse_events(sub: &mut lx_tui::daemon::EventSubscription) -> Vec<EventEnvelope> {
    let mut events = Vec::new();
    while let Ok(Some(frame)) =
        tokio::time::timeout(std::time::Duration::from_millis(20), sub.recv()).await
    {
        for line in frame.lines() {
            if let Some(json) = line.strip_prefix("data:").map(str::trim)
                && let Ok(env) = serde_json::from_str::<EventEnvelope>(json)
            {
                events.push(env);
            }
        }
    }
    events
}

fn empty_tool_call(
    id: &str,
    name: &str,
    position: i64,
    status: ToolStatus,
    args: &str,
) -> ToolCallView {
    ToolCallView {
        call_id: id.into(),
        name: name.into(),
        position,
        arguments_json: args.into(),
        status,
        summary: None,
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    }
}

/// V1：Daemon 首轮实时 `ContextUsageUpdated`、多步覆盖刷新与中途挂载 `LiveTurnSnapshot.context_tokens` 渲染验证。
#[tokio::test]
async fn v1_daemon_live_context_usage_and_snapshot_attach_render_on_first_turn() {
    let dir = temp_dir("v1-ctx");
    let bus = EventFeed::with_capacity(32);
    let (mut rx, _connected) = bus.subscribe(1, "verify-fp");
    let coord = SessionCoordinator::new(dir.join("lx.db"), bus);

    let (started, _cancel, _steer) = coord
        .begin_run_with_reports(
            "sess-v1".into(),
            dir.to_string_lossy().into_owned(),
            "First turn".into(),
            "u-1".into(),
            "hello".into(),
            Vec::new(),
            None,
            None,
            None,
            "a-1".into(),
            1,
            None,
            1_000,
            ClientTurnEnv::default(),
            Default::default(),
            false,
        )
        .expect("begin_run_with_reports");
    assert_eq!(started.generation, 1);

    // 模拟第一轮步骤 1 收到用量，广播 ContextUsageUpdated。
    coord.emit_context_usage("sess-v1", 18_500, None);
    // 相同数值去重不重复广播。
    coord.emit_context_usage("sess-v1", 18_500, None);

    let mut term_a = AppState::standalone_lx();
    term_a.models = models_snapshot(Some(ModelLimit {
        context: 100_000,
        output: 4_096,
    }));
    let pane_a = term_a.active_tab().layout.focus();
    term_a
        .pane_mut_anywhere(pane_a)
        .expect("pane A")
        .lx
        .chat
        .session_id = Some("sess-v1".into());
    update::refresh_lx_status(&mut term_a, pane_a);

    let events = drain_sse_events(&mut rx).await;
    let ctx_events: Vec<_> = events
        .iter()
        .filter(|e| matches!(e.event, DaemonEvent::ContextUsageUpdated { .. }))
        .collect();
    assert_eq!(ctx_events.len(), 1, "相同 context_tokens 不应重复广播");

    assert!(update::on_daemon_client_event(
        &mut term_a,
        DaemonClientEvent::Events(events),
    ));
    let screen_step1 = render_screen_text(&mut term_a, 100, 30);
    assert!(
        screen_step1.contains("18.5k(19%)"),
        "首轮流式阶段状态栏应实时显示 18.5k(19%):\n{screen_step1}"
    );

    // 模拟步骤 2 用量刷新为 42_000（按最新单步覆盖，不跨步累加）。
    coord.emit_context_usage("sess-v1", 42_000, None);
    let step2_events = drain_sse_events(&mut rx).await;
    assert!(update::on_daemon_client_event(
        &mut term_a,
        DaemonClientEvent::Events(step2_events),
    ));
    let screen_step2 = render_screen_text(&mut term_a, 100, 30);
    assert!(
        screen_step2.contains("42k(42%)"),
        "多步工具循环应自动更新为最新步用量 42k(42%):\n{screen_step2}"
    );

    // 终端 B 中途挂载快照：LiveTurnSnapshot.context_tokens 必须直接水合状态栏。
    let snap: SessionSnapshotResponse = coord.session_snapshot("sess-v1");
    assert_eq!(
        snap.live.as_ref().and_then(|l| l.context_tokens),
        Some(42_000)
    );

    let mut term_b = AppState::standalone_lx();
    term_b.models = models_snapshot(Some(ModelLimit {
        context: 100_000,
        output: 4_096,
    }));
    let pane_b = term_b.active_tab().layout.focus();
    term_b
        .pane_mut_anywhere(pane_b)
        .expect("pane B")
        .lx
        .chat
        .session_id = Some("sess-v1".into());
    assert!(update::on_daemon_client_event(
        &mut term_b,
        DaemonClientEvent::SessionSnapshot {
            pane: Some(pane_b),
            snapshot: Box::new(snap),
        },
    ));
    let screen_b = render_screen_text(&mut term_b, 100, 30);
    assert!(
        screen_b.contains("42k(42%)"),
        "中途挂载终端 B 状态栏应通过 LiveTurnSnapshot 还原 42k(42%):\n{screen_b}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// V2：缺失/零 `context_limit` 降级显示精确 token 数，且 `SessionExecutionSettled` 立即重算不依赖后续重载。
#[test]
fn v2_missing_context_limit_degrades_and_settled_event_recomputes_immediately() {
    for limit in [
        None,
        Some(ModelLimit {
            context: 0,
            output: 4_096,
        }),
    ] {
        let mut state = AppState::standalone_lx();
        state.models = models_snapshot(limit);
        let pane = state.active_tab().layout.focus();
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id = Some("sess-v2".into());

        update::on_daemon_client_event(
            &mut state,
            DaemonClientEvent::Events(vec![
                EventEnvelope {
                    seq: 1,
                    timestamp_ms: 1_000,
                    event: DaemonEvent::SessionExecutionStarted {
                        session_id: "sess-v2".into(),
                        workspace: "/ws".into(),
                        title: "No limit".into(),
                        generation: 1,
                        user_message_id: "u-1".into(),
                        user_text: "hi".into(),
                        user_attachments: Vec::new(),
                        subagent_report_json: None,
                        assistant_message_id: "a-1".into(),
                        assistant_sequence: 1,
                        model: None,
                        started_at_ms: 1_000,
                        turn_context: None,
                        model_switch: None,
                    },
                },
                EventEnvelope {
                    seq: 2,
                    timestamp_ms: 2_000,
                    event: DaemonEvent::SessionExecutionSettled {
                        session_id: "sess-v2".into(),
                        generation: 1,
                        assistant_message_id: "a-1".into(),
                        status: "complete".into(),
                        stop_reason: Some("complete".into()),
                        error_code: None,
                        input_tokens: Some(12_000),
                        output_tokens: Some(340),
                        cache_read_tokens: None,
                        duration_ms: None,
                        cost_usd: None,
                        revision: 2,
                    },
                },
            ]),
        );

        let screen = render_screen_text(&mut state, 100, 30);
        assert!(
            screen.contains("12.3k"),
            "缺失或 0 上限时应降级显示精确 token 数 12.3k:\n{screen}"
        );
        assert!(
            !screen.contains("12.3k("),
            "缺失或 0 上限时不应拼接无效百分比:\n{screen}"
        );
    }
}

/// V3：整屏 `TestBackend` 渲染验证 `update_plan` 等待态、快照合并组等待态、`ask` 等待态与流式富工具裸 JSON 屏蔽。
#[test]
fn v3_full_tui_render_shows_waiting_labels_and_suppresses_raw_json_for_all_rich_tools() {
    let mut state = AppState::standalone_lx();
    state.models = models_snapshot(Some(ModelLimit {
        context: 100_000,
        output: 4_096,
    }));
    let pane = state.active_tab().layout.focus();
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.entry = LxEntry::Hybrid;
    target.lx.chat.session_id = Some("sess-v3".into());
    target.lx.chat.status.streaming = true;
    target.lx.chat.request = RequestState::Streaming {
        key: lx_tui::app::state::RequestKey {
            pane,
            session: "sess-v3".into(),
            generation: 1,
        },
        assistant_id: "a-1".into(),
    };

    let completed_plan = ToolCallView {
        call_id: "c-plan-1".into(),
        name: "update_todo".into(),
        position: 1,
        arguments_json: r#"{"plan":[{"step":"Old step","status":"completed"}]}"#.into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Plan(PlanSnapshotView {
            revision: 1,
            explanation: None,
            steps: vec![("Old step".into(), PlanStepView::Completed)],
        }))),
        model_output: None,
    };
    let running_plan = empty_tool_call(
        "c-plan-2",
        "update_todo",
        2,
        ToolStatus::Running,
        r#"{"plan":[{"step":"LEAK_PLAN_JSON","status":"in_progress"}]}"#,
    );
    let running_ask = empty_tool_call(
        "c-ask-1",
        "ask",
        3,
        ToolStatus::Running,
        r#"{"questions":[{"id":"q1","question":"LEAK_ASK_JSON"}]}"#,
    );
    let streaming_web = empty_tool_call(
        "c-web-1",
        "web_search",
        4,
        ToolStatus::InputStreaming,
        r#"{"query":"LEAK_WEB_JSON""#,
    );
    let streaming_spawn = empty_tool_call(
        "c-sub-1",
        "spawn_agent",
        5,
        ToolStatus::InputStreaming,
        r#"{"role":"explorer","prompt":"LEAK_SUBAGENT_JSON""#,
    );
    let streaming_hybrid = empty_tool_call(
        "c-hyb-1",
        "hybrid_agent",
        6,
        ToolStatus::InputStreaming,
        r#"{"action":"spawn","provider":"claude","task":"LEAK_HYBRID_JSON""#,
    );

    target.lx.chat.messages = vec![
        ChatMessageView {
            id: "u-1".into(),
            sequence: 0,
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "run tools".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: vec![],
            attachments: vec![],
            turn_context: None,
        },
        ChatMessageView {
            id: "a-1".into(),
            sequence: 1,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: 0,
            shell: None,
            steps: vec![
                AssistantStepView::Tool {
                    position: 1,
                    call: completed_plan,
                },
                AssistantStepView::Tool {
                    position: 2,
                    call: running_plan,
                },
                AssistantStepView::Tool {
                    position: 3,
                    call: running_ask,
                },
                AssistantStepView::Tool {
                    position: 4,
                    call: streaming_web,
                },
                AssistantStepView::Tool {
                    position: 5,
                    call: streaming_spawn,
                },
                AssistantStepView::Tool {
                    position: 6,
                    call: streaming_hybrid,
                },
            ],
            model_label: Some("TestModel".into()),
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: vec![],
            attachments: vec![],
            turn_context: None,
        },
    ];
    update::mark_pane_layout_dirty(&mut state, pane);

    let screen = render_screen_text(&mut state, 100, 40);
    assert!(screen.contains("Todo"), "应展示 Todo 标题:\n{screen}");
    assert!(
        screen.contains("2 updates") && screen.contains("running"),
        "快照组最新项运行中应展示 `2 updates` 与 `running`:\n{screen}"
    );
    assert!(
        screen.contains("Ask") && screen.contains("waiting for you"),
        "运行中 ask（detail: None）应展示 `waiting for you`:\n{screen}"
    );
    for forbidden in [
        "LEAK_PLAN_JSON",
        "LEAK_ASK_JSON",
        "LEAK_WEB_JSON",
        "LEAK_SUBAGENT_JSON",
        "LEAK_HYBRID_JSON",
    ] {
        assert!(
            !screen.contains(forbidden),
            "流式/等待态绝不能泄露裸 JSON 片段 {forbidden}:\n{screen}"
        );
    }
}

fn expect_error_code(res: &ToolExecutionResult) -> ToolErrorCode {
    match res {
        ToolExecutionResult::Failed { code, .. } => *code,
        other => panic!("expected Failed, got {other:?}"),
    }
}

/// V4：写前智能识别（A2）完整工作流端到端验证。
#[test]
fn v4_smart_write_before_read_guard_full_workflow() {
    let dir = temp_dir("v4-write-guard");
    let write_file = |name: &str, body: &str| {
        fs::write(dir.join(name), body).expect("seed file");
    };
    let read_file =
        |name: &str| -> String { fs::read_to_string(dir.join(name)).expect("read file") };

    write_file("direct_edit.rs", "fn answer() -> i32 { 1 }\n");
    write_file("patch_edit.rs", "let mode = \"old\";\n");
    write_file("patch_del.rs", "temporary\n");
    write_file("cas_guard.rs", "v1\n");
    write_file("empty.txt", "");
    write_file("searched.txt", "magic_token = 7\n");
    write_file("resumed.txt", "history_file = true\n");
    write_file("untouched.txt", "important_data = 99\n");

    let reads = Arc::new(ReadRegistry::default());
    let ctx = ToolContext::new(dir.clone()).with_reads(Arc::clone(&reads));

    // 1. 未 read 直接 edit（replace）与 apply_patch（Update + Delete）成功。
    let r1 = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "direct_edit.rs",
            "old_string": "{ 1 }",
            "new_string": "{ 42 }"
        })
        .to_string(),
    );
    assert!(!r1.is_failure(), "未读 edit 应直接成功: {r1:?}");
    assert_eq!(read_file("direct_edit.rs"), "fn answer() -> i32 { 42 }\n");

    let patch = "*** Begin Patch\n*** Update File: patch_edit.rs\n@@\n-let mode = \"old\";\n+let mode = \"new\";\n*** Delete File: patch_del.rs\n*** End Patch\n";
    let r2 = execute(
        &ctx,
        "apply_patch",
        &serde_json::json!({ "patch": patch }).to_string(),
    );
    assert!(!r2.is_failure(), "未读 apply_patch 应直接成功: {r2:?}");
    assert_eq!(read_file("patch_edit.rs"), "let mode = \"new\";\n");
    assert!(!Path::new(&dir.join("patch_del.rs")).exists());

    // 2. 已 read 的文件被外部改盘：edit 与 write 均必须报 StaleRead 且零写入。
    let _ = execute(&ctx, "read", r#"{"path":"cas_guard.rs"}"#);
    write_file("cas_guard.rs", "v2-external\n");
    let stale_edit = execute(
        &ctx,
        "edit",
        r#"{"path":"cas_guard.rs","old_string":"v2-external","new_string":"v3"}"#,
    );
    assert_eq!(expect_error_code(&stale_edit), ToolErrorCode::StaleRead);
    let stale_write = execute(&ctx, "write", r#"{"path":"cas_guard.rs","content":"v3\n"}"#);
    assert_eq!(expect_error_code(&stale_write), ToolErrorCode::StaleRead);
    assert_eq!(read_file("cas_guard.rs"), "v2-external\n");

    // 3. write 对 0 字节空文件、search 命中文件、seed_known_path（@file/历史）全部放行。
    let w_empty = execute(&ctx, "write", r#"{"path":"empty.txt","content":"init\n"}"#);
    assert!(!w_empty.is_failure(), "0 字节空文件应放行: {w_empty:?}");
    assert_eq!(read_file("empty.txt"), "init\n");

    let s = execute(
        &ctx,
        "search",
        r#"{"pattern":"magic_token","literal":true}"#,
    );
    assert!(!s.is_failure(), "{s:?}");
    let w_search = execute(
        &ctx,
        "write",
        r#"{"path":"searched.txt","content":"magic_token = 8\n"}"#,
    );
    assert!(
        !w_search.is_failure(),
        "search 命中文件应放行: {w_search:?}"
    );
    assert_eq!(read_file("searched.txt"), "magic_token = 8\n");

    reads.seed_known_path(&dir, "resumed.txt");
    let w_resumed = execute(
        &ctx,
        "write",
        r#"{"path":"resumed.txt","content":"history_file = false\n"}"#,
    );
    assert!(
        !w_resumed.is_failure(),
        "已知历史/@路径应放行: {w_resumed:?}"
    );
    assert_eq!(read_file("resumed.txt"), "history_file = false\n");

    // 4. 完全未接触过的非空已存在文件仍被 StaleRead 拦截。
    let w_untouched = execute(
        &ctx,
        "write",
        r#"{"path":"untouched.txt","content":"clobber\n"}"#,
    );
    assert_eq!(expect_error_code(&w_untouched), ToolErrorCode::StaleRead);
    assert_eq!(read_file("untouched.txt"), "important_data = 99\n");

    // 5. 误传 read 行选择器被拦截且不创建带冒号废文件。
    for bad in ["untouched.txt:1-20", "untouched.txt:42"] {
        let res = execute(
            &ctx,
            "write",
            &serde_json::json!({ "path": bad, "content": "nope\n" }).to_string(),
        );
        assert_eq!(expect_error_code(&res), ToolErrorCode::InvalidArguments);
        assert!(!dir.join(bad).exists());
    }

    let _ = fs::remove_dir_all(&dir);
}

/// V5：`hybrid_agent` schema 描述与 `HybridOutcome` 英文自动唤醒文案对齐验证。
#[test]
fn v5_hybrid_schema_and_outcomes_guide_auto_wake_instead_of_mandatory_wait() {
    let spec = hybrid_agent_spec();
    assert!(
        spec.description.contains("automatically wake you")
            && spec.description.contains("<external_agent_report>"),
        "hybrid_agent schema 应告知支持自动唤醒: {}",
        spec.description
    );

    let spawned = HybridOutcome::Spawned {
        agent_id: "ext-1".into(),
        provider: "opencode".into(),
        title: "Worker".into(),
        acp_session_id: "acp-1".into(),
        cwd: "/ws".into(),
        model: None,
    }
    .format_for_model();
    assert!(
        spawned.contains("<external_agent_report>")
            && spawned.contains("strictly need synchronous blocking"),
        "Spawned 文案应引导暂停等待自动唤醒: {spawned}"
    );

    let sent = HybridOutcome::InputSent {
        agent_id: "ext-1".into(),
        provider: "opencode".into(),
        status: "running".into(),
    }
    .format_for_model();
    assert!(
        sent.contains("woken automatically") && sent.contains("strictly need synchronous blocking"),
        "InputSent 文案应引导暂停等待自动唤醒: {sent}"
    );
}
