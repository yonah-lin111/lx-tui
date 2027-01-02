//! End-to-end integration verification for multi-terminal daemon sync,
//! non-stopping `/resume` & `/clear`, background attention toasts, and `/resume` Option 1 layout.

use lx_tui::app::actions::LxInput;
use lx_tui::app::effects::Effect;
use lx_tui::app::state::{AppState, HistoryEntry, PaneView, RequestState, SlashPanel};
use lx_tui::app::update;
use lx_tui::config::Config;
use lx_tui::daemon::{
    AttentionPrompt, DaemonClientEvent, DaemonEvent, EventEnvelope, LivePartSnapshot,
    LiveTurnSnapshot, SessionRunStatus, SessionSnapshotResponse,
};
use lx_tui::tiling::PaneId;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn make_lx_terminal_state() -> (AppState, PaneId) {
    let mut state = AppState::standalone_lx();
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").view = PaneView::Lx;
    (state, pane)
}

fn render_lines(state: &AppState, width: u16, height: u16) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let config = Config::default();
    terminal
        .draw(|frame| lx_tui::ui::render(frame, state, &config))
        .expect("draw");
    let buf = terminal.backend().buffer();
    (0..height)
        .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect()
}

/// V10: Dual-terminal SSE fanout + non-stopping `/resume` & `/clear` + explicit `Esc` stop.
#[test]
fn v10_dual_terminal_sync_and_non_stopping_resume_and_clear() {
    let ws = "/tmp/lx-verify-ws-e2e";
    let (mut term_a, pane_a) = make_lx_terminal_state();
    let (mut term_b, pane_b) = make_lx_terminal_state();

    // Terminal A submits a new turn via Daemon; Terminal B attaches to the same session.
    term_a
        .pane_mut_anywhere(pane_a)
        .expect("pane_a")
        .lx
        .chat
        .request = RequestState::Committing {
        generation: 1,
        draft: "Explain ownership".into(),
        record_history: true,
    };
    assert!(update::on_daemon_client_event(
        &mut term_a,
        DaemonClientEvent::TurnSubmitted {
            pane: pane_a,
            local_generation: 1,
            session_id: "sess-sync-1".into(),
            daemon_generation: 1,
            user_message_id: "u-1".into(),
            user_text: "Explain ownership".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "a-1".into(),
            assistant_sequence: 1,
            title: "Explain ownership".into(),
            record_history: true,
            turn_context: None,
            model_switch: None,
        },
    ));
    term_b
        .pane_mut_anywhere(pane_b)
        .expect("pane_b")
        .lx
        .chat
        .session_id = Some("sess-sync-1".into());

    // Stream reasoning then text delta to both terminals.
    let deltas = vec![
        EventEnvelope {
            seq: 2,
            timestamp_ms: 1_000,
            event: DaemonEvent::PartDelta {
                session_id: "sess-sync-1".into(),
                generation: 1,
                assistant_message_id: "a-1".into(),
                position: 0,
                kind: "reasoning".into(),
                delta: "planning answer".into(),
                completed_at_ms: None,
            },
        },
        EventEnvelope {
            seq: 3,
            timestamp_ms: 1_100,
            event: DaemonEvent::PartDelta {
                session_id: "sess-sync-1".into(),
                generation: 1,
                assistant_message_id: "a-1".into(),
                position: 1,
                kind: "text".into(),
                delta: "Ownership guarantees memory safety.".into(),
                completed_at_ms: None,
            },
        },
    ];
    assert!(update::on_daemon_client_event(
        &mut term_a,
        DaemonClientEvent::Events(deltas.clone()),
    ));
    assert!(update::on_daemon_client_event(
        &mut term_b,
        DaemonClientEvent::Events(deltas),
    ));

    // Late snapshot on Terminal B ensures user message precedes assistant and reasoning is closed.
    assert!(update::on_daemon_client_event(
        &mut term_b,
        DaemonClientEvent::SessionSnapshot {
            pane: Some(pane_b),
            snapshot: Box::new(SessionSnapshotResponse {
                snapshot_seq: 3,
                session_id: "sess-sync-1".into(),
                live: Some(LiveTurnSnapshot {
                    session_id: "sess-sync-1".into(),
                    workspace: ws.into(),
                    generation: 1,
                    assistant_message_id: "a-1".into(),
                    assistant_sequence: 1,
                    user_message_id: "u-1".into(),
                    user_text: "Explain ownership".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    turn_context: Some("<turn_context>\n<runtime_context>\n<subagents>\n- nickname=Scout role=explorer status=running\n</subagents>\n</runtime_context>\n</turn_context>".into()),
                    model_switch: None,
                    is_steered: false,
                    title: "Explain ownership".into(),
                    model: None,
                    started_at_ms: 950,
                    phase_label: "Working...".into(),
                    output_tokens: 12,
                    context_tokens: None,
                    context_usage: None,
                    parts: vec![
                        LivePartSnapshot {
                            position: 0,
                            kind: "reasoning".into(),
                            content: "planning answer".into(),
                            started_at_ms: Some(1_000),
                            ended_at_ms: Some(1_050),
                            completed_at_ms: Some(1_050),
                        },
                        LivePartSnapshot {
                            position: 1,
                            kind: "text".into(),
                            content: "Ownership guarantees memory safety.".into(),
                            started_at_ms: Some(1_100),
                            ended_at_ms: Some(1_100),
                            completed_at_ms: None,
                        },
                    ],
                    tools: vec![],
                    context_injections: Vec::new(),
                    pending_attentions: Default::default(),
                    work_mode: lx_tui::chat::work_mode::WorkMode::Build,
                    work_mode_epoch: 0,
                    plan_bound_docs: Vec::new(),
                    pending_build_review: None,
                    trim_notices: Vec::new(),
                }),
                pending_async_asks: Vec::new(),
            }),
        },
    ));
    let b_chat = &term_b.pane_anywhere(pane_b).expect("pane_b").lx.chat;
    assert_eq!(b_chat.messages.len(), 2);
    assert_eq!(b_chat.messages[0].role, "user");
    assert_eq!(b_chat.messages[1].role, "assistant");
    assert_eq!(b_chat.session_title.as_deref(), Some("Explain ownership"));
    assert!(
        b_chat.messages[1]
            .reasoning_parts()
            .next()
            .expect("reasoning")
            .completed_at_ms
            .is_some()
    );

    // Terminal A runs `/resume` to another session -> must NOT emit CancelChatStream.
    term_a.effects.clear();
    assert!(update::resume_session(&mut term_a, pane_a, "sess-other"));
    assert!(!term_a.effects.iter().any(|e| matches!(
        e,
        Effect::CancelChatStream { .. } | Effect::CancelChatCommit { .. }
    )));

    // Terminal B runs `/clear` (`/new`) -> must NOT emit CancelChatStream, resets to Idle.
    term_b.effects.clear();
    assert!(update::new_session(&mut term_b, pane_b));
    assert!(!term_b.effects.iter().any(|e| matches!(
        e,
        Effect::CancelChatStream { .. } | Effect::CancelChatCommit { .. }
    )));
    let b_after_clear = &term_b.pane_anywhere(pane_b).expect("pane_b").lx.chat;
    assert_eq!(b_after_clear.session_id, None);
    assert!(matches!(b_after_clear.request, RequestState::Idle));

    // Only explicit `stop_stream` (triggered by Esc) emits CancelChatStream.
    term_b
        .pane_mut_anywhere(pane_b)
        .expect("pane_b")
        .lx
        .chat
        .request = RequestState::Streaming {
        key: lx_tui::app::state::RequestKey {
            pane: pane_b,
            session: "sess-sync-1".into(),
            generation: 1,
        },
        assistant_id: "a-1".into(),
    };
    term_b.effects.clear();
    assert!(update::stop_stream(&mut term_b, pane_b));
    assert!(term_b.effects.iter().any(|e| matches!(
        e,
        Effect::CancelChatStream { key } if key.session == "sess-sync-1"
    )));
}

