use super::*;

#[test]
fn lx_view_cmd_c_copies_message_list_selection_with_pane_toast() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 18));
    let pane = state.active_tab().layout.focus();
    let inner = pane_inner(&geo, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.insert_str("keep my draft");
        for index in 0..10 {
            target
                .lx
                .chat
                .messages
                .push(crate::app::state::ChatMessageView {
                    sequence: index,
                    id: format!("m-{index}"),
                    role: "assistant".into(),
                    status: "complete".into(),
                    turn_index: index,
                    kind: "chat".into(),
                    shell: None,
                    steps: vec![crate::app::state::AssistantStepView::Part {
                        position: 0,
                        part: crate::app::state::ChatPartView {
                            kind: crate::chat::events::PartKind::Text,
                            content: format!("assistant-reply-line-{index:02}"),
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
                    duration_ms: None,
                    reports: Vec::new(),
                    attachments: Vec::new(),
                    turn_output_tokens: None,
                    decode_ms: None,
                    turn_context: None,
                });
        }
        target.lx.chat.follow_bottom = false;
        target.lx.chat.history_scroll = 0;
    }
    let mut cache = ui::RenderCache::default();
    let geom = {
        let target = state.pane_anywhere(pane).expect("pane");
        ui::main_content::lx::content_geom(inner, &target.lx, cache.pane(pane)).expect("geom")
    };
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            geom.rect.x,
            geom.rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            geom.rect.x + 16,
            geom.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            geom.rect.x + 16,
            geom.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.lx_selection.is_some(),
        "message list drag must create lx_selection"
    );

    dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );

    assert!(dirty);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.input, "keep my draft",
        "Cmd+C with selection keeps draft"
    );
    assert!(
        state.toast.is_none(),
        "lx copy toast must stay inside pane.lx.toast"
    );
    let toast = lx.toast.as_ref().expect("pane.lx.toast set on Cmd+C copy");
    assert_eq!(toast.anchor, Some(pane));
    assert_eq!(
        toast.title.as_deref(),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert!(
        toast.message.starts_with("Copied ") && toast.message.ends_with(" chars"),
        "unexpected copy toast: {}",
        toast.message
    );
    assert!(
        state.lx_selection.is_some(),
        "selection highlight stays visible after Cmd+C"
    );
}

#[test]
fn lx_view_cmd_c_without_selection_is_strict_noop_for_draft_approval_and_rewind() {
    use crate::app::state::{
        ApprovalState, RequestKey, RequestState, RewindTarget, RewindTargetKind,
    };
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};

    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 20));
    let pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();

    // 1. 普通草稿无选区：Cmd+C 不清空输入框。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.insert_str("do not clear me");
    }
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty, "Cmd+C without selection must be a no-op");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "do not clear me",
        "Cmd+C without selection must not clear input draft"
    );

    // 2. 审批面板打开且流式中：Cmd+C 不拒绝审批、不取消流。
    let req_key = RequestKey {
        pane,
        session: "sess-approval".into(),
        generation: 1,
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.request = RequestState::Streaming {
            key: req_key.clone(),
            assistant_id: "a1".into(),
        };
        target.lx.approvals.push_back(ApprovalState::new(
            req_key,
            "call-1".into(),
            SandboxApprovalRequest {
                kind: SandboxApprovalKind::Escalation,
                command: "touch ~/x".into(),
                from_cwd: None,
                cwd: "/ws".into(),
                justification: "needs home write".into(),
                prefix_rule: None,
                additional: None,
                denial_excerpt: None,
                source: None,
            },
        ));
    }
    state.effects.clear();
    dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty, "Cmd+C must not act on approval panel");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1,
        "Cmd+C must not deny pending sandbox approval"
    );
    assert!(
        state.effects.is_empty(),
        "Cmd+C must not emit cancel/resolve effects"
    );

    // 3. Rewind 选中态打开：Cmd+C 不取消选中态；直接调用 apply_lx_input(LxInput::Copy) 同样零副作用。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.approvals.clear();
        target.lx.chat.request = RequestState::Idle;
        target.lx.rewind.selected = Some(RewindTarget {
            session_id: "sess-1".into(),
            user_message_id: "u-1".into(),
            expected_revision: 0,
            pane,
            input_at_open: String::new(),
            user_text: "hi".into(),
            kind: RewindTargetKind::Turn,
        });
    }
    dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty, "Cmd+C must not act on rewind selection");
    update::apply_lx_input(&mut state, crate::app::actions::LxInput::Copy);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .selected
            .is_some(),
        "Cmd+C must not cancel rewind target selection"
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "do not clear me",
        "direct LxInput::Copy must never clear input draft"
    );
}

