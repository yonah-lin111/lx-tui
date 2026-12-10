//! 统一后台任务汇报协调器（subagent / external / 后台 shell）。
//!
//! 对齐 `opencode-v2` 的后台完成通知机制：
//! - 三类后台任务（subagent、external ACP agent、后台 `exec_command`）合并在同一批中收集；
//! - 模型侧输入统一渲染为 `<background-result kind="subagent|external|shell" ...>` XML；
//! - TUI 历史与 DB 持久化向后兼容复用 `SubagentReportView` 与 `subagent_report_json`；
//! - 父会话空闲时立即开启自动回合投递（`drain_if_idle`）；
//! - 父会话忙碌时由 `HasPendingSteers` + `steer::deliver` 在下一 step 边界以 synthetic steer 批量注入。

use crate::app::state::{AppState, RequestState};
use crate::app::update;
use crate::chat::agent::{AgentRole, SubagentReportView, reports_to_json};
use crate::chat::background_result::{
    BackgroundResultEntry, BackgroundResultKind, StillRunningItem, format_duration_attr,
    render_background_results,
};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::db::chat::ModelSnapshot;
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::ChatStreams;

/// 单次收集并合并后的后台汇报批次（覆盖 subagent + external + shell）。
pub(crate) struct CollectedBackgroundBatch {
    pub envelope_xml: String,
    pub reports: Vec<SubagentReportView>,
    pub reports_json: String,
    pub subagent_agent_ids: Vec<String>,
    pub subagent_report_ids: Vec<String>,
    pub external_agent_ids: Vec<String>,
    pub shell_process_ids: Vec<u64>,
}

/// 父窗格是否空闲且没有排队提交、前台运行中 `!cmd`、待生效动作或用户 pending steer。
pub(crate) fn parent_idle(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && target.lx.chat.queue.is_empty()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
            && target.lx.chat.pending_steers.is_empty()
    })
}

/// 指定父会话是否存在任意待投的后台完成汇报（subagent / external / shell）。
///
/// 供 `AgentHostEvent::HasPendingSteers` 在父会话忙碌期探测 step 边界是否需要注入汇报。
pub(crate) fn has_pending_for_session(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.main_stopped)
    {
        return false;
    }
    if streams
        .pending_shell_reports
        .get(session_id)
        .is_some_and(|items| !items.is_empty())
    {
        return true;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    if !super::hybrid::settle::collect_undelivered_reports_for_session(
        streams,
        persistence.database(),
        &workspace,
        session_id,
    )
    .is_empty()
    {
        return true;
    }
    if let Some(database) = persistence.database()
        && let Ok(pending) = database.pending_reports(&workspace, session_id)
        && !pending.is_empty()
    {
        return true;
    }
    false
}

