//! 鼠标命中测试、几何辅助与滚动条抓取计算。

use std::time::Instant;

use ratatui::layout::Rect;

use crate::app::state::{AppState, PaneView};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::tiling::{BoundaryHit, PaneId};
use crate::ui;
use crate::ui::right_panel::prompt::geometry::prompt_header_rect;

use super::super::session::{ensure_workspace_visible, reveal_active_tab};

/// 工作区（或历史列表）滚动条按下：thumb 开始拖拽，轨道点击跳转；返回是否命中。
pub(crate) fn handle_workspace_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    if update::workspace_history_mode(state) {
        let Some(bar) = ui::workspace_history_scrollbar(view, state) else {
            return false;
        };
        if !bar.track.contains((column, row).into()) {
            return false;
        }
        let rows = ui::workspace_history_visible_rows(view, state).unwrap_or(0);
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
            Some(grab) => state.workspace_history.scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
                update::set_workspace_history_scroll(state, offset, rows);
            }
        }
        return true;
    }
    let Some(bar) = ui::workspace_scrollbar(view, state) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    let rows = ui::workspace_list_rows(view, state).unwrap_or(0);
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.workspace_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_workspace_scroll(state, offset, rows);
        }
    }
    true
}

/// 侧栏区域左键按下分派：Agents 条目、工作区树/历史列表、顶边框 `[≡]`/`[+]` 按钮与侧栏聚焦。
pub(crate) fn handle_sidebar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
    dirty: &mut bool,
) -> bool {
    if let Some(index) = ui::agent_item_index_at(view, state, column, row) {
        if let Some(entry) = state.agent_entries().get(index).copied() {
            let now = Instant::now();
            let activated = update::activate_agent_item(state, entry.pane_id);
            let double = update::agent_item_double_click(state, entry.pane_id, now);
            let synced = double
                && update::sync_agent_target_with_prompt(
                    state,
                    state.active_workspace,
                    entry.tab_index,
                    entry.pane_id,
                    entry.kind,
                );
            if activated || synced {
                ensure_workspace_visible(state, view);
                reveal_active_tab(state, view);
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(index) = ui::workspace_group_toggle_at(view, state, column, row) {
        update::toggle_workspace_group(state, index);
        if let Some(rows) = ui::workspace_list_rows(view, state) {
            update::clamp_workspace_scroll(state, rows);
        }
        ensure_workspace_visible(state, view);
        *dirty = true;
        return true;
    }
    if let Some(index) = ui::workspace_item_at(view, state, column, row) {
        update::switch_workspace(state, index);
        if view.compact {
            update::back_to_compact_chat(state);
        } else {
            update::focus_panes(state);
            update::begin_workspace_drag(state, index);
        }
        ensure_workspace_visible(state, view);
        reveal_active_tab(state, view);
        *dirty = true;
        return true;
    }
    if let Some(target) = ui::workspace_unopened_at(view, state, column, row) {
        update::open_unopened_worktree(state, target);
        ensure_workspace_visible(state, view);
        reveal_active_tab(state, view);
        *dirty = true;
        return true;
    }
    if ui::workspace_mode_button(view).is_some_and(|area| area.contains((column, row).into())) {
        update::toggle_workspace_mode(state);
        *dirty = true;
        return true;
    }
    if ui::add_workspace_button(view).is_some_and(|area| area.contains((column, row).into())) {
        update::open_new_workspace_dialog(state);
        ensure_workspace_visible(state, view);
        reveal_active_tab(state, view);
        *dirty = true;
        return true;
    }
    if let Some(char_idx) = ui::workspace_history_search_char_at(view, state, column, row) {
        update::focus_sidebar(state);
        let clicks = crate::app::selection::next_click_count(
            &mut state.selection_click,
            column,
            row,
            Instant::now(),
        );
        state
            .workspace_history
            .search
            .begin_selection_with_clicks(char_idx, clicks);
        state.workspace_history.search_drag = true;
        *dirty = true;
        return true;
    }
    if let Some(vis_row) = ui::workspace_history_group_toggle_at(view, state, column, row) {
        update::focus_sidebar(state);
        update::toggle_workspace_history_group(state, vis_row);
        if let Some(rows) = ui::workspace_history_visible_rows(view, state) {
            state.workspace_history.clamp(rows);
        }
        *dirty = true;
        return true;
    }
    if let Some(vis_row) = ui::workspace_history_row_at(view, state, column, row) {
        update::focus_sidebar(state);
        let now = Instant::now();
        update::select_workspace_history_row(state, vis_row);
        update::begin_workspace_history_drag(state, vis_row);
        if update::workspace_history_row_double_click(state, vis_row, now)
            && update::open_workspace_history_row(state, vis_row)
        {
            ensure_workspace_visible(state, view);
            reveal_active_tab(state, view);
        }
        *dirty = true;
        return true;
    }
    if !state.sidebar_collapsed && view.left_panel.contains((column, row).into()) {
        if update::focus_sidebar(state) {
            *dirty = true;
        }
        return true;
    }
    false
}

/// prompt 滚动条按下：thumb 开始拖拽，轨道点击跳转；树视图滚动树、编辑视图滚动文本；
/// 不改变焦点与光标；返回是否命中。
pub(crate) fn handle_prompt_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = ui::right_panel::prompt::frame::prompt_scrollbar(view, state) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.prompt_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            if update::prompt_tree_mode(state) {
                let visible = update::prompt_tree_visible_rows(state);
                update::set_prompt_tree_scroll(state, offset, visible);
            } else if update::prompt_pages_mode(state) {
                let visible = update::prompt_tree_visible_rows(state);
                update::set_page_list_scroll(state, offset, visible);
            } else {
                update::set_prompt_scroll(state, offset);
            }
        }
    }
    true
}

