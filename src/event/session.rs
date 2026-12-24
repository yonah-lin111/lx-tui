//! PTY 会话对齐、窗口尺寸调整与进程 cwd / Agent 扫描。

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::state::{AppState, PaneKind, home_dir, workspace_label};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::config::Config;
use crate::detect::{STATE_TAIL_LINES, pane_agent_snapshot};
use crate::pty::{PtyEvent, PtyHostContext, PtySession};
use crate::tiling::{self, PaneId};
use crate::tui::Tui;
use crate::ui;
use crate::ui::text;

use super::AppEvent;
use super::remote::{PaneSession, RemoteConnectManager};

/// PTY 输出后的 cwd 去抖检查延迟。
pub(crate) const CWD_CHECK_DELAY: Duration = Duration::from_millis(300);

/// PTY 输出后的 Agent 去抖扫描延迟；与 cwd 检查共用窗口。
pub(crate) const AGENT_CHECK_DELAY: Duration = Duration::from_millis(300);

/// 启动时确定栏宽：右栏取主区可用宽度的 2/5（主区更宽），左栏取配置值。
pub(crate) fn initialize_layout_widths(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
) -> io::Result<()> {
    let size = tui.terminal().size()?;
    let area = Rect::new(0, 0, size.width, size.height);
    state.sidebar_width = config.sidebar_width;
    state.prompt_width = ui::layout::default_side_width(area, config, state.sidebar_collapsed);
    Ok(())
}

/// 当前帧几何：整屏区域、窗格矩形与区域划分；渲染、命中测试与 PTY 尺寸同步共用。
pub(crate) struct Geometry {
    pub(crate) screen: Rect,
    pub(crate) rects: Vec<(PaneId, Rect)>,
    pub(crate) view: ui::layout::ViewLayout,
}

/// 当前终端尺寸下活动标签的窗格几何（含 prompt 栏）与屏幕区域划分。
///
/// 折叠的右列面板不参与命中、选择与尺寸同步，展开时按当前几何恢复；
/// 主区折叠时窗格 PTY 不重排（网格保持折叠前尺寸）。
pub(crate) fn current_geometry(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
) -> io::Result<Geometry> {
    let size = tui.terminal().size()?;
    update::sync_compact_layout(state, size.width, config);
    let screen = Rect::new(0, 0, size.width, size.height);
    let view = ui::layout::compute_for_state(screen, config, state);
    // 折叠的右列面板不参与命中与尺寸同步：主区折叠时窗格 PTY 保持原尺寸。
    // 紧凑全屏面板下主区宽度为 0，同样不重排窗格。
    let mut rects = if view.main_content.width == 0
        || view.main_content.height == 0
        || (!view.compact && state.prompt_left && state.panes_collapsed)
    {
        Vec::new()
    } else {
        tiling::pane_rects(
            &state.active_tab().layout,
            view.main_content,
            config.min_pane_width,
            config.min_pane_height,
        )
    };
    if !state.prompt_collapsed && view.right_panel.width > 0 {
        rects.push((state.prompt.id(), view.right_panel));
    }
    Ok(Geometry {
        screen,
        rects,
        view,
    })
}

