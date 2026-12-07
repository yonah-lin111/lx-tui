//! 侧栏 Agents 标题编辑、1:1 绑定维护、双向跳转与 Prompt 标题 300ms 防抖同步。
//!
//! 标题只接受 Recent 页绑定或自定义输入：不再跟随 lx 会话标题或终端 OSC 标题；
//! 绑定到已保存 Prompt 页后，右侧编辑区修改标题会经 300ms 尾沿防抖自动同步到对应 Agent，
//! 并在切页、保存、`/title` 回填与树重载时立即刷新。

use std::path::Path;
use std::time::{Duration, Instant};

use crate::app::actions::OverlayKey;
use crate::app::overlay::{AgentTitleDialog, Overlay, OverlayTarget, TextInput};
use crate::app::prompt::{PromptEditing, PromptMode, PromptPageId};
use crate::app::state::{AgentPromptRef, AgentTitleOverride, AgentTitleSyncPending, AppState};
use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::menu::close_overlay;
use super::prompt::prompt_recent_rows_for_workspace;

/// 防抖时长：右侧 Prompt 标题编辑停止 300ms 后同步到左侧绑定 Agent。
pub const AGENT_TITLE_SYNC_DELAY: Duration = Duration::from_millis(300);

/// 左侧 Agents 条目双击判定窗口（与历史工作区双击窗口保持一致）。
const AGENT_ITEM_DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// 登记左侧 Agents 条目左键点击并判定是否构成双击；双击命中后复位点击记录。
///
/// 以 `(active_workspace, pane_id)` 为身份标识，滚动或条目重排不会把不同条目误判为双击。
pub fn agent_item_double_click(state: &mut AppState, pane: PaneId, now: Instant) -> bool {
    let identity = (state.active_workspace, pane);
    let double = state.agent_row_click.is_some_and(|(last, at)| {
        last == identity && now.saturating_duration_since(at) <= AGENT_ITEM_DOUBLE_CLICK_WINDOW
    });
    state.agent_row_click = (!double).then_some((identity, now));
    double
}

/// 会话身份变化后关闭指向该窗格的 Agent 菜单/标题弹窗，避免动作落到新会话。
pub fn close_agent_overlays_for_pane(state: &mut AppState, pane: PaneId) {
    let targeted = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => matches!(
            &menu.target,
            OverlayTarget::Agent { pane: target, .. } if *target == pane
        ),
        Some(Overlay::AgentTitle(dialog)) => dialog.pane == pane,
        Some(Overlay::BindSession(dialog)) => dialog.pane == pane,
        Some(Overlay::BindWorktree(dialog)) => dialog.pane == pane,
        _ => false,
    };
    if targeted {
        state.overlay = None;
        state.overlay_input_drag = false;
        state.bind_session_click = None;
        state.bind_session_scroll_drag = None;
        state.bind_worktree_click = None;
        state.bind_worktree_scroll_drag = None;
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
    let prev_prompt = {
        let Some(pane_state) = state
            .workspaces
            .get_mut(workspace)
            .and_then(|workspace_state| workspace_state.tabs.get_mut(tab))
            .and_then(|tab_state| tab_state.pane_mut(pane))
        else {
            return;
        };
        let prev_prompt = pane_state
            .agent_title_override(kind)
            .and_then(|ov| ov.prompt);
        pane_state.set_agent_title_override(kind, None);
        if pane_state.agent.is_none()
            && pane_state.terminal_agent_exited
            && !pane_state.has_retained_agent_metadata(Some(kind))
        {
            pane_state.terminal_agent_exited = false;
            pane_state.terminal_agent_command = None;
        }
        prev_prompt
    };
    if prev_prompt.is_some() {
        clear_pending_agent_title_sync_if_unbound(state, workspace);
    }
    super::workspace::mark_workspace_layout_dirty(state, workspace);
}

