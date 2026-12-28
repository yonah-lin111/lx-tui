//! 子 agent 控制工具的参数白名单解析与校验。
//!
//! 执行层不信任模型遵守 JSON Schema：未知字段、空文本、空 `items`、`task/items` 或
//! `message/items` 同传、远程图片 URL、非图片 `data:` URL 以及超过 1 MiB 的参数体
//! 一律在解析阶段拒绝，绝不进入事件循环或写库。

use serde_json::Value;

use super::{
    AgentRole, DEFAULT_WAIT_TIMEOUT_MS, ExplorerThoroughness, MAX_FORK_TURNS, MAX_INPUT_ITEMS,
    MAX_TASK_CHARS, MAX_TITLE_CHARS, MAX_WAIT_TARGETS, MAX_WAIT_TIMEOUT_MS, SubagentInputItem,
    SubagentOp, WaitMode, is_valid_path_segment, joined_input_text,
};
use crate::chat::tools::{ToolErrorCode, ToolFailure};
use crate::config::subagents::MIN_SUBAGENT_MAX_TOKENS;

/// 八个子 agent 控制工具之一；非控制工具返回 None，参数非法返回 Err。
pub fn parse_control(name: &str, arguments_json: &str) -> Option<Result<SubagentOp, ToolFailure>> {
    match name {
        "spawn_agent" => Some(checked_size(arguments_json).and_then(parse_spawn)),
        "send_input" => Some(checked_size(arguments_json).and_then(parse_send_input)),
        "interrupt_agent" => Some(checked_size(arguments_json).and_then(parse_interrupt)),
        "resume_agent" => Some(checked_size(arguments_json).and_then(parse_resume)),
        "wait_agent" => Some(checked_size(arguments_json).and_then(parse_wait)),
        "close_agent" => Some(checked_size(arguments_json).and_then(parse_close)),
        "list_agents" => Some(checked_size(arguments_json).and_then(parse_list)),
        "cancel_agent_input" => Some(checked_size(arguments_json).and_then(parse_cancel_input)),
        _ => None,
    }
}

/// 检查整条工具参数 JSON 不超过全局 1 MiB 上限。
fn checked_size(arguments_json: &str) -> Result<&str, ToolFailure> {
    if arguments_json.len() > crate::chat::events::MAX_TOOL_ARGUMENTS_BYTES {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!(
                "arguments exceed the {} byte limit",
                crate::chat::events::MAX_TOOL_ARGUMENTS_BYTES
            ),
        ));
    }
    Ok(arguments_json)
}

