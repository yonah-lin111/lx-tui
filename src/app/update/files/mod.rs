//! 右侧 `Files` 面板纯状态更新（无 IO，产出 `pending_list` / `pending_preview` / `pending_search` 与 `Effect::CopyToClipboard`）。

mod favorites;

#[cfg(test)]
mod tests;

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::files::{
    CachedFolder, FILES_PATH_DEBOUNCE, FILES_RECURSIVE_DEBOUNCE, FilePreviewState, FilesIoEvent,
    FilesListRequest, FilesPath, FilesPreviewRequest, FilesRow, FilesScope, FilesSearchQuery,
    FilesSearchRequest, FilesSearchRequestMode, FilesSubFocus, FilesViewMode, FolderCacheKey,
    FolderStage, PreviewContent, choose_recursive_depth, compare_entries, decode_preview_bytes,
};
use crate::app::state::{AppState, FocusedContainer, RightTab};

pub use favorites::{
    add_selected_to_favorites, close_favorites_drawer, copy_favorite_path,
    move_favorites_selection, open_blank_list_context_menu, open_context_menu, open_favorite,
    open_favorite_context_menu, open_favorite_parent, remove_favorite_at,
    remove_selected_from_favorites, scroll_favorites_viewport, set_sub_focus,
    toggle_favorites_drawer,
};

/// 把键盘焦点交给右侧 `Files` 面板。
pub fn focus_files(state: &mut AppState) -> bool {
    state.set_focus(FocusedContainer::Files)
}

/// 同步当前激活工作区对应的文件浏览目标与目录记忆。
pub fn sync_active_workspace(state: &mut AppState, force_reload: bool) -> bool {
    let ws = state.active_workspace();
    let ws_key = ws
        .persistence_key()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("ws-idx:{}", state.active_workspace));

    let (new_scope, fallback_dir) = if let Some(remote) = ws.remote.as_ref() {
        let host_cfg = state.remote_config.host(&remote.host_id);
        let os = host_cfg.and_then(|h| h.os);
        let display_target = host_cfg
            .map(|h| h.display_target())
            .unwrap_or_else(|| remote.display_target.clone());
        let scope = FilesScope::Remote {
            host_id: remote.host_id.clone(),
            os,
            display_target,
        };
        let remote_cwd = state
            .active_pane()
            .and_then(|p| p.remote.as_ref())
            .and_then(|r| r.remote_cwd.as_deref())
            .and_then(|raw| FilesPath::parse(raw, scope.path_style()));
        (scope, remote_cwd)
    } else {
        let scope = FilesScope::Local;
        let local_cwd = state
            .active_terminal_cwd()
            .or_else(|| ws.cwd.clone())
            .and_then(|p| FilesPath::parse(&p.to_string_lossy(), scope.path_style()));
        (scope, local_cwd)
    };

    let same_workspace = state.files_panel.workspace_key.as_deref() == Some(ws_key.as_str())
        && state.files_panel.scope == new_scope;

    if !same_workspace {
        if let (Some(old_key), Some(old_dir)) = (
            state.files_panel.workspace_key.clone(),
            state.files_panel.current_dir.clone(),
        ) {
            state.files_panel.workspace_memory.insert(old_key, old_dir);
        }
        state.files_panel.workspace_key = Some(ws_key.clone());
        state.files_panel.scope = new_scope;
        state.files_panel.view_mode = FilesViewMode::List;
        state.files_panel.preview = None;
        state.files_panel.filter.clear();
        state.files_panel.filter.reset_history();
        state.files_panel.clear_cross_dir_search();
        // 切换工作区后丢弃上一作用域仍在途的列表/预览任务。
        state.files_panel.pending_list = None;
        state.files_panel.active_list_ticket = state.files_panel.alloc_ticket();
        state.files_panel.pending_preview = None;
        state.files_panel.active_preview_ticket = state.files_panel.alloc_ticket();
        state.files_panel.entries.clear();
        state.files_panel.silent_buffer.clear();
        state.files_panel.silent_loading = false;
        state.files_panel.filtered_indices.clear();
        state.files_panel.selected = 0;
        state.files_panel.scroll = 0;
        state.files_panel.favorites_selected = 0;
        state.files_panel.favorites_scroll = 0;
        state.files_panel.stage = FolderStage::Idle;
        state.files_panel.dirty_on_show = true;
    }

    let visible = state.files_panel_visible();
    if !visible && !force_reload {
        return !same_workspace;
    }

    if !force_reload
        && !state.files_panel.dirty_on_show
        && state.files_panel.stage != FolderStage::Idle
    {
        return false;
    }

    state.files_panel.dirty_on_show = false;
    let target_dir = state
        .files_panel
        .workspace_memory
        .get(&ws_key)
        .cloned()
        .or(fallback_dir);

    request_load_dir(state, target_dir, false);
    true
}