/// V11: Background attention (`SandboxApproval` / `AskUser`) updates `/resume` status slot (`!` / `?`)
/// and emits a deduplicated English pane-local toast (never global toast), clearing on resolution.
#[test]
fn v11_background_attention_updates_status_and_emits_pane_toast() {
    let ws = "/tmp/lx-verify-ws-att";
    let (mut state, pane) = make_lx_terminal_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-fg".into());

    let raise = EventEnvelope {
        seq: 10,
        timestamp_ms: 2_000,
        event: DaemonEvent::AttentionRaised {
            session_id: "sess-bg".into(),
            workspace: ws.into(),
            title: "Background build".into(),
            request_id: "req-42".into(),
            prompt: AttentionPrompt::SandboxApproval {
                command_preview: "cargo test".into(),
                reason: "Run tests".into(),
                cwd: ws.into(),
            },
        },
    };
    assert!(update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![raise.clone()]),
    ));
    assert_eq!(
        state
            .daemon
            .active_sessions
            .get("sess-bg")
            .map(|s| s.status),
        Some(SessionRunStatus::NeedsApproval)
    );
    assert!(
        state.toast.is_none(),
        "lx attention feedback must stay inside pane.lx.toast, never global AppState.toast"
    );
    let pane_toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("pane toast");
    assert!(pane_toast.message.contains("Background build"));

    // Duplicate event for the same request_id is deduplicated (does not re-toast after cleared).
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    update::on_daemon_client_event(&mut state, DaemonClientEvent::Events(vec![raise]));
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());

    // Resolution resets status back to Running.
    assert!(update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 11,
            timestamp_ms: 2_500,
            event: DaemonEvent::AttentionResolved {
                session_id: "sess-bg".into(),
                request_id: "req-42".into(),
            },
        }]),
    ));
    assert_eq!(
        state
            .daemon
            .active_sessions
            .get("sess-bg")
            .map(|s| s.status),
        Some(SessionRunStatus::Running)
    );
}

