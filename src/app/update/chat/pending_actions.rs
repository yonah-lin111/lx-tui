//! 流式期间统一有序待生效动作队列（`PendingTurnAction`）的入队、原位合并、
//! `Esc` LIFO 撤销与轮末 FIFO 串行执行。
//!
//! 队列独立于 `pending_steers`（`Steering`），统一覆盖：
//! - `Model`（`/model` 与 `Ctrl+T`）
//! - `Permission`（`/permission` / `/sandbox`）
//! - `Usage`（`/usage` / `/cost` / `/stats`）
//! - `Shell`（`!cmd`，`Enter` 或 `Tab`）

use std::path::PathBuf;
use std::time::Instant;

use crate::app::state::{AppState, ModelsSnapshot, PendingModelSwitch, PendingTurnAction};
use crate::app::toast::{Toast, ToastKind};
use crate::config::ai::ModelSelection;
use crate::config::sandbox::SandboxMode;
use crate::tiling::PaneId;
use crate::ui::text;

/// 弹出窗格内默认风格轻量 Toast。
fn show_pane_toast(state: &mut AppState, pane: PaneId, message: impl Into<String>) {
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(ToastKind::Default, message, Some(pane), Instant::now()),
    );
}

/// 查找与 `pane` 绑定同一 `session_id` 且当前正在运行主会话 compact 的拥有窗格。
pub(crate) fn compact_owner_pane(state: &AppState, pane: PaneId) -> Option<PaneId> {
    let target = state.pane_anywhere(pane)?;
    if target.lx.compact.is_running() {
        return Some(pane);
    }
    let sid = target.lx.chat.session_id.as_deref()?;
    state.all_lx_pane_ids().into_iter().find(|&other| {
        state.pane_anywhere(other).is_some_and(|p| {
            p.lx.chat.session_id.as_deref() == Some(sid) && p.lx.compact.is_running()
        })
    })
}

/// 判断当前窗格是否处于主会话本地流式忙碌期或主会话 compact 运行期（`Model` / `Permission` / `Usage`）。
///
/// 首轮 `Committing` 阶段虽尚未回填消息，但 `BeginChatTurn` 已冻结模型与权限，
/// 仍必须延迟入队以免前后端状态分裂；主会话 `/compact` 期间同样延迟入队，防止切换卡抢跑检查点。
pub(crate) fn should_defer_session_action(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        if target.lx.web_only || !target.lx.entry.uses_local_chat() {
            return false;
        }
        if compact_owner_pane(state, pane).is_some() {
            return true;
        }
        target
            .lx
            .chat
            .request
            .is_busy_for_session(target.lx.chat.session_id.as_deref())
            && (!target.lx.chat.messages.is_empty()
                || matches!(
                    target.lx.chat.request,
                    crate::app::state::RequestState::Committing { .. }
                ))
    })
}

/// 判断当前窗格是否应把 `!cmd` 纳入待生效队列（本地会话且主请求忙碌或正在主会话 compact）。
pub(crate) fn should_defer_shell_action(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        !target.lx.web_only
            && target.lx.entry.uses_local_chat()
            && (target.lx.chat.request.is_busy() || compact_owner_pane(state, pane).is_some())
    })
}

