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
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 按优先级从窗格的多源 cwd 信号中匹配外部 linked worktree：
/// 1. 实时前台 Agent 进程 cwd（`terminal_agent_cwd`）
/// 2. CLI 会话元数据 cwd（`terminal_session_cwd`）
/// 3. 调用方传入的补充信号（尚未落入上述两槽时）
/// 4. 外层 shell cwd（`pane.cwd`）
fn match_pane_linked_worktree<'a>(
    pane: &crate::app::state::Pane,
    checkout_path: &Path,
    repo_root: &Path,
    entries: &'a [git::WorktreeEntry],
    signal_cwd: Option<&Path>,
) -> Option<&'a git::WorktreeEntry> {
    let extra = signal_cwd.filter(|cwd| {
        pane.terminal_agent_cwd.as_deref() != Some(*cwd)
            && pane.terminal_session_cwd.as_deref() != Some(*cwd)
    });
    [
        pane.terminal_agent_cwd.as_deref(),
        pane.terminal_session_cwd.as_deref(),
        extra,
        pane.cwd.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find_map(|candidate| {
        match_linked_worktree(candidate, repo_root, entries)
            .filter(|matched| !same_checkout_path(&matched.path, checkout_path))
    })
}

/// 在 `entries` 中寻找包含 `candidate` 的最长 linked worktree 前缀（排除主 checkout、bare 与磁盘已删条目）。
pub fn match_linked_worktree<'a>(
    candidate: &Path,
    repo_root: &Path,
    entries: &'a [git::WorktreeEntry],
) -> Option<&'a git::WorktreeEntry> {
    let cand = canon_path(candidate);
    let root = canon_path(repo_root);
    let repo_dir_exists = root.is_dir();
    let mut best: Option<(usize, &'a git::WorktreeEntry)> = None;
    for entry in entries {
        if entry.is_bare || same_checkout_path(&entry.path, &root) {
            continue;
        }
        let entry_path = canon_path(&entry.path);
        if repo_dir_exists && !entry_path.is_dir() {
            continue;
        }
        if cand == entry_path || cand.starts_with(&entry_path) {
            let depth = entry_path.as_os_str().len();
            if best.is_none_or(|(best_depth, _)| depth > best_depth) {
                best = Some((depth, entry));
            }
        }
    }
    best.map(|(_, entry)| entry)
}

