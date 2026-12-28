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
    // 模型：优先 `compactSummary`，回退 `defaultModel`，再回退当前窗格生效模型。
    let session_fallback = target.lx.chat.effective_selection(&state.models);
    let Some(frozen) = state
        .models
        .resolve_compact_model(session_fallback.as_ref())
    else {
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
    // 压缩开始时即移除待答异步提问，同时暂存原题（失败/空增量自动还原，成功后挂到检查点供 /rewind 恢复）。
    let mut cleared_asks: Vec<crate::app::state::AskState> = Vec::new();
    for target_pane in state.all_pane_ids() {
        if let Some(pane_state) = state.pane_mut_anywhere(target_pane)
            && pane_state.lx.chat.session_id.as_deref() == Some(session_id.as_str())
        {
            for ask in crate::event::chat::ask_async::take_for_compact_in_pane(pane_state) {
                if !cleared_asks
                    .iter()
                    .any(|existing| existing.call_id == ask.call_id)
                {
                    cleared_asks.push(ask);
                }
            }
            crate::app::update::mark_pane_layout_dirty(state, target_pane);
        }
    }
    let cleared_call_ids: Vec<String> = cleared_asks.iter().map(|a| a.call_id.clone()).collect();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.compact_pending_cleared_asks = cleared_asks;
    }
    for call_id in cleared_call_ids {
        state.effects.push(Effect::DismissAsyncAsk {
            pane,
            session_id: Some(session_id.clone()),
            call_id,
        });
    }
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
    let prev_active_id = target.lx.compact.active().map(|cp| cp.id.clone());
    let has_checkpoints = checkpoints.is_some();
    if let Some(checkpoints) = checkpoints {
        let views = merge_with_preserved_ephemeral(&checkpoints, &target.lx.compact.checkpoints);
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
            Some(ref checkpoint) => {
                format!(
                    "{} model: {}",
                    text::LX_COMPACT_DONE,
                    checkpoint.model_label
                )
            }
            None => text::LX_COMPACT_DONE.to_string(),
        },
    );
    // 压缩后视图只显示摘要条目与其后消息：跟随底部重新计算几何，并把本次清空的异步提问挂到新检查点 ID。
    let mut newly_cleared: Vec<crate::app::state::AskState> = Vec::new();
    for target_pane in state.all_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(target_pane)
            && target.lx.chat.session_id.as_deref() == Some(session_id)
        {
            for ask in crate::event::chat::ask_async::take_for_compact_in_pane(target) {
                if !newly_cleared
                    .iter()
                    .any(|existing| existing.call_id == ask.call_id)
                {
                    newly_cleared.push(ask);
                }
            }
            if target_pane == pane {
                target.lx.chat.follow_bottom = true;
                target.lx.chat.suppressed_prompt_header = None;
                // 生效边界已推进：边界内旧轮次的用量不再代表当前上下文。
                target.lx.chat.recompute_context_tokens(&target.lx.compact);
            }
            crate::app::update::mark_pane_layout_dirty(state, target_pane);
        }
    }
    let dismiss_ids: Vec<String> = newly_cleared.iter().map(|a| a.call_id.clone()).collect();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let mut combined = std::mem::take(&mut target.lx.compact_pending_cleared_asks);
        for ask in newly_cleared {
            if !combined
                .iter()
                .any(|existing| existing.call_id == ask.call_id)
            {
                combined.push(ask);
            }
        }
        if !combined.is_empty()
            && has_checkpoints
            && let Some(cp_id) = active.as_ref().map(|cp| cp.id.clone())
            && prev_active_id.as_deref() != Some(cp_id.as_str())
        {
            target
                .lx
                .compact_cleared_asks_by_checkpoint
                .insert(cp_id, combined);
        }
    }
    for call_id in dismiss_ids {
        state.effects.push(Effect::DismissAsyncAsk {
            pane,
            session_id: Some(session_id.to_string()),
            call_id,
        });
    }
    refresh_lx_status(state, pane);
    true
}

/// 压缩没有可压缩的增量（成功后无写入）：只清执行态、还原压缩前暂存的异步提问并提示。
pub fn on_compact_empty(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    target.lx.compact.finish();
    let stashed = std::mem::take(&mut target.lx.compact_pending_cleared_asks);
    if !stashed.is_empty() {
        crate::event::chat::ask_async::restore_asks_to_session(state, pane, session_id, stashed);
    }
    show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_COMPACT_EMPTY);
    true
}

