//! `exec_command` 的沙箱裁决：规则文件、会话规则与模型提权的优先级。
//!
//! 本模块只做决策与审批往返，不执行命令；执行入口在 `executor.rs`。

use std::path::Path;

use tokio::sync::oneshot;

use super::{AgentHost, AgentHostRequest, HostError, ReadyToolCall, ToolExecutor};
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};
use crate::db::chat::ToolCallTicket;

/// 解析本次 `exec_command` 的执行裁决并请求审批。
///
/// 决策优先级（design §18.4）：规则 `Forbidden` → 规则 `Allow` → 会话精确规则
/// → 模型显式提权 → 规则 `Prompt` → 默认沙箱（失败后走 on-failure）。
pub(super) async fn override_for<H, E>(
    host: &mut H,
    executor: &E,
    call: &ReadyToolCall,
    cwd: &Path,
    policy: &crate::chat::exec_policy::policy::Policy,
) -> Result<crate::chat::sandbox::SandboxOverride, ToolExecutionResult>
where
    H: AgentHost,
    E: ToolExecutor,
{
    use crate::chat::exec_policy::RuleDecision;
    use crate::chat::sandbox::{
        SandboxApprovalDecision, SandboxApprovalKind, SandboxApprovalRequest, SandboxOverride,
    };
    use crate::config::sandbox::{EscalationPolicy, SandboxMode};

    if call.name != "exec_command" {
        return Ok(SandboxOverride::None);
    }
    let request = match crate::chat::tools::parse_exec_request(&call.arguments_json) {
        Ok(request) => request,
        Err(failure) => return Err(failure.into_result(Vec::new())),
    };
    let Some(plan) = executor.sandbox_plan() else {
        return Ok(SandboxOverride::None);
    };

    // 1–2. 规则文件：Forbidden 直接拒绝；安全分段全部命中 Allow 才跳过沙箱。
    let prompt_evaluation = match crate::chat::exec_policy::decide(policy, &request.args.cmd) {
        RuleDecision::Allow => {
            tracing::info!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                "exec policy allow rule bypassed sandbox"
            );
            return Ok(SandboxOverride::Unsandboxed);
        }
        RuleDecision::Forbidden(evaluation) => {
            let reason = evaluation
                .justification
                .unwrap_or_else(|| "command is blocked by an exec policy rule".into());
            tracing::warn!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                reason = %reason,
                "exec policy forbidden rule blocked command"
            );
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                format!("blocked by exec policy: {reason}"),
            )
            .into_result(Vec::new()));
        }
        RuleDecision::Prompt(evaluation) => Some(evaluation),
        RuleDecision::None => None,
    };

    // 3. 会话精确/前缀命令规则：跳过沙箱与规则 Prompt 询问（已在步骤 1 检查 Forbidden）。
    if plan.command_is_approved(&request.args.cmd) {
        tracing::info!(
            target: "lx::agent::approval",
            call_id = %call.call_id,
            command = %crate::chat::sandbox::command_preview(&request.args.cmd),
            "session approval rule bypassed sandbox"
        );
        return Ok(SandboxOverride::Unsandboxed);
    }

    // 4. 模型显式提权。
    if let Some(escalation) = request.escalation {
        if plan.mode == SandboxMode::DangerFullAccess {
            return Ok(SandboxOverride::None);
        }
        // 仅收缩权限的 deny 不需要审批，也不受 escalation=never 影响。
        if escalation.kind == crate::chat::tools::EscalationKind::Additional
            && escalation
                .additional
                .as_ref()
                .is_some_and(crate::chat::sandbox::AdditionalPermissions::denies_only)
        {
            tracing::info!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                "applied deny-only additional sandbox permissions"
            );
            let additional = escalation.additional.unwrap_or_default();
            return Ok(SandboxOverride::Additional {
                network: additional.network,
                file_system: additional.file_system,
            });
        }
        // Windows 仅文件工具受限、无进程沙箱：`require_escalated` 直接按默认直通，不弹无意义审批。
        if plan.support == crate::platform::sandbox::SandboxSupport::FileToolsOnly
            && escalation.kind == crate::chat::tools::EscalationKind::Unsandboxed
        {
            tracing::info!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                "skipping unsandboxed escalation approval on file-tools-only platform"
            );
            return Ok(SandboxOverride::None);
        }
        if plan.command_sandbox() == crate::chat::sandbox::CommandSandbox::Unavailable {
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxUnavailable,
                "process sandbox is unavailable on this platform; install the backend or switch to danger-full-access",
            )
            .into_result(Vec::new()));
        }
        if escalation.kind == crate::chat::tools::EscalationKind::Additional
            && !plan.support.supports_deny_read()
            && escalation
                .additional
                .as_ref()
                .and_then(|a| a.file_system.as_ref())
                .is_some_and(|fs| !fs.deny.is_empty())
        {
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxUnavailable,
                "deny-read rules are not supported by Windows restricted-token sandbox",
            )
            .into_result(Vec::new()));
        }
        if plan.escalation == EscalationPolicy::Never {
            tracing::info!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                kind = "escalation",
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                "sandbox escalation rejected (policy never)"
            );
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                "sandbox escalation is disabled by settings",
            )
            .into_result(Vec::new()));
        }
        let approval = SandboxApprovalRequest {
            kind: SandboxApprovalKind::Escalation,
            command: request.args.cmd.clone(),
            from_cwd: None,
            cwd: cwd.display().to_string(),
            justification: escalation.justification.clone(),
            prefix_rule: escalation.prefix_rule.clone(),
            additional: escalation.additional.clone(),
            denial_excerpt: None,
            source: None,
        };
        let decision = approve(host, call, approval)
            .await
            .map_err(approval_failure)?;
        if decision == SandboxApprovalDecision::Denied {
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                "the user denied sandbox escalation.",
            )
            .into_result(Vec::new()));
        }
        let effect = match escalation.kind {
            crate::chat::tools::EscalationKind::Unsandboxed => SandboxOverride::Unsandboxed,
            crate::chat::tools::EscalationKind::Additional => {
                let additional = escalation.additional.unwrap_or_default();
                SandboxOverride::Additional {
                    network: additional.network,
                    file_system: additional.file_system,
                }
            }
        };
        let for_session = decision == SandboxApprovalDecision::ForSession
            && escalation.kind == crate::chat::tools::EscalationKind::Unsandboxed
            && escalation.prefix_rule.is_some();
        return Ok(SandboxOverride::Approved {
            effect: Box::new(effect),
            kind: SandboxApprovalKind::Escalation,
            for_session,
            prefix: if for_session {
                escalation.prefix_rule
            } else {
                None
            },
        });
    }

    // 5. 规则文件 `prompt`。
    if let Some(evaluation) = prompt_evaluation {
        if plan.escalation == EscalationPolicy::Never {
            tracing::info!(
                target: "lx::agent::approval",
                call_id = %call.call_id,
                kind = "rule",
                command = %crate::chat::sandbox::command_preview(&request.args.cmd),
                "sandbox rule prompt rejected (policy never)"
            );
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                "sandbox escalation is disabled by settings",
            )
            .into_result(Vec::new()));
        }
        // 危险模式本来就不套沙箱：规则 Prompt 无额外意义。
        if plan.mode == SandboxMode::DangerFullAccess {
            return Ok(SandboxOverride::None);
        }
        let approval = SandboxApprovalRequest {
            kind: SandboxApprovalKind::Rule,
            command: request.args.cmd.clone(),
            from_cwd: None,
            cwd: cwd.display().to_string(),
            justification: evaluation.justification.unwrap_or_default(),
            prefix_rule: Some(evaluation.matched_prefix.clone()),
            additional: None,
            denial_excerpt: None,
            source: None,
        };
        let decision = approve(host, call, approval)
            .await
            .map_err(approval_failure)?;
        if decision == SandboxApprovalDecision::Denied {
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                "the user denied the exec policy prompt.",
            )
            .into_result(Vec::new()));
        }
        let for_session = decision == SandboxApprovalDecision::ForSession;
        return Ok(SandboxOverride::Approved {
            effect: Box::new(SandboxOverride::Unsandboxed),
            kind: SandboxApprovalKind::Rule,
            for_session,
            prefix: for_session.then_some(evaluation.matched_prefix),
        });
    }

    // 6. 默认沙箱执行。
    Ok(SandboxOverride::None)
}

