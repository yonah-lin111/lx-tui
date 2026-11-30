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

/// 事件循环持有的 Agent Worktree 后台探测与刷新调度器。
#[derive(Debug, Default)]
pub(crate) struct AgentWorktreeMonitor {
    /// 每个 `repo_root` 上次发起 git 刷新的时刻。
    last_git_refresh_at: HashMap<PathBuf, Instant>,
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

    /// 存在活跃 Agent 的 git 仓库：`Working` 态每 5s 刷新，`Working -> Idle` 立即刷新（1s 去抖）。
    pub(crate) fn maybe_schedule_git_refresh(&mut self, state: &mut AppState, now: Instant) {
        let mut live_panes = HashSet::new();
        let mut repos_to_refresh: HashMap<PathBuf, PathBuf> = HashMap::new();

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
            if !has_working && !transitioned_idle {
                continue;
            }
            let min_gap = if transitioned_idle {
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
            }
        }

        self.was_working.retain(|id, _| live_panes.contains(id));
        let active_roots: HashSet<&PathBuf> = state
            .workspaces
            .iter()
            .filter_map(|ws| ws.git.as_ref().map(|g| &g.repo_root))
            .collect();
        self.last_git_refresh_at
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
                if let Some(dir) = dir {
                    updates.push((pane_id, kind, dir));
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
            pane.agent.as_ref().is_some_and(|snap| {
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

/// 将后台会话源查到的实时 `cwd` 同步进状态并触发强信号归属。
pub(crate) fn apply_cwd_updates(
    state: &mut AppState,
    updates: Vec<(PaneId, AgentKind, PathBuf)>,
) -> bool {
    let mut changed = false;
    for (pane_id, kind, cwd) in updates {
        let is_same_kind = state
            .pane_anywhere(pane_id)
            .and_then(|p| p.agent.as_ref())
            .is_some_and(|s| s.kind == kind);
        if !is_same_kind {
            continue;
        }
        if let Some(pane) = state.pane_mut_anywhere(pane_id) {
            pane.terminal_agent_cwd = Some(cwd.clone());
        }
        changed |= update::apply_agent_cwd_signal(state, pane_id, kind, &cwd);
    }
    changed
}
