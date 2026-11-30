//! 工作区与标签页生命周期、路径切换与工作区级 Prompt 打开。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::overlay::{NewWorkspace, Overlay, TextInput};
use crate::app::state::{
    AppState, Pane, PaneKind, PendingAgentLaunch, Tab, Workspace, current_workspace_identity,
    home_dir, unique_workspace_name, workspace_label,
};
use crate::tiling::PaneId;

use super::todo::commit_todo_edit;
use crate::ui::text;

use super::editor::{
    focus_prompt, load_displayed_draft, release_prompt_pin, swap_display_prompt, sync_mention_root,
};
use super::prompt::commit_prompt_buffer;
use super::selection::clear_selection;
use super::worktree::request_git_refresh;

/// 标记指定工作区的标签/窗格/Agent 布局需要持久化同步。
pub fn mark_workspace_layout_dirty(state: &mut AppState, workspace: usize) {
    if let Some(ws) = state.workspaces.get_mut(workspace) {
        ws.layout_dirty = true;
    }
}

/// 标记包含指定窗格的工作区布局需要持久化同步。
pub fn mark_pane_layout_dirty(state: &mut AppState, pane: PaneId) {
    for ws in &mut state.workspaces {
        if ws.tabs.iter().any(|tab| tab.pane(pane).is_some()) {
            ws.layout_dirty = true;
            break;
        }
    }
}

/// 打开新建工作区弹窗：清空滚动与拖拽状态，输入框初始为空。
pub fn open_new_workspace_dialog(state: &mut AppState) {
    state.workspace_scroll_drag = None;
    state.workspace_drag = None;
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.workspace_history.new_workspace_confirming = false;
    state.overlay = Some(Overlay::NewWorkspace(NewWorkspace {
        input: TextInput::new(String::new()),
    }));
}

/// 解析用户输入的工作区路径：
/// 1. 空输入或纯引号包裹的空串返回 Ok(None)（表示继承默认工作区路径）；
/// 2. 经平台粘贴规范化（剥离外层引号、`file://` URI、shell 反斜杠转义）；
/// 3. 支持 `~` / `~/...`（含 Windows `~\...`）展开为当前用户 HOME 目录；
/// 4. 相对路径以基准路径（当前工作区路径或进程路径）展开；
/// 5. 校验目标路径必须在磁盘上存在且必须为目录。
pub fn parse_workspace_path(
    input: &str,
    base_cwd: Option<&Path>,
) -> Result<Option<PathBuf>, &'static str> {
    let raw = input.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let unquoted = if (raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2)
        || (raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2)
    {
        raw[1..raw.len() - 1].trim()
    } else {
        raw
    };
    if unquoted.is_empty() {
        return Ok(None);
    }
    let normalized = crate::platform::normalize_pasted_path_input(input);
    if normalized.is_empty() {
        return Ok(None);
    }
    let path = if let Some(expanded) = crate::platform::expand_tilde_path(&normalized) {
        expanded.map_err(|()| text::TOAST_HOME_DIR_NOT_FOUND)?
    } else {
        let p = Path::new(&normalized);
        if p.is_relative() {
            if let Some(base) = base_cwd {
                base.join(p)
            } else if let Ok(current) = std::env::current_dir() {
                current.join(p)
            } else {
                p.to_path_buf()
            }
        } else {
            p.to_path_buf()
        }
    };
    if !path.exists() {
        return Err(text::TOAST_DIRECTORY_NOT_FOUND);
    }
    if !path.is_dir() {
        return Err(text::TOAST_PATH_NOT_DIR);
    }
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(Some(path))
}

