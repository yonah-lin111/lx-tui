//! 侧栏 Agents Git Worktree 多信号后台探测与低频 git 刷新调度。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::app::state::AppState;
use crate::app::update;
use crate::db::service::Persistence;
use crate::detect::{AgentKind, AgentState};
use crate::tiling::PaneId;

use super::AppEvent;

/// Agent 处于 `Working` 态时低频刷新 `git worktree list` 的周期。
const WORKING_GIT_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// `Working -> Idle` 跃迁触发刷新后的最小去抖间隔。
const TRANSITION_DEBOUNCE: Duration = Duration::from_secs(1);
/// 从 CLI 会话源补采 `cwd` 的轮询周期。
const SESSION_CWD_SYNC_INTERVAL: Duration = Duration::from_millis(1500);

/// 后台从 CLI 会话源补采到的目录更新（含回投时防串台的 PID/会话校验凭证）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCwdUpdate {
    pub pane: PaneId,
    pub kind: AgentKind,
    pub cwd: PathBuf,
    pub expected_pid: Option<u32>,
    pub expected_session_id: Option<String>,
}

/// 事件循环持有的 Agent Worktree 后台探测与刷新调度器。
#[derive(Debug, Default)]
pub(crate) struct AgentWorktreeMonitor {
    /// 每个 `repo_root` 上次发起 git 刷新的时刻。
    last_git_refresh_at: HashMap<PathBuf, Instant>,
    /// 被 1s 去抖拦截的 `Working -> Idle` 跃迁待重试截止时刻。
    pending_transition_at: HashMap<PathBuf, Instant>,
    /// 上一次观察到每个窗格 Agent 是否处于 `Working` 态。
    was_working: HashMap<PaneId, bool>,
    /// 会话源 `cwd` 同步单飞行标记与代次。
    inflight_sync: bool,
    sync_generation: u64,
    last_sync_at: Option<Instant>,
}

