//! 统一 git 后台刷新调度与查询：周期自动刷新、事件去抖触发、单飞行保护与信任仓库根解析。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::app::state::{AppState, WorkspaceGit};
use crate::app::update;
use crate::detect::AgentState;
use crate::git;
use crate::tiling::PaneId;

use super::AppEvent;

/// 空闲/常规状态下已识别 git 仓库的自动刷新周期（按 `repo_root` 去重）。
pub(crate) const GIT_AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// 高敏事件（`Working -> Idle` / `FocusGained` / 切工作区）触发刷新后的最小去抖间隔。
pub(crate) const GIT_EVENT_DEBOUNCE: Duration = Duration::from_secs(1);

/// 后台查询异常安全守卫：若任务意外 panic unwind，自动回投 `GitRefresh::Failed` 释放单飞行占位。
struct GitRefreshGuard {
    sender: mpsc::UnboundedSender<AppEvent>,
    query_key: PathBuf,
    cwd: PathBuf,
    completed: bool,
}

impl GitRefreshGuard {
    fn new(sender: mpsc::UnboundedSender<AppEvent>, query_key: PathBuf, cwd: PathBuf) -> Self {
        Self {
            sender,
            query_key,
            cwd,
            completed: false,
        }
    }

    fn finish(mut self, result: update::GitRefresh) {
        self.completed = true;
        let _ = self.sender.send(AppEvent::GitRefreshed {
            query_key: self.query_key.clone(),
            cwd: self.cwd.clone(),
            result,
        });
    }
}

impl Drop for GitRefreshGuard {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.sender.send(AppEvent::GitRefreshed {
                query_key: self.query_key.clone(),
                cwd: self.cwd.clone(),
                result: update::GitRefresh::Failed,
            });
        }
    }
}

/// 统一 Git 后台刷新调度器：
/// - 所有已识别 git 仓库按 `repo_root` 去重、严格单飞行每 5s 自动刷新；
/// - `Working -> Idle`、`FocusGained`、切换激活工作区触发 1s 去抖即时刷新（不丢事件）；
/// - 非 git 工作区不参与 5s 轮询，仅在 `FocusGained` 或切工作区时轻量探测一次以发现外部 `git init`。
#[derive(Debug, Default)]
pub(crate) struct GitRefreshMonitor {
    /// 正在后台执行的查询键（已知仓库取 `repo_root`，未知取 `cwd`），严格单飞行。
    inflight: HashSet<PathBuf>,
    /// 每个查询键上次发起刷新的时刻。
    last_refresh_at: HashMap<PathBuf, Instant>,
    /// 被 1s 去抖或在途单飞行拦截的高敏事件待补发截止时刻（`key -> (due_at, refresh_cwd)`）。
    pending_urgent: HashMap<PathBuf, (Instant, PathBuf)>,
    /// 上次观察到各窗格 Agent 是否处于 `Working` 态（用于检测 `Working -> Idle`）。
    was_working: HashMap<PaneId, bool>,
    /// 上次观察到的激活工作区稳定标识（首标签页根窗格 ID，避免增删/重排导致下标错位）。
    last_active_workspace: Option<PaneId>,
}

impl GitRefreshMonitor {
    /// 终端重新获得焦点：所有已打开 git 仓库走 1s 去抖即时刷新；
    /// 非 git 工作区补发一次探测以发现外部 `git init`。
    pub(crate) fn on_focus_gained(&mut self, state: &mut AppState, now: Instant) {
        let mut targets = collect_open_git_repos(state);
        let mut seen_non_git = HashSet::new();
        for ws in &state.workspaces {
            if ws.git.is_some() {
                continue;
            }
            let Some(cwd) = ws.cwd.as_ref() else {
                continue;
            };
            if seen_non_git.insert(cwd.clone()) {
                targets.push((cwd.clone(), cwd.clone()));
            }
        }
        for (key, cwd) in targets {
            self.schedule_urgent(state, key, cwd, now);
        }
    }

    /// 返回下一次自动调度的唤醒截止时刻（待补发高敏事件与 5s 周期刷新取最早；跳过在途键与退避期避免空转）。
    pub(crate) fn next_deadline(&self, state: &AppState) -> Option<Instant> {
        let mut next = self
            .pending_urgent
            .iter()
            .filter(|(key, _)| !self.inflight.contains(*key))
            .map(|(_, (at, _))| *at)
            .min();
        for (repo_root, refresh_cwd) in collect_open_git_repos(state) {
            if self.inflight.contains(&repo_root) {
                continue;
            }
            let mut due = self
                .last_refresh_at
                .get(&repo_root)
                .map_or_else(Instant::now, |at| *at + GIT_AUTO_REFRESH_INTERVAL);
            if let Some(retry_at) = git_retry_backoff_until(state, &repo_root, &refresh_cwd) {
                due = due.max(retry_at);
            }
            next = Some(next.map_or(due, |cur| cur.min(due)));
        }
        next
    }