/// 新建工作区并激活：如果提供了目标 cwd 则以其为根路径，否则取当前工作区焦点终端的实时 cwd
/// 回退主终端 cwd 与进程 cwd；名字取目录末段（对齐 herdr），重名追加最小未用序号；
/// 立即登记 cwd 的 git 元数据查询；PTY 由事件循环按状态对齐启动。
pub fn create_workspace_with_cwd(state: &mut AppState, target_cwd: Option<PathBuf>) {
    let (cwd, base) = match target_cwd {
        Some(cwd) => {
            let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
            let base = workspace_label(&cwd, home_dir().as_deref());
            (Some(cwd), base)
        }
        None => match state
            .active_terminal_cwd()
            .or_else(|| state.active_workspace().cwd.clone())
        {
            Some(cwd) => {
                let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
                let base = workspace_label(&cwd, home_dir().as_deref());
                (Some(cwd), base)
            }
            None => current_workspace_identity(),
        },
    };
    let saved_manual = cwd.as_deref().and_then(|path| {
        state
            .workspace_history
            .entries
            .iter()
            .find(|entry| {
                entry.path == path && entry.name_is_manual && !entry.name.trim().is_empty()
            })
            .map(|entry| entry.name.clone())
    });
    let effective_base = saved_manual.as_deref().unwrap_or(&base);
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });
    let mut workspace = Workspace::single_terminal(name, cwd.clone());
    workspace.name_is_manual = saved_manual.is_some();
    // 同路径工作区已加载过 `@` 候选时直接继承，新建工作区首帧即可展示完整候选。
    if let Some(source) = cwd
        .as_deref()
        .and_then(|path| {
            state
                .workspaces
                .iter()
                .find(|existing| existing.cwd.as_deref() == Some(path))
        })
        .and_then(mention_inventory_source)
        && let Some(pane_id) = workspace.root_pane()
        && let Some(pane) = workspace
            .tabs
            .first_mut()
            .and_then(|tab| tab.pane_mut(pane_id))
    {
        pane.copy_mention_inventory_from(source);
    }
    state.workspaces.push(workspace);
    let from = state.active_workspace;
    state.active_workspace = state.workspaces.len().saturating_sub(1);
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, state.active_workspace);
    }
    if let Some(cwd) = cwd.as_deref() {
        state
            .workspace_history
            .hidden_worktrees
            .retain(|hidden| hidden.as_path() != cwd);
        request_git_refresh(state, cwd);
        state
            .effects
            .push(crate::app::effects::Effect::RecordWorkspace {
                path: cwd.to_path_buf(),
                name: base,
            });
        state
            .effects
            .push(crate::app::effects::Effect::RestoreWorkspaceLayout {
                path: cwd.to_path_buf(),
            });
    }
    super::workspace_history::exit_workspace_history(state);
    clear_selection(state);
    super::focus::focus_panes(state);
    super::chat::refresh_active_tab_lx_status(state);
    super::todo::sync_todo_scope_with_workspace(state, true);
}

/// 新建工作区（无指定路径，继承当前终端/工作区路径）。
pub fn create_workspace(state: &mut AppState) {
    create_workspace_with_cwd(state, None);
}

/// 在目标工作区追加终端标签并激活：初始 cwd 为工作区固定根路径，直接进入终端视图；
/// PTY 由事件循环按状态对齐启动。
pub fn create_terminal_in_workspace(state: &mut AppState, target: usize) {
    let _ = create_terminal_tab(state, target);
}

/// 新建终端标签的共用主体：返回新标签根窗格。
///
/// 继承工作区最近模型与 `@` 候选快照，切到目标工作区并聚焦窗格；
/// 目标工作区不存在返回 None。
fn create_terminal_tab(state: &mut AppState, target: usize) -> Option<PaneId> {
    let inherited = state
        .workspaces
        .get(target)
        .and_then(|workspace| workspace.lx_model.clone());
    let workspace = state.workspaces.get_mut(target)?;
    workspace.pty_active = true;
    let mut tab = Tab::single_terminal();
    if let Some(selection) = inherited
        && let Some(id) = tab.root_pane()
        && let Some(pane) = tab.pane_mut(id)
    {
        pane.lx.chat.selection = Some(selection);
    }
    if let Some(source) = mention_inventory_source(workspace)
        && let Some(id) = tab.root_pane()
        && let Some(pane) = tab.pane_mut(id)
    {
        pane.copy_mention_inventory_from(source);
    }
    let created = tab.root_pane();
    workspace.tabs.push(tab);
    workspace.active_tab = workspace.tabs.len().saturating_sub(1);
    let from = state.active_workspace;
    state.active_workspace = target;
    mark_workspace_layout_dirty(state, target);
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, target);
    }
    clear_selection(state);
    if from != target {
        reset_workspace_switch_transient_state(state, true);
        super::todo::sync_todo_scope_with_workspace(state, true);
    }
    super::focus::focus_panes(state);
    created
}

/// 新 Agent 标签的启动延时：给 shell 留出启动与首屏提示时间，避免命令插进初始化过程。
pub const AGENT_LAUNCH_DELAY: Duration = Duration::from_millis(150);

