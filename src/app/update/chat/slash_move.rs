//! `/move`（别名 `/mv`）会话跨工作区迁移的状态编排：
//! - 命令/输入入口守卫（加载中、无会话、流式/压缩/Daemon 忙碌拦截）；
//! - 双 Tab 二级面板控制（Tab 切换、过滤、选中派发迁移准备）；
//! - 信任浮层挂起/恢复与迁移成功后的纯状态同步；
//! - 外层 `lx-tui` 接收 `OSC 777;lx-open-workspace` 后的后台静默开区。

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::lx::slash::SlashCommand;
use crate::app::state::{
    AppState, InputHintLevel, MoveCandidate, MovePanel, MoveTab, PaneView, PendingSessionMove,
    SlashPanel, Workspace, WorkspaceGit, home_dir, unique_workspace_name, workspace_label,
};
use crate::app::toast::{Toast, ToastKind};
use crate::app::trust::TrustTrigger;
use crate::chat::tools::cwd::abbreviate_home;
use crate::db::chat::CwdSwitchRecord;
use crate::tiling::PaneId;
use crate::ui::text;

use super::session::show_lx_hint;
use super::slash::is_cd_session_busy;

/// 解析触发 `/move` 二级面板的带空格输入（`/move <query>` 或 `/mv <query>`）。
fn parse_move_panel_query(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let line = trimmed.strip_prefix('/')?;
    for keyword in std::iter::once(SlashCommand::Move.name())
        .chain(SlashCommand::Move.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && rest.starts_with(char::is_whitespace)
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 解析直接回车提交的 `/move` / `/mv` 命令（含裸命令与带过滤词）。
fn parse_move_submit_command(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let line = trimmed.strip_prefix('/')?;
    for keyword in std::iter::once(SlashCommand::Move.name())
        .chain(SlashCommand::Move.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 判定目标窗格会话是否正处于禁止迁移的忙碌状态（本地流式、压缩或 Daemon 后台执行）。
pub(super) fn is_move_session_busy(state: &AppState, pane: PaneId) -> bool {
    if is_cd_session_busy(state, pane) {
        return true;
    }
    state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.session_id.as_deref())
        .is_some_and(|sid| state.daemon.active_sessions.contains_key(sid))
}

fn check_move_preconditions(state: &mut AppState, pane: PaneId) -> Option<String> {
    let target = state.pane_anywhere(pane)?;
    if target.view != PaneView::Lx || target.lx.shell_mode() || !target.lx.entry.uses_local_chat() {
        return None;
    }
    if super::session::block_if_session_loading(state, pane, true) {
        return None;
    }
    let session_id = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.chat.session_id.clone());
    let Some(session_id) = session_id else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::move_ws::LX_MOVE_NO_SESSION,
        );
        return None;
    };
    if is_move_session_busy(state, pane) {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::move_ws::LX_MOVE_BUSY,
        );
        return None;
    }
    Some(session_id)
}

/// 选中 `/move` 命令后打开双 Tab 面板并异步加载候选。
pub fn open_move_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || target.lx.shell_mode() || !target.lx.entry.uses_local_chat() {
        return false;
    }
    if check_move_preconditions(state, pane).is_none() {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return true;
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear();
        target.lx.slash = Some(SlashPanel::Move(Box::new(MovePanel::loading(false))));
    }
    state.effects.push(Effect::LoadMoveCandidates { pane });
    true
}

/// 输入框编辑后同步 `/move` 二级面板状态与过滤词。
pub(super) fn sync_move_panel_after_edit(state: &mut AppState, pane: PaneId) -> bool {
    let info = state.pane_anywhere(pane).map(|target| {
        (
            matches!(target.lx.slash, Some(SlashPanel::Move(_))),
            matches!(target.lx.slash, None | Some(SlashPanel::Commands { .. })),
            target.lx.input.clone(),
            target.view == PaneView::Lx
                && !target.lx.shell_mode()
                && target.lx.entry.uses_local_chat(),
        )
    });
    let Some((is_move_open, can_auto_open, input, is_local_lx)) = info else {
        return false;
    };
    if !is_local_lx {
        return false;
    }
    let parsed_arg = parse_move_panel_query(&input).map(str::to_string);
    if is_move_open {
        let opened_with_prefix =
            state
                .pane_anywhere(pane)
                .is_some_and(|target| match &target.lx.slash {
                    Some(SlashPanel::Move(panel)) => panel.opened_with_prefix,
                    _ => false,
                });
        if opened_with_prefix {
            if let Some(arg) = parsed_arg {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(SlashPanel::Move(panel)) = target.lx.slash.as_mut()
                {
                    panel.set_query(&arg);
                }
                return true;
            }
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            return false;
        }
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::Move(panel)) = target.lx.slash.as_mut()
        {
            panel.set_query(&input);
        }
        return true;
    }
    if can_auto_open && let Some(arg) = parsed_arg {
        if check_move_preconditions(state, pane).is_none() {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
                target.lx.clear();
            }
            return true;
        }
        let mut panel = MovePanel::loading(true);
        panel.set_query(&arg);
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = Some(SlashPanel::Move(Box::new(panel)));
        }
        state.effects.push(Effect::LoadMoveCandidates { pane });
        return true;
    }
    false
}