/// 同步每帧几何变化：更新窗格尺寸、保留存活窗格缓存、钳制滚动并处理紧凑态切换。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_layout_geometry(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    ui_cache: &mut ui::RenderCache,
    geometry: &Geometry,
    last_rects: &mut Vec<(PaneId, Rect)>,
    last_screen: &mut Rect,
    last_compact: &mut bool,
    dirty: &mut bool,
) {
    let mode_changed = geometry.view.compact != *last_compact;
    if mode_changed {
        super::mouse::hover::reset_pointer_shape();
        *last_compact = geometry.view.compact;
        *dirty = true;
    }
    let view_changed = geometry.screen != *last_screen || mode_changed;
    let rects_changed = geometry.rects != *last_rects || state.prompt_resize_pending;
    let right_tab_needs_reveal =
        state.right_tab != state.right_tab_revealed && geometry.view.right_panel.width > 0;
    if !rects_changed && !view_changed && !right_tab_needs_reveal {
        return;
    }
    if rects_changed {
        update::resize_panes(state, &geometry.rects);
        update::invalidate_task_agent_rows(state);
        state.prompt_resize_pending = false;
        // 仅清理真正关闭的窗格缓存，全屏左/右栏期间暂时隐藏的 lx 窗格保留快照。
        let alive = state.all_lx_pane_ids();
        ui_cache.retain_panes(&alive);
        // 几何变化使自动滚动登记的坐标失效，停止拖拽滚动。
        update::stop_selection_autoscroll(state);
        resize_sessions(sessions, &geometry.rects);
        last_rects.clone_from(&geometry.rects);
    }
    if let Some(rows) = ui::workspace_list_rows(&geometry.view, state) {
        update::clamp_workspace_scroll(state, rows);
    }
    if view_changed {
        reveal_active_tab(state, &geometry.view);
        *last_screen = geometry.screen;
    } else if rects_changed {
        let tab_bar =
            ui::tab_bar::layout(&geometry.view, state.active_workspace(), state.tab_scroll);
        update::set_tab_scroll(state, state.tab_scroll, tab_bar.max_scroll);
    }
    if geometry.view.right_panel.width > 0 {
        if view_changed || right_tab_needs_reveal {
            let revealed = ui::right_panel::reveal_scroll_for(
                geometry.view.right_panel,
                state.right_tab,
                state.right_tab_scroll,
            );
            if update::set_right_tab_scroll(state, revealed) {
                *dirty = true;
            }
            state.right_tab_revealed = state.right_tab;
        } else if rects_changed {
            let layout = ui::right_panel::tab_bar_layout(
                geometry.view.right_panel,
                state.right_tab,
                state.right_tab_scroll,
            );
            if update::set_right_tab_scroll(state, layout.effective_scroll) {
                *dirty = true;
            }
        }
    }
    if rects_changed || view_changed {
        *dirty = true;
    }
}

/// 轮询窗格进程的 cwd：优先取当前前台 Agent 进程 cwd，回退 shell PID；更新各窗格的 cwd 与标题标签。
///
/// 工作区路径在生命周期内不可变，不随窗格 cwd 漂移；窗格退出或读不到 cwd 时保持原值。
pub(crate) fn poll_process_cwds(
    state: &mut AppState,
    sessions: &HashMap<PaneId, PaneSession>,
) -> bool {
    let home = home_dir();
    let mut changed = false;
    for id in state.all_pane_ids() {
        if state.pane_belongs_to_remote_workspace(id)
            || state
                .pane_anywhere(id)
                .is_some_and(crate::app::state::Pane::is_remote_connected)
            || sessions.get(&id).is_some_and(PaneSession::is_remote)
        {
            continue;
        }
        let shell_pid = sessions.get(&id).and_then(PaneSession::process_id);
        let agent_pid = state
            .pane_anywhere(id)
            .and_then(|pane| pane.terminal_agent_pid);
        let Some(cwd) = agent_pid
            .and_then(crate::platform::process_cwd)
            .or_else(|| shell_pid.and_then(crate::platform::process_cwd))
        else {
            continue;
        };
        let label = workspace_label(&cwd, home.as_deref());
        if update::update_pane_cwd(state, id, &cwd, label) {
            changed = true;
        }
    }
    changed
}

/// 扫描当前激活工作区各终端窗格：前台进程定 Agent 身份、终端尾部行定状态；
/// 未识别或非终端窗格清空快照；处于启动恢复宽限窗内且尚未探测到前景进程时暂保快照。
/// 返回是否有变化。
#[cfg(test)]
pub(crate) fn poll_active_agents(
    state: &mut AppState,
    sessions: &HashMap<PaneId, PaneSession>,
) -> bool {
    poll_active_agents_at(state, sessions, Instant::now())
}

