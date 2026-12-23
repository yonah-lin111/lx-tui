//! `/fork`：从当前会话的某条用户消息之前分叉出新会话。
//!
//! 应用层只负责节点选择与效应登记；DB 事务与视图装载由服务层完成。

use std::time::Instant;

use crate::app::state::{AppState, ForkEntry, ForkPanel, InputHintLevel, PaneView, SlashPanel};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text;

/// 打开 `/fork` 节点面板。
///
/// 面板首项固定 `Full session`，其余为 `role=user && kind=chat` 的消息（最新在上）。
/// 流式生成、本地命令执行、无会话或没有用户聊天消息时只给窗格内提示，不打开面板。
pub fn open_fork_panel(state: &mut AppState, pane: PaneId) -> bool {
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let Some((session_id, mut entries)) = state.pane_anywhere(pane).and_then(|target| {
        if target.view != PaneView::Lx || target.lx.shell_mode() {
            return None;
        }
        let session_id = target.lx.chat.session_id.clone()?;
        let entries: Vec<ForkEntry> = target
            .lx
            .chat
            .messages
            .iter()
            .filter(|message| {
                message.role == "user"
                    && message.kind == "chat"
                    && message.reports.is_empty()
                    && !message.is_build_approved()
                    && !message.is_async_answer()
            })
            .rev()
            .map(|message| {
                let text = message.text();
                ForkEntry {
                    message_id: Some(message.id.clone()),
                    label: fork_label(&text),
                    created_at_ms: target.lx.chat.message_time(&message.id),
                }
            })
            .collect();
        Some((session_id, entries))
    }) else {
        if state
            .pane_anywhere(pane)
            .is_some_and(|target| target.view == PaneView::Lx && !target.lx.shell_mode())
        {
            crate::app::update::chat::show_lx_hint(
                state,
                pane,
                InputHintLevel::Warning,
                text::LX_FORK_NOTHING,
            );
            return true;
        }
        return false;
    };

    let occupied = state.all_pane_ids().into_iter().any(|other| {
        state.pane_anywhere(other).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                && (target.lx.chat.request.is_busy() || target.lx.chat.has_running_shell())
        })
    });
    if occupied {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_FORK_BUSY,
        );
        return true;
    }
    if entries.is_empty() {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_FORK_NOTHING,
        );
        return true;
    }

    entries.insert(
        0,
        ForkEntry {
            message_id: None,
            label: String::new(),
            created_at_ms: None,
        },
    );
    let filtered = (0..entries.len()).collect();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = Some(SlashPanel::Fork(Box::new(ForkPanel {
        entries,
        window: crate::app::state::PanelWindow::default(),
        filter: String::new(),
        filtered,
        now_ms: crate::db::now_ms(),
    })));
    true
}

/// 判定某条用户消息是否满足从该消息前分叉的条件（与 `/fork` 面板口径同源）。
pub fn can_fork_message(state: &AppState, pane: PaneId, message_id: &str) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx
        || target.lx.shell_mode()
        || target.lx.entry == crate::app::state::LxEntry::AiWeb
    {
        return false;
    }
    if target.lx.chat.session_id.is_none() {
        return false;
    }
    target.lx.chat.messages.iter().any(|message| {
        message.id == message_id
            && message.role == "user"
            && message.kind == "chat"
            && message.reports.is_empty()
            && !message.is_build_approved()
            && !message.is_async_answer()
    })
}

/// 从指定用户消息前直接发起分叉（复用 `/fork` 的忙碌/加载检查与效应派发）。
pub fn fork_from_message(state: &mut AppState, pane: PaneId, message_id: String) -> bool {
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let is_automation = state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.entry == crate::app::state::LxEntry::Automation
            || target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(crate::app::state::is_openclaw_session)
    });
    if is_automation {
        return super::openclaw::fork_openclaw_session(state, pane, Some(message_id));
    }
    let Some(session_id) = state
        .pane_anywhere(pane)
        .filter(|target| {
            target.view == PaneView::Lx
                && !target.lx.shell_mode()
                && target.lx.entry != crate::app::state::LxEntry::AiWeb
        })
        .and_then(|target| target.lx.chat.session_id.clone())
    else {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_FORK_NOTHING,
        );
        return true;
    };
    let occupied = state.all_pane_ids().into_iter().any(|other| {
        state.pane_anywhere(other).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                && (target.lx.chat.request.is_busy() || target.lx.chat.has_running_shell())
        })
    });
    if occupied {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_FORK_BUSY,
        );
        return true;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    state
        .effects
        .push(crate::app::effects::Effect::ForkChatSession {
            pane,
            workspace,
            session_id,
            before: Some(message_id),
        });
    true
}

/// fork 完成：装好新会话后回填被选中消息的原文，并在窗格内提示。
pub fn on_fork_completed(state: &mut AppState, pane: PaneId, restore_text: Option<&str>) -> bool {
    if let Some(target) = state.pane_mut_anywhere(pane) {
        match restore_text {
            Some(text) if !text.is_empty() => target.lx.replace_input(text),
            _ => target.lx.clear(),
        }
    }
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            text::LX_FORKED,
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// fork 失败：源会话与当前窗格保持原样。
pub fn on_fork_failed(state: &mut AppState, pane: PaneId) -> bool {
    crate::app::update::chat::show_lx_hint(
        state,
        pane,
        InputHintLevel::Error,
        text::LX_FORK_FAILED,
    );
    true
}

/// 节点展示文本：单行化、剔除控制字符、按 60 显示列宽截断。
fn fork_label(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\n' | '\r' => out.push(' '),
            ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {}
            ch => out.push(ch),
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return text::LX_FORK_EMPTY_MESSAGE.to_string();
    }
    crate::ui::text::truncate_to_width(trimmed, 60)
}
