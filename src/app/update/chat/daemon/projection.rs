//! Daemon 实时状态到窗格消息、审批/提问与工具视图的纯投影辅助函数。

use std::time::Instant;

use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, Pane, RequestKey, RequestState,
    SlashPanel, ToolCallView, ToolStatus,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::events::PartKind;
use crate::daemon::{AttentionPrompt, LiveToolSnapshot, LiveTurnSnapshot};
use crate::tiling::PaneId;

/// 将 Daemon 的 `AttentionPrompt` 投影为本地窗格的审批卡或 `ask` 提问面板（按 `request_id` 去重）。
pub(super) fn project_attention_to_pane(
    target: &mut Pane,
    pane: PaneId,
    session_id: &str,
    generation: u64,
    request_id: &str,
    prompt: &AttentionPrompt,
) {
    let key = RequestKey {
        pane,
        session: session_id.to_string(),
        generation,
    };
    match prompt {
        AttentionPrompt::SandboxApproval {
            command_preview,
            reason,
            cwd,
        } => {
            if target
                .lx
                .approvals
                .iter()
                .any(|item| item.call_id == request_id)
            {
                return;
            }
            let approval = crate::app::state::ApprovalState::new(
                key,
                request_id.to_string(),
                crate::chat::sandbox::SandboxApprovalRequest {
                    kind: crate::chat::sandbox::SandboxApprovalKind::Rule,
                    command: command_preview.clone(),
                    from_cwd: None,
                    cwd: cwd.clone(),
                    justification: reason.clone(),
                    prefix_rule: None,
                    additional: None,
                    denial_excerpt: None,
                    source: None,
                },
            );
            target.lx.approvals.push_back(approval);
        }
        AttentionPrompt::AskUser {
            questions,
            required,
            source,
            question,
            options,
            allow_custom: _,
        } => {
            let already = target
                .lx
                .ask
                .as_ref()
                .is_some_and(|a| a.call_id == request_id)
                || target.lx.ask_queue.iter().any(|a| a.call_id == request_id);
            if already {
                return;
            }
            let ask_questions = if !questions.is_empty() {
                questions.clone()
            } else {
                let opts: Vec<crate::chat::tools::ask::AskOption> = options
                    .iter()
                    .map(|label| crate::chat::tools::ask::AskOption {
                        label: label.clone(),
                        description: String::new(),
                        preview: None,
                    })
                    .collect();
                vec![crate::chat::tools::ask::AskQuestion {
                    id: request_id.to_string(),
                    header: "Question".into(),
                    question: question.clone(),
                    multi_select: false,
                    options: opts,
                }]
            };
            let mut ask =
                crate::app::state::AskState::new(key, request_id.to_string(), ask_questions);
            if !required.is_empty() {
                ask = ask.with_required(required.clone());
            }
            if let Some(src) = source.as_deref().filter(|s| !s.trim().is_empty()) {
                ask = ask.with_source(src);
            }
            let editor_width = target
                .lx
                .input_width()
                .saturating_add(crate::tiling::LX_INPUT_PREFIX)
                .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
                .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
                .max(1);
            ask.resize_editor(editor_width, crate::tiling::LX_ASK_EDITOR_ROWS);
            if matches!(target.lx.slash, Some(SlashPanel::Stop(_))) {
                target.lx.slash = None;
            }
            target.lx.push_ask(ask);
        }
    }
}

/// 将一条 Daemon 推送/快照中的异步提问投影到指定窗格（幂等去重，不抢占当前面板）。
pub(super) fn project_async_ask_to_pane(
    target: &mut Pane,
    pane: PaneId,
    session_id: &str,
    generation: u64,
    call_id: &str,
    questions: &[crate::chat::tools::ask::AskQuestion],
) -> bool {
    let already = target
        .lx
        .ask
        .as_ref()
        .is_some_and(|a| a.async_mode && a.call_id == call_id)
        || target.lx.async_asks.iter().any(|a| a.call_id == call_id);
    if already {
        return false;
    }
    let key = RequestKey {
        pane,
        session: session_id.to_string(),
        generation,
    };
    let mut ask =
        crate::app::state::AskState::new_async(key, call_id.to_string(), questions.to_vec());
    let editor_width = target
        .lx
        .input_width()
        .saturating_add(crate::tiling::LX_INPUT_PREFIX)
        .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
        .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
        .max(1);
    ask.resize_editor(editor_width, crate::tiling::LX_ASK_EDITOR_ROWS);
    target.lx.push_async_ask(ask).is_ok()
}

