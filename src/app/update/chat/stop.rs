//! 双击 Esc 停止待命/流停止入口与停止面板动作分派。

use std::time::{Duration, Instant};

use crate::app::effects::{Effect, UserShellStopScope};
use crate::app::state::{
    AppState, InputHintLevel, LxEntry, RequestState, SlashPanel, StopAction, StopAvailability,
    StopPanel,
};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text;

/// Esc 停止的待命窗口：窗口内再按一次才真正停止（与撤销待命统一为 3 秒）。
pub const STOP_ARM_WINDOW: Duration = Duration::from_secs(3);

/// 有可停止工作时按 `Esc`：按「`Steering` LIFO → `pending_actions` LIFO → 双击停止待命」
/// 顺序执行；当 `pending_steers` 与 `pending_actions` 均清空后再按 `Esc` 进入停止待命，
/// 窗口内再按一次**打开停止面板**（不立即执行停止）。
pub fn escape_stop(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.ask.is_none())
        && (super::steer::recall_last(state, pane)
            || super::pending_actions::recall_last(state, pane))
    {
        return true;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    // 正在等待未答快速撤回结算：消费重复 Esc，绝不重复取消或弹出停止面板。
    if target.lx.chat.pending_take_back.is_some() {
        return true;
    }
    let availability = StopAvailability::from_lx(&target.lx);
    if !availability.any() {
        return false;
    }
    // ask 面板整块接管按键且不渲染 slash 浮层：此时打开停止面板既看不见也操作不了，
    // 还会在 ask 结束后突然变成可执行的全局面板。保持 ask 自己的双击 Esc 直接取消整轮。
    let ask_pending = target.lx.ask.is_some();
    let now = Instant::now();
    let armed = target
        .lx
        .chat
        .stop_armed_at
        .is_some_and(|at| now.saturating_duration_since(at) <= STOP_ARM_WINDOW);
    if !armed {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        target.lx.chat.stop_armed_at = Some(now);
        target.lx.rewind.armed_at = None;
        super::session::show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_STOP_ARMED);
        return true;
    }
    let daemon_enabled = state.daemon.enabled;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.stop_armed_at = None;
    if ask_pending {
        return stop_stream(state, pane);
    }
    if try_arm_unanswered_take_back(state, pane, availability, daemon_enabled) {
        return true;
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
    }
    true
}

/// 若当前主轮满足「本窗格直接发送、无非空正文、无工具、无其他可停目标/交互」条件，
/// 登记一次性撤回意图并定向取消主轮（不开停止/撤销面板）；否则返回 `false` 回退原停止面板。
fn try_arm_unanswered_take_back(
    state: &mut AppState,
    pane: PaneId,
    availability: StopAvailability,
    daemon_enabled: bool,
) -> bool {
    let only_main = availability.main
        && availability.subagents == 0
        && availability.external_agents == 0
        && availability.shells == 0
        && availability.processes == 0;
    if !only_main {
        return false;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid)
        || target.lx.ask.is_some()
        || !target.lx.approvals.is_empty()
        || !target.lx.async_asks.is_empty()
        || target.lx.compact.is_running()
        || target.lx.web_report.is_some()
        || target.lx.recap.pending.is_some()
        || !target
            .lx
            .chat
            .is_current_direct_turn_unanswered(&target.lx.input)
    {
        return false;
    }
    let Some(candidate) = target.lx.chat.direct_turn_candidate.clone() else {
        return false;
    };
    let request = target.lx.chat.request.clone();
    let revision = target.lx.chat.revision;
    let is_daemon_streaming = daemon_enabled
        && matches!(&request, RequestState::Streaming { key, .. } if state.daemon.active_sessions.contains_key(&key.session));
    match request {
        RequestState::Streaming {
            key, assistant_id, ..
        } => {
            let aid = candidate
                .assistant_message_id
                .clone()
                .unwrap_or(assistant_id);
            let tb = crate::app::state::lx::chat::PendingTakeBack {
                local_generation: candidate.local_generation,
                session_id: Some(key.session.clone()),
                user_message_id: candidate.user_message_id.clone(),
                assistant_message_id: Some(aid.clone()),
                daemon_generation: candidate.daemon_generation.or(Some(key.generation)),
                expected_revision: Some(revision),
                frozen_draft: candidate.frozen_draft,
                frozen_spans: candidate.frozen_spans,
                cancel_acked: !is_daemon_streaming,
                settled_interrupted: false,
            };
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.chat.pending_take_back = Some(tb);
                t.lx.chat.main_stopped = true;
            }
            if is_daemon_streaming {
                state.effects.push(Effect::CancelDaemonTurnForTakeBack {
                    pane,
                    session_id: key.session,
                    expected_generation: candidate.daemon_generation.unwrap_or(key.generation),
                    expected_assistant_message_id: aid,
                });
            } else {
                state.effects.push(Effect::CancelChatStream { key });
            }
            true
        }
        RequestState::Committing { generation, .. } => {
            let tb = crate::app::state::lx::chat::PendingTakeBack {
                local_generation: candidate.local_generation,
                session_id: candidate.session_id.clone(),
                user_message_id: candidate.user_message_id.clone(),
                assistant_message_id: candidate.assistant_message_id.clone(),
                daemon_generation: candidate.daemon_generation,
                expected_revision: None,
                frozen_draft: candidate.frozen_draft,
                frozen_spans: candidate.frozen_spans,
                cancel_acked: true,
                settled_interrupted: false,
            };
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.chat.pending_take_back = Some(tb);
                t.lx.chat.main_stopped = true;
            }
            state
                .effects
                .push(Effect::CancelChatCommit { pane, generation });
            true
        }
        _ => false,
    }
}