/// 跳转到指定目录（清空搜索词与跨目录命中、退出预览、优先命中 LRU 缓存）。
pub fn navigate_to(state: &mut AppState, dir: FilesPath) -> bool {
    state.files_panel.view_mode = FilesViewMode::List;
    state.files_panel.sub_focus = FilesSubFocus::List;
    state.files_panel.preview = None;
    state.files_panel.pending_preview = None;
    state.files_panel.active_preview_ticket = state.files_panel.alloc_ticket();
    state.files_panel.filter.clear();
    state.files_panel.filter.reset_history();
    state.files_panel.clear_cross_dir_search();
    state.files_panel.selected = 0;
    state.files_panel.scroll = 0;
    state.files_panel.hover = None;
    request_load_dir(state, Some(dir), false);
    true
}

/// 返回上级目录（POSIX `/` 或 `WindowsDrives` 顶层根时无操作）。
pub fn go_parent(state: &mut AppState) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return close_preview(state);
    }
    let Some(parent) = state
        .files_panel
        .current_dir
        .as_ref()
        .and_then(FilesPath::parent)
    else {
        return false;
    };
    navigate_to(state, parent)
}

/// 激活当前子焦点下的选中项（收藏栏打开当前收藏；列表打开选中项或执行路径快捷跳转）。
pub fn activate_selected(state: &mut AppState) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return false;
    }
    if state.files_panel.favorites_open && state.files_panel.sub_focus == FilesSubFocus::Favorites {
        let idx = state.files_panel.favorites_selected;
        return open_favorite(state, idx);
    }
    activate_list_selected(state)
}

/// 激活文件列表当前选中项；若处于路径输入模式且无选中命中（或输入精确目录），直接快捷跳转到该路径。
pub fn activate_list_selected(state: &mut AppState) -> bool {
    if let Some(row) = state.files_panel.selected_row() {
        match row {
            FilesRow::Parent => return go_parent(state),
            FilesRow::Entry(idx) => {
                let Some(entry) = state.files_panel.entries.get(idx).cloned() else {
                    return false;
                };
                let Some(base) = state.files_panel.current_dir.clone() else {
                    return false;
                };
                let target = base.join(&entry.name);
                return if entry.kind.is_navigable_dir() {
                    navigate_to(state, target)
                } else {
                    open_preview(state, target, entry.name, entry.size)
                };
            }
            FilesRow::SearchHit(idx) => {
                let Some(hit) = state.files_panel.search_hits.get(idx).cloned() else {
                    return false;
                };
                return if hit.kind.is_navigable_dir() {
                    navigate_to(state, hit.full_path)
                } else {
                    open_preview(state, hit.full_path, hit.name, hit.size)
                };
            }
        }
    }

    // 无列表命中项时，若顶部搜索框输入的是路径（如 `/etc`、`~/projects`、`C:\Users`），直接快捷跳转！
    if let FilesSearchQuery::PathBrowse {
        exact_target_raw,
        exact_target_path,
        resolved_dir,
        ..
    } = state.files_panel.parsed_search_query()
    {
        if let Some(target) = exact_target_path.or(resolved_dir) {
            return navigate_to(state, target);
        }
        // `~` 或 `~/...` 在本机直接展开跳转；远端传入 `None`（若仅 `~`）或等待已解析目录
        if exact_target_raw == "~" {
            state.files_panel.view_mode = FilesViewMode::List;
            state.files_panel.sub_focus = FilesSubFocus::List;
            state.files_panel.filter.clear();
            state.files_panel.clear_cross_dir_search();
            request_load_dir(state, None, false);
            return true;
        }
        if !state.files_panel.scope.is_remote()
            && let Some(Ok(expanded)) = crate::platform::expand_tilde_path(&exact_target_raw)
            && let Some(parsed) = FilesPath::parse(
                &expanded.to_string_lossy(),
                state.files_panel.scope.path_style(),
            )
        {
            return navigate_to(state, parsed);
        }
        if let Some(resolved) = state.files_panel.search_resolved_dir.clone() {
            return navigate_to(state, resolved);
        }
    }
    false
}

