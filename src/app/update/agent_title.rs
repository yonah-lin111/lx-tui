//! 侧栏 Agents 标题编辑与 `Open prompt` 行为。
//!
//! 标题只接受 Recent 页选择或自定义输入：不再跟随 lx 会话标题或终端 OSC 标题，
//! 绑定页也只在打开时保存页标题快照，后续改名不自动跟随。

use crate::app::actions::OverlayKey;
use crate::app::overlay::{AgentTitleDialog, Overlay, OverlayTarget, TextInput};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::{AgentPromptRef, AgentTitleOverride, AppState};
use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::menu::close_overlay;
use super::prompt::prompt_recent_rows_for_workspace;

/// 会话身份变化后关闭指向该窗格的 Agent 菜单/标题弹窗，避免动作落到新会话。
pub fn close_agent_overlays_for_pane(state: &mut AppState, pane: PaneId) {
    let targeted = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => matches!(
            &menu.target,
            OverlayTarget::Agent { pane: target, .. } if *target == pane
        ),
        Some(Overlay::AgentTitle(dialog)) => dialog.pane == pane,
        _ => false,
    };
    if targeted {
        state.overlay = None;
    }
}

/// 打开 Agents 标题编辑弹窗：预填当前标题与绑定，并快照目标工作区的 Recent 页。
pub fn open_agent_title_dialog(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) {
    let target_accepts = state
        .workspaces
        .get(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get(tab))
        .and_then(|tab_state| tab_state.pane(pane))
        .is_some_and(|pane_state| pane_state.accepts_agent_title(kind));
    if !target_accepts {
        return;
    }
    let current = state
        .workspaces
        .get(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get(tab))
        .and_then(|tab_state| tab_state.pane(pane))
        .and_then(|pane_state| pane_state.agent_title_override(kind))
        .cloned();
    let (input, binding) = match current {
        Some(title) => (TextInput::new(title.text), title.prompt),
        None => (TextInput::new(String::new()), None),
    };
    let rows = prompt_recent_rows_for_workspace(state, workspace);
    state.overlay = Some(Overlay::AgentTitle(AgentTitleDialog::new(
        workspace, tab, pane, kind, input, binding, rows,
    )));
}

/// Agents 标题当前绑定的提示词页；未绑定、条目或页已删除时返回 None。
pub fn agent_title_prompt(
    state: &AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> Option<AgentPromptRef> {
    let prompt = state
        .workspaces
        .get(workspace)?
        .tabs
        .get(tab)?
        .pane(pane)?
        .agent_title_override(kind)?
        .prompt?;
    (prompt.page_id.saved().is_some() && prompt_page_exists(state, workspace, prompt))
        .then_some(prompt)
}

/// 移除标题覆盖（含 Recent 绑定），第二行回到 `(no title)`。
pub fn remove_agent_title(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) {
    let Some(pane_state) = state
        .workspaces
        .get_mut(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get_mut(tab))
        .and_then(|tab_state| tab_state.pane_mut(pane))
    else {
        return;
    };
    pane_state.set_agent_title_override(kind, None);
    if pane_state.agent.is_none() && pane_state.terminal_agent_exited {
        pane_state.terminal_agent_exited = false;
        pane_state.terminal_agent_command = None;
    }
    super::workspace::mark_workspace_layout_dirty(state, workspace);
}

/// 页是否仍存在于指定工作区的提示词树中。
fn prompt_page_exists(state: &AppState, workspace: usize, prompt: AgentPromptRef) -> bool {
    state
        .workspaces
        .get(workspace)
        .and_then(|workspace_state| workspace_state.prompt_panel.tree.item(prompt.item_id))
        .is_some_and(|item| item.page(prompt.page_id).is_some())
}

/// 标题弹窗按键：上下浏览 Recent 并回填，直接编辑转自定义，Enter 提交，Esc 取消。
pub fn apply_agent_title_key(state: &mut AppState, key: OverlayKey) {
    match key {
        OverlayKey::Esc => close_overlay(state),
        OverlayKey::Enter => commit_agent_title(state),
        OverlayKey::Up => {
            move_agent_title_selection(state, -1);
        }
        OverlayKey::Down => {
            move_agent_title_selection(state, 1);
        }
        _ => {
            let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_mut() else {
                return;
            };
            let previous = dialog.input.text().to_string();
            if dialog.input.apply_edit_key(key) && dialog.input.text() != previous {
                dialog.mark_custom();
            }
        }
    }
}

/// 上下移动 Recent 高亮；选中行会回填标题并建立绑定。返回是否变化。
pub fn move_agent_title_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let len = dialog.rows.len();
    if len == 0 {
        return false;
    }
    let next = match (dialog.selected, delta.is_negative()) {
        (Some(index), true) => index.saturating_sub(1),
        (Some(index), false) => index.saturating_add(1).min(len - 1),
        (None, true) => len - 1,
        (None, false) => 0,
    };
    if dialog.selected == Some(next) {
        return false;
    }
    dialog.select_row(next);
    true
}

