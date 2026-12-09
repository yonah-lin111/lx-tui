//! `hybrid_agent` 工具参数的严格白名单解析与逐动作校验。
//!
//! 绝不信任模型遵守 JSON Schema：未知字段、多余业务字段、空文本、越界长度与错误类型
//! 一律在解析阶段拒绝，并返回清晰的英文纠错信息。

use serde_json::{Map, Value};

use crate::chat::agent::WaitMode;

use super::{
    DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS, HybridOp, MAX_EXTERNAL_TASK_CHARS, MAX_EXTERNAL_TITLE_CHARS,
    MAX_EXTERNAL_WAIT_TARGETS, MAX_EXTERNAL_WAIT_TIMEOUT_MS,
};

/// 最小可接受的等待超时毫秒数（与 schema `minimum: 1000` 一致）。
const MIN_EXTERNAL_WAIT_TIMEOUT_MS: u64 = 1_000;

/// Schema 允许的全部顶层字段名。
const ALL_FIELDS: &[&str] = &[
    "action",
    "agent",
    "target",
    "targets",
    "title",
    "task",
    "message",
    "model",
    "cwd",
    "wait_for",
    "timeout_ms",
];

/// 解析并严格校验 `hybrid_agent` 工具参数 JSON。
pub fn parse_hybrid_op(args: &Value) -> Result<HybridOp, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "`hybrid_agent` arguments must be a JSON object".to_string())?;

    for key in object.keys() {
        if !ALL_FIELDS.contains(&key.as_str()) {
            return Err(format!("unknown field `{key}` in `hybrid_agent` arguments"));
        }
    }

    let action = required_trimmed_str(object, "action", 32)?;
    match action.as_str() {
        "spawn" => parse_spawn(object),
        "send" => parse_send(object),
        "wait" => Err(
            "`hybrid_agent(action=\"wait\")` is no longer available: external agents always run \
             in the background and deliver `<background-result kind=\"external\">` notifications \
             automatically when they finish. Continue non-overlapping work or end your response \
             instead of waiting."
                .to_string(),
        ),
        "interrupt" => {
            parse_target_action(object, "interrupt").map(|target| HybridOp::Interrupt { target })
        }
        "resume" => parse_target_action(object, "resume").map(|target| HybridOp::Resume { target }),
        "close" => parse_target_action(object, "close").map(|target| HybridOp::Close { target }),
        "set_model" => parse_set_model(object),
        "list" => parse_list(object),
        other => Err(format!(
            "unknown `action` `{other}`; expected one of: spawn, send, wait, interrupt, resume, close, set_model, list"
        )),
    }
}

fn parse_spawn(object: &Map<String, Value>) -> Result<HybridOp, String> {
    if has_non_null(object, "message") && !has_non_null(object, "task") {
        return Err("`spawn` requires `task` (not `message`)".to_string());
    }
    reject_disallowed(
        object,
        "spawn",
        &["action", "agent", "title", "task", "model", "cwd"],
    )?;

    let provider = required_trimmed_str(object, "agent", 64)?;
    let title = required_title(object)?;
    let task = required_text(object, "task", MAX_EXTERNAL_TASK_CHARS)?;
    let model = optional_trimmed_str(object, "model", 128)?;
    let cwd = optional_trimmed_str(object, "cwd", 1024)?;

    Ok(HybridOp::Spawn {
        provider,
        title,
        task,
        model,
        cwd,
    })
}

fn parse_send(object: &Map<String, Value>) -> Result<HybridOp, String> {
    if has_non_null(object, "task") && !has_non_null(object, "message") {
        return Err("`send` requires `message` (not `task`)".to_string());
    }
    reject_disallowed(
        object,
        "send",
        &["action", "target", "message", "interrupt"],
    )?;

    let target = required_trimmed_str(object, "target", 128)?;
    let message = required_text(object, "message", MAX_EXTERNAL_TASK_CHARS)?;
    let interrupt = match object.get("interrupt") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("`interrupt` must be a boolean".to_string()),
    };
    Ok(HybridOp::Send {
        target,
        message,
        interrupt,
    })
}

fn parse_wait(object: &Map<String, Value>) -> Result<HybridOp, String> {
    if has_non_null(object, "target") && !has_non_null(object, "targets") {
        return Err("`wait` takes `targets` (an array of agent IDs), not `target`".to_string());
    }
    reject_disallowed(
        object,
        "wait",
        &["action", "targets", "wait_for", "timeout_ms"],
    )?;

    let targets = parse_targets(object.get("targets"))?;
    let mode = parse_wait_mode(object.get("wait_for"))?;
    let timeout_ms = parse_timeout_ms(object.get("timeout_ms"))?;

    Ok(HybridOp::Wait {
        targets,
        mode,
        timeout_ms,
    })
}

fn parse_target_action(object: &Map<String, Value>, action: &str) -> Result<String, String> {
    reject_disallowed(object, action, &["action", "target"])?;
    required_trimmed_str(object, "target", 128)
}

