//! `agent_loop` 内的 Hook 调度辅助（保持 `agent_loop/mod.rs` 行数精简）。

use serde_json::Value;

use super::{AgentHost, ModelContext, ReadyToolCall};
use crate::chat::context::wrap_hook_context;
use crate::chat::events::RequestPurpose;
use crate::chat::hooks::{HookContextPayload, HookDispatchRequest};
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};

use crate::chat::work_mode::WorkMode;

/// 判断当前轮次用途与工作模式是否允许触发运行时 Hook（跳过 `/btw`、摘要、报告及 Plan 模式）。
///
/// Plan 模式下严禁执行可能产生外部副作用的生命周期/异步 Hook（design §4.3）。
pub(super) const fn hooks_enabled(purpose: RequestPurpose, work_mode: WorkMode) -> bool {
    if work_mode.is_plan() {
        return false;
    }
    hooks_enabled_for_purpose(purpose)
}

/// 判断当前轮次用途是否允许触发运行时 Hook（跳过 `/btw`、摘要与报告）。
pub(super) const fn hooks_enabled_for_purpose(purpose: RequestPurpose) -> bool {
    matches!(
        purpose,
        RequestPurpose::Chat
            | RequestPurpose::HybridChat
            | RequestPurpose::ExecTurn
            | RequestPurpose::Subagent(_)
    )
}

/// 在循环边界拉取已完成的异步 Hook 上下文并注入模型历史。
pub(super) async fn drain_async_hooks<H: AgentHost>(host: &mut H, context: &mut ModelContext) {
    if !hooks_enabled(context.request.purpose, context.work_mode) {
        return;
    }
    for payload in host.drain_async_hooks().await {
        push_hook_payload(context, payload);
    }
}

/// 将收集到的 Hook 上下文条目注入模型历史（须在所有工具对闭合之后调用）。
pub(super) fn flush_hook_contexts(context: &mut ModelContext, contexts: Vec<HookContextPayload>) {
    for payload in contexts {
        push_hook_payload(context, payload);
    }
}

fn push_hook_payload(context: &mut ModelContext, payload: HookContextPayload) {
    if payload.text.trim().is_empty() {
        return;
    }
    context.push_user_context(wrap_hook_context(
        payload.event_name.pascal_name(),
        &payload.text,
    ));
}

/// 主会话中断时触发 `Interrupt` Hook（子 agent 与 Plan 模式不触发）。
pub(super) async fn fire_interrupt_if_main<H: AgentHost>(host: &mut H, context: &ModelContext) {
    if !context.is_subagent() && hooks_enabled(context.request.purpose, context.work_mode) {
        let _ = host.run_hook(HookDispatchRequest::Interrupt).await;
    }
}

/// 模型采样前触发 `PreModelRequest`；返回 `true` 表示 Hook 拦截本次采样。
pub(super) async fn pre_model_request<H: AgentHost>(
    host: &mut H,
    purpose: RequestPurpose,
    work_mode: WorkMode,
    request_id: &str,
    attempt_number: u32,
) -> bool {
    if !hooks_enabled(purpose, work_mode) {
        return false;
    }
    host.run_hook(HookDispatchRequest::PreModelRequest {
        request_id: request_id.to_string(),
        attempt_number,
        kind: "sampling".to_string(),
    })
    .await
    .should_stop
}

/// 模型采样结束后触发 `PostModelRequest`。
pub(super) async fn post_model_request<H: AgentHost>(
    host: &mut H,
    purpose: RequestPurpose,
    work_mode: WorkMode,
    request_id: String,
    attempt_number: u32,
    stop: &crate::chat::events::StopReason,
    usage: Option<crate::db::chat::Usage>,
) {
    if !hooks_enabled(purpose, work_mode) {
        return;
    }
    let (status, error) = match stop {
        crate::chat::events::StopReason::Complete => ("completed", None),
        crate::chat::events::StopReason::Cancelled => ("cancelled", None),
        crate::chat::events::StopReason::Failed { code } => ("failed", Some(code.clone())),
    };
    let _ = host
        .run_hook(HookDispatchRequest::PostModelRequest {
            request_id,
            attempt_number,
            kind: "sampling".to_string(),
            status: status.to_string(),
            error,
            input_tokens: usage.and_then(|u| u.input.and_then(|v| u64::try_from(v).ok())),
            output_tokens: usage.and_then(|u| u.output.and_then(|v| u64::try_from(v).ok())),
        })
        .await;
}

/// 仅用于 `mcp_call`：若能解析到快照中的目标工具，返回 `(target_qualified, unwrapped_arguments)`，
/// 使针对 `mcp__<server>__<tool>` 的 `PreToolUse` / `PostToolUse` Hook 在延迟模式下仍正常命中。
fn resolve_hook_target(
    call: &ReadyToolCall,
    mcp: Option<&crate::mcp::McpToolSnapshot>,
) -> Option<(String, Value)> {
    if call.name != crate::chat::tools::MCP_CALL_TOOL {
        return None;
    }
    let snap = mcp?;
    let parsed: Value = serde_json::from_str(&call.arguments_json).ok()?;
    let raw_tool = parsed.get("tool").and_then(Value::as_str)?;
    let entry = crate::mcp::search::resolve_mcp_call_target(snap, raw_tool)?;
    let args = match parsed.get("arguments") {
        None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
        Some(other) => other.clone(),
    };
    Some((entry.qualified.clone(), args))
}

