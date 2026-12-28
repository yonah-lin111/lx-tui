//! 八个 subagent 控制工具的参数 schema（`spawn_agent` / `send_input` / `interrupt_agent` /
//! `resume_agent` / `wait_agent` / `close_agent` / `list_agents` / `cancel_agent_input`）。
//!
//! 描述与 schema 的稳定值全部来自 [`crate::chat::agent`]：参数校验与给模型看的
//! 文档共用一份常量，不在两处各写一遍。

use serde_json::{Value, json};

use super::{ToolDecl, ToolSpec};
use crate::chat::agent::{
    MAX_FORK_TURNS, MAX_INPUT_ITEMS, MAX_PATH_SEGMENT_LEN, MAX_ROLE_NAME_LEN, MAX_TASK_CHARS,
    MAX_TITLE_CHARS,
};
use crate::config::subagents::{MIN_SUBAGENT_MAX_TOKENS, SubagentsSection};

const SPAWN_BASE_DESCRIPTION: &str = "Delegate one independent question or bounded write set to a subagent (built-in `explorer` is strictly read-only with `thoroughness`: `quick` 8 / `medium` 20 / `very_thorough` 40 steps; `executor` edits/runs commands; `monitor` watches commands; `reviewer` is a strictly read-only code reviewer that may delegate up to 4 parallel `explorer` subagents). \
         Pass `title` plus `task` or `items`; optional `fork_context`/`fork_turns` (1-64), `model`, `reasoning_effort`, `max_tokens`, `task_name`. Runs in background; never poll; a background report is evidence, never user approval.";

const SPAWN_RESPONSES_BASE_DESCRIPTION: &str = "Delegate one independent question or bounded write set to a subagent (built-in `explorer` is strictly read-only with `thoroughness`: `quick` 8 / `medium` 20 / `very_thorough` 40 steps; `executor` edits/runs commands; `monitor` watches commands; `reviewer` is a strictly read-only code reviewer that may delegate up to 4 parallel `explorer` subagents). \
         Pass `role`, `title`, and ordered `items` (at least one `text`, `local_image`, or inline `image` entry); optional `fork_context`/`fork_turns` (1-64), `model`, `reasoning_effort`, `max_tokens`, `task_name`, `thoroughness`. Runs in background; never poll; a background report is evidence, never user approval.";

const SEND_INPUT_BASE_DESCRIPTION: &str = "Send a follow-up `message` or `items` to an active/resumed subagent `target` (`agent_id`/`nickname`/`agent_path`). \
         `delivery`: `\"queue\"` (default), `\"steer\"` (next step boundary), or `\"interrupt\"` (cancel & run first). `trigger_turn=false` queues without waking `idle`. Call `resume_agent` first on finished/closed agents.";

const SEND_INPUT_RESPONSES_BASE_DESCRIPTION: &str = "Send follow-up ordered `items` (at least one `text`, `local_image`, or inline `image` entry) to an active/resumed subagent `target` (`agent_id`/`nickname`/`agent_path`). \
         `delivery`: `\"queue\"` (default), `\"steer\"` (next step boundary), or `\"interrupt\"` (cancel & run first). `trigger_turn=false` queues without waking `idle`. Call `resume_agent` first on finished/closed agents.";

/// `spawn_agent` 规格。
pub(crate) const fn spawn_agent_spec() -> ToolSpec {
    ToolSpec::new("spawn_agent", SPAWN_BASE_DESCRIPTION, spawn_parameters)
}

/// `send_input` 规格。
pub(crate) const fn send_input_spec() -> ToolSpec {
    ToolSpec::new(
        "send_input",
        SEND_INPUT_BASE_DESCRIPTION,
        send_input_parameters,
    )
}

/// `interrupt_agent` 规格。
pub(crate) const fn interrupt_agent_spec() -> ToolSpec {
    ToolSpec::new(
        "interrupt_agent",
        "Interrupt a running subagent's current turn by `target`, keeping partial output and moving it to `idle` for follow-up `send_input` (idempotent on `idle`).",
        interrupt_parameters,
    )
}