/// 打开指定文件的只读预览（64 KiB 硬上限）。
pub fn open_preview(
    state: &mut AppState,
    path: FilesPath,
    file_name: String,
    size: Option<u64>,
) -> bool {
    let ticket = state.files_panel.alloc_ticket();
    state.files_panel.active_preview_ticket = ticket;
    state.files_panel.view_mode = FilesViewMode::Preview;
    state.files_panel.preview = Some(FilePreviewState::loading(
        path.clone(),
        file_name.clone(),
        size,
        ticket,
    ));
    state.files_panel.pending_preview = Some(FilesPreviewRequest {
        ticket,
        scope: state.files_panel.scope.clone(),
        path,
        file_name,
        size,
    });
    true
}

/// 关闭预览返回目录列表（保留原目录选中行与滚动位置）。
pub fn close_preview(state: &mut AppState) -> bool {
    if state.files_panel.view_mode != FilesViewMode::Preview {
        return false;
    }
    state.files_panel.view_mode = FilesViewMode::List;
    state.files_panel.preview = None;
    state.files_panel.pending_preview = None;
    state.files_panel.active_preview_ticket = state.files_panel.alloc_ticket();
    true
}

/// 强制刷新当前目录（失效当前目录 LRU 缓存并重新流式加载）。
pub fn refresh_current(state: &mut AppState) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        if let Some(prev) = state.files_panel.preview.clone() {
            return open_preview(state, prev.path, prev.file_name, prev.size);
        }
        return false;
    }
    let dir = state.files_panel.current_dir.clone();
    if let Some(d) = dir.as_ref() {
        let key = FolderCacheKey::new(state.files_panel.scope.scope_key(), d.clone());
        state.files_panel.lru.invalidate(&key);
    }
    request_load_dir(state, dir, true);
    true
}

/// 切换隐藏文件显示开关（默认隐藏点文件与 Windows `Hidden` 项）。
pub fn toggle_hidden(state: &mut AppState) -> bool {
    state.files_panel.show_hidden = !state.files_panel.show_hidden;
    state.files_panel.recompute_filter();
    state.files_panel.recompute_search_filter();
    true
}

/// 移动选中行（按当前子焦点分发到列表、预览或底部收藏栏）。
pub fn move_selection(state: &mut AppState, delta: isize, page_rows: usize) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return scroll_preview(state, delta, page_rows);
    }
    if state.files_panel.favorites_open && state.files_panel.sub_focus == FilesSubFocus::Favorites {
        let favorites_rows = favorites_drawer_rows(state, page_rows);
        return move_favorites_selection(state, delta, favorites_rows);
    }
    let total = state.files_panel.visible_row_count();
    if total == 0 {
        return false;
    }
    let next = (state.files_panel.selected as isize + delta)
        .clamp(0, total.saturating_sub(1) as isize) as usize;
    if next == state.files_panel.selected {
        return false;
    }
    state.files_panel.selected = next;
    ensure_selected_visible(state, page_rows.max(1));
    true
}

