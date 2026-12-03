//! 容器焦点：哪一侧持有键盘焦点由 [`FocusedContainer`] 单一真源决定。
//!
//! 这里只做"把焦点挪到某容器"的收尾动作（提交编辑、清瞬时面板/选区）；
//! 谁该高亮、谁该拿硬件光标全部由 `state.focus()` 派生，不在这里另存状态。

use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::tiling::PaneId;

use super::selection::clear_selection;
use super::todo::commit_todo_edit;

/// 聚焦侧栏：键盘此后不写进任何输入框（侧栏没有键盘交互，路由层把它们全部吞掉）。
///
/// 与 [`focus_pane`] 同一套收尾：提交 todo 编辑、清选区与 prompt 瞬态面板。
pub fn focus_sidebar(state: &mut AppState) -> bool {
    commit_todo_edit(state);
    state.todo_drag = None;
    state.docs_drag = None;
    clear_selection(state);
    state.prompt.clear_panel();
    state.docs.clear_panel();
    state.set_focus(FocusedContainer::Sidebar)
}

/// 把焦点交回主区，并先提交进行中的 todo 编辑。
///
/// 这是「离开 Todo」的唯一收口：切标签、开新标签、切工作区、分屏、打开 worktree
/// 等所有把焦点交给主区的路径都必须走这里。逐处手写 `set_focus(Panes)` 漏一处，
/// 就会留下一个悬空的编辑现场（草稿既没提交也没取消，后续行为取决于中间做过什么）。
pub fn focus_panes(state: &mut AppState) -> bool {
    commit_todo_edit(state);
    state.todo_drag = None;
    state.docs_drag = None;
    state.prompt.clear_panel();
    state.set_focus(FocusedContainer::Panes)
}

/// 点击终端窗格：焦点回到窗格，prompt 失焦并关闭块命令面板。
pub fn focus_pane(state: &mut AppState, id: PaneId) {
    focus_panes(state);
    state.prompt.clear_panel();
    state.docs.clear_panel();
    if state.active_tab_mut().layout.focus_pane(id) {
        super::workspace::mark_pane_layout_dirty(state, id);
        super::editor::sync_mention_root(state);
    }
}

/// 聚焦右侧 `Web` 面板（要求非独立窗口且当前停在 `Web` Tab）。
pub fn focus_right_web(state: &mut AppState) -> bool {
    if state.standalone_lx || state.right_tab != RightTab::Web {
        return false;
    }
    commit_todo_edit(state);
    state.todo_drag = None;
    state.docs_drag = None;
    state.prompt.clear_panel();
    state.docs.clear_panel();
    state.set_focus(FocusedContainer::Web)
}

/// 聚焦任意 `Lx` 窗格：右侧全局 Web 面板切到 `FocusedContainer::Web`，其余切回工作区窗格。
pub fn focus_lx_pane(state: &mut AppState, id: PaneId) {
    if state.is_right_web_pane(id) {
        focus_right_web(state);
    } else {
        focus_pane(state, id);
    }
}
