//! Hook stdout JSON / 纯文本输出解析与事件语义校验。

use serde_json::Value;

use super::protocol::{
    BlockDecisionWire, HookUniversalOutputWire, InterruptOutputWire, PermissionRequestBehaviorWire,
    PermissionRequestDecisionWire, PermissionRequestOutputWire, PostToolUseHookSpecificOutputWire,
    PostToolUseOutputWire, PreToolUseDecisionWire, PreToolUseHookSpecificOutputWire,
    PreToolUseOutputWire, PreToolUsePermissionDecisionWire, SessionStartOutputWire, StopOutputWire,
    SubagentStartOutputWire, UniversalOnlyOutputWire, UserPromptSubmitOutputWire,
};
use super::types::HookPermissionDecision;

#[derive(Debug, Clone)]
pub struct UniversalOutput {
    pub continue_processing: bool,
    pub stop_reason: Option<String>,
    pub suppress_output: bool,
    pub system_message: Option<String>,
}

impl From<HookUniversalOutputWire> for UniversalOutput {
    fn from(value: HookUniversalOutputWire) -> Self {
        Self {
            continue_processing: value.r#continue,
            stop_reason: value.stop_reason,
            suppress_output: value.suppress_output,
            system_message: value.system_message,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionStartOutput {
    pub universal: UniversalOutput,
    pub additional_context: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreToolUseOutput {
    pub universal: UniversalOutput,
    pub block_reason: Option<String>,
    pub additional_context: Option<String>,
    pub updated_input: Option<Value>,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PermissionRequestOutput {
    pub universal: UniversalOutput,
    pub decision: Option<HookPermissionDecision>,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PostToolUseOutput {
    pub universal: UniversalOutput,
    pub should_block: bool,
    pub reason: Option<String>,
    pub invalid_block_reason: Option<String>,
    pub additional_context: Option<String>,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UserPromptSubmitOutput {
    pub universal: UniversalOutput,
    pub should_block: bool,
    pub reason: Option<String>,
    pub invalid_block_reason: Option<String>,
    pub additional_context: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StopOutput {
    pub universal: UniversalOutput,
    pub should_block: bool,
    pub reason: Option<String>,
    pub invalid_block_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StatelessHookOutput {
    pub universal: UniversalOutput,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InterruptOutput {
    pub system_message: Option<String>,
}

/// 判断输出文本是否形似 JSON（以 `{` 或 `[` 开头）。
pub fn looks_like_json(stdout: &str) -> bool {
    let trimmed = stdout.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

pub fn parse_session_start(stdout: &str) -> Option<SessionStartOutput> {
    let wire: SessionStartOutputWire = parse_json(stdout)?;
    Some(SessionStartOutput {
        universal: UniversalOutput::from(wire.universal),
        additional_context: wire
            .hook_specific_output
            .and_then(|output| output.additional_context),
    })
}

pub fn parse_subagent_start(stdout: &str) -> Option<SessionStartOutput> {
    let wire: SubagentStartOutputWire = parse_json(stdout)?;
    Some(SessionStartOutput {
        universal: UniversalOutput::from(wire.universal),
        additional_context: wire
            .hook_specific_output
            .and_then(|output| output.additional_context),
    })
}

pub fn parse_user_prompt_submit(stdout: &str) -> Option<UserPromptSubmitOutput> {
    let wire: UserPromptSubmitOutputWire = parse_json(stdout)?;
    let should_block = matches!(wire.decision, Some(BlockDecisionWire::Block));
    let invalid_block_reason =
        if should_block && wire.reason.as_deref().and_then(trimmed_reason).is_none() {
            Some("UserPromptSubmit hook returned decision:block without a non-empty reason".into())
        } else {
            None
        };
    let additional_context = wire
        .hook_specific_output
        .and_then(|output| output.additional_context);
    Some(UserPromptSubmitOutput {
        universal: UniversalOutput::from(wire.universal),
        should_block: should_block && invalid_block_reason.is_none(),
        reason: wire.reason,
        invalid_block_reason,
        additional_context,
    })
}

pub fn parse_pre_tool_use(stdout: &str) -> Option<PreToolUseOutput> {
    let PreToolUseOutputWire {
        universal: universal_wire,
        decision,
        reason,
        hook_specific_output,
    } = parse_json(stdout)?;
    let universal = UniversalOutput::from(universal_wire);
    let hook_specific = hook_specific_output.as_ref();
    let additional_context = hook_specific.and_then(|output| output.additional_context.clone());
    let use_hook_specific = hook_specific.is_some_and(|output| {
        output.permission_decision.is_some()
            || output.permission_decision_reason.is_some()
            || output.updated_input.is_some()
    });
    let invalid_reason = unsupported_pre_tool_use_universal(&universal).or_else(|| {
        if use_hook_specific {
            hook_specific.and_then(unsupported_pre_tool_use_specific)
        } else {
            unsupported_pre_tool_use_legacy(decision.as_ref(), reason.as_deref())
        }
    });
    let block_reason = if invalid_reason.is_none() {
        if use_hook_specific {
            hook_specific.and_then(|output| match output.permission_decision {
                Some(PreToolUsePermissionDecisionWire::Deny) => output
                    .permission_decision_reason
                    .as_deref()
                    .and_then(trimmed_reason),
                _ => None,
            })
        } else {
            match decision.as_ref() {
                Some(PreToolUseDecisionWire::Block) => reason.as_deref().and_then(trimmed_reason),
                Some(PreToolUseDecisionWire::Approve) | None => None,
            }
        }
    } else {
        None
    };
    let updated_input = if invalid_reason.is_none() {
        hook_specific.and_then(|output| {
            matches!(
                output.permission_decision,
                Some(PreToolUsePermissionDecisionWire::Allow)
            )
            .then(|| output.updated_input.clone())
            .flatten()
        })
    } else {
        None
    };

    Some(PreToolUseOutput {
        universal,
        block_reason,
        additional_context,
        updated_input,
        invalid_reason,
    })
}

pub fn parse_permission_request(stdout: &str) -> Option<PermissionRequestOutput> {
    let wire: PermissionRequestOutputWire = parse_json(stdout)?;
    let universal = UniversalOutput::from(wire.universal);
    let hook_specific = wire.hook_specific_output.as_ref();
    let decision_wire = hook_specific.and_then(|output| output.decision.as_ref());
    let invalid_reason = unsupported_permission_request_universal(&universal)
        .or_else(|| unsupported_permission_request_decision(decision_wire));
    let decision = if invalid_reason.is_none() {
        decision_wire.map(to_permission_decision)
    } else {
        None
    };
    Some(PermissionRequestOutput {
        universal,
        decision,
        invalid_reason,
    })
}

pub fn parse_post_tool_use(stdout: &str) -> Option<PostToolUseOutput> {
    let wire: PostToolUseOutputWire = parse_json(stdout)?;
    let universal = UniversalOutput::from(wire.universal);
    let invalid_reason = unsupported_post_tool_use_universal(&universal).or_else(|| {
        wire.hook_specific_output
            .as_ref()
            .and_then(unsupported_post_tool_use_specific)
    });
    let should_block = matches!(wire.decision, Some(BlockDecisionWire::Block));
    let invalid_block_reason =
        if should_block && wire.reason.as_deref().and_then(trimmed_reason).is_none() {
            Some("PostToolUse hook returned decision:block without a non-empty reason".into())
        } else if !should_block && universal.continue_processing && wire.reason.is_some() {
            Some("PostToolUse hook returned reason without decision".into())
        } else {
            None
        };
    let additional_context = wire
        .hook_specific_output
        .and_then(|output| output.additional_context);
    Some(PostToolUseOutput {
        universal,
        should_block: should_block && invalid_reason.is_none() && invalid_block_reason.is_none(),
        reason: wire.reason,
        invalid_block_reason,
        additional_context,
        invalid_reason,
    })
}

pub fn parse_universal_only(stdout: &str) -> Option<StatelessHookOutput> {
    let wire: UniversalOnlyOutputWire = parse_json(stdout)?;
    Some(StatelessHookOutput {
        universal: UniversalOutput::from(wire.universal),
        invalid_reason: None,
    })
}

pub fn parse_stop(stdout: &str, event_label: &str) -> Option<StopOutput> {
    let wire: StopOutputWire = parse_json(stdout)?;
    let should_block = matches!(wire.decision, Some(BlockDecisionWire::Block));
    let invalid_block_reason =
        if should_block && wire.reason.as_deref().and_then(trimmed_reason).is_none() {
            Some(format!(
                "{event_label} hook returned decision:block without a non-empty reason"
            ))
        } else {
            None
        };
    Some(StopOutput {
        universal: UniversalOutput::from(wire.universal),
        should_block: should_block && invalid_block_reason.is_none(),
        reason: wire.reason,
        invalid_block_reason,
    })
}

pub fn parse_interrupt(stdout: &str) -> Option<InterruptOutput> {
    let wire: InterruptOutputWire = parse_json(stdout)?;
    Some(InterruptOutput {
        system_message: wire.system_message,
    })
}

fn parse_json<T>(stdout: &str) -> Option<T>
where
    T: for<'de> serde::Deserialize<'de>,
{
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    if !value.is_object() {
        return None;
    }
    serde_json::from_value(value).ok()
}

fn unsupported_pre_tool_use_universal(universal: &UniversalOutput) -> Option<String> {
    if !universal.continue_processing {
        Some("PreToolUse hook returned unsupported continue:false".to_string())
    } else if universal.stop_reason.is_some() {
        Some("PreToolUse hook returned unsupported stopReason".to_string())
    } else if universal.suppress_output {
        Some("PreToolUse hook returned unsupported suppressOutput".to_string())
    } else {
        None
    }
}

fn unsupported_permission_request_universal(universal: &UniversalOutput) -> Option<String> {
    if !universal.continue_processing {
        Some("PermissionRequest hook returned unsupported continue:false".to_string())
    } else if universal.stop_reason.is_some() {
        Some("PermissionRequest hook returned unsupported stopReason".to_string())
    } else if universal.suppress_output {
        Some("PermissionRequest hook returned unsupported suppressOutput".to_string())
    } else {
        None
    }
}

fn unsupported_post_tool_use_universal(universal: &UniversalOutput) -> Option<String> {
    if universal.suppress_output {
        Some("PostToolUse hook returned unsupported suppressOutput".to_string())
    } else {
        None
    }
}

fn unsupported_pre_tool_use_specific(output: &PreToolUseHookSpecificOutputWire) -> Option<String> {
    if output.updated_input.is_some()
        && !matches!(
            output.permission_decision,
            Some(PreToolUsePermissionDecisionWire::Allow)
        )
    {
        return Some(
            "PreToolUse hook returned updatedInput without permissionDecision:allow".to_string(),
        );
    }
    match output.permission_decision {
        Some(PreToolUsePermissionDecisionWire::Allow) => output
            .updated_input
            .is_none()
            .then(|| "PreToolUse hook returned unsupported permissionDecision:allow".to_string()),
        Some(PreToolUsePermissionDecisionWire::Ask) => {
            Some("PreToolUse hook returned unsupported permissionDecision:ask".to_string())
        }
        Some(PreToolUsePermissionDecisionWire::Deny) => output
            .permission_decision_reason
            .as_deref()
            .and_then(trimmed_reason)
            .is_none()
            .then(|| {
                "PreToolUse hook returned permissionDecision:deny without a non-empty permissionDecisionReason"
                    .to_string()
            }),
        None => output.permission_decision_reason.as_ref().map(|_| {
            "PreToolUse hook returned permissionDecisionReason without permissionDecision"
                .to_string()
        }),
    }
}

fn unsupported_pre_tool_use_legacy(
    decision: Option<&PreToolUseDecisionWire>,
    reason: Option<&str>,
) -> Option<String> {
    match decision {
        Some(PreToolUseDecisionWire::Approve) => {
            Some("PreToolUse hook returned unsupported decision:approve".to_string())
        }
        Some(PreToolUseDecisionWire::Block) => {
            if reason.and_then(trimmed_reason).is_none() {
                Some("PreToolUse hook returned decision:block without a non-empty reason".into())
            } else {
                None
            }
        }
        None => reason.map(|_| "PreToolUse hook returned reason without decision".to_string()),
    }
}

fn unsupported_permission_request_decision(
    decision: Option<&PermissionRequestDecisionWire>,
) -> Option<String> {
    let decision = decision?;
    if decision.updated_input.is_some() {
        Some("PermissionRequest hook returned unsupported updatedInput".to_string())
    } else if decision.updated_permissions.is_some() {
        Some("PermissionRequest hook returned unsupported updatedPermissions".to_string())
    } else if decision.interrupt {
        Some("PermissionRequest hook returned unsupported interrupt:true".to_string())
    } else {
        None
    }
}

fn unsupported_post_tool_use_specific(
    output: &PostToolUseHookSpecificOutputWire,
) -> Option<String> {
    output
        .updated_mcp_tool_output
        .as_ref()
        .map(|_| "PostToolUse hook returned unsupported updatedMCPToolOutput".to_string())
}

fn to_permission_decision(decision: &PermissionRequestDecisionWire) -> HookPermissionDecision {
    match decision.behavior {
        PermissionRequestBehaviorWire::Allow => HookPermissionDecision::Allow,
        PermissionRequestBehaviorWire::Deny => HookPermissionDecision::Deny {
            message: decision
                .message
                .as_deref()
                .and_then(trimmed_reason)
                .unwrap_or_else(|| "PermissionRequest hook denied approval".to_string()),
        },
    }
}

pub fn trimmed_reason(reason: &str) -> Option<String> {
    let trimmed = reason.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}
