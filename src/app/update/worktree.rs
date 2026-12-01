//! worktree 相关行为：git 元数据查询登记、主 checkout 补开与工作区创建/切换。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, GitRetry, UnopenedWorktreeTarget, Workspace, WorkspaceGit, home_dir,
    unique_workspace_name, workspace_label,
};
use crate::app::toast::{Toast, ToastKind};
use crate::app::trust::{TrustTrigger, WorktreeOpenAction};
use crate::git;
use crate::ui::text;

use super::{clear_selection, show_toast, swap_display_prompt, switch_workspace};

fn canonical_or_original(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn same_checkout_path(left: &Path, right: &Path) -> bool {
    left == right || canonical_or_original(left) == canonical_or_original(right)
}

/// 查询失败后的首次重试间隔。
const GIT_RETRY_BASE: Duration = Duration::from_secs(2);
/// 重试间隔上限，避免坏路径长期高频拉起 git 进程。
const GIT_RETRY_MAX: Duration = Duration::from_secs(60);

/// 失败重试间隔：2s、4s、8s… 封顶 60s。
fn git_retry_delay(attempts: u32) -> Duration {
    let shift = attempts.saturating_sub(1).min(5);
    GIT_RETRY_BASE
        .saturating_mul(1u32 << shift)
        .min(GIT_RETRY_MAX)
}

/// 登记一次工作区 git 元数据查询；同一路径去重，并标记待解析工作区的 `git_pending`。
pub fn request_git_refresh(state: &mut AppState, cwd: &Path) {
    for workspace in &mut state.workspaces {
        if workspace.git.is_none() && workspace.cwd.as_deref() == Some(cwd) {
            workspace.git_pending = true;
        }
    }
    if state.git_requests.iter().any(|pending| pending == cwd) {
        return;
    }
    state.git_requests.push(cwd.to_path_buf());
}

/// 取走待查询的 cwd 列表；事件层在后台执行后回投结果。
pub fn take_git_requests(state: &mut AppState) -> Vec<PathBuf> {
    std::mem::take(&mut state.git_requests)
}

/// worktree 列表结果 → prompt 绑定候选：排除 bare 与 detached（无分支）项。
///
/// 主 checkout 为首项（git 输出顺序），linked 条目按原顺序保留；同名分支由
/// 解析侧判为歧义。
pub fn worktree_candidates(
    entries: Vec<git::WorktreeEntry>,
) -> Vec<crate::app::markdown::WorktreeCandidate> {
    entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let branch = entry.branch?;
            if entry.is_bare {
                return None;
            }
            Some(crate::app::markdown::WorktreeCandidate {
                branch,
                path: entry.path,
                is_main: index == 0,
            })
        })
        .collect()
}

/// 工作区 git 元数据刷新载荷：checkout 自身信息 + 同仓库磁盘 worktree 列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWorkspaceGit {
    pub checkout: Option<WorkspaceGit>,
    pub repo_root: Option<PathBuf>,
    pub worktrees: Vec<git::WorktreeEntry>,
}

/// 工作区 git 元数据刷新结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRefresh {
    /// 查询成功：checkout 元数据及仓库磁盘 worktree 列表（非仓库时 checkout/repo_root 为 None）。
    Resolved(ResolvedWorkspaceGit),
    /// 查询失败（git 缺失、IO/解析错误或无法定位 checkout）；状态未知。
    Failed,
}

/// 安排到期的失败查询重试；返回是否发起了新请求。
pub fn retry_git_queries(state: &mut AppState, now: Instant) -> bool {
    if state.git_retry.is_empty() {
        return false;
    }
    let due: Vec<PathBuf> = state
        .git_retry
        .iter()
        .filter(|(_, retry)| retry.next_at <= now)
        .map(|(cwd, _)| cwd.clone())
        .collect();
    if due.is_empty() {
        return false;
    }
    for cwd in due {
        // 工作区已关闭/改到别处后不再重试，避免为失效路径长期拉起 git 进程。
        if !state
            .workspaces
            .iter()
            .any(|workspace| workspace.cwd.as_deref() == Some(cwd.as_path()))
        {
            state.git_retry.remove(&cwd);
            continue;
        }
        if let Some(retry) = state.git_retry.get_mut(&cwd) {
            retry.attempts = retry.attempts.saturating_add(1);
            retry.next_at = now + git_retry_delay(retry.attempts);
        }
        request_git_refresh(state, &cwd);
    }
    true
}