impl AgentWorktreeMonitor {
    /// 返回下一次自动调度的唤醒截止时刻。
    pub(crate) fn next_deadline(&self, state: &AppState) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let has_working = state.workspaces.iter().any(|ws| {
            ws.git.is_some()
                && ws.tabs.iter().any(|tab| {
                    tab.layout.pane_ids().into_iter().any(|id| {
                        tab.pane(id).is_some_and(|p| {
                            p.agent
                                .as_ref()
                                .is_some_and(|s| s.state == AgentState::Working)
                        })
                    })
                })
        });
        if has_working {
            let earliest = state
                .workspaces
                .iter()
                .filter_map(|ws| ws.git.as_ref().map(|g| &g.repo_root))
                .map(|root| {
                    self.last_git_refresh_at
                        .get(root)
                        .map_or_else(Instant::now, |at| *at + WORKING_GIT_REFRESH_INTERVAL)
                })
                .min();
            next = earliest;
        }
        if let Some(transition_due) = self.pending_transition_at.values().copied().min() {
            next = Some(match next {
                Some(cur) => cur.min(transition_due),
                None => transition_due,
            });
        }
        if !self.inflight_sync && has_session_cwd_targets(state) {
            let cwd_due = self
                .last_sync_at
                .map_or_else(Instant::now, |at| at + SESSION_CWD_SYNC_INTERVAL);
            next = Some(match next {
                Some(cur) => cur.min(cwd_due),
                None => cwd_due,
            });
        }
        next
    }

    /// 存在活跃 Agent 的 git 仓库：`Working` 态每 5s 刷新，`Working -> Idle` 立即刷新（1s 去抖不丢事件）。
    pub(crate) fn maybe_schedule_git_refresh(&mut self, state: &mut AppState, now: Instant) {
        let mut live_panes = HashSet::new();
        let mut repos_to_refresh: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut pending_transitions: HashMap<PathBuf, Instant> = HashMap::new();

        for ws in &state.workspaces {
            let Some(git) = ws.git.as_ref() else {
                continue;
            };
            let Some(ws_cwd) = ws.cwd.as_ref() else {
                continue;
            };
            let mut has_working = false;
            let mut transitioned_idle = false;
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
                    if cur_working {
                        has_working = true;
                    } else if prev_working {
                        transitioned_idle = true;
                    }
                }
            }
            let pending_at = self.pending_transition_at.get(&git.repo_root).copied();
            if !has_working && !transitioned_idle && pending_at.is_none() {
                continue;
            }
            let wants_transition = transitioned_idle || pending_at.is_some();
            let min_gap = if wants_transition {
                TRANSITION_DEBOUNCE
            } else {
                WORKING_GIT_REFRESH_INTERVAL
            };
            let due = self
                .last_git_refresh_at
                .get(&git.repo_root)
                .is_none_or(|at| now.saturating_duration_since(*at) >= min_gap);
            if due {
                repos_to_refresh
                    .entry(git.repo_root.clone())
                    .or_insert_with(|| ws_cwd.clone());
                self.pending_transition_at.remove(&git.repo_root);
            } else if transitioned_idle {
                let retry_at = self
                    .last_git_refresh_at
                    .get(&git.repo_root)
                    .map_or(now, |at| *at + TRANSITION_DEBOUNCE);
                pending_transitions
                    .entry(git.repo_root.clone())
                    .and_modify(|cur| *cur = (*cur).min(retry_at))
                    .or_insert(retry_at);
            }
        }

        for (root, retry_at) in pending_transitions {
            self.pending_transition_at
                .entry(root)
                .and_modify(|cur| *cur = (*cur).min(retry_at))
                .or_insert(retry_at);
        }

        self.was_working.retain(|id, _| live_panes.contains(id));
        let active_roots: HashSet<&PathBuf> = state
            .workspaces
            .iter()
            .filter_map(|ws| ws.git.as_ref().map(|g| &g.repo_root))
            .collect();
        self.last_git_refresh_at
            .retain(|root, _| active_roots.contains(root));
        self.pending_transition_at
            .retain(|root, _| active_roots.contains(root));

        for (repo_root, refresh_cwd) in repos_to_refresh {
            self.last_git_refresh_at.insert(repo_root, now);
            update::request_git_refresh(state, &refresh_cwd);
        }
    }

    /// 定期从各 CLI 会话元数据（`lx` / `opencode` / `claude` / `codex`）补采工作目录。
    pub(crate) fn maybe_schedule_session_cwd_sync(
        &mut self,
        state: &AppState,
        persistence: &Persistence,
        sender: &mpsc::UnboundedSender<AppEvent>,
        now: Instant,
    ) {
        if self.inflight_sync {
            return;
        }
        let targets = collect_session_cwd_targets(state);
        if targets.is_empty() {
            return;
        }
        if self
            .last_sync_at
            .is_some_and(|at| now.saturating_duration_since(at) < SESSION_CWD_SYNC_INTERVAL)
        {
            return;
        }
        self.inflight_sync = true;
        self.last_sync_at = Some(now);
        self.sync_generation = self.sync_generation.wrapping_add(1);
        let generation = self.sync_generation;
        let lx_db_path = persistence.database_path();
        let sink = sender.clone();

        let task = move || {
            let home = crate::platform::home_dir();
            let opencode_db = home
                .as_ref()
                .map(|h| h.join(".local/share/opencode/opencode.db"));
            let mut updates = Vec::new();
            for (pane_id, kind, session_id, pid) in targets {
                let dir = match kind {
                    AgentKind::Lx => session_id.as_deref().and_then(|sid| {
                        lx_db_path
                            .as_deref()
                            .and_then(|db| crate::db::external_agents::lx_session_cwd_at(db, sid))
                    }),
                    AgentKind::OpenCode => session_id.as_deref().and_then(|sid| {
                        opencode_db.as_deref().and_then(|db| {
                            crate::db::external_agents::opencode_session_directory_at(db, sid)
                        })
                    }),
                    AgentKind::Claude => {
                        pid.and_then(crate::agent_session::discovery::discover_claude_pid_cwd)
                    }
                    AgentKind::Codex => session_id
                        .as_deref()
                        .and_then(crate::agent_session::discovery::discover_codex_session_cwd),
                    AgentKind::Antigravity => None,
                };
                if let Some(cwd) = dir {
                    updates.push(SessionCwdUpdate {
                        pane: pane_id,
                        kind,
                        cwd,
                        expected_pid: pid,
                        expected_session_id: session_id,
                    });
                }
            }
            let _ = sink.send(AppEvent::AgentWorktreeCwdsSynced {
                generation,
                updates,
            });
        };

        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(task);
        } else {
            std::thread::spawn(task);
        }
    }

    pub(crate) fn finish_sync(&mut self, generation: u64) -> bool {
        self.inflight_sync = false;
        generation == self.sync_generation
    }
}