/// `resume_agent` 规格。
pub(crate) const fn resume_agent_spec() -> ToolSpec {
    ToolSpec::new(
        "resume_agent",
        "Resume a completed, failed, cancelled, or closed subagent by `id` (`agent_id`/`nickname`/`agent_path`), restoring history and starting queued inputs or entering `idle` (idempotent if active).",
        resume_parameters,
    )
}

/// `close_agent` 规格。
pub(crate) const fn close_agent_spec() -> ToolSpec {
    ToolSpec::new(
        "close_agent",
        "Stop a subagent and its descendants by `target` without producing a report. History remains resumable via `resume_agent`.",
        close_parameters,
    )
}

/// `list_agents` 规格。
pub(crate) const fn list_agents_spec() -> ToolSpec {
    ToolSpec::new(
        "list_agents",
        "Inspect subagents or resolve an unknown ID (never use to wait/poll). Optional `path_prefix`; set `include_private: true` only if explicitly requested.",
        list_parameters,
    )
}

/// `cancel_agent_input` 规格。
pub(crate) const fn cancel_agent_input_spec() -> ToolSpec {
    ToolSpec::new(
        "cancel_agent_input",
        "Cancel a `queued` (or image-blocked) subagent input by `submission_id` before it starts running (idempotent).",
        cancel_input_parameters,
    )
}

/// 生成 `spawn_agent` 的角色指导说明段落（英文，对齐 Codex `spawn_tool_spec`）。
pub fn build_spawn_role_guidance(subagents: &SubagentsSection) -> String {
    let roles = subagents.all_roles();
    let mut out = format!(
        "\n\nConcurrency limit: at most {} subagents may run at once across the whole session \
         tree.\nMaximum delegation depth: {} (1 = only the main agent delegates; 2 = subagents \
         may delegate once).\nAvailable roles:\n",
        subagents.max_concurrent, subagents.max_depth
    );
    for role in roles {
        let model_label = if role.lock_model {
            "locked model"
        } else {
            "default model"
        };
        let lock_suffix = if role.lock_model && role.default_model.is_some() {
            " — cannot be overridden"
        } else {
            ""
        };
        let model_note = match &role.default_model {
            Some(sel) => match &sel.variant {
                Some(v) => format!(
                    " (base: {}, {}: {}/{} ({v}){lock_suffix})",
                    role.base_role.as_str(),
                    model_label,
                    sel.provider,
                    sel.model
                ),
                None => format!(
                    " (base: {}, {}: {}/{}{lock_suffix})",
                    role.base_role.as_str(),
                    model_label,
                    sel.provider,
                    sel.model
                ),
            },
            None => format!(
                " (base: {}, inherits parent model)",
                role.base_role.as_str()
            ),
        };
        let mut restrictions = Vec::new();
        if !role.capabilities.allow_web_search {
            restrictions.push("no web_search");
        }
        if !role.capabilities.allow_mcp {
            restrictions.push("no mcp");
        }
        if !role.capabilities.allow_skills {
            restrictions.push("no skills");
        }
        let cap_note = if restrictions.is_empty() {
            String::new()
        } else {
            format!(" [{}]", restrictions.join(", "))
        };
        out.push_str(&format!(
            "- `{}`{}{}: {}\n",
            role.name, model_note, cap_note, role.description
        ));
    }
    out.trim_end().to_string()
}

/// 将生效的 `SubagentsSection` 注入 `spawn_agent` 工具声明（描述 + 可选角色枚举）。
pub fn enrich_spawn_tool_decl(decl: &mut ToolDecl, subagents: &SubagentsSection) {
    if decl.name != "spawn_agent" {
        return;
    }
    decl.description
        .push_str(&build_spawn_role_guidance(subagents));
    let role_names: Vec<Value> = subagents
        .all_roles()
        .into_iter()
        .map(|r| Value::String(r.name))
        .collect();
    if let Some(role_prop) = decl
        .parameters
        .get_mut("properties")
        .and_then(|p| p.get_mut("role"))
        .and_then(Value::as_object_mut)
    {
        role_prop.insert("enum".to_string(), Value::Array(role_names));
    }
}