/// 新建终端标签并在 PTY 就绪后写入 Agent 启动命令；返回新标签根窗格。
///
/// 这里只登记待写入命令，真正的字节由事件循环在 PTY 对齐后写入。
pub fn create_agent_tab(state: &mut AppState, workspace: usize, command: &str) -> Option<PaneId> {
    create_agent_tab_with_launch_command(state, workspace, command, command)
}

/// 新建终端标签并分别登记持久重拉命令与本次一次性启动命令（供右侧 Web `/report` handoff 使用）。
pub fn create_agent_tab_with_launch_command(
    state: &mut AppState,
    workspace: usize,
    persisted_command: &str,
    launch_command: &str,
) -> Option<PaneId> {
    let pane = create_terminal_tab(state, workspace)?;
    let target = state.pane_mut_anywhere(pane)?;
    target.agent = None;
    target.terminal_agent_command = Some(persisted_command.to_string());
    target.pending_launch = Some(PendingAgentLaunch {
        command: launch_command.to_string(),
        at: Instant::now() + AGENT_LAUNCH_DELAY,
    });
    mark_workspace_layout_dirty(state, workspace);
    Some(pane)
}

/// 打开 Prompt 并绑定工作区路径：切换激活目标工作区，展开并聚焦；
/// 提及扫描根与顶栏路径名随显式绑定根显示。
pub fn open_prompt_for_workspace(state: &mut AppState, target: usize) {
    let Some(root) = state
        .workspaces
        .get(target)
        .map(|workspace| workspace.cwd.clone())
    else {
        return;
    };
    release_prompt_pin(state);
    switch_workspace(state, target);
    state.prompt_root = root;
    state.prompt_collapsed = false;
    focus_prompt(state);
}

/// 打开 Prompt 并绑定窗格 cwd：保持当前工作区，展开并聚焦；
/// 窗格尚未轮询到 cwd 时回退工作区路径。
pub fn open_prompt_for_pane(state: &mut AppState, pane: PaneId) {
    let root = state
        .pane_anywhere(pane)
        .and_then(|target| target.cwd.clone())
        .or_else(|| state.active_workspace().cwd.clone());
    release_prompt_pin(state);
    clear_selection(state);
    state.prompt_root = root;
    state.prompt_collapsed = false;
    focus_prompt(state);
}

/// 切换工作区路径的 shell 命令：双引号包裹并转义 `\`、`"`、`$` 与反引号，杜绝命令注入。
pub(crate) fn switch_cwd_command(path: &Path) -> Vec<u8> {
    let mut command = String::from("cd \"");
    for ch in path.to_string_lossy().chars() {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            command.push('\\');
        }
        command.push(ch);
    }
    command.push_str("\"\n");
    command.into_bytes()
}

/// 切换终端窗格到工作区固定路径：返回写入目标窗格的 `cd` 命令；
/// 工作区无固定路径、目标窗格已不存在或非终端时返回 None。
pub(crate) fn switch_to_workspace_cwd(
    state: &AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
) -> Option<(PaneId, Vec<u8>)> {
    let ws = state.workspaces.get(workspace)?;
    let path = ws.cwd.as_deref()?;
    let pane_state = ws.tabs.get(tab)?.pane(pane)?;
    (pane_state.kind == PaneKind::Terminal).then(|| (pane, switch_cwd_command(path)))
}

