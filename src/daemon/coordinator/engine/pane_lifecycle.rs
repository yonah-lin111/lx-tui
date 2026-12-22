//! Daemon 虚拟窗格生命周期与后台任务保活判定。
//!
//! - 当会话仍有运行中的子代理或外部 ACP 代理（或在途 spawn/resume、未交付终态汇报）时，
//!   保留其虚拟窗格与 `session_panes` 映射，确保后台任务完成后的自动唤醒与 SSE 镜像正常工作；
//! - 当会话完全空闲且无后台任务时，跨全部 `Workspace` 定位并移除其虚拟窗格，避免非主工作区窗格泄漏。

use std::collections::HashMap;

use tokio::sync::mpsc;

use crate::app::state::{AppState, RequestState};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::daemon::coordinator::{CoordinatorError, SessionCoordinator};
use crate::daemon::protocol::StartTurnRequest;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, ChatStreams};
use crate::tiling::PaneId;

/// 判断某会话当前是否仍有后台子代理、外部代理或后台 shell 活跃/待交付，需要保留虚拟窗格等待自动唤醒。
pub(super) fn has_active_background_work(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    let has_db_pending_reports = state
        .chat_session_key_for_pane(pane)
        .and_then(|ws| {
            persistence
                .database()
                .and_then(|db| db.pending_reports(&ws, session_id).ok())
        })
        .is_some_and(|reports| !reports.is_empty());
    let has_pending_async_asks = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.async_ask_count() > 0 || !p.lx.chat.pending_async_answers.is_empty());
    has_db_pending_reports
        || has_pending_async_asks
        || streams
            .subagents
            .values()
            .any(|h| h.root_session == session_id || h.parent.session == session_id)
        || streams
            .hybrid
            .runs
            .values()
            .any(|h| h.parent_session == session_id && h.status == ExternalAgentStatus::Running)
        || streams
            .hybrid
            .pending_spawns
            .values()
            .any(|(_, s)| s == session_id)
        || streams
            .hybrid
            .pending_resumes
            .values()
            .any(|(_, s)| s == session_id)
        || streams
            .hybrid
            .undelivered_terminal_runs
            .values()
            .any(|s| s == session_id)
        || streams
            .runtimes
            .get(session_id)
            .is_some_and(|rt| rt.manager().has_active_processes())
        || streams
            .pending_shell_reports
            .get(session_id)
            .is_some_and(|reports| !reports.is_empty())
}

/// 消费 `state.effects` 中的后台汇报唤醒效应（后台 shell / subagent / external），
/// 落库、拉起自动续轮并镜像到 `SessionCoordinator`，最后再按需回收真正空闲的虚拟窗格。
#[allow(clippy::too_many_arguments)]
pub(super) fn drain_daemon_background_reports(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::super::SteerCommand>>,
    root_pane: PaneId,
) -> bool {
    let drained = chat::apply_subagent_effects(state, streams, persistence);
    if drained {
        persistence.pump(state);
        chat::pump_chat_streams(state, streams, ev_tx, persistence);
    }
    // 无论自动续轮是由 `Effect::DrainSubagentReports`（后台 shell / 主轮结束）还是由
    // `SubagentFinished` / `HybridAcp` 内部直接调用 `drain_if_idle` 触发，都必须将尚未登记的
    // `Streaming` 虚拟窗格镜像进 `SessionCoordinator`，否则客户端收不到 SSE 汇报与增量。
    super::background::mirror_background_started_runs(state, coordinator, session_panes, steer_rxs);
    cleanup_idle_virtual_panes(
        state,
        streams,
        persistence,
        coordinator,
        session_panes,
        root_pane,
    );
    drained
}

/// 跨全部 `Workspace` 定位并移除非根虚拟窗格（避免仅搜 `active_tab_mut()` 导致非主工作区泄漏）。
pub(super) fn remove_virtual_pane(state: &mut AppState, pane: PaneId, root_pane: PaneId) {
    if pane == root_pane {
        return;
    }
    for ws in &mut state.workspaces {
        for tab in &mut ws.tabs {
            if tab.pane(pane).is_some() {
                tab.remove_pane(pane);
                return;
            }
        }
    }
}

/// 回收已彻底空闲且无后台任务的虚拟窗格与 `session_panes` 映射。
pub(super) fn cleanup_idle_virtual_panes(
    state: &mut AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    root_pane: PaneId,
) {
    let removable: Vec<(String, PaneId)> = session_panes
        .iter()
        .filter_map(|(sid, &pane)| {
            if pane == root_pane {
                return None;
            }
            if coordinator.has_active_run(sid) {
                return None;
            }
            if coordinator.has_pending_async_asks(sid) {
                return None;
            }
            if state
                .pane_anywhere(pane)
                .is_some_and(|p| !matches!(p.lx.chat.request, RequestState::Idle))
            {
                return None;
            }
            if has_active_background_work(state, streams, persistence, pane, sid) {
                return None;
            }
            Some((sid.clone(), pane))
        })
        .collect();

    for (sid, pane) in removable {
        session_panes.remove(&sid);
        remove_virtual_pane(state, pane, root_pane);
    }
}

/// 按工作区隔离分配虚拟窗格，避免不同工作区并发共享同一 Daemon 时串扰 `Workspace.cwd`。
pub(super) fn allocate_virtual_pane(
    state: &mut AppState,
    session_panes: &mut HashMap<String, PaneId>,
    session_id: Option<&str>,
    req: &StartTurnRequest,
) -> Result<PaneId, CoordinatorError> {
    if let Some(sid) = session_id
        && let Some(&existing) = session_panes.get(sid)
        && state.pane_anywhere(existing).is_some()
        && state.workspace_cwd_for_pane(existing).as_deref() == Some(req.env.workspace.as_path())
    {
        return Ok(existing);
    }
    let ws_idx = if let Some(idx) = state
        .workspaces
        .iter()
        .position(|ws| ws.cwd.as_deref() == Some(req.env.workspace.as_path()))
    {
        idx
    } else {
        let name = req
            .env
            .workspace
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        state
            .workspaces
            .push(crate::app::state::Workspace::single_terminal(
                name,
                Some(req.env.workspace.clone()),
            ));
        state.workspaces.len() - 1
    };
    let tab_idx = state.workspaces[ws_idx].active_tab;
    let pane = {
        let tab = &mut state.workspaces[ws_idx].tabs[tab_idx];
        let root = tab.layout.focus();
        tab.split_pane(root, ratatui::layout::Direction::Vertical)
    };
    let pane = match pane {
        Some(pane) => pane,
        None => {
            // 禁止回退覆写 `root` 窗格：在当前工作区新建独立 Tab 隔离虚拟窗格。
            let new_tab = crate::app::state::Tab::single_terminal();
            let pane = new_tab.layout.focus();
            state.workspaces[ws_idx].tabs.push(new_tab);
            pane
        }
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return Err(CoordinatorError::Internal(
            "failed to allocate virtual pane for session".into(),
        ));
    };
    target.view = crate::app::state::PaneView::Lx;
    target.lx.set_project_root(Some(req.env.workspace.clone()));
    Ok(pane)
}

#[cfg(test)]
mod tests;