/// 请求一次沙箱审批；先走 `PermissionRequest` Hook，未裁决再交 UI 弹窗。
async fn approve<H: AgentHost>(
    host: &mut H,
    call: &ReadyToolCall,
    approval: crate::chat::sandbox::SandboxApprovalRequest,
) -> Result<crate::chat::sandbox::SandboxApprovalDecision, HostError> {
    let tool_input: serde_json::Value =
        serde_json::from_str(&call.arguments_json).unwrap_or(serde_json::Value::Null);
    let hook_resp = host
        .run_hook(crate::chat::hooks::HookDispatchRequest::PermissionRequest {
            tool_name: call.name.clone(),
            tool_input,
            tool_use_id: Some(call.call_id.clone()),
        })
        .await;
    if let Some(decision) = hook_resp.permission_decision {
        return match decision {
            crate::chat::hooks::HookPermissionDecision::Allow => {
                Ok(crate::chat::sandbox::SandboxApprovalDecision::Once)
            }
            crate::chat::hooks::HookPermissionDecision::Deny { message } => {
                Err(HostError::Failed { code: message })
            }
        };
    }

    let (reply, receiver) = oneshot::channel();
    host.send(AgentHostRequest::ApproveSandbox {
        call_id: call.call_id.clone(),
        request: approval,
        reply,
    });
    match receiver.await {
        Ok(result) => result,
        Err(_) => Err(HostError::Cancelled),
    }
}

