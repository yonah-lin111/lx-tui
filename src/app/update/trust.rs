//! 信任行为：应用内触发（新建工作区、打开 worktree、终端同步）的浮层、决策与续作/回退。
//!
//! 启动进入的信任门在系统控制台完成（进入 TUI 前，见 `event::startup_trust`），
//! 不经过本模块的浮层。

use std::path::PathBuf;
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::{AppState, home_dir, workspace_label};
use crate::app::toast::{Toast, ToastKind};
use crate::app::trust::{TrustResolution, TrustTrigger, TrustWorkspace};
use crate::ui::text;

/// 打开信任浮层；`path` 为信任目标（git 工作区为其仓库主 checkout）。
pub fn open_trust_dialog(state: &mut AppState, path: PathBuf, trigger: TrustTrigger) {
    state.overlay = Some(Overlay::TrustWorkspace(TrustWorkspace { path, trigger }));
}

/// 信任通过：执行触发场景的续作（新建工作区、打开 worktree 或直接同步工作区路径）。
pub fn resume_trust(state: &mut AppState, trigger: TrustTrigger) {
    match trigger {
        TrustTrigger::CreateWorkspace { cwd } => {
            if super::workspace_history_mode(state) {
                super::record_workspace_in_history_list(state, cwd);
            } else {
                super::create_workspace_with_cwd(state, Some(cwd));
            }
        }
        TrustTrigger::SyncWorkspaceCwd { workspace, pane } => {
            super::sync_workspace_cwd(state, workspace, pane);
        }
        TrustTrigger::OpenWorktree {
            path,
            branch,
            is_linked,
            repo_root,
            main_branch,
            after,
        } => {
            super::worktree::open_worktree_checkout_with_action(
                state,
                path,
                branch,
                is_linked,
                repo_root,
                main_branch,
                after,
            );
        }
        TrustTrigger::OpenWorkspaceHistory { path, name } => {
            super::workspace_history::open_workspace_history_trusted(state, path, name);
        }
        TrustTrigger::MoveSessionWorkspace {
            pane,
            session_id,
            target_path,
            repo_key,
        } => {
            state.pending_session_move = None;
            state.effects.push(Effect::CommitMoveSessionWorkspace {
                pane,
                session_id,
                target_path,
                repo_key,
            });
        }
    }
}

/// 登记仓库根解析请求：显式路径未信任时由事件层后台解析所属仓库主 checkout 后回投。
pub fn request_trust_root(state: &mut AppState, path: PathBuf, trigger: TrustTrigger) {
    state
        .trust_resolutions
        .push(TrustResolution { path, trigger });
}

/// 取走待解析的仓库根请求列表；事件层后台解析后回投 `TrustRootResolved`。
pub fn take_trust_resolutions(state: &mut AppState) -> Vec<TrustResolution> {
    std::mem::take(&mut state.trust_resolutions)
}

/// 信任浮层决策：授予则记录信任并续作；拒绝则取消操作并提示。
pub fn apply_trust_decision(state: &mut AppState, granted: bool) {
    let Some(Overlay::TrustWorkspace(trust)) = state.overlay.take() else {
        return;
    };
    if granted {
        let name = workspace_label(&trust.path, home_dir().as_deref());
        state.effects.push(Effect::GrantTrust {
            path: trust.path.clone(),
            name,
        });
        resume_trust(state, trust.trigger);
        return;
    }
    match trust.trigger {
        TrustTrigger::SyncWorkspaceCwd { pane, .. } => {
            toast_cancelled(state, Some(pane), text::TOAST_SYNC_CANCELLED);
        }
        TrustTrigger::OpenWorkspaceHistory { .. } => {
            toast_cancelled(state, None, text::TOAST_OPEN_CANCELLED);
        }
        TrustTrigger::CreateWorkspace { .. } | TrustTrigger::OpenWorktree { .. } => {
            toast_cancelled(state, None, text::TOAST_CREATE_CANCELLED);
        }
        TrustTrigger::MoveSessionWorkspace { pane, .. } => {
            state.pending_session_move = None;
            let toast = Toast::new(
                ToastKind::Warning,
                text::move_ws::LX_MOVE_CANCELLED,
                Some(pane),
                Instant::now(),
            )
            .with_title(text::TOAST_WORKSPACE_TITLE);
            super::show_toast_at(state, Some(pane), toast);
        }
    }
}

/// 取消操作的工作区告警 toast：弹窗已关闭，按打开弹窗的源容器锚定（侧栏来源维持全局 `None`）。
fn toast_cancelled(state: &mut AppState, anchor: Option<crate::tiling::PaneId>, message: &str) {
    let toast = Toast::new(ToastKind::Danger, message, anchor, Instant::now())
        .with_title(text::TOAST_WORKSPACE_TITLE);
    super::show_toast_at(state, anchor, toast);
}

#[cfg(test)]
mod tests;
