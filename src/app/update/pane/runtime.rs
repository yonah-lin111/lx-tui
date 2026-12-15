//! 窗格运行时状态同步：PTY 喂入、进程退出、cwd/Agent 快照更新、视口滚动与 Agents 条目跳转。

use std::path::Path;
use std::time::{Duration, Instant};

use crate::agent_session::{build_resume_command, matcher::normalize_osc_title, strip_resume_args};
use crate::app::effects::Effect;
use crate::app::state::{AgentSessionBinding, AppState, PaneKind, PendingAgentLaunch};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot, identify_agent, launch_names};
use crate::terminal::Terminal;
use crate::tiling::PaneId;

use super::super::selection::clear_selection;
use super::super::workspace::{self, AGENT_LAUNCH_DELAY};

const RESTART_AGENT_RESTORE_GRACE: Duration = Duration::from_secs(5);

/// 喂入窗格输出；返回需要写回 PTY 的响应，并在捕获 `OSC 777;lx-session` 或 `lx` 标题更新时实时同步侧栏会话绑定。
pub fn feed_pane(state: &mut AppState, id: PaneId, bytes: &[u8]) -> Vec<u8> {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return Vec::new();
    };
    let responses = pane.terminal.feed(bytes);
    let open_workspace = pane.terminal.take_lx_open_workspace_update();
    let open_preview = pane.terminal.take_lx_open_preview_update();
    let mut layout_dirty = false;
    let mut remote_cwd_changed = false;
    let mut refresh_working_timestamp = false;
    if let Some(next_cwd) = pane.terminal.take_osc_cwd_update()
        && let Some(remote) = pane.remote.as_mut()
        && remote.status == crate::app::state::PaneRemoteStatus::Connected
        && remote.remote_cwd.as_deref() != Some(next_cwd.as_str())
    {
        remote.remote_cwd = Some(next_cwd);
        remote_cwd_changed = true;
    }
    let osc_title = pane
        .terminal
        .title()
        .and_then(|title| normalize_osc_title(AgentKind::Lx, title));
    let is_running_lx = pane.agent.as_ref().is_some_and(|s| s.kind == AgentKind::Lx);
    if let Some(state_update) = pane.terminal.take_lx_agent_state_update()
        && is_running_lx
    {
        let next_state = match state_update {
            Some(next_state) => next_state,
            None => crate::detect::arbitrate_state(
                AgentKind::Lx,
                &pane.terminal.tail_lines(crate::detect::STATE_TAIL_LINES),
            ),
        };
        if let Some(agent) = pane.agent.as_mut() {
            let prev_state = agent.state;
            if prev_state == AgentState::Working || next_state == AgentState::Working {
                refresh_working_timestamp = true;
            }
            if prev_state != next_state {
                agent.state = next_state;
            }
        }
    }
    if let Some(session_update) = pane.terminal.take_lx_session_update() {
        // 仅在轮询已识别当前运行 `Lx` 时直接写入绑定；探测前的早期 OSC 由 `terminal.lx_session_id` 缓冲，
        // 防止退出保留态在 300ms 窗口内提前写入会话并在 `update_pane_agent` 中被 `was_exited` 误删。
        if is_running_lx {
            match session_update {
                Some(session_id) => {
                    let prev_id = pane.bound_session_id(AgentKind::Lx).map(str::to_string);
                    let session_changed = prev_id.as_deref() != Some(session_id.as_str());
                    let keep_manual = pane
                        .bound_session(AgentKind::Lx)
                        .is_some_and(|b| b.session_id == session_id && b.manual);
                    if session_changed {
                        pane.terminal_session_cwd = None;
                        if prev_id.is_some()
                            && pane
                                .terminal_agent_worktree
                                .as_ref()
                                .is_some_and(|(wt_kind, b)| *wt_kind == AgentKind::Lx && !b.manual)
                        {
                            pane.terminal_agent_worktree = None;
                        }
                    }
                    pane.terminal_agent_session = Some((
                        AgentKind::Lx,
                        AgentSessionBinding {
                            session_id,
                            title: osc_title.clone(),
                            manual: keep_manual,
                        },
                    ));
                }
                None => {
                    pane.terminal_session_cwd = None;
                    if pane
                        .terminal_agent_session
                        .as_ref()
                        .is_some_and(|(kind, _)| *kind == AgentKind::Lx)
                    {
                        pane.terminal_agent_session = None;
                    }
                    if pane
                        .terminal_agent_worktree
                        .as_ref()
                        .is_some_and(|(wt_kind, b)| *wt_kind == AgentKind::Lx && !b.manual)
                    {
                        pane.terminal_agent_worktree = None;
                    }
                }
            }
            layout_dirty = true;
        }
    } else if is_running_lx
        && let Some((AgentKind::Lx, binding)) = pane.terminal_agent_session.as_mut()
        && let Some(new_title) = osc_title
        && binding.title.as_deref() != Some(new_title.as_str())
    {
        binding.title = Some(new_title);
        layout_dirty = true;
    }
    if layout_dirty {
        workspace::mark_pane_layout_dirty(state, id);
    }
    if refresh_working_timestamp {
        state.agent_last_working_at.insert(id, Instant::now());
    }
    if remote_cwd_changed
        && state
            .prompt_owner()
            .tabs
            .iter()
            .any(|tab| tab.pane(id).is_some())
    {
        super::super::editor::sync_mention_root(state);
    }
    if let Some(path) = open_workspace
        && !state.standalone_lx
    {
        let already_open = state.workspaces.iter().any(|ws| {
            ws.cwd
                .as_deref()
                .is_some_and(|cwd| super::super::worktree::same_checkout_path(cwd, &path))
                || ws.git.as_ref().is_some_and(|git| {
                    super::super::worktree::same_checkout_path(&git.checkout_path, &path)
                })
        });
        if !already_open {
            state
                .effects
                .push(Effect::OpenWorkspaceInBackground { path });
        }
    }
    if let Some((round_index, call_id)) = open_preview {
        let sync_only = round_index.is_none() && call_id.as_deref() == Some("__sync__");
        let sid = state
            .pane_anywhere(id)
            .and_then(|p| p.effective_lx_session_id())
            .map(str::to_string);
        if let Some(target) = state.pane_mut_anywhere(id) {
            target.lx.preview.loaded = false;
        }
        if let Some(session_id) = sid {
            state.effects.push(Effect::LoadPreview {
                pane: id,
                session_id,
            });
        }
        if !sync_only && state.active_tab().layout.focus() == id {
            crate::app::update::preview::open_round_in_panel(
                state,
                id,
                round_index,
                call_id.as_deref(),
            );
        }
    }
    responses
}

