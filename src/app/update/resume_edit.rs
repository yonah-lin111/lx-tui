//! `/resume` 会话编辑模态：改名与删除（`Shift+Enter` 从历史面板打开）。
//!
//! 只改纯状态、只入队效应；落库由事件层执行，成功回执后再更新列表。

use crate::app::effects::Effect;
use crate::app::overlay::{Overlay, ResumeSessionEdit, TextInput};
use crate::app::state::AppState;
use crate::app::state::lx::slash::SlashPanel;
use crate::tiling::PaneId;
use crate::ui::text;

use super::menu::close_overlay;

/// 判断按键是否属于 `/resume` 历史面板专属快捷键。
pub fn is_history_panel_shortcut(command: crate::app::actions::LxInput) -> bool {
    matches!(
        command,
        crate::app::actions::LxInput::EnterFolder
            | crate::app::actions::LxInput::Clear
            | crate::app::actions::LxInput::ToggleFavorite
    )
}

/// `/resume` 历史面板专属快捷键分发（`⇧↵` 编辑、`^C` 复制 id、`^F` 切换收藏）；已接管返回 true。
pub fn handle_history_panel_shortcut(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) -> bool {
    match command {
        crate::app::actions::LxInput::EnterFolder => {
            open_resume_session_edit(state, pane);
            true
        }
        crate::app::actions::LxInput::Clear => {
            copy_resume_session_id(state, pane);
            true
        }
        crate::app::actions::LxInput::ToggleFavorite => {
            toggle_resume_session_favorite(state, pane);
            true
        }
        _ => false,
    }
}

/// 原地切换 `/resume` 历史面板当前高亮会话的收藏状态（仅本地 Native / Hybrid 会话，不关闭面板）。
pub fn toggle_resume_session_favorite(state: &mut AppState, pane: PaneId) -> bool {
    let active_idx = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()) {
        Some(SlashPanel::History(panel)) => panel.window.active,
        _ => return false,
    };
    toggle_resume_session_favorite_at(state, pane, active_idx)
}

/// 按过滤视图下标原地切换某条会话的收藏状态（供 `^f` 快捷键与鼠标点击星标列共用）。
pub fn toggle_resume_session_favorite_at(
    state: &mut AppState,
    pane: PaneId,
    filtered_index: usize,
) -> bool {
    let info = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()) {
        Some(SlashPanel::History(panel)) => panel
            .filtered
            .get(filtered_index)
            .and_then(|&idx| panel.entries.get(idx))
            .filter(|e| e.supports_favorite())
            .map(|e| (e.session_id.clone(), !e.is_favorite)),
        _ => None,
    };
    let Some((session_id, next_favorite)) = info else {
        return false;
    };
    let fav_at = next_favorite.then(crate::db::now_ms);
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
    {
        panel.apply_favorite_update(&session_id, next_favorite, fav_at);
    }
    state.effects.push(Effect::ToggleChatSessionFavorite {
        pane,
        session_id,
        target: Some(next_favorite),
    });
    true
}

/// 从 `/resume` 历史面板打开编辑模态；高亮行即目标会话。
///
/// 面板没有条目（空态占位）时不打开。返回是否打开。
pub fn open_resume_session_edit(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_ref() else {
        return false;
    };
    // 高亮位置是过滤视图内的位置，换算回原始条目。
    let Some(entry) = panel.active_entry() else {
        return false;
    };
    let session_id = entry.session_id.clone();
    let title = if crate::app::state::is_openclaw_session(&session_id) {
        strip_openclaw_agent_prefix(state, &session_id, &entry.title)
    } else {
        entry.title.clone()
    };
    let workspace = if crate::app::update::is_ai_web_session(&session_id)
        || crate::app::state::is_openclaw_session(&session_id)
    {
        state.chat_session_key_for_pane(pane).unwrap_or_default()
    } else {
        let Some(workspace) = state.chat_session_key_for_pane(pane) else {
            return false;
        };
        workspace
    };
    state.overlay = Some(Overlay::ResumeSessionEdit(ResumeSessionEdit {
        pane,
        workspace,
        session_id,
        input: TextInput::new(title),
        confirming_delete: false,
        hint: None,
    }));
    true
}

