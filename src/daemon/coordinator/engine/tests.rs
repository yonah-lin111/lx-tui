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
        superseded_build_review_title: None,
        is_prompt_turn: Some(true),
        cd_project_cwd: None,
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
        superseded_build_review_title: None,
        is_prompt_turn: Some(true),
        cd_project_cwd: None,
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
        superseded_build_review_title: None,
        is_prompt_turn: Some(true),
        cd_project_cwd: None,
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
            output_start: 0,
            output_end: 0,
            dropped_bytes: 0,
            output_truncated: false,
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

#[test]
fn cleanup_idle_virtual_panes_retains_session_with_pending_async_ask_until_resolved() {
    let mut state = AppState::demo_lx();
    let root_pane = state.active_tab().layout.focus();
    let mut session_panes = HashMap::new();
    let ws = PathBuf::from("/tmp/lx-ws-async-ask-retain");
    let req = StartTurnRequest {
        prompt: "hi".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws.clone(),
            cwd: ws,
            entry_mode: "native".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
        subagent_report_json: None,
        superseded_build_review_title: None,
        is_prompt_turn: Some(true),
        cd_project_cwd: None,
    };
    let pane =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-async"), &req).expect("pane");
    session_panes.insert("s-async".into(), pane);
    let coordinator = SessionCoordinator::new(
        PathBuf::from("/tmp/lx-test-cleanup-async-ask.db"),
        crate::daemon::bus::EventFeed::with_capacity(32),
    );
    let persistence = Persistence::without_database();
    let streams = ChatStreams::default();

    let questions = vec![crate::chat::tools::ask::AskQuestion {
        id: "q1".into(),
        header: "Mode".into(),
        question: "Which mode?".into(),
        options: vec![
            crate::chat::tools::ask::AskOption {
                label: "Fast".into(),
                description: "fast".into(),
                preview: None,
            },
            crate::chat::tools::ask::AskOption {
                label: "Safe".into(),
                description: "safe".into(),
                preview: None,
            },
        ],
        multi_select: false,
    }];
    coordinator.record_async_ask("s-async", 1, "call-async-1".into(), questions.clone());
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let _ = target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                crate::app::state::RequestKey {
                    pane,
                    session: "s-async".into(),
                    generation: 1,
                },
                "call-async-1".into(),
                questions,
            ));
    }

    // 轮次结束后即使会话已 Idle，只要存在待答异步提问，就必须保留虚拟窗格供后续提交答案。
    pane_lifecycle::cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &persistence,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(
        session_panes.contains_key("s-async"),
        "存在 pending_async_asks 时不得提前回收虚拟窗格"
    );
    assert!(state.pane_anywhere(pane).is_some());

    // 异步提问消解（作答/取消）且无其他后台工作后，再正确回收虚拟窗格。
    coordinator.resolve_async_ask_state("s-async", "call-async-1", None);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.remove_async_ask("call-async-1");
    }
    pane_lifecycle::cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &persistence,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(!session_panes.contains_key("s-async"));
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
            output_start: 0,
            output_end: 0,
            dropped_bytes: 0,
            output_truncated: false,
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

#[test]
fn push_then_cancel_single_and_multiple_steers_in_headless_engine() {
    // 复现真实 headless daemon engine 环境：`AppState::standalone_lx()` 且 `state.daemon.connected == false`。
    let mut state = AppState::standalone_lx();
    assert!(!state.daemon.connected);
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-ws-steer-cancel"));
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
    let sid = "sess-steer-cancel".to_string();
    let default_model = state.models.settings.default_model.clone();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(sid.clone());
        target.lx.chat.selection = default_model;
        target.lx.chat.request = crate::app::state::RequestState::Streaming {
            key: crate::app::state::RequestKey {
                pane,
                session: sid.clone(),
                generation: 1,
            },
            assistant_id: "asst-1".into(),
        };
    }

    let mut session_panes = HashMap::new();
    session_panes.insert(sid.clone(), pane);
    let (steer_tx, steer_rx) = mpsc::unbounded_channel();
    let mut steer_rxs = HashMap::new();
    steer_rxs.insert(sid.clone(), steer_rx);

    // 1. 推送 1 条 steer 后立即撤销：daemon_steer_ids 必须 1:1 对齐且撤销成功（旧 bug 会变成 [None, Some(id)] 并返 false）。
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Push {
            steer_id: Some("steer-1".into()),
            text: "first steer".into(),
        })
        .expect("send push 1");
    assert!(drain_steer_commands(
        &mut state,
        &session_panes,
        &mut steer_rxs,
        None,
    ));
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.pending_steers.len(), 1);
        assert_eq!(
            target.lx.chat.daemon_steer_ids,
            vec![Some("steer-1".to_string())]
        );
    }

    let (reply_tx, mut reply_rx) = oneshot::channel();
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Cancel {
            steer_id: "steer-1".into(),
            reply: reply_tx,
        })
        .expect("send cancel 1");
    drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, None);
    assert!(
        reply_rx.try_recv().expect("cancel reply"),
        "单条 steer 撤销必须成功返回 true"
    );
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert!(target.lx.chat.pending_steers.is_empty());
        assert!(target.lx.chat.daemon_steer_ids.is_empty());
    }

    // 2. 连续推送 3 条 steer，先撤队尾再撤中间，确认精准移除且无残留。
    for (id, txt) in [("s1", "one"), ("s2", "two"), ("s3", "three")] {
        steer_tx
            .send(crate::daemon::coordinator::SteerCommand::Push {
                steer_id: Some(id.into()),
                text: txt.into(),
            })
            .expect("push");
    }
    drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, None);
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.pending_steers.len(), 3);
        assert_eq!(target.lx.chat.daemon_steer_ids.len(), 3);
    }

    let (tx3, mut rx3) = oneshot::channel();
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Cancel {
            steer_id: "s3".into(),
            reply: tx3,
        })
        .expect("cancel s3");
    let (tx2, mut rx2) = oneshot::channel();
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Cancel {
            steer_id: "s2".into(),
            reply: tx2,
        })
        .expect("cancel s2");
    drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, None);
    assert!(rx3.try_recv().expect("rx3"));
    assert!(rx2.try_recv().expect("rx2"));
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.pending_steers.len(), 1);
        assert_eq!(target.lx.chat.pending_steers[0].text, "one");
        assert_eq!(
            target.lx.chat.daemon_steer_ids,
            vec![Some("s1".to_string())]
        );
    }
}