/// 判断未命中缓存的 `cwd` 信号是否值得立即触发一次 `request_git_refresh`：
/// 排除当前 checkout 根与主仓库根，且对磁盘上真实存在、位于当前 checkout 内部的目录，
/// 仅在路径链上出现独立 `.git` 边界（嵌套 linked worktree）时刷新，放过 `/repo/src` 等普通子目录。
fn should_request_git_refresh_for_cwd(cwd: &Path, checkout_path: &Path, repo_root: &Path) -> bool {
    if same_checkout_path(cwd, checkout_path) || same_checkout_path(cwd, repo_root) {
        return false;
    }
    if cwd.is_dir() {
        let cand = canon_path(cwd);
        let checkout = canon_path(checkout_path);
        if cand.starts_with(&checkout) {
            let mut cur = cand.as_path();
            while cur != checkout.as_path() {
                if cur.join(".git").exists() {
                    return true;
                }
                let Some(parent) = cur.parent() else {
                    break;
                };
                cur = parent;
            }
            return false;
        }
    }
    true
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
    let Some(pane) = state.pane_anywhere(pane_id) else {
        return false;
    };
    if pane.agent.as_ref().is_none_or(|snap| snap.kind != kind) {
        return false;
    }
    if pane.bound_worktree(kind).is_some_and(|b| b.manual) {
        return false;
    }
    let entries = state
        .repo_worktrees
        .get(&git_meta.repo_root)
        .or_else(|| state.repo_worktrees.get(&canon_path(&git_meta.repo_root)))
        .cloned()
        .unwrap_or_default();
    let matched = if entries.is_empty() {
        None
    } else {
        match_pane_linked_worktree(
            pane,
            &git_meta.checkout_path,
            &git_meta.repo_root,
            &entries,
            Some(cwd),
        )
        .cloned()
    };
    let Some(matched) = matched else {
        // 新建 worktree 可能尚未进入 5s 周期缓存：收到有效偏离目录信号时立即补刷一次 git。
        if should_request_git_refresh_for_cwd(cwd, &git_meta.checkout_path, &git_meta.repo_root) {
            super::worktree::request_git_refresh(state, &git_meta.checkout_path);
        }
        return false;
    };
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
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
        let mut ws_changed = false;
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
                            ws_changed = true;
                        }
                        bound_paths_in_pass.insert(key);
                    }
                    _ => {
                        pane.terminal_agent_worktree = None;
                        if pane.agent.is_none()
                            && pane.terminal_agent_exited
                            && !pane.has_retained_agent_metadata(Some(kind))
                        {
                            pane.terminal_agent_exited = false;
                            pane.terminal_agent_command = None;
                        }
                        ws_changed = true;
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
            if let Some(matched) =
                match_pane_linked_worktree(pane, &checkout_path, &canon_root, next_entries, None)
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
                    ws_changed = true;
                }
                bound_paths_in_pass.insert(next_path);
            }
        }
        if ws_changed {
            super::workspace::mark_workspace_layout_dirty(state, ws_idx);
            changed = true;
        }
    }

    // 3. 新增 worktree 的唯一 Working 归属：同仓库所有工作区（含 linked worktree 与已绑定 Agent）
    //    全部计入活跃工作人数作歧义守卫，仅当全仓库活跃工作 Agent 恰好 1 人且位于主工作区未绑定时归属。
    let unassigned_added: Vec<&git::WorktreeEntry> = added
        .into_iter()
        .filter(|entry| {
            (!repo_dir_exists || entry.path.is_dir())
                && !bound_paths_in_pass.contains(&canon_path(&entry.path))
        })
        .collect();
    if unassigned_added.len() == 1 && (!prev_linked.is_empty() || !prev_entries.is_empty()) {
        let entry = unassigned_added[0];
        let mut total_active_workers = 0usize;
        let mut candidate: Option<(usize, PaneId, AgentKind)> = None;
        for &ws_idx in &ws_indices {
            let is_linked_ws = state.workspaces[ws_idx]
                .git
                .as_ref()
                .is_some_and(|g| g.is_linked);
            for tab in &state.workspaces[ws_idx].tabs {
                for pane_id in tab.layout.pane_ids() {
                    let Some(pane) = tab.pane(pane_id) else {
                        continue;
                    };
                    let Some(snap) = pane.agent.as_ref() else {
                        continue;
                    };
                    let is_active_worker = snap.state == AgentState::Working
                        || state.agent_last_working_at.get(&pane_id).is_some_and(|at| {
                            now.saturating_duration_since(*at) <= RECENT_WORKING_WINDOW
                        });
                    if !is_active_worker {
                        continue;
                    }
                    total_active_workers += 1;
                    if !is_linked_ws && pane.bound_worktree(snap.kind).is_none() {
                        candidate = Some((ws_idx, pane_id, snap.kind));
                    }
                }
            }
        }
        if total_active_workers == 1
            && let Some((ws_idx, pane_id, kind)) = candidate
            && let Some(pane) = state.pane_mut_anywhere(pane_id)
        {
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

    changed
}

/// 打开侧栏 Agents `Bind worktree` 弹窗：汇总仓库下全部非 bare linked worktree 并触发异步刷新。
pub fn open_bind_worktree_dialog(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) {
    let Some(ws) = state.workspaces.get(workspace) else {
        return;
    };
    let Some(git_meta) = ws.git.clone() else {
        return;
    };
    let Some(target_pane) = ws.tabs.get(tab).and_then(|t| t.pane(pane)) else {
        return;
    };
    if !target_pane.accepts_agent_title(kind) {
        return;
    }
    let current_path = target_pane.bound_worktree(kind).map(|b| b.path.clone());
    let repo_root = git_meta.repo_root.clone();
    let entries = state
        .repo_worktrees
        .get(&repo_root)
        .or_else(|| state.repo_worktrees.get(&canon_path(&repo_root)))
        .cloned()
        .unwrap_or_default();
    let candidates = build_worktree_dialog_entries(&repo_root, &entries);
    if let Some(ws_cwd) = ws.cwd.clone() {
        super::worktree::request_git_refresh(state, &ws_cwd);
    }
    state.bind_worktree_click = None;
    state.bind_worktree_scroll_drag = None;
    state.overlay = Some(crate::app::overlay::Overlay::BindWorktree(
        crate::app::overlay::BindWorktreeDialog::new(
            workspace,
            tab,
            pane,
            kind,
            current_path,
            candidates,
        ),
    ));
}

fn format_external_worktree_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rel) = path
            .strip_prefix(home)
            .or_else(|_| path.strip_prefix(canon_path(home)))
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