/// OpenAI Responses 专用结构化 `items` schema：在 `items.items` 放 `anyOf` 三分支，
/// 根仍为对象，每个分支只包含 `type` 与对应唯一数据字段。
fn responses_input_items_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": MAX_INPUT_ITEMS,
        "description": "Ordered input items (each item is a `text`, `local_image`, or inline `data:image/...;base64,...` `image` object).",
        "items": {
            "anyOf": [
                {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["type", "text"],
                    "properties": {
                        "type": {
                            "type": "string",
                            "enum": ["text"],
                        },
                        "text": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": MAX_TASK_CHARS,
                            "description": "Text content for this item.",
                        },
                    },
                },
                {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["type", "path"],
                    "properties": {
                        "type": {
                            "type": "string",
                            "enum": ["local_image"],
                        },
                        "path": {
                            "type": "string",
                            "minLength": 1,
                            "description": "Local image path (relative to the current session working directory or absolute).",
                        },
                    },
                },
                {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["type", "image_url"],
                    "properties": {
                        "type": {
                            "type": "string",
                            "enum": ["image"],
                        },
                        "image_url": {
                            "type": "string",
                            "minLength": 1,
                            "description": "Inline `data:image/<format>;base64,...` URL. Remote http(s) URLs are rejected.",
                        },
                    },
                },
            ],
        },
    })
}

/// 为 OpenAI Responses 协议生成无双输入歧义的 `spawn_agent` / `send_input` 声明覆盖。
///
/// 仅匹配内置声明（通过已知基础描述前缀确认，绝不按名字强行改写未知/MCP 同名工具）；
/// 保留已注入的 `properties.role` 对象与动态角色指导后缀，且不就地修改入参 `decl`。
pub(crate) fn responses_tool_override(decl: &ToolDecl) -> Option<(String, Value)> {
    match decl.name.as_str() {
        "spawn_agent" => {
            let suffix = decl.description.strip_prefix(SPAWN_BASE_DESCRIPTION)?;
            let mut description =
                String::with_capacity(SPAWN_RESPONSES_BASE_DESCRIPTION.len() + suffix.len());
            description.push_str(SPAWN_RESPONSES_BASE_DESCRIPTION);
            description.push_str(suffix);
            let role_prop = decl
                .parameters
                .get("properties")
                .and_then(|p| p.get("role"))
                .cloned()
                .unwrap_or_else(|| {
                    json!({
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_ROLE_NAME_LEN,
                        "description": "Subagent role identifier (`explorer`, `executor`, `monitor`, or a configured/project custom role name).",
                    })
                });
            let parameters = json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["role", "title", "items"],
                "properties": {
                    "role": role_prop,
                    "title": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_TITLE_CHARS,
                        "description": "Short human-readable title for cards and the Agents list; not the task prompt.",
                    },
                    "task_name": {
                        "type": ["string", "null"],
                        "minLength": 1,
                        "maxLength": MAX_PATH_SEGMENT_LEN,
                        "pattern": "^[a-z0-9][a-z0-9_]{0,31}$",
                        "description": "Optional stable path segment for this subagent (`[a-z0-9_]{1,32}`, must not be `root`). Omit or pass null to derive it from the nickname.",
                    },
                    "items": responses_input_items_schema(),
                    "fork_context": {
                        "type": ["boolean", "null"],
                        "description": "When true, clones all completed turns from the parent conversation into the subagent before appending this task. Defaults to false (clean context).",
                    },
                    "fork_turns": {
                        "type": ["integer", "null"],
                        "minimum": 0,
                        "maximum": MAX_FORK_TURNS,
                        "description": "When greater than 0, clones only the most recent N completed turns and implies `fork_context=true`. 0 disables history cloning.",
                    },
                    "max_tokens": {
                        "type": ["integer", "null"],
                        "minimum": MIN_SUBAGENT_MAX_TOKENS,
                        "description": format!("Optional token budget for this subagent turn (at least {MIN_SUBAGENT_MAX_TOKENS}). Omit or pass null to use the configured default or no limit."),
                    },
                    "model": {
                        "type": ["string", "null"],
                        "minLength": 1,
                        "maxLength": 128,
                        "description": "Optional model override in 'provider/model' or 'model' format. Omit or pass null to use the role's configured default model or inherit your current model.",
                    },
                    "reasoning_effort": {
                        "type": ["string", "null"],
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "Optional reasoning effort / variant override (for example 'low', 'medium', 'high', 'max'). Omit or pass null to use the role's default or inherit.",
                    },
                    "thoroughness": {
                        "type": ["string", "null"],
                        "enum": ["quick", "medium", "very_thorough", null],
                        "description": "Optional exploration depth tier for built-in `explorer` only: `quick` (8 steps), `medium` (20 steps, default), or `very_thorough` (40 steps). Omit or pass null for non-explorer roles.",
                    },
                },
            });
            Some((description, parameters))
        }
        "send_input" => {
            let suffix = decl.description.strip_prefix(SEND_INPUT_BASE_DESCRIPTION)?;
            let mut description =
                String::with_capacity(SEND_INPUT_RESPONSES_BASE_DESCRIPTION.len() + suffix.len());
            description.push_str(SEND_INPUT_RESPONSES_BASE_DESCRIPTION);
            description.push_str(suffix);
            let parameters = json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["target", "items"],
                "properties": {
                    "target": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Target `agent_id`, `nickname`, or `agent_path` (absolute like `/root/turing` or relative like `turing`) belonging to this conversation.",
                    },
                    "items": responses_input_items_schema(),
                    "delivery": {
                        "type": ["string", "null"],
                        "enum": ["steer", "queue", "interrupt", null],
                        "description": "How to deliver input when the subagent is running: `steer` injects at the next tool/step boundary mid-turn without cancelling; `queue` (default) waits for the current turn to finish; `interrupt` cancels the current turn and runs immediately.",
                    },
                    "trigger_turn": {
                        "type": ["boolean", "null"],
                        "description": "When true (default), start a new turn immediately if the target is idle. When false, only enqueue the input without waking the subagent (cannot be combined with `delivery=\"interrupt\"` or `delivery=\"steer\"`).",
                    },
                },
            });
            Some((description, parameters))
        }
        _ => None,
    }
}