/// `spawn_agent` 的参数解析：`role, title` +（`task` 或 `items` 互斥）+
/// 可选 `task_name` / `fork_context` / `fork_turns` / `max_tokens` / `model` / `reasoning_effort`。
fn parse_spawn(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(
        &object,
        &[
            "role",
            "title",
            "task_name",
            "task",
            "items",
            "fork_context",
            "fork_turns",
            "max_tokens",
            "model",
            "reasoning_effort",
            "thoroughness",
        ],
    )?;
    let role_text = object
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolFailure::invalid("`role` must be a valid role identifier"))?;
    let role = AgentRole::parse(role_text).ok_or_else(|| {
        ToolFailure::invalid(
            "`role` must be a valid role identifier (lowercase `[a-z][a-z0-9_]{0,31}`)",
        )
    })?;
    // 旧会话的 spawn 参数没有 title：执行层容忍缺失（历史卡片照常显示 task），
    // 新调用传入 title 时必须为非空字符串且不超长。
    let title = match object.get("title") {
        Some(value) => {
            let raw = value
                .as_str()
                .ok_or_else(|| ToolFailure::invalid("`title` must be a string"))?;
            let line = raw.lines().next().unwrap_or_default().trim().to_string();
            if line.is_empty() {
                return Err(ToolFailure::invalid("`title` must not be empty"));
            }
            if line.chars().count() > MAX_TITLE_CHARS {
                return Err(ToolFailure::new(
                    ToolErrorCode::TooLarge,
                    format!("`title` must be at most {MAX_TITLE_CHARS} characters"),
                ));
            }
            line
        }
        None => String::new(),
    };
    let task_name = match object.get("task_name") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let raw = value
                .as_str()
                .ok_or_else(|| ToolFailure::invalid("`task_name` must be a string"))?
                .trim();
            if !is_valid_path_segment(raw) {
                return Err(ToolFailure::invalid(
                    "`task_name` must match `[a-z0-9][a-z0-9_]{0,31}` and must not be `root`",
                ));
            }
            Some(raw.to_string())
        }
    };
    let mut fork_context = match object.get("fork_context") {
        None | Some(Value::Null) => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| ToolFailure::invalid("`fork_context` must be a boolean"))?,
    };
    let fork_turns = match object.get("fork_turns") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let turns = value.as_u64().ok_or_else(|| {
                ToolFailure::invalid("`fork_turns` must be a non-negative integer")
            })?;
            if turns > u64::from(MAX_FORK_TURNS) {
                return Err(ToolFailure::invalid(format!(
                    "`fork_turns` must be between 0 and {MAX_FORK_TURNS}"
                )));
            }
            Some(turns as u32)
        }
    };
    match fork_turns {
        // 按轮次分叉隐含启用分叉，调用方检查 `fork_context` 时必须看到 true；
        // `0` 显式关闭分叉，即使同时传了 `fork_context=true`。
        Some(0) => fork_context = false,
        Some(_) => fork_context = true,
        None => {}
    }
    let max_tokens = match object.get("max_tokens") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let tokens = value
                .as_u64()
                .ok_or_else(|| ToolFailure::invalid("`max_tokens` must be a positive integer"))?;
            if tokens < MIN_SUBAGENT_MAX_TOKENS {
                return Err(ToolFailure::invalid(format!(
                    "`max_tokens` must be at least {MIN_SUBAGENT_MAX_TOKENS}"
                )));
            }
            Some(tokens)
        }
    };
    let model = parse_optional_string_field(object.get("model"), "model", 128)?;
    let reasoning_effort =
        parse_optional_string_field(object.get("reasoning_effort"), "reasoning_effort", 64)?;
    let thoroughness = match object.get("thoroughness") {
        None | Some(Value::Null) => None,
        Some(value) => {
            if role != AgentRole::Explorer {
                return Err(ToolFailure::invalid(
                    "`thoroughness` is only supported for the built-in `explorer` role",
                ));
            }
            let raw = value
                .as_str()
                .ok_or_else(|| ToolFailure::invalid("`thoroughness` must be a string"))?;
            let tier = ExplorerThoroughness::parse(raw).ok_or_else(|| {
                ToolFailure::invalid(
                    "`thoroughness` must be one of `quick`, `medium`, or `very_thorough`",
                )
            })?;
            Some(tier)
        }
    };
    let task_val = object.get("task").filter(|v| !v.is_null());
    let items_val = object.get("items").filter(|v| !v.is_null());
    let (task, items) = match (task_val, items_val) {
        (Some(_), Some(_)) => {
            return Err(ToolFailure::invalid(
                "cannot specify both `task` and `items`",
            ));
        }
        (None, None) => {
            return Err(ToolFailure::invalid(
                "must provide either `task` or `items`",
            ));
        }
        (Some(task_val), None) => {
            let task = parse_text_field(task_val, "task")?;
            let items = vec![SubagentInputItem::Text { text: task.clone() }];
            (task, items)
        }
        (None, Some(items_val)) => {
            let items = parse_input_items(items_val)?;
            let task = joined_input_text(&items);
            (task, items)
        }
    };
    Ok(SubagentOp::Spawn {
        role,
        title,
        task_name,
        task,
        items,
        fork_context,
        fork_turns,
        max_tokens,
        model,
        reasoning_effort,
        thoroughness,
    })
}

/// 解析可选非空短字符串字段（`model` / `reasoning_effort`）。
fn parse_optional_string_field(
    value: Option<&Value>,
    field: &str,
    max_chars: usize,
) -> Result<Option<String>, ToolFailure> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let raw = value
        .as_str()
        .ok_or_else(|| ToolFailure::invalid(format!("`{field}` must be a string")))?
        .trim();
    if raw.is_empty() {
        return Err(ToolFailure::invalid(format!(
            "`{field}` must not be empty when provided"
        )));
    }
    if raw.chars().count() > max_chars {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!("`{field}` must be at most {max_chars} characters"),
        ));
    }
    Ok(Some(raw.to_string()))
}

/// `interrupt_agent` 的参数解析。
fn parse_interrupt(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(&object, &["target"])?;
    let target = parse_id_field(object.get("target"), "target")?;
    Ok(SubagentOp::Interrupt { target })
}