/// 构造弹窗候选项：排除主 checkout 与 bare 项，展示名优先去 `worktree/` 前缀分支名。
pub(crate) fn build_worktree_dialog_entries(
    repo_root: &Path,
    entries: &[git::WorktreeEntry],
) -> Vec<crate::app::overlay::BindWorktreeEntry> {
    let canon_root = canon_path(repo_root);
    let home = crate::app::state::home_dir();
    entries
        .iter()
        .filter(|e| !e.is_bare && !same_checkout_path(&e.path, &canon_root))
        .map(|entry| {
            let path = canon_path(&entry.path);
            let display_name = AgentWorktreeBinding {
                path: path.clone(),
                branch: entry.branch.clone(),
                manual: true,
            }
            .display_name();
            let relative_path = path
                .strip_prefix(&canon_root)
                .ok()
                .and_then(|rel| rel.to_str())
                .filter(|rel| !rel.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format_external_worktree_path(&path, home.as_deref()));
            crate::app::overlay::BindWorktreeEntry {
                path,
                branch: entry.branch.clone(),
                display_name,
                relative_path,
            }
        })
        .collect()
}

/// 若当前正打开指向同一仓库的 `BindWorktree` 弹窗，Git 刷新后同步刷新其候选列表与当前绑定。
pub(super) fn refresh_bind_worktree_dialog(state: &mut AppState, repo_root: &Path) {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_ref() else {
        return;
    };
    let Some(ws) = state.workspaces.get(dialog.workspace) else {
        return;
    };
    if !ws
        .git
        .as_ref()
        .is_some_and(|g| same_checkout_path(&g.repo_root, repo_root))
    {
        return;
    }
    let current_path = ws
        .tabs
        .get(dialog.tab)
        .and_then(|t| t.pane(dialog.pane))
        .and_then(|p| p.bound_worktree(dialog.kind))
        .map(|b| b.path.clone());
    let entries = state
        .repo_worktrees
        .get(repo_root)
        .or_else(|| state.repo_worktrees.get(&canon_path(repo_root)))
        .cloned()
        .unwrap_or_default();
    let updated = build_worktree_dialog_entries(repo_root, &entries);
    if let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_mut() {
        let prev_selected = dialog.selected_worktree().map(|e| e.path.clone());
        dialog.current_path = current_path;
        dialog.worktrees = updated;
        let filtered = dialog.filtered_indices();
        if let Some(prev_path) = prev_selected
            && let Some(pos) = filtered
                .iter()
                .position(|&idx| dialog.worktrees[idx].path == prev_path)
        {
            dialog.selected = pos;
        } else {
            let max = filtered.len().saturating_sub(1);
            dialog.selected = dialog.selected.min(max);
        }
        if let Some(vp) = dialog.viewport {
            dialog.viewport = (!filtered.is_empty()).then(|| vp.min(filtered.len() - 1));
        }
    }
}