/// 最近页面抽屉滚动条按下：thumb 开始拖拽，轨道点击跳转；返回是否命中。
pub(crate) fn handle_prompt_recent_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) =
        ui::right_panel::prompt::frame::prompt_recent_scrollbar(view.right_panel, state)
    else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.prompt_recent_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_prompt_recent_scroll(state, offset, bar.visible, bar.total);
        }
    }
    true
}

/// 底部固定 Todo 栏滚动条按下：thumb 开始拖拽，轨道点击跳转；返回是否命中。
pub(crate) fn handle_prompt_todo_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = ui::right_panel::prompt::frame::prompt_todo_scrollbar(view.right_panel, state)
    else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.prompt_todo_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_prompt_todo_scroll(state, offset, bar.visible, bar.total);
        }
    }
    true
}

/// Agents 滚动条按下：thumb 开始拖拽，轨道点击跳转；不改变焦点；返回是否命中。
pub(crate) fn handle_agent_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = ui::agent_scrollbar(view, state) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    let height = ui::agents_list_height(view, state).unwrap_or(0);
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.agent_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_agent_scroll_by_row(state, offset, height);
        }
    }
    true
}

/// 终端窗格滚动条按下：thumb 开始拖拽，轨道点击跳转；不改变焦点；返回是否命中。
pub(crate) fn handle_terminal_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = state
        .pane_anywhere(pane)
        .and_then(|target| ui::main_content::scrollbar(inner, target))
    else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.terminal_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_terminal_scroll(state, pane, offset);
        }
    }
    true
}

/// lx 输入框滚动条按下：thumb 开始拖拽，轨道点击跳转；不改变焦点；返回是否命中。
pub(crate) fn handle_lx_input_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = state
        .pane_anywhere(pane)
        .and_then(|target| ui::main_content::lx::input_scrollbar(inner, &target.lx))
    else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.lx_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_lx_scroll(state, pane, offset);
        }
    }
    true
}

/// lx 聊天历史滚动条按下：thumb 开始拖拽，轨道点击跳转；返回是否命中。
pub(crate) fn handle_lx_history_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
    cache: &mut ui::RenderCache,
) -> bool {
    let Some(bar) = state.pane_anywhere(pane).and_then(|target| {
        ui::main_content::lx::history_scrollbar(inner, &target.lx, cache.pane(pane))
    }) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.lx_history_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_lx_history_scroll(state, pane, offset, bar.total, bar.visible);
        }
    }
    true
}

/// Agents 详情滚动条按下：thumb 拖拽或轨道跳转；返回是否命中。
pub(crate) fn handle_task_agents_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
    cache: &mut ui::RenderCache,
) -> bool {
    let Some(bar) = state.pane_anywhere(pane).and_then(|target| {
        ui::main_content::lx::task_agents_scrollbar(inner, &target.lx, cache.pane(pane))
    }) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.task_agents_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_task_agents_scroll(state, pane, offset, bar.total, bar.visible);
        }
    }
    true
}