/// 按 Daemon `/snapshot` 返回的 `pending_async_asks` 全量对账指定窗格的异步待答队列：
/// 移除快照中已不存在的过期项，并补齐缺失项。
pub(super) fn sync_pending_async_asks_to_pane(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    pending: &[crate::daemon::protocol::PendingAsyncAskSnapshot],
) -> bool {
    let mut changed = false;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            return false;
        }
        let mut stale_ids = Vec::new();
        if let Some(active) = target.lx.ask.as_ref()
            && active.async_mode
            && !pending.iter().any(|item| item.call_id == active.call_id)
        {
            stale_ids.push(active.call_id.clone());
        }
        for queued in &target.lx.async_asks {
            if !pending.iter().any(|item| item.call_id == queued.call_id)
                && !stale_ids.iter().any(|id| id == &queued.call_id)
            {
                stale_ids.push(queued.call_id.clone());
            }
        }
        for cid in stale_ids {
            changed |= crate::event::chat::ask_async::apply_resolved_to_pane(target, &cid, None);
        }
        for item in pending {
            changed |= project_async_ask_to_pane(
                target,
                pane,
                session_id,
                item.generation,
                &item.call_id,
                &item.questions,
            );
        }
    }
    if changed {
        crate::app::update::mark_pane_layout_dirty(state, pane);
        super::super::refresh_lx_status(state, pane);
    }
    changed
}