/// `send_input` 的参数解析：`target` +（`message` 或 `items` 互斥）+
/// 可选 `interrupt` / `trigger_turn`。
fn parse_send_input(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(
        &object,
        &[
            "target",
            "message",
            "items",
            "delivery",
            "interrupt",
            "trigger_turn",
        ],
    )?;
    let target = parse_id_field(object.get("target"), "target")?;
    let delivery = match object.get("delivery") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = value.as_str().ok_or_else(|| {
                ToolFailure::invalid("`delivery` must be \"steer\", \"queue\", or \"interrupt\"")
            })?;
            match text {
                "steer" | "queue" | "interrupt" => Some(text),
                _ => {
                    return Err(ToolFailure::invalid(
                        "`delivery` must be \"steer\", \"queue\", or \"interrupt\"",
                    ));
                }
            }
        }
    };
    let interrupt_flag = match object.get("interrupt") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_bool()
                .ok_or_else(|| ToolFailure::invalid("`interrupt` must be a boolean"))?,
        ),
    };
    let trigger_turn = match object.get("trigger_turn") {
        None | Some(Value::Null) => true,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| ToolFailure::invalid("`trigger_turn` must be a boolean"))?,
    };
    let steer = delivery == Some("steer");
    let interrupt = match (delivery, interrupt_flag) {
        (Some("steer"), Some(true)) => {
            return Err(ToolFailure::invalid(
                "cannot combine `delivery: \"steer\"` with `interrupt: true`",
            ));
        }
        (Some("queue"), Some(true)) => {
            return Err(ToolFailure::invalid(
                "cannot combine `delivery: \"queue\"` with `interrupt: true`",
            ));
        }
        (Some("interrupt"), Some(false)) => {
            return Err(ToolFailure::invalid(
                "cannot combine `delivery: \"interrupt\"` with `interrupt: false`",
            ));
        }
        (Some("interrupt"), _) => true,
        (Some(_), _) => false,
        (None, flag) => flag.unwrap_or(false),
    };
    if (interrupt || steer) && !trigger_turn {
        return Err(ToolFailure::invalid(
            "cannot set `interrupt: true` or `delivery: \"steer\"` when `trigger_turn` is false",
        ));
    }
    let msg_val = object.get("message").filter(|v| !v.is_null());
    let items_val = object.get("items").filter(|v| !v.is_null());
    let items = match (msg_val, items_val) {
        (Some(_), Some(_)) => {
            return Err(ToolFailure::invalid(
                "cannot specify both `message` and `items`",
            ));
        }
        (None, None) => {
            return Err(ToolFailure::invalid(
                "must provide either `message` or `items`",
            ));
        }
        (Some(msg_val), None) => {
            let text = parse_text_field(msg_val, "message")?;
            vec![SubagentInputItem::Text { text }]
        }
        (None, Some(items_val)) => parse_input_items(items_val)?,
    };
    if steer {
        return Ok(SubagentOp::SteerInput { target, items });
    }
    Ok(SubagentOp::SendInput {
        target,
        items,
        interrupt,
        trigger_turn,
    })
}

/// `resume_agent` 的参数解析。
fn parse_resume(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(&object, &["id"])?;
    let id = parse_id_field(object.get("id"), "id")?;
    Ok(SubagentOp::Resume { id })
}

/// `list_agents` 的参数解析：空对象 / 空字符串，或可选 `path_prefix`。
fn parse_list(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let raw = if arguments_json.trim().is_empty() {
        "{}"
    } else {
        arguments_json
    };
    let object = object_of(raw)?;
    reject_unknown(&object, &["path_prefix", "include_private"])?;
    let path_prefix = parse_optional_string_field(object.get("path_prefix"), "path_prefix", 128)?;
    let include_private = match object.get("include_private") {
        None | Some(Value::Null) => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| ToolFailure::invalid("`include_private` must be a boolean"))?,
    };
    Ok(SubagentOp::List {
        path_prefix,
        include_private,
    })
}

/// `cancel_agent_input` 的参数解析。
fn parse_cancel_input(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(&object, &["submission_id"])?;
    let submission_id = parse_id_field(object.get("submission_id"), "submission_id")?;
    Ok(SubagentOp::CancelInput { submission_id })
}

