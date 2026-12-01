//! 侧栏 Agents 会话列表异步加载与运行中切会话后台追踪。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::agent_session::discovery::{discover_claude_pid_session, discover_sessions};
use crate::agent_session::matcher::{
    PaneProbeInput, SessionBindingUpdate, match_workspace_sessions,
};
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::update;
use crate::db::service::Persistence;
use crate::detect::{AgentKind, AgentState};
use crate::tiling::PaneId;

use super::AppEvent;

/// 运行中 Agent 切会话后台轮询节拍。
const AGENT_SESSION_SYNC_INTERVAL: Duration = Duration::from_millis(1500);

/// 事件循环持有的后台会话追踪状态。
#[derive(Debug, Default)]
pub(crate) struct AgentSessionTracker {
    /// 后台同步任务单飞行标记，避免慢磁盘/慢 SQLite 堆积并发任务。
    inflight_sync: bool,
    /// 后台同步任务递增代次：用于丢弃过期任务结果。
    sync_generation: u64,
    /// 上次发起后台同步的时刻。
    last_sync_at: Option<Instant>,
    /// 按 `(normalized_workspace_cwd, kind)` 记忆的最新活跃时间戳基线（Absent = 冷启动未建基线）。
    last_seen_ts: HashMap<(String, AgentKind), i64>,
    /// 已消费的 `(pid, argv_session_id)`：同一 PID 内切会话不再被启动 argv 拉回。
    consumed_argv: HashMap<PaneId, (u32, String)>,
    /// 最近一次探测到的前台进程 `(pid, argv)` 缓存（由 `poll_active_agents` 写入）。
    cached_argv: HashMap<PaneId, (u32, Vec<String>)>,
    /// 最近一次观测到的各运行中窗格 OSC 标题（标题变动立即触发一轮同步）。
    last_osc_titles: HashMap<PaneId, Option<String>>,
}

impl AgentSessionTracker {
    /// 记录一次前台进程探测到的 `(pid, argv)`，供切会话同步复用。
    pub(crate) fn record_foreground_process(
        &mut self,
        pane_id: PaneId,
        pid: u32,
        argv: Vec<String>,
    ) {
        self.cached_argv.insert(pane_id, (pid, argv));
    }

    /// 进程 PID 变更时清除已消费的启动 `argv` 记录。
    pub(crate) fn clear_consumed_argv(&mut self, pane_id: PaneId) {
        self.consumed_argv.remove(&pane_id);
    }

    /// 窗格退回纯 shell 或退出时清理缓存的进程状态。
    pub(crate) fn clear_pane(&mut self, pane_id: PaneId) {
        self.cached_argv.remove(&pane_id);
        self.last_osc_titles.remove(&pane_id);
        self.consumed_argv.remove(&pane_id);
    }

    /// 按当前存活窗格与工作目录裁剪缓存映射，防止已关闭窗格无限滞留。
    pub(crate) fn retain_panes(
        &mut self,
        live_panes: &std::collections::HashSet<PaneId>,
        live_cwds: &std::collections::HashSet<String>,
    ) {
        self.cached_argv.retain(|pane, _| live_panes.contains(pane));
        self.last_osc_titles
            .retain(|pane, _| live_panes.contains(pane));
        self.consumed_argv
            .retain(|pane, _| live_panes.contains(pane));
        self.last_seen_ts
            .retain(|(cwd, _), _| live_cwds.contains(cwd));
    }

    #[cfg(test)]
    pub(crate) fn has_pane(&self, pane_id: PaneId) -> bool {
        self.cached_argv.contains_key(&pane_id)
            || self.last_osc_titles.contains_key(&pane_id)
            || self.consumed_argv.contains_key(&pane_id)
    }

    /// 返回下一次自动同步的唤醒截止时刻（仅当有需要轮询的运行中 Agent 时）。
    pub(crate) fn next_deadline(&self, state: &AppState) -> Option<Instant> {
        if self.inflight_sync || !has_trackable_running_agent(state) {
            return None;
        }
        Some(
            self.last_sync_at
                .map_or_else(Instant::now, |at| at + AGENT_SESSION_SYNC_INTERVAL),
        )
    }
}

fn has_trackable_running_agent(state: &AppState) -> bool {
    state.all_active_pty_pane_ids().into_iter().any(|id| {
        state.pane_anywhere(id).is_some_and(|pane| {
            pane.restoring_agent.is_none()
                && pane.pending_launch.is_none()
                && pane
                    .agent
                    .as_ref()
                    .is_some_and(|snap| snap.kind != AgentKind::Lx)
        })
    })
}