/// 工具执行前触发 `PreToolUse` Hook。
///
/// - 若被拦截：返回 `Some(ToolExecutionResult::Failed)` 供调用方直接结算，不进执行器；
/// - 若返回 `updatedInput`：校验必须为 JSON Object 并覆盖 `call.arguments_json`，
///   随后继续走原有参数白名单、读后版本与沙箱校验链。
pub(super) async fn run_pre_tool_use<H: AgentHost>(
    host: &mut H,
    purpose: RequestPurpose,
    work_mode: WorkMode,
    call: &mut ReadyToolCall,
    mcp: Option<&crate::mcp::McpToolSnapshot>,
    pending_contexts: &mut Vec<HookContextPayload>,
) -> Option<ToolExecutionResult> {
    if !hooks_enabled(purpose, work_mode) {
        return None;
    }
    let resolved_mcp = resolve_hook_target(call, mcp);
    let (hook_tool_name, tool_input) = match &resolved_mcp {
        Some((qualified, args)) => (qualified.clone(), args.clone()),
        None => (
            call.name.clone(),
            serde_json::from_str(&call.arguments_json).unwrap_or(Value::Null),
        ),
    };
    let resp = host
        .run_hook(HookDispatchRequest::PreToolUse {
            tool_name: hook_tool_name,
            tool_input,
            tool_use_id: call.call_id.clone(),
        })
        .await;
    pending_contexts.extend(resp.additional_contexts);

    if resp.should_block {
        let reason = resp
            .block_reason
            .unwrap_or_else(|| "blocked by PreToolUse hook".to_string());
        return Some(
            ToolFailure::new(ToolErrorCode::SandboxDenied, reason).into_result(Vec::new()),
        );
    }

    if let Some(new_input) = resp.updated_input {
        if !new_input.is_object() {
            return Some(
                ToolFailure::invalid("PreToolUse updatedInput must be a JSON object")
                    .into_result(Vec::new()),
            );
        }
        let wrapped = if let Some((qualified, _)) = resolved_mcp {
            serde_json::json!({
                "tool": qualified,
                "arguments": new_input,
            })
        } else {
            new_input
        };
        match serde_json::to_string(&wrapped) {
            Ok(encoded) => call.arguments_json = encoded,
            Err(error) => {
                return Some(
                    ToolFailure::invalid(format!(
                        "PreToolUse updatedInput could not be serialized: {error}"
                    ))
                    .into_result(Vec::new()),
                );
            }
        }
    }
    None
}

/// 工具执行成功后触发 `PostToolUse` Hook；返回 `(feedback_message, should_stop)`。
pub(super) async fn run_post_tool_use<H: AgentHost>(
    host: &mut H,
    purpose: RequestPurpose,
    work_mode: WorkMode,
    call: &ReadyToolCall,
    mcp: Option<&crate::mcp::McpToolSnapshot>,
    result: &ToolExecutionResult,
    pending_contexts: &mut Vec<HookContextPayload>,
) -> (Option<String>, bool) {
    if !hooks_enabled(purpose, work_mode) || result.is_failure() {
        return (None, false);
    }
    let (hook_tool_name, tool_input) = match resolve_hook_target(call, mcp) {
        Some((qualified, args)) => (qualified, args),
        None => (
            call.name.clone(),
            serde_json::from_str(&call.arguments_json).unwrap_or(Value::Null),
        ),
    };
    let tool_response = crate::chat::tools::to_result_json(result)
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .unwrap_or(Value::Null);
    let resp = host
        .run_hook(HookDispatchRequest::PostToolUse {
            tool_name: hook_tool_name,
            tool_input,
            tool_response,
            tool_use_id: call.call_id.clone(),
        })
        .await;
    pending_contexts.extend(resp.additional_contexts);
    (resp.feedback_message, resp.should_stop)
}

pub(super) enum StopHookAction {
    ContinueLoop,
    Finish,
}

/// 在准备 `Complete` 时触发 `Stop` / `SubagentStop` Hook，执行连续 5 次拦截熔断。
pub(super) async fn handle_stop_hook<H: AgentHost>(
    host: &mut H,
    context: &mut ModelContext,
    last_assistant_msg: String,
    stop_hook_active: &mut bool,
    consecutive_stop_blocks: &mut u8,
) -> Option<StopHookAction> {
    if !hooks_enabled(context.request.purpose, context.work_mode) {
        return None;
    }
    let stop_resp = host
        .run_hook(HookDispatchRequest::Stop {
            stop_hook_active: *stop_hook_active,
            last_assistant_message: (!last_assistant_msg.trim().is_empty())
                .then_some(last_assistant_msg),
            is_subagent: context.is_subagent(),
        })
        .await;
    if stop_resp.should_stop {
        return Some(StopHookAction::Finish);
    }
    if stop_resp.should_block {
        if *consecutive_stop_blocks < crate::chat::hooks::MAX_CONSECUTIVE_STOP_BLOCKS {
            *consecutive_stop_blocks += 1;
            *stop_hook_active = true;
            let continuation = stop_resp
                .continuation_prompt
                .unwrap_or_else(|| "Continue based on the stop hook requirement.".to_string());
            context.push_user_context(continuation);
            return Some(StopHookAction::ContinueLoop);
        }
        tracing::warn!(
            target: "lx::hooks",
            "Stop hook continuation limit (5) reached; stopping."
        );
    }
    Some(StopHookAction::Finish)
}