/// 选中列表首行或末行。
pub fn select_edge(state: &mut AppState, end: bool, page_rows: usize) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        let Some(preview) = state.files_panel.preview.as_mut() else {
            return false;
        };
        let max_scroll = preview.total_lines().saturating_sub(page_rows.max(1));
        let target = if end { max_scroll } else { 0 };
        if preview.scroll == target {
            return false;
        }
        preview.scroll = target;
        return true;
    }
    if state.files_panel.favorites_open && state.files_panel.sub_focus == FilesSubFocus::Favorites {
        let total = state.files_panel.scoped_favorites().len();
        if total == 0 {
            return false;
        }
        let target = if end { total - 1 } else { 0 };
        let rows = favorites_drawer_rows(state, page_rows);
        let scroll = if end {
            total.saturating_sub(rows.max(1))
        } else {
            0
        };
        if state.files_panel.favorites_selected == target
            && state.files_panel.favorites_scroll == scroll
        {
            return false;
        }
        state.files_panel.favorites_selected = target;
        state.files_panel.favorites_scroll = scroll;
        return true;
    }
    let total = state.files_panel.visible_row_count();
    if total == 0 {
        return false;
    }
    let target = if end { total - 1 } else { 0 };
    if state.files_panel.selected == target {
        return false;
    }
    state.files_panel.selected = target;
    ensure_selected_visible(state, page_rows.max(1));
    true
}

/// 仅滚动列表视口（鼠标滚轮用，不改变选中行）。
pub fn scroll_list_viewport(state: &mut AppState, delta: isize, visible_rows: usize) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return scroll_preview(state, delta, visible_rows);
    }
    let total = state.files_panel.visible_row_count();
    let max_scroll = total.saturating_sub(visible_rows.max(1));
    let next = (state.files_panel.scroll as isize + delta).clamp(0, max_scroll as isize) as usize;
    if next == state.files_panel.scroll {
        return false;
    }
    state.files_panel.scroll = next;
    true
}

/// 滚动预览正文视口。
pub fn scroll_preview(state: &mut AppState, delta: isize, visible_rows: usize) -> bool {
    let Some(preview) = state.files_panel.preview.as_mut() else {
        return false;
    };
    let max_scroll = preview.total_lines().saturating_sub(visible_rows.max(1));
    let next = (preview.scroll as isize + delta).clamp(0, max_scroll as isize) as usize;
    if next == preview.scroll {
        return false;
    }
    preview.scroll = next;
    true
}

/// 与 `compute_list_layout` 同口径推导底部收藏抽屉可见内容行数。
/// `page_rows` 为右侧容器整体列表页高（`inner.height - 5`），抽屉最多 6 行且为列表保留至少 3 行。
fn favorites_drawer_rows(state: &AppState, page_rows: usize) -> usize {
    let count = state.files_panel.scoped_favorites().len().max(1);
    let max_body = page_rows.saturating_sub(4).clamp(1, 6);
    count.min(max_body)
}

/// 确保当前选中行落在可见视口 `[scroll, scroll + visible_rows)` 内。
pub fn ensure_selected_visible(state: &mut AppState, visible_rows: usize) {
    let visible = visible_rows.max(1);
    if state.files_panel.selected < state.files_panel.scroll {
        state.files_panel.scroll = state.files_panel.selected;
    } else if state.files_panel.selected >= state.files_panel.scroll + visible {
        state.files_panel.scroll = state.files_panel.selected + 1 - visible;
    }
}