    /// 统一调度 `Working -> Idle` 跃迁、激活工作区切换、待补发事件与 5s 周期刷新，并泵送全部后台查询。
    pub(crate) fn tick_and_pump(
        &mut self,
        state: &mut AppState,
        sender: &mpsc::UnboundedSender<AppEvent>,
        now: Instant,
    ) {
        self.schedule_due_refreshes(state, now);
        self.pump_requests(state, sender, now);
    }

    /// 仅排空 `state.git_requests` 与 `state.trust_resolutions` 并启动后台任务（不触发周期/跃迁扫描）。
    pub(crate) fn pump_requests(
        &mut self,
        state: &mut AppState,
        sender: &mpsc::UnboundedSender<AppEvent>,
        now: Instant,
    ) {
        self.pump_requests_with(state, sender, now, resolve_workspace_git);
        pump_trust_resolutions(state, sender);
    }

    /// 后台结果回投时仅释放自身 `query_key` 的单飞行占用，并把解析出的 `repo_root` 刷新时刻同步回记录。
    pub(crate) fn finish_refresh(&mut self, query_key: &Path, result: &update::GitRefresh) {
        self.inflight.remove(query_key);
        if let update::GitRefresh::Resolved(resolved) = result
            && let Some(repo_root) = resolved.repo_root.as_deref()
            && repo_root != query_key
            && let Some(at) = self.last_refresh_at.get(query_key).copied()
        {
            self.last_refresh_at
                .entry(repo_root.to_path_buf())
                .and_modify(|cur| *cur = (*cur).max(at))
                .or_insert(at);
        }
    }

    fn schedule_urgent(&mut self, state: &mut AppState, key: PathBuf, cwd: PathBuf, now: Instant) {
        let debounced = self
            .last_refresh_at
            .get(&key)
            .is_some_and(|at| now.saturating_duration_since(*at) < GIT_EVENT_DEBOUNCE);
        if self.inflight.contains(&key) || debounced {
            let retry_at = self
                .last_refresh_at
                .get(&key)
                .map_or(now, |at| *at + GIT_EVENT_DEBOUNCE);
            self.pending_urgent
                .entry(key)
                .and_modify(|(cur_at, cur_cwd)| {
                    *cur_at = (*cur_at).min(retry_at);
                    *cur_cwd = cwd.clone();
                })
                .or_insert((retry_at, cwd));
            return;
        }
        self.pending_urgent.remove(&key);
        self.last_refresh_at.insert(key, now);
        update::request_git_refresh(state, &cwd);
    }

