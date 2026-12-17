//! 右侧 `Files` 底部收藏栏（Favorites）与右键上下文菜单纯状态更新。

use crate::app::effects::Effect;
use crate::app::files::{FilesPath, FilesSubFocus};
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::state::AppState;
use crate::config::files_favorites::FilesFavoriteRecord;

use super::{navigate_to, open_preview};

/// 切换底部收藏栏展开/收起（打开时自动将子焦点转移到收藏栏，关闭切回列表）。
pub fn toggle_favorites_drawer(state: &mut AppState) -> bool {
    state.files_panel.favorites_open = !state.files_panel.favorites_open;
    state.files_panel.sub_focus = if state.files_panel.favorites_open {
        FilesSubFocus::Favorites
    } else {
        FilesSubFocus::List
    };
    state.files_panel.favorites_hover = None;
    state.files_panel.favorites_click = None;
    clamp_favorites(state);
    true
}

/// 关闭底部收藏栏并将子焦点切回上方文件列表。
pub fn close_favorites_drawer(state: &mut AppState) -> bool {
    if !state.files_panel.favorites_open {
        return false;
    }
    state.files_panel.favorites_open = false;
    state.files_panel.sub_focus = FilesSubFocus::List;
    state.files_panel.favorites_hover = None;
    state.files_panel.favorites_click = None;
    true
}

/// 切换列表模式内的子焦点（点击上方文件列表切回 `List`，点击底部收藏栏切到 `Favorites`）。
pub fn set_sub_focus(state: &mut AppState, target: FilesSubFocus) -> bool {
    if state.files_panel.sub_focus == target {
        return false;
    }
    state.files_panel.sub_focus = target;
    true
}

/// 上下移动收藏栏选中项并确保在可见行内。
pub fn move_favorites_selection(state: &mut AppState, delta: isize, visible_rows: usize) -> bool {
    let total = state.files_panel.scoped_favorites().len();
    if total == 0 {
        return false;
    }
    let next = (state.files_panel.favorites_selected as isize + delta)
        .clamp(0, total.saturating_sub(1) as isize) as usize;
    if next == state.files_panel.favorites_selected {
        return false;
    }
    state.files_panel.favorites_selected = next;
    let vis = visible_rows.max(1);
    if next < state.files_panel.favorites_scroll {
        state.files_panel.favorites_scroll = next;
    } else if next >= state.files_panel.favorites_scroll + vis {
        state.files_panel.favorites_scroll = next + 1 - vis;
    }
    true
}

/// 滚动收藏栏视口（鼠标滚轮专用，不改选中项）。
pub fn scroll_favorites_viewport(state: &mut AppState, delta: isize, visible_rows: usize) -> bool {
    let total = state.files_panel.scoped_favorites().len();
    let max_scroll = total.saturating_sub(visible_rows.max(1));
    let next = (state.files_panel.favorites_scroll as isize + delta).clamp(0, max_scroll as isize)
        as usize;
    if next == state.files_panel.favorites_scroll {
        return false;
    }
    state.files_panel.favorites_scroll = next;
    true
}

/// 将当前选中的文件/目录（无选中条目时收藏当前目录）加入收藏栏。
pub fn add_selected_to_favorites(state: &mut AppState) -> bool {
    let target = state.files_panel.selected_target().or_else(|| {
        let dir = state.files_panel.current_dir.clone()?;
        let name = dir
            .breadcrumbs()
            .last()
            .map(|(label, _)| label.clone())
            .unwrap_or_else(|| dir.display());
        Some((dir, name, true, None))
    });
    let Some((path, name, is_dir, _)) = target else {
        return false;
    };
    let scope_key = state.files_panel.scope.scope_key();
    let path_str = path.display();
    if state
        .files_panel
        .favorites
        .iter()
        .any(|f| f.scope_key == scope_key && f.path == path_str)
    {
        return false;
    }
    state.files_panel.favorites.push(FilesFavoriteRecord {
        scope_key,
        path: path_str,
        name,
        is_dir,
    });
    state.files_panel.favorites_dirty = true;
    true
}

/// 将当前选中条目（或当前目录）移出收藏栏。
pub fn remove_selected_from_favorites(state: &mut AppState) -> bool {
    let target_path = state
        .files_panel
        .selected_target()
        .map(|(p, _, _, _)| p)
        .or_else(|| state.files_panel.current_dir.clone());
    let Some(path) = target_path else {
        return false;
    };
    let scope_key = state.files_panel.scope.scope_key();
    let path_str = path.display();
    let before = state.files_panel.favorites.len();
    state
        .files_panel
        .favorites
        .retain(|f| !(f.scope_key == scope_key && f.path == path_str));
    if state.files_panel.favorites.len() != before {
        state.files_panel.favorites_dirty = true;
        clamp_favorites(state);
        return true;
    }
    false
}

