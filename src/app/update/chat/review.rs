//! `/review` 命令状态更新：打开 4 项预设面板、处理二级分支/提交选择、解析内联参数并派发 `Effect::LaunchReview`。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::lx::slash::{SlashCommand, SlashPanel, parse_review_command};
use crate::app::state::lx::slash_review::{
    ReviewPanel, ReviewPanelStage, ReviewPreset, ReviewTarget,
};
use crate::app::state::{AppState, PaneView};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text::chat as text;

const MAX_REVIEW_BRANCHES: usize = 20;
const MAX_REVIEW_COMMITS: usize = 20;

/// 打开 `/review` 交互目标选择面板（仅本地 Native / Hybrid 会话）。
pub fn open_review_panel(state: &mut AppState, pane: PaneId) -> bool {
    let cwd = state
        .pane_anywhere(pane)
        .filter(|target| {
            target.view == PaneView::Lx
                && matches!(
                    target.lx.entry,
                    crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
                )
        })
        .and_then(|target| {
            target
                .cwd
                .clone()
                .or_else(|| state.workspace_cwd_for_pane(pane))
        });
    let Some(cwd) = cwd else {
        return false;
    };

    let default_base = crate::git::review::detect_default_base_branch(&cwd);
    let branches = crate::git::review::list_local_branches(&cwd, MAX_REVIEW_BRANCHES);
    let commits = crate::git::review::list_recent_commits(&cwd, MAX_REVIEW_COMMITS);

    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.clear_for_command();
    target.lx.slash = Some(SlashPanel::Review(Box::new(ReviewPanel::new(
        default_base,
        branches,
        commits,
    ))));
    true
}

/// 尝试将当前输入框草稿作为 `/review [instructions]` 提交。
///
/// 返回 `true` 表示已拦截处理（裸 `/review` 打开面板，带参直接发起后台评审），调用方不再作为普通消息发送。
pub fn try_submit_review_command(state: &mut AppState, pane: PaneId) -> bool {
    let Some(input) = state.pane_anywhere(pane).and_then(|target| {
        if target.view != PaneView::Lx
            || target.lx.shell_mode()
            || !matches!(
                target.lx.entry,
                crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
            )
        {
            return None;
        }
        Some(target.lx.input.clone())
    }) else {
        return false;
    };
    let Some(args) = parse_review_command(&input) else {
        return false;
    };
    if args.is_empty() {
        open_review_panel(state, pane);
        return true;
    }
    let instructions = args.to_string();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear_for_command();
    }
    dispatch_review(state, pane, ReviewTarget::Custom(instructions));
    true
}

/// 在 `/review` 面板中按回车或点击确认当前项。
pub fn apply_review_panel_enter(state: &mut AppState, pane: PaneId) -> bool {
    enum StepAction {
        Launch(ReviewTarget),
        EchoCustomPrefix,
        EnterBranches,
        EnterCommits,
        None,
    }

    let action = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(SlashPanel::Review(panel)) = target.lx.slash.as_ref() else {
            return false;
        };
        match &panel.stage {
            ReviewPanelStage::Presets => match panel.active_preset() {
                Some(ReviewPreset::Uncommitted) => StepAction::Launch(ReviewTarget::Uncommitted),
                Some(ReviewPreset::BaseBranch) => StepAction::EnterBranches,
                Some(ReviewPreset::Commit) => StepAction::EnterCommits,
                Some(ReviewPreset::Custom) => StepAction::EchoCustomPrefix,
                None => StepAction::None,
            },
            ReviewPanelStage::PickBaseBranch { branches } => branches
                .get(panel.window.active)
                .cloned()
                .map_or(StepAction::None, |branch| {
                    StepAction::Launch(ReviewTarget::BaseBranch(branch))
                }),
            ReviewPanelStage::PickCommit { commits } => commits
                .get(panel.window.active)
                .map(|(sha, _)| sha.clone())
                .map_or(StepAction::None, |sha| {
                    StepAction::Launch(ReviewTarget::Commit(sha))
                }),
        }
    };

    match action {
        StepAction::Launch(review_target) => {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            dispatch_review(state, pane, review_target);
            true
        }
        StepAction::EchoCustomPrefix => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(prefix) = SlashCommand::Review.echo_prefix()
            {
                target.lx.replace_input(prefix);
                target.lx.slash = None;
                return true;
            }
            false
        }
        StepAction::EnterBranches => {
            let entered = state
                .pane_mut_anywhere(pane)
                .and_then(|target| match target.lx.slash.as_mut() {
                    Some(SlashPanel::Review(panel)) => Some(panel.enter_base_branch_picker()),
                    _ => None,
                })
                .unwrap_or(false);
            if !entered {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        text::LX_REVIEW_NO_BRANCHES_TOAST,
                        Some(pane),
                        Instant::now(),
                    ),
                );
            }
            true
        }
        StepAction::EnterCommits => {
            let entered = state
                .pane_mut_anywhere(pane)
                .and_then(|target| match target.lx.slash.as_mut() {
                    Some(SlashPanel::Review(panel)) => Some(panel.enter_commit_picker()),
                    _ => None,
                })
                .unwrap_or(false);
            if !entered {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        text::LX_REVIEW_NO_COMMITS_TOAST,
                        Some(pane),
                        Instant::now(),
                    ),
                );
            }
            true
        }
        StepAction::None => false,
    }
}

/// 推入 `Effect::LaunchReview` 并提示后台评审已启动。
fn dispatch_review(state: &mut AppState, pane: PaneId, target: ReviewTarget) {
    state.effects.push(Effect::LaunchReview { pane, target });
}