/// BTW 对话区滚动条按下：thumb 拖拽或轨道跳转；返回是否命中。
pub(crate) fn handle_task_btw_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
    cache: &mut ui::RenderCache,
) -> bool {
    let Some(bar) = state.pane_anywhere(pane).and_then(|target| {
        ui::main_content::lx::task_btw_scrollbar(inner, &target.lx, cache.pane(pane))
    }) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.task_btw_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_task_btw_scroll(state, pane, offset, bar.total, bar.visible);
        }
    }
    true
}

/// 后台任务面板 item 列表滚动条按下：thumb 拖拽或轨道跳转（含右侧 1 列边距容差）；返回是否命中。
pub(crate) fn handle_task_list_scrollbar_press(
    state: &mut AppState,
    pane: PaneId,
    inner: Rect,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = state
        .pane_anywhere(pane)
        .and_then(|target| ui::main_content::lx::task_list_scrollbar(inner, &target.lx))
    else {
        return false;
    };
    let in_track = (bar.track.y..bar.track.bottom()).contains(&row)
        && column >= bar.track.x
        && column < inner.right();
    if !in_track {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.task_list_scroll_drag = Some((pane, grab)),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_task_list_scroll(state, pane, offset);
        }
    }
    true
}

/// 提及面板命中：返回条目索引；面板未打开或未命中返回 None。
pub(crate) fn mention_item_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::mention_item_at(&state.prompt, area, column, row)
}

/// 提及面板顶边框 Tab 命中：返回 Tab 索引；面板未打开或未命中返回 None。
pub(crate) fn mention_tab_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::mention_tab_at(&state.prompt, area, column, row)
}

/// 提及面板布局；用于滚轮命中与视口滚动。
pub(crate) fn mention_panel_layout(
    state: &AppState,
    view: &ui::layout::ViewLayout,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::mention_layout(&state.prompt, area)
}

/// 粘贴面板布局；用于滚轮命中与视口滚动。
pub(crate) fn paste_panel_layout(
    state: &AppState,
    view: &ui::layout::ViewLayout,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::paste_layout(&state.prompt, area)
}

/// 字母快捷面板布局；用于滚轮命中与视口滚动。
pub(crate) fn refer_panel_layout(
    state: &AppState,
    view: &ui::layout::ViewLayout,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::refer_layout(&state.prompt, area)
}

/// 定位鼠标下的 lx 窗格及其内容区（仅 lx 视图，含右侧全局 `Web` 面板）；用于 `/` 面板命中/悬停/滚轮。
pub(crate) fn lx_pane_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, Rect)> {
    if let Some(rect) = right_web_rect(state, view) {
        let inner = crate::tiling::pane_inner_rect(rect);
        if inner.width > 0 && inner.height > 0 && inner.contains((column, row).into()) {
            return Some((state.right_web_id, inner));
        }
    }
    let (pane, inner) = pane_at(state, rects, column, row)?;
    state
        .pane_anywhere(pane)
        .filter(|target| target.view == crate::app::state::PaneView::Lx)
        .map(|_| (pane, inner))
}

/// lx 路径粘贴面板命中：返回 (窗格, 条目索引)；未命中返回 None。
pub(crate) fn lx_paste_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::paste_item_at(inner, &target.lx, column, row).map(|index| (pane, index))
}

/// lx `@` 提及面板命中：返回 (窗格, 条目索引)；未命中返回 None。
pub(crate) fn lx_mention_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::mention_item_at(inner, &target.lx, column, row).map(|index| (pane, index))
}

/// lx 快捷引用面板命中：返回 (窗格, 条目索引)；未命中返回 None。
pub(crate) fn lx_refer_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::refer_item_at(inner, &target.lx, column, row).map(|index| (pane, index))
}

/// lx `/` 命令面板命中：返回 (窗格, 条目索引)；未命中返回 None。
pub(crate) fn lx_slash_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::slash_item_at(inner, &target.lx, column, row).map(|index| (pane, index))
}

