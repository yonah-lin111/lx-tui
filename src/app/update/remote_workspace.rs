//! 远程工作区（Remote workspace）的创建、历史重开与配置热同步。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, Workspace, WorkspaceHistoryEntry, WorkspaceRemote, remote_workspace_key,
    unique_workspace_name,
};
use crate::app::toast::{Toast, ToastKind};
use crate::ui::text;

use super::editor::swap_display_prompt;
use super::selection::clear_selection;

/// 创建或切换激活指定 `host_id` 对应的远程工作区（1:1 主机绑定）：
/// - 若该主机已在 Active 列表打开，直接切换激活并退出 History 模式（D1 不重复创建）；
/// - 否则基于 `state.remote_config` 构造 `Workspace::single_remote`，写入持久化并打开。
pub fn create_remote_workspace(state: &mut AppState, host_id: &str) -> bool {
    if let Some(existing) = state.find_remote_workspace_index(host_id) {
        super::workspace::switch_workspace(state, existing);
        super::workspace_history::exit_workspace_history(state);
        clear_selection(state);
        super::focus::focus_panes(state);
        return true;
    }

    let Some(host) = state.remote_config.host(host_id) else {
        super::interaction::show_toast(
            state,
            Toast::new(
                ToastKind::Danger,
                text::REMOTE_HOST_NOT_FOUND,
                None,
                Instant::now(),
            ),
        );
        return false;
    };

    let display_target = host.display_target();
    let scope_key = remote_workspace_key(host_id);
    let saved_manual = state
        .workspace_history
        .entries
        .iter()
        .find(|entry| {
            entry.host_id() == Some(host_id)
                && entry.name_is_manual
                && !entry.name.trim().is_empty()
        })
        .map(|entry| entry.name.clone());
    let effective_base = saved_manual.as_deref().unwrap_or(&display_target);
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });

    let mut workspace = Workspace::single_remote(
        name,
        WorkspaceRemote {
            host_id: host_id.to_string(),
            display_target: display_target.clone(),
            scope_key: scope_key.clone(),
            host_available: true,
        },
    );
    workspace.name_is_manual = saved_manual.is_some();

    state.workspaces.push(workspace);
    let from = state.active_workspace;
    state.active_workspace = state.workspaces.len().saturating_sub(1);
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, state.active_workspace);
    }
    super::workspace_history::sync_active_order_to_history(state);

    state.effects.push(Effect::RecordWorkspace {
        path: scope_key.clone(),
        name: display_target,
    });
    state
        .effects
        .push(Effect::RestoreWorkspaceLayout { path: scope_key });

    super::workspace_history::exit_workspace_history(state);
    clear_selection(state);
    super::focus::focus_panes(state);
    super::chat::refresh_active_tab_lx_status(state);
    super::todo::sync_todo_scope_with_workspace(state, true);
    true
}

/// 从历史列表打开远程工作区；若对应主机已从 `config/remote.json` 删除，仍以失效态打开以保留旧 Prompt/Todo 查阅能力。
pub(crate) fn open_remote_workspace_from_history(
    state: &mut AppState,
    entry: &WorkspaceHistoryEntry,
) -> bool {
    let Some(host_id) = entry.host_id() else {
        return false;
    };

    let host_cfg = state.remote_config.host(host_id);
    let host_available = host_cfg.is_some();
    let display_target = host_cfg.map(|h| h.display_target()).unwrap_or_else(|| {
        if entry.name.trim().is_empty() {
            host_id.to_string()
        } else {
            entry.name.clone()
        }
    });
    let is_manual = entry.name_is_manual && !entry.name.trim().is_empty();
    let record_name = if is_manual {
        entry.name.clone()
    } else {
        display_target.clone()
    };

    if let Some(existing) = state.find_remote_workspace_index(host_id) {
        super::workspace::switch_workspace(state, existing);
        state.effects.push(Effect::RecordWorkspace {
            path: entry.path.clone(),
            name: record_name,
        });
        super::workspace_history::exit_workspace_history(state);
        super::focus::focus_panes(state);
        return true;
    }

    let effective_base = record_name.as_str();
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });

    let mut workspace = Workspace::single_remote(
        name,
        WorkspaceRemote {
            host_id: host_id.to_string(),
            display_target: display_target.clone(),
            scope_key: entry.path.clone(),
            host_available,
        },
    );
    workspace.name_is_manual = is_manual;

    state.workspaces.push(workspace);
    let from = state.active_workspace;
    state.active_workspace = state.workspaces.len().saturating_sub(1);
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, state.active_workspace);
    }

    super::workspace_history::sync_active_order_to_history(state);
    super::todo::sync_todo_scope_with_workspace(state, true);
    state.effects.push(Effect::RecordWorkspace {
        path: entry.path.clone(),
        name: record_name,
    });
    state.effects.push(Effect::RestoreWorkspaceLayout {
        path: entry.path.clone(),
    });
    clear_selection(state);
    super::workspace_history::exit_workspace_history(state);
    super::focus::focus_panes(state);
    super::chat::refresh_active_tab_lx_status(state);

    if !host_available {
        super::interaction::show_toast(
            state,
            Toast::new(
                ToastKind::Warning,
                text::REMOTE_HOST_NOT_FOUND,
                None,
                Instant::now(),
            ),
        );
    }
    true
}

