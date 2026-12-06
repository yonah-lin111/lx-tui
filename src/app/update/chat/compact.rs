//! `/compact` 的状态转换：空闲检查、冻结请求、回执处理与撤销。
//!
//! 只改纯状态并入队 `Effect`：摘要请求、DB 事务与视图重载都在事件层执行。
//! - 忙碌（流式回复 / 工具执行 / 已有压缩在跑）时立即拒绝，不中断当前任务；
//! - 成功后回填检查点列表与模型名；失败**不改**任何持久化状态与折叠状态；
//! - `/rewind` 对 compact 只切上下文指针，不触碰文件 scope。

use crate::app::effects::{CompactRequest, Effect};
use crate::app::state::{AppState, CompactNoticeView, InputHintLevel, RequestState};
use crate::db::chat::CompactCheckpoint;
use crate::tiling::PaneId;
use crate::ui::text;

use super::{refresh_lx_status, show_lx_hint};

/// `/compact` 采纳：空闲检查 → 冻结请求 → 入队效应。
///
/// 返回是否产生状态变化（拒绝也算已处理，避免命令文本落进草稿）。
pub fn compact_command(state: &mut AppState, pane: PaneId) -> bool {
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    // 只允许空闲时压缩：流中/等待工具/运行中 shell/待生效队列/已在压缩都拒绝，不打断当前任务。
    if !matches!(target.lx.chat.request, RequestState::Idle)
        || target.lx.compact.is_running()
        || target.lx.chat.has_running_shell()
        || !target.lx.pending_actions.is_empty()
    {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_COMPACT_BUSY);
        return true;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_COMPACT_NO_SESSION,
        );
        return true;
    };
    // 会话级忙碌检查：同一会话可能被多个 pane 共享，别的 pane 在跑轮次/压缩时
    // 提交会推进 revision，让本次压缩在 commit 阶段失败。
    let session_busy = state.all_pane_ids().into_iter().any(|other| {
        state.pane_anywhere(other).is_some_and(|pane_state| {
            pane_state.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                && (pane_state.lx.chat.request.is_busy()
                    || pane_state.lx.compact.is_running()
                    || pane_state.lx.chat.has_running_shell()
                    || !pane_state.lx.pending_actions.is_empty())
        })
    });
    if session_busy {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_COMPACT_BUSY);
        return true;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    // 模型：与下一轮聊天同一解析口径（窗格选择优先，回退配置默认）。
    let Some(selection) = target.lx.chat.effective_selection(&state.models) else {
        show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
        return true;
    };
    let Some(frozen) = crate::app::state::FrozenModel::resolve(&state.models, &selection) else {
        show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
        return true;
    };
    let model_label = state
        .models
        .model_display_name(&frozen.provider, &frozen.model);
    let base_checkpoint_id = target.lx.compact.active().map(|item| item.id.clone());
    let expected_revision = target.lx.chat.revision;
    let operation_id = crate::db::new_external_id("compact-op");
    // 计时起点与幂等键一起冻结：输入框上方那一行据此显示「压缩中 + 已耗时」。
    let started_at_ms = crate::db::now_ms();
    super::recap::cancel_pending_recap(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.compact.start(operation_id.clone(), started_at_ms);
    state.effects.push(Effect::ExecuteCompact(CompactRequest {
        pane,
        workspace,
        session_id,
        expected_revision,
        base_checkpoint_id,
        model: crate::db::chat::ModelSnapshot {
            provider: frozen.provider.clone(),
            model: frozen.model.clone(),
            variant: frozen.variant.clone(),
        },
        model_label,
        transport: frozen.transport.clone(),
        base_url: frozen.base_url.clone(),
        api_key: frozen.api_key.clone(),
        variant_params: frozen.variant_params.clone(),
        idle_timeout_ms: frozen.idle_timeout_ms,
        operation_id,
        kind: crate::db::chat::CompactKind::Compact,
        note: String::new(),
        report_header: None,
        report_changed_paths: Vec::new(),
        report_changed_total: 0,
    }));
    true
}

/// 压缩成功：回填检查点列表并展示实际模型名。
///
/// `checkpoints` 为 `None` 表示事务已提交但回填读库失败：只结束执行态并提示，
/// **不**用空列表覆盖现有视图（下一次会话重载会补齐）。
pub fn on_compact_finished(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    checkpoints: Option<Vec<CompactCheckpoint>>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 迟到回执：窗格已切到别的会话时不得覆盖。
    if target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    if let Some(checkpoints) = checkpoints {
        let views: Vec<CompactNoticeView> = checkpoints
            .iter()
            .map(CompactNoticeView::from_record)
            .collect();
        target.lx.compact.replace(views);
    }
    target.lx.compact.finish();
    let active = target.lx.compact.active().cloned();
    // 新检查点写入后 revision 前进：旧选中目标/撤销面板全部作废。
    target.lx.clear_rewind();
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Warning,
        &match active {
            Some(checkpoint) => {
                format!(
                    "{} model: {}",
                    text::LX_COMPACT_DONE,
                    checkpoint.model_label
                )
            }
            None => text::LX_COMPACT_DONE.to_string(),
        },
    );
    // 压缩后视图只显示摘要条目与其后消息：跟随底部重新计算几何。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.follow_bottom = true;
        target.lx.chat.suppressed_prompt_header = None;
        // 生效边界已推进：边界内旧轮次的用量不再代表当前上下文。
        target.lx.chat.recompute_context_tokens(&target.lx.compact);
    }
    refresh_lx_status(state, pane);
    true
}

