//! 事件层远程 SSH 窗格会话管理、在途连接调度、TOFU 回写与全路径资源释放。

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::time::Instant;

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::overlay::{Overlay, OverlayTarget};
use crate::app::state::{AppState, PaneKind, PaneRemoteState, PaneRemoteStatus, PaneView};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::config::remote::{ParsedRemoteAddr, SaveLearnedHostKeyOutcome};
use crate::pty::{PtyEvent, PtySession};
use crate::remote::{RemoteConnectError, RemoteConnectTarget, RemoteSshSession, connect_ssh};
use crate::terminal::Terminal;
use crate::tiling::PaneId;
use crate::ui::text;

use super::config_reload::DiskConfigWatcher;
use super::{AppEvent, session};

/// 单个终端窗格对应的底层传输会话：本地 PTY 或内置远端 SSH。
pub(crate) enum PaneSession {
    Local(PtySession),
    Remote(RemoteSshSession),
}

impl From<PtySession> for PaneSession {
    fn from(session: PtySession) -> Self {
        Self::Local(session)
    }
}

impl PaneSession {
    pub(crate) fn token(&self) -> u64 {
        match self {
            Self::Local(session) => session.token(),
            Self::Remote(session) => session.token(),
        }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Local(session) => session.write(bytes),
            Self::Remote(session) => session.write(bytes),
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        match self {
            Self::Local(session) => session.resize(cols, rows),
            Self::Remote(session) => session.resize(cols, rows),
        }
    }

    /// 远程会话没有本地进程 PID，自动跳过本机 cwd 轮询与本机 CLI Agent 探测。
    pub(crate) fn process_id(&self) -> Option<u32> {
        match self {
            Self::Local(session) => session.process_id(),
            Self::Remote(_) => None,
        }
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub(crate) fn kill(&mut self) {
        match self {
            Self::Local(session) => session.kill(),
            Self::Remote(session) => session.kill(),
        }
    }

    pub(crate) fn send_group_sigterm(&self) {
        if let Self::Local(session) = self {
            session.send_group_sigterm();
        }
    }

    pub(crate) fn try_reap(&mut self) -> bool {
        match self {
            Self::Local(session) => session.try_reap(),
            Self::Remote(_) => true,
        }
    }

    pub(crate) fn terminate(&mut self, force_immediate: bool) {
        match self {
            Self::Local(session) => session.terminate(force_immediate),
            Self::Remote(session) => session.kill(),
        }
    }

    pub(crate) async fn shutdown_remote(&mut self) {
        if let Self::Remote(session) = self {
            session.shutdown().await;
        }
    }
}

/// 窗格在途 SSH 连接任务表：保证同一窗格至多一个在途握手，取消/关窗/退出时立即中止并释放。
#[derive(Default)]
pub(crate) struct RemoteConnectManager {
    next_connect_id: u64,
    inflight: HashMap<PaneId, (u64, tokio::task::JoinHandle<()>)>,
}

impl RemoteConnectManager {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 是否没有任何在途远程 SSH 连接任务。
    pub(crate) fn is_empty(&self) -> bool {
        self.inflight.is_empty()
    }

    /// 预分配连接代号（用于任务闭包捕获 `connect_id` 后再登记句柄）。
    pub(crate) fn alloc_id(&mut self) -> u64 {
        self.next_id()
    }

    /// 按预分配的 `connect_id` 登记任务，替换并中止旧在途任务。
    pub(crate) fn insert_with_id(
        &mut self,
        pane: PaneId,
        connect_id: u64,
        task: tokio::task::JoinHandle<()>,
    ) {
        if let Some((_, old)) = self.inflight.insert(pane, (connect_id, task)) {
            old.abort();
        }
    }

    /// 校验并移除匹配的在途记录；返回 `true` 表示结果仍有效，返回 `false` 表示已过期/取消。
    pub(crate) fn take_if_matching(&mut self, pane: PaneId, connect_id: u64) -> bool {
        match self.inflight.get(&pane) {
            Some((active_id, _)) if *active_id == connect_id => {
                self.inflight.remove(&pane);
                true
            }
            _ => false,
        }
    }

