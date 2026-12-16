//! 右侧统一容器的面板切换与悬停状态。

use crate::app::state::{AppState, FocusedContainer, RightTab};

use super::selection::clear_selection;
use super::todo::commit_todo_edit;

/// 切换右侧容器面板。切走 Prompt 时收起"指向可见位置的瞬时指针"；
/// Prompt 的正文、光标、滚动、撤销栈、页与视图模式**一律不动**。
pub fn select_right_tab(state: &mut AppState, tab: RightTab) -> bool {
    // 点 tab 就是「点了右侧容器」：**无论 tab 有没有变**都要把焦点交给它。
    // 先聚焦再判早退——否则「主区持焦点、右栏已停在 Todo」时再点 Todo tab
    // 会因同 tab 早退，高亮留在主区（用户报告的错位）。
    let changed = focus_right_tab(state, tab);
    if state.right_tab == tab {
        return changed;
    }
    let prev = state.right_tab;
    commit_todo_edit(state); // 切走 Todo 时提交进行中的编辑（与切工作区同口径）
    state.right_tab = tab;
    state.right_tab_hover = None;
    state.prompt_drag = None; // 拖拽现场不跨面板存活
    state.todo_hover = None;
    state.todo_drag = None;
    state.todo_scroll_drag = None;
    state.todo_row_click = None;
    state.todo_input_drag = false;
    state.todo.scope_list.hover = None;
    state.todo.scope_list.scroll_drag = None;
    if prev == RightTab::Prompt {
        clear_selection(state); // prompt 选区
        state.prompt.clear_panel(); // 块/斜杠/提及/引用/粘贴面板
        state.prompt_tree_hover = None; // 列表悬停行
        state.prompt_recent_hover = None; // recent 抽屉悬停行
    } else if prev == RightTab::Docs {
        super::docs::commit_editing_doc(state);
        clear_selection(state);
        state.docs.clear_panel();
        state.docs_hover = None;
        state.docs_drag = None;
        state.docs_row_click = None;
        state.docs_scroll_drag = None;
        state.docs_search_drag = false;
    } else if prev == RightTab::Preview {
        state.preview_selection = None;
        state.preview_press_hit = None;
    } else if prev == RightTab::Web {
        clear_right_web_transient_state(state);
    } else if prev == RightTab::Files {
        state.files_panel.clear_transient();
    }
    match tab {
        RightTab::Prompt => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
        }
        RightTab::Docs => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
            super::docs::sync_docs_mention_root(state);
        }
        RightTab::Todo => {}
        RightTab::Preview => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
            let pane_id = state.active_tab().layout.focus();
            if let Some(pane) = state.active_pane()
                && pane.is_lx_host()
                && let Some(sid) = pane.effective_lx_session_id()
                && (!pane.lx.preview.loaded || pane.lx.preview.session_id.as_deref() != Some(sid))
            {
                state
                    .effects
                    .push(crate::app::effects::Effect::LoadPreview {
                        pane: pane_id,
                        session_id: sid.to_string(),
                    });
            }
        }
        RightTab::Web => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
            super::chat::web::apply_ai_web_status(&mut state.right_web.lx);
        }
        RightTab::Files => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
            super::files::sync_active_workspace(state, false);
        }
    }
    true
}

/// 切离或折叠右侧 `Web` Tab 时只收起指向可见位置的瞬时浮层/选区/拖拽现场；
/// 对话记录、草稿、选中站点、模型配置与在途流/报告全量保活。
pub(crate) fn clear_right_web_transient_state(state: &mut AppState) {
    let web_id = state.right_web_id;
    state.right_web.lx.clear_transient_popups();
    if state
        .lx_selection
        .as_ref()
        .is_some_and(|sel| sel.pane() == web_id)
    {
        state.lx_selection = None;
    }
    if state.lx_input_drag == Some(web_id) {
        state.lx_input_drag = None;
    }
    if state
        .lx_history_scroll_drag
        .is_some_and(|(id, _)| id == web_id)
    {
        state.lx_history_scroll_drag = None;
    }
    if state.lx_scroll_drag.is_some_and(|(id, _)| id == web_id) {
        state.lx_scroll_drag = None;
    }
    if state
        .lx_card_press
        .as_ref()
        .is_some_and(|(id, _)| *id == web_id)
    {
        state.lx_card_press = None;
    }
    state.right_web.lx.chat.hover = None;
    state.right_web.lx.chat.jump_bottom_hover = false;
}

/// 把焦点交给右侧容器的指定面板；返回是否发生变化。
///
/// 右侧容器的两个面板各自是一个焦点目标：点 tab 之后焦点必须停在右栏，
/// 不能退回主区——否则会出现「切了 tab 主区高亮」的错位。
fn focus_right_tab(state: &mut AppState, tab: RightTab) -> bool {
    state.set_focus(match tab {
        RightTab::Prompt => FocusedContainer::Prompt,
        RightTab::Docs => FocusedContainer::Docs,
        RightTab::Todo => FocusedContainer::Todo,
        RightTab::Preview => FocusedContainer::Preview,
        RightTab::Web => FocusedContainer::Web,
        RightTab::Files => FocusedContainer::Files,
    })
}

/// 更新悬停的 tab；返回是否发生变化。
pub fn set_right_tab_hover(state: &mut AppState, hover: Option<RightTab>) -> bool {
    if state.right_tab_hover == hover {
        return false;
    }
    state.right_tab_hover = hover;
    true
}

/// prompt 面板当前是否可交互（面板可见且容器停在 Prompt）。
pub fn prompt_panel_active(state: &AppState) -> bool {
    state.right_tab == RightTab::Prompt && !state.prompt_collapsed
}

/// Docs 面板当前是否可交互（面板可见且容器停在 Docs）。
pub fn docs_panel_active(state: &AppState) -> bool {
    state.right_tab == RightTab::Docs && !state.prompt_collapsed
}

/// 右侧 Web 面板当前是否处于激活可见态。
pub fn web_panel_active(state: &AppState) -> bool {
    state.is_right_web_visible()
}

/// 右侧 Files 面板当前是否处于激活可见态。
pub fn files_panel_active(state: &AppState) -> bool {
    state.files_panel_visible()
}

#[cfg(test)]
mod tests;