/// 流式期间入队或原位更新模型切换；切回本轮冻结原模型时移除已有项并弹回退 Toast。
pub(crate) fn queue_model(
    state: &mut AppState,
    pane: PaneId,
    models: &ModelsSnapshot,
    normalized: &ModelSelection,
) {
    let mut toast_message: Option<String> = None;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let active = target.lx.chat.effective_selection(models).or_else(|| {
            target
                .lx
                .chat
                .selection
                .as_ref()
                .map(|sel| models.normalize_selection(sel.clone()))
        });
        target.lx.slash = None;
        if Some(normalized) == active.as_ref() {
            if let Some(pos) = target
                .lx
                .pending_actions
                .iter()
                .position(|action| matches!(action, PendingTurnAction::Model(_)))
            {
                target.lx.pending_actions.remove(pos);
                toast_message = Some(text::LX_MODEL_SWITCH_REVERTED.to_string());
            }
        } else {
            let to_label = super::slash_model::format_selection_label(models, normalized);
            if let Some(PendingTurnAction::Model(existing)) = target
                .lx
                .pending_actions
                .iter_mut()
                .find(|action| matches!(action, PendingTurnAction::Model(_)))
            {
                // 原位更新目标模型，保留最初冻结的 `from_*` 与排队位置。
                existing.to_selection = normalized.clone();
                existing.to_label = to_label.clone();
            } else {
                let from_label = active
                    .as_ref()
                    .map(|sel| super::slash_model::format_selection_label(models, sel));
                target
                    .lx
                    .pending_actions
                    .push(PendingTurnAction::Model(PendingModelSwitch {
                        from_selection: active,
                        from_label,
                        to_selection: normalized.clone(),
                        to_label: to_label.clone(),
                    }));
            }
            toast_message = Some(text::lx_model_switch_queued(&to_label));
        }
    }
    if let Some(message) = toast_message {
        show_pane_toast(state, pane, message);
    }
}