/// 收到 Daemon 定向取消回执：接受时标记 `cancel_acked` 并尝试派发撤回；拒绝/不支持时清空意图不删历史。
pub fn on_daemon_take_back_cancel_ack(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    expected_generation: u64,
    accepted: bool,
) -> bool {
    let matches_pending = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.chat.pending_take_back.as_ref().is_some_and(|tb| {
            tb.session_id.as_deref() == Some(session_id)
                && (tb.daemon_generation == Some(expected_generation)
                    || tb.local_generation == expected_generation)
        })
    });
    if !matches_pending {
        return false;
    }
    if !accepted {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.chat.clear_take_back_tracking();
            t.lx.chat.main_stopped = false;
            let availability = StopAvailability::from_lx(&t.lx);
            if availability.any() && t.lx.ask.is_none() {
                t.lx.slash = Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
            }
        }
        return true;
    }
    if let Some(t) = state.pane_mut_anywhere(pane)
        && let Some(tb) = t.lx.chat.pending_take_back.as_mut()
    {
        tb.cancel_acked = true;
    }
    maybe_dispatch_take_back(state, pane)
}

/// 当取消确认与匹配的 `interrupted` 结算均已到达时，二次核对未答与无新草稿并派发受保护 DB 撤回。
pub(crate) fn maybe_dispatch_take_back(state: &mut AppState, pane: PaneId) -> bool {
    let ready = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.chat
            .pending_take_back
            .as_ref()
            .is_some_and(|tb| tb.cancel_acked && tb.settled_interrupted)
    });
    if !ready {
        return false;
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(tb) = target.lx.chat.pending_take_back.take() else {
        return false;
    };
    target.lx.chat.direct_turn_candidate = None;

    let (Some(session_id), Some(user_message_id), Some(assistant_message_id)) =
        (tb.session_id, tb.user_message_id, tb.assistant_message_id)
    else {
        target.lx.chat.main_stopped = false;
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(session_id.as_str()) {
        target.lx.chat.main_stopped = false;
        return false;
    }
    // 结算等待期间用户已输入新草稿：放弃自动撤回，绝不覆盖新输入。
    if !target.lx.input.trim().is_empty() && target.lx.input.trim() != tb.frozen_draft.trim() {
        target.lx.chat.main_stopped = false;
        return false;
    }
    let Some(assistant) = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.id == assistant_message_id && m.role == "assistant")
    else {
        // fail-closed：找不到目标助手消息时绝不跳过已答校验。
        target.lx.chat.main_stopped = false;
        return false;
    };
    let answered = assistant.text_parts().any(|p| !p.content.trim().is_empty())
        || assistant.tools().next().is_some();
    if answered {
        target.lx.chat.main_stopped = false;
        return false;
    }
    let expected_revision = tb.expected_revision.unwrap_or(target.lx.chat.revision);
    state.effects.push(Effect::TakeBackUnansweredTurn {
        pane,
        session_id,
        user_message_id,
        assistant_message_id,
        expected_revision,
        frozen_draft: tb.frozen_draft,
        frozen_spans: tb.frozen_spans,
    });
    true
}

