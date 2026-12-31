//! 工具执行统一参数级准入闸门（T2.2 / design §4.3）。
//!
//! 串行、并行（`tool_batch::execute_batch`）、Hook 改写参数后重判、无工具收尾阶段共用同一判定：
//! - 工具表显式禁用时（`tools_explicitly_disabled`）一律拒绝，绝不回退默认工具面；
//! - Plan 模式下拒绝任意写/进程/切目录/外部代理/进度清单/`enter_plan`；
//! - Plan 模式下仅允许主代理通过 `write`/`edit`/`apply_patch` 写入绑定计划文档，
//!   对多文件补丁逐一检查源路径与目标路径，拒绝删除、移动、软链接逃逸及任何越界目标（整批零写入）；
//! - Plan 模式下的 `spawn_agent` 仅允许派发只读 `explorer`；
//! - Plan / Explorer / BTW 下的 MCP 工具在执行期再次按只读策略与当前快照复核。

use std::path::Path;

use crate::chat::agent::{AgentRole, BaseRole};
use crate::chat::events::RequestPurpose;
use crate::chat::tools::{
    APPLY_PATCH_TOOL, INSPECT_COMMAND_TOOL, ToolErrorCode, ToolExecutionResult, ToolFailure,
    is_mcp_tool_allowed_in_plan, is_mcp_tool_read_only, is_read_only_mcp_arguments,
    parse_inspect_args_typed,
};
use crate::chat::work_mode::{WorkMode, is_path_allowed_in_plan};

use super::ReadyToolCall;
use super::context::ModelContext;
use super::tool_batch::call_allowed;

/// 返回 `None` 表示允许进入执行器；返回 `Some(ToolExecutionResult)` 表示拒绝（已含清晰英文原因）。
pub(super) fn check_tool_admission(
    context: &ModelContext,
    call: &ReadyToolCall,
    live_mcp: Option<&crate::mcp::McpToolSnapshot>,
) -> Option<ToolExecutionResult> {
    if context.tools_explicitly_disabled {
        return Some(deny(
            "Tool calls are disabled during the final summary step.",
        ));
    }
    if !call_allowed(context, &call.name) {
        return Some(
            ToolFailure::new(
                ToolErrorCode::InvalidArguments,
                format!(
                    "Tool '{}' is not available in the current mode or role.",
                    call.name
                ),
            )
            .into_result(Vec::new()),
        );
    }

    let is_explorer = matches!(
        context.request.purpose,
        RequestPurpose::Subagent(role) if role.base() == BaseRole::Explorer
    );
    let is_btw = matches!(context.request.purpose, RequestPurpose::Btw);
    let read_only_mcp_required = context.work_mode == WorkMode::Plan || is_explorer || is_btw;

    if read_only_mcp_required && call.name == crate::chat::tools::MCP_CALL_TOOL {
        let Some(snap) = live_mcp else {
            return Some(deny(
                "MCP tool call cannot be verified against a live read-only snapshot.",
            ));
        };
        let Some(raw_target) = extract_json_field(&call.arguments_json, "tool") else {
            return Some(deny(
                "mcp_call requires a non-empty 'tool' name to verify read-only permissions.",
            ));
        };
        let Some(entry) = crate::mcp::search::resolve_mcp_call_target(snap, &raw_target) else {
            return Some(deny(format!(
                "MCP tool '{}' is not present in the active MCP snapshot.",
                raw_target
            )));
        };
        let mcp_allowed = if context.work_mode == WorkMode::Plan && !is_explorer && !is_btw {
            is_mcp_tool_allowed_in_plan(entry, context.plan_mode_config())
        } else {
            is_mcp_tool_read_only(entry)
        };
        if !mcp_allowed {
            return Some(deny(format!(
                "MCP tool '{}' is not permitted in read-only mode.",
                entry.qualified
            )));
        }
        let target_args_json = serde_json::from_str::<serde_json::Value>(&call.arguments_json)
            .ok()
            .and_then(|v| v.get("arguments").cloned())
            .and_then(|v| serde_json::to_string(&v).ok())
            .unwrap_or_else(|| "{}".to_string());
        if let Err(reason) =
            is_read_only_mcp_arguments(&entry.server, &entry.raw_name, &target_args_json)
        {
            return Some(deny(reason));
        }
    }

    if read_only_mcp_required && call.name.starts_with("mcp__") {
        let Some(snap) = live_mcp else {
            return Some(deny(format!(
                "MCP tool '{}' cannot be verified against a live read-only snapshot.",
                call.name
            )));
        };
        let Some(entry) = snap.tools().iter().find(|t| t.qualified == call.name) else {
            return Some(deny(format!(
                "MCP tool '{}' is not present in the active MCP snapshot.",
                call.name
            )));
        };
        let mcp_allowed = if context.work_mode == WorkMode::Plan && !is_explorer && !is_btw {
            is_mcp_tool_allowed_in_plan(entry, context.plan_mode_config())
        } else {
            is_mcp_tool_read_only(entry)
        };
        if !mcp_allowed {
            return Some(deny(format!(
                "MCP tool '{}' is not permitted in read-only mode.",
                call.name
            )));
        }
        if let Err(reason) =
            is_read_only_mcp_arguments(&entry.server, &entry.raw_name, &call.arguments_json)
        {
            return Some(deny(reason));
        }
    }

    if is_explorer
        && (crate::chat::plan::is_todo_tool_name(&call.name)
            || matches!(
                call.name.as_str(),
                "write"
                    | "edit"
                    | "apply_patch"
                    | "exec_command"
                    | "write_stdin"
                    | "change_directory"
                    | "hybrid_agent"
                    | "enter_plan"
                    | "bind_plan_docs"
                    | "request_build"
            ))
    {
        return Some(deny(format!(
            "Explorer subagents are strictly read-only and cannot call '{}'.",
            call.name
        )));
    }

    if context.work_mode == WorkMode::Build
        && (call.name == crate::chat::work_mode::REQUEST_BUILD_TOOL
            || call.name == crate::chat::work_mode::BIND_PLAN_DOCS_TOOL)
    {
        return Some(deny(format!(
            "Tool '{}' is only available in Plan mode; call enter_plan first.",
            call.name
        )));
    }

    if context.work_mode == WorkMode::Plan {
        return check_plan_mode_admission(context, call);
    }

    None
}