/// V12: `/resume` Option 1 rendered layout, Braille spinner frames, `Favorites`/`Recent` grouping,
/// right-aligned star column, and narrow degradation.
#[test]
fn v12_resume_option1_layout_spinner_favorites_and_narrow_degradation() {
    let (mut state, pane) = make_lx_terminal_state();
    state.daemon.active_sessions.insert(
        "sess-fav-run".into(),
        lx_tui::daemon::SessionActivitySummary {
            session_id: "sess-fav-run".into(),
            workspace: "/tmp/lx-verify-ws-ui".into(),
            title: "Favorite Running Task".into(),
            status: SessionRunStatus::Running,
            generation: 1,
            started_at_ms: 5_000,
            phase_label: "Working...".into(),
        },
    );
    assert!(update::open_history(&mut state, pane));
    assert!(update::on_history_listed(
        &mut state,
        pane,
        vec![
            HistoryEntry {
                session_id: "sess-fav-run".into(),
                title: "Favorite Running Task".into(),
                status: "active".into(),
                entry_mode: Some("native".into()),
                updated_at_ms: 5_000,
                is_favorite: true,
                favorited_at_ms: Some(5_000),
                live_status: Some(SessionRunStatus::Running),
            },
            HistoryEntry {
                session_id: "sess-hyb-idle".into(),
                title: "Recent Second Task".into(),
                status: "active".into(),
                entry_mode: Some("hybrid".into()),
                updated_at_ms: 4_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
        ],
    ));

    // Wide render: Favorites + Recent headers, Braille spinner, NO Native/Hybrid tags, right star + time only.
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_frame = 0;
    let wide_f0 = render_lines(&state, 100, 24).join("\n");
    assert!(wide_f0.contains("Favorites"));
    assert!(wide_f0.contains("Recent"));
    assert!(wide_f0.contains('⠋'), "frame 0 should show ⠋ spinner");
    let fav_line = wide_f0
        .lines()
        .find(|l| l.contains("Favorite Running Task"))
        .expect("fav row");
    assert!(
        !fav_line.contains("Native") && !fav_line.contains("Hybrid"),
        "Native and Hybrid tags must not appear: {fav_line}"
    );
    assert!(
        fav_line.find('★') > fav_line.find("Favorite Running Task"),
        "star should sit in the right-aligned metadata column after title: {fav_line}"
    );
    let hyb_line = wide_f0
        .lines()
        .find(|l| l.contains("Recent Second Task"))
        .expect("second row");
    assert!(
        !hyb_line.contains("Hybrid") && !hyb_line.contains("Native"),
        "Hybrid and Native tags must not appear on /resume rows: {hyb_line}"
    );

    // Advance loading_frame -> Braille spinner advances to ⠙.
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_frame = 1;
    let wide_f1 = render_lines(&state, 100, 24).join("\n");
    assert!(wide_f1.contains('⠙'), "frame 1 should advance spinner to ⠙");

    // Ctrl+F toggles favorite in place without closing `/resume`.
    update::apply_lx_input(&mut state, LxInput::ToggleFavorite);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        matches!(target.lx.slash, Some(SlashPanel::History(_))),
        "Ctrl+F must keep /resume open"
    );

    // Narrow render (42 cols): degrades gracefully without panicking and preserves title.
    let narrow = render_lines(&state, 42, 20).join("\n");
    assert!(narrow.contains("Favorite"));
}
