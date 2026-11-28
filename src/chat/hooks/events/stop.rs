//! `Stop`、`SubagentStop` 与 `Interrupt` 事件分派。

use tokio::sync::watch;

use super::common::{
    RawOutcome, classify_raw_result, failure_blocks, make_parsed, push_system_message,
};
use crate::chat::hooks::dispatcher::{
    ConfiguredRuntimeHandler, DispatchContext, HookRunCallbacks, ParsedHandler, dispatch_handlers,
    select_handlers,
};
use crate::chat::hooks::output_parser::{
    looks_like_json, parse_interrupt, parse_stop, trimmed_reason,
};
use crate::chat::hooks::protocol::{InterruptInput, StopInput, SubagentStopInput};
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookOutputEntry, HookOutputEntryKind, HookRunStatus,
    HookRunSummary,
};
use crate::config::hooks::HookEventName;

/// 单轮 `Stop` / `SubagentStop` 连续拦截续写硬上限（防死循环）。
pub const MAX_CONSECUTIVE_STOP_BLOCKS: u8 = 5;

#[derive(Debug, Default)]
pub struct StopOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
    pub should_block: bool,
    pub continuation_prompt: Option<String>,
}

#[derive(Debug, Default)]
pub struct InterruptOutcome {
    pub summaries: Vec<HookRunSummary>,
}

#[derive(Debug, Default)]
struct StopData {
    should_stop: bool,
    stop_reason: Option<String>,
    should_block: bool,
    continuation: Option<String>,
}

pub async fn run_stop(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    stop_hook_active: bool,
    last_assistant_message: Option<&str>,
    is_subagent: bool,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> StopOutcome {
    let event = if is_subagent {
        HookEventName::SubagentStop
    } else {
        HookEventName::Stop
    };
    let matcher_input = if is_subagent {
        common.agent_type.as_deref()
    } else {
        None
    };
    let matched = select_handlers(handlers, event, matcher_input, false);
    if matched.is_empty() {
        return StopOutcome::default();
    }

    let input_val = if is_subagent {
        serde_json::to_value(SubagentStopInput {
            session_id: common.session_id.clone(),
            turn_id: common.turn_id.clone().unwrap_or_default(),
            hook_event_name: "SubagentStop",
            cwd: common.cwd.display().to_string(),
            workspace_root: common.workspace_root.display().to_string(),
            model: common.model.clone(),
            provider: common.provider.clone(),
            permission_mode: common.permission_mode.clone(),
            stop_hook_active,
            agent_id: common.agent_id.clone().unwrap_or_default(),
            agent_type: common.agent_type.clone().unwrap_or_default(),
            last_assistant_message: last_assistant_message.map(str::to_string),
        })
    } else {
        serde_json::to_value(StopInput {
            session_id: common.session_id.clone(),
            turn_id: common.turn_id.clone().unwrap_or_default(),
            hook_event_name: "Stop",
            cwd: common.cwd.display().to_string(),
            workspace_root: common.workspace_root.display().to_string(),
            model: common.model.clone(),
            provider: common.provider.clone(),
            permission_mode: common.permission_mode.clone(),
            stop_hook_active,
            last_assistant_message: last_assistant_message.map(str::to_string),
        })
    };
    let Ok(input_val) = input_val else {
        return StopOutcome::default();
    };

    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_stop_result,
    )
    .await;
    let should_stop = results.iter().any(|r| r.data.should_stop);
    let stop_reason = results.iter().find_map(|r| r.data.stop_reason.clone());
    let should_block = !should_stop && results.iter().any(|r| r.data.should_block);
    let mut fragments = Vec::new();
    if should_block {
        for r in &results {
            if let Some(frag) = &r.data.continuation {
                let spilled = ctx.spiller.maybe_spill_default(frag.clone()).await;
                fragments.push(spilled);
            }
        }
    }
    let continuation_prompt = (!fragments.is_empty()).then(|| fragments.join("\n\n"));

    StopOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
        should_stop,
        stop_reason,
        should_block,
        continuation_prompt,
    }
}

pub async fn run_interrupt(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    callbacks: HookRunCallbacks<'_>,
) -> InterruptOutcome {
    let matched = select_handlers(handlers, HookEventName::Interrupt, None, false);
    if matched.is_empty() {
        return InterruptOutcome::default();
    }
    let input = InterruptInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        hook_event_name: "Interrupt",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return InterruptOutcome::default();
    };
    let (_tx, cancel) = watch::channel(false);
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_interrupt_result,
    )
    .await;
    InterruptOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

fn parse_stop_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<StopData> {
    let event_label = handler.hook.event_name.pascal_name();
    let mut entries = Vec::new();
    let mut data = StopData::default();

    match classify_raw_result(&result, true) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) {
                data.should_block = true;
                data.continuation = Some(message);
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
            data.continuation = Some(reason.clone());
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
                .unwrap_or_else(|| "Stop hook requested continuation".to_string());
            data.should_block = true;
            data.continuation = Some(reason.clone());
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

    let Some(out) = parse_stop(trimmed, event_label) else {
        let msg = format!("invalid {event_label} JSON output");
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if failure_blocks(handler) {
            data.should_block = true;
            data.continuation = Some(msg);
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
    if let Some(err) = out.invalid_block_reason {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: err.clone(),
        });
        if failure_blocks(handler) {
            data.should_block = true;
            data.continuation = Some(err);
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
            .unwrap_or_else(|| format!("{event_label} hook stopped execution"));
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
            .unwrap_or_else(|| "Stop hook requested continuation".to_string());
        data.should_block = true;
        data.continuation = Some(reason.clone());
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

fn parse_interrupt_result(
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
    if trimmed.is_empty() {
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Completed,
            entries,
            (),
        );
    }
    if !looks_like_json(trimmed) {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: "Interrupt hook returned non-JSON stdout".to_string(),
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

    let Some(out) = parse_interrupt(trimmed) else {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: "invalid Interrupt JSON output".to_string(),
        });
        return make_parsed(
            handler,
            run_id,
            result.duration_ms,
            HookRunStatus::Failed,
            entries,
            (),
        );
    };

    push_system_message(&mut entries, out.system_message);
    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        (),
    )
}
