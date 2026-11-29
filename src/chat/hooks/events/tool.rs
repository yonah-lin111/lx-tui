//! `PreToolUse`、`PermissionRequest`、`PostToolUse` 事件分派。

use serde_json::Value;
use tokio::sync::watch;

use super::common::{
    PendingContext, RawOutcome, classify_raw_result, failure_blocks, make_parsed,
    push_context_entry, push_system_message, spill_pending_contexts,
};
use crate::chat::hooks::dispatcher::{
    ConfiguredRuntimeHandler, DispatchContext, HookRunCallbacks, ParsedHandler, dispatch_handlers,
    select_handlers,
};
use crate::chat::hooks::output_parser::{
    looks_like_json, parse_permission_request, parse_post_tool_use, parse_pre_tool_use,
    trimmed_reason,
};
use crate::chat::hooks::protocol::{PermissionRequestInput, PostToolUseInput, PreToolUseInput};
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookContextPayload, HookOutputEntry, HookOutputEntryKind,
    HookPermissionDecision, HookRunStatus, HookRunSummary,
};
use crate::config::hooks::HookEventName;

#[derive(Debug, Default)]
pub struct PreToolUseOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_block: bool,
    pub block_reason: Option<String>,
    pub updated_input: Option<Value>,
    pub additional_contexts: Vec<HookContextPayload>,
}

#[derive(Debug, Default)]
pub struct PermissionRequestOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub decision: Option<HookPermissionDecision>,
}

#[derive(Debug, Default)]
pub struct PostToolUseOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
    pub feedback_message: Option<String>,
    pub additional_contexts: Vec<HookContextPayload>,
}

#[derive(Debug, Default)]
struct PreToolData {
    should_block: bool,
    block_reason: Option<String>,
    updated_input: Option<Value>,
    contexts: Vec<PendingContext>,
}

#[derive(Debug, Default)]
struct PermissionData {
    decision: Option<HookPermissionDecision>,
}

#[derive(Debug, Default)]
struct PostToolData {
    should_stop: bool,
    stop_reason: Option<String>,
    feedback: Option<String>,
    contexts: Vec<PendingContext>,
}

pub async fn run_pre_tool_use(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    tool_name: &str,
    tool_input: &Value,
    tool_use_id: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PreToolUseOutcome {
    let matched = select_handlers(handlers, HookEventName::PreToolUse, Some(tool_name), true);
    if matched.is_empty() {
        return PreToolUseOutcome::default();
    }
    let input = PreToolUseInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PreToolUse",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        tool_name: tool_name.to_string(),
        tool_input: tool_input.clone(),
        tool_use_id: tool_use_id.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PreToolUseOutcome::default();
    };
    let results =
        dispatch_handlers(ctx, matched, &input_val, callbacks, cancel, parse_pre_tool).await;

    let should_block = results.iter().any(|r| r.data.should_block);
    let block_reason = results.iter().find_map(|r| r.data.block_reason.clone());
    // 多个 Hook 竞争改写参数时，以实际最后完成者（completion_order 最大）胜出。
    let updated_input = if should_block {
        None
    } else {
        results
            .iter()
            .filter(|r| r.data.updated_input.is_some())
            .max_by_key(|r| r.completion_order)
            .and_then(|r| r.data.updated_input.clone())
    };
    let pending: Vec<PendingContext> = results
        .iter()
        .flat_map(|r| r.data.contexts.iter().cloned())
        .collect();
    let additional_contexts = spill_pending_contexts(&ctx.spiller, pending).await;

    PreToolUseOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
        should_block,
        block_reason,
        updated_input,
        additional_contexts,
    }
}