/// 停止生成：Esc 双击确认后触发；流取消后走正常 Finishing 收尾。
pub fn stop_stream(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::Automation)
    {
        return super::openclaw::stop_openclaw_run(state, pane);
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.stop_armed_at = None;
    match target.lx.chat.request.clone() {
        RequestState::Streaming { key, .. } => {
            target.lx.chat.main_stopped = true;
            state.effects.push(Effect::CancelChatStream { key });
            true
        }
        RequestState::Committing { generation, .. } => {
            // 等 DB ack 后直接落 interrupted（不发 HTTP）：标记待取消。
            target.lx.chat.main_stopped = true;
            state
                .effects
                .push(Effect::CancelChatCommit { pane, generation });
            true
        }
        _ => false,
    }
}

/// 执行停止面板当前高亮动作；面板未打开或动作失效时只关闭面板。
pub fn apply_enter(state: &mut AppState, pane: PaneId) -> bool {
    let Some(panel) = state
        .pane_anywhere(pane)
        .and_then(|target| match target.lx.slash.as_ref() {
            Some(SlashPanel::Stop(panel)) => Some((**panel).clone()),
            _ => None,
        })
    else {
        return false;
    };

    // 面板可能停留数秒：执行前按当前状态重算可用性。
    let availability = state
        .pane_anywhere(pane)
        .map_or_else(StopAvailability::default, |target| {
            StopAvailability::from_lx(&target.lx)
        });
    let action = panel.active_action();

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
    }

    if !availability.enabled(action) {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::LX_NOTHING_TO_STOP,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    match action {
        StopAction::Cancel => {}
        StopAction::All => {
            // 先停主轮，避免继续派生；再停 subagent 与外部 ACP agent；最后停 shell/进程。
            if availability.main {
                stop_stream(state, pane);
            }
            // 没有可停 subagent 时不要入队：事件层会对空集合回 `Nothing to stop`，
            // 覆盖主轮/shell 已经成功的反馈。
            if availability.subagents > 0 {
                push_stop_all_subagents_by_user(state, pane);
            }
            if availability.external_agents > 0 {
                push_stop_external_agents(state, pane, None);
            }
            stop_shells(state, pane, UserShellStopScope::All);
        }
        StopAction::Main => {
            stop_stream(state, pane);
        }
        StopAction::Subagents => {
            push_stop_all_subagents_by_user(state, pane);
        }
        StopAction::ExternalAgents => {
            push_stop_external_agents(state, pane, None);
        }
        StopAction::Shells => {
            stop_shells(state, pane, UserShellStopScope::ShellsOnly);
        }
    }
    true
}

/// 入队“停止当前会话树全部 subagent”效应（真正的取消在事件层）。
fn push_stop_all_subagents_by_user(state: &mut AppState, pane: PaneId) {
    let Some(session_id) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.session_id.clone())
    else {
        return;
    };
    state.effects.push(Effect::StopSubagentsByUser {
        session_id,
        agent_id: None,
    });
}

/// 入队“停止当前会话外部 ACP agent”效应（真正的取消/进程组回收在事件层）。
fn push_stop_external_agents(state: &mut AppState, pane: PaneId, agent_id: Option<String>) {
    let Some(session_id) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.session_id.clone())
    else {
        return;
    };
    state.effects.push(Effect::StopExternalAgents {
        pane,
        session_id,
        agent_id,
    });
}

/// 停止用户 shell（按范围）与受管后台进程。
fn stop_shells(state: &mut AppState, pane: PaneId, scope: UserShellStopScope) {
    let processes = state
        .pane_anywhere(pane)
        .map_or(0, |target| target.lx.background_tasks);
    super::user_shell::cancel_user_shells_with_scope(state, pane, scope);
    if processes > 0 {
        state.effects.push(Effect::StopAllSessionProcesses { pane });
    } else if scope == UserShellStopScope::ShellsOnly {
        let has_shells = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.has_running_shell());
        if !has_shells {
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    text::LX_NOTHING_TO_STOP,
                    Some(pane),
                    Instant::now(),
                ),
            );
        }
    }
}