/// 流式期间入队或原位更新权限切换；切回本轮原权限时移除已有项并弹回退 Toast。
///
/// 若队列中原先无 `Permission` 且用户重选当前权限以关闭纯内存 `sandbox_allow_all`，
/// 则返回 `false` 交由 `commit_permission_selection_now` 照旧关闭 `allow_all`。
pub(crate) fn queue_permission(state: &mut AppState, pane: PaneId, mode: SandboxMode) -> bool {
    let global_mode = state.sandbox.mode;
    let Some((active, has_pending, allow_all)) = state.pane_anywhere(pane).map(|target| {
        (
            target.lx.sandbox_mode.unwrap_or(global_mode),
            target
                .lx
                .pending_actions
                .iter()
                .any(|action| matches!(action, PendingTurnAction::Permission { .. })),
            target.lx.sandbox_allow_all,
        )
    }) else {
        return false;
    };
    if mode == active && !has_pending && allow_all {
        return false;
    }
    let mut toast_message: Option<String> = None;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        if mode == active {
            if let Some(pos) = target
                .lx
                .pending_actions
                .iter()
                .position(|action| matches!(action, PendingTurnAction::Permission { .. }))
            {
                target.lx.pending_actions.remove(pos);
                toast_message = Some(text::LX_PERMISSION_SWITCH_REVERTED.to_string());
            }
        } else {
            if let Some(PendingTurnAction::Permission { to_mode, .. }) = target
                .lx
                .pending_actions
                .iter_mut()
                .find(|action| matches!(action, PendingTurnAction::Permission { .. }))
            {
                // 原位更新目标权限，保留最初 `from_mode` 与排队位置。
                *to_mode = mode;
            } else {
                target
                    .lx
                    .pending_actions
                    .push(PendingTurnAction::Permission {
                        from_mode: active,
                        to_mode: mode,
                    });
            }
            toast_message = Some(text::lx_permission_switch_queued(mode.short_label()));
        }
    }
    if let Some(message) = toast_message {
        show_pane_toast(state, pane, message);
    }
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// 流式期间幂等入队 `/usage` 快照（已有则不重复追加，弹 `Usage already queued`）。
pub(crate) fn queue_usage(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = None;
    let already = target
        .lx
        .pending_actions
        .iter()
        .any(|action| matches!(action, PendingTurnAction::Usage));
    if already {
        show_pane_toast(state, pane, text::LX_USAGE_ALREADY_QUEUED);
        return true;
    }
    target.lx.pending_actions.push(PendingTurnAction::Usage);
    show_pane_toast(state, pane, text::LX_USAGE_QUEUED);
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// 流式期间入队 `!cmd`（不去重，支持连续排多条），入队后清空输入框并弹轻量 Toast。
pub(crate) fn queue_shell(
    state: &mut AppState,
    pane: PaneId,
    full_text: String,
    command: String,
    cwd: PathBuf,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.pending_actions.push(PendingTurnAction::Shell {
        full_text,
        command,
        cwd,
    });
    target.lx.clear();
    target.lx.end_history_browse();
    target.lx.chat.stop_armed_at = None;
    show_pane_toast(state, pane, text::LX_SHELL_QUEUED);
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// 单次 `Esc` LIFO 撤销最近一条待生效动作（位于 `steer::recall_last` 之后、双击停止待命之前）。
///
/// 撤回 `Shell` 时将原始 `full_text` 回显到输入框（风格对齐 `steer::recall_last`）；
/// 全部动作均弹对应窗格内 Toast 并刷新状态行与布局。
pub(crate) fn recall_last(state: &mut AppState, pane: PaneId) -> bool {
    let popped = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let Some(action) = target.lx.pending_actions.pop() else {
            return false;
        };
        target.lx.chat.stop_armed_at = None;
        if let PendingTurnAction::Shell { ref full_text, .. } = action {
            target.lx.end_history_browse();
            target.lx.import_full_text(full_text);
        }
        action
    };
    let toast = match popped {
        PendingTurnAction::Model(_) => text::LX_CANCELLED_MODEL_SWITCH,
        PendingTurnAction::Permission { .. } => text::LX_CANCELLED_PERMISSION_SWITCH,
        PendingTurnAction::Usage => text::LX_CANCELLED_QUEUED_USAGE,
        PendingTurnAction::Shell { .. } => text::LX_CANCELLED_QUEUED_SHELL,
    };
    show_pane_toast(state, pane, toast);
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// 轮末（或前一条 Shell 终态）按 FIFO 顺序依次执行待生效动作。
///
/// 遇到 `Shell` 时直接启动命令并立即 `break` 暂停推进，保留后续动作待该 Shell
/// 终态触发 `on_user_shell_terminal` 时自动续推，严格保真排队顺序。
pub(crate) fn flush_pending_actions(state: &mut AppState, pane: PaneId) -> bool {
    // 轮末若同批连续执行 `Model -> Usage`，先保留刚结束轮次的上下文快照，
    // 防止 `Model` 重置 `input_tokens` / 覆写 `context_limit` 导致紧随的 `Usage` 失真。
    let pre_switch_context = state.pane_anywhere(pane).map(|target| {
        (
            target.lx.chat.status.input_tokens,
            target.lx.chat.status.context_limit,
        )
    });
    let mut model_switched_in_batch = false;
    let mut executed = false;
    loop {
        let ready = state.pane_anywhere(pane).is_some_and(|target| {
            !target.lx.chat.request.is_busy()
                && !target.lx.chat.has_running_shell()
                && compact_owner_pane(state, pane).is_none()
                && !target.lx.pending_actions.is_empty()
        });
        if !ready {
            break;
        }
        let action = {
            let Some(target) = state.pane_mut_anywhere(pane) else {
                break;
            };
            target.lx.pending_actions.remove(0)
        };
        executed = true;
        match action {
            PendingTurnAction::Model(pending) => {
                if super::slash_model::commit_pending_model_switch(state, pane, pending) {
                    model_switched_in_batch = true;
                }
            }
            PendingTurnAction::Permission { to_mode, .. } => {
                super::permission_switch::commit_permission_selection_now(state, pane, to_mode);
            }
            PendingTurnAction::Usage => {
                let context_override = model_switched_in_batch
                    .then_some(pre_switch_context)
                    .flatten();
                super::usage::execute_usage_command_with_context(state, pane, context_override);
            }
            PendingTurnAction::Shell { command, cwd, .. } => {
                if super::user_shell::submit_command_directly(state, pane, command, cwd) {
                    // 命令已发起（pending_shells 非空）：暂停推进，等终态回执继续 FIFO。
                    break;
                }
            }
        }
    }
    if executed {
        super::refresh_lx_status(state, pane);
        crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    }
    executed
}