#[test]
fn steer_cancel_before_step_boundary_prevents_delivery() {
    let dir = std::env::temp_dir().join(format!(
        "lx-engine-steer-cancel-boundary-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("test.db");
    let db = Database::open(&db_path).expect("open db");
    let mut persistence = Persistence::with_database_at(db, db_path.clone());
    let mut state = AppState::standalone_lx();
    state.active_workspace_mut().cwd = Some(dir.clone());
    let root_pane = state.active_tab().layout.focus();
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
    let sid = "sess-cancel-boundary".to_string();
    let key = crate::app::state::RequestKey {
        pane: root_pane,
        session: sid.clone(),
        generation: 1,
    };
    let default_model = state.models.settings.default_model.clone();
    {
        let target = state.pane_mut_anywhere(root_pane).expect("pane");
        target.lx.chat.session_id = Some(sid.clone());
        target.lx.chat.selection = default_model;
        target.lx.chat.request = crate::app::state::RequestState::Streaming {
            key: key.clone(),
            assistant_id: "asst-1".into(),
        };
    }

    let mut streams = ChatStreams::default();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let coordinator =
        SessionCoordinator::new(db_path, crate::daemon::bus::EventFeed::with_capacity(32));
    let mut session_panes = HashMap::new();
    session_panes.insert(sid.clone(), root_pane);
    let (steer_tx, steer_rx) = mpsc::unbounded_channel();
    let mut steer_rxs = HashMap::new();
    steer_rxs.insert(sid.clone(), steer_rx);

    // 1. 先把 steer-1 推进引擎。
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Push {
            steer_id: Some("steer-1".into()),
            text: "cancel me before boundary".into(),
        })
        .expect("push");
    drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, Some(&sid));
    assert_eq!(
        state
            .pane_anywhere(root_pane)
            .expect("pane")
            .lx
            .chat
            .pending_steers
            .len(),
        1
    );

    // 2. 在 50ms tick 尚未触发前，Cancel 已进入通道，同时 agent_loop 立刻到达 step boundary 问 HasPendingSteers。
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    steer_tx
        .send(crate::daemon::coordinator::SteerCommand::Cancel {
            steer_id: "steer-1".into(),
            reply: cancel_tx,
        })
        .expect("cancel");

    let (probe_tx, mut probe_rx) = oneshot::channel();
    handle_engine_event(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
        AppEvent::AgentHost(crate::event::chat::AgentHostEvent::HasPendingSteers {
            key: key.clone(),
            reply: probe_tx,
        }),
    );

    assert!(
        cancel_rx.try_recv().expect("cancel reply"),
        "handle_engine_event 处理 HasPendingSteers 前必须先排空 Cancel"
    );
    assert!(
        !probe_rx.try_recv().expect("probe reply"),
        "已撤销的 steer 绝不能在 step boundary 被探知或投递"
    );

    let (deliver_tx, mut deliver_rx) = oneshot::channel();
    handle_engine_event(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
        AppEvent::AgentHost(crate::event::chat::AgentHostEvent::SteerInputs {
            key,
            usage: Default::default(),
            throughput: Default::default(),
            reply: deliver_tx,
        }),
    );
    let delivered = deliver_rx.try_recv().expect("deliver reply").expect("ok");
    assert!(delivered.is_empty(), "已撤销的 steer 绝不能被投递给模型");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn daemon_title_generated_event_persists_and_broadcasts_only_when_db_matches() {
    use crate::daemon::bus::decode_sse_data;
    use crate::daemon::protocol::DaemonEvent;

    let dir = std::env::temp_dir().join(format!(
        "lx-engine-title-broadcast-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("test.db");
    let db = Database::open(&db_path).expect("open db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&dir, None, "Initial daemon session prompt", &model)
        .expect("begin turn");
    let mut persistence = Persistence::with_database_at(db, db_path.clone());
    let mut state = AppState::standalone_lx();
    let root_pane = state.active_tab().layout.focus();
    let mut streams = ChatStreams::default();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let coordinator = SessionCoordinator::new(
        db_path.clone(),
        crate::daemon::bus::EventFeed::with_capacity(32),
    );
    let (mut sub, _) = coordinator.bus().subscribe(1, "fp");
    let mut session_panes = HashMap::new();
    let mut steer_rxs = HashMap::new();

    // 1. 匹配初始标题：落库并广播 SessionMetadataChanged
    state
        .pending_session_titles
        .insert(committed.session_id.clone());
    handle_engine_event(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
        AppEvent::TitleGenerated(chat::TitleGeneratedEvent::Session {
            workspace: dir.clone(),
            session_id: committed.session_id.clone(),
            initial_title: "Initial daemon session prompt".into(),
            title: Some("Daemon Generated Title".into()),
        }),
    );
    let frame = sub.recv().await.expect("metadata frame");
    let env = decode_sse_data(frame.trim()).expect("metadata env");
    assert!(matches!(
        env.event,
        DaemonEvent::SessionMetadataChanged {
            ref session_id,
            title: Some(ref t),
            updated_at_ms: None,
            ..
        } if session_id == &committed.session_id && t == "Daemon Generated Title"
    ));

    // 2. 生成失败（title: None）：不广播
    let seq_after_first = coordinator.bus().current_seq();
    let committed2 = persistence
        .database()
        .expect("db")
        .begin_turn(&dir, None, "Second session prompt", &model)
        .expect("begin turn 2");
    state
        .pending_session_titles
        .insert(committed2.session_id.clone());
    handle_engine_event(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
        AppEvent::TitleGenerated(chat::TitleGeneratedEvent::Session {
            workspace: dir.clone(),
            session_id: committed2.session_id.clone(),
            initial_title: "Second session prompt".into(),
            title: None,
        }),
    );
    assert_eq!(
        coordinator.bus().current_seq(),
        seq_after_first,
        "生成失败（title: None）不得广播 SessionMetadataChanged"
    );

    // 3. 用户期间已手动重命名：不覆盖 DB 且不广播
    persistence
        .database()
        .expect("db")
        .rename_chat_session(&dir, &committed2.session_id, "User Renamed")
        .expect("manual rename");
    state
        .pending_session_titles
        .insert(committed2.session_id.clone());
    handle_engine_event(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
        AppEvent::TitleGenerated(chat::TitleGeneratedEvent::Session {
            workspace: dir.clone(),
            session_id: committed2.session_id.clone(),
            initial_title: "Second session prompt".into(),
            title: Some("Stale Auto Title".into()),
        }),
    );
    assert_eq!(
        coordinator.bus().current_seq(),
        seq_after_first,
        "手动重命名后后台标题返回不得广播覆盖"
    );
    let sessions = persistence
        .database()
        .expect("db")
        .list_chat_sessions(&dir, 0, 10)
        .expect("list");
    let target = sessions
        .iter()
        .find(|s| s.external_id == committed2.session_id)
        .expect("session2");
    assert_eq!(target.title, "User Renamed");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn daemon_first_turn_commit_schedules_and_consumes_session_title_effect() {
    let dir = std::env::temp_dir().join(format!(
        "lx-engine-title-effect-consume-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("test.db");
    let db = Database::open(&db_path).expect("open db");
    let mut persistence = Persistence::with_database_at(db, db_path.clone());

    let mut settings = crate::config::ai::AiSettings {
        enabled_providers: vec!["openai".into()],
        default_model: Some(crate::config::ai::ModelSelection {
            provider: "openai".into(),
            model: "gpt-5".into(),
            variant: None,
        }),
        ..Default::default()
    };
    settings.providers.insert(
        "openai".into(),
        crate::config::ai::ProviderConfig {
            id: "openai".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "http://127.0.0.1:1/v1".into(),
            },
            models: [(
                "gpt-5".into(),
                crate::config::ai::ModelConfig {
                    id: "gpt-5".into(),
                    name: "GPT-5".into(),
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

    let mut state = AppState::standalone_lx();
    state.models = crate::app::state::ModelsSnapshot { settings };
    let pane = state.active_tab().layout.focus();
    state.active_workspace_mut().cwd = Some(dir.clone());
    let default_model = state.models.settings.default_model.clone();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.set_project_root(Some(dir.clone()));
        target.lx.chat.selection = default_model;
        target.lx.input = "First daemon turn needing title".into();
        target.lx.cursor = target.lx.input.len();
    }
    assert!(update::try_send(&mut state, pane));
    persistence.pump(&mut state);
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::GenerateSessionTitle { .. })),
        "首轮提交落库后应入队 Effect::GenerateSessionTitle"
    );

    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    chat::apply_title_effects(&mut state, &ev_tx);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::GenerateSessionTitle { .. })),
        "apply_title_effects 必须消费并清空 Effect::GenerateSessionTitle"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