/// 同步当前工作区路径到终端路径：更新工作区 cwd、自动命名与 git 查询，
/// 并同步活跃 prompt 根目录；终端无有效路径时忽略。
pub(crate) fn sync_workspace_cwd(state: &mut AppState, workspace: usize, pane: PaneId) {
    let Some(new_cwd) = state
        .workspaces
        .get(workspace)
        .and_then(|ws| ws.tabs.iter().find_map(|t| t.pane(pane)))
        .and_then(|target| target.cwd.clone())
    else {
        return;
    };
    let new_cwd = std::fs::canonicalize(&new_cwd).unwrap_or(new_cwd);
    let target_ws = workspace;
    let name_is_manual = state
        .workspaces
        .get(target_ws)
        .is_some_and(|ws| ws.name_is_manual);
    let new_name = if !name_is_manual {
        let base = workspace_label(&new_cwd, home_dir().as_deref());
        Some(unique_workspace_name(&base, |candidate| {
            state
                .workspaces
                .iter()
                .enumerate()
                .any(|(i, ws)| i != target_ws && ws.name == candidate)
        }))
    } else {
        None
    };
    let Some(workspace) = state.workspaces.get_mut(target_ws) else {
        return;
    };
    workspace.cwd = Some(new_cwd.clone());
    if let Some(name) = new_name {
        workspace.name = name;
    }
    workspace.git = None;
    request_git_refresh(state, &new_cwd);
    let record_path = new_cwd.clone();
    if state.prompt_workspace() == target_ws {
        state.prompt_root = Some(new_cwd);
        sync_mention_root(state);
    } else if let Some(draft) = state
        .workspaces
        .get_mut(target_ws)
        .and_then(|ws| ws.prompt.as_mut())
    {
        draft.root = Some(new_cwd);
    }
    // 显式同步 cwd 等同一次打开：登记历史，保证活跃/历史顺序与信任记录一致。
    state
        .effects
        .push(crate::app::effects::Effect::RecordWorkspace {
            name: workspace_label(&record_path, home_dir().as_deref()),
            path: record_path,
        });
    mark_workspace_layout_dirty(state, target_ws);
    super::todo::sync_todo_scope_with_workspace(state, false);
}

/// 切换或切入工作区时统一清理跨工作区残留的拖拽、悬停、Agents 滚动状态并刷新缓存。
pub(super) fn reset_workspace_switch_transient_state(state: &mut AppState, switched: bool) {
    state.prompt_drag = None; // 拖拽现场不跨工作区存活
    state.prompt_recent_hover = None;
    state.prompt_todo_scroll_drag = None;
    // 编辑中切工作区走提交；作用域切换由 `sync_todo_scope_with_workspace` 按跟随策略处理。
    commit_todo_edit(state);
    // Agents 列表随工作区切换：滚动、拖拽与悬停复位，避免旧槽位错位。
    state.agent_scroll = 0;
    state.agent_hover = None;
    state.agent_scroll_drag = None;
    if switched {
        super::mark_mention_caches_dirty(state);
        super::chat::refresh_active_tab_lx_status(state);
    }
}

/// 切换当前工作区；越界忽略。
pub fn switch_workspace(state: &mut AppState, index: usize) {
    if index >= state.workspaces.len() {
        return;
    }
    let from = state.active_workspace;
    state.active_workspace = index;
    state.workspaces[index].pty_active = true;
    if state.prompt_pinned.is_none() {
        swap_display_prompt(state, from, index);
    }
    clear_selection(state);
    reset_workspace_switch_transient_state(state, from != index);
    super::todo::sync_todo_scope_with_workspace(state, true);
    // 只有 Prompt 持焦点时才交回主区：Todo 焦点按设计不随工作区变化，
    // 侧栏自己刚点的也不该被切换动作抢走。
    if state.prompt_focused() {
        super::focus::focus_panes(state);
    }
}

/// 新建标签并激活：追加自动命名标签；PTY 由事件循环按状态对齐启动。
pub fn create_tab(state: &mut AppState) {
    let inherited = state.active_workspace().lx_model.clone();
    let workspace = state.active_workspace_mut();
    let mut tab = Tab::single_terminal();
    let created = tab.root_pane();
    if let Some(source) = mention_inventory_source(workspace)
        && let Some(id) = tab.root_pane()
        && let Some(pane) = tab.pane_mut(id)
    {
        pane.copy_mention_inventory_from(source);
    }
    workspace.tabs.push(tab);
    workspace.active_tab = workspace.tabs.len().saturating_sub(1);
    clear_selection(state);
    super::focus::focus_panes(state);
    // 新标签默认落在 lx 欢迎页；先继承本工作区最近使用的模型，再解析状态。
    // 否则底部状态行会停在 `no model`，或错误落到全局 default/recent。
    if let Some(selection) = inherited
        && let Some(pane) = created
        && let Some(target) = state.pane_mut_anywhere(pane)
    {
        target.lx.chat.selection = Some(selection);
    }
    if let Some(pane) = created {
        super::chat::refresh_lx_status(state, pane);
    }
    mark_workspace_layout_dirty(state, state.active_workspace);
}

/// 取工作区活跃标签根窗格作为 `@` 候选快照来源。
fn mention_inventory_source(workspace: &Workspace) -> Option<&Pane> {
    let tab = workspace.tabs.get(workspace.active_tab)?;
    tab.root_pane().and_then(|id| tab.pane(id))
}