/// 确保本轮 `user` 与 `assistant` 消息严格按时间线顺序排列（`user` 恒在 `assistant` 之前），
/// 防止 `TurnSubmitted` / `PartDelta` 先于快照到达时把用户消息追加到助手消息下方。
#[allow(clippy::too_many_arguments)]
pub(super) fn ensure_turn_messages_ordered<'a>(
    messages: &'a mut Vec<ChatMessageView>,
    user_message_id: &str,
    user_text: &str,
    user_attachments: &[crate::db::chat::MessageAttachmentMeta],
    subagent_report_json: Option<&str>,
    turn_context: Option<&str>,
    assistant_id: &str,
    assistant_sequence: i64,
    model_label: Option<String>,
) -> &'a mut ChatMessageView {
    let asst_seq = if assistant_sequence > 0 {
        assistant_sequence
    } else {
        messages
            .iter()
            .filter(|m| m.id != assistant_id && m.id != user_message_id)
            .map(|m| m.sequence)
            .max()
            .map(|s| s + 2)
            .unwrap_or(1)
    };
    let user_seq = asst_seq.saturating_sub(1);
    let parsed_reports = subagent_report_json
        .map(crate::chat::agent::reports_from_json)
        .unwrap_or_default();

    if !user_message_id.is_empty() {
        if let Some(existing_user) = messages.iter_mut().find(|m| m.id == user_message_id) {
            existing_user.sequence = user_seq;
            if existing_user.attachments.is_empty() && !user_attachments.is_empty() {
                existing_user.attachments = user_attachments.to_vec();
            }
            if existing_user.reports.is_empty() && !parsed_reports.is_empty() {
                existing_user.reports = parsed_reports;
            }
            if existing_user.turn_context.is_none()
                && let Some(ctx) = turn_context.filter(|text| !text.trim().is_empty())
            {
                existing_user.turn_context = Some(ctx.to_string());
            }
        } else {
            let mut user_msg =
                user_message_view(user_message_id.to_string(), user_seq, user_text.to_string());
            user_msg.attachments = user_attachments.to_vec();
            user_msg.reports = parsed_reports;
            user_msg.turn_context = turn_context
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string);
            if let Some(asst_idx) = messages.iter().position(|m| m.id == assistant_id) {
                messages.insert(asst_idx, user_msg);
            } else {
                messages.push(user_msg);
            }
        }
    }

    if let Some(existing_asst) = messages.iter_mut().find(|m| m.id == assistant_id) {
        existing_asst.sequence = asst_seq;
        if existing_asst.model_label.is_none() && model_label.is_some() {
            existing_asst.model_label = model_label;
        }
    } else {
        let turn_index = messages.last().map(|m| m.turn_index).unwrap_or(0);
        messages.push(ChatMessageView {
            id: assistant_id.to_string(),
            sequence: asst_seq,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index,
            shell: None,
            steps: Vec::new(),
            model_label,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
    }

    messages.sort_by_key(|m| (m.sequence, if m.role == "user" { 0u8 } else { 1u8 }));
    let idx = messages
        .iter()
        .position(|m| m.id == assistant_id)
        .unwrap_or_else(|| messages.len().saturating_sub(1));
    &mut messages[idx]
}

/// 当后续正文或工具步骤开始时，自动封闭其前面尚未标记完成时刻的思考块（避免 `○ Thinking` 永久空心）。
pub(super) fn close_prior_open_reasoning(
    steps: &mut [AssistantStepView],
    before_position: i64,
    now_ms: i64,
) {
    for step in steps.iter_mut() {
        if let AssistantStepView::Part { position, part } = step
            && *position < before_position
            && part.kind == PartKind::Reasoning
            && part.completed_at_ms.is_none()
        {
            part.completed_at_ms = Some(part.ended_at_ms.unwrap_or(now_ms));
        }
    }
}

pub(super) fn ensure_streaming_assistant_message<'a>(
    messages: &'a mut Vec<ChatMessageView>,
    assistant_id: &str,
    sequence: i64,
    model_label: Option<String>,
) -> &'a mut ChatMessageView {
    if let Some(pos) = messages.iter().position(|m| m.id == assistant_id) {
        return &mut messages[pos];
    }
    let next_seq = messages
        .last()
        .map(|m| m.sequence + 1)
        .unwrap_or(sequence.max(0));
    let turn_index = messages.last().map(|m| m.turn_index).unwrap_or(0);
    messages.push(ChatMessageView {
        id: assistant_id.to_string(),
        sequence: next_seq,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    });
    let idx = messages.len().saturating_sub(1);
    &mut messages[idx]
}