fn has_session_cwd_targets(state: &AppState) -> bool {
    state.all_active_pty_pane_ids().into_iter().any(|id| {
        state.pane_anywhere(id).is_some_and(|pane| {
            pane.restoring_agent.is_none()
                && pane.pending_launch.is_none()
                && pane.agent.as_ref().is_some_and(|snap| {
                    pane.bound_session_id(snap.kind).is_some() || pane.terminal_agent_pid.is_some()
                })
        })
    })
}

fn collect_session_cwd_targets(
    state: &AppState,
) -> Vec<(PaneId, AgentKind, Option<String>, Option<u32>)> {
    let mut out = Vec::new();
    for id in state.all_active_pty_pane_ids() {
        let Some(pane) = state.pane_anywhere(id) else {
            continue;
        };
        if pane.restoring_agent.is_some() || pane.pending_launch.is_some() {
            continue;
        }
        let Some(snap) = pane.agent.as_ref() else {
            continue;
        };
        let sid = pane.bound_session_id(snap.kind).map(str::to_string);
        let pid = pane.terminal_agent_pid;
        if sid.is_some() || pid.is_some() {
            out.push((id, snap.kind, sid, pid));
        }
    }
    out
}

/// 将后台会话源查到的 `cwd` 写入独立的 `terminal_session_cwd` 并触发强信号归属（跳过过时回投）。
pub(crate) fn apply_cwd_updates(state: &mut AppState, updates: Vec<SessionCwdUpdate>) -> bool {
    let mut changed = false;
    for update in updates {
        let Some(pane) = state.pane_anywhere(update.pane) else {
            continue;
        };
        if pane.restoring_agent.is_some() || pane.pending_launch.is_some() {
            continue;
        }
        let Some(snap) = pane.agent.as_ref() else {
            continue;
        };
        if snap.kind != update.kind
            || pane.terminal_agent_pid != update.expected_pid
            || pane.bound_session_id(update.kind) != update.expected_session_id.as_deref()
        {
            continue;
        }
        if pane.terminal_session_cwd.as_ref() == Some(&update.cwd) {
            continue;
        }
        if let Some(target) = state.pane_mut_anywhere(update.pane) {
            target.terminal_session_cwd = Some(update.cwd.clone());
        }
        changed |= update::apply_agent_cwd_signal(state, update.pane, update.kind, &update.cwd);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::WorkspaceGit;
    use crate::app::state::pane::{AgentSessionBinding, PendingAgentLaunch};
    use crate::detect::PaneAgentSnapshot;
    use crate::git::WorktreeEntry;
    use std::path::Path;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lx-tui-event-agent-wt-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::canonicalize(&dir).unwrap_or(dir)
    }

    fn setup_git_state(root: &Path, wt_path: &Path) -> (AppState, PaneId) {
        let mut state = AppState::demo();
        let pane = state.active_tab().layout.focus();
        state.workspaces[0].cwd = Some(root.to_path_buf());
        state.workspaces[0].git = Some(WorkspaceGit {
            repo_root: root.to_path_buf(),
            checkout_path: root.to_path_buf(),
            is_linked: false,
            branch: Some("main".into()),
            main_branch: Some("main".into()),
        });
        state.repo_worktrees.insert(
            root.to_path_buf(),
            vec![
                WorktreeEntry {
                    path: root.to_path_buf(),
                    branch: Some("main".into()),
                    is_bare: false,
                },
                WorktreeEntry {
                    path: wt_path.to_path_buf(),
                    branch: Some("feat-wt".into()),
                    is_bare: false,
                },
            ],
        );
        (state, pane)
    }

    #[test]
    fn transition_debounce_schedules_pending_retry_without_dropping_refresh() {
        let root = temp_dir("debounce");
        let wt = root.join("wt-a");
        let (mut state, pane) = setup_git_state(&root, &wt);
        state.pane_mut_anywhere(pane).unwrap().agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        let mut monitor = AgentWorktreeMonitor::default();
        let t0 = Instant::now();
        monitor.maybe_schedule_git_refresh(&mut state, t0);
        assert_eq!(state.git_requests.len(), 1);
        state.git_requests.clear();

        // 0.3s 后变为 Idle：落在 1s 去抖窗口内，必须登记 pending_transition_at 并在到期后补发。
        state
            .pane_mut_anywhere(pane)
            .unwrap()
            .agent
            .as_mut()
            .unwrap()
            .state = AgentState::Idle;
        let t1 = t0 + Duration::from_millis(300);
        monitor.maybe_schedule_git_refresh(&mut state, t1);
        assert!(state.git_requests.is_empty());
        let deadline = monitor.next_deadline(&state).expect("pending deadline");
        assert!(deadline <= t0 + TRANSITION_DEBOUNCE);

        let t2 = t0 + TRANSITION_DEBOUNCE;
        monitor.maybe_schedule_git_refresh(&mut state, t2);
        assert_eq!(state.git_requests.len(), 1);
        assert!(monitor.next_deadline(&state).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_cwd_updates_separates_session_cwd_and_rejects_stale_pid_or_session() {
        let root = temp_dir("stale");
        let wt = root.join("wt-b");
        std::fs::create_dir_all(&wt).expect("mkdir");
        let (mut state, pane) = setup_git_state(&root, &wt);
        {
            let target = state.pane_mut_anywhere(pane).unwrap();
            target.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Codex,
                state: AgentState::Working,
                title: None,
            });
            target.terminal_agent_pid = Some(100);
            target.terminal_agent_cwd = Some(wt.clone());
            target.set_agent_session(
                AgentKind::Codex,
                Some(AgentSessionBinding {
                    session_id: "sess-1".into(),
                    title: None,
                    manual: false,
                }),
            );
        }

        // PID 或 session_id 不一致时忽略过时回投。
        assert!(!apply_cwd_updates(
            &mut state,
            vec![
                SessionCwdUpdate {
                    pane,
                    kind: AgentKind::Codex,
                    cwd: root.clone(),
                    expected_pid: Some(99),
                    expected_session_id: Some("sess-1".into()),
                },
                SessionCwdUpdate {
                    pane,
                    kind: AgentKind::Codex,
                    cwd: root.clone(),
                    expected_pid: Some(100),
                    expected_session_id: Some("sess-old".into()),
                },
            ],
        ));
        assert!(
            state
                .pane_anywhere(pane)
                .unwrap()
                .terminal_session_cwd
                .is_none()
        );

        // 合法回投仅写入 terminal_session_cwd，不覆写前台 terminal_agent_cwd。
        let _ = apply_cwd_updates(
            &mut state,
            vec![SessionCwdUpdate {
                pane,
                kind: AgentKind::Codex,
                cwd: root.clone(),
                expected_pid: Some(100),
                expected_session_id: Some("sess-1".into()),
            }],
        );
        let p = state.pane_anywhere(pane).unwrap();
        assert_eq!(p.terminal_agent_cwd.as_deref(), Some(wt.as_path()));
        assert_eq!(p.terminal_session_cwd.as_deref(), Some(root.as_path()));

        // pending_launch 期间收集与回投均跳过。
        state.pane_mut_anywhere(pane).unwrap().pending_launch = Some(PendingAgentLaunch {
            command: "codex".into(),
            at: Instant::now() + Duration::from_secs(1),
        });
        assert!(collect_session_cwd_targets(&state).is_empty());
        assert!(!apply_cwd_updates(
            &mut state,
            vec![SessionCwdUpdate {
                pane,
                kind: AgentKind::Codex,
                cwd: wt.clone(),
                expected_pid: Some(100),
                expected_session_id: Some("sess-1".into()),
            }],
        ));
        let _ = std::fs::remove_dir_all(&root);
    }
}