/// 切换当前工作区的标签；越界忽略。
pub fn switch_tab(state: &mut AppState, index: usize) {
    let changed = {
        let workspace = state.active_workspace_mut();
        if index >= workspace.tabs.len() {
            return;
        }
        let changed = workspace.active_tab != index;
        workspace.active_tab = index;
        changed
    };
    if changed {
        mark_workspace_layout_dirty(state, state.active_workspace);
    }
    clear_selection(state);
    super::focus::focus_panes(state);
    super::chat::refresh_active_tab_lx_status(state);
}

/// 标签栏滚动最大偏移；由调用方按当前几何计算并钳制。
pub fn set_tab_scroll(state: &mut AppState, offset: usize, max: usize) -> bool {
    let offset = offset.min(max);
    if offset == state.tab_scroll {
        return false;
    }
    state.tab_scroll = offset;
    true
}

/// 按步长滚动标签栏；越界钳制；返回是否变化。
pub fn scroll_tab_bar(state: &mut AppState, delta: isize, max: usize) -> bool {
    let target = (state.tab_scroll.min(max) as isize).saturating_add(delta);
    set_tab_scroll(state, target.clamp(0, max as isize) as usize, max)
}

/// 采集待关闭窗格的释放快照（必须在从 `AppState` 移除前调用）。
fn collect_released_panes(
    state: &AppState,
    panes: &[PaneId],
) -> Vec<crate::app::effects::ReleasedPane> {
    panes
        .iter()
        .map(|&pane_id| {
            let pane = state.pane_anywhere(pane_id);
            crate::app::effects::ReleasedPane {
                pane: pane_id,
                session_id: pane.and_then(|target| target.lx.chat.session_id.clone()),
                workspace_cwd: state
                    .chat_session_key_for_pane(pane_id)
                    .or_else(|| state.workspace_cwd_for_pane(pane_id)),
            }
        })
        .collect()
}

/// 清理窗格独占的拖拽/选中/点击/Toast 瞬时交互现场。
fn clear_pane_interaction_state(state: &mut AppState, pane: PaneId) {
    if state.toast.as_ref().and_then(|toast| toast.anchor) == Some(pane) {
        state.toast = None;
    }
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
    super::selection::clear_lx_selection_for(state, pane);
    if state
        .lx_selection_autoscroll
        .is_some_and(|plan| plan.pane == pane)
    {
        state.lx_selection_autoscroll = None;
    }
    if state.lx_input_drag == Some(pane) {
        state.lx_input_drag = None;
    }
    if state.ask_input_drag == Some(pane) {
        state.ask_input_drag = None;
    }
    if state
        .lx_card_press
        .as_ref()
        .is_some_and(|(id, _)| *id == pane)
    {
        state.lx_card_press = None;
    }
    if state.task_list_click.is_some_and(|(id, _, _)| id == pane) {
        state.task_list_click = None;
    }
    if state.lx_scroll_drag.is_some_and(|(id, _)| id == pane) {
        state.lx_scroll_drag = None;
    }
    if state
        .lx_history_scroll_drag
        .is_some_and(|(id, _)| id == pane)
    {
        state.lx_history_scroll_drag = None;
    }
    if state
        .task_list_scroll_drag
        .is_some_and(|(id, _)| id == pane)
    {
        state.task_list_scroll_drag = None;
    }
    if state
        .task_agents_scroll_drag
        .is_some_and(|(id, _)| id == pane)
    {
        state.task_agents_scroll_drag = None;
    }
    if state.task_btw_scroll_drag.is_some_and(|(id, _)| id == pane) {
        state.task_btw_scroll_drag = None;
    }
    state.agent_last_working_at.remove(&pane);
}

