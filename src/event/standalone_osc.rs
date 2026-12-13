//! 独立窗口嵌套在 `lx-tui` 终端窗格内时的 `OSC 777` 带外同步子系统：
//! 负责右键透传区（`lx-rc`）、会话绑定（`lx-session`）、生效目录（`lx-cwd`）与运行状态（`lx-state`）。

use std::io::Write;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::detect::AgentState;
use crate::ui;

/// 将旁路 OSC 序列写入标准输出并立即刷新。
fn write_osc(seq: &[u8]) {
    let mut stdout = std::io::stdout();
    // 独立窗口旁路 OSC 写入失败不影响主对话继续，故有意忽略 IO 结果。
    let _ = stdout.write_all(seq);
    let _ = stdout.flush();
}

/// 当前进程是否运行在 `lx-tui` 终端窗格嵌套内（`LX_TUI_PANE` 非空且不为 `"0"`）。
pub(super) fn is_nested_lx_pane() -> bool {
    std::env::var(crate::pty::LX_TUI_PANE_ENV)
        .ok()
        .is_some_and(|v| !v.is_empty() && v != "0")
}

/// 计算嵌套 `lx` 需要外层转发右键的窗格相对区域：浮层打开时覆盖整屏，
/// 否则仅在存在折叠芯片或可折叠文本选区时覆盖输入框内容区。
pub(crate) fn desired_right_click_zone(state: &AppState, screen: Rect) -> Option<Rect> {
    if state.overlay.is_some() {
        return (!screen.is_empty()).then_some(screen);
    }
    let pane = state
        .standalone_pane_id()
        .and_then(|id| state.pane_anywhere(id))?;
    let geom = ui::main_content::lx::input_geom(screen, &pane.lx)?;
    let editor = pane.lx.active_editor();
    let wants_right_click = editor.projection().has_tokens()
        || (editor.preview_selection().is_none()
            && editor
                .text_selection_range()
                .is_some_and(|(start, end)| editor.can_wrap_range(start..end)));
    if wants_right_click {
        let rect = geom.rect();
        (!rect.is_empty()).then_some(rect)
    } else {
        None
    }
}

/// 同步 `OSC 777;lx-rc;...` 给外层 `lx-tui` 终端窗格（仅在 `nested_in_tui` 下发送）。
pub(super) fn sync_right_click_zone(
    last: &mut Option<Option<Rect>>,
    state: &AppState,
    screen: Rect,
) {
    if !state.nested_in_tui {
        return;
    }
    let desired = desired_right_click_zone(state, screen);
    if *last == Some(desired) {
        return;
    }
    let seq = match desired {
        Some(rect) => format!(
            "\x1b]777;lx-rc;{},{},{},{}\x07",
            rect.x, rect.y, rect.width, rect.height
        ),
        None => "\x1b]777;lx-rc;none\x07".to_string(),
    };
    write_osc(seq.as_bytes());
    *last = Some(desired);
}

/// 退出嵌套 `lx` 时清除外层终端窗格的右键透传区。
pub(super) fn reset_right_click_zone(nested_in_tui: bool) {
    if !nested_in_tui {
        return;
    }
    write_osc(b"\x1b]777;lx-rc;none\x07");
}

/// 计算需要发送的 `OSC 777;lx-session` 序列（纯函数便于单测）。
///
/// 规则：仅在会话真正变成 `Some(id)` 或从 `Some(_)` 切回 `None`（`/new`）时发射；
/// 初始无会话时不发射 `none`，避免覆盖外层窗格尚未切换的绑定。
pub(super) fn next_session_osc_sequence(
    last: &mut Option<Option<String>>,
    current: Option<&str>,
) -> Option<String> {
    let normalized = current
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(str::to_string);
    if let Some(prev) = last.as_ref()
        && *prev == normalized
    {
        return None;
    }
    let seq = match normalized.as_deref() {
        Some(id) => Some(format!("\x1b]777;lx-session;{id}\x07")),
        None if last.as_ref().is_some_and(Option::is_some) => {
            Some("\x1b]777;lx-session;none\x07".to_string())
        }
        None => None,
    };
    *last = Some(normalized);
    seq
}

