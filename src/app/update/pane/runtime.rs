//! 窗格运行时状态同步：PTY 喂入、进程退出、cwd/Agent 快照更新、视口滚动与 Agents 条目跳转。

use std::path::Path;
use std::time::{Duration, Instant};

use crate::app::effects::Effect;
use crate::app::state::{AppState, PaneKind, PendingAgentLaunch};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot, identify_agent, launch_names};
use crate::terminal::Terminal;
use crate::tiling::PaneId;

use super::super::selection::clear_selection;
use super::super::workspace::{self, AGENT_LAUNCH_DELAY};

const RESTART_AGENT_RESTORE_GRACE: Duration = Duration::from_secs(5);

/// 喂入窗格输出；返回需要写回 PTY 的响应。
pub fn feed_pane(state: &mut AppState, id: PaneId, bytes: &[u8]) -> Vec<u8> {
    state
        .pane_mut_anywhere(id)
        .map(|pane| pane.terminal.feed(bytes))
        .unwrap_or_default()
}

/// 标记窗格进程已退出；保留最后一屏，同时清理残留终端 Agent 恢复态与嵌套右键透传区。
pub fn mark_pane_exited(state: &mut AppState, id: PaneId) {
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.exited = true;
        pane.restoring_agent = None;
        pane.terminal.clear_lx_right_click_zone();
    }
    update_pane_agent(state, id, None);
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
    let prev_state = state
        .pane_anywhere(id)
        .and_then(|pane| pane.agent.as_ref().map(|snap| snap.state));
    let owner_ws = state.workspace_index_for_pane(id);
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    if pane.agent == snapshot {
        return false;
    }
    let previous_kind = pane.agent.as_ref().map(|snapshot| snapshot.kind);
    let next_kind = snapshot.as_ref().map(|snapshot| snapshot.kind);
    let was_exited = pane.terminal_agent_exited;
    let kind_changed = previous_kind != next_kind;

    let identity_changed = match snapshot {
        None => {
            if let Some((prev_title_kind, existing_title)) = pane.terminal_agent_title.clone() {
                let retained_kind = previous_kind.unwrap_or(prev_title_kind);
                pane.terminal_agent_title = Some((retained_kind, existing_title));
                let has_cmd = pane
                    .terminal_agent_command
                    .as_deref()
                    .is_some_and(|cmd| !cmd.trim().is_empty());
                if !has_cmd {
                    pane.terminal_agent_command = Some(launch_names(retained_kind)[0].to_string());
                }
                pane.terminal_agent_exited = true;
            } else {
                pane.terminal_agent_title = None;
                pane.terminal_agent_command = None;
                pane.terminal_agent_exited = false;
            }
            pane.agent = None;
            previous_kind.is_some()
        }
        Some(next) => {
            if let Some((_, existing_title)) = pane.terminal_agent_title.take() {
                pane.terminal_agent_title = Some((next.kind, existing_title));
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
            }
            pane.terminal_agent_exited = false;
            pane.agent = Some(next);
            kind_changed || was_exited
        }
    };

    if identity_changed {
        // Agent 退出或换种类后，指向旧条目的菜单/标题弹窗必须失效。
        super::super::close_agent_overlays_for_pane(state, id);
        workspace::mark_pane_layout_dirty(state, id);
    }
    if let Some(ws_index) = owner_ws {
        let next_state = state
            .pane_anywhere(id)
            .and_then(|pane| pane.agent.as_ref().map(|snap| snap.state));
        let has_live_agent = state
            .agent_entries_for_workspace(ws_index)
            .iter()
            .any(|entry| !entry.exited);
        if !has_live_agent || ws_index == state.active_workspace {
            if let Some(ws) = state.workspaces.get_mut(ws_index) {
                ws.agent_done_unread = false;
            }
        } else if prev_state == Some(AgentState::Working)
            && next_state == Some(AgentState::Idle)
            && let Some(ws) = state.workspaces.get_mut(ws_index)
        {
            ws.agent_done_unread = true;
        }
    }
    true
}

/// 侧栏 Agents 右键「Restart」：原地杀掉并重建终端窗格 PTY，清屏后重新执行原启动命令，
/// 同时保留 `[Tn Pm]` 位置、自定义标题与 Prompt 绑定。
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
    let Some(pane) = state
        .workspaces
        .get_mut(workspace_index)
        .and_then(|ws| ws.tabs.get_mut(tab))
        .and_then(|tab_state| tab_state.pane_mut(pane_id))
    else {
        return false;
    };
    let command = pane
        .terminal_agent_command
        .clone()
        .filter(|cmd| !cmd.trim().is_empty())
        .or_else(|| {
            launch_names(agent_kind)
                .first()
                .copied()
                .map(str::to_string)
        })
        .unwrap_or_default();
    let size = pane.terminal.size();
    pane.terminal = Terminal::new(size.cols, size.rows);
    pane.exited = false;
    pane.terminal_agent_exited = false;
    pane.terminal_agent_command = (!command.is_empty()).then_some(command.clone());
    pane.agent = Some(PaneAgentSnapshot {
        kind: agent_kind,
        state: AgentState::Idle,
        title: None,
    });
    let now = Instant::now();
    if !command.is_empty() {
        pane.pending_launch = Some(PendingAgentLaunch {
            command,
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
    super::super::focus::focus_pane(state, pane);
    clear_selection(state);
    workspace::mark_workspace_layout_dirty(state, state.active_workspace);
    true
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