#[test]
fn lx_view_cmd_c_copies_highlighted_resume_session_id_without_clearing_filter() {
    use crate::app::effects::Effect;
    use crate::app::state::SlashPanel;
    use crate::app::state::lx::slash::{HistoryEntry, HistoryPanel, PanelWindow};

    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 20));
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.slash = Some(SlashPanel::History(Box::new(HistoryPanel {
            entries: [("sess-a", "Alpha", 1_000), ("sess-b", "Beta", 2_000)]
                .into_iter()
                .map(|(id, title, ts)| HistoryEntry {
                    session_id: id.into(),
                    title: title.into(),
                    status: "active".into(),
                    entry_mode: Some("native".into()),
                    updated_at_ms: ts,
                    is_favorite: false,
                    favorited_at_ms: None,
                    live_status: None,
                })
                .collect(),
            loading: false,
            current: Some(0),
            now_ms: 3_000,
            filter: String::new(),
            filtered: vec![0, 1],
            window: PanelWindow::new(1),
        })));
        target.lx.input = "keep filter".into();
    }
    state.effects.clear();

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );

    assert!(dirty);
    let copied: Vec<(String, Option<PaneId>)> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::CopyToClipboard { text, anchor } => Some((text.clone(), *anchor)),
            _ => None,
        })
        .collect();
    assert_eq!(copied, vec![("sess-b".to_string(), Some(pane))]);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "keep filter");
    assert!(matches!(lx.slash, Some(SlashPanel::History(_))));
}