/// 查询结果落地：更新精确匹配的工作区元数据，按 `repo_root` 广播同步同仓库兄弟工作区的
/// `branch` / `main_branch` / `is_linked`，缓存完整磁盘 worktree 列表（不自动展开显示），
/// 并在右侧 Prompt 可交互且归属同仓库时同步 `/gitWorkTree` 候选；
/// 工作区首次识别为 linked worktree 时自动补开主 checkout，保持树形结构。
/// 查询失败时保留旧元数据并安排退避重试，避免把“未知”误判成“无分支”。
pub fn apply_git_refresh(state: &mut AppState, query_key: &Path, cwd: &Path, result: GitRefresh) {
    let GitRefresh::Resolved(resolved) = result else {
        for workspace in &mut state.workspaces {
            if workspace.cwd.as_deref() == Some(cwd) {
                workspace.git_pending = false;
            }
        }
        state
            .git_retry
            .entry(cwd.to_path_buf())
            .or_insert_with(|| GitRetry {
                attempts: 1,
                next_at: Instant::now() + git_retry_delay(1),
            });
        if super::prompt_panel_active(state)
            && state.prompt.worktree_pending()
            && state.prompt_owner().git.as_ref().is_some_and(|git| {
                same_checkout_path(&git.repo_root, query_key)
                    || same_checkout_path(&git.repo_root, cwd)
                    || same_checkout_path(&git.checkout_path, cwd)
            })
        {
            state.prompt.worktree_failed();
        }
        return;
    };
    state.git_retry.remove(cwd);
    let mut refreshed_repo: Option<(
        PathBuf,
        Vec<crate::git::WorktreeEntry>,
        Vec<crate::git::WorktreeEntry>,
    )> = None;
    if let Some(repo_root) = resolved.repo_root {
        let prev_entries = state
            .repo_worktrees
            .get(&repo_root)
            .cloned()
            .unwrap_or_default();
        let next_entries = resolved.worktrees.clone();
        state
            .repo_worktrees
            .insert(repo_root.clone(), resolved.worktrees);
        if !state.repo_has_linked_worktrees(&repo_root) {
            state.shown_git_worktrees.retain(|root| *root != repo_root);
            state.collapsed_groups.retain(|group| *group != repo_root);
        }
        refreshed_repo = Some((repo_root, prev_entries, next_entries));
    }
    let git = resolved.checkout;
    let sibling_sync = refreshed_repo.as_ref().map(|(repo_root, _, next_entries)| {
        let main_branch = next_entries.first().and_then(|entry| entry.branch.clone());
        (repo_root.as_path(), next_entries.as_slice(), main_branch)
    });
    let mut first_linked = Vec::new();
    for (index, workspace) in state.workspaces.iter_mut().enumerate() {
        if workspace.cwd.as_deref() == Some(cwd) {
            let first_metadata = workspace.git.is_none();
            workspace.git_pending = false;
            workspace.git = git.clone();
            if first_metadata && git.as_ref().is_some_and(|git| git.is_linked) {
                first_linked.push(index);
            }
            continue;
        }
        let Some((repo_root, entries, ref main_branch)) = sibling_sync else {
            continue;
        };
        let ws_cwd = workspace.cwd.as_deref();
        if let Some(ws_git) = workspace.git.as_mut() {
            if !same_checkout_path(&ws_git.repo_root, repo_root) {
                continue;
            }
            if let Some((entry_index, entry)) = entries.iter().enumerate().find(|(_, entry)| {
                same_checkout_path(&entry.path, &ws_git.checkout_path)
                    || ws_cwd.is_some_and(|dir| same_checkout_path(&entry.path, dir))
            }) {
                workspace.git_pending = false;
                ws_git.branch = entry.branch.clone();
                ws_git.main_branch = main_branch.clone();
                ws_git.is_linked = entry_index > 0;
            }
        } else if let Some(dir) = ws_cwd
            && let Some((entry_index, entry)) = entries
                .iter()
                .enumerate()
                .find(|(_, entry)| same_checkout_path(&entry.path, dir))
        {
            let is_linked = entry_index > 0;
            workspace.git_pending = false;
            workspace.git = Some(WorkspaceGit {
                repo_root: repo_root.to_path_buf(),
                checkout_path: entry.path.clone(),
                is_linked,
                branch: entry.branch.clone(),
                main_branch: main_branch.clone(),
            });
            if is_linked {
                first_linked.push(index);
            }
        }
    }
    for index in first_linked {
        if ensure_main_workspace(state, index).is_some() {
            break;
        }
    }
    if let Some((repo_root, prev_entries, next_entries)) = refreshed_repo {
        super::agent_worktree::sync_agent_worktrees_on_git_refresh(
            state,
            &repo_root,
            &prev_entries,
            &next_entries,
        );
        super::agent_worktree::refresh_bind_worktree_dialog(state, &repo_root);
        // 统一同步右侧 Prompt 的 worktree 候选（仅在 Prompt 面板可交互时更新，避免 Todo 期间唤醒提及面板）。
        if super::prompt_panel_active(state)
            && state
                .prompt_owner()
                .git
                .as_ref()
                .is_some_and(|git| same_checkout_path(&git.repo_root, &repo_root))
        {
            let candidates = worktree_candidates(next_entries);
            if state.prompt.apply_worktree_entries(candidates) {
                state.prompt.rebuild_worktree_entries();
            }
        }
    }
    super::todo::sync_todo_scope_with_workspace(state, false);
    super::todo::refresh_move_todo_targets(state);
}