/// 顶部模糊搜索框输入变更后重算过滤并按需安排跨目录搜索防抖。
pub fn on_filter_changed(state: &mut AppState) -> bool {
    state.files_panel.sub_focus = FilesSubFocus::List;
    state.files_panel.selected = 0;
    state.files_panel.scroll = 0;
    state.files_panel.recompute_filter();

    match state.files_panel.parsed_search_query() {
        FilesSearchQuery::Empty => {
            state.files_panel.clear_cross_dir_search();
        }
        FilesSearchQuery::PathBrowse {
            raw_dir,
            resolved_dir,
            ..
        } => {
            let key = resolved_dir
                .as_ref()
                .and_then(FilesPath::as_native_str)
                .unwrap_or(raw_dir);
            if state.files_panel.search_root_key.as_deref() != Some(key.as_str()) {
                state.files_panel.discard_cross_dir_search_results();
            }
            state.files_panel.search_error = None;
            state.files_panel.recompute_search_filter();
            state.files_panel.search_debounce_at = Some(Instant::now() + FILES_PATH_DEBOUNCE);
        }
        FilesSearchQuery::Recursive { .. } => {
            let key = state
                .files_panel
                .current_dir
                .as_ref()
                .map(FilesPath::display);
            if key.is_some() && state.files_panel.search_root_key.as_deref() != key.as_deref() {
                state.files_panel.discard_cross_dir_search_results();
            }
            state.files_panel.search_error = None;
            state.files_panel.recompute_search_filter();
            state.files_panel.search_debounce_at = Some(Instant::now() + FILES_RECURSIVE_DEBOUNCE);
        }
    }
    true
}

/// 跨目录搜索防抖到期：构造并排队 `FilesSearchRequest`。
pub fn fire_debounced_search(state: &mut AppState) -> bool {
    state.files_panel.search_debounce_at = None;
    let parsed = state.files_panel.parsed_search_query();
    let mode = match parsed {
        FilesSearchQuery::Empty => return false,
        FilesSearchQuery::PathBrowse {
            raw_dir,
            resolved_dir,
            ..
        } => {
            if resolved_dir.is_some()
                && state.files_panel.search_resolved_dir == resolved_dir
                && !state.files_panel.search_hits.is_empty()
                && !state.files_panel.search_loading
            {
                state.files_panel.recompute_search_filter();
                return true;
            }
            FilesSearchRequestMode::PathBrowse {
                raw_dir,
                resolved_dir,
            }
        }
        FilesSearchQuery::Recursive { .. } => {
            let Some(root) = state.files_panel.current_dir.clone() else {
                return false;
            };
            let max_depth = choose_recursive_depth(&root);
            FilesSearchRequestMode::Recursive { root, max_depth }
        }
    };

    let search_key = match &mode {
        FilesSearchRequestMode::PathBrowse {
            raw_dir,
            resolved_dir,
        } => resolved_dir
            .as_ref()
            .and_then(FilesPath::as_native_str)
            .unwrap_or_else(|| raw_dir.clone()),
        FilesSearchRequestMode::Recursive { root, .. } => root.display(),
    };
    let ticket = state.files_panel.alloc_ticket();
    state.files_panel.active_search_ticket = ticket;
    state.files_panel.search_hits.clear();
    state.files_panel.filtered_search_indices.clear();
    state.files_panel.search_loading = true;
    state.files_panel.search_truncated = false;
    state.files_panel.search_root_key = Some(search_key);
    state.files_panel.search_error = None;
    let include_hidden =
        state.files_panel.show_hidden || state.files_panel.filter.text().trim().starts_with('.');
    state.files_panel.pending_search = Some(FilesSearchRequest {
        ticket,
        scope: state.files_panel.scope.clone(),
        mode,
        include_hidden,
    });
    true
}

/// 复制指定路径（或当前选中条目/当前目录/预览文件路径）到剪贴板并弹出右栏 Toast。
pub fn copy_path(state: &mut AppState, explicit: Option<FilesPath>) -> bool {
    let target = explicit.or_else(|| {
        if state.files_panel.view_mode == FilesViewMode::Preview {
            return state.files_panel.preview.as_ref().map(|p| p.path.clone());
        }
        if let Some((path, _, _, _)) = state.files_panel.selected_target() {
            return Some(path);
        }
        state.files_panel.current_dir.clone()
    });
    let Some(path) = target else {
        return false;
    };
    state.effects.push(Effect::CopyToClipboard {
        text: path.display(),
        anchor: Some(state.prompt.id()),
    });
    true
}