fn check_plan_mode_admission(
    context: &ModelContext,
    call: &ReadyToolCall,
) -> Option<ToolExecutionResult> {
    let plan_cfg = context.plan_mode_config();
    if crate::chat::plan::is_todo_tool_name(&call.name) {
        return Some(deny(format!(
            "Tool '{}' is disabled in Plan mode; submit a proposal via request_build and wait for user approval to enter Build mode.",
            call.name
        )));
    }
    match call.name.as_str() {
        "exec_command" | "write_stdin" | "hybrid_agent" | "send_input" | "resume_agent" => {
            Some(deny(format!(
                "Tool '{}' is disabled in Plan mode; submit a proposal via request_build and wait for user approval to enter Build mode.",
                call.name
            )))
        }
        "change_directory" => {
            if plan_cfg.is_builtin_enabled("change_directory") {
                None
            } else {
                Some(deny(
                    "Tool 'change_directory' is disabled in Plan mode; enable it in Settings -> Plan Mode or submit a proposal via request_build.",
                ))
            }
        }
        name if name == INSPECT_COMMAND_TOOL => {
            if !plan_cfg.is_builtin_enabled(INSPECT_COMMAND_TOOL) {
                return Some(deny(
                    "Tool 'inspect_command' is disabled in Plan mode settings.",
                ));
            }
            if let Err(err) = parse_inspect_args_typed(
                &call.arguments_json,
                Some(&plan_cfg.inspect_programs),
                Some(&context.cwd),
            ) {
                return Some(err.to_tool_failure().into_result(Vec::new()));
            }
            None
        }
        "write" | "edit" => {
            if context.is_subagent() {
                return Some(deny("Subagents cannot write plan documents in Plan mode."));
            }
            if call.name == "edit"
                && extract_json_path(&call.arguments_json).is_none()
                && let Some(patch_text) = extract_json_field(&call.arguments_json, "patch")
            {
                return validate_patch_paths_for_plan(context, &patch_text);
            }
            let Some(path) = extract_json_path(&call.arguments_json) else {
                return Some(deny(format!(
                    "Tool '{}' requires a valid target path to verify Plan mode bound documents.",
                    call.name
                )));
            };
            if !is_path_allowed_in_plan(context.cwd(), Path::new(&path), context.plan_bound_docs())
            {
                let hint = if context.plan_bound_docs().is_empty() {
                    " Call bind_plan_docs(files=[...]) to bind .md/.txt plan documents first."
                } else {
                    ""
                };
                return Some(deny(format!(
                    "Plan mode blocks writing '{}': only explicitly bound plan documents may be modified before Build approval.{hint}",
                    path
                )));
            }
            None
        }
        name if name == APPLY_PATCH_TOOL => {
            if context.is_subagent() {
                return Some(deny("Subagents cannot apply patches in Plan mode."));
            }
            let Some(patch_text) = extract_json_field(&call.arguments_json, "patch") else {
                return Some(deny(
                    "apply_patch requires a patch string to verify Plan mode bound documents.",
                ));
            };
            validate_patch_paths_for_plan(context, &patch_text)
        }
        "spawn_agent" => {
            if !plan_cfg.is_builtin_enabled("spawn_agent") {
                return Some(deny(
                    "Tool 'spawn_agent' is disabled in Plan mode settings.",
                ));
            }
            let role = extract_spawn_role(&call.arguments_json);
            if role != Some(AgentRole::Explorer) {
                return Some(deny(
                    "Plan mode only permits spawning read-only 'explorer' subagents.",
                ));
            }
            None
        }
        "interrupt_agent" | "close_agent" | "list_agents" | "cancel_agent_input" => {
            if !plan_cfg.is_builtin_enabled("spawn_agent") {
                return Some(deny(format!(
                    "Tool '{}' is disabled in Plan mode settings.",
                    call.name
                )));
            }
            None
        }
        "web_search" | "curr_time" => {
            if !plan_cfg.is_builtin_enabled(call.name.as_str()) {
                return Some(deny(format!(
                    "Tool '{}' is disabled in Plan mode settings.",
                    call.name
                )));
            }
            None
        }
        name if name == crate::chat::tools::ASK_TOOL
            || name == crate::chat::tools::ASK_ASYNC_TOOL =>
        {
            if !plan_cfg.is_builtin_enabled("ask") {
                return Some(deny(format!(
                    "Tool '{}' is disabled in Plan mode settings.",
                    call.name
                )));
            }
            None
        }
        "list_resources" | "list_resource_templates" | "read_resource" => {
            if !plan_cfg.is_builtin_enabled("mcp_resources") {
                return Some(deny(format!(
                    "Tool '{}' is disabled in Plan mode settings.",
                    call.name
                )));
            }
            None
        }
        _ => None,
    }
}