/// `wait_agent` 的参数解析。
fn parse_wait(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(&object, &["targets", "wait_for", "timeout_ms"])?;
    let mut parsed = Vec::new();
    if let Some(targets) = object.get("targets").filter(|value| !value.is_null()) {
        let targets = targets
            .as_array()
            .ok_or_else(|| ToolFailure::invalid("`targets` must be an array of agent ids"))?;
        if targets.len() > MAX_WAIT_TARGETS {
            return Err(ToolFailure::invalid(format!(
                "`targets` must contain at most {MAX_WAIT_TARGETS} agent ids"
            )));
        }
        for target in targets {
            let target = target
                .as_str()
                .ok_or_else(|| ToolFailure::invalid("`targets` must contain only strings"))?;
            if target.trim().is_empty() {
                return Err(ToolFailure::invalid("`targets` must not contain empty ids"));
            }
            if !parsed.iter().any(|item: &String| item == target) {
                parsed.push(target.to_string());
            }
        }
    }
    let mode = match object.get("wait_for") {
        None | Some(Value::Null) => WaitMode::All,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| ToolFailure::invalid("`wait_for` must be \"all\" or \"any\""))?;
            match text {
                "all" => WaitMode::All,
                "any" => WaitMode::Any,
                _ => {
                    return Err(ToolFailure::invalid(
                        "`wait_for` must be \"all\" or \"any\"",
                    ));
                }
            }
        }
    };
    let timeout_ms = match object.get("timeout_ms") {
        None | Some(Value::Null) => DEFAULT_WAIT_TIMEOUT_MS,
        Some(value) => {
            let raw = value
                .as_i64()
                .ok_or_else(|| ToolFailure::invalid("`timeout_ms` must be an integer"))?;
            raw.clamp(1, MAX_WAIT_TIMEOUT_MS as i64) as u64
        }
    };
    Ok(SubagentOp::Wait {
        targets: parsed,
        mode,
        timeout_ms: timeout_ms.clamp(1, MAX_WAIT_TIMEOUT_MS),
    })
}

/// `close_agent` 的参数解析。
fn parse_close(arguments_json: &str) -> Result<SubagentOp, ToolFailure> {
    let object = object_of(arguments_json)?;
    reject_unknown(&object, &["target"])?;
    let target = parse_id_field(object.get("target"), "target")?;
    Ok(SubagentOp::Close { target })
}

/// 解析非空文本字段（`task` / `message`）。
fn parse_text_field(value: &Value, field: &str) -> Result<String, ToolFailure> {
    let text = value
        .as_str()
        .ok_or_else(|| ToolFailure::invalid(format!("`{field}` must be a string")))?
        .to_string();
    if text.trim().is_empty() {
        return Err(ToolFailure::invalid(format!("`{field}` must not be empty")));
    }
    if text.chars().count() > MAX_TASK_CHARS {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!("`{field}` must be at most {MAX_TASK_CHARS} characters"),
        ));
    }
    Ok(text)
}

/// 解析非空标识符字段（`target` / `id` / `submission_id`）。
fn parse_id_field(value: Option<&Value>, field: &str) -> Result<String, ToolFailure> {
    let text = value
        .and_then(Value::as_str)
        .ok_or_else(|| ToolFailure::invalid(format!("`{field}` must be a string")))?
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(ToolFailure::invalid(format!("`{field}` must not be empty")));
    }
    if text.chars().count() > 128 {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!("`{field}` must be at most 128 characters"),
        ));
    }
    Ok(text)
}