/// 收集指定父会话当前所有已就绪的后台汇报，合并为单批 `<background-result>` XML + 汇报卡视图。
pub(crate) fn collect_pending(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> Option<CollectedBackgroundBatch> {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.main_stopped)
    {
        return None;
    }
    let workspace = state.chat_session_key_for_pane(pane)?;
    let now = now_ms();

    let mut entries = Vec::new();
    let mut reports = Vec::new();
    let mut subagent_agent_ids = Vec::new();
    let mut subagent_report_ids = Vec::new();
    let mut external_agent_ids = Vec::new();
    let mut shell_process_ids = Vec::new();

    // 1. Subagent 待投汇报（来自 DB `agent_subagent_report`）。
    if let Some(database) = persistence.database()
        && let Ok(pending) = database.pending_reports(&workspace, session_id)
    {
        for record in pending {
            let Some(report) = SubagentReportView::from_json(&record.report_json) else {
                tracing::warn!(
                    agent_id = %record.agent_id,
                    report_id = %record.report_id,
                    "subagent report JSON invalid"
                );
                let _ = database.mark_reports_delivered_in_batch(
                    &workspace,
                    session_id,
                    std::slice::from_ref(&record.report_id),
                );
                continue;
            };
            if !subagent_agent_ids.contains(&record.agent_id) {
                subagent_agent_ids.push(record.agent_id);
            }
            subagent_report_ids.push(record.report_id);
            let mut meta = vec![("role".to_string(), report.role.as_str().to_string())];
            if let Some(nick) = report.nickname.as_deref().filter(|s| !s.is_empty()) {
                meta.push(("nickname".to_string(), nick.to_string()));
            }
            if let Some(ms) = report.duration_ms {
                meta.push(("duration".to_string(), format_duration_attr(ms)));
            }
            entries.push(BackgroundResultEntry {
                kind: BackgroundResultKind::Subagent,
                id: report.agent_id.clone(),
                state: report.status.clone(),
                description: report.title.clone(),
                meta,
                body: report.body_with_changed_paths(),
            });
            reports.push(report);
        }
    }

    // 2. External ACP Agent 待投汇报。
    let pending_external = super::hybrid::settle::collect_undelivered_reports_for_session(
        streams,
        persistence.database(),
        &workspace,
        session_id,
    );
    for item in pending_external {
        external_agent_ids.push(item.agent_id.clone());
        let state_str = match item.status {
            ExternalAgentStatus::Failed => "failed",
            ExternalAgentStatus::Cancelled => "cancelled",
            ExternalAgentStatus::Interrupted => "interrupted",
            _ => "completed",
        };
        let mut meta = vec![("provider".to_string(), item.provider.clone())];
        if let Some(ms) = item.duration_ms {
            meta.push(("duration".to_string(), format_duration_attr(ms)));
        }
        entries.push(BackgroundResultEntry {
            kind: BackgroundResultKind::External,
            id: item.agent_id.clone(),
            state: state_str.to_string(),
            description: item.title.clone(),
            meta,
            body: item.body.clone(),
        });
        reports.push(SubagentReportView {
            agent_id: item.agent_id,
            nickname: Some(item.provider),
            title: item.title,
            role: AgentRole::Executor,
            status: match item.status {
                ExternalAgentStatus::Failed => "failed".to_string(),
                ExternalAgentStatus::Cancelled => "cancelled".to_string(),
                _ => "completed".to_string(),
            },
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: item.duration_ms,
            body: item.body,
            delivered_at_ms: now,
        });
    }

    // 3. 后台 Shell (`exec_command`) 待投汇报。
    if let Some(shell_items) = streams.pending_shell_reports.get(session_id) {
        for item in shell_items {
            shell_process_ids.push(item.process_id);
            let mut meta = Vec::new();
            if let Some(code) = item.exit_code {
                meta.push(("exit_code".to_string(), code.to_string()));
            }
            if let Some(ms) = item.duration_ms {
                meta.push(("duration".to_string(), format_duration_attr(ms)));
            }
            entries.push(BackgroundResultEntry {
                kind: BackgroundResultKind::Shell,
                id: format!("sh_{}", item.process_id),
                state: item.state.clone(),
                description: item.command.clone(),
                meta,
                body: item.output.clone(),
            });
            let card_title = match item.exit_code {
                Some(code) => format!("{} (exit {code})", item.command),
                None => item.command.clone(),
            };
            let card_status = match item.state.as_str() {
                "error" | "timed_out" | "interrupted" => "failed",
                "cancelled" => "cancelled",
                _ => {
                    if item.exit_code.is_some_and(|c| c != 0) {
                        "failed"
                    } else {
                        "completed"
                    }
                }
            };
            reports.push(SubagentReportView::shell_report(
                item.process_id,
                card_title,
                card_status.to_string(),
                item.duration_ms,
                item.output.clone(),
                item.completed_at_ms,
            ));
        }
    }

    if entries.is_empty() {
        return None;
    }

    let still_running = collect_still_running_all(streams, session_id);
    let envelope_xml = render_background_results(&entries, &still_running);
    let reports_json = reports_to_json(&reports);

    Some(CollectedBackgroundBatch {
        envelope_xml,
        reports,
        reports_json,
        subagent_agent_ids,
        subagent_report_ids,
        external_agent_ids,
        shell_process_ids,
    })
}