pub async fn run_permission_request(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    tool_name: &str,
    tool_input: &Value,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PermissionRequestOutcome {
    let matched = select_handlers(
        handlers,
        HookEventName::PermissionRequest,
        Some(tool_name),
        true,
    );
    if matched.is_empty() {
        return PermissionRequestOutcome::default();
    }
    let input = PermissionRequestInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PermissionRequest",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        tool_name: tool_name.to_string(),
        tool_input: tool_input.clone(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PermissionRequestOutcome::default();
    };
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_perm_request,
    )
    .await;

    // 任意 Deny 立即胜出；否则取最后一个 Allow。
    let deny = results.iter().find_map(|r| match &r.data.decision {
        Some(d @ HookPermissionDecision::Deny { .. }) => Some(d.clone()),
        _ => None,
    });
    let decision = deny.or_else(|| {
        results.iter().rev().find_map(|r| match &r.data.decision {
            Some(HookPermissionDecision::Allow) => Some(HookPermissionDecision::Allow),
            _ => None,
        })
    });
    PermissionRequestOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
        decision,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_post_tool_use(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    tool_name: &str,
    tool_input: &Value,
    tool_response: &Value,
    tool_use_id: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PostToolUseOutcome {
    let matched = select_handlers(handlers, HookEventName::PostToolUse, Some(tool_name), true);
    if matched.is_empty() {
        return PostToolUseOutcome::default();
    }
    let input = PostToolUseInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PostToolUse",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        tool_name: tool_name.to_string(),
        tool_input: tool_input.clone(),
        tool_response: tool_response.clone(),
        tool_use_id: tool_use_id.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PostToolUseOutcome::default();
    };
    let results =
        dispatch_handlers(ctx, matched, &input_val, callbacks, cancel, parse_post_tool).await;

    let should_stop = results.iter().any(|r| r.data.should_stop);
    let stop_reason = results.iter().find_map(|r| r.data.stop_reason.clone());
    let feedback_parts: Vec<String> = results
        .iter()
        .filter_map(|r| r.data.feedback.clone())
        .collect();
    let feedback_message = if feedback_parts.is_empty() {
        None
    } else {
        Some(
            ctx.spiller
                .maybe_spill_default(feedback_parts.join("\n\n"))
                .await,
        )
    };
    let pending: Vec<PendingContext> = results
        .iter()
        .flat_map(|r| r.data.contexts.iter().cloned())
        .collect();
    let additional_contexts = spill_pending_contexts(&ctx.spiller, pending).await;

    PostToolUseOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
        should_stop,
        stop_reason,
        feedback_message,
        additional_contexts,
    }
}

fn parse_pre_tool(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<PreToolData> {
    let limit = handler.additional_context_limit();
    let mut entries = Vec::new();
    let mut data = PreToolData::default();

    match classify_raw_result(&result, true) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) {
                data.should_block = true;
                data.block_reason = Some(message);
                return make_parsed(
                    handler,
                    run_id,
                    result.duration_ms,
                    HookRunStatus::Blocked,
                    entries,
                    data,
                );
            }
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Failed,
                entries,
                data,
            );
        }
        RawOutcome::Exit2Block { reason } => {
            data.should_block = true;
            data.block_reason = Some(reason.clone());
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Feedback,
                text: reason,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        RawOutcome::Success => {}
    }

    if let Some(verdict) = result.llm_verdict {
        if !verdict.ok {
            let reason = verdict
                .reason
                .and_then(|r| trimmed_reason(&r))
                .unwrap_or_else(|| "Blocked by LLM hook".to_string());
            data.should_block = true;
            data.block_reason = Some(reason.clone());
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Feedback,
                text: reason,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        push_system_message(&mut entries, verdict.reason);
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let trimmed = result.stdout.trim();
    if trimmed.is_empty() || !looks_like_json(trimmed) {
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let Some(out) = parse_pre_tool_use(trimmed) else {
        let msg = "invalid PreToolUse JSON output".to_string();
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if failure_blocks(handler) {
            data.should_block = true;
            data.block_reason = Some(msg);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    };

    push_system_message(&mut entries, out.universal.system_message);
    push_context_entry(
        &mut entries,
        &mut data.contexts,
        HookEventName::PreToolUse,
        limit,
        out.additional_context,
    );

    if let Some(err) = out.invalid_reason {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: err.clone(),
        });
        if failure_blocks(handler) {
            data.should_block = true;
            data.block_reason = Some(err);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    }

    data.updated_input = out.updated_input;
    if let Some(reason) = out.block_reason {
        data.should_block = true;
        data.block_reason = Some(reason.clone());
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: reason,
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Blocked,
            entries,
            data,
        );
    }

    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        data,
    )
}

