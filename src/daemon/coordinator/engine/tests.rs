use std::collections::HashMap;
use std::path::PathBuf;

use super::*;

#[test]
fn allocate_virtual_pane_isolates_distinct_workspaces_without_clobbering_cwd() {
    let mut state = AppState::demo_lx();
    let mut session_panes = HashMap::new();
    let ws_a = PathBuf::from("/tmp/lx-ws-alpha");
    let ws_b = PathBuf::from("/tmp/lx-ws-beta");

    let req_a = StartTurnRequest {
        prompt: "alpha".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_a.clone(),
            cwd: ws_a.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
        subagent_report_json: None,
    };
    let req_b = StartTurnRequest {
        prompt: "beta".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_b.clone(),
            cwd: ws_b.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
        subagent_report_json: None,
    };

    let pane_a =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a).expect("pane a");
    session_panes.insert("s-a".into(), pane_a);
    let pane_b =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-b"), &req_b).expect("pane b");
    session_panes.insert("s-b".into(), pane_b);

    assert_ne!(pane_a, pane_b);
    assert_eq!(
        state.workspace_cwd_for_pane(pane_a).as_deref(),
        Some(ws_a.as_path())
    );
    assert_eq!(
        state.workspace_cwd_for_pane(pane_b).as_deref(),
        Some(ws_b.as_path())
    );

    // 同会话复用自身窗格且不干扰另一工作区。
    let pane_a2 = allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a)
        .expect("pane a2");
    assert_eq!(pane_a2, pane_a);
    assert_eq!(
        state.workspace_cwd_for_pane(pane_b).as_deref(),
        Some(ws_b.as_path())
    );
}

#[test]
fn cleanup_idle_virtual_panes_retains_background_work_and_reclaims_across_workspaces() {
    let mut state = AppState::demo_lx();
    let root_pane = state.active_tab().layout.focus();
    let mut session_panes = HashMap::new();
    let ws_other = PathBuf::from("/tmp/lx-ws-other-reclaim");
    let req = StartTurnRequest {
        prompt: "hi".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_other.clone(),
            cwd: ws_other.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
        subagent_report_json: None,
    };
    let pane =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-bg"), &req).expect("pane");
    session_panes.insert("s-bg".into(), pane);
    let coordinator = SessionCoordinator::new(
        PathBuf::from("/tmp/lx-test-cleanup.db"),
        crate::daemon::bus::EventFeed::with_capacity(32),
    );
    let persistence = Persistence::without_database();
    let mut streams = ChatStreams::default();

    // 存在在途 external spawn 时，必须保留虚拟窗格与 session_panes 映射，确保自动唤醒可用。
    streams
        .hybrid
        .pending_spawns
        .insert("ext-1".into(), (pane, "s-bg".into()));
    pane_lifecycle::cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &persistence,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(session_panes.contains_key("s-bg"));
    assert!(state.pane_anywhere(pane).is_some());

    // 后台任务全部结束后，跨工作区正确回收虚拟窗格与映射，不再泄漏。
    streams.hybrid.pending_spawns.clear();
    // 存在待投后台 shell 汇报时同样不得提前回收虚拟窗格。
    streams
        .pending_shell_reports
        .entry("s-bg".into())
        .or_default()
        .push(crate::event::chat::PendingShellReport {
            process_id: 7,
            command: "cargo test".into(),
            state: "completed".into(),
            exit_code: Some(0),
            duration_ms: Some(1500),
            output: "ok".into(),
            completed_at_ms: 2_000,
        });
    pane_lifecycle::cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &persistence,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(
        session_panes.contains_key("s-bg"),
        "存在待投 pending_shell_reports 时不得回收虚拟窗格"
    );
    assert!(state.pane_anywhere(pane).is_some());

    // 待投汇报清空后，跨工作区正确回收虚拟窗格与映射，不再泄漏。
    streams.pending_shell_reports.clear();
    pane_lifecycle::cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &persistence,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(!session_panes.contains_key("s-bg"));
    assert!(state.pane_anywhere(pane).is_none());
}