/// 泵送 `Effect::ListAgentSessions`：在 `spawn_blocking` 中只读发现本地历史会话并回投。
pub(crate) fn apply_effects(
    state: &mut AppState,
    persistence: &Persistence,
    sender: &mpsc::UnboundedSender<AppEvent>,
) -> bool {
    if !state
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::ListAgentSessions { .. }))
    {
        return false;
    }
    let effects = std::mem::take(&mut state.effects);
    let mut remaining = Vec::with_capacity(effects.len());
    let mut spawned = false;
    let lx_db_path = persistence.database_path();
    for effect in effects {
        match effect {
            Effect::ListAgentSessions {
                request_id,
                workspace: _,
                pane,
                kind,
                cwd,
            } => {
                let sink = sender.clone();
                let db_path = lx_db_path.clone();
                tokio::task::spawn_blocking(move || {
                    let sessions = discover_sessions(kind, &cwd, db_path.as_deref());
                    let _ = sink.send(AppEvent::AgentSessionsListed {
                        request_id,
                        pane,
                        kind,
                        sessions,
                    });
                });
                spawned = true;
            }
            other => remaining.push(other),
        }
    }
    state.effects = remaining;
    spawned
}

/// 定时或在 OSC 标题变更时发起一轮非阻塞的后台会话同步（单飞行去重）。
pub(crate) fn maybe_schedule_sync(
    tracker: &mut AgentSessionTracker,
    state: &AppState,
    persistence: &Persistence,
    sender: &mpsc::UnboundedSender<AppEvent>,
    now: Instant,
) {
    if tracker.inflight_sync {
        return;
    }

    let focused_pane = state.active_tab().layout.focus();
    let mut grouped: HashMap<(String, AgentKind), (PathBuf, Vec<PaneProbeInput>)> = HashMap::new();
    let mut title_changed = false;

    for pane_id in state.all_active_pty_pane_ids() {
        let Some(pane) = state.pane_anywhere(pane_id) else {
            continue;
        };
        // 启动/重开宽限期或待写命令期间跳过同步，避免陈旧 OSC 标题反咬新绑定。
        if pane.restoring_agent.is_some() || pane.pending_launch.is_some() {
            continue;
        }
        let Some(snap) = pane.agent.as_ref() else {
            continue;
        };
        // Lx 已通过实时 `OSC 777;lx-session` 在 `feed_pane` 同步；仅在尚未绑定且刚由 `argv` 启动时兜底。
        if snap.kind == AgentKind::Lx && pane.bound_session(AgentKind::Lx).is_some() {
            continue;
        }
        let Some(ws_cwd) = pane
            .cwd
            .clone()
            .or_else(|| state.workspace_cwd_for_pane(pane_id))
        else {
            continue;
        };
        let norm_cwd = crate::db::external_agents::normalize_fs_path(&ws_cwd);
        let osc_title = pane.terminal.title().map(str::to_string);
        if tracker.last_osc_titles.get(&pane_id) != Some(&osc_title) {
            tracker.last_osc_titles.insert(pane_id, osc_title.clone());
            title_changed = true;
        }
        let pid = pane.terminal_agent_pid;
        let argv = pid
            .and_then(|current_pid| {
                tracker
                    .cached_argv
                    .get(&pane_id)
                    .filter(|(cached_pid, _)| *cached_pid == current_pid)
                    .map(|(_, argv)| argv.clone())
            })
            .unwrap_or_default();
        let binding = pane.bound_session(snap.kind);
        let input = PaneProbeInput {
            pane_id,
            kind: snap.kind,
            pid,
            argv,
            osc_title,
            is_focused: pane_id == focused_pane,
            is_working: snap.state == AgentState::Working,
            current_session_id: binding.map(|b| b.session_id.clone()),
            current_title: binding.and_then(|b| b.title.clone()),
            manual: binding.is_some_and(|b| b.manual),
            consumed_argv_session: tracker.consumed_argv.get(&pane_id).cloned(),
        };
        grouped
            .entry((norm_cwd, snap.kind))
            .or_insert_with(|| (ws_cwd, Vec::new()))
            .1
            .push(input);
    }

    // 工作区某类 Agent 全员退出后清理对应时间戳基线，避免下次冷启动盲绑离场期间外部旧会话。
    tracker
        .last_seen_ts
        .retain(|key, _| grouped.contains_key(key));

    if grouped.is_empty() {
        return;
    }
    let due_by_timer = tracker
        .last_sync_at
        .is_none_or(|at| now.duration_since(at) >= AGENT_SESSION_SYNC_INTERVAL);
    if !title_changed && !due_by_timer {
        return;
    }

    tracker.inflight_sync = true;
    tracker.last_sync_at = Some(now);
    tracker.sync_generation = tracker.sync_generation.saturating_add(1);
    let generation = tracker.sync_generation;
    let mut last_seen = tracker.last_seen_ts.clone();
    let guard = SyncCompletionGuard::new(sender.clone(), generation, last_seen.clone());
    let lx_db_path = persistence.database_path();

    tokio::task::spawn_blocking(move || {
        let mut all_updates = Vec::new();
        for ((norm_cwd, kind), (cwd, panes)) in grouped {
            let mut claude_pids = HashMap::new();
            if kind == AgentKind::Claude {
                for pane in &panes {
                    if let Some(pid) = pane.pid
                        && let Some(ses_id) = discover_claude_pid_session(pid)
                    {
                        claude_pids.insert(pid, ses_id);
                    }
                }
            }
            let sessions = discover_sessions(kind, &cwd, lx_db_path.as_deref());
            let mut baseline = last_seen.get(&(norm_cwd.clone(), kind)).copied();
            let updates = match_workspace_sessions(&panes, &sessions, &claude_pids, &mut baseline);
            if let Some(ts) = baseline {
                last_seen.insert((norm_cwd, kind), ts);
            }
            all_updates.extend(updates);
        }
        guard.finish(all_updates, last_seen);
    });
}