/// 关闭工作区：至少保留一个；关闭当前工作区后焦点落到同索引，越界回退末项。
pub(crate) fn close_workspace(state: &mut AppState, target: usize) {
    if state.workspaces.len() <= 1 || target >= state.workspaces.len() {
        return;
    }
    let removed_active = target == state.active_workspace;
    let display_removed = target == state.prompt_workspace();
    let removed_git = state.workspaces[target].git.clone();
    let removed_panes: Vec<PaneId> = state.workspaces[target]
        .tabs
        .iter()
        .flat_map(|tab| tab.layout.pane_ids())
        .collect();
    let released = collect_released_panes(state, &removed_panes);
    // 被关闭工作区若在显示态，其编辑缓冲先提交落库再快照布局，避免丢失防抖期内的 Agent 标题更新。
    if display_removed {
        commit_prompt_buffer(state, target);
    }
    // 关闭工作区前若为该 canonical 目录首个打开实例，抢救其当前布局快照落库（副本不覆盖主记录）。
    if let Some(cwd) = state.workspaces[target].cwd.clone() {
        let canon = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        let has_earlier_same_cwd = state.workspaces[..target].iter().any(|ws| {
            ws.cwd.as_deref().is_some_and(|other| {
                std::fs::canonicalize(other).unwrap_or_else(|_| other.to_path_buf()) == canon
            })
        });
        if !has_earlier_same_cwd {
            let layout = state.workspaces[target].to_persisted_layout();
            state
                .effects
                .push(crate::app::effects::Effect::SaveWorkspaceLayoutSnapshot {
                    path: cwd,
                    layout,
                });
        }
    }
    let removed = state.workspaces.remove(target);
    for tab in &removed.tabs {
        for pane_id in tab.layout.pane_ids() {
            clear_pane_interaction_state(state, pane_id);
            if let Some(session_id) = tab
                .pane(pane_id)
                .and_then(|pane| pane.lx.chat.session_id.clone())
            {
                state
                    .effects
                    .push(crate::app::effects::Effect::CancelExternalAgents {
                        pane: Some(pane_id),
                        session_id,
                        agent_id: None,
                    });
            }
        }
    }
    if !released.is_empty() {
        state
            .effects
            .push(crate::app::effects::Effect::ReleasePanes(released));
    }
    let active_roots: Vec<PathBuf> = state
        .workspaces
        .iter()
        .filter_map(|ws| ws.repo_key().map(Path::to_path_buf))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    state
        .effects
        .push(crate::app::effects::Effect::ReconcileMcpRoots { active_roots });
    if state.toast.is_none()
        && let Some(mut rescued) = removed
            .tabs
            .iter()
            .flat_map(|tab| {
                tab.layout
                    .pane_ids()
                    .into_iter()
                    .filter_map(move |id| tab.pane(id))
            })
            .find_map(|pane| pane.lx.toast.clone())
    {
        rescued.anchor = None;
        state.toast = Some(rescued);
    }
    if removed_active {
        state.active_workspace = state.active_workspace.min(state.workspaces.len() - 1);
        state.workspaces[state.active_workspace].pty_active = true;
        reset_workspace_switch_transient_state(state, true);
    } else if target < state.active_workspace {
        state.active_workspace -= 1;
    }
    match state.prompt_pinned {
        Some(pinned) if pinned == target => state.prompt_pinned = None,
        Some(pinned) if pinned > target => state.prompt_pinned = Some(pinned - 1),
        _ => {}
    }
    match state.pending_todo_prompt_open.as_mut() {
        Some(pending) if pending.workspace == target => state.pending_todo_prompt_open = None,
        Some(pending) if pending.workspace > target => pending.workspace -= 1,
        _ => {}
    }
    match state.agent_title_sync.as_mut() {
        Some(pending) if pending.workspace == target => state.agent_title_sync = None,
        Some(pending) if pending.workspace > target => pending.workspace -= 1,
        _ => {}
    }
    state
        .pending_prompt_titles
        .retain(|_, pending| pending.workspace_index != target);
    for pending in state.pending_prompt_titles.values_mut() {
        if pending.workspace_index > target {
            pending.workspace_index -= 1;
        }
    }
    if let Some(pending) = state.agent_title_sync {
        super::agent_title::clear_pending_agent_title_sync_if_unbound(state, pending.workspace);
    }
    if display_removed {
        load_displayed_draft(state);
    }
    // 拖拽现场不跨面板/工作区存活：索引整体前移，现场行号无论显示的
    // 工作区是否被关都不再可信，故无条件清理。
    state.prompt_drag = None;
    state.workspace_hover = None;
    state.workspace_unopened_hover = None;
    if let Some(git) = removed_git {
        let key = &git.repo_root;
        let main_open_cwd = state.workspaces.iter().find_map(|ws| {
            ws.git
                .as_ref()
                .filter(|other| !other.is_linked && other.repo_root == *key)
                .map(|_| ws.cwd.clone())
        });
        if git.is_linked {
            // 主工作区仍开启「Show git worktrees」时，保留刚关闭的 linked worktree 在缓存中以灰色未打开形态原地留存。
            if state.is_git_worktrees_shown(key)
                && let Some(main_cwd) = main_open_cwd
            {
                let entries = state.repo_worktrees.entry(key.clone()).or_default();
                if !entries.iter().any(|entry| entry.path == git.checkout_path) {
                    entries.push(crate::git::WorktreeEntry {
                        path: git.checkout_path,
                        branch: git.branch,
                        is_bare: false,
                    });
                }
                if let Some(main_cwd) = main_cwd {
                    request_git_refresh(state, &main_cwd);
                }
            }
        } else if main_open_cwd.is_none() {
            state.shown_git_worktrees.retain(|root| root != key);
            state.collapsed_groups.retain(|group| group != key);
            if !state
                .workspaces
                .iter()
                .any(|ws| ws.git.as_ref().is_some_and(|other| other.repo_root == *key))
            {
                state.repo_worktrees.remove(key);
            }
        }
    }
    clear_selection(state);
    super::todo::sync_todo_scope_with_workspace(state, removed_active || display_removed);
}