fn user_message_view(id: String, sequence: i64, text: String) -> ChatMessageView {
    ChatMessageView {
        id,
        sequence: sequence.max(0),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: text,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

pub(super) fn live_tool_to_view(tool: &LiveToolSnapshot) -> ToolCallView {
    let mut status = match tool.status.as_str() {
        "input_streaming" => ToolStatus::InputStreaming,
        other => ToolStatus::from_stored(other).unwrap_or(ToolStatus::Running),
    };
    let detail = (status != ToolStatus::InputStreaming)
        .then(|| {
            super::super::view::derive_tool_detail(
                &tool.name,
                &tool.arguments_json,
                tool.result_json.as_deref(),
                &mut status,
            )
        })
        .flatten();
    let summary = crate::app::state::ToolSummary::from_arguments(&tool.arguments_json)
        .absorb_result_json(tool.result_json.as_deref());
    let error = if status == ToolStatus::Completed {
        None
    } else {
        tool.error.clone()
    };
    ToolCallView {
        call_id: tool.call_id.clone(),
        name: tool.name.clone(),
        position: tool.position,
        arguments_json: tool.arguments_json.clone(),
        status,
        summary: (!summary.is_empty()).then_some(Box::new(summary)),
        error,
        result_json: tool.result_json.clone(),
        detail: detail.map(Box::new),
        model_output: None,
    }
}

/// 幂等合并 Daemon 投递的锚定模型更新投影（保留已有展开状态，按 `sequence` 升序）。
pub(super) fn merge_model_switch_projection(
    target: &mut crate::app::state::Pane,
    record: Option<&crate::db::chat::ModelSwitchRecord>,
) {
    let Some(sw) = record else {
        return;
    };
    let view = crate::app::state::ModelSwitchNoticeView::from_record(sw);
    if let Some(existing) = target
        .lx
        .model_switch
        .switches
        .iter_mut()
        .find(|item| item.id == view.id)
    {
        *existing = view;
    } else {
        target.lx.model_switch.switches.push(view);
        target
            .lx
            .model_switch
            .switches
            .sort_by_key(|item| item.sequence);
    }
}

/// 将 Daemon 返回的 [`LiveTurnSnapshot`] 挂载到指定窗格（用于 `/resume` 切入运行中会话或重连水合）。
pub fn attach_live_turn_snapshot(
    state: &mut AppState,
    pane: PaneId,
    live: &LiveTurnSnapshot,
) -> bool {
    let model_label = live
        .model
        .as_ref()
        .map(|m| state.models.model_display_name(&m.provider, &m.model));
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(live.session_id.as_str()) {
        return false;
    }
    let key = RequestKey {
        pane,
        session: live.session_id.clone(),
        generation: live.generation,
    };
    target.lx.chat.request = RequestState::Streaming {
        key,
        assistant_id: live.assistant_message_id.clone(),
    };
    target.lx.chat.status.streaming = true;
    target.lx.chat.pending_lazy_load = false;
    target.lx.chat.turn_started_at_ms = Some(live.started_at_ms);
    target.lx.chat.turn_elapsed_ms = None;
    target.lx.chat.reset_loading_display();
    target.lx.chat.main_stopped = false;
    target.lx.chat.clear_retry();
    if let Some(context_tokens) = live.context_tokens {
        target.lx.chat.context_tokens = Some(context_tokens);
        target.lx.chat.context_usage =
            live.context_usage
                .unwrap_or(crate::db::chat::ContextUsageView {
                    input: Some(context_tokens),
                    output: None,
                    estimate: None,
                });
    }
    if target.lx.chat.session_title.is_none() && !live.title.trim().is_empty() {
        target.lx.chat.session_title = Some(live.title.clone());
    }

    // 重连水合：若此前分段已切换，封口仍停在 streaming 态的旧助手消息。
    for prior in target.lx.chat.messages.iter_mut() {
        if prior.role == "assistant"
            && prior.status == "streaming"
            && prior.id != live.assistant_message_id
        {
            close_prior_open_reasoning(&mut prior.steps, i64::MAX, live.started_at_ms);
            prior.status = "complete".into();
            prior.error_code = None;
        }
    }
    if live.is_steered && !live.user_message_id.is_empty() {
        target
            .lx
            .chat
            .mark_steered_user_message(&live.user_message_id);
    }
    merge_model_switch_projection(target, live.model_switch.as_ref());
    let msg = ensure_turn_messages_ordered(
        &mut target.lx.chat.messages,
        &live.user_message_id,
        &live.user_text,
        &live.user_attachments,
        live.subagent_report_json.as_deref(),
        live.turn_context.as_deref(),
        &live.assistant_message_id,
        live.assistant_sequence,
        model_label,
    );
    // 合并而非清空：保护本地已通过 SSE 收到的更长增量，防止迟到旧快照回滚正文/工具。
    for part in &live.parts {
        let kind = if part.kind == "reasoning" {
            PartKind::Reasoning
        } else {
            PartKind::Text
        };
        if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::Part { position, part: p }
                if *position == part.position && p.kind == kind =>
            {
                Some(p)
            }
            _ => None,
        }) {
            if part.content.len() >= existing.content.len() {
                existing.content = part.content.clone();
            }
            if existing.started_at_ms.is_none() {
                existing.started_at_ms = part.started_at_ms;
            }
            if part.ended_at_ms.is_some() {
                existing.ended_at_ms = part.ended_at_ms;
            }
            if part.completed_at_ms.is_some() {
                existing.completed_at_ms = part.completed_at_ms;
            }
        } else {
            msg.steps.push(AssistantStepView::Part {
                position: part.position,
                part: ChatPartView {
                    kind,
                    content: part.content.clone(),
                    provider_metadata_json: None,
                    started_at_ms: part.started_at_ms,
                    ended_at_ms: part.ended_at_ms,
                    completed_at_ms: part.completed_at_ms,
                },
            });
        }
    }
    for tool in &live.tools {
        let view = live_tool_to_view(tool);
        if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::Tool { call, .. } if call.call_id == tool.call_id => Some(call),
            _ => None,
        }) {
            *existing = view;
        } else {
            msg.steps.push(AssistantStepView::Tool {
                position: tool.position,
                call: view,
            });
        }
    }
    for inj in &live.context_injections {
        msg.upsert_context_injection(inj.position, inj.id.clone(), inj.content.clone());
    }
    msg.steps.sort_by_key(AssistantStepView::position);
    // 先还原消息与步骤，再合并本执行期已提交的锚定清理卡片（按 ID 幂等去重）。
    for notice in &live.trim_notices {
        target.lx.compact.upsert_in_order(notice.clone());
    }
    // 投影在途待决审批/提问到当前窗格，确保中途接入的终端可直接协同放行。
    for (request_id, prompt) in &live.pending_attentions {
        project_attention_to_pane(
            target,
            pane,
            &live.session_id,
            live.generation,
            request_id,
            prompt,
        );
    }
    // 同步运行中轮次的实时工作模式、绑定文档与待审提案（防止中途挂载终端显示陈旧的 build/plan 标签）。
    // 同 epoch 下若模式冲突，不按到达顺序盲目覆盖，转为请求权威同步。
    let mut needs_mode_sync = false;
    if live.work_mode_epoch > target.lx.work_mode_epoch
        || (live.work_mode_epoch == target.lx.work_mode_epoch
            && live.work_mode == target.lx.work_mode)
    {
        target.lx.work_mode = live.work_mode;
        target.lx.work_mode_epoch = live.work_mode_epoch;
        target.lx.plan_bound_docs = live.plan_bound_docs.clone();
        target.lx.pending_build_review = live.pending_build_review.clone();
        if let Some(req) = live.pending_build_review.as_ref()
            && target.lx.slash.is_none()
            && target.lx.dismissed_build_review_id.as_deref() != Some(req.request_id.as_str())
        {
            let used_percent = target.lx.chat.context_used_percent();
            target.lx.slash = Some(SlashPanel::BuildReview(Box::new(
                crate::app::state::lx::work_mode::BuildReviewPanel::for_review_with_usage(
                    req.clone(),
                    used_percent,
                ),
            )));
        }
    } else if live.work_mode_epoch == target.lx.work_mode_epoch
        && live.work_mode != target.lx.work_mode
    {
        needs_mode_sync = true;
    }
    if needs_mode_sync {
        state
            .effects
            .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                session_id: live.session_id.clone(),
            });
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    super::super::refresh_lx_status(state, pane);
    true
}

