//! 侧栏 Agents 会话绑定、点击重开、动态同步与解绑更新逻辑。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::agent_session::{AgentSessionSummary, build_resume_command, strip_resume_args};
use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{BindSessionDialog, Overlay};
use crate::app::state::{AgentSessionBinding, AppState, PendingAgentLaunch};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::tiling::PaneId;

use super::menu::close_overlay;
use super::pane::{focus_agent_pane, resolve_fallback_agent_command, restart_terminal_agent};
use super::workspace;

const ACTIVATE_AGENT_RESTORE_GRACE: Duration = Duration::from_secs(5);

/// 左键点击左侧栏 Agents 条目：
/// - 运行中：切换 Tab 并聚焦窗格；
/// - 已退出且绑定了 `session_id`：切换 Tab、聚焦窗格并自动以 resume 命令重新拉起对应对话；
/// - 已退出但未绑定 `session_id`：仅切换 Tab 并聚焦窗格。
pub fn activate_agent_item(state: &mut AppState, pane_id: PaneId) -> bool {
    let focused = focus_agent_pane(state, pane_id);
    if !focused {
        return false;
    }
    let ws_idx = state.active_workspace;
    let Some((tab_idx, kind, session_id, pty_exited, in_shell, raw_cmd)) =
        state.workspaces.get(ws_idx).and_then(|ws| {
            ws.tabs.iter().enumerate().find_map(|(tab_idx, tab)| {
                let pane = tab.pane(pane_id)?;
                if pane.agent.is_some() || !pane.terminal_agent_exited {
                    return None;
                }
                let (kind, binding) = pane.terminal_agent_session.as_ref()?;
                Some((
                    tab_idx,
                    *kind,
                    binding.session_id.clone(),
                    pane.exited,
                    pane.terminal_in_shell,
                    pane.terminal_agent_command.clone(),
                ))
            })
        })
    else {
        return true;
    };

    if pty_exited || !in_shell {
        return restart_terminal_agent(state, ws_idx, tab_idx, pane_id, kind);
    }

    // 底层处于空闲交互 shell：清掉残留终端标题与旧 lx 会话缓存后，直接向存活 PTY 写入 resume 命令。
    let fallback = resolve_fallback_agent_command(state, kind);
    let base_cmd = raw_cmd
        .as_deref()
        .map(|cmd| strip_resume_args(kind, cmd))
        .filter(|cmd| !cmd.is_empty())
        .unwrap_or(fallback);
    let launch_cmd = build_resume_command(kind, &base_cmd, Some(&session_id));
    let now = Instant::now();
    if let Some(pane) = state.pane_mut_anywhere(pane_id) {
        pane.terminal.clear_title();
        pane.terminal.clear_lx_session_id();
        pane.terminal_session_cwd = None;
        pane.terminal_agent_exited = false;
        pane.terminal_in_shell = false;
        pane.terminal_agent_command = Some(base_cmd);
        pane.agent = Some(PaneAgentSnapshot {
            kind,
            state: AgentState::Idle,
            title: None,
        });
        pane.pending_launch = Some(PendingAgentLaunch {
            command: launch_cmd,
            at: now,
        });
        pane.restoring_agent = Some((kind, now + ACTIVATE_AGENT_RESTORE_GRACE));
    }
    workspace::mark_workspace_layout_dirty(state, ws_idx);
    true
}

/// 打开 `Bind session` 居中模态弹窗并发出异步本地会话发现效应。
pub fn open_bind_session_dialog(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) {
    let Some(ws) = state.workspaces.get(workspace) else {
        return;
    };
    let Some(pane_state) = ws.tabs.get(tab).and_then(|t| t.pane(pane)) else {
        return;
    };
    if !pane_state.accepts_agent_title(kind) {
        return;
    }
    let current_session_id = pane_state.bound_session_id(kind).map(str::to_string);
    let cwd = pane_state
        .cwd
        .clone()
        .or_else(|| ws.cwd.clone())
        .unwrap_or_else(|| PathBuf::from("."));

    state.bind_session_request_seq = state.bind_session_request_seq.saturating_add(1);
    let request_id = state.bind_session_request_seq;
    state.bind_session_click = None;
    state.bind_session_scroll_drag = None;
    state.overlay = Some(Overlay::BindSession(BindSessionDialog::new(
        request_id,
        workspace,
        tab,
        pane,
        kind,
        current_session_id,
    )));
    state.effects.push(Effect::ListAgentSessions {
        request_id,
        workspace,
        pane,
        kind,
        cwd,
    });
}