/// 鼠标点选 Recent 行：与键盘上下选择同义（回填标题并绑定）。返回是否变化。
pub fn set_agent_title_selection(state: &mut AppState, index: usize) -> bool {
    let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.selected == Some(index) {
        return false;
    }
    let changed = dialog.rows.get(index).is_some();
    dialog.select_row(index);
    changed
}

/// 清空标题输入与绑定（弹窗保持打开）。
pub fn clear_agent_title_input(state: &mut AppState) -> bool {
    let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.clear_input();
    true
}

/// 提交标题：空输入清除覆盖；有效绑定保留 Recent 页引用，否则存为自定义标题。
pub fn commit_agent_title(state: &mut AppState) {
    let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_ref() else {
        return;
    };
    let (workspace, tab, pane, kind) = (dialog.workspace, dialog.tab, dialog.pane, dialog.kind);
    let target_accepts = state
        .workspaces
        .get(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get(tab))
        .and_then(|tab_state| tab_state.pane(pane))
        .is_some_and(|pane_state| pane_state.accepts_agent_title(kind));
    if !target_accepts {
        // 目标已关闭 / 会话已结束 / 终端换了 Agent：保留弹窗，避免静默吞掉输入。
        return;
    }
    let Some(Overlay::AgentTitle(dialog)) = state.overlay.take() else {
        return;
    };
    let text = dialog.input.text().trim().to_string();
    let binding = dialog
        .binding
        .filter(|prompt| prompt_page_exists(state, workspace, *prompt));
    let title = (!text.is_empty()).then_some(AgentTitleOverride {
        text,
        prompt: binding,
    });
    let committed_binding = if let Some(pane_state) = state
        .workspaces
        .get_mut(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get_mut(tab))
        .and_then(|tab_state| tab_state.pane_mut(pane))
    {
        let clearing = title.is_none();
        pane_state.set_agent_title_override(kind, title);
        if clearing && pane_state.agent.is_none() && pane_state.terminal_agent_exited {
            pane_state.terminal_agent_exited = false;
            pane_state.terminal_agent_command = None;
        }
        let prompt_ref = pane_state
            .agent_title_override(kind)
            .and_then(|ov| ov.prompt);
        super::workspace::mark_workspace_layout_dirty(state, workspace);
        prompt_ref
    } else {
        None
    };
    if let Some(prompt_ref) = committed_binding {
        unbind_other_agents_for_prompt(state, workspace, prompt_ref, Some(pane));
    }
}

/// 定位指定工作区内绑定到某 Prompt 页的 Agent（按标签与窗格树序返回首个命中）。
pub fn find_agent_bound_to_prompt(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) -> Option<(usize, PaneId, AgentKind)> {
    let ws = state.workspaces.get(workspace)?;
    for (tab_index, tab) in ws.tabs.iter().enumerate() {
        for pane_id in tab.layout.pane_ids() {
            let Some(pane) = tab.pane(pane_id) else {
                continue;
            };
            if let Some((kind, ov)) = pane.terminal_agent_title.as_ref()
                && ov.prompt == Some(prompt)
            {
                return Some((tab_index, pane_id, *kind));
            }
        }
    }
    None
}