/// 标记窗格进程已退出；保留最后一屏，同时清理残留终端 Agent 恢复态、嵌套右键透传区与目录上报。
pub fn mark_pane_exited(state: &mut AppState, id: PaneId) {
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.exited = true;
        pane.restoring_agent = None;
        pane.terminal_agent_pid = None;
        pane.terminal_in_shell = false;
        pane.terminal.clear_lx_right_click_zone();
        pane.terminal.clear_lx_cwd();
        pane.terminal.clear_lx_agent_state();
        pane.terminal.clear_lx_open_workspace();
        pane.terminal.clear_lx_open_preview();
    }
    update_pane_agent(state, id, None);
}

/// 推导终端 Agent 缺失 `terminal_agent_command` 时的可靠启动命令：
/// - `Lx`：委托 `detect::resolve_builtin_lx_command()`（`'<host_exe>' chat`），兜底 PTY shim `"lxc"`；
/// - 外部 Agent：优先已扫描到的 `installed_agents`，其次 PATH 命中的候选名，最后回退 `launch_names(kind)[0]`。
pub(crate) fn resolve_fallback_agent_command(state: &AppState, kind: AgentKind) -> String {
    if kind == AgentKind::Lx {
        return crate::detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string());
    }
    if let Some(installed) = state
        .installed_agents
        .iter()
        .find(|agent| agent.kind == kind)
    {
        return installed.command.clone();
    }
    if let Some((name, _)) = crate::platform::find_executable(launch_names(kind)) {
        return name;
    }
    launch_names(kind)[0].to_string()
}

