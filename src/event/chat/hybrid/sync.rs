//! Hybrid 外部 ACP Agent 会话级加载同步、停止/取消清理与空闲 LRU / TTL 回收。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::app::state::{AppState, ExternalAgentRunView};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::super::ChatStreams;
use super::stream::{
    broadcast_external_run_update, finalize_removed_handle, finalize_removed_handle_at,
};

/// 加载并同步某会话全部外部实例记录（DB 持久化记录 + 内存存活状态）到窗格。
pub(crate) fn handle_load_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    let matches_session = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id));
    if !matches_session {
        return false;
    }

    let workspace = state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.workspace_cwd_for_pane(pane));
    let mut by_id: HashMap<String, ExternalAgentRunView> = HashMap::new();

    if let Some((db, ws)) = persistence.database().zip(workspace.as_deref()) {
        // 仅在内存不存在该会话任何活跃或在途实例时批量清理遗留 `running`/`idle` 行，避免误伤活进程。
        let has_live_active = streams
            .hybrid
            .runs
            .values()
            .any(|h| h.parent_session == session_id && h.status.is_active())
            || streams
                .hybrid
                .pending_spawns
                .values()
                .any(|(_, s)| s == session_id)
            || streams
                .hybrid
                .pending_resumes
                .values()
                .any(|(_, s)| s == session_id);
        // 客户端启用或已连接后台 Daemon 时，外部 ACP 活进程由 Daemon 独占管理，客户端本地 `runs` 为空属正常，
        // 严禁在启动初期或 SSE 短暂重连窗口把 Daemon 正在运行的 external 记录误判为崩溃残留。
        let managed_by_remote_daemon = state.daemon.enabled || state.daemon.connected;
        if !managed_by_remote_daemon && !has_live_active {
            let _ = db.recover_stale_external_runs(ws, session_id);
        }
        if let Ok(records) = db.list_external_runs(ws, session_id) {
            for record in records {
                let mut view = ExternalAgentRunView::from_record(&record);
                view.wait_pending_delivery = streams
                    .hybrid
                    .undelivered_terminal_runs
                    .contains_key(&record.agent_id);
                let is_live_or_pending = streams.hybrid.runs.contains_key(&view.agent_id)
                    || streams.hybrid.pending_spawns.contains_key(&view.agent_id)
                    || streams.hybrid.pending_resumes.contains_key(&view.agent_id);
                if !managed_by_remote_daemon
                    && matches!(
                        view.status,
                        ExternalAgentStatus::Running | ExternalAgentStatus::Idle
                    )
                    && !is_live_or_pending
                {
                    let recovered_status = if view.status == ExternalAgentStatus::Running {
                        ExternalAgentStatus::Interrupted
                    } else {
                        ExternalAgentStatus::Completed
                    };
                    let completed_at = if record.updated_at_ms >= record.created_at_ms {
                        record.updated_at_ms
                    } else {
                        now_ms()
                    };
                    let _ = db.update_external_run_state(
                        ws,
                        &view.agent_id,
                        recovered_status.as_str(),
                        None,
                        None,
                        None,
                        Some(completed_at),
                    );
                    view.status = recovered_status;
                    view.completed_at_ms = Some(completed_at);
                }
                by_id.insert(view.agent_id.clone(), view);
            }
        }
    }

    for handle in streams.hybrid.runs.values() {
        if handle.parent_session == session_id {
            by_id.insert(handle.agent_id.clone(), handle.to_run_view());
        }
    }

    let mut runs: Vec<ExternalAgentRunView> = by_id.into_values().collect();
    runs.sort_by(|a, b| {
        a.started_at_ms
            .cmp(&b.started_at_ms)
            .then_with(|| a.agent_id.cmp(&b.agent_id))
    });
    crate::app::update::apply_external_runs_loaded(state, pane, session_id, runs)
}