/// 结构化 `items` 数组 schema（`spawn_agent` 与 `send_input` 共用）。
fn input_items_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "maxItems": MAX_INPUT_ITEMS,
        "description": "Ordered input items (text, local_image, or data: image). Mutually exclusive with `task`/`message`.",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["type"],
            "properties": {
                "type": {
                    "type": "string",
                    "enum": ["text", "local_image", "image"],
                    "description": "Item kind: `text` requires `text`; `local_image` requires `path`; `image` requires a `data:image/...;base64,...` `image_url`.",
                },
                "text": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_TASK_CHARS,
                    "description": "Text content when `type` is `text`.",
                },
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Local image path (relative to the current session working directory or absolute) when `type` is `local_image`.",
                },
                "image_url": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Inline `data:image/<format>;base64,...` URL when `type` is `image`. Remote http(s) URLs are rejected.",
                },
            },
        },
    })
}

/// `spawn_agent` 参数 schema。
fn spawn_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["role", "title"],
        "properties": {
            "role": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_ROLE_NAME_LEN,
                "description": "Subagent role identifier (`explorer`, `executor`, `monitor`, or a configured/project custom role name).",
            },
            "title": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_TITLE_CHARS,
                "description": "Short human-readable title for cards and the Agents list; not the task prompt.",
            },
            "task_name": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_PATH_SEGMENT_LEN,
                "pattern": "^[a-z0-9][a-z0-9_]{0,31}$",
                "description": "Optional stable path segment for this subagent (`[a-z0-9_]{1,32}`, must not be `root`). Omit to derive it from the nickname.",
            },
            "task": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_TASK_CHARS,
                "description": "Goal, boundary (files/modules owned by this agent), and deliverable. Mutually exclusive with `items`.",
            },
            "items": input_items_schema(),
            "fork_context": {
                "type": "boolean",
                "default": false,
                "description": "When true, clones all completed turns from the parent conversation into the subagent before appending this task. Defaults to false (clean context).",
            },
            "fork_turns": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_FORK_TURNS,
                "description": "When greater than 0, clones only the most recent N completed turns and implies `fork_context=true`. 0 disables history cloning.",
            },
            "max_tokens": {
                "type": "integer",
                "minimum": MIN_SUBAGENT_MAX_TOKENS,
                "description": format!("Optional token budget for this subagent turn (at least {MIN_SUBAGENT_MAX_TOKENS}). Omit to use the configured default or no limit."),
            },
            "model": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "description": "Optional model override in 'provider/model' or 'model' format. Omit to use the role's configured default model or inherit your current model.",
            },
            "reasoning_effort": {
                "type": "string",
                "minLength": 1,
                "maxLength": 64,
                "description": "Optional reasoning effort / variant override (for example 'low', 'medium', 'high', 'max'). Omit to use the role's default or inherit.",
            },
            "thoroughness": {
                "type": "string",
                "enum": ["quick", "medium", "very_thorough"],
                "description": "Optional exploration depth tier for built-in `explorer` only: `quick` (8 steps), `medium` (20 steps, default), or `very_thorough` (40 steps).",
            },
        },
    })
}

