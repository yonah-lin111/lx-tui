//! `/usage` 命令触发、卡片回执同步与 `/rewind` 撤回分派。
//!
//! 纯状态更新（零 IO）：DB 聚合、写入与删除由事件层执行。

use std::time::Instant;

use crate::app::effects::{Effect, UsageDeleteRequest, UsageSnapshotRequest};
use crate::app::state::lx::MessageUsageCardView;
use crate::app::state::{
    AppState, CardSection, ChatMessageView, LxEntry, PaneView, RewindAction, RewindExecution,
    RewindTarget, RewindTargetKind, SnapshotState,
};
use crate::app::toast::{Toast, ToastKind};
use crate::db::chat::MessageUsageCard;
use crate::tiling::PaneId;
use crate::ui::text;

use super::show_lx_hint;

/// 旧版 wait 消费后留下的报告 user 消息（同轮无 assistant，不进时间线）。
fn is_legacy_report_row(messages: &[ChatMessageView], message: &ChatMessageView) -> bool {
    message.role == "user"
        && !message.reports.is_empty()
        && !messages
            .iter()
            .any(|other| other.turn_index == message.turn_index && other.role == "assistant")
}

/// 最新一条 `/usage` 卡片（按挂接消息 `end_sequence` 与生成时间排序）。
pub(super) fn latest_usage(
    cards: &crate::app::state::lx::LxUsageCards,
) -> Option<(&String, &MessageUsageCardView)> {
    cards
        .entries
        .iter()
        .max_by_key(|(_, card)| (card.end_sequence, card.created_at_ms))
}

/// 手动执行 `/usage`（别名 `/cost`、`/stats`）：流式期间幂等入队，空闲时立即请求聚合快照。
///
/// 空会话（无 `session_id` 或尚无已落库消息）弹窗格内 toast。
pub fn usage_command(state: &mut AppState, pane: PaneId) -> bool {
    {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.view != PaneView::Lx || !target.lx.entry.uses_local_chat() {
            return false;
        }
        target.lx.slash = None;
    }
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    if super::pending_actions::should_defer_session_action(state, pane) {
        let has_session_and_msg = state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_id.is_some()
                && target.lx.chat.messages.iter().rev().any(|message| {
                    !message.id.is_empty()
                        && !is_legacy_report_row(&target.lx.chat.messages, message)
                })
        });
        if has_session_and_msg {
            return super::pending_actions::queue_usage(state, pane);
        }
    }
    execute_usage_command_now(state, pane)
}

/// 立即校验非空会话并派发 `Effect::RequestUsageSnapshot`（供空闲 `/usage` 与轮末 FIFO 执行复用）。
pub(crate) fn execute_usage_command_now(state: &mut AppState, pane: PaneId) -> bool {
    execute_usage_command_with_context(state, pane, None)
}

/// 同 [`execute_usage_command_now`]，允许调用方传入覆盖的 `(context_tokens, context_limit)` 快照
/// （用于轮末同批先提交 `Model` 切换再落 `Usage` 时保留刚结束轮次的上下文指标）。
pub(crate) fn execute_usage_command_with_context(
    state: &mut AppState,
    pane: PaneId,
    context_override: Option<(Option<u64>, Option<u64>)>,
) -> bool {
    let request = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let session_id = target.lx.chat.session_id.clone();
        let messages = &target.lx.chat.messages;
        let latest = messages
            .iter()
            .rev()
            .find(|message| !message.id.is_empty() && !is_legacy_report_row(messages, message));
        let Some(session_id) = session_id else {
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Default,
                    text::LX_USAGE_EMPTY,
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        };
        let Some(message) = latest else {
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Default,
                    text::LX_USAGE_EMPTY,
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        };
        let message_id = message.id.clone();
        let end_turn = message.turn_index;
        let end_sequence = message.sequence;
        let (context_tokens, context_limit) = context_override.unwrap_or((
            target.lx.chat.status.input_tokens,
            target.lx.chat.status.context_limit,
        ));
        (
            session_id,
            message_id,
            end_turn,
            end_sequence,
            context_tokens,
            context_limit,
        )
    };
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                text::LX_CHAT_NO_WORKSPACE,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    };
    let (session_id, message_id, end_turn, end_sequence, context_tokens, context_limit) = request;
    state
        .effects
        .push(Effect::RequestUsageSnapshot(UsageSnapshotRequest {
            pane,
            workspace,
            session_id,
            message_id,
            end_turn,
            end_sequence,
            context_tokens,
            context_limit,
        }));
    true
}

/// 批量回填会话全部 `/usage` 卡片（会话加载与 `/rewind` 重载共用）。
pub fn set_message_usage_cards(
    state: &mut AppState,
    pane: PaneId,
    cards: &[MessageUsageCard],
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.usage_cards.reset();
    for card in cards {
        target.lx.usage_cards.entries.insert(
            card.message_id.clone(),
            MessageUsageCardView::from_record(card),
        );
    }
    true
}

/// DB 落库后同步更新同一会话的所有存活窗格。
pub fn apply_usage_card(state: &mut AppState, session_id: &str, card: &MessageUsageCard) -> bool {
    let view = MessageUsageCardView::from_record(card);
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let matches_session = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
        if !matches_session {
            continue;
        }
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target
                .lx
                .usage_cards
                .entries
                .insert(card.message_id.clone(), view.clone());
            changed = true;
        }
    }
    changed
}

/// 切换指定消息 `/usage` 卡片的明细折叠态。
pub(crate) fn toggle_usage_card(state: &mut AppState, pane: PaneId, message_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target
        .lx
        .chat
        .toggle_section(message_id, "usage", CardSection::Body)
}

/// `/rewind` 选中最新 `/usage` 卡片（只删卡片，不动消息与文件）。
pub(super) fn select_usage(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let (message_id, _) = latest_usage(&target.lx.usage_cards)?;
    let message_id = message_id.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: message_id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: RewindTargetKind::Usage,
    });
    target.lx.chat.follow_bottom = true;
    target.lx.rewind.center_target = Some(message_id);
    Some(())
}

/// `/rewind` 确认删除 `/usage` 卡片：冻结消息 id 与 revision，入队 `DeleteUsageCard`。
pub(super) fn apply_usage_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            crate::app::state::InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("usage-rewind-op");
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state
        .effects
        .push(Effect::DeleteUsageCard(UsageDeleteRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            message_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        }));
    true
}

/// 判断某入口是否允许 `/usage`。
#[allow(dead_code)]
pub(crate) fn entry_supports_usage(entry: LxEntry) -> bool {
    entry.uses_local_chat()
}
