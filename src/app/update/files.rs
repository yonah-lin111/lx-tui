//! 右侧 `Files` 面板纯状态更新（无 IO，产出 `pending_list` / `pending_preview` 与 `Effect::CopyText`）。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::files::{
    CachedFolder, FilePreviewState, FilesIoEvent, FilesListRequest, FilesPath, FilesPreviewRequest,
    FilesRow, FilesScope, FilesViewMode, FolderCacheKey, FolderStage, PreviewContent,
    compare_entries, decode_preview_bytes,
};
use crate::app::state::{AppState, FocusedContainer, RightTab};

/// 把键盘焦点交给右侧 `Files` 面板。
pub fn focus_files(state: &mut AppState) -> bool {
    state.set_focus(FocusedContainer::Files)
}

/// 同步当前激活工作区对应的文件浏览目标与目录记忆。
///
/// - 切走旧工作区时将当前路径写入 `workspace_memory`；
/// - 切入新工作区时优先恢复记忆路径，否则本地取 `workspace.cwd`，远端取激活窗格 `remote_cwd`（无则传 `None` 由远端解析 `$HOME`）；
/// - 仅当 `Files` 面板当前可见（或 `force_reload`）时立即发起加载，否则置 `dirty_on_show = true` 延迟到切入 Tab 时加载。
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
        // 保存旧工作区上次浏览路径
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
        state.files_panel.entries.clear();
        state.files_panel.filtered_indices.clear();
        state.files_panel.selected = 0;
        state.files_panel.scroll = 0;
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

/// 跳转到指定目录（清空搜索词、退出预览、优先命中 LRU 缓存）。
pub fn navigate_to(state: &mut AppState, dir: FilesPath) -> bool {
    state.files_panel.view_mode = FilesViewMode::List;
    state.files_panel.preview = None;
    state.files_panel.filter.clear();
    state.files_panel.filter.reset_history();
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

/// 激活当前选中行：`..` 返回上级，目录/驱动器进入子目录，普通文件打开只读预览。
pub fn activate_selected(state: &mut AppState) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return false;
    }
    let Some(row) = state.files_panel.selected_row() else {
        return false;
    };
    match row {
        FilesRow::Parent => go_parent(state),
        FilesRow::Entry(idx) => {
            let Some(entry) = state.files_panel.entries.get(idx).cloned() else {
                return false;
            };
            let Some(base) = state.files_panel.current_dir.clone() else {
                return false;
            };
            let target = base.join(&entry.name);
            if entry.kind.is_navigable_dir() {
                navigate_to(state, target)
            } else {
                open_preview(state, target, entry.name, entry.size)
            }
        }
        FilesRow::SearchHit(idx) => {
            let Some(hit) = state.files_panel.search_hits.get(idx).cloned() else {
                return false;
            };
            if hit.kind.is_navigable_dir() {
                navigate_to(state, hit.full_path)
            } else {
                open_preview(state, hit.full_path, hit.name, hit.size)
            }
        }
    }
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
    true
}