/// 解除侧栏 Agent 的 git worktree 绑定。
pub fn unbind_agent_worktree(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    let Some(pane_state) = state
        .workspaces
        .get_mut(workspace)
        .and_then(|ws| ws.tabs.get_mut(tab))
        .and_then(|t| t.pane_mut(pane))
    else {
        return false;
    };
    if pane_state.bound_worktree(kind).is_none() {
        return false;
    }
    pane_state.terminal_agent_worktree = None;
    if pane_state.agent.is_none()
        && pane_state.terminal_agent_exited
        && !pane_state.has_retained_agent_metadata(Some(kind))
    {
        pane_state.terminal_agent_exited = false;
        pane_state.terminal_agent_command = None;
    }
    super::workspace::mark_workspace_layout_dirty(state, workspace);
    true
}

fn find_cached_worktree_target(
    state: &AppState,
    binding: &AgentWorktreeBinding,
) -> Option<crate::app::state::UnopenedWorktreeTarget> {
    for (repo_root, entries) in &state.repo_worktrees {
        if let Some(matched) = entries
            .iter()
            .find(|entry| !entry.is_bare && same_checkout_path(&entry.path, &binding.path))
        {
            let main_branch = entries.first().and_then(|entry| entry.branch.clone());
            return Some(crate::app::state::UnopenedWorktreeTarget {
                repo_root: repo_root.clone(),
                path: matched.path.clone(),
                branch: matched.branch.clone().or_else(|| binding.branch.clone()),
                main_branch,
            });
        }
    }
    None
}

/// 从侧栏 Agents 右键打开已绑定的 git worktree 为独立工作区（走工作区信任校验）。
pub fn open_bound_agent_worktree(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    let (binding, ws_cwd, ws_git) = {
        let Some(ws) = state.workspaces.get(workspace) else {
            return false;
        };
        let Some(binding) = ws
            .tabs
            .get(tab)
            .and_then(|t| t.pane(pane))
            .and_then(|p| p.bound_worktree(kind))
            .cloned()
        else {
            return false;
        };
        (binding, ws.cwd.clone(), ws.git.clone())
    };
    if let Some(git_meta) = ws_git {
        super::worktree::open_unopened_worktree(
            state,
            crate::app::state::UnopenedWorktreeTarget {
                repo_root: git_meta.repo_root,
                path: binding.path,
                branch: binding.branch,
                main_branch: git_meta.main_branch,
            },
        );
        return true;
    }
    // 冷恢复等尚未完成首轮 git 查询时，优先直接切换已打开的工作区或复用仓库缓存，
    // 仍无缓存时走 `CheckTrust` 后台解析仓库根，不静默丢弃。
    if let Some(index) = super::worktree::open_workspace_for_checkout(state, &binding.path) {
        super::workspace::switch_workspace(state, index);
        super::focus::focus_panes(state);
        super::worktree::ensure_main_workspace(state, index);
        return true;
    }
    if let Some(cached_target) = find_cached_worktree_target(state, &binding) {
        super::worktree::open_unopened_worktree(state, cached_target);
        return true;
    }
    if let Some(cwd) = ws_cwd.as_deref() {
        super::worktree::request_git_refresh(state, cwd);
    }
    if !binding.path.is_dir() {
        super::interaction::show_toast(
            state,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Danger,
                crate::ui::text::TOAST_DIRECTORY_NOT_FOUND,
                None,
                Instant::now(),
            ),
        );
        return true;
    }
    let path = canon_path(&binding.path);
    state.effects.push(crate::app::effects::Effect::CheckTrust {
        path: path.clone(),
        root: None,
        trigger: crate::app::trust::TrustTrigger::OpenWorktree {
            path: path.clone(),
            branch: binding.branch,
            is_linked: true,
            repo_root: path,
            main_branch: None,
            after: crate::app::trust::WorktreeOpenAction::Focus,
        },
    });
    true
}

/// 复制侧栏 Agent 已绑定 git worktree 的路径到剪贴板（左栏无独立容器槽，走全局顶部 Toast）。
pub fn copy_bound_agent_worktree_path(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    let Some(path) = state
        .workspaces
        .get(workspace)
        .and_then(|ws| ws.tabs.get(tab))
        .and_then(|t| t.pane(pane))
        .and_then(|p| p.bound_worktree(kind))
        .map(|b| b.path.display().to_string())
    else {
        return false;
    };
    state
        .effects
        .push(crate::app::effects::Effect::CopyToClipboard {
            text: path,
            anchor: None,
        });
    true
}