#[tokio::test]
async fn drain_daemon_background_reports_wakes_idle_session_with_pending_shell_report() {
    let dir = std::env::temp_dir().join(format!(
        "lx-daemon-shell-wake-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("lx.db");
    let database = Database::open(&db_path).expect("open db");
    let ws = dir.join("ws");
    let _ = std::fs::create_dir_all(&ws);
    let model = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = database
        .begin_turn(&ws, None, "hello", &model)
        .expect("begin turn");
    database
        .finish(
            &ws,
            &committed.assistant_message_id,
            &[],
            &crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            crate::db::chat::Usage::default(),
        )
        .expect("finish");
    let mut persistence = Persistence::with_database(database);

    let mut settings = crate::config::ai::AiSettings::empty();
    settings.enabled_providers = vec!["openai".into()];
    settings.providers.insert(
        "openai".into(),
        crate::config::ai::ProviderConfig {
            id: "openai".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("sk-test".into()),
                base_url: "http://127.0.0.1:1/v1".into(),
            },
            models: std::iter::once((
                "gpt-5".into(),
                crate::config::ai::ModelConfig {
                    id: "gpt-5".into(),
                    name: "GPT-5".into(),
                    transport: None,
                    limit: Some(crate::config::ai::ModelLimit {
                        context: 128_000,
                        output: 16_384,
                    }),
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    });

    let mut state = AppState::demo_lx();
    state.models = crate::app::state::ModelsSnapshot { settings };
    let root_pane = state.active_tab().layout.focus();
    state.active_workspace_mut().cwd = Some(ws.clone());
    if let Some(target) = state.pane_mut_anywhere(root_pane) {
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.request = crate::app::state::RequestState::Idle;
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "openai".into(),
            model: "gpt-5".into(),
            variant: None,
        });
    }

    let mut streams = ChatStreams::default();
    streams
        .pending_shell_reports
        .entry(committed.session_id.clone())
        .or_default()
        .push(crate::event::chat::PendingShellReport {
            process_id: 42,
            command: "echo done".into(),
            state: "completed".into(),
            exit_code: Some(0),
            duration_ms: Some(120),
            output: "done".into(),
            completed_at_ms: 1_000,
        });
    state
        .effects
        .push(crate::app::effects::Effect::DrainSubagentReports { pane: root_pane });

    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let coordinator = SessionCoordinator::new(
        db_path.clone(),
        crate::daemon::bus::EventFeed::with_capacity(32),
    );
    let mut session_panes = HashMap::new();
    session_panes.insert(committed.session_id.clone(), root_pane);
    let mut steer_rxs = HashMap::new();

    let drained = drain_daemon_background_reports(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
    );
    assert!(drained, "后台 shell 汇报必须被 Daemon 唤醒链路消费");
    assert!(
        !streams
            .pending_shell_reports
            .contains_key(&committed.session_id),
        "消费后待投队列应清空"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_send_with_prebuilt_attachments_allows_empty_prompt_and_preserves_attachments() {
    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-ws-att"));
    let pane = state.active_tab().layout.focus();
    state.models.settings.enabled_providers = vec!["openai".into()];
    state.models.settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "openai".into(),
        model: "gpt-4o".into(),
        variant: None,
    });
    state.models.settings.providers.insert(
        "openai".into(),
        crate::config::ai::ProviderConfig {
            id: "openai".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: [(
                "gpt-4o".into(),
                crate::config::ai::ModelConfig {
                    id: "gpt-4o".into(),
                    name: "GPT-4o".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: Default::default(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            )]
            .into_iter()
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    let default_model = state.models.settings.default_model.clone();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target
            .lx
            .set_project_root(Some(PathBuf::from("/tmp/lx-ws-att")));
        target.lx.chat.selection = default_model;
        target.lx.input.clear();
        target.lx.cursor = 0;
    }
    state.effects.clear();

    let att = crate::db::chat::MessageAttachmentInput {
        kind: crate::db::chat::MessageAttachmentKind::File,
        label: "README.md".into(),
        source_path: Some("/tmp/lx-ws-att/README.md".into()),
        marker_start: None,
        marker_end: None,
        mime: None,
        width: None,
        height: None,
    };
    assert!(update::try_send_with_prebuilt_attachments(
        &mut state,
        pane,
        vec![att.clone()],
    ));
    let begin = state
        .effects
        .iter()
        .find_map(|eff| match eff {
            crate::app::effects::Effect::BeginChatTurn {
                draft, attachments, ..
            } => Some((draft.clone(), attachments.clone())),
            _ => None,
        })
        .expect("BeginChatTurn effect");
    assert!(begin.0.is_empty());
    assert_eq!(begin.1.len(), 1);
    assert_eq!(begin.1[0].label, "README.md");
}
