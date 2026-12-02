//! Docs 面板鼠标交互辅助：滚动条、拖拽归类、滚轮、悬停与右键菜单。

use std::time::Instant;

use crossterm::event::MouseEvent;
use ratatui::layout::Rect;

use crate::app::docs::{DocsDropHit, DocsMode, DocsRowKind};
use crate::app::state::{AppState, DragScrollSurface, RightTab};
use crate::app::update;
use crate::tiling;
use crate::ui;

use super::wheel::{vertical_wheel_delta, vertical_wheel_direction};

/// Docs 面板当前是否处于可交互展开态。
pub(crate) fn docs_active(state: &AppState, view: &ui::layout::ViewLayout) -> bool {
    !state.standalone_lx
        && state.right_tab == RightTab::Docs
        && (!state.prompt_collapsed || view.compact)
        && view.right_panel.width > tiling::COLLAPSED_STRIP
}

/// Docs 树拖拽落点命中（右栏水平范围内包含滚动条列，纵向钳到树行区以保持边沿落点；拖出右栏返回 Outside）。
pub(crate) fn docs_drag_hit(
    view: &ui::layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> DocsDropHit {
    if column < view.right_panel.x || column >= view.right_panel.right() {
        return DocsDropHit::Outside;
    }
    let area = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if area.width == 0 || area.height <= 2 {
        return DocsDropHit::Outside;
    }
    let rows_y = area.y.saturating_add(2);
    let col = column.clamp(area.x, area.right().saturating_sub(1));
    let clamped_row = row.clamp(rows_y, area.bottom().saturating_sub(1));
    ui::right_panel::docs::tree::drop_hit_at(area, &state.docs_panel, col, clamped_row)
}

/// Docs 滚动条按下：thumb 开始拖拽，轨道点击跳转；返回是否命中。
pub(crate) fn handle_docs_scrollbar_press(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let Some(bar) = ui::right_panel::docs::frame::docs_scrollbar(view, state) else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => state.docs_scroll_drag = Some(grab),
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            if update::docs_tree_mode(state) {
                let visible = update::docs_tree_visible_rows(state);
                update::set_docs_tree_scroll(state, offset, visible);
            } else {
                update::set_docs_scroll(state, offset);
            }
        }
    }
    true
}

/// Docs 滚动条 thumb 拖拽；返回是否消费。
pub(crate) fn handle_docs_scroll_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    let Some(grab) = state.docs_scroll_drag else {
        return false;
    };
    let Some(bar) = ui::right_panel::docs::frame::docs_scrollbar(view, state) else {
        return true;
    };
    let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
    if update::docs_tree_mode(state) {
        let visible = update::docs_tree_visible_rows(state);
        if update::set_docs_tree_scroll(state, offset, visible) {
            *dirty = true;
        }
    } else if update::set_docs_scroll(state, offset) {
        *dirty = true;
    }
    true
}

/// Docs 树拖拽移动与边缘自动滚动；返回是否已消费拖拽。
pub(crate) fn handle_docs_tree_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    if state.docs_drag.is_none() {
        return false;
    }
    if state.overlay.is_some() || !docs_active(state, view) || !update::docs_tree_mode(state) {
        state.docs_drag = None;
        state.drag_autoscroll = None;
        *dirty = true;
        return true;
    }
    let hit = docs_drag_hit(view, state, mouse.column, mouse.row);
    if update::drag_docs_to(state, hit) {
        *dirty = true;
    }
    super::autoscroll::arm_drag(
        state,
        DragScrollSurface::DocsTree,
        view,
        (mouse.column, mouse.row),
        Instant::now(),
    );
    true
}

/// Docs 搜索框鼠标拖拽选区；返回是否消费。
pub(crate) fn handle_docs_search_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    if !state.docs_search_drag {
        return false;
    }
    if state.overlay.is_some() || !docs_active(state, view) || !update::docs_tree_mode(state) {
        state.docs_search_drag = false;
        return true;
    }
    let area = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if let Some(char_idx) =
        ui::right_panel::docs::tree::search_char_at_clamped(area, &state.docs_panel, mouse.column)
    {
        state.docs_panel.search.drag_selection(char_idx);
        *dirty = true;
    }
    true
}

