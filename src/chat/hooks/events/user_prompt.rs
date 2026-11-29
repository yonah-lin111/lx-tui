//! `UserPromptSubmit` 事件分派。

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
    looks_like_json, parse_user_prompt_submit, trimmed_reason,
};
use crate::chat::hooks::protocol::UserPromptSubmitInput;
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookContextPayload, HookOutputEntry, HookOutputEntryKind,
    HookRunStatus, HookRunSummary,
};
use crate::config::hooks::HookEventName;

#[derive(Debug, Default)]
pub struct UserPromptSubmitOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_block: bool,
    pub block_reason: Option<String>,
    pub additional_contexts: Vec<HookContextPayload>,
}

#[derive(Debug, Default)]
struct UserPromptData {
    should_block: bool,
    block_reason: Option<String>,
    contexts: Vec<PendingContext>,
}

pub async fn run_user_prompt_submit(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    prompt: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> UserPromptSubmitOutcome {
    let matched = select_handlers(handlers, HookEventName::UserPromptSubmit, None, false);
    if matched.is_empty() {
        return UserPromptSubmitOutcome::default();
    }
    let input = UserPromptSubmitInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "UserPromptSubmit",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        prompt: prompt.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return UserPromptSubmitOutcome::default();
    };
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_user_prompt_result,
    )
    .await;
    let should_block = results.iter().any(|r| r.data.should_block);
    let block_reason = results.iter().find_map(|r| r.data.block_reason.clone());
    let pending: Vec<PendingContext> = results
        .iter()
        .flat_map(|r| r.data.contexts.iter().cloned())
        .collect();
    let additional_contexts = spill_pending_contexts(&ctx.spiller, pending).await;
    UserPromptSubmitOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
        should_block,
        block_reason,
        additional_contexts,
    }
}

fn parse_user_prompt_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<UserPromptData> {
    let limit = handler.additional_context_limit();
    let mut entries = Vec::new();
    let mut data = UserPromptData::default();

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
    if trimmed.is_empty() {
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }
    if !looks_like_json(trimmed) {
        push_context_entry(
            &mut entries,
            &mut data.contexts,
            HookEventName::UserPromptSubmit,
            limit,
            Some(trimmed.to_string()),
        );
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            data,
        );
    }

    let Some(out) = parse_user_prompt_submit(trimmed) else {
        let msg = "invalid UserPromptSubmit JSON output".to_string();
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
        HookEventName::UserPromptSubmit,
        limit,
        out.additional_context,
    );

    if let Some(err) = out.invalid_block_reason {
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

    if !out.universal.continue_processing {
        let reason = out
            .universal
            .stop_reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "UserPromptSubmit hook stopped execution".to_string());
        data.should_block = true;
        data.block_reason = Some(reason.clone());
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
            .unwrap_or_else(|| "UserPromptSubmit hook blocked prompt".to_string());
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