/// 键盘 `←`/`→` 切换 `/move` 面板 Tab。
pub fn switch_move_tab(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    state.pane_mut_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.slash, Some(SlashPanel::Move(_)))
            && match target.lx.slash.as_mut() {
                Some(SlashPanel::Move(panel)) => panel.switch_tab(delta),
                _ => false,
            }
    })
}

/// 鼠标点击 `/move` 面板顶部 Tab 切换至指定 Tab。
pub fn select_move_tab(state: &mut AppState, pane: PaneId, tab_index: usize) -> bool {
    let Some(tab) = MoveTab::from_index(tab_index) else {
        return false;
    };
    state
        .pane_mut_anywhere(pane)
        .is_some_and(|target| match target.lx.slash.as_mut() {
            Some(SlashPanel::Move(panel)) => panel.set_tab(tab),
            _ => false,
        })
}

/// 后台 `/move` 候选加载完成回投。
pub fn apply_move_candidates(
    state: &mut AppState,
    pane: PaneId,
    switched: Vec<MoveCandidate>,
    workspaces: Vec<MoveCandidate>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::Move(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    panel.set_candidates(switched, workspaces);
    true
}

/// 确认 `/move` 面板当前高亮候选项（回车 / Tab / 鼠标左键）。
pub(super) fn apply_move_panel_enter(state: &mut AppState, pane: PaneId, _from_tab: bool) -> bool {
    let selected = state
        .pane_anywhere(pane)
        .and_then(|target| match &target.lx.slash {
            Some(SlashPanel::Move(panel)) => Some((panel.loading, panel.active_entry().cloned())),
            _ => None,
        });
    let Some((loading, candidate)) = selected else {
        return false;
    };
    if loading {
        return true;
    }
    let Some(candidate) = candidate else {
        return true;
    };
    let Some(session_id) = check_move_preconditions(state, pane) else {
        return true;
    };
    if candidate.is_current {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.clear();
        }
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::move_ws::LX_MOVE_ALREADY_THERE,
        );
        return true;
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.clear();
    }
    state.effects.push(Effect::PrepareMoveSessionWorkspace {
        pane,
        session_id,
        target_path: candidate.target_path,
        repo_key: candidate.repo_key,
    });
    true
}

/// `try_send` 拦截直接按回车提交的 `/move` / `/mv` 命令，避免作为普通聊天消息发送。
pub(super) fn try_submit_move_command(state: &mut AppState, pane: PaneId) -> bool {
    let Some(input) = state.pane_anywhere(pane).and_then(|target| {
        if target.view != PaneView::Lx
            || target.lx.shell_mode()
            || !target.lx.entry.uses_local_chat()
        {
            return None;
        }
        Some(target.lx.input.clone())
    }) else {
        return false;
    };
    let Some(query) = parse_move_submit_command(&input).map(str::to_string) else {
        return false;
    };
    if check_move_preconditions(state, pane).is_none() {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.clear();
        }
        return true;
    }
    let mut panel = MovePanel::loading(false);
    if !query.is_empty() {
        panel.set_query(&query);
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if query.is_empty() {
            target.lx.clear();
        } else {
            target.lx.replace_input(&query);
        }
        target.lx.slash = Some(SlashPanel::Move(Box::new(panel)));
    }
    state.effects.push(Effect::LoadMoveCandidates { pane });
    true
}

/// 准备阶段检测到目标工作区尚未信任：挂起请求并打开 `Overlay::TrustWorkspace`。
pub fn begin_move_session_trust_prompt(
    state: &mut AppState,
    pane: PaneId,
    session_id: String,
    target_path: PathBuf,
    repo_key: PathBuf,
) {
    state.pending_session_move = Some(PendingSessionMove {
        pane,
        session_id: session_id.clone(),
        target_path: target_path.clone(),
        repo_key: repo_key.clone(),
    });
    crate::app::update::open_trust_dialog(
        state,
        repo_key.clone(),
        TrustTrigger::MoveSessionWorkspace {
            pane,
            session_id,
            target_path,
            repo_key,
        },
    );
}

