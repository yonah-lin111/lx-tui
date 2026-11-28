//! `SessionStart`、`SubagentStart`、`SessionEnd` 事件分派。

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
    looks_like_json, parse_session_start, parse_subagent_start, parse_universal_only,
};
use crate::chat::hooks::protocol::{SessionEndInput, SessionStartInput, SubagentStartInput};
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookContextPayload, HookOutputEntry, HookOutputEntryKind,
    HookRunStatus, HookRunSummary,
};
use crate::config::hooks::HookEventName;

#[derive(Debug, Default)]
pub struct SessionStartOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
    pub additional_contexts: Vec<HookContextPayload>,
}

#[derive(Debug, Default)]
pub struct SubagentStartOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub additional_contexts: Vec<HookContextPayload>,
}

#[derive(Debug, Default)]
pub struct SessionEndOutcome {
    pub summaries: Vec<HookRunSummary>,
}

#[derive(Debug, Default)]
struct StartData {
    should_stop: bool,
    stop_reason: Option<String>,
    contexts: Vec<PendingContext>,
}

pub async fn run_session_start(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    source: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> SessionStartOutcome {
    let matched = select_handlers(handlers, HookEventName::SessionStart, Some(source), false);
    if matched.is_empty() {
        return SessionStartOutcome::default();
    }
    let input = SessionStartInput::from_common(common, source);
    let Ok(input_val) = serde_json::to_value(input) else {
        return SessionStartOutcome::default();
    };
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_start_result,
    )
    .await;
    let should_stop = results.iter().any(|r| r.data.should_stop);
    let stop_reason = results.iter().find_map(|r| r.data.stop_reason.clone());
    let pending: Vec<PendingContext> = results
        .iter()
        .flat_map(|r| r.data.contexts.iter().cloned())
        .collect();
    let additional_contexts = spill_pending_contexts(&ctx.spiller, pending).await;
    let summaries = results.into_iter().map(|r| r.summary).collect();
    SessionStartOutcome {
        summaries,
        should_stop,
        stop_reason,
        additional_contexts,
    }
}

pub async fn run_subagent_start(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    agent_id: &str,
    agent_type: &str,
    task: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> SubagentStartOutcome {
    let matched = select_handlers(
        handlers,
        HookEventName::SubagentStart,
        Some(agent_type),
        false,
    );
    if matched.is_empty() {
        return SubagentStartOutcome::default();
    }
    let input = SubagentStartInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        hook_event_name: "SubagentStart",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        agent_id: agent_id.to_string(),
        agent_type: agent_type.to_string(),
        task: task.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return SubagentStartOutcome::default();
    };
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_start_result,
    )
    .await;
    let pending: Vec<PendingContext> = results
        .iter()
        .flat_map(|r| r.data.contexts.iter().cloned())
        .collect();
    let additional_contexts = spill_pending_contexts(&ctx.spiller, pending).await;
    let summaries = results.into_iter().map(|r| r.summary).collect();
    SubagentStartOutcome {
        summaries,
        additional_contexts,
    }
}

pub async fn run_session_end(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    reason: &str,
    callbacks: HookRunCallbacks<'_>,
) -> SessionEndOutcome {
    let matched = select_handlers(handlers, HookEventName::SessionEnd, Some(reason), false);
    if matched.is_empty() {
        return SessionEndOutcome::default();
    }
    let input = SessionEndInput {
        session_id: common.session_id.clone(),
        hook_event_name: "SessionEnd",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        reason: reason.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return SessionEndOutcome::default();
    };
    let (_tx, cancel) = watch::channel(false);
    let results = dispatch_handlers(ctx, matched, &input_val, callbacks, cancel, |h, id, res| {
        parse_session_end_result(h, id, res)
    })
    .await;
    SessionEndOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

fn parse_start_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<StartData> {
    let event = handler.hook.event_name;
    let limit = handler.additional_context_limit();
    let mut entries = Vec::new();
    let mut data = StartData::default();

    match classify_raw_result(&result, false) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) && event == HookEventName::SessionStart {
                data.should_stop = true;
                data.stop_reason = Some(message);
                return make_parsed(
                    handler,
                    run_id,
                    result.duration_ms,
                    HookRunStatus::Stopped,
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
        RawOutcome::Exit2Block { .. } => unreachable!(),
        RawOutcome::Success => {}
    }

    if let Some(verdict) = result.llm_verdict {
        if let Some(reason) = verdict.reason {
            if !verdict.ok && event == HookEventName::SessionStart {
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
            push_system_message(&mut entries, Some(reason));
        } else if !verdict.ok && event == HookEventName::SessionStart {
            let reason = "Blocked by LLM hook".to_string();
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
            event,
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

    let parsed = if event == HookEventName::SubagentStart {
        parse_subagent_start(trimmed)
    } else {
        parse_session_start(trimmed)
    };
    let Some(output) = parsed else {
        let msg = format!("invalid {} JSON output", event.pascal_name());
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if failure_blocks(handler) && event == HookEventName::SessionStart {
            data.should_stop = true;
            data.stop_reason = Some(msg);
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Stopped,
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

    push_system_message(&mut entries, output.universal.system_message);
    push_context_entry(
        &mut entries,
        &mut data.contexts,
        event,
        limit,
        output.additional_context,
    );

    if event == HookEventName::SessionStart && !output.universal.continue_processing {
        data.should_stop = true;
        data.stop_reason = output
            .universal
            .stop_reason
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| Some("SessionStart hook stopped turn".to_string()));
        if let Some(reason) = &data.stop_reason {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Stop,
                text: reason.clone(),
            });
        }
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Stopped,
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

fn parse_session_end_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<()> {
    let mut entries = Vec::new();
    match classify_raw_result(&result, false) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message,
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Failed,
                entries,
                (),
            );
        }
        RawOutcome::Exit2Block { .. } => unreachable!(),
        RawOutcome::Success => {}
    }

    if let Some(verdict) = result.llm_verdict {
        push_system_message(&mut entries, verdict.reason);
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            (),
        );
    }

    let trimmed = result.stdout.trim();
    if looks_like_json(trimmed) {
        if let Some(out) = parse_universal_only(trimmed) {
            push_system_message(&mut entries, out.universal.system_message);
        } else if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed)
            && let Some(msg) = map.get("systemMessage").and_then(Value::as_str)
        {
            push_system_message(&mut entries, Some(msg.to_string()));
        } else {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: "invalid SessionEnd JSON output".to_string(),
            });
            return make_parsed(
                handler,
                run_id,
                result.duration_ms,
                HookRunStatus::Failed,
                entries,
                (),
            );
        }
    }
    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        (),
    )
}