/// 清除工作区内除 `except_pane` 外所有绑定到 `prompt` 的 Agent 标题覆盖（维护 1:1 绑定）。
pub(crate) fn unbind_other_agents_for_prompt(
    state: &mut AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    except_pane: Option<PaneId>,
) -> bool {
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let mut changed = false;
    for tab in &mut ws.tabs {
        for pane_id in tab.layout.pane_ids() {
            if except_pane == Some(pane_id) {
                continue;
            }
            let Some(pane) = tab.pane_mut(pane_id) else {
                continue;
            };
            let matched = pane
                .terminal_agent_title
                .as_ref()
                .and_then(|(kind, ov)| (ov.prompt == Some(prompt)).then_some(*kind));
            if let Some(kind) = matched {
                pane.set_agent_title_override(kind, None);
                if pane.agent.is_none() && pane.terminal_agent_exited {
                    pane.terminal_agent_exited = false;
                    pane.terminal_agent_command = None;
                }
                changed = true;
            }
        }
    }
    if changed {
        super::workspace::mark_workspace_layout_dirty(state, workspace);
    }
    changed
}

/// 在 Prompt 面板中打开当前 Agents 标题绑定的页并聚焦。
///
/// Prompt 面板若钉在别的工作区，先释放钉住；目标页失效时不做任何切换。
pub fn open_agent_prompt(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    if state.active_workspace != workspace {
        return false;
    }
    let Some(prompt) = agent_title_prompt(state, workspace, tab, pane, kind) else {
        return false;
    };
    if state.prompt_pinned.is_some() {
        super::release_prompt_pin(state);
    }
    // 释放钉住后 Prompt 面板必然回到活动工作区；绑定页也已在上面校验为
    // 存在且已入库，因此这里可以直接打开。
    super::open_prompt_page(state, prompt.item_id, prompt.page_id)
}

/// 从 Prompt 编辑区打开当前页绑定的 Agent 窗格并聚焦主区。
///
/// 若当前活动工作区与目标工作区不一致，先切回目标工作区；主区折叠时先展开。
pub fn open_bound_agent_for_prompt(
    state: &mut AppState,
    workspace: usize,
    owner: PromptEditing,
    page: PromptPageId,
) -> bool {
    let PromptEditing::Item(item_id) = owner else {
        return false;
    };
    if page.saved().is_none() {
        return false;
    }
    let prompt = AgentPromptRef {
        item_id,
        page_id: page,
    };
    let Some((_, pane_id, _)) = find_agent_bound_to_prompt(state, workspace, prompt) else {
        return false;
    };
    // 若右侧 Prompt 钉在非当前激活工作区，先切回该工作区，否则 `focus_agent_pane` 会拒绝跨区窗格。
    if state.active_workspace != workspace {
        super::workspace::switch_workspace(state, workspace);
    }
    // 桌面态 prompt 在左且主区折叠时先展开主区，保证跳过去后窗格真正可见。
    if state.panes_collapsed {
        state.panes_collapsed = false;
    }
    super::pane::focus_agent_pane(state, pane_id)
}

/// 从 Prompt 编辑区解除当前页与 Agent 的绑定，并清空该 Agent 的侧栏标题覆盖。
pub fn unbind_agent_for_prompt(
    state: &mut AppState,
    workspace: usize,
    owner: PromptEditing,
    page: PromptPageId,
) -> bool {
    let PromptEditing::Item(item_id) = owner else {
        return false;
    };
    if page.saved().is_none() {
        return false;
    }
    let prompt = AgentPromptRef {
        item_id,
        page_id: page,
    };
    unbind_other_agents_for_prompt(state, workspace, prompt, None)
}

#[cfg(test)]
mod tests;