/// 同步当前 `lx` 会话 ID 给外层 `lx-tui` 窗格；仅同步本地聊天模式（Native / Hybrid），
/// 切入 AiWeb / Automation 时视为无本地会话（若此前上报过则发送 `none` 解绑）；退出时不清除。
pub(super) fn sync_session_osc(last: &mut Option<Option<String>>, state: &AppState) {
    if !state.nested_in_tui {
        return;
    }
    let current = standalone_local_session_id(state);
    let Some(seq) = next_session_osc_sequence(last, current) else {
        return;
    };
    write_osc(seq.as_bytes());
}

/// 仅提取本地聊天模式（Native / Hybrid）下的当前会话 ID，屏蔽 `ai-web-*` / `openclaw:*`。
pub(super) fn standalone_local_session_id(state: &AppState) -> Option<&str> {
    state
        .standalone_pane_id()
        .and_then(|pane| state.pane_anywhere(pane))
        .filter(|pane| pane.lx.entry.uses_local_chat())
        .and_then(|pane| pane.lx.chat.session_id.as_deref())
}

/// 计算需要发送的 `OSC 777;lx-cwd` 序列（纯函数便于单测）。
///
/// 规则：仅在有效工作路径变化或从 `Some(_)` 切回 `None`（切入 AiWeb/Automation）时发射；
/// 初始无路径时不发射冗余 `none`。
pub(super) fn next_cwd_osc_sequence(
    last: &mut Option<Option<String>>,
    current: Option<&Path>,
) -> Option<String> {
    let normalized = current
        .map(|p| p.to_string_lossy().trim().to_string())
        .filter(|s| {
            !s.is_empty() && s != "none" && s.len() <= 4096 && !s.chars().any(char::is_control)
        });
    if let Some(prev) = last.as_ref()
        && *prev == normalized
    {
        return None;
    }
    let seq = match normalized.as_deref() {
        Some(path) => Some(format!("\x1b]777;lx-cwd;{path}\x07")),
        None if last.as_ref().is_some_and(Option::is_some) => {
            Some("\x1b]777;lx-cwd;none\x07".to_string())
        }
        None => None,
    };
    *last = Some(normalized);
    seq
}

/// 同步当前 `lx` 生效工作目录给外层 `lx-tui` 窗格（仅在 `nested_in_tui` 下发送）。
pub(super) fn sync_cwd_osc(last: &mut Option<Option<String>>, state: &AppState) {
    if !state.nested_in_tui {
        return;
    }
    let current = standalone_local_cwd(state);
    let Some(seq) = next_cwd_osc_sequence(last, current.as_deref()) else {
        return;
    };
    write_osc(seq.as_bytes());
}

/// 退出嵌套 `lx` 时清除外层终端窗格上报的 `lx_cwd`。
pub(super) fn reset_cwd_osc(nested_in_tui: bool) {
    if !nested_in_tui {
        return;
    }
    write_osc(b"\x1b]777;lx-cwd;none\x07");
}

/// 仅提取本地聊天模式（Native / Hybrid）下的当前生效目录；
/// 优先 `active_cwd` 覆盖，其次所属工作区路径与窗格路径，AiWeb / Automation 返回 None。
pub(super) fn standalone_local_cwd(state: &AppState) -> Option<PathBuf> {
    let pane_id = state.standalone_pane_id()?;
    let pane = state.pane_anywhere(pane_id)?;
    if !pane.lx.entry.uses_local_chat() {
        return None;
    }
    pane.lx
        .cwd_switch
        .active_cwd
        .clone()
        .or_else(|| state.workspace_cwd_for_pane(pane_id))
        .or_else(|| pane.cwd.clone())
}