fn extract_json_path(raw: &str) -> Option<String> {
    extract_json_field(raw, "path")
}

fn extract_json_field(raw: &str, field: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    val.get(field)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_spawn_role(raw: &str) -> Option<AgentRole> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let role_str = val
        .get("role")
        .or_else(|| val.get("agent_type"))
        .and_then(serde_json::Value::as_str)?;
    AgentRole::parse(role_str)
}

fn validate_patch_paths_for_plan(
    context: &ModelContext,
    patch_text: &str,
) -> Option<ToolExecutionResult> {
    let hunks = match crate::chat::tools::patch::parse(patch_text) {
        Ok(hunks) => hunks,
        Err(failure) => {
            return Some(deny(format!(
                "Plan mode rejected unparseable patch: {}",
                failure.message
            )));
        }
    };
    if hunks.is_empty() {
        return Some(deny("Plan mode rejected empty patch."));
    }
    for hunk in &hunks {
        match hunk {
            crate::chat::tools::patch::Hunk::Delete { path } => {
                return Some(deny(format!(
                    "Plan mode forbids deleting files ('{}').",
                    path.display()
                )));
            }
            crate::chat::tools::patch::Hunk::Add { path, .. } => {
                if !is_path_allowed_in_plan(context.cwd(), path, context.plan_bound_docs()) {
                    return Some(deny(format!(
                        "Plan mode blocks adding '{}': outside bound plan documents.",
                        path.display()
                    )));
                }
            }
            crate::chat::tools::patch::Hunk::Update { path, move_to, .. } => {
                if move_to.is_some() {
                    return Some(deny(format!(
                        "Plan mode forbids moving/renaming files ('{}').",
                        path.display()
                    )));
                }
                if !is_path_allowed_in_plan(context.cwd(), path, context.plan_bound_docs()) {
                    return Some(deny(format!(
                        "Plan mode blocks updating '{}': outside bound plan documents.",
                        path.display()
                    )));
                }
            }
        }
    }
    None
}

/// 判断某次 MCP 调用（`mcp_call` 或 `mcp__*`）是否在当前快照中明确证实为只读。
/// 未知或缺失快照时一律返回 `false`（按可能改变状态处理，绝不按工具名猜测）。
pub(super) fn is_confirmed_read_only_mcp_call(
    call: &ReadyToolCall,
    live_mcp: Option<&crate::mcp::McpToolSnapshot>,
) -> bool {
    let Some(snap) = live_mcp else {
        return false;
    };
    if call.name == crate::chat::tools::MCP_CALL_TOOL {
        let Some(raw_target) = extract_json_field(&call.arguments_json, "tool") else {
            return false;
        };
        let Some(entry) = crate::mcp::search::resolve_mcp_call_target(snap, &raw_target) else {
            return false;
        };
        if !is_mcp_tool_read_only(entry) {
            return false;
        }
        let target_args_json = serde_json::from_str::<serde_json::Value>(&call.arguments_json)
            .ok()
            .and_then(|v| v.get("arguments").cloned())
            .and_then(|v| serde_json::to_string(&v).ok())
            .unwrap_or_else(|| "{}".to_string());
        return is_read_only_mcp_arguments(&entry.server, &entry.raw_name, &target_args_json)
            .is_ok();
    }
    if call.name.starts_with("mcp__") {
        let Some(entry) = snap.tools().iter().find(|t| t.qualified == call.name) else {
            return false;
        };
        return is_mcp_tool_read_only(entry)
            && is_read_only_mcp_arguments(&entry.server, &entry.raw_name, &call.arguments_json)
                .is_ok();
    }
    false
}

fn deny(message: impl Into<String>) -> ToolExecutionResult {
    ToolFailure::new(ToolErrorCode::PermissionDenied, message.into()).into_result(Vec::new())
}

#[cfg(test)]
mod tests;