#[test]
fn lx_view_cmd_c_copies_message_selection_during_ask_list_mode_without_leaking_hidden_draft() {
    use crate::app::state::lx::{AskState, RequestKey};
    use crate::chat::tools::ask::{AskOption, AskQuestion};

    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 24));
    let pane = state.active_tab().layout.focus();
    let inner = pane_inner(&geo, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.insert_str("hidden draft text");
        // 给底层隐藏草稿挂上选区，验证 Ask 列表态下不会泄露该隐藏草稿。
        target.lx.select_all();
        for index in 0..8 {
            target
                .lx
                .chat
                .messages
                .push(crate::app::state::ChatMessageView {
                    sequence: index,
                    id: format!("m-ask-{index}"),
                    role: "assistant".into(),
                    status: "complete".into(),
                    turn_index: index,
                    kind: "chat".into(),
                    shell: None,
                    steps: vec![crate::app::state::AssistantStepView::Part {
                        position: 0,
                        part: crate::app::state::ChatPartView {
                            kind: crate::chat::events::PartKind::Text,
                            content: format!("visible-answer-line-{index:02}"),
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
                    duration_ms: None,
                    reports: Vec::new(),
                    attachments: Vec::new(),
                    turn_output_tokens: None,
                    decode_ms: None,
                    turn_context: None,
                });
        }
        target.lx.chat.follow_bottom = false;
        target.lx.chat.history_scroll = 0;
        target.lx.ask = Some(AskState::new(
            RequestKey {
                pane,
                session: "sess-1".into(),
                generation: 1,
            },
            "call-ask-1".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Mode".into(),
                question: "Pick one?".into(),
                multi_select: false,
                options: vec![AskOption {
                    label: "Fast".into(),
                    description: "Quick".into(),
                    preview: None,
                }],
            }],
        ));
    }

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 无消息流选区时，Ask 列表态按 Cmd+C 绝不复制隐藏底层草稿。
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_none(),
        "Ask list mode without message selection must not leak hidden draft"
    );

    // 2. 在 Ask 上方消息历史区拖选文本后，按 Cmd+C 必须正常复制该选区。
    let geom = {
        let target = state.pane_anywhere(pane).expect("pane");
        ui::main_content::lx::content_geom(inner, &target.lx, cache.pane(pane)).expect("geom")
    };
    for (kind, col) in [
        (MouseEventKind::Down(MouseButton::Left), geom.rect.x),
        (MouseEventKind::Drag(MouseButton::Left), geom.rect.x + 16),
        (MouseEventKind::Up(MouseButton::Left), geom.rect.x + 16),
    ] {
        handle_terminal_event(
            mouse(kind, col, geom.rect.y),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    assert!(state.lx_selection.is_some());

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("Ask list mode with message selection must copy and set pane toast");
    assert_eq!(toast.anchor, Some(pane));
    assert!(
        toast.message.starts_with("Copied ") && toast.message.ends_with(" chars"),
        "unexpected copy toast: {}",
        toast.message
    );
    assert!(state.toast.is_none());
}

#[test]
fn external_tab_ask_prioritizes_paste_copy_cut_page_and_esc_over_hidden_search() {
    use crate::app::effects::Effect;
    use crate::app::overlay::TextInput;
    use crate::app::state::lx::{AskState, RequestKey};
    use crate::app::state::{ExternalAgentRunView, LxEntry, TaskPage, TaskTab};
    use crate::chat::hybrid::{ExternalAgentStatus, ExternalTranscriptItem};
    use crate::chat::tools::ask::AskQuestion;

    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 24));
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::Hybrid;
        target.lx.insert_str("hidden draft");
        target.lx.select_all();

        let lines: Vec<ExternalTranscriptItem> = (0..40)
            .map(|i| ExternalTranscriptItem::Text {
                text: format!("external-line-{i:02}"),
            })
            .collect();
        let mut run = ExternalAgentRunView {
            agent_id: "ext-1".into(),
            provider: "opencode".into(),
            acp_session_id: "acp-1".into(),
            title: "worker".into(),
            cwd: "/tmp/w".into(),
            model: None,
            status: ExternalAgentStatus::Running,
            started_at_ms: 0,
            last_active_at_ms: None,
            completed_at_ms: None,
            live_activity: None,
            last_report: None,
            error_message: None,
            chat: crate::app::state::external_chat("ext-1", &lines, ExternalAgentStatus::Running),
            available_models: Vec::new(),
            waiting_interaction: None,
            wait_pending_delivery: true,
        };
        run.chat.follow_bottom = true;
        target.lx.external_agents.upsert_run(run);
        target.lx.external_agents.selected_id = Some("ext-1".into());

        let mut search = TextInput::new("alpha");
        search.select_all();
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            external_search: search,
            external_follow: true,
            external_total_rows: 40,
            external_visible: 10,
            ..TaskPage::default()
        });

        let mut ask = AskState::new(
            RequestKey {
                pane,
                session: "sess-1".into(),
                generation: 1,
            },
            "extask:ext-1:1".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Input".into(),
                question: "Your answer?".into(),
                multi_select: false,
                options: Vec::new(),
            }],
        )
        .with_source("opencode · worker");
        ask.sync_list_window(0, 20, 5);
        target.lx.ask = Some(ask);
    }

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 粘贴落入 AskEditor，不落入被遮挡的 external_search。
    handle_terminal_event(
        TerminalEvent::Paste("hello world".into()),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .ask
            .as_ref()
            .and_then(|a| a.editor())
            .map(|e| e.text()),
        Some("hello world".to_string())
    );
    assert_eq!(
        target
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_search
            .text(),
        "alpha"
    );
    assert_eq!(target.lx.input, "hidden draft");

    // 2. 编辑态按 PageDown 不滚动后台 External 详情。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.task.as_ref().expect("task").external_follow);
    assert_eq!(target.lx.task.as_ref().expect("task").external_scroll, 0);

    // 列表态按 PageDown 滚动 ask 列表视口，不滚动后台 External 详情。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_mut()
        .expect("ask")
        .editing = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.ask.as_ref().expect("ask").viewport(), Some(5));
    assert!(target.lx.task.as_ref().expect("task").external_follow);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_mut()
        .expect("ask")
        .editing = true;

    // 3. Ctrl+C 复制 AskEditor 选区（不泄露 hidden external_search）。
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_mut()
        .expect("ask")
        .editor_mut()
        .expect("ed")
        .select_all();
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .toast
            .as_ref()
            .and_then(|toast| toast.title.as_deref()),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert_eq!(
        target
            .lx
            .ask
            .as_ref()
            .and_then(|a| a.editor())
            .map(|e| e.text()),
        Some("hello world".to_string()),
        "AskEditor 有选区时 Ctrl+C 只复制，不清空输入"
    );

    // 4. Cmd+X 剪切 AskEditor 选区，不动 external_search。
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .toast
            .as_ref()
            .and_then(|toast| toast.title.as_deref()),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert_eq!(
        target
            .lx
            .ask
            .as_ref()
            .and_then(|a| a.editor())
            .map(|e| e.text()),
        Some(String::new())
    );
    assert_eq!(
        target
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_search
            .text(),
        "alpha"
    );

    // 5. AskEditor 无选区而背后 external_search 仍有选区时，Esc 不被隐藏搜索选区劫持，直接取消外部 ask。
    state.effects.clear();
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_search
            .has_selection()
    );
    assert!(!update::has_visible_selection(&state));
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.ask.is_none(),
        "Esc 应直接取消外部 ask，不得被背后隐藏的 external_search 选区吞掉"
    );
    assert!(state.effects.iter().any(
        |e| matches!(e, Effect::CancelExternalAsk { call_id, .. } if call_id == "extask:ext-1:1")
    ));

    // 6. ask 关闭后切到普通 External 列表：Ctrl+X 剪切 external_search 并同步筛选窗口。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let mut run2 = ExternalAgentRunView {
            agent_id: "ext-2".into(),
            provider: "opencode".into(),
            acp_session_id: "acp-2".into(),
            title: "beta".into(),
            cwd: "/tmp/w".into(),
            model: None,
            status: ExternalAgentStatus::Idle,
            started_at_ms: 1,
            last_active_at_ms: None,
            completed_at_ms: None,
            live_activity: None,
            last_report: None,
            error_message: None,
            chat: crate::app::state::external_chat("ext-2", &[], ExternalAgentStatus::Idle),
            available_models: Vec::new(),
            waiting_interaction: None,
            wait_pending_delivery: false,
        };
        run2.title = "alpha-two".into();
        target.lx.external_agents.upsert_run(run2);
        target.lx.external_agents.selected_id = Some("ext-2".into());
        target
            .lx
            .task
            .as_mut()
            .expect("task")
            .external_search
            .select_all();
    }
    state.effects.clear();
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_search
            .text(),
        ""
    );
    assert_eq!(
        target.lx.external_agents.selected_id.as_deref(),
        Some("ext-2")
    );
}

