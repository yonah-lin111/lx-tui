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
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.stop_armed_at = None;
    if ask_pending {
        return stop_stream(state, pane);
    }
    target.lx.slash = Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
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
