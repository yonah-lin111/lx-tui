//! `PreCompact` 与 `PostCompact` 事件分派。

use tokio::sync::watch;

use super::common::{
    RawOutcome, classify_raw_result, failure_blocks, make_parsed, push_system_message,
};
use crate::chat::hooks::dispatcher::{
    ConfiguredRuntimeHandler, DispatchContext, HookRunCallbacks, ParsedHandler, dispatch_handlers,
    select_handlers,
};
use crate::chat::hooks::output_parser::{looks_like_json, parse_universal_only, trimmed_reason};
use crate::chat::hooks::protocol::{PostCompactInput, PreCompactInput};
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookOutputEntry, HookOutputEntryKind, HookRunStatus,
    HookRunSummary,
};
use crate::config::hooks::HookEventName;

#[derive(Debug, Default)]
pub struct PreCompactOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
}

#[derive(Debug, Default)]
pub struct PostCompactOutcome {
    pub summaries: Vec<HookRunSummary>,
}

#[derive(Debug, Default)]
struct CompactData {
    should_stop: bool,
    stop_reason: Option<String>,
}

pub async fn run_pre_compact(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    trigger: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PreCompactOutcome {
    let matched = select_handlers(handlers, HookEventName::PreCompact, Some(trigger), false);
    if matched.is_empty() {
        return PreCompactOutcome::default();
    }
    let input = PreCompactInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PreCompact",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        trigger: trigger.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PreCompactOutcome::default();
    };
    let results = dispatch_handlers(ctx, matched, &input_val, callbacks, cancel, |h, id, res| {
        parse_compact_result(h, id, res, true)
    })
    .await;
    PreCompactOutcome {
        should_stop: results.iter().any(|r| r.data.should_stop),
        stop_reason: results.iter().find_map(|r| r.data.stop_reason.clone()),
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

pub async fn run_post_compact(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    trigger: &str,
    summary_chars: usize,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PostCompactOutcome {
    let matched = select_handlers(handlers, HookEventName::PostCompact, Some(trigger), false);
    if matched.is_empty() {
        return PostCompactOutcome::default();
    }
    let input = PostCompactInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PostCompact",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        trigger: trigger.to_string(),
        summary_chars,
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PostCompactOutcome::default();
    };
    let results = dispatch_handlers(ctx, matched, &input_val, callbacks, cancel, |h, id, res| {
        parse_compact_result(h, id, res, false)
    })
    .await;
    PostCompactOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

fn parse_compact_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
    can_stop: bool,
) -> ParsedHandler<CompactData> {
    let mut entries = Vec::new();
    let mut data = CompactData::default();

    match classify_raw_result(&result, false) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if can_stop && failure_blocks(handler) {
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
        if can_stop && !verdict.ok {
            let reason = verdict
                .reason
                .and_then(|r| trimmed_reason(&r))
                .unwrap_or_else(|| "PreCompact hook cancelled compaction".to_string());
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

    let Some(out) = parse_universal_only(trimmed) else {
        let msg = format!(
            "invalid {} JSON output",
            handler.hook.event_name.pascal_name()
        );
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if can_stop && failure_blocks(handler) {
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

    push_system_message(&mut entries, out.universal.system_message);
    if can_stop && !out.universal.continue_processing {
        let reason = out
            .universal
            .stop_reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "PreCompact hook cancelled compaction".to_string());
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

    make_parsed(
        handler,
        run_id,
        result.duration_ms,
        HookRunStatus::Completed,
        entries,
        data,
    )
}