/// 关闭标签：至少保留一个；关闭当前标签后焦点落到同索引，越界回退末项。
pub(crate) fn close_tab(state: &mut AppState, workspace: usize, tab: usize) {
    let can_close = state
        .workspaces
        .get(workspace)
        .is_some_and(|ws| ws.tabs.len() > 1 && tab < ws.tabs.len());
    if !can_close {
        return;
    }
    let removed_panes = state.workspaces[workspace].tabs[tab].layout.pane_ids();
    let released = collect_released_panes(state, &removed_panes);
    let closing_sessions: Vec<(PaneId, String)> = removed_panes
        .iter()
        .filter_map(|&pane_id| {
            state.workspaces[workspace].tabs[tab]
                .pane(pane_id)
                .and_then(|pane| pane.lx.chat.session_id.clone())
                .map(|session_id| (pane_id, session_id))
        })
        .collect();
    let workspace_state = &mut state.workspaces[workspace];
    workspace_state.tabs.remove(tab);
    let last = workspace_state.tabs.len() - 1;
    if tab < workspace_state.active_tab {
        workspace_state.active_tab -= 1;
    } else if tab == workspace_state.active_tab {
        workspace_state.active_tab = workspace_state.active_tab.min(last);
    }
    for (pane_id, session_id) in closing_sessions {
        state
            .effects
            .push(crate::app::effects::Effect::CancelExternalAgents {
                pane: Some(pane_id),
                session_id,
                agent_id: None,
            });
    }
    for &pane_id in &removed_panes {
        clear_pane_interaction_state(state, pane_id);
    }
    if !released.is_empty() {
        state
            .effects
            .push(crate::app::effects::Effect::ReleasePanes(released));
    }
    if workspace == state.active_workspace {
        state.agent_hover = None;
        state.agent_scroll_drag = None;
    }
    mark_workspace_layout_dirty(state, workspace);
    super::agent_title::clear_pending_agent_title_sync_if_unbound(state, workspace);
    clear_selection(state);
}

/// 关闭窗格：至少保留一个；被关闭窗格是焦点时，焦点落到提升兄弟子树的首个窗格。
pub(crate) fn close_pane(state: &mut AppState, workspace: usize, tab: usize, pane: PaneId) {
    let released = collect_released_panes(state, &[pane]);
    let closing_session = {
        let Some(tab_state) = state
            .workspaces
            .get_mut(workspace)
            .and_then(|workspace| workspace.tabs.get_mut(tab))
        else {
            return;
        };
        let session_id = tab_state
            .pane(pane)
            .and_then(|target| target.lx.chat.session_id.clone());
        if !tab_state.remove_pane(pane) {
            return;
        }
        session_id
    };
    if let Some(session_id) = closing_session {
        state
            .effects
            .push(crate::app::effects::Effect::CancelExternalAgents {
                pane: Some(pane),
                session_id,
                agent_id: None,
            });
    }
    if !released.is_empty() {
        state
            .effects
            .push(crate::app::effects::Effect::ReleasePanes(released));
    }
    if workspace == state.active_workspace {
        state.agent_hover = None;
        state.agent_scroll_drag = None;
    }
    clear_pane_interaction_state(state, pane);
    mark_workspace_layout_dirty(state, workspace);
    super::agent_title::clear_pending_agent_title_sync_if_unbound(state, workspace);
}