    fn schedule_due_refreshes(&mut self, state: &mut AppState, now: Instant) {
        let open_git_repos = collect_open_git_repos(state);
        let repo_cwds: HashMap<PathBuf, PathBuf> = open_git_repos.iter().cloned().collect();

        // 1. 检测所有窗格的 `Working -> Idle` 跃迁（仅对已识别 git 仓库触发即时刷新）。
        let mut live_panes = HashSet::new();
        let mut transitioned_repos = Vec::new();
        let mut seen_transition = HashSet::new();
        for ws in &state.workspaces {
            let repo_root = ws.git.as_ref().map(|g| g.repo_root.clone());
            let mut ws_transitioned = false;
            for tab in &ws.tabs {
                for pane_id in tab.layout.pane_ids() {
                    let Some(pane) = tab.pane(pane_id) else {
                        continue;
                    };
                    live_panes.insert(pane_id);
                    let cur_working = pane
                        .agent
                        .as_ref()
                        .is_some_and(|s| s.state == AgentState::Working);
                    let prev_working = self
                        .was_working
                        .insert(pane_id, cur_working)
                        .unwrap_or(false);
                    if !cur_working && prev_working {
                        ws_transitioned = true;
                    }
                }
            }
            if ws_transitioned
                && let Some(root) = repo_root
                && seen_transition.insert(root.clone())
                && let Some(cwd) = repo_cwds.get(&root).cloned()
            {
                transitioned_repos.push((root, cwd));
            }
        }
        for (root, cwd) in transitioned_repos {
            self.schedule_urgent(state, root, cwd, now);
        }

        // 2. 检测激活工作区切换：用首个标签页的根窗格 ID 追踪身份，避免增删/重排导致下标错位。
        let cur_active = active_workspace_identity(state);
        let prev_active = std::mem::replace(&mut self.last_active_workspace, cur_active);
        if prev_active.is_some()
            && prev_active != cur_active
            && let Some(ws) = state.workspaces.get(state.active_workspace)
            && let Some(cwd) = ws.cwd.clone()
        {
            let (key, refresh_cwd) = if let Some(git) = ws.git.as_ref() {
                let preferred = repo_cwds.get(&git.repo_root).cloned().unwrap_or(cwd);
                (git.repo_root.clone(), preferred)
            } else {
                (cwd.clone(), cwd)
            };
            self.schedule_urgent(state, key, refresh_cwd, now);
        }

        // 3. 清理已关闭窗格与工作区的陈旧状态。
        self.was_working.retain(|id, _| live_panes.contains(id));
        let active_keys: HashSet<PathBuf> = state
            .workspaces
            .iter()
            .filter_map(|ws| {
                if let Some(git) = ws.git.as_ref() {
                    Some(git.repo_root.clone())
                } else {
                    ws.cwd.clone()
                }
            })
            .collect();
        self.last_refresh_at
            .retain(|key, _| active_keys.contains(key) || self.inflight.contains(key));
        self.pending_urgent
            .retain(|key, _| active_keys.contains(key));

        // 4. 派发已到期的去抖补发任务（跳过在途单飞行键）。
        let due_urgent: Vec<(PathBuf, PathBuf)> = self
            .pending_urgent
            .iter()
            .filter(|(key, (due_at, _))| !self.inflight.contains(*key) && *due_at <= now)
            .map(|(key, (_, cwd))| (key.clone(), cwd.clone()))
            .collect();
        for (key, cwd) in due_urgent {
            self.pending_urgent.remove(&key);
            self.last_refresh_at.insert(key, now);
            update::request_git_refresh(state, &cwd);
        }

        // 5. 为所有已打开 git 仓库排入 5s 周期自动刷新（按 `repo_root` 去重，跳过在途与退避期内的仓库）。
        for (repo_root, refresh_cwd) in open_git_repos {
            if self.inflight.contains(&repo_root) {
                continue;
            }
            if git_retry_backoff_until(state, &repo_root, &refresh_cwd)
                .is_some_and(|retry_at| retry_at > now)
            {
                continue;
            }
            let due = self
                .last_refresh_at
                .get(&repo_root)
                .is_none_or(|at| now.saturating_duration_since(*at) >= GIT_AUTO_REFRESH_INTERVAL);
            if due {
                self.pending_urgent.remove(&repo_root);
                self.last_refresh_at.insert(repo_root, now);
                update::request_git_refresh(state, &refresh_cwd);
            }
        }
    }

    fn pump_requests_with<F>(
        &mut self,
        state: &mut AppState,
        sender: &mpsc::UnboundedSender<AppEvent>,
        now: Instant,
        resolver: F,
    ) where
        F: Fn(&Path) -> update::GitRefresh + Clone + Send + 'static,
    {
        let mut dispatched_in_pass = HashSet::new();
        for cwd in update::take_git_requests(state) {
            let query_key = query_key_for_cwd(state, &cwd);
            if !self.inflight.insert(query_key.clone()) {
                // 若该键在进入本批前已处于在途刷新（如 5s 周期刷新早于新建 worktree 发起），
                // 登记进 pending_urgent 以便当前在途完成后立刻补刷，避免丢弃最新变更。
                if !dispatched_in_pass.contains(&query_key) {
                    self.pending_urgent
                        .entry(query_key)
                        .and_modify(|(cur_at, cur_cwd)| {
                            *cur_at = (*cur_at).min(now);
                            *cur_cwd = cwd.clone();
                        })
                        .or_insert((now, cwd));
                }
                continue;
            }
            dispatched_in_pass.insert(query_key.clone());
            self.last_refresh_at.insert(query_key.clone(), now);
            let sender = sender.clone();
            let resolver = resolver.clone();
            let task = move || {
                let guard = GitRefreshGuard::new(sender, query_key, cwd.clone());
                let result = resolver(&cwd);
                guard.finish(result);
            };
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(task);
            } else {
                std::thread::spawn(task);
            }
        }
    }
}

