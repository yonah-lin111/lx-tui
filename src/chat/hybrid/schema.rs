//! `hybrid_agent` 工具的严格 JSON Schema 与轮次可用性增强。
//!
//! 所有给模型看的英文文案与参数上限均与 [`super`] 同源，严禁在别处重复定义。

use serde_json::{Value, json};

use crate::chat::tools::{ToolDecl, ToolSpec};

use super::adapters::ExternalAgentCatalogEntry;
use super::{
    HYBRID_TOOL_NAME, MAX_CONCURRENT_EXTERNAL_AGENTS, MAX_EXTERNAL_TASK_CHARS,
    MAX_EXTERNAL_TITLE_CHARS,
};

/// `hybrid_agent` 工具静态规格（全英文描述、`additionalProperties: false`）。
pub const fn hybrid_agent_spec() -> ToolSpec {
    ToolSpec::new(
        HYBRID_TOOL_NAME,
        "Manage external coding agents (such as `opencode`) as managed subagents over ACP \
         with a complete lifecycle. External agents always run asynchronously in the background \
         and deliver `<background-result kind=\"external\">` notifications automatically when \
         they finish or fail — never sleep, poll, or block waiting for them. Available actions: \
         `spawn` (launch a new isolated external agent instance with `agent`, `title`, `task`, \
         and optional `model`/`cwd`; returns `agent_id` immediately while running in background), \
         `send` (send a follow-up `message` to an `idle`, `running`, or resumed instance via `target`; \
         control delivery while `running` via `delivery`: `\"steer\"` injects at the next safe tool \
         boundary mid-turn without killing in-flight tools, `\"queue\"` (default) queues the message \
         to run after the current turn finishes, or `\"interrupt\"` / `interrupt: true` cancels the \
         active turn immediately and redirects to the new message), \
         `interrupt` (cancel an active turn via `target`, preserving partial output and leaving it `idle`), \
         `resume` (reattach a completed, failed, cancelled, or persisted instance via `target` \
         using ACP `session/load` so follow-up `send` continues its conversation), \
         `close` (stop and terminate an instance process cleanly via `target`), \
         `set_model` (switch the model of an active external instance via `target` and `model`), \
         `list` (list all external agent instances in this conversation). \
         A user-stopped external agent is final (`stopped_by_user: true`, `status=stopped`): \
         do not resume it, respawn a replacement, or send more work unless the user explicitly asks.",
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
            "delivery": {
                "type": "string",
                "enum": ["steer", "queue", "interrupt"],
                "default": "queue",
                "description": "Delivery mode for `send` while `running`: `steer` injects at the next safe tool boundary mid-turn; `queue` (default) runs after the current turn finishes; `interrupt` cancels the active turn immediately."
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
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}