/// 更新窗格 shell cwd（路径与标题标签）；任一变化返回 true（供置脏重绘）。
pub fn update_pane_cwd(state: &mut AppState, id: PaneId, cwd: &Path, label: String) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    if pane.cwd.as_deref() == Some(cwd) && pane.cwd_label.as_deref() == Some(label.as_str()) {
        return false;
    }
    pane.cwd = Some(cwd.to_path_buf());
    pane.cwd_label = Some(label);
    true
}

/// 更新窗格 Agent 快照（None 移除条目，带标题/Prompt 绑定则保留为已退出态）；有变化返回 true。
pub fn update_pane_agent(
    state: &mut AppState,
    id: PaneId,
    snapshot: Option<PaneAgentSnapshot>,
) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    let snapshot = snapshot.map(|mut next| {
        if next.kind == AgentKind::Lx
            && let Some(osc_state) = pane.terminal.lx_agent_state()
        {
            next.state = osc_state;
        }
        next
    });
    if pane.agent == snapshot {
        return false;
    }
    let previous_kind = pane.agent.as_ref().map(|snapshot| snapshot.kind);
    let previous_state = pane.agent.as_ref().map(|snapshot| snapshot.state);
    let next_kind = snapshot.as_ref().map(|snapshot| snapshot.kind);
    let was_exited = pane.terminal_agent_exited;
    let kind_changed = previous_kind != next_kind;

    let mut title_cleared = false;
    let identity_changed = match snapshot {
        None => {
            // 退出 Agent 回到 shell：直接清空会话绑定（含 session title）、标题覆盖（含 recent 绑定）、
            // 残留 `lx-session` 缓存与上次启动命令，避免退出后仍残留内容绑定。
            // 仅当窗格仍持有 worktree 绑定时保留为已退出占位态（第一行显示 `exited`，第二行回退 `(no title)`）。
            pane.terminal_agent_session = None;
            pane.terminal.clear_lx_session_id();
            pane.terminal_agent_command = None;
            title_cleared = pane.terminal_agent_title.take().is_some();
            if let Some((wt_kind, wt_binding)) = pane.terminal_agent_worktree.take() {
                let retained_kind = previous_kind.unwrap_or(wt_kind);
                if wt_kind == retained_kind {
                    pane.terminal_agent_worktree = Some((retained_kind, wt_binding));
                    pane.terminal_agent_exited =
                        pane.has_retained_agent_metadata(Some(retained_kind));
                } else {
                    pane.terminal_agent_exited = false;
                }
            } else {
                pane.terminal_agent_exited = false;
            }
            pane.terminal_agent_cwd = None;
            pane.terminal_session_cwd = None;
            pane.terminal_agent_pid = None;
            pane.agent = None;
            pane.terminal.clear_lx_cwd();
            pane.terminal.clear_lx_agent_state();
            previous_kind.is_some()
        }
        Some(next) => {
            if next.kind != AgentKind::Lx {
                pane.terminal.clear_lx_cwd();
                pane.terminal.clear_lx_session_id();
                pane.terminal.clear_lx_agent_state();
            }
            // 从已退出态重新启动新 Agent，或跨种类切换时，彻底清空旧的标题覆盖与 `recent` 绑定，
            // 避免关闭/退出后的旧 `recent` 绑定串到新打开的 Agent 对话；同运行态同种类（含重启恢复）保持原绑定。
            let should_clear_title = was_exited
                || previous_kind.is_some_and(|prev| prev != next.kind)
                || pane
                    .terminal_agent_title
                    .as_ref()
                    .is_some_and(|(title_kind, _)| *title_kind != next.kind);
            if should_clear_title {
                title_cleared = pane.terminal_agent_title.take().is_some();
            } else if let Some((_, existing_title)) = pane.terminal_agent_title.take() {
                pane.terminal_agent_title = Some((next.kind, existing_title));
            }
            // 跨种类切换，或已退出条目被用户在 shell 内手动重新启动（非经侧栏重开路径）时，清掉陈旧会话绑定；
            // 目标为 `Lx` 时保留 `terminal.lx_session_id`（退出时已清空，此时非空必属新 `lx` 进程的早期 OSC）。
            if pane
                .terminal_agent_session
                .as_ref()
                .is_some_and(|(kind, _)| *kind != next.kind)
                || (was_exited && pane.terminal_agent_session.is_some())
            {
                pane.terminal_agent_session = None;
                if next.kind != AgentKind::Lx {
                    pane.terminal.clear_lx_session_id();
                }
            }
            // 手动绑定的 worktree 随标题一起迁移到新 Agent 种类；自动探测绑定在退出重开或跨类切换时清空。
            if was_exited || previous_kind.is_some_and(|prev| prev != next.kind) {
                pane.terminal_session_cwd = None;
            }
            if let Some((wt_kind, wt_binding)) = pane.terminal_agent_worktree.take() {
                if wt_binding.manual {
                    pane.terminal_agent_worktree = Some((next.kind, wt_binding));
                } else if wt_kind == next.kind && !was_exited {
                    pane.terminal_agent_worktree = Some((wt_kind, wt_binding));
                }
            }
            if next.kind == AgentKind::Lx
                && pane.terminal_agent_session.is_none()
                && let Some(lx_ses) = pane.terminal.lx_session_id().map(str::to_string)
            {
                let osc_title = pane
                    .terminal
                    .title()
                    .and_then(|t| normalize_osc_title(AgentKind::Lx, t));
                pane.terminal_agent_session = Some((
                    AgentKind::Lx,
                    AgentSessionBinding {
                        session_id: lx_ses,
                        title: osc_title,
                        manual: false,
                    },
                ));
            }
            let cmd_matches_next = pane.terminal_agent_command.as_deref().and_then(|cmd| {
                identify_agent(cmd)
                    .or_else(|| {
                        shlex::split(cmd)
                            .and_then(|tokens| tokens.into_iter().next())
                            .and_then(|token| identify_agent(&token))
                    })
                    .or_else(|| cmd.split_whitespace().next().and_then(identify_agent))
            }) == Some(next.kind);
            if !cmd_matches_next && (previous_kind != Some(next.kind) || was_exited) {
                pane.terminal_agent_command = Some(launch_names(next.kind)[0].to_string());
            } else if let Some(existing_cmd) = pane.terminal_agent_command.take() {
                let clean = strip_resume_args(next.kind, &existing_cmd);
                pane.terminal_agent_command = Some(if clean.is_empty() {
                    launch_names(next.kind)[0].to_string()
                } else {
                    clean
                });
            }
            pane.terminal_agent_exited = false;
            pane.terminal_in_shell = false;
            pane.agent = Some(next);
            kind_changed || was_exited
        }
    };

    if title_cleared
        && let Some(workspace_idx) = state
            .workspaces
            .iter()
            .position(|ws| ws.tabs.iter().any(|tab| tab.pane(id).is_some()))
    {
        super::super::clear_pending_agent_title_sync_if_unbound(state, workspace_idx);
    }
    if identity_changed {
        // Agent 退出或换种类后，指向旧条目的菜单/标题/会话绑定弹窗必须失效。
        super::super::close_agent_overlays_for_pane(state, id);
        workspace::mark_pane_layout_dirty(state, id);
    }
    if let Some(pane) = state.pane_anywhere(id) {
        if let Some(snap) = pane.agent.as_ref() {
            if snap.state == AgentState::Working || previous_state == Some(AgentState::Working) {
                state.agent_last_working_at.insert(id, Instant::now());
            }
        } else {
            state.agent_last_working_at.remove(&id);
        }
    }
    true
}

