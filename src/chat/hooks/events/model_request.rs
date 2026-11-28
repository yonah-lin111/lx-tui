//! `PreModelRequest` 与 `PostModelRequest` 事件分派。

use tokio::sync::watch;

use super::common::{
    RawOutcome, classify_raw_result, failure_blocks, make_parsed, push_system_message,
};
use crate::chat::hooks::dispatcher::{
    ConfiguredRuntimeHandler, DispatchContext, HookRunCallbacks, ParsedHandler, dispatch_handlers,
    select_handlers,
};
use crate::chat::hooks::output_parser::{looks_like_json, parse_universal_only, trimmed_reason};
use crate::chat::hooks::protocol::{ModelUsageInput, PostModelRequestInput, PreModelRequestInput};
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextCommon, HookOutputEntry, HookOutputEntryKind, HookRunStatus,
    HookRunSummary,
};
use crate::config::hooks::HookEventName;

#[derive(Debug, Default)]
pub struct PreModelRequestOutcome {
    pub summaries: Vec<HookRunSummary>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
}

#[derive(Debug, Default)]
pub struct PostModelRequestOutcome {
    pub summaries: Vec<HookRunSummary>,
}

#[derive(Debug, Default)]
struct PreModelData {
    should_stop: bool,
    stop_reason: Option<String>,
}

pub async fn run_pre_model_request(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    request_id: &str,
    attempt_number: u32,
    kind: &str,
    callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
) -> PreModelRequestOutcome {
    let matched = select_handlers(handlers, HookEventName::PreModelRequest, None, false);
    if matched.is_empty() {
        return PreModelRequestOutcome::default();
    }
    let input = PreModelRequestInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PreModelRequest",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        request_id: request_id.to_string(),
        attempt_number,
        kind: kind.to_string(),
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PreModelRequestOutcome::default();
    };
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_pre_model_result,
    )
    .await;
    PreModelRequestOutcome {
        should_stop: results.iter().any(|r| r.data.should_stop),
        stop_reason: results.iter().find_map(|r| r.data.stop_reason.clone()),
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_post_model_request(
    ctx: &DispatchContext,
    handlers: &[ConfiguredRuntimeHandler],
    common: &HookContextCommon,
    request_id: &str,
    attempt_number: u32,
    kind: &str,
    status: &str,
    error: Option<&str>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    callbacks: HookRunCallbacks<'_>,
) -> PostModelRequestOutcome {
    let matched = select_handlers(handlers, HookEventName::PostModelRequest, None, false);
    if matched.is_empty() {
        return PostModelRequestOutcome::default();
    }
    let usage = (input_tokens.is_some() || output_tokens.is_some()).then_some(ModelUsageInput {
        input_tokens,
        output_tokens,
    });
    let input = PostModelRequestInput {
        session_id: common.session_id.clone(),
        turn_id: common.turn_id.clone().unwrap_or_default(),
        agent_id: common.agent_id.clone(),
        agent_type: common.agent_type.clone(),
        hook_event_name: "PostModelRequest",
        cwd: common.cwd.display().to_string(),
        workspace_root: common.workspace_root.display().to_string(),
        model: common.model.clone(),
        provider: common.provider.clone(),
        permission_mode: common.permission_mode.clone(),
        request_id: request_id.to_string(),
        attempt_number,
        kind: kind.to_string(),
        status: status.to_string(),
        error: error.map(str::to_string),
        usage,
    };
    let Ok(input_val) = serde_json::to_value(input) else {
        return PostModelRequestOutcome::default();
    };
    // PostModelRequest 在取消态下也必须允许收尾执行。
    let (_tx, cancel) = watch::channel(false);
    let results = dispatch_handlers(
        ctx,
        matched,
        &input_val,
        callbacks,
        cancel,
        parse_post_model_result,
    )
    .await;
    PostModelRequestOutcome {
        summaries: results.into_iter().map(|r| r.summary).collect(),
    }
}

fn parse_pre_model_result(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    result: HandlerRunResult,
) -> ParsedHandler<PreModelData> {
    let mut entries = Vec::new();
    let mut data = PreModelData::default();

    match classify_raw_result(&result, false) {
        RawOutcome::Failed { message } => {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: message.clone(),
            });
            if failure_blocks(handler) {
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
        if !verdict.ok {
            let reason = verdict
                .reason
                .and_then(|r| trimmed_reason(&r))
                .unwrap_or_else(|| "PreModelRequest hook stopped model call".to_string());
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
        let msg = "invalid PreModelRequest JSON output".to_string();
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Error,
            text: msg.clone(),
        });
        if failure_blocks(handler) {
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
    if !out.universal.continue_processing {
        let reason = out
            .universal
            .stop_reason
            .and_then(|r| trimmed_reason(&r))
            .unwrap_or_else(|| "PreModelRequest hook stopped model call".to_string());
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

fn parse_post_model_result(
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
        let Some(out) = parse_universal_only(trimmed) else {
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: "invalid PostModelRequest JSON output".to_string(),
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
        push_system_message(&mut entries, out.universal.system_message);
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
