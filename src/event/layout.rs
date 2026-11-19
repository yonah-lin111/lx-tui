//! 工作区布局恢复后的按需懒加载编排。

use std::collections::HashMap;
use std::time::Instant;

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::state::lx::LxEntry;
use crate::app::state::{AppState, PaneKind, PaneView};
use crate::db::service::Persistence;
use crate::pty::PtySession;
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

/// 泵送持久化效应并在发生状态变更（含动态恢复工作区）后同帧对齐 PTY 与懒加载。
pub(crate) fn pump_with_layout_sync(
    state: &mut AppState,
    persistence: &mut Persistence,
    sessions: &mut HashMap<PaneId, PtySession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
) -> bool {
    let mut changed = pump_lazy_chat_loads(state);
    let pumped = persistence.pump(state);
    changed |= pumped;
    if pumped {
        session::reconcile_sessions(state, sessions, sender);
        if pump_lazy_chat_loads(state) {
            changed = true;
            changed |= persistence.pump(state);
        }
    }
    changed
}

/// 扫描当前工作区当前激活标签内的可见窗格：若某个 `lx-native` 窗格带有启动恢复的
/// `session_id` 且尚未读取消息列表（`pending_lazy_load == true`），立即入队一次后台加载。
///
/// 非激活标签、折叠窄条窗格与停留在终端视图的窗格保持 `pending_lazy_load == true`，
/// 直到用户实际切到并查看该 `lx-native` 窗格时才触发 DB 读取。
pub(crate) fn pump_lazy_chat_loads(state: &mut AppState) -> bool {
    if state.panes_collapsed {
        return false;
    }
    let visible_panes: Vec<PaneId> = {
        let ws = state.active_workspace();
        // 工作区尚在等待首次 Git 元数据解析时暂缓懒加载，避免 linked worktree 误用 cwd 查库清空已恢复会话。
        if ws.git.is_none() && ws.git_pending {
            return false;
        }
        let Some(tab) = ws.tabs.get(ws.active_tab) else {
            return false;
        };
        tab.layout.visible_pane_ids()
    };

    let mut pending = Vec::new();
    for pane_id in visible_panes {
        let Some(pane) = state.pane_anywhere(pane_id) else {
            continue;
        };
        if pane.view == PaneView::Lx
            && pane.lx.entry == LxEntry::Native
            && pane.lx.chat.pending_lazy_load
            && !pane.lx.chat.loading_session
            && !pane.lx.chat.request.is_busy()
            && let Some(session_id) = pane.lx.chat.session_id.clone()
        {
            pending.push((pane_id, session_id));
        }
    }
    if pending.is_empty() {
        return false;
    }
    for (pane_id, session_id) in pending {
        if let Some(pane) = state.pane_mut_anywhere(pane_id) {
            pane.lx.chat.pending_lazy_load = false;
            pane.lx.chat.loading_session = true;
        }
        state.effects.push(Effect::LoadChatSession {
            pane: pane_id,
            session_id,
        });
    }
    true
}