/// Docs 编辑区预览芯片拖拽与正文文本拖选；返回是否消费。
pub(crate) fn handle_docs_selection_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    if state.docs.is_preview_dragging() {
        if state.overlay.is_some()
            || !docs_active(state, view)
            || state.docs_panel.mode != DocsMode::Editor
        {
            state.docs.finish_preview_selection();
            *dirty = true;
            return true;
        }
        let inner = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
        if inner.width > 0 && inner.height > 0 {
            let row = mouse.row.clamp(inner.y, inner.bottom() - 1) - inner.y;
            let col = mouse.column.clamp(inner.x, inner.right() - 1) - inner.x;
            state.docs.drag_preview_selection(row, col);
            *dirty = true;
        }
        return true;
    }
    if state.overlay.is_some() {
        return false;
    }
    let Some(selection) = state.selection else {
        return false;
    };
    if selection.pane() != state.docs.id() || !selection.is_dragging() {
        return false;
    }
    let inner = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if inner.width == 0 || inner.height == 0 {
        return true;
    }
    let row = mouse.row.clamp(inner.y, inner.bottom() - 1) - inner.y;
    let col = mouse.column.clamp(inner.x, inner.right() - 1) - inner.x;
    let pane = state.docs.id();
    update::drag_selection(state, pane, row, col);
    if docs_active(state, view)
        && state.docs_panel.mode == DocsMode::Editor
        && !state.docs.row_in_padding(row)
        && state
            .selection
            .is_none_or(|sel| sel.unit() == crate::app::selection::SelectionUnit::Character)
    {
        update::place_docs_cursor(state, row, col);
    }
    update::arm_selection_autoscroll(
        state,
        pane,
        inner,
        (mouse.column, mouse.row),
        Instant::now(),
    );
    *dirty = true;
    true
}

/// Docs 拖拽松开处理（树拖拽、搜索框拖拽、滚动条拖拽、芯片预览选区拖拽）。
pub(crate) fn handle_docs_mouse_up(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    if state.docs_drag.is_some() {
        if state.overlay.is_some() || !docs_active(state, view) || !update::docs_tree_mode(state) {
            state.docs_drag = None;
            state.drag_autoscroll = None;
            *dirty = true;
            return true;
        }
        let hit = docs_drag_hit(view, state, mouse.column, mouse.row);
        update::finish_docs_drag(state, hit);
        *dirty = true;
        return true;
    }
    if state.docs_search_drag {
        state.docs_search_drag = false;
        if !state.docs_panel.search.has_selection() {
            state.docs_panel.search.clear_selection();
        }
        *dirty = true;
        return true;
    }
    if state.docs_scroll_drag.take().is_some() {
        return true;
    }
    if state.docs.is_preview_dragging() {
        state.docs.finish_preview_selection();
        *dirty = true;
        return true;
    }
    false
}

/// Docs 树拖拽期间滚轮处理；返回是否消费。
pub(crate) fn handle_docs_drag_wheel(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) -> bool {
    if state.overlay.is_some()
        || state.docs_drag.is_none()
        || !docs_active(state, view)
        || !update::docs_tree_mode(state)
    {
        return false;
    }
    let area = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if mouse.column >= view.right_panel.x
        && mouse.column < view.right_panel.right()
        && mouse.row >= area.y
        && mouse.row < area.bottom()
        && let Some(direction) = vertical_wheel_direction(mouse.kind)
    {
        let visible = update::docs_tree_visible_rows(state);
        if update::scroll_docs_tree(
            state,
            direction.saturating_mul(crate::app::update::WHEEL_LINES),
            visible,
        ) {
            *dirty = true;
            let hit = docs_drag_hit(view, state, mouse.column, mouse.row);
            update::drag_docs_to(state, hit);
        }
    }
    true
}

/// Docs 常规滚轮处理（候选面板优先，再树视图/编辑区视口）。
pub(crate) fn handle_docs_wheel(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) {
    if !docs_active(state, view) {
        return;
    }
    if state.docs_panel.mode == DocsMode::Editor {
        if let Some(delta) = vertical_wheel_delta(mouse.kind) {
            let area = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
            if let Some(panel) = ui::right_panel::prompt::paste_layout(&state.docs, area)
                && panel.rect.contains((mouse.column, mouse.row).into())
            {
                if state.docs.text_paste_panel().is_some()
                    && state
                        .docs
                        .text_paste_scroll(delta, panel.start, panel.visible)
                {
                    *dirty = true;
                }
                return;
            }
            if let Some(panel) = ui::right_panel::prompt::mention_layout(&state.docs, area)
                && panel.rect.contains((mouse.column, mouse.row).into())
            {
                if state.docs.mention_scroll(delta, panel.start) {
                    *dirty = true;
                }
                return;
            }
            if let Some(panel) = ui::right_panel::prompt::refer_layout(&state.docs, area)
                && panel.rect.contains((mouse.column, mouse.row).into())
            {
                if state.docs.refer_scroll(delta, panel.start) {
                    *dirty = true;
                }
                return;
            }
            if let Some(panel) = ui::right_panel::prompt::slash_layout(&state.docs, area)
                && panel.rect.contains((mouse.column, mouse.row).into())
            {
                if state.docs.slash_scroll(delta, panel.start) {
                    *dirty = true;
                }
                return;
            }
            if let Some(panel) = ui::right_panel::prompt::panel_layout(&state.docs, area)
                && panel.rect.contains((mouse.column, mouse.row).into())
            {
                if state.docs.panel_scroll(delta, panel.start) {
                    *dirty = true;
                }
                return;
            }
        }
        if ui::right_panel::docs::frame::docs_command_panel_contains(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            return;
        }
    }
    update::clear_selection(state);
    if let Some(direction) = vertical_wheel_direction(mouse.kind) {
        if update::docs_tree_mode(state) {
            let visible = update::docs_tree_visible_rows(state);
            if update::scroll_docs_tree(
                state,
                direction.saturating_mul(crate::app::update::WHEEL_LINES),
                visible,
            ) {
                *dirty = true;
            }
        } else if update::scroll_docs(state, direction) {
            *dirty = true;
        }
    }
}

