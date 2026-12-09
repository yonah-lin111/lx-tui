//! `Ctrl+B` 手动将前台运行中的 Shell 命令（Agent `exec_command` 或用户 `!cmd`）移至后台。
//!
//! - 不杀进程；
//! - Agent `exec_command` 通过 `Effect::BackgroundRunningShell` 交事件层唤醒 `wait_foreground`，
//!   并在进程退出后自动经 `<background-result kind="shell">` 汇报；
//! - 用户 `!cmd` 直接标记 `backgrounded = true`，立刻解除 `chat.queue` 与 `parent_idle` 阻塞，
//!   并在有排队提交时立即出队；结束后写历史但不自动触发模型回复。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;

/// 响应 `Ctrl+B`：将聚焦 lx 窗格中前台运行中的 `exec_command` 与 `!cmd` 移至后台。
///
/// 返回是否触发了任何状态变化。
pub fn background_running_shell(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let has_agent_exec = target.lx.chat.has_running_exec_command();
    let user_moved = target.lx.chat.background_foreground_user_shells();
    if !has_agent_exec && user_moved == 0 {
        return false;
    }
    if has_agent_exec {
        state.effects.push(Effect::BackgroundRunningShell { pane });
    }
    let message = match (has_agent_exec, user_moved > 0) {
        (true, true) => "Moved running shell commands to background",
        (true, false) => "Moved shell command to background",
        (false, true) => "Moved !command to background",
        (false, false) => return false,
    };
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(ToastKind::Default, message, Some(pane), Instant::now()),
    );
    if user_moved > 0 {
        // `!cmd` 已移至后台：若之前因前台 `!cmd` 阻塞而入队了聊天/命令，立即尝试出队。
        let _ = super::user_shell::drain_queue(state, pane);
        state.effects.push(Effect::DrainSubagentReports { pane });
    }
    true
}