/// 若 linked 工作区所属仓库的主 checkout 尚未打开，自动在其仓库首个成员前方插入主工作区，
/// 保证父项始终位于全部子项之前；激活索引随插入平移。返回插入的主工作区索引。
pub fn ensure_main_workspace(state: &mut AppState, index: usize) -> Option<usize> {
    let child = state.workspaces.get(index)?;
    let child_pty_active = child.pty_active;
    let git = child.git.as_ref()?;
    if !git.is_linked {
        return None;
    }
    let repo_root = canonical_or_original(&git.repo_root);
    if open_workspace_for_checkout(state, &repo_root).is_some() {
        return None;
    }
    let main_branch = git.main_branch.clone().or_else(|| git.branch.clone());
    let insert_at = state
        .workspaces
        .iter()
        .position(|workspace| {
            workspace
                .git
                .as_ref()
                .is_some_and(|git| git.repo_root == repo_root)
        })
        .unwrap_or(index);
    let base = workspace_label(&repo_root, home_dir().as_deref());
    let saved_manual = state
        .workspace_history
        .entries
        .iter()
        .find(|entry| {
            same_checkout_path(&entry.path, &repo_root)
                && entry.name_is_manual
                && !entry.name.trim().is_empty()
        })
        .map(|entry| entry.name.clone());
    let effective_base = saved_manual.as_deref().unwrap_or(&base);
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });
    let mut workspace = Workspace::single_terminal(name, Some(repo_root.clone()));
    workspace.name_is_manual = saved_manual.is_some();
    workspace.pty_active = child_pty_active;
    workspace.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: main_branch.clone(),
        main_branch,
    });
    state.workspaces.insert(insert_at, workspace);
    state
        .effects
        .push(Effect::RestoreWorkspaceLayout { path: repo_root });
    if state.active_workspace >= insert_at {
        state.active_workspace += 1;
    }
    super::workspace::remap_workspace_indices(state, |idx| {
        Some(if idx >= insert_at { idx + 1 } else { idx })
    });
    Some(insert_at)
}

/// 信任通过后打开 worktree checkout，并按菜单动作决定是否额外新建终端或打开 Prompt。
pub(super) fn open_worktree_checkout_with_action(
    state: &mut AppState,
    path: PathBuf,
    branch: Option<String>,
    is_linked: bool,
    repo_root: PathBuf,
    main_branch: Option<String>,
    after: WorktreeOpenAction,
) {
    if !path.is_dir() {
        prune_missing_unopened_worktree(state, &repo_root, &path);
        return;
    }
    let canonical = canonical_or_original(&path);
    open_worktree_checkout(state, path, branch, is_linked, repo_root, main_branch);
    match after {
        WorktreeOpenAction::Focus => {}
        WorktreeOpenAction::NewTerminal => {
            state
                .effects
                .push(Effect::CreateTerminalInWorkspace { path: canonical });
        }
        WorktreeOpenAction::OpenPrompt => {
            super::open_prompt_for_workspace(state, state.active_workspace);
        }
    }
}