/// 复制当前选中条目的文件/目录名到剪贴板。
pub fn copy_selected_name(state: &mut AppState) -> bool {
    let Some((_, name, _, _)) = state.files_panel.selected_target() else {
        return false;
    };
    state.effects.push(Effect::CopyToClipboard {
        text: name,
        anchor: Some(state.prompt.id()),
    });
    true
}

/// 处理后台 I/O 事件回投；过期 `ticket` 一律静默丢弃。
pub fn apply_io_event(state: &mut AppState, event: FilesIoEvent) -> bool {
    match event {
        FilesIoEvent::Resolved { ticket, dir } => {
            if ticket != state.files_panel.active_list_ticket {
                return false;
            }
            state.files_panel.current_dir = Some(dir.clone());
            if let Some(key) = state.files_panel.workspace_key.clone() {
                state.files_panel.workspace_memory.insert(key, dir);
            }
            true
        }
        FilesIoEvent::Part { ticket, entries } => {
            if ticket != state.files_panel.active_list_ticket {
                return false;
            }
            if state.files_panel.silent_loading {
                state.files_panel.silent_buffer.extend(entries);
                return false;
            }
            state.files_panel.entries.extend(entries);
            state.files_panel.entries.sort_by(compare_entries);
            state.files_panel.recompute_filter();
            true
        }
        FilesIoEvent::Done {
            ticket,
            resolved_dir,
            truncated,
        } => {
            if ticket != state.files_panel.active_list_ticket {
                return false;
            }
            if state.files_panel.silent_loading {
                let mut fresh = std::mem::take(&mut state.files_panel.silent_buffer);
                fresh.sort_by(compare_entries);
                state.files_panel.entries = fresh;
                state.files_panel.silent_loading = false;
            }
            state.files_panel.current_dir = Some(resolved_dir.clone());
            state.files_panel.stage = FolderStage::Loaded { truncated };
            state.files_panel.recompute_filter();
            if let Some(key) = state.files_panel.workspace_key.clone() {
                state
                    .files_panel
                    .workspace_memory
                    .insert(key, resolved_dir.clone());
            }
            let cache_key = FolderCacheKey::new(state.files_panel.scope.scope_key(), resolved_dir);
            state.files_panel.lru.insert(
                cache_key,
                CachedFolder {
                    entries: state.files_panel.entries.clone(),
                    truncated,
                    cached_at: Instant::now(),
                },
            );
            true
        }
        FilesIoEvent::Fail { ticket, error } => {
            if ticket != state.files_panel.active_list_ticket {
                return false;
            }
            if state.files_panel.silent_loading {
                state.files_panel.silent_buffer.clear();
                state.files_panel.silent_loading = false;
                return false;
            }
            state.files_panel.stage = FolderStage::Failed(error);
            true
        }
        FilesIoEvent::PreviewReady {
            ticket,
            bytes,
            size,
        } => {
            if ticket != state.files_panel.active_preview_ticket {
                return false;
            }
            let Some(preview) = state.files_panel.preview.as_mut() else {
                return false;
            };
            preview.size = size.or(preview.size);
            preview.content = decode_preview_bytes(&bytes, preview.size, &preview.file_name);
            preview.scroll = 0;
            true
        }
        FilesIoEvent::PreviewFail { ticket, error } => {
            if ticket != state.files_panel.active_preview_ticket {
                return false;
            }
            let Some(preview) = state.files_panel.preview.as_mut() else {
                return false;
            };
            preview.content = PreviewContent::Failed(error);
            true
        }
        FilesIoEvent::SearchPart { ticket, hits } => {
            if ticket != state.files_panel.active_search_ticket {
                return false;
            }
            state.files_panel.search_hits.extend(hits);
            state.files_panel.recompute_search_filter();
            true
        }
        FilesIoEvent::SearchDone {
            ticket,
            resolved_dir,
            truncated,
        } => {
            if ticket != state.files_panel.active_search_ticket {
                return false;
            }
            state.files_panel.search_loading = false;
            state.files_panel.search_resolved_dir = resolved_dir;
            state.files_panel.search_truncated = truncated;
            state.files_panel.recompute_search_filter();
            true
        }
        FilesIoEvent::SearchFail { ticket, error } => {
            if ticket != state.files_panel.active_search_ticket {
                return false;
            }
            state.files_panel.search_loading = false;
            state.files_panel.search_error = Some(error);
            true
        }
    }
}