/// lx Markdown 块命令面板命中：返回 (窗格, 条目索引)；未命中返回 None。
pub(crate) fn lx_block_panel_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::block_panel_item_at(inner, &target.lx, column, row)
        .map(|index| (pane, index))
}

/// lx 沙箱审批命令面板命中：返回 (窗格, 选项索引)；未命中返回 None。
pub(crate) fn lx_approval_item_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<(PaneId, usize)> {
    let (pane, inner) = lx_pane_at(state, rects, view, column, row)?;
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::approval_item_at(inner, &target.lx, column, row)
        .map(|index| (pane, index))
}

/// lx `/` 命令面板布局；用于滚轮命中与视口滚动。
pub(crate) fn lx_slash_panel_layout(
    state: &AppState,
    pane: PaneId,
    inner: Rect,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let target = state.pane_anywhere(pane)?;
    ui::main_content::lx::slash_layout(inner, &target.lx)
}

/// 块命令面板命中：返回条目索引；面板未打开或未命中返回 None。
pub(crate) fn panel_item_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::panel_item_at(&state.prompt, area, column, row)
}

/// 块命令面板布局；用于滚轮命中与视口滚动。
pub(crate) fn block_panel_layout(
    state: &AppState,
    view: &ui::layout::ViewLayout,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::panel_layout(&state.prompt, area)
}

/// 斜杠命令面板顶部标签命中：返回标签索引（0 = Workspace，1 = Global）。
pub(crate) fn slash_tab_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::slash_tab_at(&state.prompt, area, column, row)
}

/// 斜杠命令面板命中：返回条目索引；面板未打开或未命中返回 None。
pub(crate) fn slash_item_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::slash_item_at(&state.prompt, area, column, row)
}

/// 斜杠命令面板布局；用于滚轮命中与视口滚动。
pub(crate) fn slash_panel_layout(
    state: &AppState,
    view: &ui::layout::ViewLayout,
) -> Option<ui::widgets::command_panel::PanelLayout> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::slash_layout(&state.prompt, area)
}

/// 坐标是否落在 Prompt 编辑区任意已打开的命令面板矩形内。
pub(crate) fn prompt_command_panel_contains(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    if !update::prompt_panel_active(state)
        || update::prompt_tree_mode(state)
        || update::prompt_pages_mode(state)
    {
        return false;
    }
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::command_panel_contains(&state.prompt, area, column, row)
}

/// 模板块操作按钮命中；未命中返回 None。
pub(crate) fn template_button_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<ui::right_panel::prompt::TemplateButtonHit> {
    if !update::prompt_panel_active(state)
        || update::prompt_tree_mode(state)
        || update::prompt_pages_mode(state)
    {
        return None;
    }
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::template_button_at(&state.prompt, area, column, row)
}

/// 执行模板块按钮动作：复制写剪贴板并在右侧面板弹出 Toast，其余就地变更（均单步可撤销）。
pub(crate) fn apply_template_button(
    state: &mut AppState,
    hit: ui::right_panel::prompt::TemplateButtonHit,
) {
    match hit.button {
        ui::right_panel::prompt::TemplateBlockButton::Copy => {
            if let Some(text) = update::copy_template_block(state, hit.line) {
                let anchor = Some(state.prompt.id());
                copy_with_toast(state, &text, anchor);
            }
        }
        ui::right_panel::prompt::TemplateBlockButton::Clean => {
            update::clear_selection(state);
            update::clean_template_block(state, hit.line);
        }
        ui::right_panel::prompt::TemplateBlockButton::Delete => {
            update::clear_selection(state);
            update::delete_template_block(state, hit.line);
        }
    }
}

/// 补充块操作按钮命中；未命中返回 None。
pub(crate) fn block_button_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<ui::right_panel::prompt::BlockButtonHit> {
    if !update::prompt_panel_active(state)
        || update::prompt_tree_mode(state)
        || update::prompt_pages_mode(state)
    {
        return None;
    }
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::block_button_at(&state.prompt, area, column, row)
}