    /// 取消指定窗格的在途连接任务并中止底层 TCP/SSH 握手。
    pub(crate) fn cancel(&mut self, pane: PaneId) -> bool {
        if let Some((_, task)) = self.inflight.remove(&pane) {
            task.abort();
            true
        } else {
            false
        }
    }

    /// 裁剪已关闭窗格的在途连接任务，防止关闭标签/工作区后后台连接继续挂起。
    pub(crate) fn prune_to_live_panes(&mut self, live: &HashSet<PaneId>) {
        self.inflight.retain(|pane, (_, task)| {
            let keep = live.contains(pane);
            if !keep {
                task.abort();
            }
            keep
        });
    }

    /// 退出 `lx-tui` 时全量中止并释放所有在途 SSH 连接任务。
    pub(crate) fn abort_all(&mut self) -> usize {
        let count = self.inflight.len();
        for (_, (_, task)) in self.inflight.drain() {
            task.abort();
        }
        count
    }

    fn next_id(&mut self) -> u64 {
        self.next_connect_id = self.next_connect_id.saturating_add(1).max(1);
        self.next_connect_id
    }
}

impl Drop for RemoteConnectManager {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// 消费 `Effect::ConnectRemoteHost` 与 `Effect::DisconnectRemoteHost`。
pub(crate) fn apply_remote_effects(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
) -> bool {
    let has_remote = state.effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::ConnectRemoteHost { .. } | Effect::DisconnectRemoteHost { .. }
        )
    });
    if !has_remote {
        return false;
    }

    let mut remaining = Vec::with_capacity(state.effects.len());
    let mut changed = false;
    let mut need_reconcile = false;
    for effect in std::mem::take(&mut state.effects) {
        match effect {
            Effect::ConnectRemoteHost { pane, host_id } => {
                start_remote_connect(state, remote_mgr, sender, pane, &host_id);
                changed = true;
            }
            Effect::DisconnectRemoteHost { pane } => {
                if disconnect_remote_pane(state, sessions, remote_mgr, pane) {
                    need_reconcile = true;
                }
                changed = true;
            }
            other => remaining.push(other),
        }
    }
    state.effects = remaining;
    if need_reconcile {
        session::reconcile_sessions_with_host(state, sessions, sender, host_db);
    }
    changed
}

