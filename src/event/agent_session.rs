//! 侧栏 Agents 会话列表异步加载与运行中切会话后台追踪。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::agent_session::discovery::{
    discover_claude_pid_session, discover_sessions, discover_sessions_with_linked_worktrees,
    resolve_git_worktree_scope,
};
use crate::agent_session::matcher::{
    PaneProbeInput, SessionBindingUpdate, match_workspace_sessions, normalize_osc_title,
};
use crate::agent_session::parse_session_from_argv;
use crate::app::effects::Effect;
use crate::app::state::{AppState, Workspace};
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
    /// 观测到外部 Agent OSC 标题从具体会话标题回落到默认品牌/空标题的待消费边沿标记。
    pending_osc_reset: HashSet<PaneId>,
    /// 自上次后台同步快照以来曾处于 `Working` 态的窗格集合（用于 Level 3 识别刚完成短轮次的活跃窗格）。
    recently_working: HashSet<PaneId>,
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

    /// 记录窗格在本轮后台同步周期内曾进入 `Working` 态。
    pub(crate) fn mark_working(&mut self, pane_id: PaneId) {
        self.recently_working.insert(pane_id);
    }

    /// 窗格退回纯 shell 或退出时清理缓存的进程状态。
    pub(crate) fn clear_pane(&mut self, pane_id: PaneId) {
        self.cached_argv.remove(&pane_id);
        self.last_osc_titles.remove(&pane_id);
        self.pending_osc_reset.remove(&pane_id);
        self.consumed_argv.remove(&pane_id);
        self.recently_working.remove(&pane_id);
    }

    /// 按当前存活窗格与工作目录裁剪缓存映射，防止已关闭窗格无限滞留。
    pub(crate) fn retain_panes(
        &mut self,
        live_panes: &HashSet<PaneId>,
        live_cwds: &HashSet<String>,
    ) {
        self.cached_argv.retain(|pane, _| live_panes.contains(pane));
        self.last_osc_titles
            .retain(|pane, _| live_panes.contains(pane));
        self.pending_osc_reset
            .retain(|pane| live_panes.contains(pane));
        self.consumed_argv
            .retain(|pane, _| live_panes.contains(pane));
        self.recently_working
            .retain(|pane| live_panes.contains(pane));
        self.last_seen_ts
            .retain(|(cwd, _), _| live_cwds.contains(cwd));
    }

    #[cfg(test)]
    pub(crate) fn has_pane(&self, pane_id: PaneId) -> bool {
        self.cached_argv.contains_key(&pane_id)
            || self.last_osc_titles.contains_key(&pane_id)
            || self.pending_osc_reset.contains(&pane_id)
            || self.consumed_argv.contains_key(&pane_id)
            || self.recently_working.contains(&pane_id)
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

/// 计算 `(norm_cwd, kind)` 分组与预占用键：`Lx` 按仓库根归位以共享 linked worktree 会话池。
fn session_group_norm_cwd(ws: Option<&Workspace>, ws_cwd: &Path, kind: AgentKind) -> String {
    if kind == AgentKind::Lx
        && let Some(repo_key) = ws.and_then(Workspace::repo_key)
    {
        return crate::db::external_agents::normalize_fs_path(repo_key);
    }
    crate::db::external_agents::normalize_fs_path(ws_cwd)
}

/// 预收集全部工作区所有窗格（运行中、恢复宽限期、待启动及已退出保留态）已绑定的 `session_id`；
/// 同类 Agent 的 `session_id` 全局唯一，按 `AgentKind` 归集可避免 cwd 漂移或冷启动 `ws.git == None` 时漏防串号。
fn collect_pre_claimed_sessions(state: &AppState) -> HashMap<AgentKind, HashSet<String>> {
    let mut pre_claimed: HashMap<AgentKind, HashSet<String>> = HashMap::new();
    for ws in &state.workspaces {
        for tab in &ws.tabs {
            for pane_id in tab.layout.pane_ids() {
                let Some(pane) = tab.pane(pane_id) else {
                    continue;
                };
                let Some((kind, binding)) = pane.terminal_agent_session.as_ref() else {
                    continue;
                };
                pre_claimed
                    .entry(*kind)
                    .or_default()
                    .insert(binding.session_id.clone());
            }
        }
    }
    pre_claimed
}

type SyncGroupEntry = ((String, AgentKind), (PathBuf, bool, Vec<PaneProbeInput>));

/// 同步分组排序：linked worktree 工作区优先于主仓库执行，避免主仓库在汇总全仓库会话池时抢占子工作区活跃会话。
fn order_sync_groups(
    groups: HashMap<(String, AgentKind), (PathBuf, bool, Vec<PaneProbeInput>)>,
) -> Vec<SyncGroupEntry> {
    let mut ordered: Vec<SyncGroupEntry> = groups.into_iter().collect();
    ordered.sort_by(
        |((a_norm, _), (_, a_linked, _)), ((b_norm, _), (_, b_linked, _))| {
            b_linked
                .cmp(a_linked)
                .then_with(|| b_norm.len().cmp(&a_norm.len()))
                .then_with(|| a_norm.cmp(b_norm))
        },
    );
    ordered
}

/// 过滤主仓库同步作用域的 linked worktree 列表：排除已被同 `kind` 独立子工作区占用的目录，防跨工作区 Level 3 抢占。
fn filter_unowned_linked_worktrees(
    linked_worktrees: &[PathBuf],
    owned_workspace_cwds: Option<&HashSet<String>>,
) -> Vec<PathBuf> {
    let Some(owned) = owned_workspace_cwds else {
        return linked_worktrees.to_vec();
    };
    linked_worktrees
        .iter()
        .filter(|path| !owned.contains(&crate::db::external_agents::normalize_fs_path(path)))
        .cloned()
        .collect()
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

    let pre_claimed = collect_pre_claimed_sessions(state);
    let focused_pane = state.active_tab().layout.focus();
    let mut grouped: HashMap<(String, AgentKind), (PathBuf, bool, Vec<PaneProbeInput>)> =
        HashMap::new();
    // 含 `restoring_agent` / `pending_launch` 过渡态在内的存活键集合，防止短暂重启宽限期误删 `last_seen_ts` 基线。
    let mut present_keys: HashSet<(String, AgentKind)> = HashSet::new();
    // 各 Agent 种类当前已作为独立工作区运行/重启/恢复中的目录集合，供主仓库排除避免跨区 Level 3 抢占。
    let mut owned_ws_cwds_by_kind: HashMap<AgentKind, HashSet<String>> = HashMap::new();
    let mut scheduled_idle_panes: Vec<PaneId> = Vec::new();
    let mut scheduled_osc_reset_panes: Vec<PaneId> = Vec::new();
    let mut title_changed = false;

    for pane_id in state.all_active_pty_pane_ids() {
        let Some(pane) = state.pane_anywhere(pane_id) else {
            continue;
        };
        let pane_ws = state.workspace_for_pane(pane_id);
        let base_cwd = state
            .workspace_cwd_for_pane(pane_id)
            .or_else(|| pane.cwd.clone());
        let active_kind = pane
            .agent
            .as_ref()
            .map(|snap| snap.kind)
            .or_else(|| pane.restoring_agent.map(|(kind, _)| kind));
        if let (Some(kind), Some(ws_cwd)) = (active_kind, base_cwd.as_deref()) {
            let norm_cwd = session_group_norm_cwd(pane_ws, ws_cwd, kind);
            present_keys.insert((norm_cwd.clone(), kind));
            owned_ws_cwds_by_kind
                .entry(kind)
                .or_default()
                .insert(crate::db::external_agents::normalize_fs_path(ws_cwd));
        }
        // 启动/重开宽限期或待写命令期间跳过同步，避免陈旧 OSC 标题反咬新绑定。
        if pane.restoring_agent.is_some() || pane.pending_launch.is_some() {
            continue;
        }
        let Some(snap) = pane.agent.as_ref() else {
            continue;
        };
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
        // Lx 已通过实时 `OSC 777;lx-session` 在 `feed_pane` 同步；仅在尚未绑定且 argv 带未消费 `--session` 时入组。
        if snap.kind == AgentKind::Lx {
            if pane.bound_session(AgentKind::Lx).is_some() {
                if let Some(current_pid) = pid
                    && let Some(sid) = parse_session_from_argv(AgentKind::Lx, &argv)
                {
                    tracker.consumed_argv.insert(pane_id, (current_pid, sid));
                }
                continue;
            }
            let has_unconsumed_argv = pid.is_some_and(|current_pid| {
                parse_session_from_argv(AgentKind::Lx, &argv).is_some_and(|sid| {
                    tracker.consumed_argv.get(&pane_id) != Some(&(current_pid, sid))
                })
            });
            if !has_unconsumed_argv {
                continue;
            }
        } else if snap.state == AgentState::Working {
            tracker.mark_working(pane_id);
        }
        let Some(ws_cwd) = base_cwd else {
            continue;
        };
        let discovery_cwd = if snap.kind == AgentKind::Lx {
            pane_ws
                .and_then(Workspace::repo_key)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| ws_cwd.clone())
        } else {
            ws_cwd.clone()
        };
        let is_linked_ws = pane_ws
            .and_then(|ws| ws.git.as_ref())
            .is_some_and(|git| git.is_linked);
        let norm_cwd = session_group_norm_cwd(pane_ws, &ws_cwd, snap.kind);
        let osc_title = pane.terminal.title().map(str::to_string);
        let prev_osc_norm = tracker
            .last_osc_titles
            .get(&pane_id)
            .and_then(|prev| prev.as_deref())
            .and_then(|t| normalize_osc_title(snap.kind, t));
        let next_osc_norm = osc_title
            .as_deref()
            .and_then(|t| normalize_osc_title(snap.kind, t));
        if tracker.last_osc_titles.get(&pane_id) != Some(&osc_title) {
            tracker.last_osc_titles.insert(pane_id, osc_title.clone());
            title_changed = true;
            if snap.kind != AgentKind::Lx {
                if prev_osc_norm.is_some() && next_osc_norm.is_none() {
                    tracker.pending_osc_reset.insert(pane_id);
                } else if next_osc_norm.is_some() {
                    tracker.pending_osc_reset.remove(&pane_id);
                }
            }
        }
        let osc_reset_to_default =
            snap.kind != AgentKind::Lx && tracker.pending_osc_reset.contains(&pane_id);
        let binding = pane.bound_session(snap.kind);
        let is_working = snap.state == AgentState::Working;
        let was_working_since_sync = tracker.recently_working.contains(&pane_id);
        let input = PaneProbeInput {
            pane_id,
            kind: snap.kind,
            pid,
            argv,
            osc_title,
            osc_reset_to_default,
            is_focused: pane_id == focused_pane,
            is_working,
            was_working_since_sync,
            current_session_id: binding.map(|b| b.session_id.clone()),
            current_title: binding.and_then(|b| b.title.clone()),
            manual: binding.is_some_and(|b| b.manual),
            consumed_argv_session: tracker.consumed_argv.get(&pane_id).cloned(),
        };
        if osc_reset_to_default {
            scheduled_osc_reset_panes.push(pane_id);
        }
        if !is_working {
            scheduled_idle_panes.push(pane_id);
        }
        let entry = grouped
            .entry((norm_cwd, snap.kind))
            .or_insert_with(|| (discovery_cwd, is_linked_ws, Vec::new()));
        entry.1 |= is_linked_ws;
        entry.2.push(input);
    }

    // 工作区某类 Agent 全员退出（且无恢复/启动过渡态）后才清理时间戳基线，避免下次冷启动盲绑离场期间旧会话。
    tracker
        .last_seen_ts
        .retain(|key, _| present_keys.contains(key));

    if grouped.is_empty() {
        return;
    }
    let due_by_timer = tracker
        .last_sync_at
        .is_none_or(|at| now.duration_since(at) >= AGENT_SESSION_SYNC_INTERVAL);
    if !title_changed && !due_by_timer {
        return;
    }

    // 仅对本轮已观测为空闲的窗格清掉 `recently_working`；仍在 `Working` 的窗格保留标记，
    // 直到后续同步观测到其切入 `Idle`，避免后台读盘在途 `Working -> Idle` 导致时间戳被吞。
    for pane_id in scheduled_idle_panes {
        tracker.recently_working.remove(&pane_id);
    }
    for pane_id in scheduled_osc_reset_panes {
        tracker.pending_osc_reset.remove(&pane_id);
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
        let mut claimed_by_kind = pre_claimed;
        // 单轮同步内按唯一目录缓存 git worktree 解析结果：既避免同仓库多 Agent 重复拉起 git，
        // 也能在冷启动 `ws.git == None` 时准确识别 linked worktree 以确保排序优先。
        let mut git_scope_cache: HashMap<String, (bool, Vec<PathBuf>)> = HashMap::new();
        for ((norm_cwd, kind), (cwd, is_linked, _)) in &mut grouped {
            if *kind == AgentKind::Lx {
                continue;
            }
            let (resolved_linked, _) = git_scope_cache
                .entry(norm_cwd.clone())
                .or_insert_with(|| resolve_git_worktree_scope(cwd));
            *is_linked |= *resolved_linked;
        }
        for ((norm_cwd, kind), (cwd, is_linked, panes)) in order_sync_groups(grouped) {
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
            let linked_worktrees = if kind == AgentKind::Lx || is_linked {
                Vec::new()
            } else {
                let raw = git_scope_cache
                    .get(&norm_cwd)
                    .map(|(_, list)| list.as_slice())
                    .unwrap_or(&[]);
                filter_unowned_linked_worktrees(raw, owned_ws_cwds_by_kind.get(&kind))
            };
            let sessions = discover_sessions_with_linked_worktrees(
                kind,
                &cwd,
                &linked_worktrees,
                lx_db_path.as_deref(),
            );
            let group_pre_claimed = claimed_by_kind.entry(kind).or_default();
            let mut baseline = last_seen.get(&(norm_cwd.clone(), kind)).copied();
            let updates = match_workspace_sessions(
                &panes,
                &sessions,
                &claude_pids,
                group_pre_claimed,
                &mut baseline,
            );
            if let Some(ts) = baseline {
                last_seen.insert((norm_cwd, kind), ts);
            }
            for update in &updates {
                if let Some(session_id) = update.session_id.as_ref() {
                    group_pre_claimed.insert(session_id.clone());
                }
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
            let pid_matches = pane.terminal_agent_pid == update.expected_pid
                || (update.session_id.is_none() && update.expected_pid.is_none());
            pane.restoring_agent.is_none() && pane.pending_launch.is_none() && pid_matches
        });
        if !valid_target {
            continue;
        }
        match update.session_id {
            Some(session_id) => {
                update::sync_pane_agent_session(
                    state,
                    update.pane_id,
                    update.kind,
                    session_id,
                    update.title,
                );
            }
            None => {
                update::clear_pane_agent_session_from_sync(state, update.pane_id, update.kind);
            }
        }
    }
}

#[cfg(test)]
mod tests;
