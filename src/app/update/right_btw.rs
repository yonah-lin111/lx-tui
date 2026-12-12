//! 右侧全局 `Btw` 面板纯状态更新逻辑。
//!
//! 自动解析当前激活窗格（`Lx` / `Claude` / `Codex` / `OpenCode` / `Antigravity` / 普通终端），
//! 支持 `[Pin]` 锁定与 `[List]` 历史线程视图切换。

use crate::app::effects::Effect;
use crate::app::state::right_btw::{GlobalBtwMessage, GlobalBtwTarget, RightBtwMode};
use crate::app::state::{AppState, PaneView};
use crate::chat::btw::external_reader::ContextOrigin;
use crate::detect::AgentKind;

/// 根据当前激活窗格推导全局 BTW 目标上下文（忽略 `pinned_target`，供自动跟随与刷新使用）。
pub fn resolve_active_target(state: &AppState) -> GlobalBtwTarget {
    let workspace_key = state
        .active_workspace()
        .cwd
        .as_deref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let pane_id = state.active_tab().layout.focus();
    let Some(pane) = state.active_pane() else {
        return GlobalBtwTarget {
            pane_id: None,
            kind: None,
            session_id: None,
            workspace_key,
            display_label: "workspace".to_string(),
            origin: ContextOrigin::Workspace,
        };
    };

    if pane.view == PaneView::Lx {
        let sid = pane.lx.chat.session_id.clone();
        let short = sid
            .as_deref()
            .map(short_id)
            .unwrap_or_else(|| "new".to_string());
        return GlobalBtwTarget {
            pane_id: Some(pane_id),
            kind: Some(AgentKind::Lx),
            session_id: sid.clone(),
            workspace_key,
            display_label: format!("lx · {short}"),
            origin: if sid.is_some() {
                ContextOrigin::Native
            } else {
                ContextOrigin::Workspace
            },
        };
    }

    // 终端窗格：优先识别运行中或绑定的外部 Agent（Claude / Codex / OpenCode / Antigravity）。
    let detected_kind = pane
        .agent
        .as_ref()
        .map(|snap| snap.kind)
        .or_else(|| pane.terminal_agent_session.as_ref().map(|(k, _)| *k));
    if let Some(kind) = detected_kind {
        let sid = pane
            .bound_session_id(kind)
            .map(str::to_string);
        let label_kind = agent_kind_short(kind);
        let short = sid
            .as_deref()
            .map(short_id)
            .unwrap_or_else(|| "live".to_string());
        return GlobalBtwTarget {
            pane_id: Some(pane_id),
            kind: Some(kind),
            session_id: sid.clone(),
            workspace_key,
            display_label: format!("{label_kind} · {short}"),
            origin: if sid.is_some() {
                ContextOrigin::Native
            } else {
                ContextOrigin::Terminal
            },
        };
    }

    GlobalBtwTarget {
        pane_id: Some(pane_id),
        kind: None,
        session_id: None,
        workspace_key,
        display_label: "terminal".to_string(),
        origin: ContextOrigin::Terminal,
    }
}

/// 同步右侧全局 BTW 的跟随目标（未 `[Pin]` 时更新 `active_target`）。
pub fn sync_target(state: &mut AppState) -> bool {
    let resolved = resolve_active_target(state);
    if state.right_btw.active_target.as_ref() == Some(&resolved) {
        return false;
    }
    state.right_btw.active_target = Some(resolved);
    true
}

/// 切换 `[Pin]` 锁定状态：锁定时冻结当前生效目标，解锁后立刻恢复跟随。
pub fn toggle_pin(state: &mut AppState) -> bool {
    if state.right_btw.pinned_target.is_some() {
        state.right_btw.pinned_target = None;
        sync_target(state);
    } else {
        let current = state
            .right_btw
            .active_target
            .clone()
            .unwrap_or_else(|| resolve_active_target(state));
        state.right_btw.pinned_target = Some(current);
    }
    true
}

/// 切换 `Chat` / `List` 视图模式；切入 `List` 时产出 `Effect::LoadGlobalBtwHistory`。
pub fn toggle_mode(state: &mut AppState) -> Option<Effect> {
    state.right_btw.mode = match state.right_btw.mode {
        RightBtwMode::Chat => RightBtwMode::List,
        RightBtwMode::List => RightBtwMode::Chat,
    };
    if state.right_btw.mode == RightBtwMode::List {
        let ws = state
            .active_workspace()
            .cwd
            .as_deref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        Some(Effect::LoadGlobalBtwHistory { workspace_key: ws })
    } else {
        None
    }
}

/// 提交右侧全局 BTW 输入框问题（支持所有 Agent 与工作区降级）。
pub fn submit_question(state: &mut AppState) -> Option<Effect> {
    if state.right_btw.streaming {
        return None;
    }
    let question = state.right_btw.composer.text().trim().to_string();
    if question.is_empty() {
        return None;
    }
    sync_target(state);
    let target = state
        .right_btw
        .effective_target()
        .cloned()
        .unwrap_or_else(|| resolve_active_target(state));
    state.right_btw.composer.clear();
    state.right_btw.messages.push(GlobalBtwMessage {
        role: "user".to_string(),
        text: question.clone(),
        model_label: None,
        streaming: false,
    });
    state.right_btw.messages.push(GlobalBtwMessage {
        role: "assistant".to_string(),
        text: String::new(),
        model_label: None,
        streaming: true,
    });
    state.right_btw.streaming = true;
    Some(Effect::SendGlobalBtw {
        target,
        child_session_id: state.right_btw.active_child_session_id.clone(),
        question,
    })
}

/// 清空当前右侧全局 BTW 对话显示（开启新线程）。
pub fn clear_chat(state: &mut AppState) -> bool {
    if state.right_btw.streaming {
        return false;
    }
    state.right_btw.active_thread_id = None;
    state.right_btw.active_child_session_id = None;
    state.right_btw.messages.clear();
    state.right_btw.scroll = 0;
    state.right_btw.context_summary = None;
    true
}

/// 滚轮滚动右侧 BTW 对话或历史列表。
pub fn scroll_btw(state: &mut AppState, delta: isize) -> bool {
    let prev = state.right_btw.scroll;
    let next = if delta < 0 {
        prev.saturating_sub(delta.unsigned_abs())
    } else {
        prev.saturating_add(delta as usize)
    };
    if next == prev {
        return false;
    }
    state.right_btw.scroll = next;
    true
}

fn short_id(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.chars().count() <= 10 {
        trimmed.to_string()
    } else {
        trimmed.chars().take(10).collect()
    }
}

fn agent_kind_short(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Lx => "lx",
        AgentKind::OpenCode => "opencode",
        AgentKind::Codex => "codex",
        AgentKind::Claude => "claude",
        AgentKind::Antigravity => "antigravity",
    }
}

#[cfg(test)]
mod tests;