/// 发起目录加载：非强制时先查有界 LRU 缓存。
fn request_load_dir(state: &mut AppState, dir: Option<FilesPath>, force_reload: bool) {
    let scope = state.files_panel.scope.clone();
    let scope_key = scope.scope_key();

    if !force_reload && let Some(target_dir) = dir.clone() {
        let key = FolderCacheKey::new(scope_key.clone(), target_dir.clone());
        if let Some(cached) = state.files_panel.lru.get(&key).cloned() {
            let stale = cached.is_stale();
            state.files_panel.current_dir = Some(target_dir.clone());
            state.files_panel.entries = cached.entries;
            state.files_panel.stage = FolderStage::Loaded {
                truncated: cached.truncated,
            };
            state.files_panel.recompute_filter();
            if let Some(ws_key) = state.files_panel.workspace_key.clone() {
                state
                    .files_panel
                    .workspace_memory
                    .insert(ws_key, target_dir.clone());
            }
            if !stale {
                state.files_panel.active_list_ticket = state.files_panel.alloc_ticket();
                state.files_panel.pending_list = None;
                state.files_panel.silent_loading = false;
                state.files_panel.silent_buffer.clear();
                return;
            }
            let ticket = state.files_panel.alloc_ticket();
            state.files_panel.active_list_ticket = ticket;
            state.files_panel.silent_loading = true;
            state.files_panel.silent_buffer.clear();
            state.files_panel.pending_list = Some(FilesListRequest {
                ticket,
                scope,
                dir: Some(target_dir),
                silent: true,
            });
            return;
        }
    }

    let ticket = state.files_panel.alloc_ticket();
    state.files_panel.active_list_ticket = ticket;
    state.files_panel.silent_loading = false;
    state.files_panel.silent_buffer.clear();
    if let Some(target_dir) = dir.clone() {
        state.files_panel.current_dir = Some(target_dir);
    }
    state.files_panel.entries.clear();
    state.files_panel.filtered_indices.clear();
    state.files_panel.selected = 0;
    state.files_panel.scroll = 0;
    state.files_panel.stage = FolderStage::Loading { ticket };
    state.files_panel.pending_list = Some(FilesListRequest {
        ticket,
        scope,
        dir,
        silent: false,
    });
}

/// `RightTab::Files` 失活时是否处于可用状态辅助。
pub fn ensure_files_synced_on_tab_open(state: &mut AppState) {
    if state.right_tab == RightTab::Files {
        sync_active_workspace(state, false);
    }
}

/// 将终端粘贴文本写入 `Files` 顶部过滤/路径输入框（列表模式下生效，预览模式吞掉）。
pub fn paste_filter(state: &mut AppState, text: &str) -> bool {
    if state.files_panel.view_mode != FilesViewMode::List {
        return false;
    }
    if state.files_panel.filter.insert_str(text) {
        return on_filter_changed(state);
    }
    false
}