/// 解析有序结构化 `items` 数组（仅支持 `text` / `local_image` / `image`）。
fn parse_input_items(value: &Value) -> Result<Vec<SubagentInputItem>, ToolFailure> {
    let array = value
        .as_array()
        .ok_or_else(|| ToolFailure::invalid("`items` must be a non-empty array"))?;
    if array.is_empty() {
        return Err(ToolFailure::invalid("`items` must not be empty"));
    }
    if array.len() > MAX_INPUT_ITEMS {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!("`items` must contain at most {MAX_INPUT_ITEMS} entries"),
        ));
    }
    let mut out = Vec::with_capacity(array.len());
    let mut total_text_chars = 0usize;
    let mut image_count = 0usize;
    for raw in array {
        let obj = raw
            .as_object()
            .ok_or_else(|| ToolFailure::invalid("each item in `items` must be a JSON object"))?;
        // 先用允许键全集挡住未知字段（即使其值为 null），再按分支仅容忍已知无关字段的 null 占位。
        reject_unknown(obj, &["type", "text", "path", "image_url"])?;
        let kind = obj.get("type").and_then(Value::as_str).ok_or_else(|| {
            ToolFailure::invalid("each item in `items` must have a string `type`")
        })?;
        match kind {
            "text" => {
                reject_non_null_fields(obj, &["path", "image_url"], "text")?;
                let text = obj
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolFailure::invalid("`text` item requires a string `text`"))?
                    .to_string();
                if text.trim().is_empty() {
                    return Err(ToolFailure::invalid("`text` item must not be empty"));
                }
                total_text_chars = total_text_chars.saturating_add(text.chars().count());
                if total_text_chars > MAX_TASK_CHARS {
                    return Err(ToolFailure::new(
                        ToolErrorCode::TooLarge,
                        format!(
                            "total text in `items` must be at most {MAX_TASK_CHARS} characters"
                        ),
                    ));
                }
                out.push(SubagentInputItem::Text { text });
            }
            "local_image" => {
                reject_non_null_fields(obj, &["text", "image_url"], "local_image")?;
                let path = obj
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolFailure::invalid("`local_image` item requires a string `path`")
                    })?
                    .trim()
                    .to_string();
                if path.is_empty() {
                    return Err(ToolFailure::invalid("`local_image.path` must not be empty"));
                }
                let lower = path.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Err(ToolFailure::invalid(
                        "remote image URLs are not supported; pass a local file path",
                    ));
                }
                if lower.starts_with("data:") {
                    return Err(ToolFailure::invalid(
                        "`local_image.path` must be a file path, not a data URL",
                    ));
                }
                image_count = image_count.saturating_add(1);
                if image_count > crate::platform::MAX_ATTACHED_IMAGES {
                    return Err(ToolFailure::new(
                        ToolErrorCode::TooLarge,
                        format!(
                            "at most {} images may be attached per input",
                            crate::platform::MAX_ATTACHED_IMAGES
                        ),
                    ));
                }
                out.push(SubagentInputItem::LocalImage { path });
            }
            "image" => {
                reject_non_null_fields(obj, &["text", "path"], "image")?;
                let image_url = obj
                    .get("image_url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolFailure::invalid("`image` item requires a string `image_url`")
                    })?
                    .trim()
                    .to_string();
                if image_url.is_empty() {
                    return Err(ToolFailure::invalid("`image_url` must not be empty"));
                }
                let lower = image_url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Err(ToolFailure::invalid(
                        "remote image URLs are not supported; use `local_image` or a `data:image/...;base64,...` URL",
                    ));
                }
                if !is_valid_image_data_url_header(&lower) {
                    return Err(ToolFailure::invalid(
                        "`image_url` must be a valid `data:image/<format>;base64,...` URL",
                    ));
                }
                image_count = image_count.saturating_add(1);
                if image_count > crate::platform::MAX_ATTACHED_IMAGES {
                    return Err(ToolFailure::new(
                        ToolErrorCode::TooLarge,
                        format!(
                            "at most {} images may be attached per input",
                            crate::platform::MAX_ATTACHED_IMAGES
                        ),
                    ));
                }
                out.push(SubagentInputItem::Image { image_url });
            }
            other => {
                let shown: String = other.chars().take(48).collect();
                return Err(ToolFailure::invalid(format!(
                    "unsupported item type: `{shown}`; supported types are `text`, `local_image`, `image`"
                )));
            }
        }
    }
    Ok(out)
}

/// 校验 `data:` URL 头部声明为 `data:image/<subtype>;base64,<payload>`。
fn is_valid_image_data_url_header(lower_url: &str) -> bool {
    let Some(rest) = lower_url.strip_prefix("data:") else {
        return false;
    };
    let Some((header, payload)) = rest.split_once(',') else {
        return false;
    };
    if payload.trim().is_empty() {
        return false;
    }
    let Some(media_type) = header.trim().strip_suffix(";base64") else {
        return false;
    };
    let media_type = media_type.split(';').next().unwrap_or_default().trim();
    media_type.starts_with("image/") && media_type.len() > "image/".len()
}

/// 参数体必须是 JSON 对象。
fn object_of(arguments_json: &str) -> Result<serde_json::Map<String, Value>, ToolFailure> {
    serde_json::from_str::<Value>(arguments_json)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .ok_or_else(|| ToolFailure::invalid("arguments must be a JSON object"))
}

/// 拒绝白名单外的字段（只报字段名，不回显参数全文）。
fn reject_unknown(
    object: &serde_json::Map<String, Value>,
    allowed: &[&str],
) -> Result<(), ToolFailure> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolFailure::invalid(format!("unknown field: `{key}`")));
        }
    }
    Ok(())
}

/// 拒绝当前分支中带有非空值的无关已知字段（已知字段为 `null` 时作为兼容占位忽略）。
fn reject_non_null_fields(
    object: &serde_json::Map<String, Value>,
    disallowed: &[&str],
    kind: &str,
) -> Result<(), ToolFailure> {
    for &field in disallowed {
        if object.get(field).is_some_and(|v| !v.is_null()) {
            return Err(ToolFailure::invalid(format!(
                "`{field}` is not allowed on `{kind}` item"
            )));
        }
    }
    Ok(())
}
