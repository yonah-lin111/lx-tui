//! 外部 ACP Agent 完成/失败后的自动唤醒与跨池运行清单（对齐 `subagent::settle`）。
//!
//! 约束：
//! - 仅在当前进程实时运行期触发（`handle_turn_finished` 或主会话回 `Idle` 时）；
//! - 重开/加载历史会话绝不写入 `undelivered_terminal_runs`，严格静默；
//! - 若当前会话存在活跃 `PendingExternalWait`，由显式 `wait` 消费，不抢先自动唤醒。

use std::collections::HashSet;

use crate::app::state::{AppState, RequestState};
use crate::app::update;
use crate::chat::agent::{AgentRole, SubagentReportView, reports_to_json};
use crate::chat::hybrid::{ExternalAgentStatus, truncate_report};
use crate::db::chat::ModelSnapshot;
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::super::ChatStreams;

/// 待投递的单条外部代理汇报。
pub(crate) struct PendingExternalReport {
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) title: String,
    pub(crate) status: ExternalAgentStatus,
    pub(crate) body: String,
    pub(crate) duration_ms: Option<i64>,
}

/// 收集指定会话下全部未投递的外部代理完成/失败汇报（供统一后台汇报协调器使用）。
pub(crate) fn collect_undelivered_reports_for_session(
    streams: &ChatStreams,
    database: Option<&crate::db::Database>,
    workspace: &std::path::Path,
    session_id: &str,
) -> Vec<PendingExternalReport> {
    if streams
        .hybrid
        .pending_waits
        .values()
        .any(|w| w.key.session == session_id)
    {
        return Vec::new();
    }
    if let Some(db) = database {
        collect_undelivered_reports(streams, db, workspace, session_id)
    } else {
        // 无 DB 时仅读取内存活跃句柄。
        let mut live_ids: Vec<&String> = streams
            .hybrid
            .runs
            .values()
            .filter(|h| {
                h.parent_session == session_id
                    && h.status != ExternalAgentStatus::Running
                    && h.status != ExternalAgentStatus::Cancelled
                    && !h.wait_result_delivered
                    && !streams.hybrid.user_stopped.contains(&h.agent_id)
            })
            .map(|h| &h.agent_id)
            .collect();
        live_ids.sort();
        live_ids
            .into_iter()
            .filter_map(|id| streams.hybrid.runs.get(id))
            .map(|handle| PendingExternalReport {
                agent_id: handle.agent_id.clone(),
                provider: handle.provider.clone(),
                title: handle.title.clone(),
                status: handle.status,
                body: handle
                    .last_report
                    .clone()
                    .or_else(|| handle.error_message.clone())
                    .map(|text| truncate_report(&text))
                    .unwrap_or_else(|| "(no output)".to_string()),
                duration_ms: handle
                    .completed_at_ms
                    .or(Some(handle.last_active_at_ms))
                    .map(|end| end.saturating_sub(handle.started_at_ms).max(0)),
            })
            .collect()
    }
}

/// 标记指定会话的外部代理汇报已投递（内存句柄 + UI 状态）。
pub(crate) fn mark_external_reports_delivered(
    state: &mut AppState,
    streams: &mut ChatStreams,
    session_id: &str,
    delivered_ids: &[String],
) {
    if delivered_ids.is_empty() {
        return;
    }
    for id in delivered_ids {
        if let Some(handle) = streams.hybrid.runs.get_mut(id) {
            handle.wait_result_delivered = true;
        }
        streams.hybrid.undelivered_terminal_runs.remove(id);
    }
    mark_ui_delivered(state, session_id, delivered_ids);
}

/// 收集仍在运行中的外部代理摘要（供统一后台汇报协调器使用）。
pub(crate) fn collect_running_external_summaries(
    streams: &ChatStreams,
    session_id: &str,
) -> Vec<String> {
    let mut running: Vec<(&str, &str, &str)> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && h.status == ExternalAgentStatus::Running
                && !streams.hybrid.user_stopped.contains(&h.agent_id)
        })
        .map(|h| (h.agent_id.as_str(), h.provider.as_str(), h.title.as_str()))
        .collect();
    running.sort_by(|a, b| a.0.cmp(b.0));
    running
        .into_iter()
        .map(|(id, provider, title)| format!("{id} ({provider}): {title}"))
        .collect()
}

/// 当父会话空闲且存在未投递的后台完成/失败结果时，委托统一后台汇报协调器拼装并唤醒父回合。
pub(crate) fn drain_external_reports(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    super::super::background_reports::drain_if_idle(state, streams, persistence, pane)
}