#[test]
fn external_tab_approval_swallows_paste_and_blocks_hidden_copy_cut_and_page_scroll() {
    use crate::app::overlay::TextInput;
    use crate::app::state::lx::{ApprovalState, AskState, RequestKey};
    use crate::app::state::{LxEntry, TaskPage, TaskTab};
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
    use crate::chat::tools::ask::AskQuestion;

    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 24));
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::Hybrid;
        let mut search = TextInput::new("keep-search");
        search.select_all();
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            external_search: search,
            external_follow: true,
            ..TaskPage::default()
        });
        let mut ask = AskState::new(
            RequestKey {
                pane,
                session: "sess-1".into(),
                generation: 1,
            },
            "extask:1".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Q".into(),
                question: "Answer?".into(),
                multi_select: false,
                options: Vec::new(),
            }],
        );
        if let Some(ed) = ask.editor_mut() {
            ed.insert_str("keep-ask");
            ed.select_all();
        }
        target.lx.ask = Some(ask);
        target
            .lx
            .approvals
            .push_back(ApprovalState::new_external_url(
                RequestKey {
                    pane,
                    session: "sess-1".into(),
                    generation: 1,
                },
                "exturl:1".into(),
                SandboxApprovalRequest {
                    kind: SandboxApprovalKind::Escalation,
                    command: "https://example.com".into(),
                    from_cwd: None,
                    cwd: "/tmp".into(),
                    justification: "Open".into(),
                    prefix_rule: None,
                    additional: None,
                    denial_excerpt: None,
                    source: None,
                },
                "elic-1".into(),
                "example.com".into(),
                "https://example.com/auth".into(),
                "Sign in".into(),
            ));
    }

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 粘贴被审批吞掉，不写入 external_search 或 ask。
    handle_terminal_event(
        TerminalEvent::Paste("blocked".into()),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!dirty);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_search
            .text(),
        "keep-search"
    );
    assert_eq!(
        target
            .lx
            .ask
            .as_ref()
            .and_then(|a| a.editor())
            .map(|e| e.text()),
        Some("keep-ask".to_string())
    );

    // 2. Cmd+C / Cmd+X 不复制、不剪切被遮挡的 ask / external_search。
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.toast = None;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
    assert!(state.effects.is_empty());
    assert!(!update::has_visible_selection(&state));

    // 3. PageDown 不滚动后台 External 详情。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .task
            .as_ref()
            .expect("task")
            .external_follow
    );
}
