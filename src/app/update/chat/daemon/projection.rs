//! Daemon 实时状态到窗格消息、审批/提问与工具视图的纯投影辅助函数。

use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, Pane, RequestKey, ToolCallView, ToolStatus,
};
use crate::chat::events::PartKind;
use crate::daemon::{AttentionPrompt, LiveToolSnapshot};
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
            let opts: Vec<crate::chat::tools::ask::AskOption> = options
                .iter()
                .map(|label| crate::chat::tools::ask::AskOption {
                    label: label.clone(),
                    description: String::new(),
                    preview: None,
                })
                .collect();
            let q = crate::chat::tools::ask::AskQuestion {
                id: request_id.to_string(),
                header: "Question".into(),
                question: question.clone(),
                multi_select: false,
                options: opts,
            };
            target.lx.push_ask(crate::app::state::AskState::new(
                key,
                request_id.to_string(),
                vec![q],
            ));
        }
    }
}

/// 确保本轮 `user` 与 `assistant` 消息严格按时间线顺序排列（`user` 恒在 `assistant` 之前），
/// 防止 `TurnSubmitted` / `PartDelta` 先于快照到达时把用户消息追加到助手消息下方。
pub(super) fn ensure_turn_messages_ordered<'a>(
    messages: &'a mut Vec<ChatMessageView>,
    user_message_id: &str,
    user_text: &str,
    subagent_report_json: Option<&str>,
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
            if existing_user.reports.is_empty() && !parsed_reports.is_empty() {
                existing_user.reports = parsed_reports;
            }
        } else {
            let mut user_msg =
                user_message_view(user_message_id.to_string(), user_seq, user_text.to_string());
            user_msg.reports = parsed_reports;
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