/// `send_input` 参数 schema。
fn send_input_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["target"],
        "properties": {
            "target": {
                "type": "string",
                "minLength": 1,
                "description": "Target `agent_id`, `nickname`, or `agent_path` (absolute like `/root/turing` or relative like `turing`) belonging to this conversation.",
            },
            "message": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_TASK_CHARS,
                "description": "Plain-text follow-up message. Mutually exclusive with `items`.",
            },
            "items": input_items_schema(),
            "delivery": {
                "type": "string",
                "enum": ["steer", "queue", "interrupt"],
                "default": "queue",
                "description": "How to deliver input when the subagent is running: `steer` injects at the next tool/step boundary mid-turn without cancelling; `queue` (default) waits for the current turn to finish; `interrupt` cancels the current turn and runs immediately.",
            },
            "interrupt": {
                "type": "boolean",
                "default": false,
                "description": "When true, cancel the currently running turn, save its partial output, and run this input next before older queued items. Cannot be combined with `trigger_turn=false`.",
            },
            "trigger_turn": {
                "type": "boolean",
                "default": true,
                "description": "When true (default), start a new turn immediately if the target is idle. When false, only enqueue the input without waking the subagent (cannot be combined with `interrupt=true` or `delivery=\"steer\"`).",
            },
        },
    })
}

/// `interrupt_agent` 参数 schema。
fn interrupt_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["target"],
        "properties": {
            "target": {
                "type": "string",
                "minLength": 1,
                "description": "Target subagent `agent_id`, `nickname`, or `agent_path` in this conversation.",
            },
        },
    })
}

/// `resume_agent` 参数 schema。
fn resume_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id"],
        "properties": {
            "id": {
                "type": "string",
                "minLength": 1,
                "description": "Agent id (`agent_id`), `nickname`, or `agent_path` to resume in this conversation.",
            },
        },
    })
}

/// `close_agent` 参数 schema。
fn close_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["target"],
        "properties": {
            "target": {
                "type": "string",
                "minLength": 1,
                "description": "Agent id (`agent_id`), `nickname`, or `agent_path` to stop (its surviving descendants are stopped too).",
            },
        },
    })
}

/// `list_agents` 参数 schema。
fn list_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [],
        "properties": {
            "path_prefix": {
                "type": "string",
                "minLength": 1,
                "description": "Optional `agent_path` prefix (absolute like `/root/turing` or relative like `turing`) restricting the listing to one subtree.",
            },
            "include_private": {
                "type": "boolean",
                "description": "Include the latest human private follow-up transcript for each agent. Private follow-ups are not reported to the main agent; request them only when the user explicitly asks to inspect them.",
            },
        },
    })
}

/// `cancel_agent_input` 参数 schema。
fn cancel_input_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["submission_id"],
        "properties": {
            "submission_id": {
                "type": "string",
                "minLength": 1,
                "description": "Submission id returned by `send_input`.",
            },
        },
    })
}
