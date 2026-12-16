//! 右侧 `Files` 面板鼠标事件处理（单击 `..` 返回、单击/双击列表与收藏栏、滚轮、悬停与右键菜单）。

use std::time::{Duration, Instant};

use crossterm::event::{MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::files::{FilesRow, FilesSubFocus, FilesViewMode};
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
        Some(FilesHit::ToggleFavorites) => {
            if update::files::toggle_favorites_drawer(state) {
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
            update::files::set_sub_focus(state, FilesSubFocus::List);
            let char_idx =
                char_index_at_col(state.files_panel.filter.text(), usize::from(col_offset));
            state.files_panel.filter.set_cursor(char_idx);
            state.files_panel.search_drag = true;
            *dirty = true;
        }
        Some(FilesHit::ListRow(idx)) => {
            // 点击上方文件列表立即夺回列表子焦点（即使底部收藏栏处于打开状态）
            update::files::set_sub_focus(state, FilesSubFocus::List);
            // 返回上级条目 `..`：单击一次立即返回！
            if state.files_panel.row_at(idx) == Some(FilesRow::Parent) {
                state.files_panel.row_click = None;
                if update::files::go_parent(state) {
                    *dirty = true;
                }
                return;
            }
            let now = Instant::now();
            let is_double = state.files_panel.row_click.is_some_and(|(prev, at)| {
                prev == idx && now.duration_since(at) <= DOUBLE_CLICK_WINDOW
            });
            state.files_panel.selected = idx;
            let visible = geometry::list_visible_rows(panel, state);
            update::files::ensure_selected_visible(state, visible);
            if is_double {
                state.files_panel.row_click = None;
                update::files::activate_list_selected(state);
            } else {
                state.files_panel.row_click = Some((idx, now));
            }
            *dirty = true;
        }
        Some(FilesHit::Scrollbar { track_row }) => {
            update::files::set_sub_focus(state, FilesSubFocus::List);
            let fav_count = state.files_panel.scoped_favorites().len();
            if let Some(layout) = geometry::compute_list_layout(
                panel,
                state.files_panel.show_hidden,
                state.files_panel.favorites_open,
                fav_count,
            ) {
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
        Some(FilesHit::FavoritesClose) => {
            if update::files::close_favorites_drawer(state) {
                *dirty = true;
            }
        }
        Some(FilesHit::FavoritesRow(idx)) => {
            update::files::set_sub_focus(state, FilesSubFocus::Favorites);
            let now = Instant::now();
            let is_double = state.files_panel.favorites_click.is_some_and(|(prev, at)| {
                prev == idx && now.duration_since(at) <= DOUBLE_CLICK_WINDOW
            });
            state.files_panel.favorites_selected = idx;
            if is_double {
                state.files_panel.favorites_click = None;
                update::files::open_favorite(state, idx);
            } else {
                state.files_panel.favorites_click = Some((idx, now));
            }
            *dirty = true;
        }
        Some(FilesHit::FavoritesBlank) => {
            if update::files::set_sub_focus(state, FilesSubFocus::Favorites) {
                *dirty = true;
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

/// 处理 `Files` 面板滚轮事件（收藏栏独立滚动，不穿透上方列表；列表滚视口不动高亮）。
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
    if geometry::favorites_contains(panel, state, mouse.column, mouse.row) {
        let visible = geometry::favorites_visible_rows(panel, state);
        if update::files::scroll_favorites_viewport(state, delta, visible) {
            *dirty = true;
        }
        return;
    }
    let visible = match state.files_panel.view_mode {
        FilesViewMode::List => geometry::list_visible_rows(panel, state),
        FilesViewMode::Preview => geometry::preview_visible_rows(panel),
    };
    if update::files::scroll_list_viewport(state, delta, visible) {
        *dirty = true;
    }
}

/// 更新 `Files` 面板上方列表与底部收藏栏的悬停下标。
pub(crate) fn handle_files_hover(
    state: &mut AppState,
    panel: Rect,
    hovering_toast: bool,
    compact: bool,
    column: u16,
    row: u16,
    dirty: &mut bool,
) {
    let active = !hovering_toast
        && (!state.prompt_collapsed || compact)
        && panel.width > 0
        && state.right_tab == crate::app::state::RightTab::Files;

    let (next_list_hover, next_fav_hover) = if !active {
        (None, None)
    } else {
        match hit_at(panel, state, column, row) {
            Some(FilesHit::ListRow(idx)) => (Some(idx), None),
            Some(FilesHit::FavoritesRow(idx)) => (None, Some(idx)),
            _ => (None, None),
        }
    };
    if state.files_panel.hover != next_list_hover {
        state.files_panel.hover = next_list_hover;
        *dirty = true;
    }
    if state.files_panel.favorites_hover != next_fav_hover {
        state.files_panel.favorites_hover = next_fav_hover;
        *dirty = true;
    }
}

/// 处理 `Files` 面板内的右键菜单打开（区分文件列表项与收藏栏条目）。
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
    match hit_at(view.right_panel, state, column, row) {
        Some(FilesHit::FavoritesRow(idx)) => {
            update::files::set_sub_focus(state, FilesSubFocus::Favorites);
            state.files_panel.favorites_selected = idx;
            update::files::open_favorite_context_menu(state, idx, (column, row));
            Some(true)
        }
        Some(FilesHit::FavoritesBlank | FilesHit::FavoritesClose) => Some(false),
        Some(FilesHit::ListRow(idx)) => {
            update::files::set_sub_focus(state, FilesSubFocus::List);
            state.files_panel.selected = idx;
            update::files::open_context_menu(state, (column, row));
            Some(true)
        }
        _ => {
            update::files::open_context_menu(state, (column, row));
            Some(true)
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::files::{FileEntry, FileEntryKind, FilesPath, FolderStage};
    use crate::app::state::RightTab;
    use crossterm::event::{KeyModifiers, MouseButton};

    #[test]
    fn single_click_parent_row_navigates_up_immediately() {
        let mut state = AppState::demo();
        state.right_tab = RightTab::Files;
        state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah/repo".into()));
        state.files_panel.stage = FolderStage::Loaded { truncated: false };
        state.files_panel.entries = vec![FileEntry {
            name: "src".into(),
            kind: FileEntryKind::Directory,
            size: None,
            modified_secs: None,
            is_hidden: false,
            is_dummy: false,
        }];
        state.files_panel.recompute_filter();

        let panel = Rect::new(0, 0, 56, 14);
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: 5, // inner.y(1) + 4 = list_area.y(5) -> row 0 (`..`)
            modifiers: KeyModifiers::NONE,
        };
        let mut dirty = false;
        handle_files_mouse_down_left(&mouse, &mut state, panel, &mut dirty);
        assert!(dirty);
        assert_eq!(
            state.files_panel.current_dir,
            Some(FilesPath::Posix("/Users/yonah".into()))
        );
    }
}