/// 可指定时刻的终端 Agent 轮询（便于单元测试验证恢复保护窗口）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn poll_active_agents_at(
    state: &mut AppState,
    sessions: &HashMap<PaneId, PaneSession>,
    now: Instant,
) -> bool {
    poll_active_agents_with_tracker(state, sessions, now, None)
}

/// 非激活标签页的后台 PTY 窗格是否仍需参与 Agent 轮询（恢复宽限期、已识别存活 Agent 或仍持有 `OSC 777;lx-state`）。
fn should_poll_inactive_pane(pane: &crate::app::state::Pane) -> bool {
    pane.restoring_agent.is_some()
        || pane.agent.is_some()
        || pane.terminal.lx_agent_state().is_some()
}

/// 为终端窗格构造 Agent 探测快照：`AgentKind::Lx` 存在 `OSC 777;lx-state` 上报时优先采信，
/// 缺失时回退 `pane_agent_snapshot`（尾行探测）结果以兼容旧版 `lx`。
fn polled_pane_snapshot(
    pane: &crate::app::state::Pane,
    process_name: &str,
) -> Option<crate::detect::PaneAgentSnapshot> {
    let lines = pane.terminal.tail_lines(STATE_TAIL_LINES);
    let title = pane.terminal.title().map(str::to_string);
    let mut snap = pane_agent_snapshot(process_name, &lines, title.as_deref())?;
    if snap.kind == crate::detect::AgentKind::Lx
        && let Some(osc_state) = pane.terminal.lx_agent_state()
    {
        snap.state = osc_state;
    }
    Some(snap)
}

/// 终端 Agent 轮询并同步前台进程 PID / argv 到 `AgentSessionTracker`。
pub(crate) fn poll_active_agents_with_tracker(
    state: &mut AppState,
    sessions: &HashMap<PaneId, PaneSession>,
    now: Instant,
    mut tracker: Option<&mut super::agent_session::AgentSessionTracker>,
) -> bool {
    let mut changed = false;
    let mut ids = state.active_pane_ids();
    for id in state.all_active_pty_pane_ids() {
        if !ids.contains(&id)
            && state
                .pane_anywhere(id)
                .is_some_and(should_poll_inactive_pane)
        {
            ids.push(id);
        }
    }
    for id in ids {
        let Some(pane) = state.pane_anywhere(id) else {
            continue;
        };
        if pane.kind != PaneKind::Terminal
            || pane.exited
            || state.pane_belongs_to_remote_workspace(id)
            || pane.is_remote_connected()
            || sessions.get(&id).is_some_and(PaneSession::is_remote)
        {
            continue;
        }
        let proc_info = sessions
            .get(&id)
            .and_then(PaneSession::process_id)
            .and_then(crate::platform::foreground_process_info);
        let snapshot = proc_info
            .as_ref()
            .and_then(|info| polled_pane_snapshot(pane, &info.name));
        if let Some((expected_kind, deadline)) = pane.restoring_agent {
            if snapshot
                .as_ref()
                .is_some_and(|snap| snap.kind == expected_kind)
            {
                if let Some(target) = state.pane_mut_anywhere(id) {
                    target.restoring_agent = None;
                }
            } else if snapshot.is_none() && now < deadline {
                continue;
            } else if let Some(target) = state.pane_mut_anywhere(id) {
                target.restoring_agent = None;
            }
        }
        let agent_cwd = if snapshot.is_some() {
            proc_info
                .as_ref()
                .and_then(|info| crate::platform::process_cwd(info.pid))
        } else {
            None
        };
        if apply_polled_pane_agent(
            state,
            id,
            proc_info.as_ref(),
            snapshot,
            agent_cwd,
            tracker.as_deref_mut(),
        ) {
            changed = true;
        }
    }
    changed
}