fn approval_failure(error: HostError) -> ToolExecutionResult {
    match error {
        HostError::Cancelled => {
            ToolFailure::new(ToolErrorCode::Cancelled, "cancelled").into_result(Vec::new())
        }
        HostError::Failed { code } => {
            ToolFailure::new(ToolErrorCode::SandboxDenied, code).into_result(Vec::new())
        }
    }
}

/// on-failure：识别沙箱拒绝并请求一次重试（design §8.5）。
#[allow(clippy::too_many_arguments)]
pub(super) async fn maybe_retry_on_denial<H, E>(
    host: &mut H,
    executor: &E,
    call: &ReadyToolCall,
    ticket: &ToolCallTicket,
    cwd: &Path,
    applied_override: Option<&crate::chat::sandbox::SandboxOverride>,
    result: ToolExecutionResult,
) -> ToolExecutionResult
where
    H: AgentHost,
    E: ToolExecutor,
{
    if call.name != "exec_command" {
        return result;
    }
    let Some(plan) = executor.sandbox_plan() else {
        return result;
    };
    if plan.escalation != crate::config::sandbox::EscalationPolicy::Ask || !plan.process_sandbox() {
        return result;
    }
    if applied_override.is_some_and(crate::chat::sandbox::SandboxOverride::is_unsandboxed) {
        return result;
    }
    let crate::chat::tools::ToolExecutionResult::Process(process) = &result else {
        return result;
    };
    if process.kind != crate::chat::process::ProcessResultKind::ExecCommand {
        return result;
    }
    if plan.command_is_approved(&process.command) {
        return result;
    }
    if !crate::chat::sandbox::denial::is_likely_sandbox_denied(process, true)
        || process
            .sandbox_retry
            .is_some_and(|retry| retry.kind == crate::chat::sandbox::SandboxApprovalKind::Retry)
    {
        return result;
    }
    let excerpt: String = process.output.chars().take(400).collect();
    tracing::info!(
        target: "lx::agent::approval",
        call_id = %call.call_id,
        command = %crate::chat::sandbox::command_preview(&process.command),
        "sandbox denial detected; requesting retry approval"
    );
    let request = crate::chat::sandbox::SandboxApprovalRequest {
        kind: crate::chat::sandbox::SandboxApprovalKind::Retry,
        command: process.command.clone(),
        from_cwd: None,
        cwd: process.cwd.clone(),
        justification: String::new(),
        prefix_rule: None,
        additional: None,
        denial_excerpt: Some(excerpt),
        source: None,
    };
    match approve(host, call, request).await {
        Ok(crate::chat::sandbox::SandboxApprovalDecision::Denied) => result,
        Ok(decision) => {
            let for_session = decision == crate::chat::sandbox::SandboxApprovalDecision::ForSession;
            let retried = executor
                .execute_tracked_sandboxed(
                    cwd,
                    call,
                    ticket,
                    crate::chat::sandbox::SandboxOverride::Unsandboxed,
                )
                .await;
            if let crate::chat::tools::ToolExecutionResult::Process(mut retried) = retried {
                retried.sandbox_retry = Some(crate::chat::sandbox::SandboxRetry {
                    approved: true,
                    for_session,
                    kind: crate::chat::sandbox::SandboxApprovalKind::Retry,
                    additional: false,
                    prefix_range: None,
                });
                crate::chat::tools::ToolExecutionResult::Process(retried)
            } else {
                result
            }
        }
        Err(HostError::Cancelled) => approval_failure(HostError::Cancelled),
        Err(HostError::Failed { code }) => {
            // 审批通道繁忙/不可用：保留第一次的沙箱失败原文，不伪装成审批拒绝。
            tracing::warn!(%code, "sandbox retry approval failed");
            result
        }
    }
}