/// 当 `config/remote.json` 热更新时，同步全部已打开 Remote workspace、所有窗格远程展示目标、
/// 历史列表条目、数据库默认名及打开中的弹窗候选。
pub fn sync_remote_workspaces_with_config(state: &mut AppState) -> bool {
    let mut changed = false;
    let mut synced_db_keys: HashSet<PathBuf> = HashSet::new();

    for idx in 0..state.workspaces.len() {
        let Some((host_id, scope_key)) = state.workspaces[idx]
            .remote
            .as_ref()
            .map(|r| (r.host_id.clone(), r.scope_key.clone()))
        else {
            continue;
        };
        let host_cfg = state.remote_config.host(&host_id);
        let next_available = host_cfg.is_some();
        let next_target = host_cfg.map(|h| h.display_target());
        let name_is_manual = state.workspaces[idx].name_is_manual;

        let next_unique_name = if !name_is_manual && let Some(target) = next_target.as_deref() {
            Some(unique_workspace_name(target, |candidate| {
                state
                    .workspaces
                    .iter()
                    .enumerate()
                    .any(|(other_idx, ws)| other_idx != idx && ws.name == candidate)
            }))
        } else {
            None
        };

        if let Some(remote) = state.workspaces[idx].remote.as_mut() {
            if remote.host_available != next_available {
                remote.host_available = next_available;
                changed = true;
            }
            if let Some(target) = next_target
                && remote.display_target != target
            {
                remote.display_target = target;
                changed = true;
            }
        }
        if let Some(next_name) = next_unique_name
            && state.workspaces[idx].name != next_name
        {
            state.workspaces[idx].name = next_name.clone();
            state.effects.push(Effect::RenameWorkspace {
                path: scope_key.clone(),
                name: next_name,
            });
            synced_db_keys.insert(scope_key);
            changed = true;
        }
    }

    for workspace in &mut state.workspaces {
        for tab in &mut workspace.tabs {
            for pane_id in tab.layout.pane_ids() {
                if let Some(pane_remote) =
                    tab.pane_mut(pane_id).and_then(|pane| pane.remote.as_mut())
                    && let Some(host) = state.remote_config.host(&pane_remote.host_id)
                {
                    let target = host.display_target();
                    if pane_remote.display_target != target {
                        pane_remote.display_target = target;
                        changed = true;
                    }
                }
            }
        }
    }

    let history_renames: Vec<(PathBuf, String)> = state
        .workspace_history
        .entries
        .iter()
        .filter_map(|entry| {
            if !entry.is_remote() || entry.name_is_manual || synced_db_keys.contains(&entry.path) {
                return None;
            }
            let host = entry
                .host_id()
                .and_then(|id| state.remote_config.host(id))?;
            let target = host.display_target();
            (entry.name != target).then(|| (entry.path.clone(), target))
        })
        .collect();
    changed |= state
        .workspace_history
        .refresh_remote_availability(&state.remote_config);
    for (path, name) in history_renames {
        state.effects.push(Effect::RenameWorkspace { path, name });
    }

    changed |= super::new_workspace::sync_new_workspace_remote_hosts(state);
    changed |= super::todo::refresh_move_todo_targets(state);
    changed
}