/// 更新 Docs 树悬停行与编辑区候选面板悬停。
pub(crate) fn handle_docs_hover(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    hovering_toast: bool,
    dirty: &mut bool,
) -> bool {
    if !hovering_toast && docs_active(state, view) && state.docs_panel.mode == DocsMode::Editor {
        let area = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
        if let Some(index) =
            ui::right_panel::prompt::paste_item_at(&state.docs, area, mouse.column, mouse.row)
        {
            let changed = if state.docs.text_paste_panel().is_some() {
                state.docs.text_paste_set_active(index)
            } else {
                state.docs.paste_set_active(index)
            };
            if changed {
                *dirty = true;
            }
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
        if let Some(index) =
            ui::right_panel::prompt::mention_item_at(&state.docs, area, mouse.column, mouse.row)
        {
            if state.docs.mention_set_active(index) {
                *dirty = true;
            }
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
        if let Some(index) =
            ui::right_panel::prompt::refer_item_at(&state.docs, area, mouse.column, mouse.row)
        {
            if state.docs.refer_set_active(index) {
                *dirty = true;
            }
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
        if let Some(index) =
            ui::right_panel::prompt::slash_item_at(&state.docs, area, mouse.column, mouse.row)
        {
            if state.docs.slash_set_active(index) {
                *dirty = true;
            }
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
        if let Some(index) =
            ui::right_panel::prompt::panel_item_at(&state.docs, area, mouse.column, mouse.row)
        {
            if state.docs.panel_set_active(index) {
                *dirty = true;
            }
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
        if ui::right_panel::docs::frame::docs_command_panel_contains(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            if update::clear_tooltip(state) {
                *dirty = true;
            }
            return true;
        }
    }
    let tree_hover = if hovering_toast
        || state.docs_drag.is_some()
        || !docs_active(state, view)
        || !update::docs_tree_mode(state)
    {
        None
    } else {
        let main = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
        ui::right_panel::docs::tree::row_at(main, &state.docs_panel, mouse.column, mouse.row)
    };
    if update::set_docs_hover(state, tree_hover) {
        *dirty = true;
    }
    false
}

/// Docs 面板右键菜单分派（树视图节点/空白菜单，编辑区芯片/选区包裹/文档菜单）。
pub(crate) fn open_docs_right_click_menu(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<bool> {
    if !docs_active(state, view) {
        return None;
    }
    let main = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if update::docs_tree_mode(state) {
        if !main.contains((column, row).into()) {
            return None;
        }
        let hit = ui::right_panel::docs::tree::row_at(main, &state.docs_panel, column, row)
            .and_then(|index| {
                let row_data = state.docs_panel.rows().get(index).copied()?;
                match row_data.kind {
                    DocsRowKind::Folder => state
                        .docs_panel
                        .tree
                        .folder_of_row(row_data)
                        .map(|f| (true, f.id)),
                    DocsRowKind::Item => state
                        .docs_panel
                        .tree
                        .item_of_row(row_data)
                        .map(|i| (false, i.id)),
                }
            });
        match hit {
            Some((true, folder_id)) => {
                update::open_docs_folder_menu(state, folder_id, (column, row))
            }
            Some((false, item_id)) => update::open_docs_item_menu(state, item_id, (column, row)),
            None => update::open_docs_tree_menu(state, (column, row)),
        }
        return Some(true);
    }
    if ui::right_panel::docs::frame::docs_command_panel_contains(
        view.right_panel,
        state,
        column,
        row,
    ) {
        return Some(false);
    }
    let inner = tiling::pane_inner_rect(view.right_panel);
    let area = Rect::new(inner.x, main.y, inner.width, main.height);
    if !area.contains((column, row).into()) {
        return None;
    }
    update::focus_docs(state);
    state.docs.dismiss_completion_panels();
    if state.docs_panel.editing.is_none() {
        return Some(false);
    }
    if main.contains((column, row).into()) {
        let vp_row = row - main.y;
        let vp_col = column - main.x;
        if !state.docs.row_in_padding(vp_row) {
            if let Some(hit) = state.docs.paste_hit_at(vp_row, vp_col) {
                update::open_docs_paste_chip_menu(state, hit.raw_range, (column, row));
                return Some(true);
            }
            let content_row = i32::from(vp_row) + state.docs.scroll() as i32;
            let inside_sel = state.selection.is_some_and(|sel| {
                sel.pane() == state.docs.id() && sel.contains(content_row, vp_col)
            });
            if inside_sel
                && state.docs.preview_selection().is_none()
                && let Some((start, end)) = update::docs_selection_bounds(state)
                && state.docs.can_wrap_range(start..end)
            {
                update::open_docs_selection_wrap_menu(state, start..end, (column, row));
                return Some(true);
            }
        }
    }
    update::open_docs_editor_menu(state, (column, row));
    Some(true)
}