/// 上下移动 `Bind worktree` 弹窗高亮；返回是否变化。
pub fn move_bind_worktree_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.move_selection(delta)
}

/// 鼠标点选 `Bind worktree` 弹窗某一行；返回是否变化。
pub fn set_bind_worktree_selection(state: &mut AppState, index: usize) -> bool {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.select(index)
}

/// `Bind worktree` 弹窗行双击判定。
pub fn bind_worktree_double_click(state: &mut AppState, index: usize, now: Instant) -> bool {
    if !matches!(
        state.overlay,
        Some(crate::app::overlay::Overlay::BindWorktree(_))
    ) {
        return false;
    }
    let double = state.bind_worktree_click.is_some_and(|(last, at)| {
        last == index
            && now.saturating_duration_since(at) <= crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW
    });
    state.bind_worktree_click = if double { None } else { Some((index, now)) };
    double
}

/// 滚轮滚动 `Bind worktree` 弹窗列表视口；返回是否变化。
pub fn scroll_bind_worktree(
    state: &mut AppState,
    delta: isize,
    start: usize,
    visible: usize,
) -> bool {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_viewport(delta, start, visible)
}

/// 直接设置 `Bind worktree` 弹窗列表视口起点；返回是否变化。
pub fn set_bind_worktree_viewport(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.set_viewport(offset, visible)
}

/// `Bind worktree` 弹窗按键路由。
pub fn apply_bind_worktree_key(state: &mut AppState, key: crate::app::actions::OverlayKey) {
    use crate::app::actions::OverlayKey;
    match key {
        OverlayKey::Esc => super::menu::close_overlay(state),
        OverlayKey::Up => {
            move_bind_worktree_selection(state, -1);
        }
        OverlayKey::Down => {
            move_bind_worktree_selection(state, 1);
        }
        OverlayKey::Enter => commit_selected_agent_worktree(state),
        _ => {
            let changed = {
                let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) =
                    state.overlay.as_mut()
                else {
                    return;
                };
                let before = dialog.query.text().to_string();
                if dialog.query.apply_edit_key(key) && dialog.query.text() != before {
                    dialog.normalize_selection();
                    true
                } else {
                    false
                }
            };
            if changed {
                state.bind_worktree_click = None;
                state.bind_worktree_scroll_drag = None;
            }
        }
    }
}

/// 确认手动绑定高亮的 linked worktree（`manual = true`），关闭弹窗并弹全局顶部 Toast。
pub fn commit_selected_agent_worktree(state: &mut AppState) {
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_ref() else {
        return;
    };
    let Some(chosen) = dialog.selected_worktree().cloned() else {
        return;
    };
    let (workspace_idx, tab_idx, pane_id, kind) =
        (dialog.workspace, dialog.tab, dialog.pane, dialog.kind);

    let Some(pane_state) = state
        .workspaces
        .get_mut(workspace_idx)
        .and_then(|ws| ws.tabs.get_mut(tab_idx))
        .and_then(|t| t.pane_mut(pane_id))
        .filter(|p| p.accepts_agent_title(kind))
    else {
        super::menu::close_overlay(state);
        return;
    };
    pane_state.set_agent_worktree(
        kind,
        Some(AgentWorktreeBinding {
            path: chosen.path,
            branch: chosen.branch,
            manual: true,
        }),
    );
    super::workspace::mark_workspace_layout_dirty(state, workspace_idx);
    state.overlay = None;
    state.bind_worktree_click = None;
    state.bind_worktree_scroll_drag = None;
    super::interaction::show_toast_at(
        state,
        None,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            crate::ui::text::TOAST_WORKTREE_BOUND,
            None,
            Instant::now(),
        ),
    );
}

#[cfg(test)]
#[path = "agent_worktree/tests.rs"]
mod tests;