/// 移除当前作用域收藏列表中第 `scoped_index` 项。
pub fn remove_favorite_at(state: &mut AppState, scoped_index: usize) -> bool {
    let scope_key = state.files_panel.scope.scope_key();
    let Some((path_str, _)) = state
        .files_panel
        .favorites
        .iter()
        .filter(|f| f.scope_key == scope_key)
        .nth(scoped_index)
        .map(|f| (f.path.clone(), f.name.clone()))
    else {
        return false;
    };
    let before = state.files_panel.favorites.len();
    state
        .files_panel
        .favorites
        .retain(|f| !(f.scope_key == scope_key && f.path == path_str));
    if state.files_panel.favorites.len() != before {
        state.files_panel.favorites_dirty = true;
        clamp_favorites(state);
        return true;
    }
    false
}

/// 双击或右键打开第 `scoped_index` 条收藏（目录直接跳转，文件打开只读预览）。
pub fn open_favorite(state: &mut AppState, scoped_index: usize) -> bool {
    let Some(record) = state
        .files_panel
        .scoped_favorites()
        .get(scoped_index)
        .cloned()
        .cloned()
    else {
        return false;
    };
    let style = state.files_panel.scope.path_style();
    let Some(parsed) = FilesPath::parse(&record.path, style) else {
        return false;
    };
    if record.is_dir {
        navigate_to(state, parsed)
    } else {
        open_preview(state, parsed, record.name, None)
    }
}

/// 打开第 `scoped_index` 条收藏所在的父目录。
pub fn open_favorite_parent(state: &mut AppState, scoped_index: usize) -> bool {
    let Some(record) = state
        .files_panel
        .scoped_favorites()
        .get(scoped_index)
        .cloned()
        .cloned()
    else {
        return false;
    };
    let style = state.files_panel.scope.path_style();
    let Some(parsed) = FilesPath::parse(&record.path, style) else {
        return false;
    };
    let target = parsed.parent().unwrap_or(parsed);
    navigate_to(state, target)
}

/// 复制第 `scoped_index` 条收藏的路径。
pub fn copy_favorite_path(state: &mut AppState, scoped_index: usize) -> bool {
    let Some(path) = state
        .files_panel
        .scoped_favorites()
        .get(scoped_index)
        .map(|f| f.path.clone())
    else {
        return false;
    };
    state.effects.push(Effect::CopyToClipboard {
        text: path,
        anchor: Some(state.prompt.id()),
    });
    true
}

/// 打开文件列表右键上下文菜单（完整只读操作集）。
pub fn open_context_menu(state: &mut AppState, anchor: (u16, u16)) {
    open_context_menu_with_selection(state, anchor, true);
}

/// 打开列表空白区右键上下文菜单：只作用于当前目录，不沿用旧选中项。
pub fn open_blank_list_context_menu(state: &mut AppState, anchor: (u16, u16)) {
    open_context_menu_with_selection(state, anchor, false);
}

fn open_context_menu_with_selection(state: &mut AppState, anchor: (u16, u16), use_selection: bool) {
    let selected = use_selection
        .then(|| state.files_panel.selected_target())
        .flatten();
    let has_item = selected.is_some();
    let target_path = selected
        .map(|(p, _, _, _)| p)
        .or_else(|| state.files_panel.current_dir.clone());
    let is_fav = target_path
        .as_ref()
        .is_some_and(|p| state.files_panel.is_favorited(p));

    let mut commands = Vec::new();
    if has_item {
        commands.push(MenuCommand::FilesOpen);
    }
    if target_path.is_some() {
        commands.push(if is_fav {
            MenuCommand::FilesRemoveFavorite
        } else {
            MenuCommand::FilesAddFavorite
        });
    }
    commands.push(MenuCommand::CopyPath);
    if has_item {
        commands.push(MenuCommand::FilesCopyName);
    }
    commands.push(MenuCommand::FilesRefresh);
    commands.push(if state.files_panel.show_hidden {
        MenuCommand::FilesHideHidden
    } else {
        MenuCommand::FilesShowHidden
    });

    state.overlay = Some(Overlay::Menu(Menu {
        target: OverlayTarget::FilesPanel,
        anchor,
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开收藏栏条目右键上下文菜单。
pub fn open_favorite_context_menu(state: &mut AppState, scoped_index: usize, anchor: (u16, u16)) {
    state.overlay = Some(Overlay::Menu(Menu {
        target: OverlayTarget::FilesFavorite {
            index: scoped_index,
        },
        anchor,
        commands: vec![
            MenuCommand::FilesOpen,
            MenuCommand::FilesOpenParent,
            MenuCommand::CopyPath,
            MenuCommand::FilesRemoveFavorite,
        ],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

fn clamp_favorites(state: &mut AppState) {
    let total = state.files_panel.scoped_favorites().len();
    if total == 0 {
        state.files_panel.favorites_selected = 0;
        state.files_panel.favorites_scroll = 0;
    } else {
        state.files_panel.favorites_selected = state.files_panel.favorites_selected.min(total - 1);
        state.files_panel.favorites_scroll = state.files_panel.favorites_scroll.min(total - 1);
    }
}