#[allow(dead_code)]
fn _legacy_drain_external_reports_unused(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    if !parent_idle(state, pane) {
        return false;
    }
    let Some((session_id, main_stopped)) = state.pane_anywhere(pane).and_then(|target| {
        Some((
            target.lx.chat.session_id.clone()?,
            target.lx.chat.main_stopped,
        ))
    }) else {
        return false;
    };
    if main_stopped {
        return false;
    }
    // 若模型正在显式执行 `hybrid_agent(action="wait")`，把结果留给 `wait` 消费。
    if streams
        .hybrid
        .pending_waits
        .values()
        .any(|w| w.key.session == session_id)
    {
        return false;
    }

    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    let Some(selection) = state.pane_anywhere(pane).and_then(|target| {
        target
            .lx
            .chat
            .effective_selection(&state.models)
            .or_else(|| state.models.default_selection())
    }) else {
        return false;
    };

    let pending = collect_undelivered_reports(streams, database, &workspace, &session_id);
    if pending.is_empty() {
        return false;
    }

    let delivered_ids: Vec<String> = pending.iter().map(|item| item.agent_id.clone()).collect();

    let now = now_ms();
    let mut envelope = format!(
        "[local runtime] external agent reports:\n{}",
        pending
            .iter()
            .map(format_external_report_envelope)
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let still_running = collect_all_running_siblings(streams, &session_id);
    if !still_running.is_empty() {
        envelope.push_str("\n\nBackground agents still running:\n");
        envelope.push_str(&still_running.join("\n"));
        envelope.push_str(
            "\n\nNote: If any external agent above failed and needs retry, use \
             `hybrid_agent(action=\"send\"|\"resume\"|\"spawn\")`. If you are waiting for the \
             remaining running agents above, do NOT call `wait` — briefly note your status and \
             end your response to stay paused; you will be woken automatically when they finish.",
        );
    }

    let reports: Vec<SubagentReportView> = pending
        .into_iter()
        .map(|item| SubagentReportView {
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
            output_truncated: false,
            delivered_at_ms: now,
        })
        .collect();
    let reports_json = reports_to_json(&reports);
    let model = ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    let committed = match database.begin_report_batch_with_ids(
        &workspace,
        &session_id,
        &envelope,
        &reports_json,
        &[],
        &[],
        &model,
    ) {
        Ok(committed) => committed,
        Err(error) => {
            tracing::warn!(target: "lx::hybrid", %error, "external agent report batch not started");
            return false;
        }
    };
    // 仅在 DB 汇报批次提交成功后才标记已交付，避免写库失败时汇报永久丢失。
    for id in &delivered_ids {
        if let Some(handle) = streams.hybrid.runs.get_mut(id) {
            handle.wait_result_delivered = true;
        }
        streams.hybrid.undelivered_terminal_runs.remove(id);
    }
    mark_ui_delivered(state, &session_id, &delivered_ids);
    update::on_report_batch_committed(state, pane, &committed, envelope, reports)
}

/// 收集同一父会话下仍在运行的外部 ACP 代理描述行（供 `hybrid::settle` 与 `subagent::settle` 共用）。
pub(crate) fn collect_running_external_siblings(
    streams: &ChatStreams,
    session_id: &str,
) -> Vec<String> {
    let mut running: Vec<(&str, &str, &str)> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && h.status == ExternalAgentStatus::Running
                && !streams.hybrid.user_stopped.contains(&h.agent_id)
        })
        .map(|h| (h.agent_id.as_str(), h.provider.as_str(), h.title.as_str()))
        .collect();
    running.sort_by(|a, b| a.0.cmp(b.0));
    running
        .into_iter()
        .map(|(id, provider, title)| {
            format!("- external `{provider}` (id={id}, status=running): {title}")
        })
        .collect()
}

fn parent_idle(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && target.lx.chat.queue.is_empty()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
            && target.lx.chat.pending_steers.is_empty()
    })
}