/// 分派 `FocusedContainer::Files` 的键盘命令。
pub fn handle_command(
    state: &mut AppState,
    cmd: crate::input::files::FilesCommand,
    page_rows: usize,
) -> bool {
    use crate::input::files::FilesCommand;
    match cmd {
        FilesCommand::Move(delta) => move_selection(state, delta, page_rows),
        FilesCommand::Page(dir) => {
            let step = (page_rows.max(1) as isize).saturating_mul(dir);
            move_selection(state, step, page_rows)
        }
        FilesCommand::Home => select_edge(state, false, page_rows),
        FilesCommand::End => select_edge(state, true, page_rows),
        FilesCommand::Activate => activate_selected(state),
        FilesCommand::GoParent => go_parent(state),
        FilesCommand::Backspace => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return close_preview(state);
            }
            if !state.files_panel.filter.text().is_empty() {
                state.files_panel.filter.backspace();
                return on_filter_changed(state);
            }
            go_parent(state)
        }
        FilesCommand::Escape => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return close_preview(state);
            }
            if !state.files_panel.filter.text().is_empty() {
                state.files_panel.filter.clear();
                return on_filter_changed(state);
            }
            if state.files_panel.favorites_open {
                return close_favorites_drawer(state);
            }
            false
        }
        FilesCommand::ToggleHidden => toggle_hidden(state),
        FilesCommand::ToggleFavorites => toggle_favorites_drawer(state),
        FilesCommand::Refresh => refresh_current(state),
        FilesCommand::CopyOrClear => {
            // 方案 A：有选区复制搜索框选区 → 无选区且有搜索词清空 → 搜索框为空复制当前文件路径
            if state.files_panel.view_mode == FilesViewMode::List {
                if let Some(selected) = state.files_panel.filter.selected_text() {
                    state.effects.push(Effect::CopyToClipboard {
                        text: selected,
                        anchor: Some(state.prompt.id()),
                    });
                    return true;
                }
                if !state.files_panel.filter.text().is_empty() {
                    state.files_panel.filter.clear();
                    return on_filter_changed(state);
                }
            }
            copy_path(state, None)
        }
        FilesCommand::SearchCut => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let Some(cut) = state.files_panel.filter.cut_selected() else {
                return false;
            };
            state.effects.push(Effect::CopyToClipboard {
                text: cut,
                anchor: Some(state.prompt.id()),
            });
            on_filter_changed(state)
        }
        FilesCommand::SearchInput(ch) => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.insert_char(ch);
            on_filter_changed(state)
        }
        FilesCommand::SearchDelete => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let before = state.files_panel.filter.text().to_string();
            state.files_panel.filter.delete();
            if state.files_panel.filter.text() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchLeft => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_left();
            true
        }
        FilesCommand::SearchRight => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_right();
            true
        }
        FilesCommand::SearchHome => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_home();
            true
        }
        FilesCommand::SearchEnd => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_end();
            true
        }
        FilesCommand::SearchSelectAll => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.select_all();
            true
        }
        FilesCommand::SearchWordLeft => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_word_left();
            true
        }
        FilesCommand::SearchWordRight => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            state.files_panel.filter.move_word_right();
            true
        }
        FilesCommand::SearchDeleteToLineStart => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let before = state.files_panel.filter.text().to_string();
            state.files_panel.filter.delete_to_line_start();
            if state.files_panel.filter.text() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchDeleteToLineEnd => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let before = state.files_panel.filter.text().to_string();
            state.files_panel.filter.delete_to_line_end();
            if state.files_panel.filter.text() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchDeleteWordBackward => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let before = state.files_panel.filter.text().to_string();
            state.files_panel.filter.delete_word_backward();
            if state.files_panel.filter.text() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchDeleteWordForward => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let before = state.files_panel.filter.text().to_string();
            state.files_panel.filter.delete_word_forward();
            if state.files_panel.filter.text() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchUndo => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            if state.files_panel.filter.undo() {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchRedo => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            if state.files_panel.filter.redo() {
                return on_filter_changed(state);
            }
            false
        }
    }
}
