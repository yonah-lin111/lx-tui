//! Daemon 虚拟窗格生命周期与后台任务保活判定。
//!
//! - 当会话仍有运行中的子代理或外部 ACP 代理（或在途 spawn/resume、未交付终态汇报）时，
//!   保留其虚拟窗格与 `session_panes` 映射，确保后台任务完成后的自动唤醒与 SSE 镜像正常工作；
//! - 当会话完全空闲且无后台任务时，跨全部 `Workspace` 定位并移除其虚拟窗格，避免非主工作区窗格泄漏。

use std::collections::HashMap;

use tokio::sync::mpsc;

use crate::app::state::{AppState, RequestState};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::daemon::coordinator::SessionCoordinator;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, ChatStreams};
use crate::tiling::PaneId;

/// 判断某会话当前是否仍有后台子代理、外部代理或后台 shell 活跃/待交付，需要保留虚拟窗格等待自动唤醒。
pub(super) fn has_active_background_work(streams: &ChatStreams, session_id: &str) -> bool {
    streams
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
            .is_some_and(|rt| rt.manager().running_count() > 0)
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
        super::background::mirror_background_started_runs(
            state,
            coordinator,
            session_panes,
            steer_rxs,
        );
    }
    cleanup_idle_virtual_panes(state, streams, coordinator, session_panes, root_pane);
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
            if state
                .pane_anywhere(pane)
                .is_some_and(|p| !matches!(p.lx.chat.request, RequestState::Idle))
            {
                return None;
            }
            if has_active_background_work(streams, sid) {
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
