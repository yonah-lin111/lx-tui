//! 侧栏 WS 活跃工作区列表、Git 分组展示/折叠开关的启动恢复与增量持久化同步。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::app::state::{
    AppState, PromptDraft, Workspace, WorkspaceGit, WorkspaceRemote, home_dir,
    is_remote_workspace_key, parse_remote_workspace_key, unique_workspace_name, workspace_label,
};
use crate::app::update;
use crate::config::remote::RemoteHostConfig;

use super::Persistence;
use super::layout::canonical_path;

impl Persistence {
    /// 启动时恢复上次在开的工作区列表、激活项、Git 分组开关与各自布局；
    /// 仅当前激活工作区立即开启 PTY，其余后台工作区保持 `pty_active = false` 等首次切入时懒启动。
    pub fn restore_active_workspaces(&mut self, state: &mut AppState) -> bool {
        let Some(persisted) = self.with_db(|db| db.load_active_workspaces()) else {
            return self.restore_initial_only(state);
        };
        if persisted.open.is_empty() {
            return self.restore_initial_only(state);
        }

        let startup_cwd = state
            .workspaces
            .first()
            .and_then(|ws| ws.cwd.as_deref())
            .map(canonical_path);
        let startup_name = state
            .workspaces
            .first()
            .map(|ws| ws.name.clone())
            .unwrap_or_else(|| "workspace".to_string());

        let home = home_dir();
        let mut restored: Vec<Workspace> = Vec::with_capacity(persisted.open.len() + 1);
        let mut saved_active_idx: Option<usize> = None;
        let mut seen_remote_hosts: HashMap<String, usize> = HashMap::new();

        for entry in &persisted.open {
            if entry.is_remote || is_remote_workspace_key(&entry.path) {
                let Some(host_id) = parse_remote_workspace_key(&entry.path) else {
                    continue;
                };
                if let Some(&existing_idx) = seen_remote_hosts.get(host_id) {
                    if entry.is_active && saved_active_idx.is_none() {
                        saved_active_idx = Some(existing_idx);
                    }
                    continue;
                }
                let host_cfg = state.remote_config.host(host_id);
                let host_available = host_cfg.is_some();
                let target_addr = host_cfg.map(RemoteHostConfig::target_addr);
                let display_target = host_cfg
                    .map(RemoteHostConfig::display_target)
                    .unwrap_or_else(|| {
                        let trimmed = entry.name.trim();
                        if trimmed.is_empty() {
                            host_id.to_string()
                        } else {
                            trimmed.to_string()
                        }
                    });
                let history_match = state
                    .workspace_history
                    .entries
                    .iter()
                    .find(|hist| hist.remote_host_id.as_deref() == Some(host_id));
                let saved_manual = history_match
                    .filter(|hist| hist.name_is_manual && !hist.name.trim().is_empty())
                    .map(|hist| hist.name.clone())
                    .or_else(|| {
                        let trimmed = entry.name.trim();
                        (!trimmed.is_empty()
                            && trimmed != display_target
                            && target_addr.as_deref() != Some(trimmed)
                            && trimmed != host_id)
                            .then(|| trimmed.to_string())
                    });
                let effective_base = saved_manual.as_deref().unwrap_or(&display_target);
                let name = unique_workspace_name(effective_base, |candidate| {
                    restored.iter().any(|ws| ws.name == candidate)
                });
                let mut ws = Workspace::single_remote(
                    name,
                    WorkspaceRemote {
                        host_id: host_id.to_string(),
                        display_target,
                        scope_key: entry.path.clone(),
                        host_available,
                    },
                );
                ws.name_is_manual = saved_manual.is_some();
                ws.pty_active = false;
                let idx = restored.len();
                seen_remote_hosts.insert(host_id.to_string(), idx);
                restored.push(ws);
                if entry.is_active && saved_active_idx.is_none() {
                    saved_active_idx = Some(idx);
                }
                continue;
            }
            if !entry.path.is_dir() {
                continue;
            }
            let path = canonical_path(&entry.path);
            if !self.is_trusted_or_repo_trusted(&path) {
                continue;
            }
            let history_match = state
                .workspace_history
                .entries
                .iter()
                .find(|hist| canonical_path(&hist.path) == path);
            let default_base = workspace_label(&path, home.as_deref());
            let saved_manual = history_match
                .filter(|hist| hist.name_is_manual && !hist.name.trim().is_empty())
                .map(|hist| hist.name.clone())
                .or_else(|| {
                    history_match.is_none().then(|| {
                        let trimmed = entry.name.trim();
                        if !trimmed.is_empty() && trimmed != default_base {
                            Some(trimmed.to_string())
                        } else {
                            None
                        }
                    })?
                });
            let effective_base = saved_manual.as_deref().unwrap_or(&default_base);
            let name = unique_workspace_name(effective_base, |candidate| {
                restored.iter().any(|ws| ws.name == candidate)
            });
            let mut ws = Workspace::single_terminal(name, Some(path.clone()));
            ws.name_is_manual = saved_manual.is_some();
            ws.git = history_match
                .and_then(|hist| hist.git.clone())
                .or_else(|| resolve_checkout_git(&path));
            ws.pty_active = false;
            restored.push(ws);
            if entry.is_active && saved_active_idx.is_none() {
                saved_active_idx = Some(restored.len() - 1);
            }
        }

        if restored.is_empty() {
            return self.restore_initial_only(state);
        }

        let target_active = if let Some(scwd) = startup_cwd {
            if let Some(existing) = restored
                .iter()
                .position(|ws| ws.cwd.as_deref().is_some_and(|c| canonical_path(c) == scwd))
            {
                restored[existing].is_initial = true;
                saved_active_idx.unwrap_or(existing)
            } else {
                let history_match = state
                    .workspace_history
                    .entries
                    .iter()
                    .find(|hist| canonical_path(&hist.path) == scwd);
                let saved_manual = history_match
                    .filter(|hist| hist.name_is_manual && !hist.name.trim().is_empty())
                    .map(|hist| hist.name.clone());
                let effective_base = saved_manual.as_deref().unwrap_or(&startup_name);
                let name = unique_workspace_name(effective_base, |candidate| {
                    restored.iter().any(|ws| ws.name == candidate)
                });
                let mut startup_ws = Workspace::single_terminal(name, Some(scwd.clone()));
                startup_ws.name_is_manual = saved_manual.is_some();
                startup_ws.is_initial = true;
                startup_ws.git = history_match
                    .and_then(|hist| hist.git.clone())
                    .or_else(|| resolve_checkout_git(&scwd));
                startup_ws.pty_active = true;

                let insert_at = if let Some(git) = startup_ws.git.as_ref().filter(|g| g.is_linked) {
                    let repo_root = canonical_path(&git.repo_root);
                    let main_present = restored.iter().any(|ws| {
                        ws.cwd
                            .as_deref()
                            .is_some_and(|c| canonical_path(c) == repo_root)
                            && ws.git.as_ref().is_none_or(|g| !g.is_linked)
                    });
                    if !main_present && repo_root.is_dir() && self.is_trusted(&repo_root) {
                        let main_match = state
                            .workspace_history
                            .entries
                            .iter()
                            .find(|hist| canonical_path(&hist.path) == repo_root);
                        let main_manual = main_match
                            .filter(|hist| hist.name_is_manual && !hist.name.trim().is_empty())
                            .map(|hist| hist.name.clone());
                        let main_base = main_manual
                            .clone()
                            .unwrap_or_else(|| workspace_label(&repo_root, home.as_deref()));
                        let main_name = unique_workspace_name(&main_base, |candidate| {
                            restored.iter().any(|ws| ws.name == candidate)
                        });
                        let mut main_ws =
                            Workspace::single_terminal(main_name, Some(repo_root.clone()));
                        main_ws.name_is_manual = main_manual.is_some();
                        main_ws.pty_active = false;
                        main_ws.git = main_match.and_then(|hist| hist.git.clone()).or_else(|| {
                            Some(WorkspaceGit {
                                repo_root: repo_root.clone(),
                                checkout_path: repo_root.clone(),
                                is_linked: false,
                                branch: git.main_branch.clone(),
                                main_branch: git.main_branch.clone(),
                            })
                        });
                        restored.push(main_ws);
                        restored.len()
                    } else if let Some(last_member) = restored.iter().rposition(|ws| {
                        ws.git
                            .as_ref()
                            .is_some_and(|other| canonical_path(&other.repo_root) == repo_root)
                            || ws
                                .cwd
                                .as_deref()
                                .is_some_and(|c| canonical_path(c) == repo_root)
                    }) {
                        last_member + 1
                    } else {
                        restored.len()
                    }
                } else {
                    restored.len()
                };
                restored.insert(insert_at, startup_ws);
                insert_at
            }
        } else {
            let active = saved_active_idx.unwrap_or(0);
            restored[active].is_initial = true;
            active
        };

        // 恢复 Git 分组开关：只保留指向有效仓库目录且当前有在开工作区关联的项。
        state.shown_git_worktrees.clear();
        state.collapsed_groups.clear();
        let mut seen_shown = HashSet::new();
        let mut seen_collapsed = HashSet::new();
        for group in &persisted.groups {
            let root = canonical_path(&group.repo_root);
            if !root.is_dir() {
                continue;
            }
            let related = restored.iter().any(|ws| {
                ws.cwd.as_deref().is_some_and(|c| canonical_path(c) == root)
                    || ws
                        .git
                        .as_ref()
                        .is_some_and(|g| canonical_path(&g.repo_root) == root)
            });
            if !related {
                continue;
            }
            if group.shown_git_worktrees && seen_shown.insert(root.clone()) {
                state.shown_git_worktrees.push(root.clone());
            }
            if group.collapsed && seen_collapsed.insert(root.clone()) {
                state.collapsed_groups.push(root);
            }
        }

        for (idx, ws) in restored.iter_mut().enumerate() {
            ws.pty_active = idx == target_active;
            if idx == target_active {
                ws.prompt = None;
            } else if ws.prompt.is_none() {
                ws.prompt = Some(PromptDraft::new());
            }
        }

        let workspaces_changed = state.workspaces.len() != restored.len()
            || state
                .workspaces
                .iter()
                .zip(restored.iter())
                .any(|(old, new)| old.persistence_key() != new.persistence_key());
        state.workspaces = restored;
        state.active_workspace = target_active;
        state.prompt_root = state.workspaces[target_active].cwd.clone();

        let mut layout_changed = false;
        for idx in 0..state.workspaces.len() {
            layout_changed |= self.restore_workspace_layout(state, idx);
        }
        update::refresh_active_tab_lx_status(state);
        update::sync_mention_root(state);
        update::sync_todo_scope_with_workspace(state, false);
        self.cached_active_workspaces = None;
        layout_changed || workspaces_changed || state.workspaces.len() > 1
    }

