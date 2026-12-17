//! 侧栏 Agents Git Worktree 会话源 `cwd` 后台补采。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::app::state::AppState;
use crate::app::update;
use crate::db::service::Persistence;
use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::AppEvent;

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

/// 事件循环持有的 Agent Worktree 会话源 `cwd` 补采调度器。
#[derive(Debug, Default)]
pub(crate) struct AgentWorktreeMonitor {
    /// 会话源 `cwd` 同步单飞行标记与代次。
    inflight_sync: bool,
    sync_generation: u64,
    last_sync_at: Option<Instant>,
}

impl AgentWorktreeMonitor {
    /// 返回下一次自动调度的唤醒截止时刻。
    pub(crate) fn next_deadline(&self, state: &AppState) -> Option<Instant> {
        if !self.inflight_sync && has_session_cwd_targets(state) {
            return Some(
                self.last_sync_at
                    .map_or_else(Instant::now, |at| at + SESSION_CWD_SYNC_INTERVAL),
            );
        }
        None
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
mod tests;