/// 数据库迁移提交成功后同步内存工作区、窗格切换历史、Daemon 状态、OSC 挂起项与窗格 Toast。
#[allow(clippy::too_many_arguments)]
pub fn apply_session_moved(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    new_workspace: &Path,
    new_cwd: &Path,
    resolved_git: Option<WorkspaceGit>,
    switches: &[CwdSwitchRecord],
    open_workspace_osc: Option<PathBuf>,
) -> bool {
    let is_standalone = state.standalone_lx;
    if is_standalone && let Some(ws) = state.workspaces.first_mut() {
        ws.cwd = Some(if resolved_git.is_some() {
            new_cwd.to_path_buf()
        } else {
            new_workspace.to_path_buf()
        });
        ws.name = workspace_label(new_workspace, home_dir().as_deref());
        ws.git = resolved_git;
    }
    let matching_panes: Vec<PaneId> = state
        .all_pane_ids()
        .into_iter()
        .filter(|&id| {
            state
                .pane_anywhere(id)
                .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id))
        })
        .collect();
    for target_pane in matching_panes {
        if let Some(target) = state.pane_mut_anywhere(target_pane) {
            if is_standalone {
                target.cwd = Some(new_cwd.to_path_buf());
                target.lx.session_workspace_override = None;
            } else {
                target.lx.session_workspace_override = Some(new_workspace.to_path_buf());
            }
            target.lx.cwd_switch.cd_project_cwd = Some(new_cwd.to_path_buf());
            target.lx.cwd_switch.cd_discovery_cache = None;
            target.lx.cwd_switch.bump_cd_panel_generation();
        }
    }
    let changed = super::cwd_switch::apply_session_cwd_switched(
        state,
        pane,
        Some(session_id),
        new_cwd,
        Some(switches),
        true,
        true,
    );
    if let Some(summary) = state.daemon.active_sessions.get_mut(session_id) {
        summary.workspace = new_workspace.to_string_lossy().into_owned();
    }
    if let Some(osc_path) = open_workspace_osc {
        state.pending_open_workspace_osc = Some(osc_path);
    }
    let toast = Toast::new(
        ToastKind::Default,
        text::move_ws::move_succeeded_toast(&abbreviate_home(new_cwd)),
        Some(pane),
        Instant::now(),
    );
    crate::app::update::show_lx_toast(state, pane, toast);
    super::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    changed
}

/// 外层 `lx-tui` 收到 `OSC 777;lx-open-workspace;<path>` 后在后台静默打开工作区：
/// - 若左侧已打开同路径工作区则静默 no-op；
/// - 否则在后台列表追加（linked worktree 同步补开主仓库），保持当前激活工作区与焦点不变。
pub fn open_workspace_in_background(
    state: &mut AppState,
    path: PathBuf,
    resolved_git: Option<WorkspaceGit>,
) -> bool {
    if state.standalone_lx || !path.is_dir() {
        return false;
    }
    let canon = std::fs::canonicalize(&path).unwrap_or(path);
    let already_open = state.workspaces.iter().any(|ws| {
        ws.cwd
            .as_deref()
            .is_some_and(|cwd| crate::app::update::worktree::same_checkout_path(cwd, &canon))
            || ws.git.as_ref().is_some_and(|git| {
                crate::app::update::worktree::same_checkout_path(&git.checkout_path, &canon)
            })
    });
    if already_open {
        return false;
    }
    state
        .workspace_history
        .hidden_worktrees
        .retain(|hidden| !crate::app::update::worktree::same_checkout_path(hidden, &canon));
    let default_base = workspace_label(&canon, home_dir().as_deref());
    let saved_manual = state
        .workspace_history
        .entries
        .iter()
        .find(|entry| {
            crate::app::update::worktree::same_checkout_path(&entry.path, &canon)
                && entry.name_is_manual
                && !entry.name.trim().is_empty()
        })
        .map(|entry| entry.name.clone());
    let is_manual = saved_manual.is_some();
    let effective_base = saved_manual.as_deref().unwrap_or(&default_base);
    let name = unique_workspace_name(effective_base, |candidate| {
        state
            .workspaces
            .iter()
            .any(|workspace| workspace.name == candidate)
    });
    let mut workspace = Workspace::single_terminal(name.clone(), Some(canon.clone()));
    workspace.name_is_manual = is_manual;
    workspace.pty_active = false;
    workspace.git = resolved_git.clone();
    let is_linked = resolved_git.as_ref().is_some_and(|g| g.is_linked);
    let insert_at = if is_linked {
        let repo_root = resolved_git
            .as_ref()
            .map(|g| g.repo_root.clone())
            .unwrap_or_else(|| canon.clone());
        state
            .group_parent_index(&repo_root)
            .and_then(|parent| state.workspace_block(parent).last().map(|last| last + 1))
            .or_else(|| {
                state
                    .workspaces
                    .iter()
                    .rposition(|ws| {
                        ws.git
                            .as_ref()
                            .is_some_and(|git| git.repo_root == repo_root && git.is_linked)
                    })
                    .map(|pos| pos + 1)
            })
            .unwrap_or(state.workspaces.len())
    } else {
        state.workspaces.len()
    };
    state.workspaces.insert(insert_at, workspace);
    if state.active_workspace >= insert_at {
        state.active_workspace += 1;
    }
    crate::app::update::workspace::remap_workspace_indices(state, |idx| {
        Some(if idx >= insert_at { idx + 1 } else { idx })
    });
    state.effects.push(Effect::RecordWorkspace {
        path: canon.clone(),
        name: default_base,
    });
    state
        .effects
        .push(Effect::RestoreWorkspaceLayout { path: canon });
    if is_linked {
        crate::app::update::worktree::ensure_main_workspace(state, insert_at);
    }
    crate::app::update::workspace_history::sync_active_order_to_history(state);
    true
}