/// 执行补充块按钮动作（单步可撤销）。
pub(crate) fn apply_block_button(
    state: &mut AppState,
    hit: ui::right_panel::prompt::BlockButtonHit,
) {
    use crate::app::markdown::BlockKind;
    use ui::right_panel::prompt::BlockButton;
    match (hit.kind, hit.button) {
        (BlockKind::Supple, BlockButton::Copy) => {
            if let Some(text) = update::copy_supple_block(state, hit.line) {
                let anchor = Some(state.prompt.id());
                copy_with_toast(state, &text, anchor);
            }
        }
        (BlockKind::Supple, BlockButton::Clean) => {
            update::clear_selection(state);
            update::clean_supple_block(state, hit.line);
        }
        (BlockKind::Supple, BlockButton::Delete) => {
            update::clear_selection(state);
            update::delete_supple_block(state, hit.line);
        }
        _ => {}
    }
}

/// 汇总当前可见的 `Lx` 窗格矩形列表（工作区窗格 + 可见时的右侧全局 `Web` 面板）。
pub(crate) fn lx_rects(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
) -> Vec<(PaneId, Rect)> {
    let mut out = rects.to_vec();
    if let Some(rect) = right_web_rect(state, view) {
        out.push((state.right_web_id, rect));
    }
    out
}

/// 命中某个 lx 窗格的 toast 盒：返回（窗格，盒矩形）。
///
/// 每个 lx 窗格至多一条 toast；命中区与绘制共用 `ui::main_content::lx::toast_rect`。
pub(crate) fn lx_toast_at(
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<(PaneId, Rect)> {
    lx_rects(state, rects, view)
        .into_iter()
        .find_map(|(pane, rect)| {
            let target = state.pane_anywhere(pane)?;
            if target.view != PaneView::Lx || target.lx.toast.is_none() {
                return None;
            }
            let area = state.pane_inner(rect);
            let toast = ui::main_content::lx::toast_rect(area, &target.lx)?;
            toast
                .contains((column, row).into())
                .then_some((pane, toast))
        })
}

/// 点击落在**指针所在 lx 窗格**的 toast 盒之外时关闭那条提示；返回是否关闭。
///
/// 与全局 toast 同一套「点外部关闭」语义，但作用域收在本窗格：在别的窗格里点击
/// 不会顺手清掉这一页正在显示的反馈（全局槽只有一个，所以那边不存在这个歧义）。
/// 不吞掉点击——调用方关闭后继续按原逻辑处理。
pub(crate) fn dismiss_lx_toast_outside(
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    state: &mut AppState,
    column: u16,
    row: u16,
) -> bool {
    let Some((pane, rect)) = lx_pane_at(state, rects, view, column, row) else {
        return false;
    };
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || target.lx.toast.is_none() {
        return false;
    }
    let inside = ui::main_content::lx::toast_rect(rect, &target.lx)
        .is_some_and(|toast| toast.contains((column, row).into()));
    if inside {
        return false;
    }
    crate::app::update::dismiss_lx_toast(state, pane)
}

/// 写系统剪贴板并按 `anchor` 在目标容器（或全局屏幕顶部居中）弹出成功/失败 toast。
pub(crate) fn copy_with_toast(state: &mut AppState, text: &str, anchor: Option<PaneId>) {
    let now = Instant::now();
    let (kind, message) = if crate::platform::write_clipboard(text) {
        (ToastKind::Default, ui::text::toast_copied(text))
    } else {
        tracing::warn!("clipboard write failed");
        (ToastKind::Danger, ui::text::TOAST_COPY_FAILED.to_string())
    };
    update::show_toast_at(
        state,
        anchor,
        Toast::new(kind, message, anchor, now).with_title(ui::text::TOAST_CLIPBOARD_TITLE),
    );
}

/// 应用 `lx` 聊天区命中动作（置顶用户消息跳回 / 置顶大折叠收起锚定 / 回到底部 / 代码块复制按钮）。
pub(crate) fn apply_lx_chat_hit(
    state: &mut AppState,
    pane: PaneId,
    _inner: Rect,
    hit: ui::main_content::lx::LxChatHit,
    _cache: &mut ui::RenderCache,
) {
    match hit {
        ui::main_content::lx::LxChatHit::PromptHeader {
            surface,
            target_row,
        }
        | ui::main_content::lx::LxChatHit::CodeBlockHeader {
            surface,
            target_row,
        } => {
            update::jump_sticky_prompt(state, pane, surface, target_row);
        }
        ui::main_content::lx::LxChatHit::SummaryHeader {
            surface,
            message_id,
            anchor_call_id,
            header_start,
        } => {
            update::collapse_sticky_summary(
                state,
                pane,
                surface,
                &message_id,
                &anchor_call_id,
                header_start,
            );
        }
        ui::main_content::lx::LxChatHit::StickyBlocked => {}
        ui::main_content::lx::LxChatHit::JumpBottom => {
            update::jump_lx_history_bottom(state, pane);
            update::clear_lx_selection(state);
        }
        ui::main_content::lx::LxChatHit::CopyCode(code) => {
            if !code.is_empty() {
                copy_with_toast(state, &code, Some(pane));
            }
        }
    }
}

/// 坐标是否落在 prompt 工具栏/分割线表头行（用于吞掉空白点击）。
pub(crate) fn prompt_header_at(panel: Rect, column: u16, row: u16) -> bool {
    prompt_header_rect(panel).is_some_and(|header| header.contains((column, row).into()))
}

/// 窗格交互内容区：prompt 用文本区（顶部表头下移），其余窗格用整块内容区。
///
/// prompt 面板不可交互（容器停在 Todo）时返回零矩形：内容区不存在，
/// 任何按内容区坐标换算的路径都得到空区域而不是一次看不见的光标定位。
pub(crate) fn pane_content_inner(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    pane: PaneId,
    inner: Rect,
) -> Rect {
    if pane == state.prompt.id() {
        if !update::prompt_panel_active(state) {
            return Rect::ZERO;
        }
        crate::ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state)
    } else {
        inner
    }
}