/// 收集所有已打开 git 仓库（按 `repo_root` 去重）：优先选已打开的主 checkout 的 `cwd`，
/// 否则回退到该仓库第一个带 `cwd` 的工作区。
fn collect_open_git_repos(state: &AppState) -> Vec<(PathBuf, PathBuf)> {
    let mut order: Vec<PathBuf> = Vec::new();
    let mut chosen: HashMap<PathBuf, (bool, PathBuf)> = HashMap::new();
    for ws in &state.workspaces {
        let Some(git) = ws.git.as_ref() else {
            continue;
        };
        let Some(cwd) = ws.cwd.as_ref() else {
            continue;
        };
        let is_main = !git.is_linked;
        match chosen.get_mut(&git.repo_root) {
            Some((cur_is_main, cur_cwd)) => {
                if is_main && !*cur_is_main {
                    *cur_is_main = true;
                    *cur_cwd = cwd.clone();
                }
            }
            None => {
                order.push(git.repo_root.clone());
                chosen.insert(git.repo_root.clone(), (is_main, cwd.clone()));
            }
        }
    }
    order
        .into_iter()
        .filter_map(|root| chosen.remove(&root).map(|(_, cwd)| (root, cwd)))
        .collect()
}

/// 取激活工作区的稳定标识（首个标签页的根窗格 ID），不随工作区列表下标移动而变化。
fn active_workspace_identity(state: &AppState) -> Option<PaneId> {
    state
        .workspaces
        .get(state.active_workspace)?
        .tabs
        .first()
        .and_then(|tab| tab.layout.pane_ids().into_iter().next())
}

/// 查询仓库根或刷新路径当前挂起的 `git_retry` 最晚退避截止时刻。
fn git_retry_backoff_until(
    state: &AppState,
    repo_root: &Path,
    refresh_cwd: &Path,
) -> Option<Instant> {
    let by_root = state.git_retry.get(repo_root).map(|r| r.next_at);
    let by_cwd = state.git_retry.get(refresh_cwd).map(|r| r.next_at);
    match (by_root, by_cwd) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

/// 为待查 `cwd` 映射单飞行键：若属于已知 git 仓库则归一到 `repo_root`，否则用 `cwd` 本身。
fn query_key_for_cwd(state: &AppState, cwd: &Path) -> PathBuf {
    for ws in &state.workspaces {
        if let Some(git) = ws.git.as_ref()
            && (ws.cwd.as_deref() == Some(cwd) || git.repo_root == cwd || git.checkout_path == cwd)
        {
            return git.repo_root.clone();
        }
    }
    cwd.to_path_buf()
}

/// 泵送信任仓库根解析请求；结果经 `AppEvent::TrustRootResolved` 回投主循环。
fn pump_trust_resolutions(state: &mut AppState, sender: &mpsc::UnboundedSender<AppEvent>) {
    for resolution in update::take_trust_resolutions(state) {
        let sender = sender.clone();
        let task = move || {
            // 非仓库路径回退自身（此时信任目标就是该路径）。
            let root = git::list_worktrees(&resolution.path)
                .map_or_else(|| resolution.path.clone(), |list| list.repo_root);
            let _ = sender.send(AppEvent::TrustRootResolved {
                path: resolution.path,
                root,
                trigger: resolution.trigger,
            });
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(task);
        } else {
            std::thread::spawn(task);
        }
    }
}

/// 同步解析单个工作区的 git checkout 与 worktree 元数据（可供 `standalone` 首帧恢复复用）。
pub(crate) fn resolve_workspace_git(cwd: &Path) -> update::GitRefresh {
    match git::query_worktrees(cwd) {
        git::WorktreeQuery::Repository(list) => match git::checkout(&list, cwd) {
            Some(checkout) => update::GitRefresh::Resolved(update::ResolvedWorkspaceGit {
                checkout: Some(WorkspaceGit {
                    repo_root: checkout.repo_root,
                    checkout_path: checkout.checkout_path,
                    is_linked: checkout.is_linked,
                    branch: checkout.branch,
                    main_branch: checkout.main_branch,
                }),
                repo_root: Some(list.repo_root),
                worktrees: list.entries,
            }),
            // 列表成功但 cwd 不落在任何 checkout（符号链接/挂载差异等）：状态未知。
            None => update::GitRefresh::Failed,
        },
        git::WorktreeQuery::NotRepository => {
            update::GitRefresh::Resolved(update::ResolvedWorkspaceGit {
                checkout: None,
                repo_root: None,
                worktrees: Vec::new(),
            })
        }
        git::WorktreeQuery::Failed => {
            tracing::warn!(cwd = %cwd.display(), "git workspace metadata query failed");
            update::GitRefresh::Failed
        }
    }
}

#[cfg(test)]
mod tests;
