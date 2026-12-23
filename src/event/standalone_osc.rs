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

/// 当前进程是否运行在 `lx-tui` 终端窗格嵌套内（统一复用了 `pty::is_lx_tui_pane_env_active`）。
pub(super) fn is_nested_lx_pane() -> bool {
    crate::pty::is_lx_tui_pane_env_active()
}

/// 计算嵌套 `lx` 输入框/浮层右键透传区（向后兼容旧单矩形接口）。
#[cfg(test)]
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

/// 计算嵌套 `lx` 需要外层转发右键的全部窗格相对矩形：
/// - 浮层打开时覆盖整屏；
/// - 否则汇总视口内全部可见用户消息正文矩形，以及（存在折叠芯片或可折叠文本选区时的）输入框矩形。
pub(crate) fn desired_right_click_zones(
    state: &AppState,
    screen: Rect,
    cache: &mut ui::RenderCache,
) -> Vec<Rect> {
    if screen.is_empty() {
        return Vec::new();
    }
    if state.overlay.is_some() {
        return vec![screen];
    }
    let Some(pane_id) = state.standalone_pane_id() else {
        return Vec::new();
    };
    let Some(pane) = state.pane_anywhere(pane_id) else {
        return Vec::new();
    };
    let mut zones =
        ui::main_content::lx::visible_user_message_rects(screen, &pane.lx, cache.pane(pane_id));
    if let Some(geom) = ui::main_content::lx::input_geom(screen, &pane.lx) {
        let editor = pane.lx.active_editor();
        let wants_right_click = editor.projection().has_tokens()
            || (editor.preview_selection().is_none()
                && editor
                    .text_selection_range()
                    .is_some_and(|(start, end)| editor.can_wrap_range(start..end)));
        let rect = geom.rect();
        if wants_right_click && !rect.is_empty() {
            zones.push(rect);
        }
    }
    zones
}

/// 编码多矩形 `OSC 777;lx-rc` 序列（空集合编码为 `none`，单矩形向后兼容旧格式）。
pub(super) fn format_right_click_zones_osc(zones: &[Rect]) -> String {
    if zones.is_empty() {
        return "\x1b]777;lx-rc;none\x07".to_string();
    }
    let mut seq = String::from("\x1b]777;lx-rc");
    for rect in zones {
        seq.push(';');
        seq.push_str(&format!(
            "{},{},{},{}",
            rect.x, rect.y, rect.width, rect.height
        ));
    }
    seq.push('\x07');
    seq
}

/// 同步 `OSC 777;lx-rc;...` 给外层 `lx-tui` 终端窗格（仅在 `nested_in_tui` 下发送）。
pub(super) fn sync_right_click_zone(
    last: &mut Option<Vec<Rect>>,
    state: &AppState,
    screen: Rect,
    cache: &mut ui::RenderCache,
) {
    if !state.nested_in_tui {
        return;
    }
    let desired = desired_right_click_zones(state, screen, cache);
    if last.as_ref() == Some(&desired) {
        return;
    }
    let seq = format_right_click_zones_osc(&desired);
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

#[cfg(test)]
mod tests;