/// 用户主动停止外部 ACP 实例（停止面板或 `TaskTab::External` 按 `x`）。
pub(crate) fn handle_stop_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    let target_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && match agent_id {
                    Some(id) => h.agent_id == id,
                    None => h.status == ExternalAgentStatus::Running,
                }
        })
        .map(|h| h.agent_id.clone())
        .collect();

    let mut stopped = 0usize;
    // 同步拦截在途 `spawn`/`resume`；仅已落库的实例（`runs` 与 `pending_resumes`）写入 `user_stopped`，
    // 未落库的 `pending_spawns` 摘除占位即可，避免泄漏幽灵 ID。
    let pending_spawn_ids: Vec<String> = streams
        .hybrid
        .pending_spawns
        .iter()
        .filter(|(id, (_, s))| {
            s == session_id && agent_id.is_none_or(|target| target == id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in pending_spawn_ids {
        streams.hybrid.pending_spawns.remove(&id);
        stopped += 1;
    }
    let pending_resume_ids: Vec<String> = streams
        .hybrid
        .pending_resumes
        .iter()
        .filter(|(id, (_, s))| {
            s == session_id && agent_id.is_none_or(|target| target == id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in pending_resume_ids {
        streams.hybrid.pending_resumes.remove(&id);
        streams.hybrid.user_stopped.insert(id.clone());
        streams.notify_user_stop(&id);
        let _ = super::super::record_or_queue_user_state_update(
            state,
            streams,
            persistence,
            pane,
            session_id,
            super::super::MidTurnStateUpdate::ExternalStopped(format!(
                "- id={id} status=stopped stopped_by_user=true note=\"stopped by user; do not resume or send input unless the user asks\""
            )),
        );
        stopped += 1;
    }

    for id in target_ids {
        let Some(mut handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let provider = handle.provider.clone();
        let cwd = handle.cwd.clone();
        handle.interrupted_by_user = true;
        streams.hybrid.user_stopped.insert(id.clone());
        let _ = super::super::record_or_queue_user_state_update(
            state,
            streams,
            persistence,
            pane,
            session_id,
            super::super::MidTurnStateUpdate::ExternalStopped(format!(
                "- id={id} provider={provider} status=stopped stopped_by_user=true note=\"stopped by user; do not resume or send input unless the user asks\" cwd={cwd}"
            )),
        );
        let (view_pane, view_session, view) = finalize_removed_handle(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Interrupted,
            None,
        );
        crate::app::update::apply_external_run_update(state, view_pane, &view_session, view);
        crate::app::update::request_external_cards_refresh(state, view_pane);
        stopped += 1;
    }

    if agent_id.is_none() && stopped > 0 {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                format!("Stopped {stopped} external agent(s)"),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
    }

    stopped > 0
}

/// 会话/窗格生命周期清理：回收全部匹配的存活实例并同步取消在途 `spawn`/`resume`。
pub(crate) fn handle_cancel_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: Option<PaneId>,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    let mut changed = false;

    if agent_id.is_none() {
        let before_spawns = streams.hybrid.pending_spawns.len();
        streams.hybrid.pending_spawns.retain(|_, (entry_pane, s)| {
            !(s == session_id && pane.is_none_or(|p| p == *entry_pane))
        });
        let before_resumes = streams.hybrid.pending_resumes.len();
        streams.hybrid.pending_resumes.retain(|_, (entry_pane, s)| {
            !(s == session_id && pane.is_none_or(|p| p == *entry_pane))
        });
        changed |= streams.hybrid.pending_spawns.len() != before_spawns
            || streams.hybrid.pending_resumes.len() != before_resumes;
    } else if let Some(id) = agent_id {
        if streams
            .hybrid
            .pending_spawns
            .get(id)
            .is_some_and(|(entry_pane, s)| s == session_id && pane.is_none_or(|p| p == *entry_pane))
        {
            changed |= streams.hybrid.pending_spawns.remove(id).is_some();
        }
        if streams
            .hybrid
            .pending_resumes
            .get(id)
            .is_some_and(|(entry_pane, s)| s == session_id && pane.is_none_or(|p| p == *entry_pane))
        {
            changed |= streams.hybrid.pending_resumes.remove(id).is_some();
        }
    }

    let target_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && pane.is_none_or(|p| h.parent_pane == p)
                && agent_id.is_none_or(|id| h.agent_id == id)
        })
        .map(|h| h.agent_id.clone())
        .collect();

    for id in target_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let (view_pane, view_session, view) = finalize_removed_handle(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Cancelled,
            None,
        );
        crate::app::update::apply_external_run_update(state, view_pane, &view_session, view);
        crate::app::update::request_external_cards_refresh(state, view_pane);
        changed = true;
    }

    // 同步清理已脱离 `runs` 的终态未交付记录、节流时间戳与用户停止标记，避免会话删除/全窗格关闭后泄漏或重开串味。
    if let Some(id) = agent_id {
        if streams
            .hybrid
            .undelivered_terminal_runs
            .remove(id)
            .is_some()
        {
            changed = true;
        }
        streams.hybrid.last_transcript_flush.remove(id);
        streams.hybrid.user_stopped.remove(id);
    } else if pane.is_none() {
        let mut removed_ids = Vec::new();
        streams
            .hybrid
            .undelivered_terminal_runs
            .retain(|id, parent| {
                if parent == session_id {
                    removed_ids.push(id.clone());
                    false
                } else {
                    true
                }
            });
        for id in &removed_ids {
            streams.hybrid.last_transcript_flush.remove(id);
            streams.hybrid.user_stopped.remove(id);
        }
        if !removed_ids.is_empty() {
            changed = true;
        }
    }

    changed
}

/// 全局 `Idle` 实例数上限兜底（LRU 淘汰）：当全进程空闲外部实例超过 [`super::MAX_IDLE_EXTERNAL_AGENTS`] 时，
/// 自动关闭最久未用的空闲实例并落库 `completed`（冻结在最后活跃时间，后续可 `resume` 恢复）。
///
/// `protect_id` 为刚转入 `Idle` 的句柄 ID；当上限 >= 1 时绝不自淘汰该句柄。
pub(crate) fn enforce_idle_cap(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    protect_id: Option<&str>,
) -> bool {
    enforce_idle_cap_with_limit(
        state,
        streams,
        persistence,
        super::MAX_IDLE_EXTERNAL_AGENTS,
        protect_id,
    )
}

/// 可指定上限的全局 `Idle` LRU 淘汰（便于单测确定性验证）。
pub(crate) fn enforce_idle_cap_with_limit(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    max_idle: usize,
    protect_id: Option<&str>,
) -> bool {
    let mut idle_candidates: Vec<(Option<Instant>, u64, String)> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.status == ExternalAgentStatus::Idle && h.waiting_interaction.is_none())
        .map(|h| (h.idle_since, h.idle_seq, h.agent_id.clone()))
        .collect();

    if idle_candidates.len() <= max_idle {
        return false;
    }

    idle_candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let evict_count = idle_candidates.len().saturating_sub(max_idle);
    let evicted_ids: Vec<String> = idle_candidates
        .into_iter()
        .filter(|(_, _, id)| !(max_idle >= 1 && protect_id == Some(id.as_str())))
        .take(evict_count)
        .map(|(_, _, id)| id)
        .collect();
    if evicted_ids.is_empty() {
        return false;
    }

    for id in evicted_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let completed_at = handle.last_active_at_ms.max(handle.started_at_ms);
        tracing::info!(
            target: "lx::hybrid",
            agent_id = %id,
            provider = %handle.provider,
            max_idle,
            "evicted oldest idle external ACP agent due to global idle cap"
        );
        let (view_pane, view_session, view) = finalize_removed_handle_at(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Completed,
            None,
            completed_at,
        );
        broadcast_external_run_update(state, view_pane, &view_session, view);
    }

    true
}

/// 回收连续空闲超过 `ttl` 且无挂起人工交互的外部 ACP 实例：
/// 落库 `completed`（`completed_at_ms` 冻结在最后活跃时间）并后台优雅关闭子进程。
pub(crate) fn reap_idle_external_agents_with_ttl(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    now: Instant,
    ttl: Duration,
) -> bool {
    let expired_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.status == ExternalAgentStatus::Idle
                && h.waiting_interaction.is_none()
                && h.idle_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= ttl)
        })
        .map(|h| h.agent_id.clone())
        .collect();

    if expired_ids.is_empty() {
        return false;
    }

    for id in expired_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let completed_at = handle.last_active_at_ms.max(handle.started_at_ms);
        tracing::info!(
            target: "lx::hybrid",
            agent_id = %id,
            provider = %handle.provider,
            idle_ttl_secs = ttl.as_secs(),
            "auto-closing idle external ACP agent after TTL"
        );
        let (view_pane, view_session, view) = finalize_removed_handle_at(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Completed,
            None,
            completed_at,
        );
        broadcast_external_run_update(state, view_pane, &view_session, view);
    }

    true
}