/// 将单窗格前台进程与 Agent 快照探测结果应用到状态和 `AgentSessionTracker`。
pub(crate) fn apply_polled_pane_agent(
    state: &mut AppState,
    id: PaneId,
    proc_info: Option<&crate::platform::ForegroundProcess>,
    snapshot: Option<crate::detect::PaneAgentSnapshot>,
    agent_cwd: Option<std::path::PathBuf>,
    tracker: Option<&mut super::agent_session::AgentSessionTracker>,
) -> bool {
    let mut changed = false;
    let mut detected_agent_cwd: Option<(crate::detect::AgentKind, std::path::PathBuf)> = None;
    let mut fast_restart_cleared_session = false;
    let mut fast_restart_cleared_title = false;
    if let Some(target) = state.pane_mut_anywhere(id) {
        if let Some(snap) = snapshot.as_ref()
            && let Some(info) = proc_info
        {
            let pid_changed = target.terminal_agent_pid != Some(info.pid);
            let pid_replaced = target
                .terminal_agent_pid
                .is_some_and(|prev| prev != info.pid);
            let prev_same_kind = target
                .agent
                .as_ref()
                .is_some_and(|prev| prev.kind == snap.kind);
            let prev_was_working = !pid_replaced
                && target.agent.as_ref().is_some_and(|prev| {
                    prev.kind == snap.kind && prev.state == crate::detect::AgentState::Working
                });
            // 300ms 内同类 Agent 快重启：清掉上一进程残留的会话绑定；
            // `Lx` 若新进程 `--session` 与当前绑定一致（启动 OSC 先到），保留新会话不误删。
            if pid_replaced && prev_same_kind {
                let keep_matching_lx_session = snap.kind == crate::detect::AgentKind::Lx
                    && crate::agent_session::parse_session_from_argv(
                        crate::detect::AgentKind::Lx,
                        &info.argv,
                    )
                    .as_deref()
                        == target.bound_session_id(crate::detect::AgentKind::Lx)
                    && target
                        .bound_session_id(crate::detect::AgentKind::Lx)
                        .is_some();
                if !keep_matching_lx_session {
                    if target.terminal_agent_session.take().is_some() {
                        changed = true;
                        fast_restart_cleared_session = true;
                    }
                    if target.terminal_agent_title.take().is_some() {
                        changed = true;
                        fast_restart_cleared_session = true;
                        fast_restart_cleared_title = true;
                    }
                    target.terminal_session_cwd = None;
                    if target
                        .terminal_agent_worktree
                        .as_ref()
                        .is_some_and(|(wt_kind, b)| *wt_kind == snap.kind && !b.manual)
                    {
                        target.terminal_agent_worktree = None;
                        changed = true;
                        fast_restart_cleared_session = true;
                    }
                    target.terminal.clear_lx_session_id();
                }
            }
            target.terminal_agent_pid = Some(info.pid);
            target.terminal_in_shell = false;
            if target.terminal_agent_cwd != agent_cwd {
                target.terminal_agent_cwd = agent_cwd.clone();
                if let Some(cwd) = agent_cwd {
                    detected_agent_cwd = Some((snap.kind, cwd));
                }
            }
            if target.terminal_agent_command.is_none() {
                target.terminal_agent_command = Some(derive_manual_agent_command(snap.kind, info));
            }
            if let Some(t) = tracker {
                if pid_replaced {
                    t.clear_pane(id);
                } else if pid_changed {
                    t.clear_consumed_argv(id);
                }
                t.record_foreground_process(id, info.pid, info.argv.clone());
                if snap.state == crate::detect::AgentState::Working || prev_was_working {
                    t.mark_working(id);
                }
            }
        } else if snapshot.is_none() {
            target.terminal_agent_pid = None;
            target.terminal_agent_cwd = None;
            target.terminal_session_cwd = None;
            target.terminal_in_shell = is_idle_shell_process(proc_info);
            if let Some(t) = tracker {
                t.clear_pane(id);
            }
        }
    }
    if fast_restart_cleared_title {
        if let Some(workspace_idx) = state
            .workspaces
            .iter()
            .position(|ws| ws.tabs.iter().any(|tab| tab.pane(id).is_some()))
        {
            update::clear_pending_agent_title_sync_if_unbound(state, workspace_idx);
        }
        update::close_agent_overlays_for_pane(state, id);
    }
    if fast_restart_cleared_session {
        update::mark_pane_layout_dirty(state, id);
    }
    if update::update_pane_agent(state, id, snapshot) {
        changed = true;
    }
    if let Some((kind, cwd)) = detected_agent_cwd
        && update::apply_agent_cwd_signal(state, id, kind, &cwd)
    {
        changed = true;
    }
    changed
}

