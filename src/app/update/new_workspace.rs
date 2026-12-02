//! 新建工作区双 Tab（`Local` | `Remote`）模态弹窗更新逻辑。

use std::time::Instant;

use crate::app::actions::OverlayKey;
use crate::app::overlay::{NewWorkspace, NewWorkspaceTab, Overlay};
use crate::app::state::AppState;

use super::menu::close_overlay;

/// 打开新建工作区弹窗：清空滚动与拖拽状态，默认进入 `Local` Tab 并快照远程主机列表。
pub fn open_new_workspace_dialog(state: &mut AppState) {
    state.workspace_scroll_drag = None;
    state.workspace_drag = None;
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.workspace_history.new_workspace_confirming = false;
    let opened = state.opened_remote_host_ids();
    state.overlay = Some(Overlay::NewWorkspace(NewWorkspace::new(
        &state.remote_config,
        &opened,
    )));
}

/// 切换新建工作区弹窗标签页；同步清除 `Local` 二次确认状态。
pub fn switch_new_workspace_tab(state: &mut AppState, next: NewWorkspaceTab) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    state.workspace_history.new_workspace_confirming = false;
    dialog.switch_tab(next)
}

/// 更新新建工作区弹窗 Tab 悬停状态；仅当悬停在未激活 Tab 时触发变化。
pub fn hover_new_workspace_tab(state: &mut AppState, hover: Option<NewWorkspaceTab>) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let next = hover.filter(|tab| *tab != dialog.tab);
    if dialog.tab_hover == next {
        return false;
    }
    dialog.tab_hover = next;
    true
}

/// 切换 `NewWorkspace` Remote Tab 选中行（循环）。
pub fn move_new_workspace_remote_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    dialog.move_remote_selection(delta)
}

/// 点选 `NewWorkspace` Remote Tab 中的某一行（过滤下标）。
pub fn set_new_workspace_remote_selection(state: &mut AppState, filtered_index: usize) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    dialog.select_remote(filtered_index)
}

/// Remote Tab 列表行双击判定（400ms 窗口）。
pub fn new_workspace_remote_double_click(
    state: &mut AppState,
    filtered_index: usize,
    now: Instant,
) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    let double = dialog.remote_last_click.is_some_and(|(last, at)| {
        last == filtered_index
            && now.saturating_duration_since(at) <= super::PROMPT_DOUBLE_CLICK_WINDOW
    });
    dialog.remote_last_click = if double {
        None
    } else {
        Some((filtered_index, now))
    };
    double
}

/// 滚轮滚动 `NewWorkspace` Remote Tab 主机列表视口。
pub fn scroll_new_workspace_remote(
    state: &mut AppState,
    delta: isize,
    start: usize,
    visible: usize,
) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    dialog.scroll_remote_viewport(delta, start, visible)
}

/// 直接设定 `NewWorkspace` Remote Tab 主机列表视口起点。
pub fn set_new_workspace_remote_viewport(
    state: &mut AppState,
    offset: usize,
    visible: usize,
) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    dialog.set_remote_viewport(offset, visible)
}

/// 清空当前 Tab 输入框（供 `[clear ^c]` 按钮调用）。
pub fn clear_new_workspace_input(state: &mut AppState) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    match dialog.tab {
        NewWorkspaceTab::Local => {
            let had_text = !dialog.input.text().is_empty();
            let was_confirming =
                std::mem::replace(&mut state.workspace_history.new_workspace_confirming, false);
            dialog.input.apply_edit_key(OverlayKey::Clear);
            had_text || was_confirming
        }
        NewWorkspaceTab::Remote => dialog.clear_remote_query(),
    }
}

/// 提交当前 Tab（供 `[create ↵]` / `[open ↵]` / `Enter` 共用）。
pub fn submit_new_workspace(state: &mut AppState) {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        return;
    };
    match dialog.tab {
        NewWorkspaceTab::Local => super::dialog::commit_new_workspace(state),
        NewWorkspaceTab::Remote => {
            commit_new_remote_workspace(state);
        }
    }
}