/// 复制 `/resume` 历史面板高亮行的会话 id 到剪贴板；返回是否产生了复制效应。
///
/// 剪贴板内容为**裸 id**（无前缀、无引号、无换行），便于直接粘给 `sqlite3`/`git` 等外部工具。
/// 面板未打开、列表为空（空态占位行）或高亮越界时返回 false 且**不产生任何效应**：
/// 调用方据此把这个按键静默吞掉（不清空输入框、不报错、不关面板）。
pub fn copy_resume_session_id(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_ref() else {
        return false;
    };
    let Some(entry) = panel.active_entry() else {
        return false;
    };
    let session_id = entry.session_id.clone();
    // 唯一剪贴板出口：剪贴板写入与 toast 由事件层按 Effect 出箱，app 层不做 IO。
    // `anchor` 锚到当前窗格：toast 落在 main content 里，而不是屏幕顶部居中——
    // 复制发生在 lx 页，反馈就该出现在同一块区域。
    state.effects.push(Effect::CopyToClipboard {
        text: session_id,
        anchor: Some(pane),
    });
    true
}

/// 编辑模态按键分派；返回是否产生了需要写库的效应（由调用方照常 pump）。
///
/// - `Enter`：保存标题（确认删除态下等同确认删除）。
/// - `^D`：进入删除确认；确认态下再按即删除。
/// - `Esc`：确认态下退回编辑态，否则关闭模态。
pub fn apply_resume_session_edit_key(
    state: &mut AppState,
    key: crate::app::actions::OverlayKey,
) -> bool {
    use crate::app::actions::OverlayKey;
    if key == OverlayKey::Esc && super::escape_clear_selection(state) {
        return false;
    }
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        return false;
    };
    let confirming = edit.confirming_delete;
    match key {
        OverlayKey::Esc => {
            if confirming {
                if let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() {
                    edit.confirming_delete = false;
                    edit.hint = None;
                }
                return false;
            }
            close_overlay(state);
            false
        }
        OverlayKey::Enter => {
            if confirming {
                return delete_target(state);
            }
            commit_resume_session_rename(state)
        }
        OverlayKey::Remove => {
            if confirming {
                return delete_target(state);
            }
            if let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() {
                edit.confirming_delete = true;
                edit.hint = None;
            }
            false
        }
        other => {
            // 确认态不允许编辑标题：避免"要删的那个"与"正在改的标题"混淆。
            if confirming {
                return false;
            }
            edit_input(state, other);
            false
        }
    }
}

/// 编辑单行标题（与重命名浮层同一套文本编辑语义）。
fn edit_input(state: &mut AppState, key: crate::app::actions::OverlayKey) {
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() else {
        return;
    };
    if edit.input.apply_edit_key(key) {
        // 编辑标题即退出删除确认：用户改变主意了。
        edit.confirming_delete = false;
        edit.hint = None;
    }
}

/// 保存标题：去空白后为空则拒绝（模态内提示、不关窗、不落库）。
fn commit_resume_session_rename(state: &mut AppState) -> bool {
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        return false;
    };
    let title = edit.input.text().trim().to_string();
    if title.is_empty() {
        set_edit_hint(state, text::RESUME_EDIT_EMPTY_TITLE);
        return false;
    }
    let workspace = edit.workspace.clone();
    let session_id = edit.session_id.clone();
    let pane = edit.pane;
    crate::app::update::cancel_session_title(state, &session_id);
    close_overlay(state);
    if crate::app::state::is_openclaw_session(&session_id) {
        super::chat::openclaw::rename_openclaw_session(state, pane, &session_id, &title);
    } else {
        state.effects.push(Effect::RenameChatSession {
            workspace,
            session_id,
            title,
        });
    }
    crate::app::update::refresh_lx_status(state, pane);
    true
}

/// 删除高亮会话；被其它窗格占用（正在生成）时拒绝并在模态内提示。
fn delete_target(state: &mut AppState) -> bool {
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        return false;
    };
    let workspace = edit.workspace.clone();
    let session_id = edit.session_id.clone();
    let pane = edit.pane;
    if session_busy_elsewhere(state, pane, &session_id) {
        set_edit_hint(state, text::LX_CHAT_SESSION_BUSY);
        return false;
    }
    close_overlay(state);
    if crate::app::state::is_openclaw_session(&session_id) {
        return super::chat::openclaw::delete_openclaw_session(state, pane, &session_id);
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|t| t.lx.chat.session_id.as_deref() == Some(session_id.as_str()))
    {
        let _ = crate::app::update::stop_stream(state, pane);
    }
    crate::app::update::cancel_session_title(state, &session_id);
    state.effects.push(Effect::DeleteChatSession {
        workspace,
        session_id,
    });
    true
}

/// 该会话是否正被**其它**窗格或后台 Daemon 占用（生成中）；本窗格自己的本地非 Daemon 会话按既有语义先停流再删。
fn session_busy_elsewhere(state: &AppState, pane: PaneId, session_id: &str) -> bool {
    if state.daemon.active_sessions.contains_key(session_id) {
        return true;
    }
    state
        .all_lx_pane_ids()
        .into_iter()
        .filter(|other| *other != pane)
        .any(|other| {
            state.pane_anywhere(other).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(session_id)
                    && target.lx.chat.request.is_busy()
            })
        })
}