fn is_idle_shell_process(proc_info: Option<&crate::platform::ForegroundProcess>) -> bool {
    let Some(info) = proc_info else {
        return true;
    };
    let lower = info.name.trim().to_ascii_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    matches!(
        base,
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "ksh"
            | "csh"
            | "tcsh"
            | "nu"
            | "xonsh"
            | "elvish"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "ash"
    )
}

fn derive_manual_agent_command(
    kind: crate::detect::AgentKind,
    info: &crate::platform::ForegroundProcess,
) -> String {
    if let Some(argv0) = info.argv.first()
        && crate::detect::identify_agent(argv0) == Some(kind)
    {
        return crate::platform::shell_quote_path(Path::new(argv0));
    }
    if crate::detect::identify_agent(&info.name) == Some(kind) {
        return crate::platform::shell_quote_path(Path::new(&info.name));
    }
    crate::detect::launch_names(kind)[0].to_string()
}

static NEXT_PTY_TOKEN: AtomicU64 = AtomicU64::new(1);

/// 分配单调递增的窗格会话代次令牌（本地 PTY 与远端 SSH 共用）。
pub(crate) fn next_session_token() -> u64 {
    NEXT_PTY_TOKEN.fetch_add(1, Ordering::Relaxed)
}

/// 执行终端 PTY 生命周期效应（`RestartPanePty`）：先杀掉并移除旧 PTY，再立即原地重建。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_pty_effects(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
) -> bool {
    apply_pty_effects_with_host(state, sessions, sender, None)
}

/// 执行终端 PTY 生命周期效应并透传宿主数据库路径。
pub(crate) fn apply_pty_effects_with_host(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
) -> bool {
    apply_pty_effects_with_tracker(state, sessions, sender, host_db, None, None)
}

/// 执行终端 PTY 生命周期效应，并在重启窗格时清理会话追踪器与远程连接态。
pub(crate) fn apply_pty_effects_with_tracker(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
    mut tracker: Option<&mut super::agent_session::AgentSessionTracker>,
    mut remote_mgr: Option<&mut RemoteConnectManager>,
) -> bool {
    if !state
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::RestartPanePty { .. }))
    {
        return false;
    }
    let effects = std::mem::take(&mut state.effects);
    let mut remaining = Vec::with_capacity(effects.len());
    let mut restarted = false;
    for effect in effects {
        if let Effect::RestartPanePty { pane } = effect {
            if let Some(ref mut mgr) = remote_mgr {
                mgr.cancel(pane);
            }
            if let Some(pane_state) = state.pane_mut_anywhere(pane) {
                pane_state.remote = None;
            }
            if let Some(mut old) = sessions.remove(&pane) {
                old.kill();
            }
            if let Some(ref mut tracker) = tracker {
                tracker.clear_pane(pane);
            }
            restarted = true;
        } else {
            remaining.push(effect);
        }
    }
    state.effects = remaining;
    if restarted {
        reconcile_sessions_with_host(state, sessions, sender, host_db);
    }
    restarted
}

/// 按状态对齐 PTY 会话：新增终端窗格启动会话，被移除或非终端的窗格终止会话；幂等。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn reconcile_sessions(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
) {
    reconcile_sessions_with_host(state, sessions, sender, None);
}

