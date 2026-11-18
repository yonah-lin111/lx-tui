//! 窗格运行时状态同步：PTY 喂入、进程退出、cwd/Agent 快照更新、视口滚动与 Agents 条目跳转。

use std::path::Path;

use crate::app::state::{AppState, PaneKind, PaneView};
use crate::detect::PaneAgentSnapshot;
use crate::tiling::PaneId;

use super::super::selection::clear_selection;
use super::super::workspace;
use super::toggle_pane_view;

/// 喂入窗格输出；返回需要写回 PTY 的响应。
pub fn feed_pane(state: &mut AppState, id: PaneId, bytes: &[u8]) -> Vec<u8> {
    state
        .pane_mut_anywhere(id)
        .map(|pane| pane.terminal.feed(bytes))
        .unwrap_or_default()
}

/// 标记窗格进程已退出；保留最后一屏，同时清理残留终端 Agent 恢复态。
pub fn mark_pane_exited(state: &mut AppState, id: PaneId) {
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.exited = true;
        pane.restoring_agent = None;
    }
    update_pane_agent(state, id, None);
}

/// 更新窗格 shell cwd（路径与标题标签）；任一变化返回 true（供置脏重绘）。
pub fn update_pane_cwd(state: &mut AppState, id: PaneId, cwd: &Path, label: String) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    if pane.cwd.as_deref() == Some(cwd) && pane.cwd_label.as_deref() == Some(label.as_str()) {
        return false;
    }
    pane.cwd = Some(cwd.to_path_buf());
    pane.cwd_label = Some(label);
    true
}

/// 更新窗格 Agent 快照（None 移除条目）；有变化返回 true（供置脏重绘）。
pub fn update_pane_agent(
    state: &mut AppState,
    id: PaneId,
    snapshot: Option<PaneAgentSnapshot>,
) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    if pane.agent == snapshot {
        return false;
    }
    let previous_kind = pane.agent.as_ref().map(|snapshot| snapshot.kind);
    let next_kind = snapshot.as_ref().map(|snapshot| snapshot.kind);
    let kind_changed = previous_kind != next_kind;
    if kind_changed {
        pane.terminal_agent_title = None;
        if next_kind.is_none() {
            pane.terminal_agent_command = None;
        }
    }
    pane.agent = snapshot;
    if kind_changed {
        // Agent 退出或换种类后，指向旧条目的菜单/标题弹窗必须失效。
        super::super::close_agent_overlays_for_pane(state, id);
        workspace::mark_pane_layout_dirty(state, id);
    }
    true
}

/// 点击 Agents 条目：切到所属标签、聚焦窗格、将窗格主视图切至条目对应的 `target_view`（`Lx` 或 `Terminal`）、收回 prompt 焦点；返回是否成功。
pub fn focus_agent_pane_view(state: &mut AppState, pane: PaneId, target_view: PaneView) -> bool {
    let Some(tab_index) = state
        .active_workspace()
        .tabs
        .iter()
        .position(|tab| tab.pane(pane).is_some())
    else {
        return false;
    };
    state.active_workspace_mut().active_tab = tab_index;
    if state
        .active_tab()
        .pane(pane)
        .is_some_and(|target| target.view != target_view)
    {
        toggle_pane_view(state, pane);
    }
    super::super::focus::focus_pane(state, pane);
    clear_selection(state);
    workspace::mark_workspace_layout_dirty(state, state.active_workspace);
    true
}

/// 点击 Agents 条目（仅测试兼容）：切到所属标签、聚焦窗格、lx 视图切回终端、收回 prompt 焦点；返回是否成功。
#[cfg(test)]
pub fn focus_agent_pane(state: &mut AppState, pane: PaneId) -> bool {
    focus_agent_pane_view(state, pane, PaneView::Terminal)
}

/// 把终端窗格视口移动到距内容顶部 `offset` 行（0 为最旧一屏）；返回视口是否移动。
pub fn set_terminal_scroll(state: &mut AppState, pane: PaneId, offset: usize) -> bool {
    state.pane_mut_anywhere(pane).is_some_and(|target| {
        target.kind == PaneKind::Terminal && target.terminal.scroll_to_content_offset(offset)
    })
}