/// 异步历史会话列表返回：按 `request_id` / `pane` / `kind` 核对无误后填充弹窗。
pub fn on_agent_sessions_listed(
    state: &mut AppState,
    request_id: u64,
    pane: PaneId,
    kind: AgentKind,
    sessions: Vec<AgentSessionSummary>,
) -> bool {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.request_id != request_id || dialog.pane != pane || dialog.kind != kind {
        return false;
    }
    dialog.set_sessions(sessions);
    true
}

/// 上下移动 `Bind session` 弹窗高亮；返回是否变化。
pub fn move_bind_session_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.move_selection(delta)
}

/// 鼠标点选 `Bind session` 弹窗某一行；返回是否变化。
pub fn set_bind_session_selection(state: &mut AppState, index: usize) -> bool {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.select(index)
}

/// `Bind session` 弹窗行双击判定。
pub fn bind_session_double_click(state: &mut AppState, index: usize, now: Instant) -> bool {
    if !matches!(state.overlay, Some(Overlay::BindSession(_))) {
        return false;
    }
    let double = state.bind_session_click.is_some_and(|(last, at)| {
        last == index
            && now.saturating_duration_since(at) <= crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW
    });
    state.bind_session_click = if double { None } else { Some((index, now)) };
    double
}

/// 滚轮滚动 `Bind session` 弹窗列表视口；返回是否变化。
pub fn scroll_bind_session(
    state: &mut AppState,
    delta: isize,
    start: usize,
    visible: usize,
) -> bool {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_viewport(delta, start, visible)
}

/// 直接设置 `Bind session` 弹窗列表视口起点；返回是否变化。
pub fn set_bind_session_viewport(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.set_viewport(offset, visible)
}