/// 信任通过后打开 worktree checkout：按 checkout 创建新工作区并激活；
/// 打开的若是 linked worktree 且主 checkout 未打开，自动补开主工作区。
pub(super) fn open_worktree_checkout(
    state: &mut AppState,
    path: PathBuf,
    branch: Option<String>,
    is_linked: bool,
    repo_root: PathBuf,
    main_branch: Option<String>,
) {
    let path = canonical_or_original(&path);
    let repo_root = canonical_or_original(&repo_root);
    if let Some(index) = open_workspace_for_checkout(state, &path) {
        switch_workspace(state, index);
        super::focus::focus_panes(state);
        ensure_main_workspace(state, index);
        return;
    }
    let base = workspace_label(&path, home_dir().as_deref());
    let saved_manual = state
        .workspace_history
        .entries
        .iter()
        .find(|entry| {
            same_checkout_path(&entry.path, &path)
                && entry.name_is_manual
                && !entry.name.trim().is_empty()
        })
        .map(|entry| entry.name.clone());
    let effective_base = saved_manual.as_deref().unwrap_or(&base);
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });
    let unknown_repo = is_linked && same_checkout_path(&repo_root, &path);
    let mut workspace = Workspace::single_terminal(name, Some(path.clone()));
    workspace.name_is_manual = saved_manual.is_some();
    workspace.git = (!unknown_repo).then(|| WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: path.clone(),
        is_linked,
        branch,
        main_branch,
    });
    let insert_at = if is_linked && !unknown_repo {
        state
            .group_parent_index(&repo_root)
            .and_then(|parent| state.workspace_block(parent).last().map(|last| last + 1))
            .or_else(|| {
                state
                    .workspaces
                    .iter()
                    .rposition(|ws| {
                        ws.git
                            .as_ref()
                            .is_some_and(|git| git.repo_root == repo_root && git.is_linked)
                    })
                    .map(|pos| pos + 1)
            })
            .unwrap_or(state.workspaces.len())
    } else {
        state.workspaces.len()
    };
    let prev_active = state.active_workspace;
    state.workspaces.insert(insert_at, workspace);
    let from = if prev_active >= insert_at {
        prev_active + 1
    } else {
        prev_active
    };
    super::workspace::remap_workspace_indices(state, |idx| {
        Some(if idx >= insert_at { idx + 1 } else { idx })
    });
    state.effects.push(Effect::RecordWorkspace {
        path: path.clone(),
        name: base,
    });
    state
        .effects
        .push(Effect::RestoreWorkspaceLayout { path: path.clone() });
    let child = insert_at;
    state.active_workspace = child;
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, child);
    }
    clear_selection(state);
    super::workspace::reset_workspace_switch_transient_state(state, true);
    super::focus::focus_panes(state);
    if unknown_repo {
        request_git_refresh(state, &path);
    } else {
        ensure_main_workspace(state, child);
    }
    super::todo::sync_todo_scope_with_workspace(state, true);
}

/// 右键菜单切换「Show git worktrees / Hide git worktrees」：仅非 linked 主工作区可用。
pub fn toggle_git_worktrees(state: &mut AppState, target: usize) {
    let Some(workspace) = state.workspaces.get(target) else {
        return;
    };
    let Some(git) = workspace.git.as_ref() else {
        return;
    };
    if git.is_linked || !state.repo_has_linked_worktrees(&git.repo_root) {
        return;
    }
    let key = git.repo_root.clone();
    let cwd = workspace.cwd.clone();
    if let Some(position) = state
        .shown_git_worktrees
        .iter()
        .position(|root| *root == key)
    {
        state.shown_git_worktrees.remove(position);
        state.workspace_unopened_hover = None;
    } else {
        state.shown_git_worktrees.push(key.clone());
        // 开启即展开，保证立刻可见。
        state.collapsed_groups.retain(|group| *group != key);
        if let Some(cwd) = cwd {
            request_git_refresh(state, &cwd);
        }
    }
}

/// 点击侧栏灰色未打开 worktree：已打开则直接切换，目录缺失时清理失效缓存并告警，
/// 否则走信任校验按需打开并激活。
pub fn open_unopened_worktree(state: &mut AppState, target: UnopenedWorktreeTarget) {
    open_unopened_worktree_with_action(state, target, WorktreeOpenAction::Focus);
}

/// 从未打开 worktree 右键菜单按指定动作打开 worktree：支持仅打开、追加终端标签或展开 Prompt。
pub fn open_unopened_worktree_with_action(
    state: &mut AppState,
    target: UnopenedWorktreeTarget,
    action: WorktreeOpenAction,
) {
    state.workspace_unopened_hover = None;
    if let Some(index) = open_workspace_for_checkout(state, &target.path) {
        match action {
            WorktreeOpenAction::Focus => {
                switch_workspace(state, index);
                super::focus::focus_panes(state);
            }
            WorktreeOpenAction::NewTerminal => {
                super::create_terminal_in_workspace(state, index);
            }
            WorktreeOpenAction::OpenPrompt => {
                super::open_prompt_for_workspace(state, index);
            }
        }
        ensure_main_workspace(state, index);
        return;
    }
    if !target.path.is_dir() {
        prune_missing_unopened_worktree(state, &target.repo_root, &target.path);
        return;
    }
    let path = canonical_or_original(&target.path);
    let repo_root = canonical_or_original(&target.repo_root);
    state.effects.push(Effect::CheckTrust {
        path: path.clone(),
        root: Some(repo_root.clone()),
        trigger: TrustTrigger::OpenWorktree {
            path,
            branch: target.branch,
            is_linked: true,
            repo_root,
            main_branch: target.main_branch,
            after: action,
        },
    });
}