/// 移动选中行（支持 `Up`/`Down`/`PageUp`/`PageDown`），同步调整视口滚动。
pub fn move_selection(state: &mut AppState, delta: isize, page_rows: usize) -> bool {
    if state.files_panel.view_mode == FilesViewMode::Preview {
        return scroll_preview(state, delta, page_rows);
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
    use crate::app::files::{
        FILES_PATH_DEBOUNCE, FILES_RECURSIVE_DEBOUNCE, FilesSearchQuery,
    };
    state.files_panel.selected = 0;
    state.files_panel.scroll = 0;
    state.files_panel.recompute_filter();

    match state.files_panel.parsed_search_query() {
        FilesSearchQuery::Empty => {
            state.files_panel.clear_cross_dir_search();
        }
        FilesSearchQuery::PathBrowse { .. } => {
            state.files_panel.search_error = None;
            state.files_panel.recompute_search_filter();
            state.files_panel.search_debounce_at = Some(Instant::now() + FILES_PATH_DEBOUNCE);
        }
        FilesSearchQuery::Recursive { .. } => {
            state.files_panel.search_error = None;
            state.files_panel.recompute_search_filter();
            state.files_panel.search_debounce_at = Some(Instant::now() + FILES_RECURSIVE_DEBOUNCE);
        }
    }
    true
}

/// 跨目录搜索防抖到期：构造并排队 `FilesSearchRequest`。
pub fn fire_debounced_search(state: &mut AppState) -> bool {
    use crate::app::files::{
        FilesSearchQuery, FilesSearchRequest, FilesSearchRequestMode, choose_recursive_depth,
    };
    state.files_panel.search_debounce_at = None;
    let parsed = state.files_panel.parsed_search_query();
    let mode = match parsed {
        FilesSearchQuery::Empty => return false,
        FilesSearchQuery::PathBrowse {
            raw_dir,
            resolved_dir,
            ..
        } => {
            // 若目标目录与上次已解析目录一致且已有命中，无需重复发起 SSH/磁盘请求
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
        FilesSearchQuery::Recursive { query } => {
            let Some(root) = state.files_panel.current_dir.clone() else {
                return false;
            };
            let max_depth = choose_recursive_depth(&root);
            let _ = query;
            FilesSearchRequestMode::Recursive { root, max_depth }
        }
    };

    let ticket = state.files_panel.alloc_ticket();
    state.files_panel.active_search_ticket = ticket;
    state.files_panel.search_hits.clear();
    state.files_panel.filtered_search_indices.clear();
    state.files_panel.search_loading = true;
    state.files_panel.search_truncated = false;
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
        let base = state.files_panel.current_dir.as_ref()?;
        match state.files_panel.selected_row() {
            Some(FilesRow::Entry(idx)) => state
                .files_panel
                .entries
                .get(idx)
                .map(|e| base.join(&e.name)),
            _ => Some(base.clone()),
        }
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
                // 静默刷新失败时保留现有缓存视图，不清空列表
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

/// 发起目录加载：非强制时先查有界 LRU 缓存（命中立即渲染，过期则后台静默刷新）。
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
                // 缓存新鲜：递增 ticket 取消可能遗留的旧任务，不发新 I/O
                state.files_panel.active_list_ticket = state.files_panel.alloc_ticket();
                state.files_panel.pending_list = None;
                state.files_panel.silent_loading = false;
                state.files_panel.silent_buffer.clear();
                return;
            }
            // 缓存过期：保留当前展示并后台静默刷新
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

/// 打开右侧 `Files` 面板右键上下文菜单（Copy Path / Refresh / Show or Hide Hidden）。
pub fn open_context_menu(state: &mut AppState, anchor: (u16, u16)) {
    use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
    let hidden_cmd = if state.files_panel.show_hidden {
        MenuCommand::FilesHideHidden
    } else {
        MenuCommand::FilesShowHidden
    };
    state.overlay = Some(Overlay::Menu(Menu {
        target: OverlayTarget::FilesPanel,
        anchor,
        commands: vec![MenuCommand::CopyPath, MenuCommand::FilesRefresh, hidden_cmd],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// `RightTab::Files` 失活时是否处于可用状态辅助。
pub fn ensure_files_synced_on_tab_open(state: &mut AppState) {
    if state.right_tab == RightTab::Files {
        sync_active_workspace(state, false);
    }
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
            false
        }
        FilesCommand::ToggleHidden => toggle_hidden(state),
        FilesCommand::Refresh => refresh_current(state),
        FilesCommand::CopyPath => copy_path(state, None),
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
            let before = state.files_panel.filter.text().len();
            state.files_panel.filter.delete();
            if state.files_panel.filter.text().len() != before {
                return on_filter_changed(state);
            }
            false
        }
        FilesCommand::SearchLeft => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let c = state.files_panel.filter.cursor();
            if c > 0 {
                state.files_panel.filter.set_cursor(c - 1);
                return true;
            }
            false
        }
        FilesCommand::SearchRight => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let len = state.files_panel.filter.text().chars().count();
            let c = state.files_panel.filter.cursor();
            if c < len {
                state.files_panel.filter.set_cursor(c + 1);
                return true;
            }
            false
        }
        FilesCommand::SearchHome => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            if state.files_panel.filter.cursor() != 0 {
                state.files_panel.filter.set_cursor(0);
                return true;
            }
            false
        }
        FilesCommand::SearchEnd => {
            if state.files_panel.view_mode == FilesViewMode::Preview {
                return false;
            }
            let len = state.files_panel.filter.text().chars().count();
            if state.files_panel.filter.cursor() != len {
                state.files_panel.filter.set_cursor(len);
                return true;
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::files::{FileEntry, FileEntryKind};

    fn file(name: &str) -> FileEntry {
        FileEntry {
            name: name.to_string(),
            kind: FileEntryKind::File,
            size: Some(42),
            modified_secs: None,
            is_hidden: name.starts_with('.'),
            is_dummy: false,
        }
    }

    #[test]
    fn stale_ticket_events_are_ignored() {
        let mut state = AppState::demo();
        navigate_to(&mut state, FilesPath::Posix("/a".into()));
        let old_ticket = state.files_panel.active_list_ticket;
        navigate_to(&mut state, FilesPath::Posix("/b".into()));
        let new_ticket = state.files_panel.active_list_ticket;
        assert_ne!(old_ticket, new_ticket);

        // 旧 ticket 回投必须被忽略
        assert!(!apply_io_event(
            &mut state,
            FilesIoEvent::Part {
                ticket: old_ticket,
                entries: vec![file("old.rs")],
            }
        ));
        assert!(state.files_panel.entries.is_empty());

        // 新 ticket 正常写入并入 LRU
        assert!(apply_io_event(
            &mut state,
            FilesIoEvent::Part {
                ticket: new_ticket,
                entries: vec![file("new.rs")],
            }
        ));
        assert!(apply_io_event(
            &mut state,
            FilesIoEvent::Done {
                ticket: new_ticket,
                resolved_dir: FilesPath::Posix("/b".into()),
                truncated: false,
            }
        ));
        assert_eq!(state.files_panel.entries.len(), 1);
        assert_eq!(state.files_panel.entries[0].name, "new.rs");
        assert_eq!(state.files_panel.lru.len(), 1);
    }

    #[test]
    fn navigating_to_cached_dir_hits_lru_without_pending_io() {
        let mut state = AppState::demo();
        navigate_to(&mut state, FilesPath::Posix("/cached".into()));
        let ticket = state.files_panel.active_list_ticket;
        let _ = state.files_panel.take_pending_list();
        apply_io_event(
            &mut state,
            FilesIoEvent::Part {
                ticket,
                entries: vec![file("readme.md")],
            },
        );
        apply_io_event(
            &mut state,
            FilesIoEvent::Done {
                ticket,
                resolved_dir: FilesPath::Posix("/cached".into()),
                truncated: false,
            },
        );

        navigate_to(&mut state, FilesPath::Posix("/other".into()));
        let _ = state.files_panel.take_pending_list();
        navigate_to(&mut state, FilesPath::Posix("/cached".into()));
        assert!(state.files_panel.pending_list.is_none());
        assert_eq!(state.files_panel.entries.len(), 1);
        assert_eq!(state.files_panel.entries[0].name, "readme.md");
    }

    #[test]
    fn workspace_switch_preserves_memory_between_local_and_remote() {
        use crate::app::state::Workspace;
        use crate::app::state::workspace::WorkspaceRemote;
        use crate::config::remote::{RemoteAuthType, RemoteHostConfig, RemoteOs};

        let mut state = AppState::demo();
        state.remote_config.hosts.push(RemoteHostConfig {
            id: "windows-box".into(),
            name: "win-box".into(),
            os: Some(RemoteOs::Windows),
            ip: "127.0.0.1:22".into(),
            username: "tester".into(),
            auth_type: RemoteAuthType::Password,
            password: String::new(),
            private_key_path: String::new(),
            passphrase: String::new(),
            host_key_fingerprint: None,
        });
        state.workspaces.push(Workspace::single_remote(
            "win-box".into(),
            WorkspaceRemote {
                host_id: "windows-box".into(),
                display_target: "win-box".into(),
                scope_key: crate::app::state::workspace::remote_workspace_key("windows-box"),
                host_available: true,
            },
        ));
        state.right_tab = RightTab::Files;

        // 本地工作区浏览到 /tmp
        sync_active_workspace(&mut state, false);
        navigate_to(&mut state, FilesPath::Posix("/tmp".into()));
        let t1 = state.files_panel.active_list_ticket;
        apply_io_event(
            &mut state,
            FilesIoEvent::Done {
                ticket: t1,
                resolved_dir: FilesPath::Posix("/tmp".into()),
                truncated: false,
            },
        );

        // 切到远端 Windows 工作区
        crate::app::update::switch_workspace(&mut state, 1);
        assert!(matches!(
            state.files_panel.scope,
            FilesScope::Remote {
                os: Some(RemoteOs::Windows),
                ..
            }
        ));
        navigate_to(&mut state, FilesPath::Windows("D:/work".into()));
        let t2 = state.files_panel.active_list_ticket;
        apply_io_event(
            &mut state,
            FilesIoEvent::Done {
                ticket: t2,
                resolved_dir: FilesPath::Windows("D:/work".into()),
                truncated: false,
            },
        );

        // 切回本地工作区应恢复 /tmp
        crate::app::update::switch_workspace(&mut state, 0);
        assert_eq!(state.files_panel.scope, FilesScope::Local);
        assert_eq!(
            state.files_panel.current_dir,
            Some(FilesPath::Posix("/tmp".into()))
        );

        // 再切回远端工作区应恢复 D:/work
        crate::app::update::switch_workspace(&mut state, 1);
        assert_eq!(
            state.files_panel.current_dir,
            Some(FilesPath::Windows("D:/work".into()))
        );
    }

    #[test]
    fn keyboard_commands_filter_backspace_parent_and_copy_path() {
        use crate::input::files::FilesCommand;

        let mut state = AppState::demo();
        state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah".into()));
        state.files_panel.entries = vec![file("alpha.rs"), file(".env")];
        state.files_panel.recompute_filter();

        // 输入搜索词过滤
        assert!(handle_command(
            &mut state,
            FilesCommand::SearchInput('a'),
            10
        ));
        assert_eq!(state.files_panel.filter.text(), "a");
        assert_eq!(state.files_panel.filtered_indices.len(), 1);

        // Backspace 先删搜索词，不跳父目录
        assert!(handle_command(&mut state, FilesCommand::Backspace, 10));
        assert!(state.files_panel.filter.text().is_empty());
        assert_eq!(
            state.files_panel.current_dir,
            Some(FilesPath::Posix("/Users/yonah".into()))
        );

        // 搜索词为空时再按 Backspace 返回父目录
        assert!(handle_command(&mut state, FilesCommand::Backspace, 10));
        assert_eq!(
            state.files_panel.current_dir,
            Some(FilesPath::Posix("/Users".into()))
        );

        // CopyPath 产出 CopyToClipboard 效应
        state.effects.clear();
        assert!(handle_command(&mut state, FilesCommand::CopyPath, 10));
        assert!(matches!(
            state.effects.last(),
            Some(Effect::CopyToClipboard { text, .. }) if text == "/Users"
        ));
    }
}
