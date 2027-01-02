//! 系统事件（compact 检查点 / 模型切换 / recap）撤销目标选中与动作提交。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, InputHintLevel, RewindAction, RewindExecution, RewindTarget, SnapshotState,
};
use crate::tiling::PaneId;
use crate::ui::text;

use super::show_lx_hint;

/// 最新一条 recap（按挂接消息的 sequence 排序）。
pub(super) fn latest_recap(
    recap: &crate::app::state::lx::LxRecap,
) -> Option<(&String, &crate::app::state::lx::MessageRecapView)> {
    recap
        .entries
        .iter()
        .max_by_key(|(_, value)| value.end_sequence)
}

/// 选中最新模型切换条目（只回滚模型，不碰消息与文件）。
/// 提取最近一条可独立撤销的旧式无锚点模型切换记录（锚定记录随宿主轮整轮撤销，不参与独立撤销）。
pub(super) fn latest_legacy_model_switch(
    switches: &[crate::app::state::ModelSwitchNoticeView],
) -> Option<&crate::app::state::ModelSwitchNoticeView> {
    switches
        .iter()
        .rev()
        .find(|switch| switch.after_user_sequence.is_none())
}

pub(super) fn select_model_switch(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let switch = latest_legacy_model_switch(&target.lx.model_switch.switches)?;
    let switch_id = switch.id.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: switch_id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::ModelSwitch,
    });
    target.lx.rewind.panel = None;
    target.lx.rewind.center_target = Some(switch_id);
    Some(())
}

/// 选中最新 recap 条目（只删回顾，不碰消息与文件）。
pub(super) fn select_recap(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let (message_id, _) = latest_recap(&target.lx.recap)?;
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
        kind: crate::app::state::RewindTargetKind::Recap,
    });
    target.lx.rewind.panel = None;
    target.lx.rewind.center_target = Some(message_id);
    Some(())
}

/// 选中最近的 compact 检查点：只冻结检查点 id 与 revision，不请求文件预检。
pub(super) fn select_compact(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    // 自动压缩检查点不可撤销；只有最新 active 且为手动压缩时才作为目标。
    let checkpoint = target.lx.compact.rewindable()?.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    // compact 撤销不涉及文件：快照状态固定为"无文件动作可用"的已知空。
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: checkpoint.id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::Compact,
    });
    target.lx.rewind.panel = None;
    target.lx.rewind.center_target = Some(checkpoint.id);
    Some(())
}

/// compact 撤销执行：冻结检查点 id 与 revision，入队 `RevertCompact`。
pub(super) fn apply_compact_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("compact-rewind-op");
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action: RewindAction::RestoreCompact,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state.effects.push(Effect::RevertCompact(
        crate::app::effects::CompactRevertRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            checkpoint_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// 模型切换撤销执行：冻结切换 id 与 revision，入队 `RevertModelSwitch`。
pub(super) fn apply_model_switch_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("model-rewind-op");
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
    state.effects.push(Effect::RevertModelSwitch(
        crate::app::effects::ModelSwitchRevertRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            switch_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// recap 撤销执行：冻结消息 id 与 revision，入队 `DeleteRecap`。
pub(super) fn apply_recap_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("recap-rewind-op");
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
    state.effects.push(Effect::DeleteRecap(
        crate::app::effects::RecapDeleteRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            message_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// 选中最新已完成的 `You run command`（用户 `!cmd`）记录：无文件快照，只提供删除记录与取消。
pub(super) fn select_user_shell(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
) -> Option<()> {
    let target = state.pane_mut_anywhere(pane)?;
    let message = target.lx.chat.messages.iter().rev().find(|message| {
        message.is_user_shell()
            && message
                .shell
                .as_ref()
                .is_some_and(|shell| !shell.is_running())
    })?;
    let message_id = message.id.clone();
    let expected_revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    target.lx.rewind.armed_at = None;
    target.lx.rewind.panel = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: message_id.clone(),
        expected_revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::UserShell,
    });
    target.lx.rewind.center_target = Some(message_id);
    Some(())
}

/// `You run command` 撤销执行：冻结消息 id 与 revision，入队 `DeleteUserShell`。
pub(super) fn apply_user_shell_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("shell-rewind-op");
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
    state.effects.push(Effect::DeleteUserShell(
        crate::app::effects::UserShellDeleteRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            message_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}