fn prune_missing_unopened_worktree(state: &mut AppState, repo_root: &Path, path: &Path) {
    let canon_root = canonical_or_original(repo_root);
    if let Some(entries) = state.repo_worktrees.get_mut(repo_root) {
        entries.retain(|entry| !same_checkout_path(&entry.path, path));
    }
    if canon_root != repo_root
        && let Some(entries) = state.repo_worktrees.get_mut(&canon_root)
    {
        entries.retain(|entry| !same_checkout_path(&entry.path, path));
    }
    if !state.repo_has_linked_worktrees(repo_root) {
        state
            .shown_git_worktrees
            .retain(|root| !same_checkout_path(root, repo_root));
        state
            .collapsed_groups
            .retain(|group| !same_checkout_path(group, repo_root));
    }
    if let Some(main_cwd) = state.workspaces.iter().find_map(|ws| {
        ws.git
            .as_ref()
            .filter(|git| !git.is_linked && same_checkout_path(&git.repo_root, repo_root))
            .and_then(|_| ws.cwd.clone())
    }) {
        request_git_refresh(state, &main_cwd);
    }
    show_toast(
        state,
        Toast::new(
            ToastKind::Danger,
            text::TOAST_DIRECTORY_NOT_FOUND,
            None,
            Instant::now(),
        ),
    );
}

/// 切换工作区分组折叠：按仓库根路径记录；仅当开启列表或存在已打开子项时生效。
pub fn toggle_workspace_group(state: &mut AppState, index: usize) {
    let Some(workspace) = state.workspaces.get(index) else {
        return;
    };
    let Some(git) = workspace.git.as_ref() else {
        return;
    };
    let key = git.repo_root.clone();
    let refresh_cwd = workspace.cwd.clone().unwrap_or_else(|| key.clone());
    let has_opened_child = state.workspaces.iter().enumerate().any(|(i, ws)| {
        i > index
            && ws
                .git
                .as_ref()
                .is_some_and(|other_git| other_git.repo_root == key && other_git.is_linked)
    });
    if !state.is_git_worktrees_shown(&key) && !has_opened_child {
        return;
    }
    if let Some(position) = state
        .collapsed_groups
        .iter()
        .position(|group| *group == key)
    {
        state.collapsed_groups.remove(position);
        request_git_refresh(state, &refresh_cwd);
    } else {
        state.collapsed_groups.push(key);
    }
}

/// 已打开为工作区的 checkout 索引：优先按 git 元数据匹配，未查询到时按 cwd 兜底。
pub(super) fn open_workspace_for_checkout(state: &AppState, path: &Path) -> Option<usize> {
    state.workspaces.iter().position(|workspace| {
        workspace
            .git
            .as_ref()
            .is_some_and(|git| same_checkout_path(&git.checkout_path, path))
            || workspace
                .cwd
                .as_deref()
                .is_some_and(|cwd| same_checkout_path(cwd, path))
    })
}

#[cfg(test)]
#[path = "worktree/tests.rs"]
mod tests;

#[cfg(test)]
mod candidate_tests {
    use super::*;

    /// 构造 worktree 记录。
    fn entry(path: &str, branch: Option<&str>, bare: bool) -> git::WorktreeEntry {
        git::WorktreeEntry {
            path: PathBuf::from(path),
            branch: branch.map(str::to_string),
            is_bare: bare,
        }
    }

    #[test]
    fn candidates_exclude_detached_and_bare_and_keep_order() {
        let candidates = worktree_candidates(vec![
            entry("/repo", Some("main"), false),
            entry("/repo/.wt/detached", None, false),
            entry("/repo/.wt/feat", Some("feature/x"), false),
            entry("/repo/bare.git", Some("bare-branch"), true),
        ]);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].branch, "main");
        assert!(candidates[0].is_main);
        assert_eq!(candidates[1].branch, "feature/x");
        assert!(!candidates[1].is_main);
    }
}