/// 同步全局 Daemon 活跃态与本进程流中窗格到所有已打开的 `/resume` 历史面板。
pub(crate) fn sync_open_history_live_statuses(state: &mut AppState) -> bool {
    let local_busy = super::super::session::collect_local_busy_sessions(state);
    let daemon_active = state.daemon.active_sessions.clone();
    let mut changed = false;
    for pane in state.all_lx_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
        {
            changed |= panel.sync_live_statuses(&daemon_active, &local_busy);
        }
    }
    changed
}

pub(super) fn panes_bound_to_session(state: &AppState, session_id: &str) -> Vec<PaneId> {
    state
        .all_lx_pane_ids()
        .into_iter()
        .filter(|pane| {
            state
                .pane_anywhere(*pane)
                .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id))
        })
        .collect()
}

/// 将非侵入式提醒路由到当前活跃 `lx` 窗格的窗格内 toast（遵循 lx toast 归属规范）。
pub(super) fn show_active_lx_notice(state: &mut AppState, kind: ToastKind, message: String) {
    let focused_id = state.active_tab().layout.focus();
    let target_lx = state
        .pane_anywhere(focused_id)
        .filter(|p| p.view == crate::app::state::PaneView::Lx)
        .map(|_| focused_id)
        .or_else(|| {
            state.active_tab().layout.pane_ids().into_iter().find(|id| {
                state
                    .pane_anywhere(*id)
                    .is_some_and(|p| p.view == crate::app::state::PaneView::Lx)
            })
        });
    if let Some(pane) = target_lx {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(kind, message, Some(pane), Instant::now()),
        );
    } else {
        let anchor = Some(focused_id);
        crate::app::update::show_toast_at(
            state,
            anchor,
            Toast::new(kind, message, anchor, Instant::now()),
        );
    }
}