/// 计算需要发送的 `OSC 777;lx-state` 序列（仅状态真实变化时发射）。
pub(super) fn next_state_osc_sequence(
    last: &mut Option<AgentState>,
    current: Option<AgentState>,
) -> Option<String> {
    let next = current?;
    if *last == Some(next) {
        return None;
    }
    let token = match next {
        AgentState::Working => "working",
        AgentState::Blocked => "blocked",
        AgentState::Idle | AgentState::Unknown => "idle",
    };
    *last = Some(next);
    Some(format!("\x1b]777;lx-state;{token}\x07"))
}

/// 提取当前独立窗口 `lx` 窗格的权威运行状态（含主会话、后台进程、子代理、BTW、审批等）。
pub(super) fn standalone_agent_state(state: &AppState) -> Option<AgentState> {
    state
        .standalone_pane_id()
        .and_then(|pane| state.pane_anywhere(pane))
        .map(|pane| pane.lx.agent_state())
}

/// 同步当前 `lx` 运行状态给外层 `lx-tui` 窗格（仅在 `nested_in_tui` 下发送）。
pub(super) fn sync_state_osc(last: &mut Option<AgentState>, state: &AppState) {
    if !state.nested_in_tui {
        return;
    }
    let Some(seq) = next_state_osc_sequence(last, standalone_agent_state(state)) else {
        return;
    };
    write_osc(seq.as_bytes());
}

/// 退出嵌套 `lx` 时清除外层终端窗格上报的 `lx_agent_state`。
pub(super) fn reset_state_osc(nested_in_tui: bool) {
    if !nested_in_tui {
        return;
    }
    write_osc(b"\x1b]777;lx-state;none\x07");
}

/// 计算需要发送的 `OSC 777;lx-open-workspace` 序列（纯函数便于单测）。
///
/// 仅接受非空、无控制字符、绝对路径且长度不超过 4096 字节的 UTF-8 路径。
pub(super) fn next_open_workspace_osc_sequence(path: Option<&Path>) -> Option<String> {
    let path = path.filter(|p| p.is_absolute())?;
    let text = path.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed == "none"
        || trimmed.len() > 4096
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(format!("\x1b]777;lx-open-workspace;{trimmed}\x07"))
}

/// 将 `/move` 产生的待同步工作区路径经 `OSC 777;lx-open-workspace` 发往外层 `lx-tui`（仅在 `nested_in_tui` 下发射）。
pub(super) fn sync_open_workspace_osc(state: &mut AppState) {
    let Some(path) = state.pending_open_workspace_osc.take() else {
        return;
    };
    if !state.nested_in_tui {
        return;
    }
    if let Some(seq) = next_open_workspace_osc_sequence(Some(&path)) {
        write_osc(seq.as_bytes());
    }
}

/// 计算需要发送的 `OSC 777;lx-open-preview` 序列（纯函数便于单测）。
pub(super) fn next_open_preview_osc_sequence(
    round_index: Option<u32>,
    call_id: Option<&str>,
) -> Option<String> {
    let round_part = round_index.map(|r| r.to_string()).unwrap_or_default();
    let call_part = call_id
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || c == '|')
        })
        .unwrap_or("");
    if round_part.is_empty() && call_part.is_empty() {
        return None;
    }
    Some(format!(
        "\x1b]777;lx-open-preview;{round_part}|{call_part}\x07"
    ))
}

/// 将嵌套 `lxc` 触发的 Preview 跳转目标经 `OSC 777;lx-open-preview` 发往外层 `lx-tui`。
pub(super) fn sync_open_preview_osc(state: &mut AppState) {
    let Some((round_index, call_id)) = state.pending_open_preview_osc.take() else {
        return;
    };
    if !state.nested_in_tui {
        return;
    }
    if let Some(seq) = next_open_preview_osc_sequence(round_index, call_id.as_deref()) {
        write_osc(seq.as_bytes());
    }
}

#[cfg(test)]
mod tests;