/// 模态内提示（红字，显示在按钮行上方）。
fn set_edit_hint(state: &mut AppState, message: &str) {
    if let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() {
        edit.hint = Some(message.to_string());
    }
}

/// 改名成功回执：同步更新绑定该会话窗格的顶边框标题胶囊，并就地更新打开中的 `/resume` 列表行。
pub fn on_session_renamed(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    title: &str,
) -> bool {
    let entry_title = if crate::app::state::is_openclaw_session(session_id) {
        openclaw_history_display_title(state, session_id, title)
    } else {
        title.to_string()
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let mut changed = false;
    if target.lx.chat.session_id.as_deref() == Some(session_id) {
        changed |= target.lx.chat.set_session_title(Some(title.to_string()));
    }
    if let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
        && let Some(entry) = panel
            .entries
            .iter_mut()
            .find(|entry| entry.session_id == session_id)
        && entry.title != entry_title
    {
        entry.title = entry_title;
        let query = panel.filter.clone();
        panel.refilter(&query);
        changed = true;
    }
    if changed {
        super::workspace::mark_pane_layout_dirty(state, pane);
    }
    changed
}

/// 删除成功回执：从 `/resume` 列表就地移除该行，高亮顺位落到下一行（末尾则回退）。
pub fn on_session_removed(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    let Some(index) = panel
        .entries
        .iter()
        .position(|entry| entry.session_id == session_id)
    else {
        return false;
    };
    panel.entries.remove(index);
    if panel.current == Some(index) {
        panel.current = None;
    } else if let Some(current) = panel.current
        && current > index
    {
        panel.current = Some(current - 1);
    }
    let query = panel.filter.clone();
    panel.refilter(&query);
    true
}

fn resolve_openclaw_session_agent(state: &AppState, session_id: &str) -> (String, String) {
    let (gateway_id, key) = super::chat::openclaw::parse_openclaw_session_in_state(
        state, session_id,
    )
    .unwrap_or_else(|| {
        (
            state.openclaw.default_gateway_id(&state.openclaw_config),
            session_id,
        )
    });
    let agent_id = state
        .openclaw
        .gateway(&gateway_id)
        .and_then(|gw| gw.sessions.iter().find(|row| row.key == key))
        .and_then(|row| {
            row.agent_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| super::chat::openclaw::session::extract_agent_id_from_session_key(key))
        .unwrap_or_else(|| {
            state
                .openclaw
                .default_agent_id_for(&gateway_id, &state.openclaw_config)
        });
    (gateway_id, agent_id)
}

fn strip_openclaw_agent_prefix(state: &AppState, session_id: &str, title: &str) -> String {
    let (gateway_id, agent_id) = resolve_openclaw_session_agent(state, session_id);
    let host_name = state
        .openclaw
        .gateway_name_for(&gateway_id, &state.openclaw_config);
    let mut rest = title;
    let host_prefix = format!("{host_name} / ");
    if rest
        .get(..host_prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(&host_prefix))
    {
        rest = &rest[host_prefix.len()..];
    }
    let prefix = format!("{agent_id}:");
    if rest
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
    {
        rest[prefix.len()..].trim_start().to_string()
    } else {
        rest.to_string()
    }
}

fn openclaw_history_display_title(state: &AppState, session_id: &str, title: &str) -> String {
    let (_, agent_id) = resolve_openclaw_session_agent(state, session_id);
    super::chat::openclaw::format_openclaw_history_title(&agent_id, title)
}

/// 模态归属校验：工作区或焦点窗格变化即作废（丢弃未保存标题）。
///
/// 由事件循环每轮调用；返回是否关闭了模态。
pub fn discard_stale_resume_edit(state: &mut AppState) -> bool {
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        return false;
    };
    let stale = if state.is_right_web_pane(edit.pane) {
        state.right_tab != crate::app::state::RightTab::Web
    } else {
        let focused = state.active_tab().layout.focus();
        if crate::app::update::is_ai_web_session(&edit.session_id)
            || crate::app::state::is_openclaw_session(&edit.session_id)
        {
            let workspace = state
                .chat_session_key_for_pane(edit.pane)
                .unwrap_or_default();
            focused != edit.pane || workspace.as_path() != edit.workspace.as_path()
        } else {
            let workspace = state.chat_session_key_for_pane(edit.pane);
            focused != edit.pane || workspace.as_deref() != Some(edit.workspace.as_path())
        }
    };
    if !stale {
        return false;
    }
    state.overlay = None;
    true
}
