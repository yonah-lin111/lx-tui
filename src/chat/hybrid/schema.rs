//! `hybrid_agent` 工具的严格 JSON Schema 与轮次可用性增强。
//!
//! 所有给模型看的英文文案与参数上限均与 [`super`] 同源，严禁在别处重复定义。

use serde_json::{Value, json};

use crate::chat::tools::{ToolDecl, ToolSpec};

use super::adapters::ExternalAgentCatalogEntry;
use super::{
    DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS, HYBRID_TOOL_NAME, MAX_CONCURRENT_EXTERNAL_AGENTS,
    MAX_EXTERNAL_TASK_CHARS, MAX_EXTERNAL_TITLE_CHARS, MAX_EXTERNAL_WAIT_TARGETS,
    MAX_EXTERNAL_WAIT_TIMEOUT_MS,
};

/// `hybrid_agent` 工具静态规格（全英文描述、`additionalProperties: false`）。
pub const fn hybrid_agent_spec() -> ToolSpec {
    ToolSpec::new(
        HYBRID_TOOL_NAME,
        "Manage external coding agents (such as `opencode`) as managed subagents over ACP \
         with a complete lifecycle. Available actions: \
         `spawn` (launch a new isolated external agent instance with `agent`, `title`, `task`, \
         and optional `model`/`cwd`; returns `agent_id` immediately while running in background), \
         `send` (send a follow-up `message` to an `idle`, `running`, or resumed instance via `target`; \
         when `running`, queues the message by default to run automatically once the current turn finishes, \
         or pass `interrupt: true` to cancel the active turn immediately and redirect it to the new message), \
         `wait` (optional synchronous wait for one or more external agents via `targets` or all active \
         external agents when omitted, with `wait_for` = `all`|`any` and optional `timeout_ms`; external \
         agents automatically wake you with `<external_agent_report>` when they finish or fail, so only \
         use `wait` when you strictly need blocking synchronization within this turn), \
         `interrupt` (cancel an active turn via `target`, preserving partial output and leaving it `idle`), \
         `resume` (reattach a completed, failed, cancelled, or persisted instance via `target` \
         using ACP `session/load` so follow-up `send` continues its conversation), \
         `close` (stop and terminate an instance process cleanly via `target`), \
         `set_model` (switch the model of an active external instance via `target` and `model`), \
         `list` (list all external agent instances in this conversation). \
         A user-stopped external agent is final (`stopped_by_user: true`, `status=stopped`): \
         do not resume it, respawn a replacement, send more work, or wait again unless the user explicitly asks.",
        hybrid_agent_parameters,
    )
}

/// 将本机探测到的外部 Agent 安装/缺失状态追加到 `hybrid_agent` 工具描述中（全英文）。
pub fn enrich_hybrid_tool_decl(decl: &mut ToolDecl, catalog: &[ExternalAgentCatalogEntry]) {
    if decl.name != HYBRID_TOOL_NAME {
        return;
    }
    if catalog.is_empty() {
        decl.description.push_str(&format!(
            "\n\nConcurrency limit: at most {MAX_CONCURRENT_EXTERNAL_AGENTS} concurrent external \
             agents per conversation.\nInstalled external agents: none registered."
        ));
        return;
    }

    let mut installed = Vec::new();
    let mut missing = Vec::new();
    for entry in catalog {
        if entry.installed {
            installed.push(format!("`{}` ({}, ready)", entry.id, entry.display_name));
        } else if entry.requires_adapter {
            missing.push(format!(
                "`{}` ({}, ACP adapter not installed; install via Settings -> Agents)",
                entry.id, entry.display_name
            ));
        } else {
            missing.push(format!(
                "`{}` ({}, not found in PATH; install via Settings -> Agents)",
                entry.id, entry.display_name
            ));
        }
    }

    let installed_line = if installed.is_empty() {
        "none".to_string()
    } else {
        installed.join(", ")
    };
    decl.description.push_str(&format!(
        "\n\nConcurrency limit: at most {MAX_CONCURRENT_EXTERNAL_AGENTS} concurrent external \
         agents per conversation.\nInstalled external agents: {installed_line}."
    ));
    if !missing.is_empty() {
        decl.description.push_str(&format!(
            "\nUnavailable external agents: {}.",
            missing.join(", ")
        ));
    }
}

/// `hybrid_agent` 参数 JSON Schema（严格模式）。
fn hybrid_agent_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": [
                    "spawn",
                    "send",
                    "wait",
                    "interrupt",
                    "resume",
                    "close",
                    "set_model",
                    "list"
                ],
                "description": "Lifecycle action to perform on external agents."
            },
            "agent": {
                "type": "string",
                "minLength": 1,
                "description": "External agent provider ID for `spawn` (e.g. `opencode`)."
            },
            "target": {
                "type": "string",
                "minLength": 1,
                "description": "Target external `agent_id` (or short prefix/label) for `send`, `interrupt`, `resume`, `close`, or `set_model`."
            },
            "targets": {
                "type": "array",
                "items": { "type": "string" },
                "maxItems": MAX_EXTERNAL_WAIT_TARGETS,
                "description": "Target external `agent_id` list for `wait`; omit or pass an empty array to wait for all active external agents."
            },
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_EXTERNAL_TITLE_CHARS,
                "description": "Short human-readable task title (required for `spawn`)."
            },
            "task": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_EXTERNAL_TASK_CHARS,
                "description": "Initial task prompt for `spawn`."
            },
            "message": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_EXTERNAL_TASK_CHARS,
                "description": "Follow-up prompt for `send`."
            },
            "interrupt": {
                "type": "boolean",
                "default": false,
                "description": "For `send` while the external agent is `running`: when true, cancels the active turn immediately and starts the new message; when false (default), queues the message to run automatically as soon as the current turn finishes."
            },
            "model": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "External agent model for `spawn` (e.g. `provider/model`) or the target model for `set_model`; for `set_model` it must match one of the instance's available models when the agent reports a list."
            },
            "cwd": {
                "type": "string",
                "minLength": 1,
                "description": "Optional working directory relative to the workspace or an absolute path for `spawn` (defaults to current workspace cwd)."
            },
            "wait_for": {
                "type": "string",
                "enum": ["all", "any"],
                "default": "all",
                "description": "Completion condition for `wait` (`all` or `any`, default `all`)."
            },
            "timeout_ms": {
                "type": "integer",
                "minimum": 1000,
                "maximum": MAX_EXTERNAL_WAIT_TIMEOUT_MS,
                "default": DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS,
                "description": "Wait timeout in milliseconds for `wait` (default 30000, max 300000)."
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}