fn parse_perm_request(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<PermissionData> {
    let mut entries = Vec::new();
    let mut data = PermissionData::default();

    match classify_raw_result(&result, true) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) {
                data.decision = Some(HookPermissionDecision::Deny { message });
                return make_parsed(
                    handler,
                    run_id,
                    result.duration_ms,
                    HookRunStatus::Blocked,
                    entries,
                    data,
                );
            }
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Failed,
                entries,
                data,
            );
        }
        RawOutcome::Exit2Block { reason } => {
            data.decision = Some(HookPermissionDecision::Deny {
                message: reason.clone(),
            });
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Feedback,
                text: reason,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        RawOutcome::Success => {}
    }

    if let Some(verdict) = result.llm_verdict {
        if verdict.ok {
            data.decision = Some(HookPermissionDecision::Allow);
            push_system_message(&mut entries, verdict.reason);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Completed,
                entries,
                data,
            );
        }
        let message = verdict
            .reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "Permission denied by LLM hook".to_string());
        data.decision = Some(HookPermissionDecision::Deny {
            message: message.clone(),
        });
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: message,
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Blocked,
            entries,
            data,
        );
    }

    let trimmed = result.stdout.trim();
    if trimmed.is_empty() || !looks_like_json(trimmed) {
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let Some(out) = parse_permission_request(trimmed) else {
        let message = "invalid PermissionRequest JSON output".to_string();
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: message.clone(),
        });
        if failure_blocks(handler) {
            data.decision = Some(HookPermissionDecision::Deny { message });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    };

    push_system_message(&mut entries, out.universal.system_message);
    if let Some(err) = out.invalid_reason {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: err.clone(),
        });
        if failure_blocks(handler) {
            data.decision = Some(HookPermissionDecision::Deny { message: err });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    }

    data.decision = out.decision;
    if let Some(HookPermissionDecision::Deny { message }) = &data.decision {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: message.clone(),
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Blocked,
            entries,
            data,
        );
    }

    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        data,
    )
}

fn parse_post_tool(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<PostToolData> {
    let limit = handler.additional_context_limit();
    let mut entries = Vec::new();
    let mut data = PostToolData::default();

    match classify_raw_result(&result, true) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) {
                data.feedback = Some(message);
                return make_parsed(
                    handler,
                    run_id,
                    result.duration_ms,
                    HookRunStatus::Blocked,
                    entries,
                    data,
                );
            }
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Failed,
                entries,
                data,
            );
        }
        RawOutcome::Exit2Block { reason } => {
            data.feedback = Some(reason.clone());
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Feedback,
                text: reason,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        RawOutcome::Success => {}
    }

    if let Some(verdict) = result.llm_verdict {
        if !verdict.ok {
            let reason = verdict
                .reason
                .and_then(|r| trimmed_reason(&r))
                .unwrap_or_else(|| "PostToolUse hook requested revision".to_string());
            data.feedback = Some(reason.clone());
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Feedback,
                text: reason,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        push_system_message(&mut entries, verdict.reason);
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let trimmed = result.stdout.trim();
    if trimmed.is_empty() || !looks_like_json(trimmed) {
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let Some(out) = parse_post_tool_use(trimmed) else {
        let msg = "invalid PostToolUse JSON output".to_string();
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if failure_blocks(handler) {
            data.feedback = Some(msg);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    };

    push_system_message(&mut entries, out.universal.system_message);
    push_context_entry(
        &mut entries,
        &mut data.contexts,
        HookEventName::PostToolUse,
        limit,
        out.additional_context,
    );

    if let Some(err) = out.invalid_reason.or(out.invalid_block_reason) {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: err.clone(),
        });
        if failure_blocks(handler) {
            data.feedback = Some(err);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Blocked,
                entries,
                data,
            );
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            data,
        );
    }

    if !out.universal.continue_processing {
        let reason = out
            .universal
            .stop_reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "PostToolUse hook stopped turn".to_string());
        data.should_stop = true;
        data.stop_reason = Some(reason.clone());
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Stop,
            text: reason,
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Stopped,
            entries,
            data,
        );
    }

    if out.should_block {
        let reason = out
            .reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "PostToolUse hook requested revision".to_string());
        data.feedback = Some(reason.clone());
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: reason,
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Blocked,
            entries,
            data,
        );
    }

    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        data,
    )
}
