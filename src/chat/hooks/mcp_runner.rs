//! `mcp_tool` 类型 Hook 执行器：`${a.b}` 参数模板展开与 `McpManager` 调用适配。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Map, Value};
use tokio::sync::watch;

use super::types::HandlerRunResult;
use crate::mcp::{McpCallOutcome, McpManager, McpToolSnapshot};

/// Hook MCP 调用执行抽象（生产接 `McpManager`，单测可注入桩实现）。
pub trait HookMcpExecutor: Send + Sync {
    fn call_tool<'a>(
        &'a self,
        server: &'a str,
        tool: &'a str,
        qualified: &'a str,
        arguments: Value,
        cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = McpCallOutcome> + Send + 'a>>;
}

/// 绑定到 `McpManager` 与冻结 `McpToolSnapshot` 的生产执行器。
#[derive(Clone)]
pub struct McpManagerHookExecutor {
    manager: Arc<McpManager>,
    snapshot: Arc<McpToolSnapshot>,
    session_id: String,
}

impl McpManagerHookExecutor {
    pub fn new(
        manager: Arc<McpManager>,
        snapshot: Arc<McpToolSnapshot>,
        session_id: impl Into<String>,
    ) -> Self {
        Self {
            manager,
            snapshot,
            session_id: session_id.into(),
        }
    }
}

impl HookMcpExecutor for McpManagerHookExecutor {
    fn call_tool<'a>(
        &'a self,
        _server: &'a str,
        _tool: &'a str,
        qualified: &'a str,
        arguments: Value,
        cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = McpCallOutcome> + Send + 'a>> {
        Box::pin(async move {
            self.manager
                .call_tool(
                    &self.snapshot,
                    &self.session_id,
                    qualified,
                    arguments,
                    cancel,
                )
                .await
        })
    }
}

/// 执行一条 `mcp_tool` 类型 Hook。
#[allow(clippy::too_many_arguments)]
pub async fn run_mcp_tool(
    executor: Option<&dyn HookMcpExecutor>,
    server: &str,
    tool: &str,
    template: &Map<String, Value>,
    timeout_sec: u64,
    event_input: &Value,
    cancel: watch::Receiver<bool>,
) -> HandlerRunResult {
    let started = Instant::now();
    if *cancel.borrow() {
        return HandlerRunResult {
            duration_ms: 0,
            error: Some("hook cancelled".to_string()),
            ..HandlerRunResult::default()
        };
    }
    let Some(executor) = executor else {
        return HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some("MCP hook executor is unavailable".to_string()),
            ..HandlerRunResult::default()
        };
    };

    let resolved_input = match expand_mcp_argument_template(template, event_input) {
        Ok(map) => map,
        Err(error) => {
            return HandlerRunResult {
                duration_ms: elapsed_ms(started),
                error: Some(error),
                ..HandlerRunResult::default()
            };
        }
    };

    let qualified = format!("mcp__{server}__{tool}");
    let budget = Duration::from_secs(timeout_sec.max(1));
    let outcome = tokio::time::timeout(
        budget,
        executor.call_tool(
            server,
            tool,
            &qualified,
            Value::Object(resolved_input),
            cancel,
        ),
    )
    .await;

    match outcome {
        Ok(McpCallOutcome::Success { text, .. }) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            exit_code: Some(0),
            stdout: text,
            stderr: String::new(),
            error: None,
            llm_verdict: None,
        },
        Ok(McpCallOutcome::Failure { text, .. }) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some(format!("MCP tool returned an error: {text}")),
            ..HandlerRunResult::default()
        },
        Ok(McpCallOutcome::Cancelled) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some("hook cancelled".to_string()),
            ..HandlerRunResult::default()
        },
        Err(_) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some(format!("hook timed out after {timeout_sec}s")),
            ..HandlerRunResult::default()
        },
    }
}

/// 递归展开参数模板中的 `${a.b}` 占位符。
///
/// - 整串恰好为 `"${a.b}"` 时保留原始 JSON 类型（对象、数组、数值、布尔）；
/// - 嵌在其它文本中时按字符串插值；
/// - 缺失路径立即返回错误，避免把未解析的占位符发给 MCP server。
pub fn expand_mcp_argument_template(
    template: &Map<String, Value>,
    event_input: &Value,
) -> Result<Map<String, Value>, String> {
    template
        .iter()
        .map(|(key, value)| Ok((key.clone(), resolve_value(value, event_input)?)))
        .collect()
}

fn resolve_value(value: &Value, event_input: &Value) -> Result<Value, String> {
    match value {
        Value::Object(map) => Ok(Value::Object(expand_mcp_argument_template(
            map,
            event_input,
        )?)),
        Value::Array(items) => items
            .iter()
            .map(|item| resolve_value(item, event_input))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::String(text) => resolve_string(text, event_input),
        other => Ok(other.clone()),
    }
}

fn resolve_string(text: &str, event_input: &Value) -> Result<Value, String> {
    static PLACEHOLDER: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"\$\{([^{}]+)\}"));
    let pattern = PLACEHOLDER
        .as_ref()
        .map_err(|err| format!("invalid placeholder regex: {err}"))?;
    let captures: Vec<_> = pattern.captures_iter(text).collect();
    if captures.is_empty() {
        return Ok(Value::String(text.to_string()));
    }

    if let [capture] = captures.as_slice()
        && let Some(full) = capture.get(0)
        && full.start() == 0
        && full.end() == text.len()
    {
        return resolve_path(event_input, &capture[1]).cloned();
    }

    let mut out = String::new();
    let mut prev = 0;
    for capture in captures {
        let Some(full) = capture.get(0) else {
            continue;
        };
        out.push_str(&text[prev..full.start()]);
        let value = resolve_path(event_input, &capture[1])?;
        match value {
            Value::String(text) => out.push_str(text),
            other => {
                let encoded = serde_json::to_string(other)
                    .map_err(|err| format!("failed to encode placeholder value: {err}"))?;
                out.push_str(&encoded);
            }
        }
        prev = full.end();
    }
    out.push_str(&text[prev..]);
    Ok(Value::String(out))
}

fn resolve_path<'a>(event_input: &'a Value, path: &str) -> Result<&'a Value, String> {
    path.split('.').try_fold(event_input, |current, segment| {
        current
            .get(segment)
            .ok_or_else(|| format!("hook input placeholder `${{{path}}}` was not found"))
    })
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