/// 按状态对齐 PTY 会话并向新启动窗格注入 `LX_TUI_HOST_EXE` / `LX_TUI_HOST_DB`。
pub(crate) fn reconcile_sessions_with_host(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
) -> bool {
    let mut removed = false;
    sessions.retain(|id, session| {
        let alive = state
            .pane_anywhere(*id)
            .is_some_and(|pane| pane.kind == PaneKind::Terminal);
        if !alive {
            session.kill();
            removed = true;
        }
        alive
    });
    for id in state.all_active_pty_pane_ids() {
        if sessions.contains_key(&id) {
            continue;
        }
        let Some(pane) = state.pane_anywhere(id) else {
            continue;
        };
        if pane.kind != PaneKind::Terminal {
            continue;
        }
        if let Some(host_id) = state.remote_workspace_host_for_pane(id).map(str::to_string) {
            if pane.remote.is_none()
                && !state.effects.iter().any(|effect| {
                    matches!(effect, Effect::ConnectRemoteHost { pane: p, .. } if *p == id)
                })
            {
                state
                    .effects
                    .push(Effect::ConnectRemoteHost { pane: id, host_id });
            }
            continue;
        }
        let size = pane.terminal.size();
        let sink = sender.clone();
        let cwd = state.workspace_cwd_for_pane(id);
        let token = NEXT_PTY_TOKEN.fetch_add(1, Ordering::Relaxed);
        let host = PtyHostContext::from_current_process(host_db.map(Path::to_path_buf));
        let result =
            PtySession::spawn_with_host(id, size.cols, size.rows, cwd, host, move |event| {
                let message = match event {
                    PtyEvent::Output(bytes) => AppEvent::PaneOutput(id, token, bytes),
                    PtyEvent::Exited => AppEvent::PaneExit(id, token),
                };
                let _ = sink.send(message);
            });
        match result {
            Ok(mut session) => {
                session.set_token(token);
                sessions.insert(id, PaneSession::Local(session));
                let spawn_now = Instant::now();
                if let Some(pane) = state.pane_mut_anywhere(id) {
                    if let Some(launch) = pane.pending_launch.as_mut() {
                        launch.at = spawn_now + update::AGENT_LAUNCH_DELAY;
                    }
                    if let Some((_, deadline)) = pane.restoring_agent.as_mut() {
                        *deadline = spawn_now + crate::db::service::TERMINAL_AGENT_RESTORE_GRACE;
                    }
                }
            }
            Err(error) => tracing::error!(pane = id.raw(), %error, "pty spawn failed"),
        }
    }
    removed
}

/// 随几何变化同步 PTY 窗口尺寸。
pub(crate) fn resize_sessions(
    sessions: &mut HashMap<PaneId, PaneSession>,
    rects: &[(PaneId, Rect)],
) {
    for (id, rect) in rects {
        let (cols, rows) = tiling::pane_inner_size(*rect);
        if let Some(session) = sessions.get_mut(id)
            && let Err(error) = session.resize(cols, rows)
        {
            tracing::warn!(pane = id.raw(), %error, "pty resize failed");
        }
    }
}

/// 处理 PTY 读线程回传的输出字节；仅当会话代号仍匹配当前活跃 PTY 时喂入终端。
pub(crate) fn handle_pane_output(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    id: PaneId,
    token: u64,
    bytes: &[u8],
) {
    if sessions
        .get(&id)
        .is_some_and(|session| session.token() == token)
    {
        let responses = update::feed_pane(state, id, bytes);
        if !responses.is_empty() {
            write_to_pane(sessions, id, &responses);
        }
    }
}

/// 处理 PTY 读线程回传的退出事件；丢弃已被重启/替换的旧 PTY 迟到 EOF。
pub(crate) fn handle_pane_exit(
    state: &mut AppState,
    sessions: &HashMap<PaneId, PaneSession>,
    id: PaneId,
    token: u64,
) {
    if sessions
        .get(&id)
        .is_some_and(|session| session.token() == token)
    {
        update::mark_pane_exited(state, id);
    }
}