/// 在 `Remote` Tab 下提交当前高亮主机：已打开则直接切换，未打开则新建 Remote workspace。
pub fn commit_new_remote_workspace(state: &mut AppState) -> bool {
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        return false;
    };
    if dialog.tab != NewWorkspaceTab::Remote {
        return false;
    }
    let Some(host_id) = dialog.selected_remote_host().map(|row| row.id.clone()) else {
        return false;
    };
    state.overlay = None;
    super::remote_workspace::create_remote_workspace(state, &host_id)
}

/// 当配置变化时同步刷新打开中的 `Overlay::NewWorkspace` 远程主机列表。
pub fn sync_new_workspace_remote_hosts(state: &mut AppState) -> bool {
    let opened = state.opened_remote_host_ids();
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.refresh_remote_hosts(&state.remote_config, &opened)
}

/// 处理 `Overlay::NewWorkspace` 键盘事件。
pub(crate) fn apply_new_workspace_key(state: &mut AppState, key: OverlayKey) {
    if key == OverlayKey::Esc {
        close_overlay(state);
        return;
    }
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() else {
        return;
    };
    if key == OverlayKey::Tab {
        let next = dialog.tab.toggled();
        state.workspace_history.new_workspace_confirming = false;
        dialog.switch_tab(next);
        return;
    }
    if matches!(key, OverlayKey::Left | OverlayKey::Right)
        && dialog.active_input().text().is_empty()
    {
        let next = match key {
            OverlayKey::Left => NewWorkspaceTab::Local,
            _ => NewWorkspaceTab::Remote,
        };
        state.workspace_history.new_workspace_confirming = false;
        dialog.switch_tab(next);
        return;
    }

    match dialog.tab {
        NewWorkspaceTab::Local => match key {
            OverlayKey::Enter => {
                super::dialog::commit_new_workspace(state);
            }
            OverlayKey::Up | OverlayKey::Down => {}
            OverlayKey::Char(_)
            | OverlayKey::Clear
            | OverlayKey::Cut
            | OverlayKey::Backspace
            | OverlayKey::Delete
            | OverlayKey::Left
            | OverlayKey::Right
            | OverlayKey::WordLeft
            | OverlayKey::WordRight
            | OverlayKey::Home
            | OverlayKey::End
            | OverlayKey::LineStart
            | OverlayKey::SelectAll
            | OverlayKey::LineEnd
            | OverlayKey::DeleteToLineStart
            | OverlayKey::DeleteToLineEnd
            | OverlayKey::DeleteWordBackward
            | OverlayKey::DeleteWordForward
            | OverlayKey::Undo
            | OverlayKey::Redo => {
                state.workspace_history.new_workspace_confirming = false;
                dialog.input.apply_edit_key(key);
            }
            _ => {}
        },
        NewWorkspaceTab::Remote => match key {
            OverlayKey::Up => {
                dialog.move_remote_selection(-1);
            }
            OverlayKey::Down => {
                dialog.move_remote_selection(1);
            }
            OverlayKey::Enter => {
                commit_new_remote_workspace(state);
            }
            OverlayKey::Clear => {
                dialog.clear_remote_query();
            }
            OverlayKey::Char(_)
            | OverlayKey::Cut
            | OverlayKey::Backspace
            | OverlayKey::Delete
            | OverlayKey::Left
            | OverlayKey::Right
            | OverlayKey::WordLeft
            | OverlayKey::WordRight
            | OverlayKey::Home
            | OverlayKey::End
            | OverlayKey::LineStart
            | OverlayKey::SelectAll
            | OverlayKey::LineEnd
            | OverlayKey::DeleteToLineStart
            | OverlayKey::DeleteToLineEnd
            | OverlayKey::DeleteWordBackward
            | OverlayKey::DeleteWordForward
            | OverlayKey::Undo
            | OverlayKey::Redo => {
                let before = dialog.remote_query.text().to_string();
                if dialog.remote_query.apply_edit_key(key) && dialog.remote_query.text() != before {
                    dialog.normalize_remote_selection();
                }
            }
            _ => {}
        },
    }
}

#[cfg(test)]
#[path = "new_workspace/tests.rs"]
mod tests;
