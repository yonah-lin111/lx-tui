//! 外部 ACP Agent 完成/失败后的自动唤醒与跨池运行清单（对齐 `subagent::settle`）。
//!
//! 约束：
//! - 仅在当前进程实时运行期触发（`handle_turn_finished` 或主会话回 `Idle` 时）；
//! - 重开/加载历史会话绝不写入 `undelivered_terminal_runs`，严格静默；
//! - 若当前会话存在活跃 `PendingExternalWait`，由显式 `wait` 消费，不抢先自动唤醒。

use std::collections::HashSet;

use crate::app::state::AppState;
use crate::chat::hybrid::{ExternalAgentStatus, truncate_report};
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

/// 收集同一父会话下仍在运行的外部 ACP 代理描述行（供 `hybrid::settle` 与 `subagent::settle` 测试共用）。
#[cfg(test)]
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
