//! 工作区布局恢复后的按需懒加载编排。

use crate::app::effects::Effect;
use crate::app::state::lx::LxEntry;
use crate::app::state::{AppState, PaneView};
use crate::tiling::PaneId;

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