/// 压缩没有可压缩的增量（成功后无写入）：只清执行态并提示。
pub fn on_compact_empty(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    target.lx.compact.finish();
    show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_COMPACT_EMPTY);
    true
}

/// 压缩失败：清执行态、保留全部历史与折叠状态、不写检查点。
pub fn on_compact_failed(state: &mut AppState, pane: PaneId, message: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.compact.finish();
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Error,
        format!("{} ({message})", text::LX_COMPACT_FAILED),
    );
    true
}

/// compact 撤销失败：清执行态与面板，保留检查点与消息，提示撤销失败（不是压缩失败）。
pub fn on_compact_revert_failed(state: &mut AppState, pane: PaneId, message: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.clear();
    if matches!(
        target.lx.slash,
        Some(crate::app::state::SlashPanel::Rewind(_))
    ) {
        target.lx.slash = None;
    }
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Error,
        format!("{} ({message})", text::LX_COMPACT_REWIND_FAILED),
    );
    refresh_lx_status(state, pane);
    true
}

/// compact 撤销成功：回填检查点列表并提示（不改草稿：没有可回填的用户原文）。
///
/// `checkpoints` 为 `None` 表示撤销已提交但回填读库失败：本地移除目标检查点
/// （上下文指针必须立刻回退，不能继续使用已撤销的摘要），下一次重载补齐列表。
pub fn on_compact_reverted(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    reverted_checkpoint: Option<&str>,
    checkpoints: Option<Vec<CompactCheckpoint>>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    match checkpoints {
        Some(checkpoints) => {
            let views: Vec<CompactNoticeView> = checkpoints
                .iter()
                .map(CompactNoticeView::from_record)
                .collect();
            target.lx.compact.replace(views);
        }
        None => {
            if let Some(checkpoint_id) = reverted_checkpoint {
                target.lx.compact.mark_reverted(checkpoint_id);
            }
        }
    }
    // 边界回退：按新的生效检查点重算占用（撤销后恢复压缩前的最后一条回复）。
    target.lx.chat.recompute_context_tokens(&target.lx.compact);
    target.lx.chat.selected_compact = None;
    target.lx.rewind.clear();
    if matches!(
        target.lx.slash,
        Some(crate::app::state::SlashPanel::Rewind(_))
    ) {
        target.lx.slash = None;
    }
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Warning,
        text::LX_COMPACT_REWOUND,
    );
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.follow_bottom = true;
    }
    // 同会话其它窗格的检查点选中态随删除失效；已选中的 rewind 目标同样作废。
    for other in state.all_pane_ids() {
        if other == pane {
            continue;
        }
        if let Some(other_target) = state.pane_mut_anywhere(other)
            && other_target.lx.chat.session_id.as_deref() == Some(session_id)
        {
            other_target.lx.chat.selected_compact = None;
            if other_target.lx.rewind.selected.is_some() {
                other_target.lx.rewind.clear();
                if matches!(
                    other_target.lx.slash,
                    Some(crate::app::state::SlashPanel::Rewind(_))
                ) {
                    other_target.lx.slash = None;
                }
            }
        }
    }
    refresh_lx_status(state, pane);
    true
}

/// 会话重载/切换时替换检查点列表（保留仍存在的展开状态）。
pub fn set_checkpoints(
    state: &mut AppState,
    pane: PaneId,
    checkpoints: &[CompactCheckpoint],
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let views: Vec<CompactNoticeView> = checkpoints
        .iter()
        .map(CompactNoticeView::from_record)
        .collect();
    if target.lx.compact.checkpoints == views {
        return false;
    }
    target.lx.compact.replace(views);
    // 会话加载时检查点晚于消息到达：此处按生效边界重算，避免压缩前的高占用残留。
    target.lx.chat.recompute_context_tokens(&target.lx.compact);
    refresh_lx_status(state, pane);
    true
}

/// 切换检查点条目的展开状态（`Enter`/点击；默认折叠）。
pub fn toggle_checkpoint(state: &mut AppState, pane: PaneId, checkpoint_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if !target
        .lx
        .compact
        .checkpoints
        .iter()
        .any(|item| item.id == checkpoint_id)
    {
        return false;
    }
    super::pin_lx_viewport(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.compact.toggle(checkpoint_id);
    true
}