/// `set_model`：必须同时提供存活实例 `target` 与目标 `model`，其余业务字段一律拒绝。
fn parse_set_model(object: &Map<String, Value>) -> Result<HybridOp, String> {
    reject_disallowed(object, "set_model", &["action", "target", "model"])?;
    let target = required_trimmed_str(object, "target", 128)?;
    let model = required_trimmed_str(object, "model", 128)?;
    Ok(HybridOp::SetModel { target, model })
}

fn parse_list(object: &Map<String, Value>) -> Result<HybridOp, String> {
    reject_disallowed(object, "list", &["action"])?;
    Ok(HybridOp::List)
}

fn parse_targets(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = value
        .as_array()
        .ok_or_else(|| "`targets` must be an array of external agent IDs".to_string())?;
    if arr.len() > MAX_EXTERNAL_WAIT_TARGETS {
        return Err(format!(
            "`targets` must contain at most {MAX_EXTERNAL_WAIT_TARGETS} agent IDs"
        ));
    }
    let mut parsed = Vec::with_capacity(arr.len());
    for item in arr {
        let raw = item
            .as_str()
            .ok_or_else(|| "`targets` must contain only strings".to_string())?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("`targets` must not contain empty IDs".to_string());
        }
        if trimmed.chars().count() > 128 {
            return Err("each entry in `targets` must be at most 128 characters".to_string());
        }
        if !parsed.iter().any(|existing: &String| existing == trimmed) {
            parsed.push(trimmed.to_string());
        }
    }
    Ok(parsed)
}

fn parse_wait_mode(value: Option<&Value>) -> Result<WaitMode, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(WaitMode::All);
    };
    let text = value
        .as_str()
        .ok_or_else(|| "`wait_for` must be \"all\" or \"any\"".to_string())?;
    match text {
        "all" => Ok(WaitMode::All),
        "any" => Ok(WaitMode::Any),
        _ => Err("`wait_for` must be \"all\" or \"any\"".to_string()),
    }
}

fn parse_timeout_ms(value: Option<&Value>) -> Result<u64, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS);
    };
    if let Some(u) = value.as_u64() {
        return Ok(u.clamp(MIN_EXTERNAL_WAIT_TIMEOUT_MS, MAX_EXTERNAL_WAIT_TIMEOUT_MS));
    }
    if let Some(i) = value.as_i64() {
        let clamped = i.clamp(
            MIN_EXTERNAL_WAIT_TIMEOUT_MS as i64,
            MAX_EXTERNAL_WAIT_TIMEOUT_MS as i64,
        );
        return Ok(clamped as u64);
    }
    Err("`timeout_ms` must be an integer".to_string())
}

fn has_non_null(object: &Map<String, Value>, key: &str) -> bool {
    object.get(key).is_some_and(|v| !v.is_null())
}

fn reject_disallowed(
    object: &Map<String, Value>,
    action: &str,
    allowed: &[&str],
) -> Result<(), String> {
    for (key, value) in object {
        if !value.is_null() && !allowed.contains(&key.as_str()) {
            return Err(format!(
                "field `{key}` is not supported for action `{action}`"
            ));
        }
    }
    Ok(())
}

fn required_trimmed_str(
    object: &Map<String, Value>,
    key: &str,
    max_chars: usize,
) -> Result<String, String> {
    let value = object
        .get(key)
        .filter(|v| !v.is_null())
        .ok_or_else(|| format!("missing required field `{key}`"))?;
    let raw = value
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a string"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("`{key}` must not be empty"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!("`{key}` must be at most {max_chars} characters"));
    }
    Ok(trimmed.to_string())
}

fn optional_trimmed_str(
    object: &Map<String, Value>,
    key: &str,
    max_chars: usize,
) -> Result<Option<String>, String> {
    let Some(value) = object.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let raw = value
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a string"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("`{key}` must not be empty when provided"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!("`{key}` must be at most {max_chars} characters"));
    }
    Ok(Some(trimmed.to_string()))
}

fn required_title(object: &Map<String, Value>) -> Result<String, String> {
    let value = object
        .get("title")
        .filter(|v| !v.is_null())
        .ok_or_else(|| "missing required field `title`".to_string())?;
    let raw = value
        .as_str()
        .ok_or_else(|| "`title` must be a string".to_string())?;
    let line = raw
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    if line.is_empty() {
        return Err("`title` must not be empty".to_string());
    }
    if line.chars().count() > MAX_EXTERNAL_TITLE_CHARS {
        return Err(format!(
            "`title` must be at most {MAX_EXTERNAL_TITLE_CHARS} characters"
        ));
    }
    Ok(line)
}

fn required_text(
    object: &Map<String, Value>,
    key: &str,
    max_chars: usize,
) -> Result<String, String> {
    let value = object
        .get(key)
        .filter(|v| !v.is_null())
        .ok_or_else(|| format!("missing required field `{key}`"))?;
    let text = value
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a string"))?;
    if text.trim().is_empty() {
        return Err(format!("`{key}` must not be empty"));
    }
    if text.chars().count() > max_chars {
        return Err(format!("`{key}` must be at most {max_chars} characters"));
    }
    Ok(text.to_string())
}
