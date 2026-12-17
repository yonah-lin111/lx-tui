//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::state::FrozenModel;
use crate::chat::agent::AgentRole;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::event::chat::PendingShellReport;

fn test_models() -> crate::app::state::ModelsSnapshot {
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
    crate::app::state::ModelsSnapshot { settings }
}

fn setup_session() -> (
    AppState,
    ChatStreams,
    Persistence,
    PaneId,
    String,
    std::path::PathBuf,
) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lx-bg-reports-test-{}-{}-{seq}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db = Database::open(&dir.join("test.db")).expect("open db");
    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&dir, None, "hello", &model)
        .expect("begin turn");
    db.finish(
        &dir,
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish");
    let persistence = Persistence::with_database(db);
    let mut state = AppState::demo_lx();
    state.models = test_models();
    state.workspaces[0].cwd = Some(dir.clone());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "openai".into(),
            model: "gpt-5".into(),
            variant: None,
        });
    }
    let streams = ChatStreams::default();
    (state, streams, persistence, pane, committed.session_id, dir)
}

#[test]
fn drain_if_idle_delivers_shell_report_with_background_result_xml() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    streams.pending_shell_reports.insert(
        session_id.clone(),
        vec![PendingShellReport {
            process_id: 12,
            command: "cargo test".into(),
            state: "completed".into(),
            exit_code: Some(0),
            duration_ms: Some(1_500),
            output: "test result: ok.".into(),
            completed_at_ms: 100,
        }],
    );
    assert!(has_pending_for_session(
        &state,
        &streams,
        &persistence,
        pane,
        &session_id
    ));
    assert!(drain_if_idle(&mut state, &mut streams, &persistence, pane));
    assert!(
        !has_pending_for_session(&state, &streams, &persistence, pane, &session_id),
        "投递后队列应清空"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| !m.reports.is_empty())
        .expect("report message");
    assert_eq!(report_msg.reports.len(), 1);
    assert_eq!(
        report_msg.reports[0].background_kind(),
        BackgroundResultKind::Shell
    );
    let crate::app::state::AssistantStepView::Part { part, .. } = &report_msg.steps[0] else {
        panic!("expected text part");
    };
    assert!(
        part.content
            .contains("<background-result kind=\"shell\" id=\"sh_12\" state=\"completed\"")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn busy_session_injects_pending_background_report_via_steer() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let db = persistence.database().expect("db");
    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    // 开启一个正在流式的用户提问轮次（模拟等待期间用户发问）。
    let committed = db
        .begin_turn(&dir, Some(&session_id), "what is the status?", &model)
        .expect("begin user turn");
    let key = crate::app::state::RequestKey {
        pane,
        session: session_id.clone(),
        generation: 1,
    };
    streams.db_workspaces.insert(key.clone(), dir.clone());
    streams.frozen.insert(
        session_id.clone(),
        FrozenModel {
            provider: "openai".into(),
            model: "gpt-5".into(),
            variant: None,
            transport: "responses".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: "sk-test".into(),
            context_limit: Some(128_000),
            output_limit: Some(16_384),
            variant_params: None,
            idle_timeout_ms: 60_000,
            supports_image_input: false,
        },
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: committed.assistant_message_id.clone(),
        };
        target
            .lx
            .chat
            .messages
            .push(crate::app::state::ChatMessageView {
                id: committed.assistant_message_id.clone(),
                sequence: committed.assistant_sequence,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "streaming".into(),
                turn_index: committed.turn_index,
                shell: None,
                steps: Vec::new(),
                model_label: Some("openai / gpt-5".into()),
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
    // 在主轮次忙碌时，后台 shell 完成入队。
    streams.pending_shell_reports.insert(
        session_id.clone(),
        vec![PendingShellReport {
            process_id: 99,
            command: "cargo check".into(),
            state: "completed".into(),
            exit_code: Some(0),
            duration_ms: Some(800),
            output: "Finished dev profile".into(),
            completed_at_ms: 200,
        }],
    );
    assert!(!drain_if_idle(&mut state, &mut streams, &persistence, pane));
    assert!(has_pending_for_session(
        &state,
        &streams,
        &persistence,
        pane,
        &session_id
    ));

    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let changed =
        crate::event::chat::steer::deliver(&mut state, &mut streams, &persistence, key, tx);
    assert!(changed);
    let inputs = rx.try_recv().expect("reply sent").expect("steer ok");
    assert_eq!(inputs.len(), 1);
    assert!(
        inputs[0]
            .text
            .contains("<background-result kind=\"shell\" id=\"sh_99\"")
    );
    assert!(
        !has_pending_for_session(&state, &streams, &persistence, pane, &session_id),
        "steer 注入后应标记已投递"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target
            .lx
            .chat
            .messages
            .iter()
            .any(|m| !m.reports.is_empty()),
        "UI 历史应渲染为可折叠汇报卡"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn multiple_reports_batch_into_single_xml_envelope() {
    let (state, mut streams, persistence, pane, session_id, dir) = setup_session();
    streams.pending_shell_reports.insert(
        session_id.clone(),
        vec![
            PendingShellReport {
                process_id: 1,
                command: "echo one".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(100),
                output: "one".into(),
                completed_at_ms: 100,
            },
            PendingShellReport {
                process_id: 2,
                command: "echo two".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(200),
                output: "two".into(),
                completed_at_ms: 200,
            },
        ],
    );
    let batch = collect_pending(&state, &streams, &persistence, pane, &session_id).expect("batch");
    assert_eq!(batch.reports.len(), 2);
    assert!(batch.envelope_xml.contains("id=\"sh_1\""));
    assert!(batch.envelope_xml.contains("id=\"sh_2\""));
    let _ = AgentRole::Explorer;
    let _ = std::fs::remove_dir_all(&dir);
}
