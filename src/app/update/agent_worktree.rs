//! 侧栏 Agents Git Worktree 自动归属、失效清理与 cwd 信号匹配。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::state::{AgentWorktreeBinding, AppState};
use crate::detect::{AgentKind, AgentState};
use crate::git;
use crate::tiling::PaneId;

use super::worktree::same_checkout_path;

/// `Working -> Idle` 跃迁后允许归属新建 worktree 的时间窗口。
const RECENT_WORKING_WINDOW: Duration = Duration::from_secs(10);

fn canon_path(path: &Path) -> PathBuf {
    crate::git::canonical_or_raw(path)
}

/// 在 `entries` 中寻找包含 `candidate` 的最长 linked worktree 前缀（排除主 checkout 与 bare）。
pub fn match_linked_worktree<'a>(
    candidate: &Path,
    repo_root: &Path,
    entries: &'a [git::WorktreeEntry],
) -> Option<&'a git::WorktreeEntry> {
    let cand = canon_path(candidate);
    let root = canon_path(repo_root);
    let mut best: Option<(usize, &'a git::WorktreeEntry)> = None;
    for entry in entries {
        if entry.is_bare || same_checkout_path(&entry.path, &root) {
            continue;
        }
        let entry_path = canon_path(&entry.path);
        if cand == entry_path || cand.starts_with(&entry_path) {
            let depth = entry_path.as_os_str().len();
            if best.is_none_or(|(best_depth, _)| depth > best_depth) {
                best = Some((depth, entry));
            }
        }
    }
    best.map(|(_, entry)| entry)
}

/// 更新某个运行中 Agent 的实时 `cwd` 信号，并在命中外部 linked worktree 时自动绑定。
pub fn apply_agent_cwd_signal(
    state: &mut AppState,
    pane_id: PaneId,
    kind: AgentKind,
    cwd: &Path,
) -> bool {
    let Some(ws_idx) = state
        .workspaces
        .iter()
        .position(|ws| ws.tabs.iter().any(|tab| tab.pane(pane_id).is_some()))
    else {
        return false;
    };
    let Some(git_meta) = state.workspaces[ws_idx].git.clone() else {
        return false;
    };
    let entries = state
        .repo_worktrees
        .get(&git_meta.repo_root)
        .or_else(|| state.repo_worktrees.get(&canon_path(&git_meta.repo_root)))
        .cloned()
        .unwrap_or_default();
    if entries.is_empty() {
        return false;
    }
    let Some(matched) = match_linked_worktree(cwd, &git_meta.repo_root, &entries) else {
        return false;
    };
    // 已打开为当前工作区自身的 linked checkout 时不重复在第 3 行冗余展示。
    if same_checkout_path(&matched.path, &git_meta.checkout_path) {
        return false;
    }
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
    if pane.bound_worktree(kind).is_some_and(|b| b.manual) {
        return false;
    }
    let next_path = canon_path(&matched.path);
    let next_branch = matched.branch.clone();
    let unchanged = pane
        .bound_worktree(kind)
        .is_some_and(|cur| same_checkout_path(&cur.path, &next_path) && cur.branch == next_branch);
    if unchanged {
        return false;
    }
    pane.set_agent_worktree(
        kind,
        Some(AgentWorktreeBinding {
            path: next_path,
            branch: next_branch,
            manual: false,
        }),
    );
    super::workspace::mark_workspace_layout_dirty(state, ws_idx);
    true
}