/// 后台会话同步任务的完成/异常 unwind 兜底守卫：
/// 正常结束经 `finish` 投递结果；若中途 panic unwind，则在 `Drop` 中回投空更新并保留原始基线，
/// 防止 `AgentSessionTracker::inflight_sync` 永久卡在 `true`。
struct SyncCompletionGuard {
    sink: mpsc::UnboundedSender<AppEvent>,
    generation: u64,
    fallback_last_seen: Option<HashMap<(String, AgentKind), i64>>,
}

impl SyncCompletionGuard {
    fn new(
        sink: mpsc::UnboundedSender<AppEvent>,
        generation: u64,
        initial_last_seen: HashMap<(String, AgentKind), i64>,
    ) -> Self {
        Self {
            sink,
            generation,
            fallback_last_seen: Some(initial_last_seen),
        }
    }

    fn finish(
        mut self,
        updates: Vec<SessionBindingUpdate>,
        last_seen_ts: HashMap<(String, AgentKind), i64>,
    ) {
        self.fallback_last_seen = None;
        let _ = self.sink.send(AppEvent::AgentSessionSynced {
            generation: self.generation,
            updates,
            last_seen_ts,
        });
    }
}

impl Drop for SyncCompletionGuard {
    fn drop(&mut self) {
        if let Some(last_seen_ts) = self.fallback_last_seen.take() {
            tracing::error!(
                target: "lx::agent_session",
                generation = self.generation,
                "background session sync terminated abnormally; resetting inflight_sync"
            );
            let _ = self.sink.send(AppEvent::AgentSessionSynced {
                generation: self.generation,
                updates: Vec::new(),
                last_seen_ts,
            });
        }
    }
}

/// 合并后台追踪元数据到 `AgentSessionTracker`（由主事件循环调用）。
pub(crate) fn record_sync_tracker(
    tracker: &mut AgentSessionTracker,
    generation: u64,
    updates: &[SessionBindingUpdate],
    last_seen_ts: HashMap<(String, AgentKind), i64>,
) {
    tracker.inflight_sync = false;
    if generation != tracker.sync_generation {
        return;
    }
    tracker.last_seen_ts = last_seen_ts;
    for update in updates {
        if let Some(consumed) = update.mark_argv_consumed.as_ref() {
            tracker
                .consumed_argv
                .insert(update.pane_id, consumed.clone());
        }
    }
}

/// 将匹配器产出的绑定更新应用到 `AppState`（由 `dispatch::handle_app_event` 调用）。
pub(crate) fn apply_sync_updates(state: &mut AppState, updates: Vec<SessionBindingUpdate>) {
    for update in updates {
        let valid_target = state.pane_anywhere(update.pane_id).is_some_and(|pane| {
            pane.restoring_agent.is_none()
                && pane.pending_launch.is_none()
                && pane.terminal_agent_pid == update.expected_pid
        });
        if !valid_target {
            continue;
        }
        update::sync_pane_agent_session(
            state,
            update.pane_id,
            update.kind,
            update.session_id,
            update.title,
        );
    }
}

#[cfg(test)]
mod tests;