    /// 增量同步侧栏 WS 活跃工作区列表与 Git 分组状态；仅当快照较上次缓存变化时写库。
    pub(super) fn sync_active_workspaces(&mut self, state: &AppState) {
        // 独立/嵌套 lx 窗口仅持有单占位工作区，绝不覆盖宿主工作区列表。
        if state.standalone_lx {
            return;
        }
        let snapshot = state.to_persisted_active_workspaces();
        if snapshot.open.is_empty() {
            return;
        }
        if self.cached_active_workspaces.as_ref() == Some(&snapshot) {
            return;
        }
        if self
            .with_db(|db| db.save_active_workspaces(&snapshot))
            .is_some()
        {
            self.cached_active_workspaces = Some(snapshot);
        }
    }

    fn restore_initial_only(&mut self, state: &mut AppState) -> bool {
        if let Some(ws) = state.workspaces.first_mut() {
            ws.pty_active = true;
        }
        self.restore_workspace_layout(state, 0)
    }

    fn is_trusted_or_repo_trusted(&self, path: &Path) -> bool {
        if self.is_trusted(path) {
            return true;
        }
        let Some(list) = crate::git::list_worktrees(path) else {
            return false;
        };
        let root = canonical_path(&list.repo_root);
        root != path && self.is_trusted(&root)
    }
}

fn resolve_checkout_git(path: &Path) -> Option<WorkspaceGit> {
    let list = crate::git::list_worktrees(path)?;
    let checkout = crate::git::checkout(&list, path)?;
    Some(WorkspaceGit {
        repo_root: checkout.repo_root,
        checkout_path: checkout.checkout_path,
        is_linked: checkout.is_linked,
        branch: checkout.branch,
        main_branch: checkout.main_branch,
    })
}

#[cfg(test)]
mod tests;