fn collect_undelivered_reports(
    streams: &ChatStreams,
    database: &crate::db::Database,
    workspace: &std::path::Path,
    session_id: &str,
) -> Vec<PendingExternalReport> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    // 1. 仍在内存中（如完成转入 `Idle`）且未交付的句柄。
    let mut live_ids: Vec<&String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && h.status != ExternalAgentStatus::Running
                && h.status != ExternalAgentStatus::Cancelled
                && !h.wait_result_delivered
                && !streams.hybrid.user_stopped.contains(&h.agent_id)
        })
        .map(|h| &h.agent_id)
        .collect();
    live_ids.sort();

    for id in live_ids {
        let Some(handle) = streams.hybrid.runs.get(id) else {
            continue;
        };
        seen.insert(handle.agent_id.clone());
        let body = handle
            .last_report
            .clone()
            .or_else(|| handle.error_message.clone())
            .map(|text| truncate_report(&text))
            .unwrap_or_else(|| "(no output)".to_string());
        let duration_ms = handle
            .completed_at_ms
            .or(Some(handle.last_active_at_ms))
            .map(|end| end.saturating_sub(handle.started_at_ms).max(0));
        out.push(PendingExternalReport {
            agent_id: handle.agent_id.clone(),
            provider: handle.provider.clone(),
            title: handle.title.clone(),
            status: handle.status,
            body,
            duration_ms,
        });
    }

    // 2. 已脱离 `runs` 的终态记录（如 `Failed` / `Interrupted`）。
    let terminal_ids: Vec<String> = streams
        .hybrid
        .undelivered_terminal_runs
        .iter()
        .filter(|(id, parent)| {
            parent.as_str() == session_id
                && !seen.contains(id.as_str())
                && !streams.hybrid.user_stopped.contains(id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect();
    if !terminal_ids.is_empty()
        && let Ok(records) = database.list_external_runs(workspace, session_id)
    {
        for rec in records {
            if !terminal_ids.iter().any(|id| id == &rec.agent_id) {
                continue;
            }
            let status =
                ExternalAgentStatus::parse(&rec.status).unwrap_or(ExternalAgentStatus::Failed);
            if status == ExternalAgentStatus::Cancelled {
                continue;
            }
            let body = rec
                .error_message
                .clone()
                .or_else(|| rec.last_report.clone())
                .map(|text| truncate_report(&text))
                .unwrap_or_else(|| "(no output)".to_string());
            let duration_ms = rec
                .completed_at_ms
                .map(|end| end.saturating_sub(rec.created_at_ms).max(0));
            out.push(PendingExternalReport {
                agent_id: rec.agent_id,
                provider: rec.provider,
                title: rec.title,
                status,
                body,
                duration_ms,
            });
        }
    }

    out
}

fn collect_all_running_siblings(streams: &ChatStreams, session_id: &str) -> Vec<String> {
    let mut lines = collect_running_external_siblings(streams, session_id);
    for handle in streams.subagents.values() {
        if handle.parent.session != session_id
            || handle.status != crate::event::chat::subagent::STATUS_RUNNING
            || handle.closed_without_report
            || handle.stopped_by_user
            || streams.user_stopped.contains(&handle.agent_id)
        {
            continue;
        }
        let name = handle
            .nickname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&handle.agent_id);
        lines.push(format!(
            "- {name} (id={}, role={}, status=running): {}",
            handle.agent_id,
            handle.role.as_str(),
            handle.title
        ));
    }
    lines
}

fn format_external_report_envelope(item: &PendingExternalReport) -> String {
    format!(
        "<external_agent_report agent_id=\"{}\" provider=\"{}\" title=\"{}\" status=\"{}\">\n{}\n</external_agent_report>",
        item.agent_id,
        item.provider,
        item.title,
        item.status.as_str(),
        item.body
    )
}

fn mark_ui_delivered(state: &mut AppState, session_id: &str, delivered_ids: &[String]) {
    let panes = state.all_pane_ids();
    for pane_id in panes {
        let Some(target) = state.pane_mut_anywhere(pane_id) else {
            continue;
        };
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            continue;
        }
        for run in &mut target.lx.external_agents.runs {
            if delivered_ids.iter().any(|id| id == &run.agent_id) {
                run.wait_pending_delivery = false;
            }
        }
    }
}

/// 节流将运行中外部代理的最新 `transcript_json` 刷新到 SQLite（供 Daemon SSE 推送给 TUI 实时渲染）。
pub(crate) fn maybe_flush_live_transcript(
    streams: &mut ChatStreams,
    persistence: &Persistence,
    agent_id: &str,
    force: bool,
) -> bool {
    const FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(400);
    let now = std::time::Instant::now();
    if !force
        && streams
            .hybrid
            .last_transcript_flush
            .get(agent_id)
            .is_some_and(|prev| now.saturating_duration_since(*prev) < FLUSH_INTERVAL)
    {
        return false;
    }
    let Some((ws, status, transcript_json)) = streams.hybrid.runs.get(agent_id).map(|h| {
        (
            h.workspace.clone(),
            h.status.as_str(),
            serde_json::to_string(&h.transcript).unwrap_or_else(|_| "[]".to_string()),
        )
    }) else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    streams
        .hybrid
        .last_transcript_flush
        .insert(agent_id.to_string(), now);
    database
        .update_external_run_state(
            &ws,
            agent_id,
            status,
            None,
            None,
            Some(&transcript_json),
            None,
        )
        .is_ok()
}