/// 侧栏 Agents 右键「Restart」：原地杀掉并重建终端窗格 PTY，清屏后重新执行原启动命令
/// （已绑定会话时自动续接对应 `session_id`），同时保留 `[Tn Pm]` 位置、自定义标题与 Prompt 绑定。
pub fn restart_terminal_agent(
    state: &mut AppState,
    workspace_index: usize,
    tab: usize,
    pane_id: PaneId,
    agent_kind: AgentKind,
) -> bool {
    if state.active_workspace != workspace_index
        || !state.agent_entries().iter().any(|entry| {
            entry.tab_index == tab && entry.pane_id == pane_id && entry.kind == agent_kind
        })
    {
        return false;
    }
    let fallback_cmd = resolve_fallback_agent_command(state, agent_kind);
    let Some(pane) = state
        .workspaces
        .get_mut(workspace_index)
        .and_then(|ws| ws.tabs.get_mut(tab))
        .and_then(|tab_state| tab_state.pane_mut(pane_id))
    else {
        return false;
    };
    let raw_command = pane
        .terminal_agent_command
        .clone()
        .filter(|cmd| !cmd.trim().is_empty())
        .unwrap_or(fallback_cmd);
    let base_command = {
        let stripped = strip_resume_args(agent_kind, &raw_command);
        if stripped.is_empty() {
            raw_command
        } else {
            stripped
        }
    };
    let bound_session_id = pane.bound_session_id(agent_kind).map(str::to_string);
    let launch_command = if base_command.is_empty() {
        String::new()
    } else {
        build_resume_command(agent_kind, &base_command, bound_session_id.as_deref())
    };
    let size = pane.terminal.size();
    pane.terminal = Terminal::new(size.cols, size.rows);
    pane.exited = false;
    pane.terminal_agent_exited = false;
    pane.terminal_agent_pid = None;
    pane.terminal_agent_cwd = None;
    pane.terminal_session_cwd = None;
    pane.terminal_in_shell = false;
    pane.terminal_agent_command = (!base_command.is_empty()).then_some(base_command);
    pane.agent = Some(PaneAgentSnapshot {
        kind: agent_kind,
        state: AgentState::Idle,
        title: None,
    });
    state.agent_last_working_at.remove(&pane_id);
    let now = Instant::now();
    if !launch_command.is_empty() {
        pane.pending_launch = Some(PendingAgentLaunch {
            command: launch_command,
            at: now + AGENT_LAUNCH_DELAY,
        });
        pane.restoring_agent = Some((agent_kind, now + RESTART_AGENT_RESTORE_GRACE));
    } else {
        pane.pending_launch = None;
        pane.restoring_agent = None;
    }
    if state.terminal_selection == Some(pane_id) {
        state.terminal_selection = None;
    }
    if state
        .terminal_scroll_drag
        .is_some_and(|(id, _)| id == pane_id)
    {
        state.terminal_scroll_drag = None;
    }
    if state
        .selection_autoscroll
        .is_some_and(|plan| plan.pane == pane_id)
    {
        state.selection_autoscroll = None;
    }
    workspace::mark_pane_layout_dirty(state, pane_id);
    state.effects.push(Effect::RestartPanePty { pane: pane_id });
    true
}

/// 点击 Agents 条目：切到所属标签、聚焦窗格、收回 prompt 焦点；返回是否成功。
pub fn focus_agent_pane(state: &mut AppState, pane: PaneId) -> bool {
    let Some(tab_index) = state
        .active_workspace()
        .tabs
        .iter()
        .position(|tab| tab.pane(pane).is_some())
    else {
        return false;
    };
    state.active_workspace_mut().active_tab = tab_index;
    let _ = state.active_tab_mut().layout.set_collapsed(pane, false);
    super::super::focus::focus_pane(state, pane);
    clear_selection(state);
    workspace::mark_workspace_layout_dirty(state, state.active_workspace);
    state.active_tab().layout.focus() == pane
}

/// 把终端窗格视口移动到距内容顶部 `offset` 行（0 为最旧一屏）；返回视口是否移动。
pub fn set_terminal_scroll(state: &mut AppState, pane: PaneId, offset: usize) -> bool {
    state.pane_mut_anywhere(pane).is_some_and(|target| {
        target.kind == PaneKind::Terminal && target.terminal.scroll_to_content_offset(offset)
    })
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