/// 向指定窗格对应的 PTY 会话写入字节。
pub(crate) fn write_to_pane(sessions: &mut HashMap<PaneId, PaneSession>, id: PaneId, bytes: &[u8]) {
    if let Some(session) = sessions.get_mut(&id)
        && let Err(error) = session.write(bytes)
    {
        tracing::error!(pane = id.raw(), %error, "pty write failed");
    }
}

/// 到点向新建 Agent 标签的 shell 写入启动命令；返回状态是否变化。
///
/// 新建标签的 PTY 由 `reconcile_sessions` 懒启动，因此命令必须排队等待；写入失败
/// 时清掉队列并提示，保留空白终端供用户手动输入。
pub(crate) fn flush_pending_agent_launches(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
) -> bool {
    flush_pending_agent_launches_at(state, sessions, Instant::now())
}

/// 到期判断与写入的显式时刻版本：测试不依赖真实时钟。
pub(crate) fn flush_pending_agent_launches_at(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    now: Instant,
) -> bool {
    let mut launches = Vec::new();
    for id in state.all_active_pty_pane_ids() {
        if state.pane_belongs_to_remote_workspace(id)
            || sessions.get(&id).is_some_and(PaneSession::is_remote)
        {
            continue;
        }
        let Some(pane) = state.pane_mut_anywhere(id) else {
            continue;
        };
        if pane.kind != PaneKind::Terminal || pane.is_remote_connected() {
            continue;
        }
        let Some(launch) = pane.pending_launch.as_ref() else {
            continue;
        };
        if launch.at > now {
            continue;
        }
        let command = launch.command.clone();
        pane.pending_launch = None;
        launches.push((id, command));
    }
    if launches.is_empty() {
        return false;
    }
    for (id, command) in launches {
        let bytes = agent_launch_bytes(&command);
        let written = sessions
            .get_mut(&id)
            .is_some_and(|session| session.write(&bytes).is_ok());
        if !written {
            tracing::warn!(pane = id.raw(), %command, "agent launch write failed");
            update::show_toast_at(
                state,
                Some(id),
                Toast::new(
                    ToastKind::Danger,
                    text::TOAST_AGENT_LAUNCH_FAILED,
                    Some(id),
                    Instant::now(),
                ),
            );
        }
    }
    true
}

/// 启动命令的写入字节：命令 + 回车（与 `input/encode.rs` 的 Enter 编码一致）。
pub(crate) fn agent_launch_bytes(command: &str) -> Vec<u8> {
    format!("{command}\r").into_bytes()
}

/// 保证当前工作区在列表可见范围内（创建/切换/关闭后调用）。
pub(crate) fn ensure_workspace_visible(state: &mut AppState, view: &ui::layout::ViewLayout) {
    if let Some(rows) = ui::workspace_list_rows(view, state) {
        update::ensure_workspace_visible(state, rows);
    }
}

/// 保证激活标签在标签栏可见范围内（切换/创建/关闭后调用）。
pub(crate) fn reveal_active_tab(state: &mut AppState, view: &ui::layout::ViewLayout) {
    let workspace = state.active_workspace();
    let tab_bar = ui::tab_bar::layout(view, workspace, state.tab_scroll);
    let offset = ui::tab_bar::reveal_scroll(&tab_bar, workspace);
    let max = tab_bar.max_scroll;
    update::set_tab_scroll(state, offset, max);
}

/// 当异步效应（如工作区恢复/新建终端标签）改变了当前工作区或激活标签时，补齐滚入可视区。
pub(crate) fn reveal_ws_tab_if_changed(
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    last: &mut (usize, usize, usize),
    dirty: &mut bool,
) {
    let current = (
        state.active_workspace,
        state.active_workspace().active_tab,
        state.active_workspace().tabs.len(),
    );
    if current == *last {
        return;
    }
    if current.0 != last.0 {
        ensure_workspace_visible(state, view);
    }
    reveal_active_tab(state, view);
    *last = current;
    *dirty = true;
}

#[cfg(test)]
mod tests;