/// 在后台发起 SSH 连接：连接完成前保留原窗格会话不受影响。
fn start_remote_connect(
    state: &mut AppState,
    remote_mgr: &mut RemoteConnectManager,
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    host_id: &str,
) {
    let Some((cols, rows)) = state
        .pane_anywhere(pane)
        .filter(|p| p.kind == PaneKind::Terminal && p.view == PaneView::Terminal)
        .map(|p| (p.terminal.size().cols, p.terminal.size().rows))
    else {
        return;
    };
    let in_remote_ws = state
        .remote_workspace_host_for_pane(pane)
        .map(str::to_string);
    let ws_display_target = state
        .workspace_for_pane(pane)
        .and_then(|ws| ws.remote.as_ref())
        .map(|r| r.display_target.clone());
    let Some(host) = state.remote_config.host(host_id).cloned() else {
        if let Some(ws_host_id) = in_remote_ws
            && let Some(pane_state) = state.pane_mut_anywhere(pane)
            && !pane_state.is_remote_connected()
        {
            remote_mgr.cancel(pane);
            let target = pane_state
                .remote
                .as_ref()
                .map(|r| r.display_target.clone())
                .or(ws_display_target)
                .unwrap_or_else(|| ws_host_id.clone());
            pane_state.remote = Some(PaneRemoteState {
                host_id: ws_host_id,
                display_target: target,
                status: PaneRemoteStatus::Disconnected {
                    reason: Some(text::REMOTE_HOST_NOT_FOUND.to_string()),
                },
                remote_cwd: None,
            });
        }
        show_pane_toast(state, pane, ToastKind::Warning, text::REMOTE_HOST_NOT_FOUND);
        crate::app::update::sync_mention_root(state);
        return;
    };
    let addr = match host.parsed_addr() {
        Ok(addr) => addr,
        Err(reason) => {
            if in_remote_ws.is_some()
                && let Some(pane_state) = state.pane_mut_anywhere(pane)
                && !pane_state.is_remote_connected()
            {
                remote_mgr.cancel(pane);
                pane_state.remote = Some(PaneRemoteState {
                    host_id: host.id.clone(),
                    display_target: host.display_target(),
                    status: PaneRemoteStatus::Disconnected {
                        reason: Some(reason.clone()),
                    },
                    remote_cwd: None,
                });
            }
            show_pane_toast(
                state,
                pane,
                ToastKind::Danger,
                text::remote_connect_failed_toast(&host.display_target(), &reason),
            );
            crate::app::update::sync_mention_root(state);
            return;
        }
    };

    let display_target = host.display_target();
    let connect_id = remote_mgr.alloc_id();
    let token = session::next_session_token();

    // 若窗格尚未处于 Connected，标记为 Connecting；若已在另一台远端上，保留旧远端态直到新连接成功。
    if let Some(pane_state) = state.pane_mut_anywhere(pane)
        && !pane_state.is_remote_connected()
    {
        pane_state.remote = Some(PaneRemoteState {
            host_id: host.id.clone(),
            display_target: display_target.clone(),
            status: PaneRemoteStatus::Connecting { connect_id },
            remote_cwd: None,
        });
    }
    crate::app::update::sync_mention_root(state);
    show_pane_toast(
        state,
        pane,
        ToastKind::Default,
        text::remote_connecting_toast(&display_target),
    );

    let target = RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        auth: crate::remote::RemoteAuth::from_host(&host),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols,
        rows,
    };
    let event_tx = sender.clone();
    let output_tx = sender.clone();
    let host_id_owned = host.id;
    let display_for_task = display_target;

    let task = tokio::spawn(async move {
        let result = connect_ssh(target, token, move |event| {
            let message = match event {
                PtyEvent::Output(bytes) => AppEvent::PaneOutput(pane, token, bytes),
                PtyEvent::Exited => AppEvent::PaneExit(pane, token),
            };
            let _ = output_tx.send(message);
        })
        .await;
        match result {
            Ok(outcome) => {
                let _ = event_tx.send(AppEvent::RemoteConnected {
                    pane,
                    connect_id,
                    host_id: host_id_owned,
                    display_target: display_for_task,
                    addr,
                    learned_fingerprint: outcome.learned_fingerprint,
                    session: outcome.session,
                });
            }
            Err(error) => {
                let _ = event_tx.send(AppEvent::RemoteConnectFailed {
                    pane,
                    connect_id,
                    display_target: display_for_task,
                    error,
                });
            }
        }
    });
    remote_mgr.insert_with_id(pane, connect_id, task);
}

/// 主动断开或取消远程连接；返回 `true` 表示需要立即重新拉起本地 shell。
pub(crate) fn disconnect_remote_pane(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    pane: PaneId,
) -> bool {
    let had_inflight = remote_mgr.cancel(pane);
    let was_remote_session = sessions.get(&pane).is_some_and(PaneSession::is_remote);
    let in_remote_ws = state.pane_belongs_to_remote_workspace(pane);
    let display_target = state
        .pane_anywhere(pane)
        .and_then(|p| p.remote.as_ref())
        .map(|r| r.display_target.clone());

    if was_remote_session {
        if let Some(mut old) = sessions.remove(&pane) {
            old.kill();
        }
        if in_remote_ws {
            mark_remote_workspace_pane_disconnected(state, pane, None);
            crate::app::update::sync_mention_root(state);
            if let Some(target) = display_target {
                show_pane_toast(
                    state,
                    pane,
                    ToastKind::Default,
                    text::remote_disconnected_toast(&target),
                );
            }
            return false;
        }
        reset_pane_to_local_shell_state(state, pane);
        crate::app::update::sync_mention_root(state);
        if let Some(target) = display_target {
            show_pane_toast(
                state,
                pane,
                ToastKind::Default,
                text::remote_disconnected_toast(&target),
            );
        }
        return true;
    }

    if in_remote_ws {
        if had_inflight {
            mark_remote_workspace_pane_disconnected(state, pane, None);
            crate::app::update::sync_mention_root(state);
        }
    } else if let Some(pane_state) = state.pane_mut_anywhere(pane)
        && pane_state.remote.is_some()
    {
        pane_state.remote = None;
        crate::app::update::sync_mention_root(state);
    }
    if had_inflight && let Some(target) = display_target {
        show_pane_toast(
            state,
            pane,
            ToastKind::Default,
            text::remote_connect_cancelled_toast(&target),
        );
    }
    false
}

