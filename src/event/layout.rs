//! 工作区布局恢复后的按需编排。

use std::collections::HashMap;
use std::time::Instant;

use tokio::sync::mpsc;

use super::remote::PaneSession;
use crate::app::state::{AppState, PaneKind};
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::{AppEvent, session};

/// 是否有已激活 PTY 工作区中启动恢复的终端 Agent 5 秒宽限截止时刻已到期。
pub(crate) fn restoring_agent_due(state: &AppState, now: Instant) -> bool {
    state.all_active_pty_pane_ids().into_iter().any(|id| {
        state.pane_anywhere(id).is_some_and(|pane| {
            pane.kind == PaneKind::Terminal
                && !pane.exited
                && pane
                    .restoring_agent
                    .is_some_and(|(_, deadline)| now >= deadline)
        })
    })
}

/// 泵送持久化效应并在发生状态变更（含动态恢复工作区）后同帧对齐 PTY。
pub(crate) fn pump_with_layout_sync(
    state: &mut AppState,
    persistence: &mut Persistence,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
) -> bool {
    let changed = persistence.pump(state);
    if changed {
        let host_db = persistence.database_path();
        session::reconcile_sessions_with_host(state, sessions, sender, host_db.as_deref());
    }
    changed
}