/// 压缩失败：清执行态、还原压缩前暂存的异步提问、保留全部历史与折叠状态、不写检查点。
pub fn on_compact_failed(state: &mut AppState, pane: PaneId, message: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.compact.finish();
    let session_id = target.lx.chat.session_id.clone();
    let stashed = std::mem::take(&mut target.lx.compact_pending_cleared_asks);
    if let Some(sid) = session_id
        && !stashed.is_empty()
    {
        crate::event::chat::ask_async::restore_asks_to_session(state, pane, &sid, stashed);
    }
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
    let resolved_reverted_id = reverted_checkpoint
        .map(str::to_string)
        .or_else(|| {
            target
                .lx
                .rewind
                .executing
                .as_ref()
                .map(|exec| exec.target.user_message_id.clone())
        })
        .or_else(|| target.lx.compact.active().map(|cp| cp.id.clone()));
    match checkpoints {
        Some(checkpoints) => {
            let views =
                merge_with_preserved_ephemeral(&checkpoints, &target.lx.compact.checkpoints);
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
    // 撤销压缩检查点时，恢复该次压缩清空的未答异步提问（同步本端与 Daemon）。
    let restored_asks = resolved_reverted_id.as_deref().and_then(|cp_id| {
        state.all_pane_ids().into_iter().find_map(|p| {
            state
                .pane_mut_anywhere(p)
                .filter(|t| t.lx.chat.session_id.as_deref() == Some(session_id))
                .and_then(|t| t.lx.compact_cleared_asks_by_checkpoint.remove(cp_id))
        })
    });
    if let Some(asks) = restored_asks
        && !asks.is_empty()
    {
        crate::event::chat::ask_async::restore_asks_to_session(state, pane, session_id, asks);
    }
    // 同会话其它窗格的检查点选中态随删除失效；已选中的 rewind 目标同样作废。
    for other in state.all_pane_ids() {
        if other == pane {
            continue;
        }
        if let Some(other_target) = state.pane_mut_anywhere(other)
            && other_target.lx.chat.session_id.as_deref() == Some(session_id)
            && other_target.lx.rewind.selected.is_some()
        {
            other_target.lx.rewind.clear();
            if matches!(
                other_target.lx.slash,
                Some(crate::app::state::SlashPanel::Rewind(_))
            ) {
                other_target.lx.slash = None;
            }
        }
    }
    refresh_lx_status(state, pane);
    true
}

/// 会话重载/切换时替换检查点列表（保留仍存在的展开状态）。
/// 合并 DB 持久化检查点与既有派生/临时卡片（`ContextTrimmed`、`AutoInTurn`），供同会话刷新共用。
fn merge_with_preserved_ephemeral(
    checkpoints: &[CompactCheckpoint],
    existing: &[CompactNoticeView],
) -> Vec<CompactNoticeView> {
    let mut views: Vec<CompactNoticeView> = checkpoints
        .iter()
        .map(CompactNoticeView::from_record)
        .collect();
    for item in existing {
        if item.is_derived_or_ephemeral() && !views.iter().any(|v| v.id == item.id) {
            views.push(item.clone());
        }
    }
    views.sort_by(|a, b| {
        a.sequence
            .cmp(&b.sequence)
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    views
}

/// 刷新会话检查点列表（会话加载/切换/压缩后同步）；保留已有派生的轻量清理与轮内临时卡片。
pub fn set_checkpoints(
    state: &mut AppState,
    pane: PaneId,
    checkpoints: &[CompactCheckpoint],
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let views = merge_with_preserved_ephemeral(checkpoints, &target.lx.compact.checkpoints);
    if target.lx.compact.checkpoints == views {
        return false;
    }
    target.lx.compact.replace(views);
    // 会话加载时检查点晚于消息到达：此处按生效边界重算，避免压缩前的高占用残留。
    target.lx.chat.recompute_context_tokens(&target.lx.compact);
    refresh_lx_status(state, pane);
    true
}

/// 会话完整加载时同步检查点与从工具调用记录推导的 `Context trimmed` 卡片。
pub fn set_checkpoints_with_trims(
    state: &mut AppState,
    pane: PaneId,
    checkpoints: &[CompactCheckpoint],
    trimmed: Vec<CompactNoticeView>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let mut views: Vec<CompactNoticeView> = checkpoints
        .iter()
        .map(CompactNoticeView::from_record)
        .collect();
    for trim in trimmed {
        if !views.iter().any(|v| v.id == trim.id) {
            views.push(trim);
        }
    }
    // 同会话重载时保留当前内存态 `AutoInTurn` 卡片，避免轮次结束后刚弹出的卡片瞬时消失。
    for existing in &target.lx.compact.checkpoints {
        if matches!(
            existing.kind,
            crate::app::state::CompactNoticeKind::AutoInTurn
        ) && !existing.active
            && !views.iter().any(|v| v.id == existing.id)
        {
            views.push(existing.clone());
        }
    }
    views.sort_by(|a, b| {
        a.sequence
            .cmp(&b.sequence)
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    if target.lx.compact.checkpoints == views {
        return false;
    }
    target.lx.compact.replace(views);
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