/// 后台 SSH 连接成功回投：验证竞态、持久化 TOFU 指纹、替换旧会话、清屏、同步尺寸并启动远端 IO 泵。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_remote_connected(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    disk_config: Option<&mut DiskConfigWatcher>,
    pane: PaneId,
    connect_id: u64,
    host_id: String,
    display_target: String,
    addr: ParsedRemoteAddr,
    learned_fingerprint: Option<String>,
    new_session: RemoteSshSession,
) {
    let config_path = crate::config::remote::remote_config_path().ok();
    handle_remote_connected_with_config_path(
        state,
        sessions,
        remote_mgr,
        disk_config,
        config_path.as_deref(),
        pane,
        connect_id,
        host_id,
        display_target,
        addr,
        learned_fingerprint,
        new_session,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_remote_connected_with_config_path(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    disk_config: Option<&mut DiskConfigWatcher>,
    remote_config_path: Option<&Path>,
    pane: PaneId,
    connect_id: u64,
    host_id: String,
    display_target: String,
    addr: ParsedRemoteAddr,
    learned_fingerprint: Option<String>,
    mut new_session: RemoteSshSession,
) {
    if !remote_mgr.take_if_matching(pane, connect_id)
        || !state
            .pane_anywhere(pane)
            .is_some_and(|p| p.kind == PaneKind::Terminal && p.view == PaneView::Terminal)
    {
        new_session.kill();
        return;
    }

    // TOFU 首次学习到的指纹持久化至 config/remote.json，并同步内存快照避免触发多余磁盘重载；
    // 若并发期间磁盘已记录不同指纹，拒绝切换会话、释放新连接并保留旧会话。
    if let Some(fp) = learned_fingerprint.as_deref()
        && let Some(path) = remote_config_path
    {
        match crate::config::remote::save_learned_host_key_at(path, &host_id, addr, fp) {
            Ok(SaveLearnedHostKeyOutcome::Saved(updated)) => {
                state.remote_config = updated;
                update::sync_remote_workspaces_with_config(state);
                if let Some(watcher) = disk_config {
                    watcher.mark_synced(state);
                }
            }
            Ok(SaveLearnedHostKeyOutcome::Conflict { expected, observed }) => {
                new_session.kill();
                let in_remote_ws = state.pane_belongs_to_remote_workspace(pane);
                let error = RemoteConnectError::HostKeyMismatch { expected, observed };
                let reason = error.short_reason();
                if let Some(pane_state) = state.pane_mut_anywhere(pane)
                    && matches!(
                        pane_state.remote.as_ref().map(|r| &r.status),
                        Some(PaneRemoteStatus::Connecting { connect_id: id }) if *id == connect_id
                    )
                {
                    if in_remote_ws {
                        if let Some(remote) = pane_state.remote.as_mut() {
                            remote.status = PaneRemoteStatus::Disconnected {
                                reason: Some(reason.clone()),
                            };
                        }
                    } else {
                        pane_state.remote = None;
                    }
                }
                show_pane_toast(
                    state,
                    pane,
                    ToastKind::Danger,
                    text::remote_connect_failed_toast(&display_target, &reason),
                );
                crate::app::update::sync_mention_root(state);
                return;
            }
            Ok(SaveLearnedHostKeyOutcome::AlreadyMatched | SaveLearnedHostKeyOutcome::Ignored) => {}
            Err(error) => {
                tracing::warn!(%error, host_id, "failed to persist learned SSH host key");
            }
        }
    }

    let display_target = state
        .remote_config
        .host(&host_id)
        .map(crate::config::remote::RemoteHostConfig::display_target)
        .unwrap_or(display_target);

    if let Some(mut old) = sessions.remove(&pane) {
        old.kill();
    }

    let (cols, rows) = if let Some(pane_state) = state.pane_mut_anywhere(pane) {
        let size = pane_state.terminal.size();
        pane_state.terminal = Terminal::new(size.cols, size.rows);
        pane_state.exited = false;
        pane_state.cwd = None;
        pane_state.cwd_label = None;
        pane_state.agent = None;
        pane_state.terminal_agent_title = None;
        pane_state.pending_launch = None;
        pane_state.terminal_agent_command = None;
        pane_state.restoring_agent = None;
        pane_state.terminal_agent_exited = false;
        pane_state.terminal_agent_session = None;
        pane_state.terminal_agent_worktree = None;
        pane_state.terminal_agent_cwd = None;
        pane_state.terminal_session_cwd = None;
        pane_state.terminal_agent_pid = None;
        pane_state.terminal_in_shell = false;
        pane_state.remote = Some(PaneRemoteState {
            host_id,
            display_target: display_target.clone(),
            status: PaneRemoteStatus::Connected,
            remote_cwd: None,
        });
        (size.cols, size.rows)
    } else {
        new_session.kill();
        return;
    };
    state.agent_last_working_at.remove(&pane);
    clear_pane_terminal_interaction(state, pane);
    close_stale_pane_menu(state, pane);

    // 连接耗时期间窗口可能被缩放，连接成功后补齐一次尺寸同步，安装会话后再启动远端 IO 泵。
    let _ = new_session.resize(cols, rows);
    sessions.insert(pane, PaneSession::Remote(new_session));
    if let Some(PaneSession::Remote(session)) = sessions.get(&pane) {
        session.start();
    }
    crate::app::update::sync_mention_root(state);
    if state
        .prompt_owner()
        .tabs
        .iter()
        .any(|tab| tab.pane(pane).is_some())
    {
        state.prompt.mark_mention_cache_dirty();
    }
    show_pane_toast(
        state,
        pane,
        ToastKind::Default,
        text::remote_connected_toast(&display_target),
    );
}

/// 后台 SSH 连接失败回投：不破坏现有本地终端，仅清理本轮 `Connecting` 标记并弹错误 Toast。
pub(crate) fn handle_remote_connect_failed(
    state: &mut AppState,
    remote_mgr: &mut RemoteConnectManager,
    pane: PaneId,
    connect_id: u64,
    display_target: String,
    error: RemoteConnectError,
) {
    if !remote_mgr.take_if_matching(pane, connect_id) || state.pane_anywhere(pane).is_none() {
        return;
    }
    let in_remote_ws = state.pane_belongs_to_remote_workspace(pane);
    let reason = error.short_reason();
    if let Some(pane_state) = state.pane_mut_anywhere(pane)
        && matches!(
            pane_state.remote.as_ref().map(|r| &r.status),
            Some(PaneRemoteStatus::Connecting { connect_id: id }) if *id == connect_id
        )
    {
        if in_remote_ws {
            if let Some(remote) = pane_state.remote.as_mut() {
                remote.status = PaneRemoteStatus::Disconnected {
                    reason: Some(reason.clone()),
                };
            }
        } else {
            pane_state.remote = None;
        }
    }
    show_pane_toast(
        state,
        pane,
        ToastKind::Danger,
        text::remote_connect_failed_toast(&display_target, &reason),
    );
    crate::app::update::sync_mention_root(state);
}

/// 远端 SSH 会话自然退出或断网：
/// - 本地工作区窗格：取消在途切换、清理远程会话、重置终端并重新拉起本地 shell；
/// - 远程工作区窗格：保留最后屏幕输出并置为 `Disconnected`，严禁回落本机 shell。
pub(crate) fn handle_remote_session_exit(
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
    pane: PaneId,
    token: u64,
) -> bool {
    let matches_remote = sessions
        .get(&pane)
        .is_some_and(|session| session.is_remote() && session.token() == token);
    if !matches_remote {
        return false;
    }
    remote_mgr.cancel(pane);
    if let Some(mut old) = sessions.remove(&pane) {
        old.kill();
    }
    let display_target = state
        .pane_anywhere(pane)
        .and_then(|p| p.remote.as_ref())
        .map(|r| r.display_target.clone());
    let in_remote_ws = state.pane_belongs_to_remote_workspace(pane);
    if in_remote_ws {
        mark_remote_workspace_pane_disconnected(state, pane, None);
    } else {
        reset_pane_to_local_shell_state(state, pane);
    }
    crate::app::update::sync_mention_root(state);
    close_stale_pane_menu(state, pane);
    if let Some(target) = display_target {
        show_pane_toast(
            state,
            pane,
            ToastKind::Default,
            text::remote_disconnected_toast(&target),
        );
    }
    if !in_remote_ws {
        session::reconcile_sessions_with_host(state, sessions, sender, host_db);
    }
    true
}

/// 拦截并处理远程 SSH 相关 `AppEvent`（含远端会话退出自动重起本地 shell）；非远程事件原样交还主分派器。
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_handle_remote_event(
    message: AppEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    remote_mgr: &mut RemoteConnectManager,
    disk_config: &mut DiskConfigWatcher,
    sender: &mpsc::UnboundedSender<AppEvent>,
    host_db: Option<&Path>,
) -> Option<AppEvent> {
    match message {
        AppEvent::RemoteConnected {
            pane,
            connect_id,
            host_id,
            display_target,
            addr,
            learned_fingerprint,
            session,
        } => {
            handle_remote_connected(
                state,
                sessions,
                remote_mgr,
                Some(disk_config),
                pane,
                connect_id,
                host_id,
                display_target,
                addr,
                learned_fingerprint,
                session,
            );
            None
        }
        AppEvent::RemoteConnectFailed {
            pane,
            connect_id,
            display_target,
            error,
        } => {
            handle_remote_connect_failed(
                state,
                remote_mgr,
                pane,
                connect_id,
                display_target,
                error,
            );
            None
        }
        AppEvent::PaneExit(pane, token)
            if handle_remote_session_exit(
                state, sessions, remote_mgr, sender, host_db, pane, token,
            ) =>
        {
            None
        }
        other => Some(other),
    }
}

fn mark_remote_workspace_pane_disconnected(
    state: &mut AppState,
    pane: PaneId,
    reason: Option<String>,
) {
    let fallback_host = state
        .remote_workspace_host_for_pane(pane)
        .map(str::to_string);
    let fallback_target = state
        .workspace_for_pane(pane)
        .and_then(|ws| ws.remote.as_ref())
        .map(|r| r.display_target.clone());
    if let Some(pane_state) = state.pane_mut_anywhere(pane) {
        if let Some(remote) = pane_state.remote.as_mut() {
            remote.status = PaneRemoteStatus::Disconnected { reason };
            remote.remote_cwd = None;
        } else if let Some(host_id) = fallback_host {
            pane_state.remote = Some(PaneRemoteState {
                display_target: fallback_target.unwrap_or_else(|| host_id.clone()),
                host_id,
                status: PaneRemoteStatus::Disconnected { reason },
                remote_cwd: None,
            });
        }
        pane_state.terminal_in_shell = false;
    }
    clear_pane_terminal_interaction(state, pane);
}

fn reset_pane_to_local_shell_state(state: &mut AppState, pane: PaneId) {
    if let Some(pane_state) = state.pane_mut_anywhere(pane) {
        let size = pane_state.terminal.size();
        pane_state.terminal = Terminal::new(size.cols, size.rows);
        pane_state.exited = false;
        pane_state.remote = None;
        pane_state.terminal_in_shell = true;
    }
    clear_pane_terminal_interaction(state, pane);
}

fn clear_pane_terminal_interaction(state: &mut AppState, pane: PaneId) {
    if state.terminal_selection == Some(pane) {
        state.terminal_selection = None;
    }
    if state.terminal_scroll_drag.is_some_and(|(id, _)| id == pane) {
        state.terminal_scroll_drag = None;
    }
    if state
        .selection_autoscroll
        .is_some_and(|plan| plan.pane == pane)
    {
        state.selection_autoscroll = None;
    }
}

fn close_stale_pane_menu(state: &mut AppState, pane: PaneId) {
    if matches!(
        state.overlay,
        Some(Overlay::Menu(ref menu))
            if matches!(menu.target, OverlayTarget::Pane { pane: target, .. } if target == pane)
    ) {
        update::close_overlay(state);
    }
}

fn show_pane_toast(
    state: &mut AppState,
    pane: PaneId,
    kind: ToastKind,
    message: impl Into<String>,
) {
    let toast = Toast::new(kind, message, Some(pane), Instant::now());
    update::show_toast_at(state, Some(pane), toast);
}

#[cfg(test)]
mod tests;