/// 命中窗格内容区：返回窗格标识与其内容区矩形。
pub(crate) fn pane_at(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    column: u16,
    row: u16,
) -> Option<(PaneId, Rect)> {
    rects.iter().find_map(|(id, rect)| {
        let inner = state.pane_inner(*rect);
        if inner.width > 0 && inner.height > 0 && inner.contains((column, row).into()) {
            Some((*id, inner))
        } else {
            None
        }
    })
}

/// 边界命中是否属于 prompt 面板：prompt 在右时为 `second`、换到左侧时为 `first`。
pub(crate) fn prompt_boundary_hit(state: &AppState, hit: BoundaryHit) -> bool {
    hit.first == state.prompt.id() || hit.second == state.prompt.id()
}

/// 主区窗格边框可拖：两侧均为活动标签窗格且都未折叠；prompt 右栏边界归 prompt 拖拽。
pub(crate) fn pane_boundary_draggable(state: &AppState, hit: BoundaryHit) -> bool {
    let tab = state.active_tab();
    tab.pane(hit.first).is_some()
        && tab.pane(hit.second).is_some()
        && Some(hit.first) != tab.layout.collapsed()
        && Some(hit.second) != tab.layout.collapsed()
}

/// 右侧 `Web` Tab 当前可见时返回其外框矩形；不可见返回 None。
pub(crate) fn right_web_rect(state: &AppState, view: &ui::layout::ViewLayout) -> Option<Rect> {
    if state.standalone_lx || state.right_tab != crate::app::state::RightTab::Web {
        return None;
    }
    if state.prompt_collapsed && !view.compact {
        return None;
    }
    (view.right_panel.width > 2 && view.right_panel.height > 2).then_some(view.right_panel)
}

/// 按 `PaneId` 查 `Lx` 窗格的外框矩形（兼容工作区窗格与全局右侧 `Web`）。
pub(crate) fn lx_pane_rect(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    pane: PaneId,
) -> Option<Rect> {
    if state.is_right_web_pane(pane) {
        return right_web_rect(state, view);
    }
    rects
        .iter()
        .find(|(id, _)| *id == pane)
        .map(|(_, rect)| *rect)
}

/// Todo 滚动条按下：thumb 开始拖拽，轨道点击跳转；不改变焦点与高亮；返回是否命中。
pub(crate) fn handle_todo_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
        let Some(bar) = ui::right_panel::todo::scope_list::scrollbar(view.right_panel, state)
        else {
            return false;
        };
        if !bar.track.contains((column, row).into()) {
            return false;
        }
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
            Some(grab) => state.todo.scope_list.scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
                update::set_todo_scope_scroll(state, offset, bar.visible);
            }
        }
        return true;
    }
    let Some(bar) = ui::right_panel::todo::scrollbar(view.right_panel, state) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.todo_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_todo_scroll(state, offset);
        }
    }
    true
}