/// `Bind session` 弹窗按键路由。
pub fn apply_bind_session_key(state: &mut AppState, key: OverlayKey) {
    match key {
        OverlayKey::Esc => close_overlay(state),
        OverlayKey::Up => {
            move_bind_session_selection(state, -1);
        }
        OverlayKey::Down => {
            move_bind_session_selection(state, 1);
        }
        OverlayKey::Enter => commit_selected_agent_session(state),
        _ => {
            let changed = {
                let Some(Overlay::BindSession(dialog)) = state.overlay.as_mut() else {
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
                state.bind_session_click = None;
                state.bind_session_scroll_drag = None;
            }
        }
    }
}

/// 确认绑定选中会话：
/// - 若已退出：立刻切换聚焦并拉起新 session；
/// - 若运行中且选择了不同 session：原地重启并切入新 session；
/// - 若运行中且选择了当前同一 session：不重启、仅聚焦。
pub fn commit_selected_agent_session(state: &mut AppState) {
    let Some(Overlay::BindSession(dialog)) = state.overlay.as_ref() else {
        return;
    };
    let Some(chosen) = dialog.selected_session().cloned() else {
        return;
    };
    let (workspace_idx, tab_idx, pane_id, kind) =
        (dialog.workspace, dialog.tab, dialog.pane, dialog.kind);

    let Some((prev_session_id, was_exited)) = state
        .workspaces
        .get(workspace_idx)
        .and_then(|ws| ws.tabs.get(tab_idx))
        .and_then(|t| t.pane(pane_id))
        .filter(|p| p.accepts_agent_title(kind))
        .map(|p| {
            (
                p.bound_session_id(kind).map(str::to_string),
                p.agent.is_none() && p.terminal_agent_exited,
            )
        })
    else {
        close_overlay(state);
        return;
    };

    state.overlay = None;
    state.bind_session_click = None;
    state.bind_session_scroll_drag = None;

    let new_session_id = chosen.id.clone();
    let session_changed = prev_session_id.as_deref() != Some(new_session_id.as_str());
    let switched_from_other_session = prev_session_id
        .as_deref()
        .is_some_and(|prev| prev != new_session_id.as_str());
    if let Some(pane) = state
        .workspaces
        .get_mut(workspace_idx)
        .and_then(|ws| ws.tabs.get_mut(tab_idx))
        .and_then(|t| t.pane_mut(pane_id))
    {
        if session_changed {
            pane.terminal_session_cwd = None;
            if switched_from_other_session
                && pane
                    .terminal_agent_worktree
                    .as_ref()
                    .is_some_and(|(wt_kind, b)| *wt_kind == kind && !b.manual)
            {
                pane.terminal_agent_worktree = None;
            }
        }
        pane.set_agent_session(
            kind,
            Some(AgentSessionBinding {
                session_id: chosen.id,
                title: chosen.title,
                manual: true,
            }),
        );
    }
    workspace::mark_workspace_layout_dirty(state, workspace_idx);

    if state.active_workspace != workspace_idx {
        super::workspace::switch_workspace(state, workspace_idx);
    }

    if was_exited {
        activate_agent_item(state, pane_id);
    } else if prev_session_id.as_deref() != Some(new_session_id.as_str()) {
        focus_agent_pane(state, pane_id);
        restart_terminal_agent(state, workspace_idx, tab_idx, pane_id, kind);
    } else {
        focus_agent_pane(state, pane_id);
    }
}

/// 解除 Agent 会话绑定：不杀运行中进程；若已退出且无标题/Prompt 绑定，则从侧栏移除。
pub fn unbind_agent_session(
    state: &mut AppState,
    workspace_idx: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) {
    let Some(pane_state) = state
        .workspaces
        .get_mut(workspace_idx)
        .and_then(|ws| ws.tabs.get_mut(tab))
        .and_then(|t| t.pane_mut(pane))
    else {
        return;
    };
    if pane_state.bound_session(kind).is_none() {
        return;
    }
    pane_state.set_agent_session(kind, None);
    pane_state.terminal_session_cwd = None;
    if pane_state
        .terminal_agent_worktree
        .as_ref()
        .is_some_and(|(wt_kind, b)| *wt_kind == kind && !b.manual)
    {
        pane_state.terminal_agent_worktree = None;
    }
    if kind == AgentKind::Lx {
        pane_state.terminal.clear_lx_session_id();
    }
    if pane_state.agent.is_none()
        && pane_state.terminal_agent_exited
        && !pane_state.has_retained_agent_metadata(Some(kind))
    {
        pane_state.terminal_agent_exited = false;
        pane_state.terminal_agent_command = None;
    }
    workspace::mark_workspace_layout_dirty(state, workspace_idx);
}

/// 后台追踪回投同步窗格的会话绑定（仅作用于运行中且种类匹配的窗格）；返回是否有变化。
pub fn sync_pane_agent_session(
    state: &mut AppState,
    pane_id: PaneId,
    kind: AgentKind,
    session_id: String,
    title: Option<String>,
) -> bool {
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
    if pane.agent.as_ref().is_none_or(|snap| snap.kind != kind) {
        return false;
    }
    let clean_title = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let prev_session_id = pane.bound_session_id(kind).map(str::to_string);
    let (next_title, keep_manual, session_changed) = if let Some(current) = pane.bound_session(kind)
        && current.session_id == session_id
    {
        let merged_title = clean_title.or_else(|| current.title.clone());
        if current.title == merged_title {
            return false;
        }
        (merged_title, current.manual, false)
    } else {
        (clean_title, false, true)
    };
    if session_changed {
        pane.terminal_session_cwd = None;
        // 仅在从旧会话切换到不同会话时清掉自动 worktree 绑定；首次补齐 `None -> Some` 时保留规则 B/前台 cwd 已有绑定。
        if prev_session_id.is_some()
            && pane
                .terminal_agent_worktree
                .as_ref()
                .is_some_and(|(wt_kind, b)| *wt_kind == kind && !b.manual)
        {
            pane.terminal_agent_worktree = None;
        }
    }
    pane.set_agent_session(
        kind,
        Some(AgentSessionBinding {
            session_id,
            title: next_title,
            manual: keep_manual,
        }),
    );
    workspace::mark_pane_layout_dirty(state, pane_id);
    true
}

/// 后台会话追踪检测到外部 Agent 明确新建空会话（如 OSC 从具体会话标题回落到默认品牌标题）时，
/// 清除当前窗格的会话绑定（回退显示 `(no title)`，并清掉陈旧会话目录与非手动 worktree 绑定）。
pub fn clear_pane_agent_session_from_sync(
    state: &mut AppState,
    pane_id: PaneId,
    kind: AgentKind,
) -> bool {
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
    if pane.agent.as_ref().is_none_or(|snap| snap.kind != kind) {
        return false;
    }
    if pane.bound_session(kind).is_none() {
        return false;
    }
    pane.set_agent_session(kind, None);
    pane.terminal_session_cwd = None;
    if pane
        .terminal_agent_worktree
        .as_ref()
        .is_some_and(|(wt_kind, b)| *wt_kind == kind && !b.manual)
    {
        pane.terminal_agent_worktree = None;
    }
    workspace::mark_pane_layout_dirty(state, pane_id);
    true
}

#[cfg(test)]
mod tests;