/// 页是否仍存在于指定工作区（或其已加载的同仓库 peer 工作区）的提示词树中。
fn prompt_page_exists(state: &AppState, workspace: usize, prompt: AgentPromptRef) -> bool {
    let Some(ws) = state.workspaces.get(workspace) else {
        return false;
    };
    if ws
        .prompt_panel
        .tree
        .item(prompt.item_id)
        .is_some_and(|item| item.page(prompt.page_id).is_some())
    {
        return true;
    }
    if ws.prompt_panel.loaded {
        return false;
    }
    sync_target_workspaces(state, workspace)
        .into_iter()
        .skip(1)
        .any(|peer_idx| {
            state.workspaces.get(peer_idx).is_some_and(|peer| {
                peer.prompt_panel.loaded
                    && peer
                        .prompt_panel
                        .tree
                        .item(prompt.item_id)
                        .is_some_and(|item| item.page(prompt.page_id).is_some())
            })
        })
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
    let (prev_prompt, committed_binding) = if let Some(pane_state) = state
        .workspaces
        .get_mut(workspace)
        .and_then(|workspace_state| workspace_state.tabs.get_mut(tab))
        .and_then(|tab_state| tab_state.pane_mut(pane))
    {
        let prev_prompt = pane_state
            .agent_title_override(kind)
            .and_then(|ov| ov.prompt);
        let clearing = title.is_none();
        pane_state.set_agent_title_override(kind, title);
        if clearing
            && pane_state.agent.is_none()
            && pane_state.terminal_agent_exited
            && !pane_state.has_retained_agent_metadata(Some(kind))
        {
            pane_state.terminal_agent_exited = false;
            pane_state.terminal_agent_command = None;
        }
        let prompt_ref = pane_state
            .agent_title_override(kind)
            .and_then(|ov| ov.prompt);
        super::workspace::mark_workspace_layout_dirty(state, workspace);
        (prev_prompt, prompt_ref)
    } else {
        (None, None)
    };
    if let Some(prompt_ref) = committed_binding {
        unbind_other_agents_for_prompt(state, workspace, prompt_ref, Some(pane));
    }
    if let Some(old_prompt) = prev_prompt
        && committed_binding != Some(old_prompt)
    {
        clear_pending_agent_title_sync_if_unbound(state, workspace);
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

/// 在 `workspace` 及其同仓库 peer 工作区中定位绑定到某 Prompt 页的 Agent（优先当前活动工作区）。
pub fn find_agent_bound_to_prompt_in_scope(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) -> Option<(usize, usize, PaneId, AgentKind)> {
    if state.active_workspace != workspace
        && workspaces_share_prompt_scope(state, workspace, state.active_workspace)
        && let Some((tab_index, pane_id, kind)) =
            find_agent_bound_to_prompt(state, state.active_workspace, prompt)
    {
        return Some((state.active_workspace, tab_index, pane_id, kind));
    }
    for ws_idx in sync_target_workspaces(state, workspace) {
        if let Some((tab_index, pane_id, kind)) = find_agent_bound_to_prompt(state, ws_idx, prompt)
        {
            return Some((ws_idx, tab_index, pane_id, kind));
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
                if pane.agent.is_none()
                    && pane.terminal_agent_exited
                    && !pane.has_retained_agent_metadata(Some(kind))
                {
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

/// 若 `target` 工作区尚未加载提示词树且同仓库 peer 已加载目标页，则将 peer 的树快照镜像过来，
/// 避免在未经历 DB pump 周期前跨 worktree 同步打开页面失败。
fn mirror_loaded_peer_tree_if_needed(state: &mut AppState, target: usize, prompt: AgentPromptRef) {
    let needs_mirror = state.workspaces.get(target).is_some_and(|ws| {
        !ws.prompt_panel.loaded
            && ws
                .prompt_panel
                .tree
                .item(prompt.item_id)
                .is_none_or(|item| item.page(prompt.page_id).is_none())
    });
    if !needs_mirror {
        return;
    }
    let snapshot = sync_target_workspaces(state, target)
        .into_iter()
        .skip(1)
        .find_map(|peer_idx| {
            let peer = state.workspaces.get(peer_idx)?;
            if peer.prompt_panel.loaded
                && peer
                    .prompt_panel
                    .tree
                    .item(prompt.item_id)
                    .is_some_and(|item| item.page(prompt.page_id).is_some())
            {
                Some((
                    peer.prompt_panel.tree.clone(),
                    peer.prompt_panel.loaded_key.clone(),
                ))
            } else {
                None
            }
        });
    if let (Some((tree, loaded_key)), Some(ws)) = (snapshot, state.workspaces.get_mut(target)) {
        ws.prompt_panel.tree = tree;
        ws.prompt_panel.loaded = true;
        ws.prompt_panel.loaded_key = loaded_key;
    }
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
    mirror_loaded_peer_tree_if_needed(state, workspace, prompt);
    if let Some(restore) = state.compact_restore.as_mut() {
        restore.prompt_collapsed = false;
    }
    // 释放钉住后 Prompt 面板必然回到活动工作区；绑定页也已在上面校验为
    // 存在且已入库，因此这里可以直接打开。
    super::open_prompt_page(state, prompt.item_id, prompt.page_id)
}

/// 从 Prompt 编辑区打开当前页绑定的 Agent 窗格并聚焦主区。
///
/// 若当前活动工作区与目标工作区不一致，先切回目标工作区；未钉住且切走原本打开的页时，
/// 在目标工作区同步打开该绑定页使两侧对齐；主区折叠时先展开。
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
    let Some((target_ws, _, pane_id, _)) =
        find_agent_bound_to_prompt_in_scope(state, workspace, prompt)
    else {
        return false;
    };
    let need_open_prompt_in_target =
        state.active_workspace != target_ws && state.prompt_pinned.is_none();
    // 若右侧 Prompt 钉在非当前激活工作区或跨同仓库 peer 工作区，先切回目标工作区，否则 `focus_agent_pane` 会拒绝跨区窗格。
    if state.active_workspace != target_ws {
        super::workspace::switch_workspace(state, target_ws);
    }
    if need_open_prompt_in_target {
        mirror_loaded_peer_tree_if_needed(state, target_ws, prompt);
        super::open_prompt_page(state, item_id, page);
    }
    // 桌面态 prompt 在左且主区折叠时先展开主区，保证跳过去后窗格真正可见。
    if state.panes_collapsed {
        state.panes_collapsed = false;
    }
    if let Some(restore) = state.compact_restore.as_mut() {
        restore.panes_collapsed = false;
    }
    super::pane::focus_agent_pane(state, pane_id)
}

/// 按条目索引同步激活 Agent 窗格与绑定 Prompt 页（仅测试兼容）。
#[cfg(test)]
pub fn sync_agent_with_prompt(state: &mut AppState, index: usize) -> bool {
    let Some(entry) = state.agent_entries().get(index).copied() else {
        return false;
    };
    sync_agent_target_with_prompt(
        state,
        state.active_workspace,
        entry.tab_index,
        entry.pane_id,
        entry.kind,
    )
}

/// 按显式 `(workspace, tab, pane, kind)` 同步 Agent 窗格与绑定 Prompt 页；
/// 供左侧 Agents 条目双击与 Agent 右键菜单 `Sync prompt` 共用。
pub fn sync_agent_target_with_prompt(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    if agent_title_prompt(state, workspace, tab, pane, kind).is_none() {
        return false;
    }
    if state.active_workspace != workspace {
        super::workspace::switch_workspace(state, workspace);
    }
    if state.panes_collapsed {
        state.panes_collapsed = false;
    }
    if let Some(restore) = state.compact_restore.as_mut() {
        restore.panes_collapsed = false;
        restore.prompt_collapsed = false;
    }
    super::pane::focus_agent_pane(state, pane);
    open_agent_prompt(state, workspace, tab, pane, kind)
}

/// 点击右侧 Prompt 标题行最右侧的 `[⇄]` 图标：立刻切换到绑定的 Agent 窗格并聚焦主区。
pub fn sync_prompt_with_agent(state: &mut AppState) -> bool {
    let workspace = state.prompt_workspace();
    let Some((owner, page)) = state.workspaces.get(workspace).and_then(|ws| {
        if ws.prompt_panel.mode != PromptMode::Editor {
            return None;
        }
        let owner = ws.prompt_panel.editing?;
        let (_, active) = ws.prompt_panel.editing_pages()?;
        Some((owner, active))
    }) else {
        return false;
    };
    open_bound_agent_for_prompt(state, workspace, owner, page)
}

/// 从 Prompt 编辑区解除当前页与 Agent 的绑定（含同仓库 peer worktree），并清空该 Agent 的侧栏标题覆盖。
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
    let mut cleared = false;
    for ws_idx in sync_target_workspaces(state, workspace) {
        cleared |= unbind_other_agents_for_prompt(state, ws_idx, prompt, None);
    }
    clear_pending_agent_title_sync_if_unbound(state, workspace);
    cleared
}

/// 两个工作区是否共享同一套 Prompt 树作用域：同索引，或同属同一非空 `repo_key`（`cwd == None` 严格隔离）。
pub(crate) fn workspaces_share_prompt_scope(state: &AppState, a: usize, b: usize) -> bool {
    if a == b {
        return a < state.workspaces.len();
    }
    let Some(key_a) = state.workspaces.get(a).and_then(|ws| ws.repo_key()) else {
        return false;
    };
    state
        .workspaces
        .get(b)
        .and_then(|ws| ws.repo_key())
        .is_some_and(|key_b| key_b == key_a)
}

/// 收集标题同步的目标工作区索引：始终包含 `workspace` 本身；若存在 `Some(repo_key)`，
/// 一并包含同仓库的所有 peer 工作区（`cwd == None` 的工作区保持严格隔离）。
pub(crate) fn sync_target_workspaces(state: &AppState, workspace: usize) -> Vec<usize> {
    let Some(ws) = state.workspaces.get(workspace) else {
        return Vec::new();
    };
    let mut targets = vec![workspace];
    if let Some(repo_key) = ws.repo_key().map(Path::to_path_buf) {
        for (idx, candidate) in state.workspaces.iter().enumerate() {
            if idx != workspace && candidate.repo_key() == Some(repo_key.as_path()) {
                targets.push(idx);
            }
        }
    }
    targets
}

/// 工作区或同仓库 peer 工作区内是否存在绑定到 `prompt` 的 Agent。
fn has_bound_agent_in_sync_scope(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) -> bool {
    sync_target_workspaces(state, workspace)
        .into_iter()
        .any(|ws_idx| find_agent_bound_to_prompt(state, ws_idx, prompt).is_some())
}

/// 判断当前解析出的标题是否为 `/title` 后台生成中的占位符，避免将 `Generating title...` 同步到侧栏 Agent。
fn is_pending_generated_placeholder(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    next_trimmed: &str,
) -> bool {
    if next_trimmed != crate::ui::text::PROMPT_TITLE_GENERATING {
        return false;
    }
    state.pending_prompt_titles.values().any(|pending| {
        if pending.editing != PromptEditing::Item(prompt.item_id)
            || pending.page_id != prompt.page_id
        {
            return false;
        }
        let pending_ws = match pending.workspace_key.as_ref() {
            Some(expected_key) => state
                .workspaces
                .get(pending.workspace_index)
                .is_some_and(|ws| ws.persistence_key() == Some(expected_key.as_path()))
                .then_some(pending.workspace_index)
                .or_else(|| {
                    state
                        .workspaces
                        .iter()
                        .position(|ws| ws.persistence_key() == Some(expected_key.as_path()))
                }),
            None => (pending.workspace_index < state.workspaces.len())
                .then_some(pending.workspace_index),
        };
        pending_ws.is_some_and(|ws_idx| workspaces_share_prompt_scope(state, workspace, ws_idx))
    })
}

/// 若挂起的 300ms 标题同步防抖指向 `(workspace, prompt)`（含同仓库 peer），立即清除。
pub(crate) fn clear_pending_agent_title_sync(
    state: &mut AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) {
    if state.agent_title_sync.is_some_and(|pending| {
        pending.prompt == prompt
            && workspaces_share_prompt_scope(state, workspace, pending.workspace)
    }) {
        state.agent_title_sync = None;
    }
}

/// 删除指定 Prompt 页时清除指向该页的挂起标题同步防抖。
pub(crate) fn clear_pending_agent_title_sync_for_page(
    state: &mut AppState,
    workspace: usize,
    item_id: i64,
    page_id: PromptPageId,
) {
    clear_pending_agent_title_sync(state, workspace, AgentPromptRef { item_id, page_id });
}

/// 删除指定 Prompt 条目时清除指向该条目的挂起标题同步防抖。
pub(crate) fn clear_pending_agent_title_sync_for_item(
    state: &mut AppState,
    workspace: usize,
    item_id: i64,
) {
    if state.agent_title_sync.is_some_and(|pending| {
        pending.prompt.item_id == item_id
            && workspaces_share_prompt_scope(state, workspace, pending.workspace)
    }) {
        state.agent_title_sync = None;
    }
}

/// 清空指定工作区提示词树后，清除指向该工作区的挂起标题同步防抖。
pub(crate) fn clear_pending_agent_title_sync_for_workspace(state: &mut AppState, workspace: usize) {
    if state
        .agent_title_sync
        .is_some_and(|pending| pending.workspace == workspace)
    {
        state.agent_title_sync = None;
    }
}

/// 若挂起防抖对应的页已失效，或在所属工作区（含同仓库 peer）内已无绑定 Agent，则清除防抖。
pub(crate) fn clear_pending_agent_title_sync_if_unbound(state: &mut AppState, workspace: usize) {
    let Some(pending) = state.agent_title_sync else {
        return;
    };
    if !workspaces_share_prompt_scope(state, workspace, pending.workspace) {
        return;
    }
    if !prompt_page_exists(state, pending.workspace, pending.prompt)
        || !has_bound_agent_in_sync_scope(state, pending.workspace, pending.prompt)
    {
        state.agent_title_sync = None;
    }
}

/// 计算工作区内某已保存 Prompt 页的权威显示标题（与 Prompt `Recent` 抽屉同口径）：
/// 优先使用 `live_override`；否则若该页正是当前编辑器打开的实时页（且无未收束粘贴提案），
/// 则读 `state.prompt.text()`，其余读 `page.content`。
/// 回退顺序与 `page_display_title` 一致：块标题 → 模板命令名 → 页名 → `Page N`。
fn resolve_bound_prompt_title(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    live_override: Option<&str>,
) -> Option<String> {
    let panel = &state.workspaces.get(workspace)?.prompt_panel;
    let item = panel.tree.item(prompt.item_id)?;
    let (index, page) = item
        .pages
        .iter()
        .enumerate()
        .find(|(_, candidate)| candidate.id == prompt.page_id)?;
    let content = match live_override {
        Some(text) => text,
        None => {
            let live_ws = state.prompt_workspace();
            let is_live = workspaces_share_prompt_scope(state, workspace, live_ws)
                && state.workspaces.get(live_ws).is_some_and(|ws| {
                    let live_panel = &ws.prompt_panel;
                    live_panel.mode != PromptMode::Tree
                        && live_panel.editing == Some(PromptEditing::Item(prompt.item_id))
                        && live_panel
                            .tree
                            .item(prompt.item_id)
                            .is_some_and(|it| it.active_page == prompt.page_id)
                })
                && !state.prompt.paste_proposal_open();
            if is_live {
                state.prompt.text()
            } else {
                page.content.as_str()
            }
        }
    };
    Some(crate::app::prompt::page_display_title(page, index, content))
}

/// 实时编辑右侧 Prompt 后调度 300ms 尾沿防抖。
///
/// 仅在当前正编辑的已保存页于当前或同仓库 peer 工作区存在绑定 Agent 时才置位定时器。
pub fn schedule_agent_title_sync(state: &mut AppState, now: Instant) {
    if state.prompt.paste_proposal_open() {
        return;
    }
    let workspace = state.prompt_workspace();
    let Some((item_id, page_id)) = state.workspaces.get(workspace).and_then(|ws| {
        if ws.prompt_panel.mode == PromptMode::Tree {
            return None;
        }
        let PromptEditing::Item(item_id) = ws.prompt_panel.editing? else {
            return None;
        };
        let active = ws.prompt_panel.tree.item(item_id)?.active_page;
        active.saved()?;
        Some((item_id, active))
    }) else {
        state.agent_title_sync = None;
        return;
    };
    let prompt = AgentPromptRef { item_id, page_id };
    if !has_bound_agent_in_sync_scope(state, workspace, prompt) {
        clear_pending_agent_title_sync(state, workspace, prompt);
        return;
    }
    state.agent_title_sync = Some(AgentTitleSyncPending {
        workspace,
        prompt,
        due_at: now + AGENT_TITLE_SYNC_DELAY,
    });
}

/// 定时轮询：到期且无未收束粘贴提案时，把最新标题同步到左侧绑定 Agent；返回是否发生变更。
pub fn tick_agent_title_sync(state: &mut AppState, now: Instant) -> bool {
    let Some(pending) = state.agent_title_sync else {
        return false;
    };
    if now < pending.due_at || state.prompt.paste_proposal_open() {
        return false;
    }
    state.agent_title_sync = None;
    sync_agent_title_for_prompt(state, pending.workspace, pending.prompt, None)
}

/// 将指定 Prompt 页的最新显示标题同步到本工作区及同仓库 peer 工作区中绑定的 Agent（内容未变时为纯 no-op）。
pub fn sync_agent_title_for_prompt(
    state: &mut AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    live_override: Option<&str>,
) -> bool {
    let Some(next_title) = resolve_bound_prompt_title(state, workspace, prompt, live_override)
    else {
        return false;
    };
    let next_trimmed = next_title.trim();
    if next_trimmed.is_empty()
        || is_pending_generated_placeholder(state, workspace, prompt, next_trimmed)
    {
        return false;
    }
    let targets = sync_target_workspaces(state, workspace);
    let mut changed = false;
    for ws_idx in targets {
        let Some(ws) = state.workspaces.get_mut(ws_idx) else {
            continue;
        };
        let mut ws_changed = false;
        for tab in &mut ws.tabs {
            for pane_id in tab.layout.pane_ids() {
                let Some(pane) = tab.pane_mut(pane_id) else {
                    continue;
                };
                if let Some((_, ov)) = pane.terminal_agent_title.as_mut()
                    && ov.prompt == Some(prompt)
                    && ov.text != next_trimmed
                {
                    ov.text = next_trimmed.to_string();
                    ws_changed = true;
                }
            }
        }
        if ws_changed {
            super::workspace::mark_workspace_layout_dirty(state, ws_idx);
            changed = true;
        }
    }
    changed
}

/// 工作区 Prompt 树整体重载后，刷新该工作区内所有已绑定 Agent 的标题。
pub fn sync_all_bound_agent_titles(state: &mut AppState, workspace: usize) -> bool {
    let Some(ws) = state.workspaces.get(workspace) else {
        return false;
    };
    let bindings: Vec<AgentPromptRef> = ws
        .tabs
        .iter()
        .flat_map(|tab| {
            tab.layout
                .pane_ids()
                .into_iter()
                .filter_map(|pid| tab.pane(pid))
        })
        .filter_map(|pane| pane.terminal_agent_title.as_ref()?.1.prompt)
        .collect();
    let mut changed = false;
    for prompt in bindings {
        changed |= sync_agent_title_for_prompt(state, workspace, prompt, None);
    }
    clear_pending_agent_title_sync_if_unbound(state, workspace);
    changed
}

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod sync_tests;
