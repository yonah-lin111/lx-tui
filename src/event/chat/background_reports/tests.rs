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
            output_start: 0,
            output_end: 0,
            dropped_bytes: 0,
            output_truncated: false,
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
            output_start: 0,
            output_end: 0,
            dropped_bytes: 0,
            output_truncated: false,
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
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                output_truncated: false,
                completed_at_ms: 100,
            },
            PendingShellReport {
                process_id: 2,
                command: "echo two".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(200),
                output: "two".into(),
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                output_truncated: false,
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

#[test]
fn shell_report_unifies_model_and_card_failed_state_and_uses_exact_truncation_flag() {
    let (state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let big_untruncated = "ok line\n".repeat(7_000); // > 48 KiB，但实际未截断
    streams.pending_shell_reports.insert(
        session_id.clone(),
        vec![
            PendingShellReport {
                process_id: 9,
                command: "rtk cargo test".into(),
                state: "failed".into(),
                exit_code: Some(101),
                duration_ms: Some(334_790),
                output: "---- ui::todo::tests::edit stdout ----\ntest result: FAILED. 71 passed; 6 failed; 0 ignored\n".into(),
                output_start: 0,
                output_end: 90,
                dropped_bytes: 0,
                output_truncated: false,
                completed_at_ms: 100,
            },
            PendingShellReport {
                process_id: 1,
                command: "rtk cargo test --lib".into(),
                state: "failed".into(),
                exit_code: Some(101),
                duration_ms: Some(161_035),
                output: "ld: symbol(s) not found for architecture arm64\nclang: error: linker command failed with exit code 1\n".into(),
                output_start: 851_957,
                output_end: 903_157,
                dropped_bytes: 641_013,
                output_truncated: true,
                completed_at_ms: 200,
            },
            PendingShellReport {
                process_id: 14,
                command: "echo lines omitted".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(150_214),
                output: format!("{big_untruncated}lines omitted\n"),
                output_start: 0,
                output_end: (big_untruncated.len() + 14) as u64,
                dropped_bytes: 0,
                output_truncated: false,
                completed_at_ms: 300,
            },
        ],
    );
    let batch = collect_pending(&state, &streams, &persistence, pane, &session_id).expect("batch");
    assert_eq!(batch.reports.len(), 3);

    // 模型 XML 与卡片状态统一为 failed，且包含精准诊断摘要。
    assert!(batch.envelope_xml.contains("id=\"sh_9\" state=\"failed\""));
    assert!(batch.envelope_xml.contains("6 failed"));
    assert!(batch.envelope_xml.contains("id=\"sh_1\" state=\"failed\""));
    assert!(batch.envelope_xml.contains("linker error (exit 101)"));
    assert!(
        batch
            .envelope_xml
            .contains("id=\"sh_14\" state=\"completed\"")
    );

    assert_eq!(batch.reports[0].status, "failed");
    assert!(!batch.reports[0].output_truncated);
    assert_eq!(batch.reports[1].status, "failed");
    assert!(batch.reports[1].output_truncated);
    // 超过 48 KiB 且正文含 "lines omitted"，但 output_start==0 && dropped_bytes==0 -> 不误报截断。
    assert_eq!(batch.reports[2].status, "completed");
    assert!(!batch.reports[2].output_truncated);

    // JSON 持久化往返保留 output_truncated，旧记录缺失该字段时默认为 false。
    let parsed = crate::chat::agent::reports_from_json(&batch.reports_json);
    assert_eq!(parsed.len(), 3);
    assert!(!parsed[0].output_truncated);
    assert!(parsed[1].output_truncated);
    assert!(!parsed[2].output_truncated);
    let _ = std::fs::remove_dir_all(&dir);
}

fn add_parent_turn(persistence: &Persistence, dir: &std::path::Path, session_id: &str) -> String {
    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let db = persistence.database().expect("db");
    let committed = db
        .begin_turn(dir, Some(session_id), "dispatch", &model)
        .expect("begin parent turn");
    db.finish(
        dir,
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish parent turn");
    committed.assistant_message_id
}

fn spawn_child(
    persistence: &Persistence,
    dir: &std::path::Path,
    parent_session: &str,
    role: AgentRole,
    title: &str,
    spawn_message_id: Option<&str>,
) -> crate::db::chat::SubagentCommitted {
    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    persistence
        .database()
        .expect("db")
        .begin_subagent_turn(
            dir,
            parent_session,
            role,
            title,
            "inspect",
            &model,
            spawn_message_id,
        )
        .expect("spawn child")
}

fn complete_child(
    persistence: &Persistence,
    dir: &std::path::Path,
    child: &crate::db::chat::SubagentCommitted,
    outcome: crate::db::chat::TurnOutcome,
    title: &str,
    body: &str,
) {
    let report = crate::db::chat::ReportPayload {
        title: title.into(),
        body: body.into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(100),
    };
    persistence
        .database()
        .expect("db")
        .finish_subagent_turn(
            dir,
            &child.agent_id,
            &child.child_assistant_id,
            &[],
            &outcome,
            crate::db::chat::Usage::default(),
            crate::db::chat::Usage::default(),
            crate::db::chat::TurnStats::default(),
            Some(&report),
        )
        .expect("finish child");
}

#[test]
fn same_batch_explorers_coalesce_until_all_three_complete() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let batch_a = add_parent_turn(&persistence, &dir, &session_id);
    let e1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E1",
        Some(&batch_a),
    );
    let e2 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E2",
        Some(&batch_a),
    );
    let e3 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E3",
        Some(&batch_a),
    );

    // 第 1 个完成：还有 e2/e3 运行中，暂缓唤醒。
    complete_child(
        &persistence,
        &dir,
        &e1,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "E1",
        "result 1",
    );
    assert!(
        !drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "first sibling completing must defer idle wakeup"
    );

    // 第 2 个完成：还有 e3 运行中，仍暂缓。
    complete_child(
        &persistence,
        &dir,
        &e2,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "E2",
        "result 2",
    );
    assert!(
        !drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "second sibling completing must still defer while third is running"
    );

    // 第 3 个完成：整批全齐，一次性合并 3 份汇报唤醒。
    complete_child(
        &persistence,
        &dir,
        &e3,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "E3",
        "result 3",
    );
    assert!(
        drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "last sibling completing must trigger coalesced wakeup"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| !m.reports.is_empty())
        .expect("coalesced report message");
    assert_eq!(report_msg.reports.len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn completed_later_batch_wakes_immediately_and_piggybacks_earlier_ready_report() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let batch_a = add_parent_turn(&persistence, &dir, &session_id);
    let batch_b = add_parent_turn(&persistence, &dir, &session_id);
    let a1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "A1",
        Some(&batch_a),
    );
    let a2 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "A2",
        Some(&batch_a),
    );
    let b1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "B1",
        Some(&batch_b),
    );
    let b2 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "B2",
        Some(&batch_b),
    );

    // A1 先完，但 A2 仍在跑 -> 暂缓。
    complete_child(
        &persistence,
        &dir,
        &a1,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "A1",
        "res A1",
    );
    assert!(!drain_if_idle(&mut state, &mut streams, &persistence, pane));

    // B1 完成但 B2 仍在跑 -> 两批都没齐 -> 暂缓。
    complete_child(
        &persistence,
        &dir,
        &b1,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "B1",
        "res B1",
    );
    assert!(!drain_if_idle(&mut state, &mut streams, &persistence, pane));

    // B2 完成：批次 B 全齐！立即唤醒并一次性捎带 A1 + B1 + B2（不等 A2）。
    complete_child(
        &persistence,
        &dir,
        &b2,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "B2",
        "res B2",
    );
    assert!(drain_if_idle(&mut state, &mut streams, &persistence, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| !m.reports.is_empty())
        .expect("report message");
    assert_eq!(
        report_msg.reports.len(),
        3,
        "batch B completing must piggyback ready A1 report"
    );

    // 之后回到空闲，A2 完成 -> 批次 A 全齐，立即唤醒投递 A2。
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Idle;
    complete_child(
        &persistence,
        &dir,
        &a2,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "A2",
        "res A2",
    );
    assert!(drain_if_idle(&mut state, &mut streams, &persistence, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    let last_report = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| !m.reports.is_empty())
        .expect("A2 report message");
    assert_eq!(last_report.reports.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn failed_sibling_or_monitor_report_wakes_immediately_without_waiting_for_running_siblings() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let batch_fail = add_parent_turn(&persistence, &dir, &session_id);
    let e1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E1",
        Some(&batch_fail),
    );
    let _e2_running = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E2",
        Some(&batch_fail),
    );
    complete_child(
        &persistence,
        &dir,
        &e1,
        crate::db::chat::TurnOutcome::Failed {
            error_code: "boom".into(),
        },
        "E1",
        "failed",
    );
    assert!(
        drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "failed sibling must wake immediately even while another sibling is running"
    );

    // 回到空闲，测试 monitor 角色在同批次仍有普通 running 兄弟时也立即唤醒。
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Idle;
    let mon = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Monitor,
        "Mon",
        Some(&batch_fail),
    );
    complete_child(
        &persistence,
        &dir,
        &mon,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "Mon",
        "alert",
    );
    assert!(
        drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "monitor report must wake immediately"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stopping_last_running_sibling_unblocks_completed_sibling_wakeup() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let batch_stop = add_parent_turn(&persistence, &dir, &session_id);
    let e1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E1",
        Some(&batch_stop),
    );
    let e2 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "E2",
        Some(&batch_stop),
    );
    complete_child(
        &persistence,
        &dir,
        &e1,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "E1",
        "done",
    );
    assert!(!drain_if_idle(&mut state, &mut streams, &persistence, pane));

    // 用户手动停止唯一剩余 running 兄弟 e2 -> 立即解除屏障并唤醒 e1 汇报。
    let stopped = crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        &session_id,
        Some(&e2.agent_id),
    );
    assert_eq!(stopped, 1);
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| !m.reports.is_empty())
        .expect("stopping last running sibling must wake completed sibling");
    assert_eq!(report_msg.reports.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn initial_spawn_in_resumed_subagents_respects_batch_barrier_in_idle_and_busy_modes() {
    let (mut state, mut streams, persistence, pane, session_id, dir) = setup_session();
    let batch = add_parent_turn(&persistence, &dir, &session_id);
    let e1 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "Euler",
        Some(&batch),
    );
    let e2 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "Curie",
        Some(&batch),
    );
    let e3 = spawn_child(
        &persistence,
        &dir,
        &session_id,
        AgentRole::Explorer,
        "Turing",
        Some(&batch),
    );
    // 复现真实 `runner::spawn` 行为：初始派发的子代理都会进入 `resumed_subagents`（但不在 `follow_up_subagents`）。
    streams.resumed_subagents.insert(e1.agent_id.clone());
    streams.resumed_subagents.insert(e2.agent_id.clone());
    streams.resumed_subagents.insert(e3.agent_id.clone());

    complete_child(
        &persistence,
        &dir,
        &e1,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "Euler",
        "euler done",
    );
    assert!(
        !has_pending_for_session(&state, &streams, &persistence, pane, &session_id),
        "resumed_subagents 中的初始 spawn 子代理不得在忙碌步边界提前触发 steer"
    );
    assert!(
        !drain_if_idle(&mut state, &mut streams, &persistence, pane),
        "resumed_subagents 中的初始 spawn 子代理不得绕过空闲分批屏障"
    );

    // 若明确标记为 follow_up_subagents（send_input / resume_agent 续跑），则必须立即唤醒。
    streams.follow_up_subagents.insert(e1.agent_id.clone());
    assert!(
        has_pending_for_session(&state, &streams, &persistence, pane, &session_id),
        "显式 follow_up_subagents 必须立即满足唤醒条件"
    );
    streams.follow_up_subagents.remove(&e1.agent_id);

    complete_child(
        &persistence,
        &dir,
        &e2,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "Curie",
        "curie done",
    );
    assert!(!drain_if_idle(&mut state, &mut streams, &persistence, pane));

    complete_child(
        &persistence,
        &dir,
        &e3,
        crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        "Turing",
        "turing done",
    );
    assert!(has_pending_for_session(
        &state,
        &streams,
        &persistence,
        pane,
        &session_id
    ));
    assert!(drain_if_idle(&mut state, &mut streams, &persistence, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| !m.reports.is_empty())
        .expect("coalesced report");
    assert_eq!(report_msg.reports.len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}