/// 收集仍在后台运行中的 subagent / external / shell 清单（供 `<background-result>` 尾部附注）。
fn collect_still_running_all(streams: &ChatStreams, session_id: &str) -> Vec<StillRunningItem> {
    let mut items = Vec::new();

    // 1. Subagents
    let mut sub_lines: Vec<(String, String)> = streams
        .subagents
        .values()
        .filter(|h| {
            h.parent.session == session_id
                && h.status == super::subagent::STATUS_RUNNING
                && !h.closed_without_report
                && !h.stopped_by_user
                && !streams.user_stopped.contains(&h.agent_id)
        })
        .map(|h| {
            let name = h
                .nickname
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&h.agent_id);
            (
                h.agent_id.clone(),
                format!(
                    "{name} (id={}, role={}): {}",
                    h.agent_id,
                    h.role.as_str(),
                    h.title
                ),
            )
        })
        .collect();
    sub_lines.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, summary) in sub_lines {
        items.push(StillRunningItem {
            kind: BackgroundResultKind::Subagent,
            summary,
        });
    }

    // 2. External ACP agents
    for summary in super::hybrid::settle::collect_running_external_summaries(streams, session_id) {
        items.push(StillRunningItem {
            kind: BackgroundResultKind::External,
            summary,
        });
    }

    // 3. Backgrounded running shells
    if let Some(runtime) = streams.runtimes.get(session_id) {
        for snap in runtime.manager().snapshots() {
            if !snap.state.is_terminal() && runtime.manager().is_backgrounded(snap.session_id) {
                items.push(StillRunningItem {
                    kind: BackgroundResultKind::Shell,
                    summary: format!("sh_{}: {}", snap.session_id, snap.command),
                });
            }
        }
    }

    items
}

/// 在 DB 落库成功后，标记内存侧（external + shell）汇报已投递，避免重复唤醒。
pub(crate) fn mark_non_db_delivered(
    state: &mut AppState,
    streams: &mut ChatStreams,
    session_id: &str,
    batch: &CollectedBackgroundBatch,
) {
    super::hybrid::settle::mark_external_reports_delivered(
        state,
        streams,
        session_id,
        &batch.external_agent_ids,
    );
    if !batch.shell_process_ids.is_empty()
        && let Some(queue) = streams.pending_shell_reports.get_mut(session_id)
    {
        queue.retain(|item| !batch.shell_process_ids.contains(&item.process_id));
        if queue.is_empty() {
            streams.pending_shell_reports.remove(session_id);
        }
    }
}

/// 空闲态统一投递入口：合并三类待投汇报并开启新自动回合。
pub(crate) fn drain_if_idle(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    if !parent_idle(state, pane) {
        return false;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.main_stopped {
        return false;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(selection) = target
        .lx
        .chat
        .effective_selection(&state.models)
        .or_else(|| state.models.default_selection())
    else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    let Some(batch) = collect_pending(state, streams, persistence, pane, &session_id) else {
        return false;
    };
    let model = ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    let committed = match database.begin_report_batch_with_ids(
        &workspace,
        &session_id,
        &batch.envelope_xml,
        &batch.reports_json,
        &batch.subagent_agent_ids,
        &batch.subagent_report_ids,
        &model,
    ) {
        Ok(committed) => committed,
        Err(error) => {
            tracing::warn!(%error, "unified background report batch not started");
            return false;
        }
    };
    mark_non_db_delivered(state, streams, &session_id, &batch);
    update::on_report_batch_committed(state, pane, &committed, batch.envelope_xml, batch.reports)
}

#[cfg(test)]
mod tests {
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
        let batch =
            collect_pending(&state, &streams, &persistence, pane, &session_id).expect("batch");
        assert_eq!(batch.reports.len(), 2);
        assert!(batch.envelope_xml.contains("id=\"sh_1\""));
        assert!(batch.envelope_xml.contains("id=\"sh_2\""));
        let _ = AgentRole::Explorer;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
