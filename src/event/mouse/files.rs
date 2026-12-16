//! 右侧 `Files` 面板鼠标事件处理（左键单击/双击/面包屑/按钮/滚动条、悬停与滚轮）。

use std::time::{Duration, Instant};

use crossterm::event::{MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::state::AppState;
use crate::app::update;
use crate::ui::layout::ViewLayout;
use crate::ui::right_panel::files::{FilesHit, geometry, hit_at};
use crate::ui::widgets::scrollbar;

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);

/// 处理 `Files` 面板内的鼠标左键按下。
pub(crate) fn handle_files_mouse_down_left(
    mouse: &MouseEvent,
    state: &mut AppState,
    panel: Rect,
    dirty: &mut bool,
) {
    if update::files::focus_files(state) {
        *dirty = true;
    }
    let hit = hit_at(panel, state, mouse.column, mouse.row);
    match hit {
        Some(FilesHit::Breadcrumb(target)) => {
            if update::files::navigate_to(state, target) {
                *dirty = true;
            }
        }
        Some(FilesHit::ToggleHidden) => {
            if update::files::toggle_hidden(state) {
                *dirty = true;
            }
        }
        Some(FilesHit::Refresh) => {
            if update::files::refresh_current(state) {
                *dirty = true;
            }
        }
        Some(FilesHit::SearchInput { col_offset }) => {
            let char_idx =
                char_index_at_col(state.files_panel.filter.text(), usize::from(col_offset));
            state.files_panel.filter.set_cursor(char_idx);
            state.files_panel.search_drag = true;
            *dirty = true;
        }
        Some(FilesHit::ListRow(idx)) => {
            let now = Instant::now();
            let is_double = state.files_panel.row_click.is_some_and(|(prev, at)| {
                prev == idx && now.duration_since(at) <= DOUBLE_CLICK_WINDOW
            });
            state.files_panel.selected = idx;
            let visible = geometry::list_visible_rows(panel, state.files_panel.show_hidden);
            update::files::ensure_selected_visible(state, visible);
            if is_double {
                state.files_panel.row_click = None;
                update::files::activate_selected(state);
            } else {
                state.files_panel.row_click = Some((idx, now));
            }
            *dirty = true;
        }
        Some(FilesHit::Scrollbar { track_row }) => {
            if let Some(layout) =
                geometry::compute_list_layout(panel, state.files_panel.show_hidden)
            {
                let total = state.files_panel.visible_row_count();
                let visible = usize::from(layout.list_area.height);
                if let Some(sb) =
                    scrollbar::layout(layout.list_area, total, visible, state.files_panel.scroll)
                {
                    if let Some(grab) = scrollbar::thumb_grab_offset(&sb, track_row) {
                        state.files_panel.scroll_drag = Some(grab);
                    } else {
                        state.files_panel.scroll = scrollbar::offset_from_track_row(&sb, track_row);
                    }
                    *dirty = true;
                }
            }
        }
        Some(FilesHit::PreviewBack) => {
            if update::files::close_preview(state) {
                *dirty = true;
            }
        }
        Some(FilesHit::PreviewCopy) => {
            if update::files::copy_path(state, None) {
                *dirty = true;
            }
        }
        Some(FilesHit::PreviewBody) | None => {}
    }
}

/// 处理 `Files` 面板滚轮事件（列表仅滚视口不动高亮、不抢焦点；预览滚动正文）。
pub(crate) fn handle_files_wheel(
    mouse: &MouseEvent,
    state: &mut AppState,
    panel: Rect,
    dirty: &mut bool,
) {
    let delta = match mouse.kind {
        MouseEventKind::ScrollUp => -3,
        MouseEventKind::ScrollDown => 3,
        _ => return,
    };
    let visible = match state.files_panel.view_mode {
        crate::app::files::FilesViewMode::List => {
            geometry::list_visible_rows(panel, state.files_panel.show_hidden)
        }
        crate::app::files::FilesViewMode::Preview => geometry::preview_visible_rows(panel),
    };
    if update::files::scroll_list_viewport(state, delta, visible) {
        *dirty = true;
    }
}

/// 更新 `Files` 面板悬停行下标。
pub(crate) fn handle_files_hover(
    state: &mut AppState,
    panel: Rect,
    hovering_toast: bool,
    compact: bool,
    column: u16,
    row: u16,
    dirty: &mut bool,
) {
    let next_hover = if hovering_toast
        || (state.prompt_collapsed && !compact)
        || panel.width == 0
        || state.right_tab != crate::app::state::RightTab::Files
    {
        None
    } else {
        match hit_at(panel, state, column, row) {
            Some(FilesHit::ListRow(idx)) => Some(idx),
            _ => None,
        }
    };
    if state.files_panel.hover != next_hover {
        state.files_panel.hover = next_hover;
        *dirty = true;
    }
}

/// 处理 `Files` 面板内的右键菜单打开（命中列表行时先选中该行）。
pub(crate) fn open_files_right_click_menu(
    state: &mut AppState,
    view: &ViewLayout,
    column: u16,
    row: u16,
) -> Option<bool> {
    if state.right_tab != crate::app::state::RightTab::Files
        || (state.prompt_collapsed && !view.compact)
        || !view.right_panel.contains((column, row).into())
    {
        return None;
    }
    if let Some(FilesHit::ListRow(idx)) = hit_at(view.right_panel, state, column, row) {
        state.files_panel.selected = idx;
    }
    update::files::open_context_menu(state, (column, row));
    Some(true)
}

fn char_index_at_col(text: &str, target_col: usize) -> usize {
    let mut col = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if col + w > target_col {
            return idx;
        }
        col += w;
    }
    text.chars().count()
}