/// Git worktree 刷新落地后同步仓库下所有工作区 Agent 的 worktree 绑定：
/// 1. 自动清理已被删除/失效的绑定，并热更新存活绑定的分支名；
/// 2. 强信号（前台 Agent cwd / 窗格 cwd）命中 linked worktree 时自动绑定（不覆盖 `manual`）；
/// 3. 本次新增的 linked worktree 若尚未被强信号命中，仅在同仓库仅 1 个候选 `Working`（含 10s 宽限）Agent 时归属。
pub fn sync_agent_worktrees_on_git_refresh(
    state: &mut AppState,
    repo_root: &Path,
    prev_entries: &[git::WorktreeEntry],
    next_entries: &[git::WorktreeEntry],
) -> bool {
    let now = Instant::now();
    let canon_root = canon_path(repo_root);
    let repo_dir_exists = repo_root.is_dir();

    let prev_linked: HashSet<PathBuf> = prev_entries
        .iter()
        .filter(|e| !e.is_bare && !same_checkout_path(&e.path, &canon_root))
        .map(|e| canon_path(&e.path))
        .collect();
    let curr_linked: HashMap<PathBuf, &git::WorktreeEntry> = next_entries
        .iter()
        .filter(|e| !e.is_bare && !same_checkout_path(&e.path, &canon_root))
        .map(|e| (canon_path(&e.path), e))
        .collect();

    let added: Vec<&git::WorktreeEntry> = curr_linked
        .iter()
        .filter(|(path, _)| !prev_linked.contains(*path))
        .map(|(_, entry)| *entry)
        .collect();

    let mut changed = false;
    let ws_indices: Vec<usize> = state
        .workspaces
        .iter()
        .enumerate()
        .filter_map(|(idx, ws)| {
            ws.git
                .as_ref()
                .is_some_and(|g| same_checkout_path(&g.repo_root, &canon_root))
                .then_some(idx)
        })
        .collect();

    let mut bound_paths_in_pass: HashSet<PathBuf> = HashSet::new();

    // 1. 失效清理 + 分支热更新 + 2. 强信号 cwd 匹配
    for &ws_idx in &ws_indices {
        let checkout_path = state.workspaces[ws_idx]
            .git
            .as_ref()
            .map(|g| g.checkout_path.clone())
            .unwrap_or_default();
        let pane_ids: Vec<PaneId> = state.workspaces[ws_idx]
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.pane_ids())
            .collect();
        for pane_id in pane_ids {
            let Some(pane) = state.pane_mut_anywhere(pane_id) else {
                continue;
            };
            // 1) 校验已有绑定是否仍存在于仓库且目录未删除。
            if let Some((kind, binding)) = pane.terminal_agent_worktree.clone() {
                let key = canon_path(&binding.path);
                let alive_in_repo = curr_linked.get(&key).copied();
                let alive_on_disk = !repo_dir_exists || binding.path.is_dir();
                match alive_in_repo {
                    Some(entry) if alive_on_disk => {
                        if binding.branch != entry.branch {
                            pane.terminal_agent_worktree = Some((
                                kind,
                                AgentWorktreeBinding {
                                    path: key.clone(),
                                    branch: entry.branch.clone(),
                                    manual: binding.manual,
                                },
                            ));
                            changed = true;
                        }
                        bound_paths_in_pass.insert(key);
                    }
                    _ => {
                        pane.terminal_agent_worktree = None;
                        changed = true;
                    }
                }
            }

            // 2) 强信号 cwd 匹配（仅针对运行中且未被手动锁定的 Agent）。
            let Some(snap) = pane.agent.as_ref() else {
                continue;
            };
            let kind = snap.kind;
            if pane.bound_worktree(kind).is_some_and(|b| b.manual) {
                continue;
            }
            let candidates = [pane.terminal_agent_cwd.clone(), pane.cwd.clone()];
            for candidate in candidates.into_iter().flatten() {
                if let Some(matched) = match_linked_worktree(&candidate, &canon_root, next_entries)
                    && !same_checkout_path(&matched.path, &checkout_path)
                {
                    let next_path = canon_path(&matched.path);
                    let next_branch = matched.branch.clone();
                    let unchanged = pane.bound_worktree(kind).is_some_and(|cur| {
                        same_checkout_path(&cur.path, &next_path) && cur.branch == next_branch
                    });
                    if !unchanged {
                        pane.set_agent_worktree(
                            kind,
                            Some(AgentWorktreeBinding {
                                path: next_path.clone(),
                                branch: next_branch,
                                manual: false,
                            }),
                        );
                        changed = true;
                    }
                    bound_paths_in_pass.insert(next_path);
                    break;
                }
            }
        }
        if changed {
            super::workspace::mark_workspace_layout_dirty(state, ws_idx);
        }
    }

    // 3. 新增 worktree 的唯一 Working 归属（多 Agent 歧义时不猜）。
    let unassigned_added: Vec<&git::WorktreeEntry> = added
        .into_iter()
        .filter(|entry| !bound_paths_in_pass.contains(&canon_path(&entry.path)))
        .collect();
    if unassigned_added.len() == 1 && !prev_linked.is_empty()
        || unassigned_added.len() == 1 && !prev_entries.is_empty()
    {
        let entry = unassigned_added[0];
        let mut working_candidates: Vec<(usize, PaneId, AgentKind)> = Vec::new();
        for &ws_idx in &ws_indices {
            let is_linked_ws = state.workspaces[ws_idx]
                .git
                .as_ref()
                .is_some_and(|g| g.is_linked);
            if is_linked_ws {
                continue;
            }
            for tab in &state.workspaces[ws_idx].tabs {
                for pane_id in tab.layout.pane_ids() {
                    let Some(pane) = tab.pane(pane_id) else {
                        continue;
                    };
                    let Some(snap) = pane.agent.as_ref() else {
                        continue;
                    };
                    if pane.bound_worktree(snap.kind).is_some() {
                        continue;
                    }
                    let is_active_worker = snap.state == AgentState::Working
                        || state.agent_last_working_at.get(&pane_id).is_some_and(|at| {
                            now.saturating_duration_since(*at) <= RECENT_WORKING_WINDOW
                        });
                    if is_active_worker {
                        working_candidates.push((ws_idx, pane_id, snap.kind));
                    }
                }
            }
        }
        if working_candidates.len() == 1 {
            let (ws_idx, pane_id, kind) = working_candidates[0];
            if let Some(pane) = state.pane_mut_anywhere(pane_id) {
                pane.set_agent_worktree(
                    kind,
                    Some(AgentWorktreeBinding {
                        path: canon_path(&entry.path),
                        branch: entry.branch.clone(),
                        manual: false,
                    }),
                );
                super::workspace::mark_workspace_layout_dirty(state, ws_idx);
                changed = true;
            }
        }
    }

    changed
}

#[cfg(test)]
#[path = "agent_worktree/tests.rs"]
mod tests;
