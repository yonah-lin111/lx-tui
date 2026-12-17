//! 鼠标拖拽与左键释放处理：滚动条/分割线/排序拖拽、选区延伸与选区复制。

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::MouseEvent;
use ratatui::layout::Direction;

use crate::app::overlay::Overlay;
use crate::app::state::{AppState, DragScrollSurface, WorkspaceMode};
use crate::app::update;
use crate::config::Config;
use crate::event::remote::PaneSession;
use crate::tiling::PaneId;
use crate::ui;
use crate::ui::right_panel::prompt::geometry::prompt_content_rect;

use super::super::session::Geometry;
use super::hit::{pane_at, pane_content_inner};

mod overlay;
use super::wheel::forward_pane_mouse_event;
use overlay::{finish_overlay_scroll_drag, handle_overlay_scroll_drag};

/// 鼠标拖拽事件处理。
pub(crate) fn handle_mouse_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    geometry: &Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    let Geometry { rects, view, .. } = geometry;
    if state.overlay_input_drag
        && let Some(area) = super::super::overlay::overlay_input_rect(state, geometry.screen)
        && let Some(input) = state.overlay.as_mut().and_then(Overlay::input_mut)
    {
        let text_x = area.x.saturating_add(2);
        let text_w = area.width.saturating_sub(2);
        let rel_col = mouse.column.saturating_sub(text_x);
        let char_idx = ui::widgets::input::char_index_at_col(
            input.text(),
            input.cursor(),
            usize::from(text_w),
            rel_col,
        );
        input.drag_selection(char_idx);
        *dirty = true;
        return;
    }
    if let Some(unit) = state
        .prompt_todo_selection
        .as_ref()
        .filter(|selection| selection.is_dragging())
        .map(crate::app::prompt::TodoBarSelection::unit)
    {
        if state.overlay.is_some() || update::active_prompt_todo_selection(state).is_none() {
            state.prompt_todo_selection = None;
            clear_prompt_todo_autoscroll(state);
            *dirty = true;
            if state.overlay.is_none() {
                return;
            }
        } else {
            // Prompt 底部 Todo 栏正文拖选：按当前选区粒度更新终点并登记边缘自动滚动。
            match ui::right_panel::prompt::frame::prompt_todo_unit_range_clamped(
                view.right_panel,
                state,
                mouse.column,
                mouse.row,
                unit,
            ) {
                Some((start, end)) => {
                    if let Some(selection) = state.prompt_todo_selection.as_mut() {
                        selection.drag_range(start, end);
                    }
                    super::autoscroll::arm_drag(
                        state,
                        DragScrollSurface::PromptTodoSelection,
                        view,
                        (mouse.column, mouse.row),
                        Instant::now(),
                    );
                }
                None => {
                    state.prompt_todo_selection = None;
                    clear_prompt_todo_autoscroll(state);
                }
            }
            *dirty = true;
            return;
        }
    }
    if state.prompt_search_drag {
        let tree_mode = update::prompt_tree_mode(state);
        if !tree_mode && !update::prompt_pages_mode(state) {
            // 模式已切换（搜索框不再可见）：丢弃失联的拖拽，避免污染隐藏输入框。
            state.prompt_search_drag = false;
            return;
        }
        let area = prompt_content_rect(view.right_panel);
        let workspace = state.prompt_workspace();
        if let Some(ws) = state.workspaces.get_mut(workspace) {
            let input = if tree_mode {
                &mut ws.prompt_panel.search
            } else {
                &mut ws.prompt_panel.pages_view.search
            };
            let char_idx = ui::right_panel::prompt::tree::input_char_at(
                area,
                input.text(),
                input.cursor(),
                mouse.column,
            )
            .unwrap_or(0);
            input.drag_selection(char_idx);
            *dirty = true;
        }
        return;
    }
    if state.workspace_history.search_drag {
        if !update::workspace_history_mode(state) {
            state.workspace_history.search_drag = false;
            return;
        }
        if let Some(sections) =
            ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed)
        {
            let input = &mut state.workspace_history.search;
            let char_idx = ui::right_panel::prompt::tree::input_char_at(
                sections.workspaces,
                input.text(),
                input.cursor(),
                mouse.column,
            )
            .unwrap_or(0);
            input.drag_selection(char_idx);
            *dirty = true;
        }
        return;
    }
    if let Some(grab) = state.workspace_history.scroll_drag {
        if let Some(bar) = ui::workspace_history_scrollbar(view, state)
            && let Some(rows) = ui::workspace_history_visible_rows(view, state)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_workspace_history_scroll(state, offset, rows) {
                *dirty = true;
            }
        }
        return;
    }
    if handle_overlay_scroll_drag(mouse, state, geometry, dirty) {
        return;
    }
    if let Some(grab) = state.task_scroll_drag {
        let lx_rects = super::hit::lx_rects(state, rects, view);
        if super::autoscroll::drag_task_output_scrollbar(state, &lx_rects, mouse.row, grab, cache) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.task_agents_scroll_drag {
        // Agents 详情滚动条：与主历史滚动条同一套 thumb 几何。
        let bar = super::hit::lx_pane_rect(state, rects, view, pane).and_then(|rect| {
            let inner = state.pane_inner(rect);
            state.pane_anywhere(pane).and_then(|target| {
                ui::main_content::lx::task_agents_scrollbar(inner, &target.lx, cache.pane(pane))
            })
        });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_task_agents_scroll(state, pane, offset, bar.total, bar.visible) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.task_btw_scroll_drag {
        // BTW 对话区滚动条：与主历史滚动条同一套 thumb 几何。
        let bar = super::hit::lx_pane_rect(state, rects, view, pane).and_then(|rect| {
            let inner = state.pane_inner(rect);
            state.pane_anywhere(pane).and_then(|target| {
                ui::main_content::lx::task_btw_scrollbar(inner, &target.lx, cache.pane(pane))
            })
        });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_task_btw_scroll(state, pane, offset, bar.total, bar.visible) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.task_list_scroll_drag {
        // 后台任务 item 列表滚动条：按拖拽行换算目标偏移（与轨道点击同一套几何）。
        let bar = super::hit::lx_pane_rect(state, rects, view, pane).and_then(|rect| {
            let inner = state.pane_inner(rect);
            state
                .pane_anywhere(pane)
                .and_then(|target| ui::main_content::lx::task_list_scrollbar(inner, &target.lx))
        });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_task_list_scroll(state, pane, offset) {
            *dirty = true;
        }
        return;
    }
    if let Some(grab) = state.prompt_recent_scroll_drag {
        let Some(bar) =
            ui::right_panel::prompt::frame::prompt_recent_scrollbar(view.right_panel, state)
        else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_prompt_recent_scroll(state, offset, bar.visible, bar.total) {
            *dirty = true;
        }
        return;
    }
    if state.overlay.is_none()
        && let Some(grab) = state.prompt_todo_scroll_drag
    {
        let Some(bar) =
            ui::right_panel::prompt::frame::prompt_todo_scrollbar(view.right_panel, state)
        else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_prompt_todo_scroll(state, offset, bar.visible, bar.total) {
            *dirty = true;
        }
        return;
    }
    if super::files::handle_files_drag(mouse, state, view.right_panel, dirty) {
        return;
    }
    if super::docs::handle_docs_scroll_drag(mouse, state, view, dirty)
        || super::docs::handle_docs_tree_drag(mouse, state, view, dirty)
        || super::docs::handle_docs_search_drag(mouse, state, view, dirty)
    {
        return;
    }
    if let Some(grab) = state.prompt_scroll_drag {
        let Some(bar) = ui::right_panel::prompt::frame::prompt_scrollbar(view, state) else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::prompt_tree_mode(state) {
            let visible = update::prompt_tree_visible_rows(state);
            if update::set_prompt_tree_scroll(state, offset, visible) {
                *dirty = true;
            }
        } else if update::prompt_pages_mode(state) {
            let visible = update::prompt_tree_visible_rows(state);
            if update::set_page_list_scroll(state, offset, visible) {
                *dirty = true;
            }
        } else if update::set_prompt_scroll(state, offset) {
            *dirty = true;
        }
        return;
    }
    if let Some(grab) = state.todo.scope_list.scroll_drag {
        if state.overlay.is_some()
            || (!view.compact && state.prompt_collapsed)
            || state.right_tab != crate::app::state::RightTab::Todo
            || state.todo.view_mode() != crate::app::state::todo::TodoViewMode::ScopeList
        {
            state.todo.scope_list.scroll_drag = None;
            return;
        }
        let Some(bar) = ui::right_panel::todo::scope_list::scrollbar(view.right_panel, state)
        else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_todo_scope_scroll(state, offset, bar.visible) {
            *dirty = true;
        }
        return;
    }
    if let Some(grab) = state.todo_scroll_drag {
        let Some(bar) = ui::right_panel::todo::scrollbar(view.right_panel, state) else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_todo_scroll(state, offset) {
            *dirty = true;
        }
        return;
    }
    if let Some(grab) = state.agent_scroll_drag {
        let Some(bar) = ui::agent_scrollbar(view, state) else {
            return;
        };
        let height = ui::agents_list_height(view, state).unwrap_or(0);
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_agent_scroll_by_row(state, offset, height) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.terminal_scroll_drag {
        let bar = rects
            .iter()
            .find(|(id, _)| *id == pane)
            .and_then(|(_, rect)| {
                let inner = state.pane_inner(*rect);
                state
                    .pane_anywhere(pane)
                    .and_then(|target| ui::main_content::scrollbar(inner, target))
            });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_terminal_scroll(state, pane, offset) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.lx_scroll_drag {
        let bar = super::hit::lx_pane_rect(state, rects, view, pane).and_then(|rect| {
            let inner = state.pane_inner(rect);
            state
                .pane_anywhere(pane)
                .and_then(|target| ui::main_content::lx::input_scrollbar(inner, &target.lx))
        });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_lx_scroll(state, pane, offset) {
            *dirty = true;
        }
        return;
    }
    if let Some((pane, grab)) = state.lx_history_scroll_drag {
        let bar = super::hit::lx_pane_rect(state, rects, view, pane).and_then(|rect| {
            let inner = state.pane_inner(rect);
            state.pane_anywhere(pane).and_then(|target| {
                ui::main_content::lx::history_scrollbar(inner, &target.lx, cache.pane(pane))
            })
        });
        let Some(bar) = bar else {
            return;
        };
        let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
        if update::set_lx_history_scroll(state, pane, offset, bar.total, bar.visible) {
            *dirty = true;
        }
        return;
    }
    if let Some(hit) = state.resizing_pane {
        let pos = match hit.direction {
            Direction::Horizontal => mouse.column,
            Direction::Vertical => mouse.row,
        };
        if update::drag_pane_boundary(
            state,
            hit,
            view.main_content,
            pos,
            config.min_pane_width,
            config.min_pane_height,
        ) {
            *dirty = true;
        }
        return;
    }
    if !view.compact && state.resizing_sidebar {
        let width = ui::layout::sidebar_width_at(view, config, mouse.column);
        update::drag_sidebar(state, width);
        *dirty = true;
        return;
    }
    if !view.compact && state.resizing_prompt {
        let width = ui::layout::prompt_width_at(view, mouse.column, config.min_pane_width);
        update::drag_prompt(state, width);
        *dirty = true;
        return;
    }
    if state.workspace_drag.is_some() {
        if state.overlay.is_some()
            || view.left_panel.width <= crate::tiling::COLLAPSED_STRIP
            || state.workspace_history.mode != WorkspaceMode::Active
        {
            update::end_workspace_drag(state);
            *dirty = true;
            return;
        }
        if let Some(target) = ui::workspace_drop_index(view, state, mouse.row)
            && update::drag_workspace_to(state, target)
        {
            *dirty = true;
        }
        super::autoscroll::arm_drag(
            state,
            DragScrollSurface::WorkspaceActive,
            view,
            (mouse.column, mouse.row),
            Instant::now(),
        );
        return;
    }
    if state.workspace_history.drag.is_some() {
        if state.overlay.is_some()
            || view.left_panel.width <= crate::tiling::COLLAPSED_STRIP
            || state.workspace_history.mode != WorkspaceMode::History
        {
            update::end_workspace_history_drag(state);
            *dirty = true;
            return;
        }
        if let Some(target) = ui::workspace_history_drop_index(view, state, mouse.row)
            && update::drag_workspace_history_to(state, target)
        {
            *dirty = true;
        }
        super::autoscroll::arm_drag(
            state,
            DragScrollSurface::WorkspaceHistory,
            view,
            (mouse.column, mouse.row),
            Instant::now(),
        );
        return;
    }
    // prompt 列表拖拽：必须在窗格转发之前 return，否则拖动会被当成终端选区/输入。
    if state.prompt_drag.is_some() {
        if state.overlay.is_some()
            || view.right_panel.width <= crate::tiling::COLLAPSED_STRIP
            || !update::prompt_panel_active(state)
            || !update::prompt_tree_mode(state)
        {
            state.prompt_drag = None;
            state.drag_autoscroll = None;
            *dirty = true;
            return;
        }
        let hit = super::autoscroll::prompt_drag_hit(view, state, mouse.column, mouse.row);
        if update::drag_prompt_to(state, hit) {
            *dirty = true;
        }
        super::autoscroll::arm_drag(
            state,
            DragScrollSurface::PromptTree,
            view,
            (mouse.column, mouse.row),
            Instant::now(),
        );
        return;
    }
    if state.todo_drag.is_some() {
        if state.overlay.is_some()
            || view.right_panel.width <= crate::tiling::COLLAPSED_STRIP
            || (!view.compact && state.prompt_collapsed)
            || state.right_tab != crate::app::state::RightTab::Todo
        {
            state.todo_drag = None;
            state.drag_autoscroll = None;
            *dirty = true;
            return;
        }
        let hit = super::autoscroll::todo_drag_hit(view, state, mouse.column, mouse.row);
        if update::drag_todo_to(state, hit) {
            *dirty = true;
        }
        super::autoscroll::arm_drag(
            state,
            DragScrollSurface::Todo,
            view,
            (mouse.column, mouse.row),
            Instant::now(),
        );
        return;
    }
    // 没有本地选区时，鼠标上报模式的应用自己处理拖拽（对齐 herdr）。
    if state.terminal_selection.is_none()
        && state.selection.is_none()
        && state
            .lx_selection
            .is_none_or(|selection| !selection.is_dragging())
        && state
            .preview_selection
            .is_none_or(|selection| !selection.is_dragging())
        && state.lx_input_drag.is_none()
        && !state.todo_input_drag
        && state.ask_input_drag.is_none()
        && !state.docs.is_preview_dragging()
        && !state.prompt.is_preview_dragging()
        && let Some((pane, inner)) = pane_at(state, rects, mouse.column, mouse.row)
        && forward_pane_mouse_event(state, sessions, pane, inner, mouse)
    {
        *dirty = true;
        return;
    }
    if state.todo_input_drag {
        if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
            if state.overlay.is_some()
                || (!view.compact && state.prompt_collapsed)
                || state.right_tab != crate::app::state::RightTab::Todo
            {
                state.todo_input_drag = false;
                return;
            }
            if let Some(char_idx) = ui::right_panel::todo::scope_list::search_drag_char_at(
                view.right_panel,
                state,
                mouse.column,
            ) {
                state.todo.scope_list.search.drag_selection(char_idx);
                *dirty = true;
            }
            return;
        }
        if let Some(char_idx) = ui::right_panel::todo::edit_input_drag_char_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) && let Some(input) = state.todo.edit_input_mut()
        {
            input.drag_selection(char_idx);
            state.todo.sync_type_panel();
            *dirty = true;
        }
        return;
    }
    if let Some(pane) = state.ask_input_drag {
        let Some(rect) = super::hit::lx_pane_rect(state, rects, view, pane) else {
            return;
        };
        let inner = state.pane_inner(rect);
        if let Some(target) = state.pane_anywhere(pane)
            && let Some((visual_row, col)) = ui::main_content::lx::ask_editor_drag_cell_at(
                inner,
                &target.lx,
                mouse.column,
                mouse.row,
            )
            && let Some(target_mut) = state.pane_mut_anywhere(pane)
            && let Some(ask_mut) = target_mut.lx.ask.as_mut()
            && let Some(editor) = ask_mut.editor_mut()
        {
            editor.drag_text_selection(visual_row, col);
            *dirty = true;
        }
        return;
    }
    // lx 输入框文本拖拽：焦点跟到鼠标所在单元格（超出则钳到输入内容区）。
    if let Some(pane) = state.lx_input_drag {
        let Some(rect) = super::hit::lx_pane_rect(state, rects, view, pane) else {
            return;
        };
        let inner = state.pane_inner(rect);
        if let Some(geom) = state
            .pane_anywhere(pane)
            .and_then(|target| ui::main_content::lx::input_geom(inner, &target.lx))
        {
            let (visual_row, col) = geom.cell(mouse.column, mouse.row);
            update::drag_lx_input_selection(state, pane, visual_row, col);
            *dirty = true;
        }
        return;
    }
    // Preview 内容区文本选区拖拽：按当前选区粒度扩展选区，一旦拖出非空范围则取消待定单击勾选。
    if let Some(selection) = state.preview_selection
        && selection.is_dragging()
    {
        if state.overlay.is_some()
            || (!view.compact && state.prompt_collapsed)
            || state.right_tab != crate::app::state::RightTab::Preview
        {
            state.preview_selection = None;
            state.preview_press_hit = None;
            return;
        }
        if let Some(cell) = ui::right_panel::preview::content_cell_clamped(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            let (start, end) = ui::right_panel::preview::unit_cell_range(
                view.right_panel,
                state,
                cell,
                selection.unit(),
            );
            if let Some(sel) = state.preview_selection.as_mut() {
                sel.drag_range(start, end);
                if sel.range().is_some() {
                    state.preview_press_hit = None;
                }
            }
            *dirty = true;
        }
        return;
    }
    // lx 主内容区选区拖拽：按当前选区粒度更新终点到鼠标所在的内容行与正文列坐标；
    // 指针进入上下检测区时登记自动滚动，滚动后按新视口继续延伸选区。
    if let Some(selection) = state.lx_selection
        && selection.is_dragging()
    {
        let pane = selection.pane();
        let unit = selection.unit();
        let Some(rect) = super::hit::lx_pane_rect(state, rects, view, pane) else {
            return;
        };
        let inner = state.pane_inner(rect);
        let Some(target) = state.pane_anywhere(pane) else {
            return;
        };
        let Some(geom) = ui::main_content::lx::content_geom(inner, &target.lx, cache.pane(pane))
        else {
            return;
        };
        let cell = geom.cell(mouse.column, mouse.row);
        let (start, end) =
            ui::main_content::lx::unit_cell_range(inner, &target.lx, cell, unit, cache.pane(pane));
        update::drag_lx_selection_range(state, pane, start, end);
        super::autoscroll::arm_lx_selection(
            state,
            pane,
            geometry,
            cache,
            (mouse.column, mouse.row),
            Instant::now(),
        );
        *dirty = true;
        return;
    }
    if super::docs::handle_docs_selection_drag(mouse, state, view, dirty) {
        return;
    }
    if state.prompt.is_preview_dragging() {
        let pane = state.prompt.id();
        if let Some((_, rect)) = rects.iter().find(|(id, _)| *id == pane) {
            let inner = pane_content_inner(state, view, pane, state.pane_inner(*rect));
            if inner.width > 0 && inner.height > 0 {
                let row = mouse.row.clamp(inner.y, inner.bottom() - 1) - inner.y;
                let col = mouse.column.clamp(inner.x, inner.right() - 1) - inner.x;
                state.prompt.drag_preview_selection(row, col);
                *dirty = true;
            }
        }
        return;
    }
    // 终端拖拽选区：把终点更新到鼠标位置的内容；prompt 选区同时移动编辑器光标。
    let pane = if let Some(pane) = state.terminal_selection {
        pane
    } else if let Some(selection) = state.selection {
        selection.pane()
    } else {
        return;
    };
    let Some((_, rect)) = rects.iter().find(|(id, _)| *id == pane) else {
        return;
    };
    let inner = pane_content_inner(state, view, pane, state.pane_inner(*rect));
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let row = mouse.row.clamp(inner.y, inner.bottom() - 1) - inner.y;
    let col = mouse.column.clamp(inner.x, inner.right() - 1) - inner.x;
    if state.terminal_selection == Some(pane) {
        update::drag_terminal_selection(state, pane, row, col);
    } else {
        update::drag_selection(state, pane, row, col);
    }
    if pane == state.prompt.id()
        && update::prompt_panel_active(state)
        && !state.prompt.row_in_padding(row)
        && state
            .selection
            .is_none_or(|sel| sel.unit() == crate::app::selection::SelectionUnit::Character)
    {
        update::place_prompt_cursor(state, row, col);
    }
    update::arm_selection_autoscroll(
        state,
        pane,
        inner,
        (mouse.column, mouse.row),
        Instant::now(),
    );
    *dirty = true;
}

/// 鼠标左键释放事件处理。
pub(crate) fn handle_mouse_up_left(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    geometry: &Geometry,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    let Geometry { rects, view, .. } = geometry;
    // 卡片正文的「按下可能是一次点击」标记只服务本次释放：任何提前返回的路径
    // （滚动条拖拽、浮层、其它窗格）都必须丢弃它，绝不能让它在下一次松开时误折叠。
    let card_press = state.lx_card_press.take();
    let preview_press_hit = state.preview_press_hit.take();
    if state.referenced_search_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    if state.referenced_menu_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    // Prompt 底部 Todo 栏正文拖选松开：结束拖动；非空选区保留高亮供 Ctrl/Cmd+C 复制
    // （不在松开时自动复制），单击或空选区直接清除。
    if state
        .prompt_todo_selection
        .as_ref()
        .is_some_and(crate::app::prompt::TodoBarSelection::is_dragging)
    {
        clear_prompt_todo_autoscroll(state);
        if state.overlay.is_some() {
            state.prompt_todo_selection = None;
            *dirty = true;
        } else {
            if let Some(selection) = state.prompt_todo_selection.as_mut() {
                selection.finish();
            }
            if ui::right_panel::prompt::frame::prompt_todo_copy_text(view.right_panel, state)
                .is_none()
            {
                state.prompt_todo_selection = None;
            }
            *dirty = true;
            return;
        }
    }
    if state.connect_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    if state.new_agent_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    if state.bind_session_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    if state.bind_worktree_scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    // 失效工作区确认弹窗的滚动条拖拽：必须在 `overlay.is_some()` 早退之前收尾，
    // 否则 thumb 释放后拖拽标记会永久残留。
    if let Some(Overlay::ConfirmClose(confirm)) = state.overlay.as_mut()
        && confirm.scroll_drag.take().is_some()
    {
        state.overlay_input_drag = false;
        *dirty = true;
        return;
    }
    if finish_overlay_scroll_drag(state, dirty) {
        return;
    }
    if state.files_panel.scroll_drag.take().is_some() {
        *dirty = true;
        return;
    }
    if state.files_panel.search_drag {
        state.files_panel.search_drag = false;
        if !state.files_panel.filter.has_selection() {
            state.files_panel.filter.clear_selection();
        }
        *dirty = true;
        return;
    }
    if super::docs::handle_docs_mouse_up(mouse, state, view, dirty) {
        return;
    }
    // prompt 列表拖拽：必须在任何更早的早退之前收尾，保证一次 Down 必被一次 Up 清理；
    // 未跨行时这里走点击/双击语义（折叠与打开编辑器都发生在松开）。
    if state.prompt_drag.is_some() {
        if state.overlay.is_some()
            || view.right_panel.width <= crate::tiling::COLLAPSED_STRIP
            || !update::prompt_panel_active(state)
            || !update::prompt_tree_mode(state)
        {
            state.prompt_drag = None;
            state.drag_autoscroll = None;
            *dirty = true;
            return;
        }
        let hit = super::autoscroll::prompt_drag_hit(view, state, mouse.column, mouse.row);
        update::finish_prompt_drag(state, hit);
        *dirty = true;
        return;
    }
    if state.todo_drag.is_some() {
        if state.overlay.is_some()
            || view.right_panel.width <= crate::tiling::COLLAPSED_STRIP
            || (!view.compact && state.prompt_collapsed)
            || state.right_tab != crate::app::state::RightTab::Todo
        {
            state.todo_drag = None;
            state.drag_autoscroll = None;
            *dirty = true;
            return;
        }
        if update::finish_todo_drag(state) {
            *dirty = true;
        }
        return;
    }
    if state.workspace_drag.is_some() {
        update::end_workspace_drag(state);
        *dirty = true;
        return;
    }
    if state.workspace_history.drag.is_some() {
        update::end_workspace_history_drag(state);
        *dirty = true;
        return;
    }
    if state.overlay_input_drag {
        state.overlay_input_drag = false;
        if super::super::overlay::overlay_input_rect(state, geometry.screen).is_some()
            && let Some(input) = state.overlay.as_mut().and_then(Overlay::input_mut)
            && !input.has_selection()
        {
            input.clear_selection();
        }
        *dirty = true;
        return;
    }
    if state.prompt_search_drag {
        state.prompt_search_drag = false;
        let tree_mode = update::prompt_tree_mode(state);
        let workspace = state.prompt_workspace();
        if let Some(ws) = state.workspaces.get_mut(workspace) {
            let input = if tree_mode {
                &mut ws.prompt_panel.search
            } else {
                &mut ws.prompt_panel.pages_view.search
            };
            if !input.has_selection() {
                input.clear_selection();
            }
        }
        *dirty = true;
        return;
    }
    if state.workspace_history.search_drag {
        state.workspace_history.search_drag = false;
        if !state.workspace_history.search.has_selection() {
            state.workspace_history.search.clear_selection();
        }
        *dirty = true;
        return;
    }
    if state.task_scroll_drag.take().is_some() {
        return;
    }
    if state.task_agents_scroll_drag.take().is_some() {
        return;
    }
    if state.task_btw_scroll_drag.take().is_some() {
        return;
    }
    if state.task_list_scroll_drag.take().is_some() {
        return;
    }
    if state.overlay.is_some() {
        return;
    }
    if state.workspace_history.scroll_drag.take().is_some() {
        return;
    }
    if state.workspace_scroll_drag.take().is_some() {
        return;
    }
    if state.prompt_recent_scroll_drag.take().is_some() {
        return;
    }
    if state.prompt_todo_scroll_drag.take().is_some() {
        return;
    }
    if state.prompt_scroll_drag.take().is_some() {
        return;
    }
    // 漏掉这一条会让 drag 分支永久停在 Todo 滚动条上：之后拖分隔线、拖选区、
    // 拖 lx 卡片全部被静默吞掉（只有再点一次 Todo 滚动条才能解除）。
    if state.todo.scope_list.scroll_drag.take().is_some() {
        return;
    }
    if state.todo_scroll_drag.take().is_some() {
        return;
    }
    if state.agent_scroll_drag.take().is_some() {
        return;
    }
    if state.terminal_scroll_drag.take().is_some() {
        return;
    }
    if state.lx_scroll_drag.take().is_some() {
        return;
    }
    if state.lx_history_scroll_drag.take().is_some() {
        return;
    }
    if state.resizing_pane.is_some() {
        update::end_pane_resize(state);
        *dirty = true;
        return;
    }
    if state.resizing_sidebar {
        update::end_sidebar_resize(state);
        *dirty = true;
        return;
    }
    if state.resizing_prompt {
        update::end_prompt_resize(state);
        *dirty = true;
        return;
    }
    if state.prompt.is_preview_dragging() {
        state.prompt.finish_preview_selection();
        *dirty = true;
        return;
    }
    // 没有本地选区时，鼠标上报模式的应用自己处理释放（对齐 herdr）。
    if state.terminal_selection.is_none()
        && state.selection.is_none()
        && !state.todo_input_drag
        && state.ask_input_drag.is_none()
        && state.lx_input_drag.is_none()
        && state
            .lx_selection
            .is_none_or(|selection| !selection.is_dragging())
        && state
            .preview_selection
            .is_none_or(|selection| !selection.is_dragging())
        && let Some((pane, inner)) = pane_at(state, rects, mouse.column, mouse.row)
        && forward_pane_mouse_event(state, sessions, pane, inner, mouse)
    {
        *dirty = true;
        return;
    }
    if state.selection.is_some_and(|selection| {
        selection.pane() == state.prompt.id() || selection.pane() == state.docs.id()
    }) {
        update::end_selection_drag(state);
        *dirty = true;
        return;
    }
    // 终端选区松开：对齐 prompt / lx，非空选区保留高亮供 Ctrl/Cmd+C 复制，空选区清除。
    if update::end_terminal_selection_drag(state) {
        *dirty = true;
        return;
    }
    if state.todo_input_drag {
        state.todo_input_drag = false;
        if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
            if !state.todo.scope_list.search.has_selection() {
                state.todo.scope_list.search.clear_selection();
            }
        } else if let Some(input) = state.todo.edit_input_mut()
            && !input.has_selection()
        {
            input.clear_selection();
        }
        *dirty = true;
        return;
    }
    if let Some(pane) = state.ask_input_drag.take() {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(ask) = target.lx.ask.as_mut()
            && let Some(editor) = ask.editor_mut()
            && !editor.has_text_selection()
        {
            editor.clear_text_selection();
        }
        *dirty = true;
        return;
    }
    // Preview 内容区选区松开：非空选区保留高亮供 Cmd/Ctrl+C 复制；空选区则执行待定单击（聚焦/勾选）。
    if let Some(mut selection) = state.preview_selection
        && selection.is_dragging()
    {
        if selection.range().is_some() {
            selection.finish();
            state.preview_selection = Some(selection);
            *dirty = true;
            return;
        }
        state.preview_selection = None;
        if let Some(hit) = preview_press_hit {
            use ui::right_panel::preview::PreviewHit;
            let changed = match hit {
                PreviewHit::FocusQuestion(idx) => update::preview::focus_question(state, idx),
                PreviewHit::SelectOption(q_idx, opt_idx) => {
                    update::preview::select_option_slot(state, q_idx, opt_idx)
                }
                PreviewHit::FocusNotes => update::preview::focus_notes(state),
                _ => false,
            };
            if changed {
                *dirty = true;
            }
        }
        return;
    }
    // lx 输入框选区松开：对齐 prompt / lx 主内容区，非空选区保留高亮供 Ctrl/Cmd+C 复制。
    if update::end_lx_input_selection_drag(state) {
        *dirty = true;
        return;
    }
    // lx 主内容区选区松开：对齐 prompt 编辑器，非空选区保留高亮供 Ctrl/Cmd+C 复制；
    // 未拖出选区范围时，若按下落在可折叠卡片上则作为单击切换折叠（主消息列表与 Agents 详情共用）。
    let _ = cache;
    if update::end_lx_selection_drag(state) {
        *dirty = true;
        return;
    }
    if let Some((pane, card)) = card_press {
        let tab = state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.task.as_ref())
            .map(|page| page.tab);
        match tab {
            None => {
                update::toggle_lx_card(state, pane, card);
            }
            Some(crate::app::state::TaskTab::Agents) => {
                update::toggle_agent_card(state, pane, card);
            }
            Some(crate::app::state::TaskTab::Btw) => {
                update::toggle_btw_card(state, pane, card);
            }
            Some(crate::app::state::TaskTab::External) => {
                update::toggle_external_card(state, pane, card);
            }
            Some(crate::app::state::TaskTab::Processes) => {}
        }
    }
    if ui::right_panel::prompt::frame::prompt_todo_copy_text(view.right_panel, state).is_some() {
        *dirty = true;
        return;
    }
    update::clear_selection(state);
    *dirty = true;
}

/// 清理绑定到 Prompt 底部 Todo 栏正文拖选的边缘自动滚动计划。
fn clear_prompt_todo_autoscroll(state: &mut AppState) {
    if state
        .drag_autoscroll
        .is_some_and(|plan| plan.surface == DragScrollSurface::PromptTodoSelection)
    {
        state.drag_autoscroll = None;
    }
}