/// 解析本轮用户消息附件：Daemon 透传已准备附件时跳过草稿重解析（允许空文本+附件直接发送），
/// 本地发送路径则按草稿与 `@` 区间执行准备与模型图片能力校验。
pub(in crate::app::update::chat) fn resolve_turn_attachments(
    state: &mut AppState,
    pane: PaneId,
    workspace: &std::path::Path,
    draft: &str,
    mention_ranges: &[std::ops::Range<usize>],
    frozen: &crate::app::state::FrozenModel,
    prebuilt_attachments: Option<Vec<crate::db::chat::MessageAttachmentInput>>,
) -> Option<Vec<crate::db::chat::MessageAttachmentInput>> {
    if let Some(prebuilt) = prebuilt_attachments {
        let has_image = prebuilt
            .iter()
            .any(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image);
        if has_image && !frozen.supports_image_input {
            let msg = crate::ui::text::chat::image_error_message(
                &crate::platform::ImagePrepareError::ImageUnsupportedByModel,
            );
            super::super::show_lx_hint(
                state,
                pane,
                crate::app::state::InputHintLevel::Warning,
                msg,
            );
            return None;
        }
        return Some(prebuilt);
    }

    let fallback_root = state.workspace_cwd_for_pane(pane);
    let reference_root = crate::app::update::lx_mention_root_for_pane(state, pane)
        .or_else(|| fallback_root.clone())
        .unwrap_or_else(|| workspace.to_path_buf());
    let prepared =
        match crate::chat::prepare::prepare_user_message_with_fallback_and_spans_and_remote(
            &reference_root,
            fallback_root.as_deref().or(Some(workspace)),
            draft,
            &[],
            mention_ranges,
            Some(&state.remote_config),
        ) {
            Ok(prepared) => prepared,
            Err(err) => {
                let msg = crate::ui::text::chat::image_error_message(&err);
                super::super::show_lx_hint(
                    state,
                    pane,
                    crate::app::state::InputHintLevel::Warning,
                    msg,
                );
                return None;
            }
        };
    if !prepared.model_images.is_empty() && !frozen.supports_image_input {
        let msg = crate::ui::text::chat::image_error_message(
            &crate::platform::ImagePrepareError::ImageUnsupportedByModel,
        );
        super::super::show_lx_hint(state, pane, crate::app::state::InputHintLevel::Warning, msg);
        return None;
    }
    if let Some(notice) = prepared.skill_notices.first() {
        let message = match notice {
            crate::chat::prepare::SkillNotice::Truncated { name } => {
                crate::ui::text::skills::truncated(name)
            }
            crate::chat::prepare::SkillNotice::LoadFailed { name, reason } => {
                crate::ui::text::skills::read_failed(name, reason)
            }
        };
        super::super::show_lx_hint(
            state,
            pane,
            crate::app::state::InputHintLevel::Warning,
            message,
        );
    }
    Some(prepared.attachments)
}
